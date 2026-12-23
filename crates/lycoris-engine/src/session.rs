//! The authoritative simulation. One session owns one [`Interpreter`] and one
//! [`World`]; display state is never an input ([`SessionOptions`] holds none).
//!
//! * `PreparedEvent` — immutable dependencies discovered from script
//!   references, with a cache identity (source revision, build, versions).
//! * `PlaybackSession` — the simulation and boundary-applied commands,
//!   executing **every** engine Run at the established rate.
//! * `TickSnapshot`/`TickLease` — immutable presentation state, published
//!   once per Run into the bounded history of [`crate::history`].
//! * `SessionCheckpoint` — complete restorable state ([`crate::checkpoint`]).
//! * `SessionGeneration` — the token that invalidates leases and queued work.
#[path = "session_bgm.rs"]
mod bgm;
#[path = "session_snapshot.rs"]
mod snapshot_state;
#[path = "session_title_reset.rs"]
mod title_reset;

pub use snapshot_state::{SessionSnapshot, SessionSnapshotExport, SnapshotCodec, SnapshotInstall};

use crate::{
    actors::{ActorId, ActorStore, FaceState},
    animation_driver::{
        AnimationLimits, AnimationStats, ClipAddress, ENGINE_STAGES, TRACK_NAME_BYTES, TrackPose,
    },
    camera_runtime::CameraFrame,
    checkpoint::SessionCheckpoint,
    commands::{DecodedCommand, table},
    complement::CharacterAnim,
    flags::EventFlags,
    history::{HistoryError, HistoryLimits, TickHistory, TickLease},
    interpreter::{Interpreter, RunReport},
    message::MessageSnapshot,
    movie::{MovieFeedback, MovieInput, MoviePublication, MovieState},
    placement::{Placement, Posture, Vector3},
    rng::EngineRandom,
    timing::{RunStage, RunTimer, RunTimings},
    world::{
        CameraState, EventAssets, MapTransition, PlaybackPolicy, SessionEvent, World, WorldHost,
        WorldStats, map_change,
    },
};
use lycoris_core::{
    DiagnosticEvent, DiskIndex, EventId, GameBuild, ScriptId, SessionGeneration, Severity, Tick,
};
use lycoris_formats::evd::{ENTRY_OFFSET, Script};
use std::{collections::BTreeSet, io, sync::Arc, time::Instant};

const PUBLICATION_PROBE_SEGMENTS: usize = 12;

/// Optional bounded attribution for source work before the measured Sync.
/// Prints only boundaries exceeding 2ms; never changes what is accepted or ready.
struct PreparationProbe {
    tick: u64,
    map: Option<u32>,
    cursor: Instant,
}
impl PreparationProbe {
    fn start(tick: u64, map: Option<u32>) -> Option<Self> {
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        (*ENABLED.get_or_init(|| {
            std::env::var_os("LYCORIS_PREPARATION_PROBE").is_some_and(|value| value != "0")
        }))
        .then(|| Self {
            tick,
            map,
            cursor: Instant::now(),
        })
    }
    fn mark(&mut self, phase: &str) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static ROWS: AtomicU64 = AtomicU64::new(0);
        let micros = self.cursor.elapsed().as_micros();
        if micros >= 2_000 && ROWS.fetch_add(1, Ordering::Relaxed) < 256 {
            eprintln!(
                "PREPARATION_PROBE tick={} map={:?} phase={phase} micros={micros}",
                self.tick, self.map
            );
        }
        self.cursor = Instant::now();
    }
}

/// Diagnostic-only attribution inside the publication phase. The environment
/// gate is read once, rows are bounded process-wide, and the final write occurs
/// after [`RunTimer`] has charged the phase so probe I/O cannot inflate the
/// stage it is measuring.
struct PublicationPhaseProbe {
    tick: u64,
    cursor: Instant,
    micros: [u64; PUBLICATION_PROBE_SEGMENTS],
}

impl PublicationPhaseProbe {
    fn start(tick: u64) -> Option<Self> {
        use std::sync::{
            OnceLock,
            atomic::{AtomicU64, Ordering},
        };

        static ENABLED: OnceLock<bool> = OnceLock::new();
        static ROWS: AtomicU64 = AtomicU64::new(0);
        let enabled = *ENABLED.get_or_init(|| {
            std::env::var_os("LYCORIS_PUBLICATION_PROBE").is_some_and(|value| value != "0")
        });
        if !enabled
            || ROWS
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |rows| {
                    (rows < 4_096).then_some(rows + 1)
                })
                .is_err()
        {
            return None;
        }
        Some(Self {
            tick,
            cursor: Instant::now(),
            micros: [0; PUBLICATION_PROBE_SEGMENTS],
        })
    }

    fn mark(&mut self, segment: usize) {
        if let Some(slot) = self.micros.get_mut(segment) {
            *slot = self.cursor.elapsed().as_micros() as u64;
            self.cursor = Instant::now();
        }
    }

    fn print(self) {
        let [
            event_leave,
            seed_sync,
            movie,
            particles,
            poses,
            actors,
            snapshot_rest,
            audio_clone,
            snapshot_digest,
            seeded_digest,
            last_digest,
            history,
        ] = self.micros;
        eprintln!(
            "PUBLICATION_PROBE tick={} event_leave_us={} seed_sync_us={} movie_us={} \
             particles_us={} poses_us={} actors_us={} snapshot_rest_us={} audio_clone_us={} \
             snapshot_digest_us={} seeded_digest_us={} last_digest_us={} history_us={}",
            self.tick,
            event_leave,
            seed_sync,
            movie,
            particles,
            poses,
            actors,
            snapshot_rest,
            audio_clone,
            snapshot_digest,
            seeded_digest,
            last_digest,
            history,
        );
    }
}

/// A direct trigger-entry reconstruction may need the field map's completed
/// script-0 visibility, but that setup happened before the event's tick zero.
/// This is a host-policy bound, not an authored game duration. A pass
/// that does not finish inside it is refused rather than partially inherited.
const ENTRY_FIELD_SETUP_RUN_LIMIT: u32 = 64;

enum EntryVisibilityReconstruction {
    Complete {
        visibility: crate::background::BackgroundVisibility,
        runs: u32,
    },
    Refused(&'static str),
}

fn drain_entry_setup_starts(
    interpreter: &mut Interpreter,
    world: &mut World,
    assets: &mut dyn EventAssets,
) -> io::Result<()> {
    for start in std::mem::take(&mut world.pending_script_starts) {
        let mut host = WorldHost {
            world: &mut *world,
            assets: &mut *assets,
        };
        interpreter.set_script_number(
            &mut host,
            start.mode,
            start.script,
            start.character,
            start.variant,
            0.0,
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Rate
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TickRate {
    pub numerator: u32,
    pub denominator: u32,
}

impl Default for TickRate {
    fn default() -> Self {
        Self {
            numerator: 60,
            denominator: 1,
        }
    }
}

impl TickRate {
    /// The nanosecond deadline of tick `n`, rounded up, in active session time.
    pub fn deadline_nanos(self, tick: u64) -> u128 {
        let numerator = u128::from(tick)
            .saturating_mul(1_000_000_000)
            .saturating_mul(u128::from(self.denominator));
        let denominator = u128::from(self.numerator.max(1));
        numerator.div_ceil(denominator)
    }
}

// ---------------------------------------------------------------------------
// Execution order
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RunPhase {
    /// Latch the sync count for this Run.
    Sync,

    /// The scene's game-mode transition, at level 2 before the scene's
    /// before-step.
    BattleScene,

    EquipmentEffects,

    Script,

    Background,

    Actors,

    Camera,

    PrimitiveAnimation,

    Message,
    /// The fade manager's three ordered slots.
    Fade,
    /// The sound object's run, after Message/Fade and before shared resources.
    /// Scene pause skips this EE controller, while credited IOP work continues.
    Sound,
    /// The scene's after-step tail: shared model development, including while
    /// paused.
    ModelResources,
    Movie,
    CampTask,
    DynamicsParticles,
    CameraTasks,
    SourceMatrices,
    AutoFocus,
    /// The battle main task, after the scene's after-step managers at level 3.
    BattleMain,
    /// The game task, inserted directly after the scene's after-step at
    /// level 3.
    FieldControl,
    /// Independent vibration task, after model resources even on scene hold.
    Vibration,
    /// Formation's independent task uses the default level 3 and owns its timer.
    FormationPause,
    /// Independent level4 PRS, confusion and myopia tasks, each with its own pause gate.
    BattleVisuals,
    /// The character tail effects own the default level 9 task.
    CharacterTails,
    /// The map tree's projector manager, a level-9 task.
    Projectors,
    /// The object kicker's view and occlusion culling (level 10, after the
    /// camera). It keeps running while the scene is paused, as the picture
    /// does.
    ViewCulling,
    /// The modifier manager's level-11 tasks: wave modifiers' preparation.
    Modifiers,
    /// The character display manager (level 12), which keeps running while
    /// the scene is paused.
    CharaDisp,
    /// Myopia cure emitter's level12 task continues while the scene is paused.
    BattleVisualTail,
    /// Copy the dynamic presentation inputs into a `TickSnapshot`.
    Publication,
    /// Main/sub animation and script markers, before camera capture.
    ActorAnimation,
}

/// What ends or pauses an Event Skip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventSkipBarrier {
    /// No event holds control any more.
    ControlReturned,
    Battle,
    /// A dialogue choice waits for the player.
    Choice,
    /// A window the player answers is open.
    Window,
}

impl RunPhase {
    /// Which of the three per-Run budget rows this phase is
    /// charged to.
    ///
    /// The map is total: every phase belongs to exactly one stage, so
    /// [`crate::timing::RunTimer`] partitions the phase walk and no phase's
    /// wall time is charged twice or dropped. Character animation and the
    /// manager walk contribute separate intervals to AnimationDynamics.
    pub fn stage(self) -> RunStage {
        match self {
            Self::Sync
            | Self::BattleScene
            | Self::EquipmentEffects
            | Self::Script
            | Self::Background
            | Self::Camera
            | Self::PrimitiveAnimation
            | Self::Message
            | Self::Fade
            | Self::Sound
            | Self::Movie
            | Self::CampTask
            | Self::CameraTasks
            | Self::SourceMatrices
            | Self::AutoFocus
            | Self::ModelResources
            | Self::BattleMain
            | Self::FieldControl
            | Self::Vibration
            | Self::FormationPause
            | Self::BattleVisuals
            | Self::CharacterTails
            | Self::Projectors
            | Self::ViewCulling
            | Self::Modifiers
            | Self::CharaDisp
            | Self::BattleVisualTail => RunStage::ScriptWorld,
            Self::ActorAnimation | Self::Actors | Self::DynamicsParticles => {
                RunStage::AnimationDynamics
            }
            Self::Publication => RunStage::Publication,
        }
    }

    /// The phase keeps running while the scene is paused; every other
    /// gameplay phase skips its Run.
    #[must_use]
    pub fn runs_while_held(self) -> bool {
        matches!(
            self,
            Self::Sync
                | Self::EquipmentEffects
                | Self::Movie
                | Self::ModelResources
                | Self::Vibration
                | Self::FormationPause
                | Self::BattleVisuals
                | Self::CharacterTails
                | Self::ViewCulling
                | Self::SourceMatrices
                | Self::CharaDisp
                | Self::BattleVisualTail
                | Self::Publication
        )
    }
}

/// The Run order, walked by index.
pub const RUN_ORDER: [RunPhase; 31] = [
    RunPhase::Sync,
    RunPhase::BattleScene,
    RunPhase::EquipmentEffects,
    RunPhase::PrimitiveAnimation,
    RunPhase::Script,
    RunPhase::ActorAnimation,
    RunPhase::Camera,
    RunPhase::Background,
    RunPhase::Actors,
    RunPhase::Message,
    RunPhase::Fade,
    RunPhase::Sound,
    RunPhase::Movie,
    RunPhase::ModelResources,
    RunPhase::CampTask,
    RunPhase::BattleMain,
    RunPhase::FieldControl,
    RunPhase::FormationPause,
    RunPhase::BattleVisuals,
    RunPhase::DynamicsParticles,
    RunPhase::CameraTasks,
    RunPhase::Projectors,
    RunPhase::Vibration,
    RunPhase::CharacterTails,
    RunPhase::ViewCulling,
    RunPhase::SourceMatrices,
    RunPhase::Modifiers,
    RunPhase::CharaDisp,
    RunPhase::BattleVisualTail,
    RunPhase::AutoFocus,
    RunPhase::Publication,
];

// ---------------------------------------------------------------------------
// Prepared event
// ---------------------------------------------------------------------------

/// Cache identity. Plan section 3: "Include source revision, game build,
/// semantic version and prepared-layout/compiler version in cache identity."
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PreparedIdentity {
    /// The `AssetSource` revision this was prepared against.
    pub source_revision: String,
    pub build: GameBuild,
    /// This crate's semantic version.
    #[serde_as(as = "crate::snapshot::StaticStr")]
    pub semantic_version: crate::snapshot::StaticName,
    /// The prepared-layout version, bumped whenever the shape of
    /// [`Dependencies`] or [`TickSnapshot`] changes.
    pub layout_version: u32,
}

// Kept object visibility is part of each immutable published pose.
pub const LAYOUT_VERSION: u32 = 17;

/// Which script a session starts.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EventEntry {
    pub file: i32,
    pub script: u32,

    pub mode: u8,

    pub schedule_percent: f32,
}

/// A dependency the discovery walk found, with the operand that named it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct DependencyRef {
    pub opcode: u8,
    /// The literal operand value.
    pub value: u32,
    /// The disk file the value resolves to, when a loader formula reaches one.
    pub disk: Option<DiskIndex>,
}

/// Everything a session needs loaded before it plays.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Dependencies {
    pub maps: Vec<DependencyRef>,

    pub characters: Vec<DependencyRef>,

    pub animations: Vec<DependencyRef>,

    pub scripts: Vec<(u8, u32)>,

    pub event_files: Vec<i32>,
}

/// What the bounded discovery walk did, and what it refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DiscoveryReport {
    pub scripts_walked: usize,
    pub bytes_walked: usize,
    pub commands_walked: usize,
    /// Operands the walk could not resolve because they are dynamic — an
    /// argument bit `0x80` event-value indirection, or a non-literal model
    /// index. Anything a manifest misses becomes in-play buffering, so each
    /// one is named rather than skipped.
    pub unresolved: Vec<DependencyRef>,
    /// True when a bound stopped the walk before it ran out of references.
    pub truncated: bool,
}

/// Bounds on discovery, carried as configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiscoveryLimits {
    pub scripts: usize,
    pub bytes: usize,
    pub commands: usize,
}

impl Default for DiscoveryLimits {
    fn default() -> Self {
        Self {
            scripts: 64,
            bytes: 4 * 1024 * 1024,
            commands: 1 << 20,
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct NestedScript {
    pub file: Option<i32>,
    /// The displayed map a mode-3 start resolves in; `None` for other modes.
    pub map: Option<u32>,
    pub mode: u8,
    pub script: u32,
}

/// An immutable prepared event.
#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PreparedEvent {
    pub identity: PreparedIdentity,
    pub entry: EventEntry,
    /// The entry script's `EVD` payload.
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub payload: Arc<[u8]>,
    pub dependencies: Dependencies,
    pub discovery: DiscoveryReport,
    pub diagnostics: Vec<DiagnosticEvent>,
}

impl PreparedEvent {
    pub fn add_map_dependency(&mut self, map: u32) {
        if self
            .dependencies
            .maps
            .iter()
            .any(|entry| entry.opcode == 0x40 && entry.value == map)
        {
            return;
        }

        let disk = (map < lycoris_formats::catalog::MAP_ID_LIMIT)
            .then(|| DiskIndex(lycoris_formats::catalog::MAP_BASE + map));
        self.dependencies.maps.push(DependencyRef {
            opcode: 0x40,
            value: map,
            disk,
        });
    }

    pub fn discover(
        identity: PreparedIdentity,
        entry: EventEntry,
        payload: Arc<[u8]>,
        limits: DiscoveryLimits,
        mut resolve: impl FnMut(u8, u32) -> Option<Arc<[u8]>>,
    ) -> io::Result<Self> {
        Self::discover_with_maps(identity, entry, payload, limits, |_, mode, script| {
            Ok(resolve(mode, script))
        })
    }

    pub fn discover_with_maps(
        identity: PreparedIdentity,
        entry: EventEntry,
        payload: Arc<[u8]>,
        limits: DiscoveryLimits,
        mut resolve: impl FnMut(Option<u32>, u8, u32) -> io::Result<Option<Arc<[u8]>>>,
    ) -> io::Result<Self> {
        Self::discover_with_files(identity, entry, payload, limits, |nested| {
            if nested.file.is_some() {
                return Ok(None);
            }
            resolve(nested.map, nested.mode, nested.script)
        })
    }

    pub fn discover_with_files(
        identity: PreparedIdentity,
        entry: EventEntry,
        payload: Arc<[u8]>,
        limits: DiscoveryLimits,
        mut resolve: impl FnMut(NestedScript) -> io::Result<Option<Arc<[u8]>>>,
    ) -> io::Result<Self> {
        let mut dependencies = Dependencies::default();
        let mut report = DiscoveryReport::default();
        let mut diagnostics = Vec::new();
        let initial = NestedScript {
            file: None,
            map: None,
            mode: entry.mode,
            script: entry.script,
        };
        let mut pending = vec![(initial, Arc::clone(&payload))];
        let mut seen = vec![initial];
        let mut map_starts = BTreeSet::new();
        while let Some((
            NestedScript {
                file,
                map,
                mode,
                script: number,
            },
            bytes,
        )) = pending.pop()
        {
            if report.scripts_walked >= limits.scripts
                || report.bytes_walked.saturating_add(bytes.len()) > limits.bytes
            {
                report.truncated = true;
                break;
            }
            report.scripts_walked += 1;
            report.bytes_walked = report.bytes_walked.saturating_add(bytes.len());
            let parsed = match Script::parse_slice(&bytes, limits.bytes, 65535) {
                Ok(parsed) => parsed,
                Err(error) => {
                    diagnostics.push(diagnostic(
                        identity.build,
                        Severity::Warning,
                        "session.prepare.script_unreadable",
                        format!("mode {mode} script {number} could not be decoded: {error}"),
                        None,
                    ));
                    continue;
                }
            };
            let script = parsed.script;
            let end = script.payload().len();
            let mut offset = ENTRY_OFFSET;
            let mut references = Vec::new();

            let mut current_file = file;
            while offset < end {
                if report.commands_walked >= limits.commands {
                    report.truncated = true;
                    break;
                }
                let Ok(instruction) = script.instruction(offset) else {
                    break;
                };
                let Ok(command) = DecodedCommand::from_instruction(&instruction) else {
                    break;
                };
                report.commands_walked += 1;
                // The script step never tests the count:
                // stream-reading handlers see the words a short count leaves
                // out, while the walk still advances by the declared count.
                let view = command.reading_stream(
                    script.payload(),
                    crate::commands::flow::stream_words(command.opcode),
                );
                collect(
                    &view,
                    &mut dependencies,
                    &mut report,
                    identity.build,
                    map,
                    &mut current_file,
                    &mut references,
                    &mut map_starts,
                );
                let next = command.ordinary_next();
                if next <= offset {
                    break;
                }
                offset = next;
            }
            // Conditions and branch order cannot narrow a static manifest.
            // Cross the known literal map candidates with every mode-3 start;
            // script numbers from two different maps must never alias in seen.
            dependencies.maps.sort_unstable();
            dependencies.maps.dedup();
            references.sort_unstable();
            references.dedup();
            // Stream this product: malformed scripts can name many maps and
            // starts, but at most the script budget may be resolved/queued.
            let map_references = dependencies.maps.iter().flat_map(|reference| {
                map_starts.iter().map(move |&script| NestedScript {
                    file: None,
                    map: Some(reference.value),
                    mode: 3,
                    script,
                })
            });
            for key in references.into_iter().chain(map_references) {
                if seen.contains(&key) {
                    continue;
                }
                if seen.len() >= limits.scripts {
                    report.truncated = true;
                    break;
                }
                seen.push(key);
                let result = resolve(key);
                match result {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
                    Ok(Some(bytes)) => {
                        let held = pending.iter().fold(report.bytes_walked, |sum, (_, bytes)| {
                            sum.saturating_add(bytes.len())
                        });
                        if held.saturating_add(bytes.len()) > limits.bytes {
                            report.truncated = true;
                            continue;
                        }
                        pending.push((key, bytes));
                    }
                    missing => {
                        report.unresolved.push(DependencyRef {
                            opcode: 0x04,
                            value: key.script,
                            disk: None,
                        });
                        let reason = match missing {
                            Err(error) => error.to_string(),
                            _ => "no payload".to_owned(),
                        };
                        diagnostics.push(diagnostic(
                            identity.build,
                            Severity::Warning,
                            "session.prepare.script_unavailable",
                            format!(
                                "file {:?}, map {:?}, mode {}, script {}: {reason}",
                                key.file, key.map, key.mode, key.script
                            ),
                            Some(0x04),
                        ));
                    }
                }
            }
        }
        dependencies.maps.sort_unstable();
        dependencies.maps.dedup();
        dependencies.characters.sort_unstable();
        dependencies.characters.dedup();
        dependencies.animations.sort_unstable();
        dependencies.animations.dedup();
        dependencies.scripts.sort_unstable();
        dependencies.scripts.dedup();
        dependencies.event_files.sort_unstable();
        dependencies.event_files.dedup();
        report.unresolved.sort_unstable();
        report.unresolved.dedup();
        Ok(Self {
            identity,
            entry,
            payload,
            dependencies,
            discovery: report,
            diagnostics,
        })
    }
}

fn diagnostic(
    build: GameBuild,
    severity: Severity,
    code: &str,
    message: String,
    opcode: Option<u8>,
) -> DiagnosticEvent {
    DiagnosticEvent {
        severity,
        code: code.to_owned(),
        message,
        build,
        source: None,
        event: None,
        script: None,
        opcode,
        tick: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn collect(
    command: &DecodedCommand,
    dependencies: &mut Dependencies,
    report: &mut DiscoveryReport,
    build: GameBuild,
    map: Option<u32>,
    current_file: &mut Option<i32>,
    references: &mut Vec<NestedScript>,
    map_starts: &mut BTreeSet<u32>,
) {
    match command.opcode {
        // Command 0x40: argument bit 7 reads the map number out of an event
        // value, so the operand is not a literal and cannot be pre-resolved.
        0x40 => {
            let Some(word) = command.operands.first().copied() else {
                return;
            };
            let value = word & 0xffff;
            let entry = DependencyRef {
                opcode: 0x40,
                value,
                disk: (value < lycoris_formats::catalog::MAP_ID_LIMIT)
                    .then(|| DiskIndex(lycoris_formats::catalog::MAP_BASE + value)),
            };
            if command.argument & 0x80 != 0 {
                report.unresolved.push(entry);
            } else {
                dependencies.maps.push(entry);
            }
        }
        // The countdown's start, parameters and frame-in carry no actor
        // operand, but its factory (in every build) always loads character
        // 4174 MODEL1; catalog bands are build-independent.
        0x1b => {
            if command.operands.first().is_some_and(|word| {
                word & 0xffff == u32::from(crate::combat::countdown::WINDOW)
                    && matches!(word >> 16, 1 | 7 | 11)
            }) {
                let character = crate::combat::countdown::CHARACTER;
                dependencies.characters.push(DependencyRef {
                    opcode: 0x1b,
                    value: character,
                    disk: crate::placement::character_file(character, build).map(|file| file.disk),
                });
            }
        }
        // Command 0x20: the character word is present only when argument bit 0 is
        // set; otherwise the target is the slot's default, which is runtime
        // state and not discoverable here.
        0x20 => {
            if command.argument & 1 == 0 {
                report.unresolved.push(DependencyRef {
                    opcode: 0x20,
                    value: 0,
                    disk: None,
                });
                return;
            }
            let Some(word) = command.operands.first().copied() else {
                return;
            };
            let entity = word & 0xffff;
            // 9900 and above are abstraction codes resolved from party or talk
            // state at run time.
            if entity >= 9900 {
                report.unresolved.push(DependencyRef {
                    opcode: 0x20,
                    value: entity,
                    disk: None,
                });
                return;
            }
            dependencies.characters.push(DependencyRef {
                opcode: 0x20,
                value: entity,
                disk: crate::placement::character_file(entity, build).map(|file| file.disk),
            });
        }
        0x23 => {
            // The behaviour word comes first and the animation word second
            // (`World::animation`'s corpus reading), so the dependency is the
            // word *after* the optional character selector.
            let index = usize::from(command.argument & 1) + 1;
            if let Some(word) = command.operands.get(index).copied() {
                dependencies.animations.push(DependencyRef {
                    opcode: 0x23,
                    value: word,
                    disk: None,
                });
            }
        }

        0x06 => {
            let Ok(decoded) = crate::commands::flow::command_06(command) else {
                return;
            };
            // A literal zero id queues nothing.
            if decoded.id == 0 {
                *current_file = None;
                return;
            }
            dependencies.event_files.push(decoded.id);
            *current_file = Some(decoded.id);
        }

        0x42 | 0x44 => {
            let enabled = if command.opcode == 0x42 {
                command.argument & 2 != 0
            } else {
                command.argument & 0x20 != 0
            };
            if enabled {
                map_starts.insert(0);
            }
        }
        0x01 | 0x04 => {
            let Ok(decoded) = crate::commands::flow::start_script(command) else {
                return;
            };
            let key = (decoded.mode, u32::from(decoded.script));
            dependencies.scripts.push(key);
            if key.0 == 3 {
                // The source map is not the displayed map at execution: this
                // script or another slot can change it before the start runs.
                // Every literal mode-3 start therefore crosses all discovered
                // map candidates, including candidates discovered later.
                map_starts.insert(key.1);
                // An unknown displayed map remains a named unresolved start;
                // known literal candidates are also queued by the outer walk.
                if map.is_none() {
                    report.unresolved.push(DependencyRef {
                        opcode: command.opcode,
                        value: key.1,
                        disk: None,
                    });
                }
            } else {
                references.push(NestedScript {
                    // Mode 1 is "the loaded event file"; every other mode
                    // addresses person data, which no file selects.
                    file: if key.0 == 1 { *current_file } else { None },
                    map: None,
                    mode: key.0,
                    script: key.1,
                });
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Publication
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SubAnimationPresentation {
    /// The sub-animation's clip word, `(slot << 24) | index`.
    pub clip_word: u32,
    /// The clip, addressed the way [`ActorPresentation::animation_clip`] is.
    pub clip: Option<ClipAddress>,

    pub counter: f32,
    /// The frame the second controller was actually evaluated at this
    /// Run.
    pub frame: f32,

    pub start_frame: f32,
    pub end_frame: f32,
    /// The play speed.
    pub play_speed: f32,
    /// The repeat count; `-1` repeats for ever.
    pub repeats: i32,
    /// Rows of the main clip's pose the second controller won this Run.
    pub tracks: usize,
    /// Lanes it won.
    pub lanes: usize,
    /// Rows it could not reach because no main-clip track carries the name.
    pub unbound_tracks: usize,
    /// Arms since this actor was created.
    pub serial: u64,
}

/// One drawable model node's effective programmable colour/alpha rate.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodeColourRatePresentation {
    pub node: u32,
    pub value: [f32; 4],
}

/// One attached SPF palette animation's live state, identified by its
/// owning FSS mesh and FPS record address. Duplicate IDs remain independent.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodePaletteMorphPresentation {
    pub mesh: crate::animation_colour::ColourObjectId,
    pub segment_offset: usize,
    pub record_offset: usize,
    pub slot: i32,
    pub id: u32,
    pub variant: i16,
    pub value: f32,
}

/// One attached FPS/IDOM modifier's kept live field, preserving the game's
/// attachment order and record identity for duplicate slots and names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NodeTextureModifierPresentation {
    pub mesh: crate::animation_colour::ColourObjectId,
    pub segment_offset: usize,
    pub record_offset: usize,
    pub slot: i32,
    pub id: u32,
    pub name: [u32; 2],
    pub initial: crate::animation_texture_modifier::TextureModifierValue,
    pub value: crate::animation_texture_modifier::TextureModifierValue,
}

fn fold_texture_modifier_value(
    value: crate::animation_texture_modifier::TextureModifierValue,
    fold: &mut impl FnMut(u32),
) {
    use crate::animation_texture_modifier::TextureModifierValue;
    match value {
        TextureModifierValue::Scroll { counters } => {
            fold(0);
            for counter in counters {
                fold(counter as u32);
            }
        }
        TextureModifierValue::Order { frame } => {
            fold(1);
            fold(frame as u32);
        }
        TextureModifierValue::Palette {
            parameter_bits,
            variant,
        } => {
            fold(2);
            fold(parameter_bits);
            fold(variant as u32);
        }
        TextureModifierValue::UvShift { lanes } => {
            fold(3);
            for lane in lanes {
                fold(lane);
            }
        }
    }
}

/// One actor's dynamic presentation inputs.
///
/// Plan section 3: "Publish only dynamic presentation inputs; reference
/// immutable assets." The entity id and disk file are references; no package
/// bytes, no hierarchy and no material state cross this boundary.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActorPresentation {
    pub id: ActorId,
    pub object_registration: u64,
    pub shadows: crate::animation_shadow::ShadowPublication,
    pub character: u32,
    pub variant: u8,
    pub file: Option<DiskIndex>,

    pub modelling_selector: Option<u8>,
    pub placement: Placement,
    pub rotate_target: Option<Posture>,

    pub visible: bool,

    pub camera_alpha: f32,

    pub node_visibility: Vec<NodeVisibilityPresentation>,
    pub data_attached: bool,
    /// The animation counter, in clip frames.
    pub animation_counter: f32,
    /// `|T|` while a complement blend is running, zero otherwise.
    pub animation_blend: f32,
    /// The running clip index, when one is running.
    pub animation_index: Option<u32>,
    /// Increments on every switch that stamped a complement point, so a
    /// presentation layer knows when to re-stamp its own snapshot.
    pub animation_serial: u64,
    /// The clip the animation stage is actually playing, addressed:
    /// `<entity disk>#<kind>.<entry>/<index * 2>`.
    pub animation_clip: Option<ClipAddress>,
    /// Switches this actor has taken.
    pub animation_switches: u64,
    /// Switches whose `T` was non-zero, so a complement point was stamped and a
    /// blend ran.
    pub animation_blends: u64,
    /// Blocks parked in the ring and not yet taken.
    pub animation_parked: usize,

    pub sub_animation: Option<SubAnimationPresentation>,

    pub root_delta: [f32; 3],
    /// The parent actor, when this one is attached to a character bone.
    pub parent: Option<ActorId>,

    pub head_look: HeadLookPresentation,

    pub eye_uv: Option<crate::head_look::eye::EyeUvOutput>,

    pub move_state: u16,
    pub move_index: i16,
    pub move_remaining: f32,

    pub floor_follow: bool,
    pub collision_attribute: u32,
    pub floor_height: f32,

    pub dynamics_managers: usize,
    pub dynamics_joints: usize,
    pub dynamics_overrides: usize,
    pub dynamics_applied: usize,
    /// The last request each face sub-system received.
    pub face: FaceState,
    /// The model's wave modifier grids, as this Run's apply step writes them.
    pub waves: Vec<crate::wave_modifier::WavePresentation>,
    /// The model's lens-flare elements, with their flare streaks.
    #[serde_as(as = "crate::snapshot::Shared")]
    pub lens_flares: Arc<[crate::lens_flare::LensFlarePresentation]>,

    pub palette_morph: lycoris_formats::palette_morph::LiveParameters,

    pub colour_rate: [f32; 4],
    /// Named command 0x32 rows by concatenated FSS ordinal. Each value is the
    /// complete rate for that object, including inherited unnamed plays.
    pub node_colour_rates: Vec<NodeColourRatePresentation>,
    /// Final local scale of nodes reached by command 0x32 Scale.
    pub node_scales: Vec<NodeScalePresentation>,
    /// Exact per-mesh SPF palette records after SAF and AutoRate writes.
    pub node_palette_morphs: Vec<NodePaletteMorphPresentation>,
    /// Selected-model texture scroll, order, palette and UV modifier fields.
    pub texture_modifiers: Vec<NodeTextureModifierPresentation>,

    pub bustup_camera: Option<u8>,

    pub clone_of: Option<ActorId>,

    pub scissor: Option<[i32; 4]>,

    pub fog: bool,
}

/// Ordinary model handler camera ownership. Attaching the data binds only
/// objects with authored SSF +0x8C bit 0; a clone inherits the camera pointer,
/// while its renderer constructor clears the low three bucket bits instead of
/// copying the source's.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum ModelCameraBinding {
    Attached,
    Inherited,
}

impl ModelCameraBinding {
    #[must_use]
    pub fn sets_screen_bucket(self) -> bool {
        self == Self::Attached
    }
}

impl ActorPresentation {
    /// Derived from the kept handler/clone lifetime; no additional mutable
    /// state is needed. SC2D's bustup_camera remains an independent context.
    #[must_use]
    pub fn model_camera_binding(&self) -> Option<ModelCameraBinding> {
        self.data_attached.then_some(if self.clone_of.is_some() {
            ModelCameraBinding::Inherited
        } else {
            ModelCameraBinding::Attached
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodeVisibilityPresentation {
    pub node: u32,
    pub value: f32,
    /// `None` for a gated row (hidden below 0.5). `Some` for an ungated object
    /// the handler's visibility set wrote: its sticky object-flag bit 0x40,
    /// while `value` is the visibility its gated children still inherit.
    pub hidden_6c_40: Option<bool>,
}

/// An actor's visibility rows: the auto-rate visibility channels (gated),
/// then each ungated object holding a forced object-flag bit 0x40.
fn node_visibility_rows(actor: &crate::actors::Actor) -> Vec<NodeVisibilityPresentation> {
    let fields = |node: u32| actor.animation.applied.object_fields(node as usize);
    let channels = actor.auto_rate.node_visibilities();
    let mut rows = channels
        .iter()
        .map(|channel| NodeVisibilityPresentation {
            node: channel.node,
            value: fields(channel.node)
                .and_then(|fields| fields.visibility_200)
                .unwrap_or(channel.value),
            hidden_6c_40: None,
        })
        .collect::<Vec<_>>();
    let nodes = actor
        .animation
        .colours
        .as_ref()
        .map_or(0, |model| model.layout.nodes.len());
    for node in 0..nodes as u32 {
        let Some(values) = fields(node) else {
            continue;
        };
        let (Some(hidden), Some(value)) = (values.hidden_6c_40, values.visibility_200) else {
            continue;
        };
        if values.visibility_gate_6c == Some(true)
            || channels.iter().any(|channel| channel.node == node)
        {
            continue;
        }
        rows.push(NodeVisibilityPresentation {
            node,
            value,
            hidden_6c_40: Some(hidden),
        });
    }
    rows
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodeScalePresentation {
    pub node: u32,
    pub value: [f32; 3],
}

/// The particle half of a snapshot.
///
/// One row per Run, not per emitter: every emitter's emission precedes every
/// engine's integration, so births and deaths are properties of the tick. The
/// per-element rows are
/// [`TickSnapshot::sprites`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ParticlePresentation {
    pub emitters: usize,

    pub engines: usize,
    /// Live pool slots across every engine.
    pub live: usize,
    /// Slot claims, drops and deaths this Run.
    pub births: usize,
    pub dropped: usize,
    pub deaths: usize,
    /// Draws each generator consumed this Run - the two random streams, counted
    /// so a replay that diverges says which one moved.
    pub fast_draws: usize,
    pub knuth_draws: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HeadLookPresentation {
    /// Bit 0 IK, bit 1 ease, bit 2 a capture is armed.
    pub flags: u8,
    /// The offset-applied unclamped pair.
    pub raw: [f32; 2],
    /// The clamped pair the ease aims at.
    pub target: [f32; 2],
    /// What the IK turns the chain by.
    pub current: [f32; 2],
    /// The two independent per-axis frame counters.
    pub counters: [f32; 2],
    /// The stored capture duration.
    pub duration: f32,
    /// The character option's gaze pair.
    pub gaze: [f32; 2],
    /// Joint rotations the solve produced this Run.
    pub joints: usize,

    pub chain: Option<LookChain>,

    pub copied_chain: Option<CopiedLookChain>,
}

/// The master's solved local quaternions in nearest-first LOOK parent order.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CopiedLookChain {
    pub len: u8,
    pub rotations: [[f32; 4]; crate::head_look::MAX_JOINTS],
}

impl CopiedLookChain {
    pub fn from_output(output: &crate::head_look::HeadLookOutput) -> Self {
        let mut rotations = [[0.0, 0.0, 0.0, 1.0]; crate::head_look::MAX_JOINTS];
        for (slot, joint) in rotations.iter_mut().zip(output.joints()) {
            *slot = joint.rotation;
        }
        Self {
            len: output.joints().len() as u8,
            rotations,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LookChain {
    pub joints: u8,
    pub weights: [f32; crate::head_look::MAX_JOINTS],
    pub axis_z: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PublishedTrack {
    pub name: [u8; TRACK_NAME_BYTES],
    pub pose: TrackPose,
}

impl PublishedTrack {
    /// The NUL-trimmed name.
    pub fn name(&self) -> &[u8] {
        let end = self
            .name
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(self.name.len());
        self.name.get(..end).unwrap_or(&[])
    }
}

/// One actor's published track rows, immutable and shared.
///
/// A page is built once, hashed once, and from then on only read through an
/// `Arc`, as for [`crate::history::TickLease`]: a Run that finds an actor's
/// rows unchanged republishes the same page, so kept ticks may share one
/// and none can be disturbed later. The cached [`PosePage::digest`] keeps
/// publication cheap. The encoding is a track's sixteen name bytes, a presence
/// mask over [`crate::animation_driver::TRACK_POSE_LANES`] and the present
/// lanes' bit patterns, so "absent" and "sampled to exactly zero" differ.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PosePage {
    tracks: Vec<PublishedTrack>,
    morph_writes: Vec<crate::animation_driver::TrackMorphWrite>,
    local_transforms: Vec<PublishedLocalTransform>,
    rgba_modifiers: Vec<PublishedRgbaModifier>,
    object_visibilities: Vec<PublishedObjectVisibility>,
    digest: [u8; 32],
}

/// Hierarchy object channels kept between controller stores. Setting the
/// SAF values skips apply-once entries after the controller has applied them;
/// that is a no-store, not a restoration of the model's authored transform.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PublishedLocalTransform {
    pub object: crate::animation_colour::ColourObjectId,
    pub name: [u8; TRACK_NAME_BYTES],
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

/// Kept IDOM kind-6 multiplier, independent of the current SAF write list.
/// Both identities refer to the selected model's exact FSS objects.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PublishedRgbaModifier {
    pub mesh: crate::animation_colour::ColourObjectId,
    pub modifier: crate::animation_colour::ColourObjectId,
    pub value: [f32; 4],
}

/// A hierarchy object's visibility, kept independently of the current SAF
/// write list and keyed by exact selected-model identity.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PublishedObjectVisibility {
    pub object: crate::animation_colour::ColourObjectId,
    pub name: [u8; TRACK_NAME_BYTES],
    pub value: f32,
}

/// The presence mask is at most two `u32` words, so a lane can never fall
/// outside it. The second word is written **only** when a lane above 31 is
/// present ([`PosePage::build`]), so a track that drives none of them hashes
/// exactly the bytes it hashed while the mask was a single word.
const _: () = assert!(crate::animation_driver::TRACK_POSE_LANES <= 64);

impl PosePage {
    /// Build one page and its digest. `scratch` is the caller's reusable
    /// encoding buffer, so a warm session allocates nothing for the hash.
    fn build(
        tracks: Vec<PublishedTrack>,
        morph_writes: Vec<crate::animation_driver::TrackMorphWrite>,
        scratch: &mut Vec<u8>,
    ) -> Self {
        Self::build_with_locals(tracks, morph_writes, Vec::new(), scratch)
    }

    fn build_with_locals(
        tracks: Vec<PublishedTrack>,
        morph_writes: Vec<crate::animation_driver::TrackMorphWrite>,
        local_transforms: Vec<PublishedLocalTransform>,
        scratch: &mut Vec<u8>,
    ) -> Self {
        Self::build_retained(
            tracks,
            morph_writes,
            local_transforms,
            Vec::new(),
            Vec::new(),
            scratch,
        )
    }

    fn build_retained(
        tracks: Vec<PublishedTrack>,
        morph_writes: Vec<crate::animation_driver::TrackMorphWrite>,
        local_transforms: Vec<PublishedLocalTransform>,
        rgba_modifiers: Vec<PublishedRgbaModifier>,
        object_visibilities: Vec<PublishedObjectVisibility>,
        scratch: &mut Vec<u8>,
    ) -> Self {
        scratch.clear();
        scratch.extend_from_slice(&(tracks.len() as u32).to_le_bytes());
        for track in &tracks {
            scratch.extend_from_slice(&track.name);
            let lanes = track.pose.lanes();
            let mut mask = 0u64;
            for (bit, lane) in lanes.iter().enumerate() {
                if lane.is_some() {
                    mask |= 1u64 << bit;
                }
            }
            scratch.extend_from_slice(&(mask as u32).to_le_bytes());

            if mask >> 32 != 0 {
                scratch.extend_from_slice(&((mask >> 32) as u32).to_le_bytes());
            }
            for value in lanes.into_iter().flatten() {
                scratch.extend_from_slice(&value.to_bits().to_le_bytes());
            }
            if let Some(name) = track.pose.link_parent_name {
                scratch.push(26);
                scratch.extend_from_slice(&name);
            }
        }
        // Keep the historical page digest byte-for-byte stable when no morph
        // controller is present. When there are writes, fold their
        // control-list order and every field that selects the destination.
        if !morph_writes.is_empty() {
            scratch.extend_from_slice(&(morph_writes.len() as u32).to_le_bytes());
            for write in &morph_writes {
                scratch.extend_from_slice(&(write.track as u64).to_le_bytes());
                scratch.extend_from_slice(&(write.channel as u64).to_le_bytes());
                scratch.extend_from_slice(&write.target_id.to_le_bytes());
                scratch.extend_from_slice(&write.weight.to_bits().to_le_bytes());
            }
        }
        if !local_transforms.is_empty() {
            scratch.extend_from_slice(b"retained-local-transforms-v1\0");
            scratch.extend_from_slice(&(local_transforms.len() as u64).to_le_bytes());
            for local in &local_transforms {
                scratch.extend_from_slice(&(local.object.tree_offset as u64).to_le_bytes());
                scratch.extend_from_slice(&(local.object.node as u64).to_le_bytes());
                scratch.extend_from_slice(&local.name);
                for value in local
                    .position
                    .iter()
                    .chain(&local.rotation)
                    .chain(&local.scale)
                {
                    scratch.extend_from_slice(&value.to_bits().to_le_bytes());
                }
            }
        }
        if !rgba_modifiers.is_empty() {
            scratch.extend_from_slice(b"retained-rgba-modifiers-v1\0");
            scratch.extend_from_slice(&(rgba_modifiers.len() as u64).to_le_bytes());
            for row in &rgba_modifiers {
                for object in [row.mesh, row.modifier] {
                    scratch.extend_from_slice(&(object.tree_offset as u64).to_le_bytes());
                    scratch.extend_from_slice(&(object.node as u64).to_le_bytes());
                }
                for value in row.value {
                    scratch.extend_from_slice(&value.to_bits().to_le_bytes());
                }
            }
        }
        if !object_visibilities.is_empty() {
            scratch.extend_from_slice(b"retained-object-visibility-v1\0");
            scratch.extend_from_slice(&(object_visibilities.len() as u64).to_le_bytes());
            for row in &object_visibilities {
                scratch.extend_from_slice(&(row.object.tree_offset as u64).to_le_bytes());
                scratch.extend_from_slice(&(row.object.node as u64).to_le_bytes());
                scratch.extend_from_slice(&row.name);
                scratch.extend_from_slice(&row.value.to_bits().to_le_bytes());
            }
        }
        let mut hasher = lycoris_core::digest::Digest::new();
        hasher.update(scratch);
        Self {
            tracks,
            morph_writes,
            local_transforms,
            rgba_modifiers,
            object_visibilities,
            digest: hasher.finish(),
        }
    }

    /// One page outside a session: the publication path builds its own through
    /// [`PublicationCache`], so this is for callers that assemble a snapshot
    /// directly — tests, and a report that republishes rows it already holds.
    pub fn shared(tracks: Vec<PublishedTrack>) -> Arc<Self> {
        Self::shared_with_morphs(tracks, Vec::new())
    }

    /// Build an immutable page carrying the FAS morph sidecar as well as rows.
    pub fn shared_with_morphs(
        tracks: Vec<PublishedTrack>,
        morph_writes: Vec<crate::animation_driver::TrackMorphWrite>,
    ) -> Arc<Self> {
        let mut scratch = Vec::new();
        Arc::new(Self::build(tracks, morph_writes, &mut scratch))
    }

    /// Republish a complete kept hierarchy together with its sampled rows.
    pub fn shared_with_local_transforms(
        tracks: Vec<PublishedTrack>,
        local_transforms: Vec<PublishedLocalTransform>,
    ) -> Arc<Self> {
        Arc::new(Self::build_with_locals(
            tracks,
            Vec::new(),
            local_transforms,
            &mut Vec::new(),
        ))
    }

    /// Build a complete kept RGBA sidecar for an independently supplied pose.
    pub fn shared_with_rgba_modifiers(
        tracks: Vec<PublishedTrack>,
        rgba_modifiers: Vec<PublishedRgbaModifier>,
    ) -> Arc<Self> {
        Arc::new(Self::build_retained(
            tracks,
            Vec::new(),
            Vec::new(),
            rgba_modifiers,
            Vec::new(),
            &mut Vec::new(),
        ))
    }

    /// Republish kept hierarchy visibility without requiring a sampled row.
    pub fn shared_with_object_visibilities(
        tracks: Vec<PublishedTrack>,
        object_visibilities: Vec<PublishedObjectVisibility>,
    ) -> Arc<Self> {
        Arc::new(Self::build_retained(
            tracks,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            object_visibilities,
            &mut Vec::new(),
        ))
    }

    pub fn object_visibilities(&self) -> &[PublishedObjectVisibility] {
        &self.object_visibilities
    }

    pub fn rgba_modifiers(&self) -> &[PublishedRgbaModifier] {
        &self.rgba_modifiers
    }

    pub fn tracks(&self) -> &[PublishedTrack] {
        &self.tracks
    }

    pub fn morph_writes(&self) -> &[crate::animation_driver::TrackMorphWrite] {
        &self.morph_writes
    }

    pub fn local_transforms(&self) -> &[PublishedLocalTransform] {
        &self.local_transforms
    }

    /// The page's own SHA-256, computed when the page was built.
    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    /// What one page costs, capacity-based like every other memory figure in
    /// this crate: the rows, the page itself and the `Arc` header the
    /// snapshot points at.
    pub fn retained_bytes(&self) -> usize {
        const ARC_HEADER: usize = 2 * std::mem::size_of::<usize>();
        std::mem::size_of::<Self>()
            + ARC_HEADER
            + self.tracks.capacity() * std::mem::size_of::<PublishedTrack>()
            + self.morph_writes.capacity()
                * std::mem::size_of::<crate::animation_driver::TrackMorphWrite>()
            + self.local_transforms.capacity() * std::mem::size_of::<PublishedLocalTransform>()
            + self.rgba_modifiers.capacity() * std::mem::size_of::<PublishedRgbaModifier>()
            + self.object_visibilities.capacity() * std::mem::size_of::<PublishedObjectVisibility>()
    }
}

impl std::ops::Deref for PosePage {
    type Target = [PublishedTrack];
    fn deref(&self) -> &Self::Target {
        &self.tracks
    }
}

/// One actor's posed node state for one Run.
///
/// [`PublishedTrack::pose`] carries the same fields as
/// `lycoris_render::pose::NodePose` — whole position, rotation, scale, the
/// per-axis lanes kept separate, visibility and the colour
/// rate — so a consumer with the FSS tree binds names to nodes and applies each
/// row. The published form is per **track**, not per node, because the session
/// owns no tree and inventing a node index would be inventing a binding.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActorPosePresentation {
    pub actor: ActorId,
    pub clip: Option<ClipAddress>,
    /// The counter the pose was sampled at, negative inside a blend.
    pub frame: f32,
    /// `|T|` while the complement segment runs, zero otherwise.
    pub blend: f32,
    /// Channels the sampler refused — a named engine behaviour, never a parse
    /// failure.
    pub refusals: usize,
    /// Channels whose value came from the complement segment this Run.
    pub blended_channels: usize,

    pub unbound_channels: usize,
    /// Channels inside the complement region with no settled evaluation, which
    /// kept their ordinary sampled value.
    pub cut_channels: usize,
    /// The published rows, shared with every other tick whose rows are
    /// identical. It derefs to `&[PublishedTrack]`, so a consumer reads it
    /// exactly as it read the owned vector it replaces.
    #[serde_as(as = "crate::snapshot::Shared")]
    pub tracks: Arc<PosePage>,
    /// Persistent parent-link candidates, keyed by exact model object.
    /// They remain published when a later clip has no type-26 track.
    pub link_parents: Vec<PublishedLinkParent>,
    /// Kept target rolls by exact selected-model FSS identity.
    pub target_rolls: Vec<PublishedTargetRoll>,

    pub billboards: Vec<PublishedBillboardRotation>,
    /// Persistent model-object colours. Some(empty) still owns colour output:
    /// sampled rows must not be rebound by name when this owner is present.
    pub object_colours: Option<Vec<PublishedObjectColour>>,

    pub dynamics: Vec<PublishedDynamicsMatrix>,
    /// Rows the publication bound dropped. Zero on every shipped package this
    /// session reaches; non-zero would say the bound, not the package, decided
    /// what a renderer sees.
    pub truncated: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PublishedLinkParent {
    pub object: crate::animation_colour::ColourObjectId,
    pub node_name: [u8; TRACK_NAME_BYTES],
    pub candidates: Vec<[u8; TRACK_NAME_BYTES]>,
}

pub(crate) fn publish_link_parents(
    state: Option<&crate::animation_colour::ModelColourState>,
    applied: &crate::animation_driver::PoseSnapshot,
) -> Vec<PublishedLinkParent> {
    state
        .into_iter()
        .flat_map(|state| {
            applied
                .link_candidates()
                .filter_map(|(index, name, candidates)| {
                    let node = state.layout.nodes.get(index)?;
                    (node.name == name).then(|| PublishedLinkParent {
                        object: node.object,
                        node_name: name,
                        candidates: candidates.to_vec(),
                    })
                })
        })
        .collect()
}

/// One object's target roll, including a write kept across clips.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PublishedTargetRoll {
    pub object: crate::animation_colour::ColourObjectId,
    pub name: [u8; TRACK_NAME_BYTES],
    pub value: f32,
}

pub(crate) fn publish_target_rolls(
    state: Option<&crate::animation_colour::ModelColourState>,
    applied: &crate::animation_driver::PoseSnapshot,
) -> Vec<PublishedTargetRoll> {
    state
        .into_iter()
        .flat_map(|state| {
            state
                .layout
                .nodes
                .iter()
                .enumerate()
                .filter_map(|(index, node)| {
                    applied
                        .object_fields(index)?
                        .target_roll_214
                        .map(|value| PublishedTargetRoll {
                            object: node.object,
                            name: node.name,
                            value,
                        })
                })
        })
        .collect()
}
/// One ordinary renderer object's kept colour, keyed by source identity.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PublishedObjectColour {
    pub object: crate::animation_colour::ColourObjectId,
    pub name: [u8; TRACK_NAME_BYTES],
    pub value: [f32; 4],
    pub value_written: bool,
    /// The renderer's persistence flags bits 0..1; None retains the
    /// constructor state.
    pub persistence_flags_59d: Option<u8>,
}

pub(crate) fn publish_object_colours(
    state: Option<&crate::animation_colour::ModelColourState>,
) -> Option<Vec<PublishedObjectColour>> {
    state.map(|state| {
        state
            .layout
            .nodes
            .iter()
            .zip(state.values.renderers())
            .zip(&state.persistence_flags)
            .filter_map(|((node, value), persistence)| {
                let crate::animation_colour::ColourDestination::Mesh(object) = node.destination
                else {
                    return None;
                };
                (value.written || persistence.is_some()).then_some(PublishedObjectColour {
                    object,
                    name: node.name,
                    value: value.value,
                    value_written: value.written,
                    persistence_flags_59d: *persistence,
                })
            })
            .collect()
    })
}

/// One billboard node's final local quaternion for this Run.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PublishedBillboardRotation {
    pub node: u32,
    pub name: [u8; TRACK_NAME_BYTES],
    pub rotation: [f32; 4],
}

/// One connect-dynamics node's already-composed hierarchy output.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PublishedDynamicsMatrix {
    pub node: u32,
    /// The provider tree's sixteen-byte node identity, checked by the renderer.
    pub name: [u8; TRACK_NAME_BYTES],

    pub base: crate::dynamics::Matrix,

    pub world: crate::dynamics::Matrix,
}

/// The camera half of a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CameraPresentation {
    pub position: Vector3,
    pub target: Vector3,
    pub fov: f32,
    pub selected: Option<u32>,
    /// The live configuration byte's wide-display bit
    /// ([`crate::world::World::display_option`]) when this Run published: the
    /// aspect this picture is presented at, its viewport and its 2-D plane
    /// alike. It follows a host switch, a script's system parameter 0 store
    /// and the debug lens toggle from the Run that applies them, and a
    /// re-sent picture keeps the aspect it was drawn for. Not
    /// `CameraState::widescreen`, which only a camera frame refreshes.
    pub widescreen: bool,
    pub rail_busy: bool,
    /// Event flag 0, the event mode scripts hold for a cutscene's duration
    /// (config byte 2 bit 0), outside battles: when Fit to window's "Keep
    /// events in 16:9" eases bars in. Presentation only, not in the digest.
    #[serde(default)]
    pub event_framing: bool,
}

/// The message half of a snapshot, as the pre-runtime session published it.
///
/// [`TickSnapshot::message`] is the full `MessageSnapshot` the runtime owns;
/// this stays because the window list is what an overlay pass asks the *world*
/// for, and it is what the digest already covered.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MessagePresentation {
    pub open_windows: Vec<u32>,
    pub unresolved_commands: u64,
}

/// The map half of a snapshot.
///
/// Not `Eq`: [`MapPresentation::animation`] carries the map animation
/// counter, which is a float.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MapPresentation {
    pub displayed: Option<u32>,
    pub object_registration: u64,
    /// The base renderer persistence flags when this map resource's tree was
    /// created. Clearing every persistence flag per class follows creation,
    /// independently of animation sampling and later changes to the global
    /// persistence flag.
    pub renderer_constructor_flags_59d: Option<u8>,
    pub transition: Option<MapTransition>,
    /// The four slots as `(map, status)`.
    pub slots: [(u16, u16); 4],

    pub clock: crate::world::clock::WorldClock,
    pub background_owner: Option<crate::world::MapResource>,
    pub environment_phases: Option<crate::world::background_global::EnvironmentPhases>,

    pub animation: crate::world::map_animation::MapAnimationClock,
    /// Script command 0x4A's absolute Root store made before the background SAF stage.
    pub root_position_before_animation: Option<crate::world::background_vibration::RootPosition>,
    pub object_display: Vec<(usize, f32)>,
    /// Per-object colour RGB, visibility and scale left by the background
    /// auto-rate manager's named records; alpha is in `object_display`.
    pub object_rates: Vec<crate::world::map_display::ObjectRate>,
    /// Palette-morph fields the background manager's named records wrote.
    pub palette_morphs: Vec<NodePaletteMorphPresentation>,
    /// The map tree's wave modifier grids, as this Run's apply step writes them.
    pub waves: Vec<crate::wave_modifier::WavePresentation>,
    /// The map tree's lens-flare elements, with their flare streaks.
    #[serde_as(as = "crate::snapshot::Shared")]
    pub lens_flares: Arc<[crate::lens_flare::LensFlarePresentation]>,
    /// The projector manager's projectors and this Run's targets, for the
    /// renderer's projection pass.
    #[serde(default)]
    #[serde_as(as = "crate::snapshot::Shared")]
    pub projectors: Arc<crate::projector::ProjectorPresentation>,
    pub object_animation: crate::world::map_object_animation::State,

    pub environment_colour: Option<u32>,
    /// The Camp clears the frame to black from its start to its exit,
    /// whatever the map's colour.
    #[serde(default)]
    pub camp_clear: bool,
    /// Kept manager RGB while a static or script source controls it.
    pub ambient: Option<[f32; 4]>,
    /// Whether the event still owns the colour; a released animation leaves
    /// its last word installed only until a map day channel writes again.
    pub environment_colour_animation_active: bool,
    /// The active camera's FOGCOL and fog rates as SAF entry types 82-88
    /// stored them, around this Run's world fog.
    pub camera_fog: crate::camera_runtime::CameraFogStores,
    /// The light manager's sky and ground colours as SAF entry types 332-335
    /// stored them since the tree installed its hemisphere; `None` leaves the
    /// tree's.
    pub hemisphere: [Option<[f32; 3]>; 2],
    /// The object manager's light glare and light flare settings.
    pub light_filters: crate::world::background_environment::LightSnapshot,
    pub visibility: crate::background::BackgroundVisibility,

    pub landscape_visibility: crate::background::LandscapeVisibility,
    /// The last explicit visibility write per object of slot 0's tree.
    pub object_visibility: crate::background::ObjectVisibility,
    /// Draw bit 0x08 of each held tree's LOD group members, by map; a tree
    /// with groups and no entry keeps its creation bits.
    #[serde(default)]
    pub lod_members: std::collections::BTreeMap<u32, crate::lod::LodMembers>,
    pub field_landscape_digest: Option<[u8; 32]>,

    pub colour_rate: [f32; 4],
    /// Mod feature `kh2-combo`: the background's tint while a limit runs,
    /// per channel in 128ths (128 leaves it as it is). It multiplies the
    /// map's colour and the fog colour; characters and the HUD keep theirs.
    #[serde(default = "neutral_tint")]
    pub background_tint: [u8; 3],

    pub focus: crate::depth_of_field::FocusDepthState,
}

fn neutral_tint() -> [u8; 3] {
    [128; 3]
}

impl MapPresentation {
    #[must_use]
    pub fn day_frame(&self) -> f32 {
        self.clock.day_frame()
    }

    #[must_use]
    pub fn background_phase(&self) -> Option<f32> {
        self.environment_phases.map(|phases| phases.background)
    }

    #[must_use]
    pub fn animation_frame(&self) -> Option<f32> {
        self.animation.evaluated_frame()
    }
}

/// One map particle engine's immutable material selection. Together emitters
/// share this engine and never publish a duplicate draw binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ParticleEngineBinding {
    #[serde(default)]
    pub facing_alpha_bits: Option<u32>,
    pub engine: usize,
    pub material: usize,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MapParticlePresentation {
    #[serde_as(as = "crate::snapshot::Shared")]
    pub pack: Arc<crate::world::MapParticlePack>,
    pub bindings: Vec<ParticleEngineBinding>,
}

impl PartialEq for MapParticlePresentation {
    fn eq(&self, other: &Self) -> bool {
        self.pack.map == other.pack.map
            && self.pack.content_digest == other.pack.content_digest
            && self.bindings == other.bindings
    }
}

impl MapParticlePresentation {
    pub fn retained_bytes(&self) -> usize {
        self.pack.retained_bytes()
            + self.bindings.capacity() * std::mem::size_of::<ParticleEngineBinding>()
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ActorParticlePresentation {
    /// The character slot this tree belongs to, so a report can name which
    /// actor an engine's elements came from.
    pub actor: crate::actors::ActorId,
    /// The package the tree was built from (`MapParticlePack::map` carries the
    /// disk index for an actor package).
    pub disk: lycoris_core::DiskIndex,
    pub selector: Option<u8>,
    #[serde_as(as = "crate::snapshot::Shared")]
    pub pack: Arc<crate::world::MapParticlePack>,
    pub bindings: Vec<ParticleEngineBinding>,

    pub object_colour_rates: Vec<[f32; 4]>,

    pub drives: Vec<crate::world::EmitterDrive>,
    /// The owning character's handler object draw gate. False suppresses the
    /// engine chains without retiring their emitters or live pools.
    pub drawn: bool,
    /// The owner's effective programmable renderer rate. The particle engine
    /// applies the same four lanes before its sprite record modulation.
    pub colour_rate: [f32; 4],
    /// Per-node visibility for particle bindings in this package.
    pub node_visibility: Vec<NodeVisibilityPresentation>,
}

impl PartialEq for ActorParticlePresentation {
    fn eq(&self, other: &Self) -> bool {
        self.actor == other.actor
            && self.disk == other.disk
            && self.selector == other.selector
            && self.pack.content_digest == other.pack.content_digest
            && self.bindings == other.bindings
            && self.object_colour_rates == other.object_colour_rates
            && self.drives == other.drives
            && self.drawn == other.drawn
            && self.colour_rate == other.colour_rate
            && self.node_visibility == other.node_visibility
    }
}

impl ActorParticlePresentation {
    pub fn retained_bytes(&self) -> usize {
        self.pack.retained_bytes()
            + self.bindings.capacity() * std::mem::size_of::<ParticleEngineBinding>()
            + self.object_colour_rates.capacity() * std::mem::size_of::<[f32; 4]>()
            + self.drives.capacity() * std::mem::size_of::<crate::world::EmitterDrive>()
            + self.node_visibility.capacity() * std::mem::size_of::<NodeVisibilityPresentation>()
    }
}

/// Immutable, tick-tagged presentation state.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TickSnapshot {
    pub tick: Tick,
    pub generation: SessionGeneration,
    /// The sync count this Run executed at.
    pub sync: f32,
    /// Kept global visual stores and any explicitly accepted copy plan.
    pub global_visual: crate::world::global_visual::GlobalVisualState,
    /// The background query payload and the source that last wrote it.
    pub background_query: crate::world::fall_ground::BackgroundQueryState,
    /// Live actors in character-slot index order.
    pub actors: Vec<ActorPresentation>,
    /// The posed node state of every actor the animation stage sampled this
    /// Run, in the same slot-index order. An actor with no running clip has no
    /// row: absent means "the animation drives nothing", which is not the same
    /// as "the animation drives it to its authored value".
    pub poses: Vec<ActorPosePresentation>,
    pub camera: CameraPresentation,

    pub camera_frame: Option<CameraFrame>,
    pub messages: MessagePresentation,
    pub camp_menu: Option<crate::world::game_mode::CampMenu>,
    pub camp_presentation: Option<crate::world::camp_presentation::CampPresentation>,

    pub message: MessageSnapshot,

    pub debug_text: crate::debug_text::DebugTextState,
    pub in_game_pause: Option<crate::world::pause::PauseSprite>,
    #[cfg(feature = "step2-debug")]
    pub debug_menu: Option<crate::debug_menu::DebugMenuFrame>,
    #[cfg(feature = "step2-debug")]
    pub debug_free_camera: Option<crate::debug_actions::DebugFreeCameraFrame>,
    pub map: MapPresentation,
    /// The three fade slots' published colours.
    pub fade: [Option<[u32; 4]>; 3],
    pub dissolve: Option<crate::fade::DissolveFrame>,
    pub battle_in: Option<crate::combat::presentation::BattleInFrame>,
    pub myopia: Option<crate::combat::myopia::MyopiaFrame>,
    /// Character mosaic filters (command 0x37 family 2) ready to draw.
    pub mosaics: Vec<crate::tail_effects::MosaicDraw>,
    pub battle_windows: Option<crate::combat::window_frame::BattleWindowFrame>,
    pub script_sprites: Vec<crate::script_sprites::PublishedSprite>,
    /// What the Particles stage produced this Run.
    pub particles: ParticlePresentation,
    /// Every live element, ascending by engine then slot: the stored world
    /// position, the `(theta, Sx, Sy)` quad, the drawn colour and the sprite
    /// record's own corners and UVs. `M = R(theta) * diag(Sx, Sy)` is the
    /// renderer's, so the quad is published unapplied.
    pub sprites: Vec<crate::particles::SpriteElement>,
    /// Fixed world-space tail-effect meshes, with the game's ring/material ownership.
    pub tails: Vec<crate::tail_effects::TailDraw>,
    /// Mod feature `kh2-combo`'s weapon trail and attack effect strips, drawn like [`Self::tails`].
    /// Visual only: the digest leaves them out.
    #[serde(default)]
    pub kh2_trails: Vec<crate::tail_effects::TailDraw>,
    /// Keep this picture for the next to sample: an effect that samples
    /// the frame on display may draw then.
    #[serde(default)]
    pub kh2_frame_history: bool,
    /// Immutable FISP/FIS sources and one binding per map engine, separate
    /// from the dynamic sprite rows. Assets stay pinned across map retirement.
    pub particle_map: Option<MapParticlePresentation>,
    /// The same, for every live actor whose own package declares an effect
    /// tree. In actor-slot order; an actor whose package declares none has no
    /// row. Their elements are in [`TickSnapshot::sprites`] beside the map's,
    /// addressed by the same engine index, so a consumer needs no second kind.
    pub particle_actors: Vec<ActorParticlePresentation>,
    /// Script slots that were live this Run, in index order.
    pub active_slots: Vec<usize>,
    pub script_files: crate::world::script_files::ScriptFiles,
    pub script_file_ready_tick: u64,
    /// Commands executed this Run.
    pub commands: usize,
    /// The typed audio requests this Run executed, tagged with the tick and
    /// this generation, plus the logical audio state they left behind
    /// (`world::audio`). This is the batch an `AudioRequestSource` yields.
    pub audio: crate::world::AudioPublication,

    pub face: crate::face::FacePublication,
}

/// Effect strips' vertices plus each texture they share, counted once: one
/// effect's many strips hold the same texture.
fn kh2_trail_bytes(draws: &[crate::tail_effects::TailDraw]) -> usize {
    let mut seen = std::collections::HashSet::new();
    draws
        .iter()
        .map(|draw| {
            draw.vertices.capacity() * std::mem::size_of::<crate::tail_effects::TailVertex>()
                + draw
                    .texture
                    .as_ref()
                    .filter(|texture| seen.insert(std::sync::Arc::as_ptr(texture)))
                    .map_or(0, |texture| texture.retained_bytes())
        })
        .sum()
}

impl TickSnapshot {
    /// Kept bytes, for the history budget.
    ///
    /// A [`PosePage`] shared with an earlier kept tick is charged to both
    /// ticks, so the figure is an upper bound on what the ring holds: the
    /// direction the 128 MiB ceiling must err in, since charging a page only to
    /// the tick that produced it under-reports once that tick is evicted while
    /// a later one still references the page.
    pub fn bytes(&self) -> usize {
        #[cfg(feature = "step2-debug")]
        let debug_bytes = self
            .debug_menu
            .as_ref()
            .map_or(0, |frame| frame.retained_bytes());
        #[cfg(not(feature = "step2-debug"))]
        let debug_bytes = 0;
        std::mem::size_of::<Self>()
            + debug_bytes
            + self.actors.len() * std::mem::size_of::<ActorPresentation>()
            + self
                .actors
                .iter()
                .map(|actor| {
                    actor.node_visibility.capacity()
                        * std::mem::size_of::<NodeVisibilityPresentation>()
                        + actor.shadows.objects.capacity()
                            * std::mem::size_of::<crate::animation_shadow::ShadowObject>()
                        + actor.node_colour_rates.capacity()
                            * std::mem::size_of::<NodeColourRatePresentation>()
                        + actor.node_scales.capacity()
                            * std::mem::size_of::<NodeScalePresentation>()
                        + actor.node_palette_morphs.capacity()
                            * std::mem::size_of::<NodePaletteMorphPresentation>()
                        + actor.texture_modifiers.capacity()
                            * std::mem::size_of::<NodeTextureModifierPresentation>()
                })
                .sum::<usize>()
            + self
                .poses
                .iter()
                .map(|pose| {
                    std::mem::size_of::<ActorPosePresentation>()
                        + pose.tracks.retained_bytes()
                        + pose.object_colours.as_ref().map_or(0, |rows| {
                            rows.capacity() * std::mem::size_of::<PublishedObjectColour>()
                        })
                        + pose.billboards.capacity()
                            * std::mem::size_of::<PublishedBillboardRotation>()
                        + pose.dynamics.capacity() * std::mem::size_of::<PublishedDynamicsMatrix>()
                })
                .sum::<usize>()
            + self.sprites.len() * std::mem::size_of::<crate::particles::SpriteElement>()
            + self.tails.capacity() * std::mem::size_of::<crate::tail_effects::TailDraw>()
            + self
                .tails
                .iter()
                .map(crate::tail_effects::TailDraw::retained_bytes)
                .sum::<usize>()
            + self.kh2_trails.capacity() * std::mem::size_of::<crate::tail_effects::TailDraw>()
            + kh2_trail_bytes(&self.kh2_trails)
            + self.script_sprites.len()
                * std::mem::size_of::<crate::script_sprites::PublishedSprite>()
            + self
                .particle_map
                .as_ref()
                .map_or(0, MapParticlePresentation::retained_bytes)
            + self
                .particle_actors
                .iter()
                .map(ActorParticlePresentation::retained_bytes)
                .sum::<usize>()
            + self.debug_text.retained_bytes()
            + self.messages.open_windows.len() * std::mem::size_of::<u32>()
            + self.message.portraits.len() * std::mem::size_of::<crate::message::PortraitState>()
            + self.active_slots.len() * std::mem::size_of::<usize>()
            + self.audio.retained_bytes()
            + self.face.retained_bytes()
            + self.battle_windows.as_ref().map_or(
                0,
                crate::combat::window_frame::BattleWindowFrame::retained_bytes,
            )
    }

    /// A stable digest of everything this snapshot publishes.
    ///
    /// Floats enter as their **bit patterns**, so `-0.0` and `0.0` rows stay
    /// distinct states. Field order is the declaration order and every sequence
    /// is already in an explicit engine order, so the digest never depends on
    /// iteration order.
    pub fn digest(&self) -> String {
        let mut hasher = lycoris_core::digest::Digest::new();
        let mut word = |value: u32| hasher.update(&value.to_le_bytes());
        word(self.tick.0 as u32);
        word((self.tick.0 >> 32) as u32);
        word(self.generation.0 as u32);
        word(self.sync.to_bits());
        if !self.global_visual.is_pristine() {
            word(0x4756_5331);
            self.global_visual.fold_digest(&mut word);
        }
        if !self.background_query.is_pristine() {
            word(0x4247_5131);
            self.background_query.fold_digest(&mut word);
        }
        if let Some(pause) = &self.in_game_pause {
            word(0x5041_5553);
            pause.fold_digest(&mut word);
        }
        #[cfg(feature = "step2-debug")]
        if let Some(menu) = &self.debug_menu {
            word(0x4442_474d);
            menu.fold_digest(&mut word);
        }
        #[cfg(feature = "step2-debug")]
        if let Some(camera) = self.debug_free_camera {
            word(0x4442_4643);
            camera.fold_digest(&mut word);
        }
        self.script_files.fold_digest(&mut word);
        word(self.script_file_ready_tick as u32);
        word((self.script_file_ready_tick >> 32) as u32);
        if let Some(menu) = &self.camp_menu {
            word(0x50323501);
            menu.fold_digest(&mut word);
        }
        if let Some(camp) = &self.camp_presentation {
            word(0x50313602);
            camp.fold_digest(&mut word);
        }
        if !self.tails.is_empty() {
            word(0x5441_494c);
            word(self.tails.len() as u32);
            for draw in &self.tails {
                draw.fold_digest(&mut word);
            }
        }
        if let Some(window) = self.message.windows.message_box {
            word(0x4355_4F52);
            window.cursor_orbit.fold_digest(&mut word);
            word(window.cursor_line_clock_bits);
            word(u32::from(window.cursor_moving));
        }
        if let Some(warp) = &self.message.windows.warp {
            word(0x574F_5242);
            warp.cursor_orbit.fold_digest(&mut word);
        }
        if let Some(dictionary) = &self.message.windows.friend_dictionary {
            word(0x4443_5552);
            dictionary.native_cursor.fold_digest(&mut word);
        }
        if self
            .message
            .windows
            .item_select
            .as_ref()
            .is_some_and(|window| window.equipment_pending)
        {
            word(0x5348_4551);
        }
        if let Some(window) = &self.message.windows.item_select {
            for (tag, detail) in [
                (0x5348_4454, window.detail),
                (0x5348_4458, window.detail_exit),
            ] {
                if let Some(detail) = detail {
                    word(tag);
                    word(u32::from(detail.item));
                    word(detail.clock().to_bits());
                }
            }
        }
        word(0x4343_5552);
        word(self.message.windows.card_cursors.len() as u32);
        for owner in &self.message.windows.card_cursors {
            owner.fold_digest(&mut word);
        }
        word(self.actors.len() as u32);
        for actor in &self.actors {
            if actor.object_registration != 0 {
                word(actor.object_registration as u32);
                word((actor.object_registration >> 32) as u32);
            }
            if !actor.shadows.objects.is_empty() {
                word(0x5348_4457);
                word(u32::from(actor.shadows.sorted_at_map_attach));
                word(actor.shadows.objects.len() as u32);
                for &node in &actor.shadows.rejected_sources {
                    word(node);
                }
                for object in &actor.shadows.objects {
                    word(object.tree_offset as u32);
                    word(object.node as u32);
                    word(object.class as u32);
                    word(object.primary as u32);
                }
            }
            word(u32::from(actor.id.index));
            word(actor.id.generation);
            word(actor.character);
            word(u32::from(actor.variant));
            word(actor.file.map_or(u32::MAX, |disk| disk.0));

            word(actor.modelling_selector.map_or(u32::MAX, u32::from));
            for bits in actor.placement.position.bits() {
                word(bits);
            }
            for bits in actor.placement.posture.bits() {
                word(bits);
            }
            match actor.rotate_target {
                Some(target) => {
                    word(1);
                    for bits in target.bits() {
                        word(bits);
                    }
                }
                None => word(0),
            }
            word(u32::from(actor.visible));
            word(actor.camera_alpha.to_bits());
            if !actor.node_visibility.is_empty() {
                word(0x5649_5349);
                word(actor.node_visibility.len() as u32);
                for visibility in &actor.node_visibility {
                    word(visibility.node);
                    word(visibility.value.to_bits());
                    if let Some(hidden) = visibility.hidden_6c_40 {
                        word(0x6c40_0000 | u32::from(hidden));
                    }
                }
            }
            word(u32::from(actor.data_attached));
            word(actor.animation_counter.to_bits());
            word(actor.animation_blend.to_bits());
            word(actor.animation_index.unwrap_or(u32::MAX));
            word(actor.animation_serial as u32);
            word((actor.animation_serial >> 32) as u32);
            match actor.animation_clip {
                Some(clip) => {
                    word(1);
                    word(clip.disk.0);
                    word(clip.set);
                    word(clip.index);
                    word(u32::from(clip.slot));
                }
                None => word(0),
            }
            word(actor.animation_switches as u32);
            word(actor.animation_blends as u32);
            word(actor.animation_parked as u32);
            for value in actor.root_delta {
                word(value.to_bits());
            }
            word(actor.parent.map_or(u32::MAX, |id| u32::from(id.index)));
            // The head-look, movement and floor state a seek must reproduce.
            word(u32::from(actor.head_look.flags));
            for value in actor
                .head_look
                .raw
                .into_iter()
                .chain(actor.head_look.target)
                .chain(actor.head_look.current)
                .chain(actor.head_look.counters)
                .chain(actor.head_look.gaze)
            {
                word(value.to_bits());
            }
            word(actor.head_look.duration.to_bits());
            word(actor.head_look.joints as u32);
            if let Some(eye_uv) = actor.eye_uv {
                word(1);
                word(eye_uv.object.tree_offset as u32);
                word(eye_uv.object.node as u32);
                for value in eye_uv.pair {
                    word(value.to_bits());
                }
            } else {
                word(0);
            }
            if let Some(copied) = actor.head_look.copied_chain {
                word(u32::from(copied.len) + 1);
                for rotation in copied.rotations.iter().take(usize::from(copied.len)) {
                    for value in rotation {
                        word(value.to_bits());
                    }
                }
            } else {
                word(0);
            }
            word(u32::from(actor.move_state));
            word(actor.move_index as i32 as u32);
            word(actor.move_remaining.to_bits());
            word(u32::from(actor.floor_follow));
            word(actor.collision_attribute);
            word(actor.floor_height.to_bits());
            word(actor.dynamics_managers as u32);
            word(actor.dynamics_joints as u32);
            word(actor.dynamics_overrides as u32);
            word(actor.dynamics_applied as u32);
            word(u32::from(actor.face.eyeball.unwrap_or(0xff)));
            word(u32::from(actor.face.eye_move_type.unwrap_or(0xff)));
            word(u32::from(actor.face.blink.unwrap_or(0xff)));
            word(actor.face.mouth.map_or(u32::MAX, |(kind, first, second)| {
                (u32::from(kind) << 16) | (u32::from(first) << 8) | u32::from(second)
            }));
            word(u32::from(actor.face.face_number.unwrap_or(0xff)));
            word(u32::from(actor.face.emotion.unwrap_or(0xffff)));
            word(u32::from(actor.face.eye_move_raw.unwrap_or(0xffff)));
            for value in actor.face.eye_manual.unwrap_or([f32::NAN; 3]) {
                word(value.to_bits());
            }

            for wave in &actor.waves {
                word(0x4600_0000);
                wave.fold_digest(&mut word);
            }
            for flare in actor.lens_flares.iter() {
                word(0x1e00_0000);
                flare.fold_digest(&mut word);
            }
            if !actor.palette_morph.is_empty() {
                word(actor.palette_morph.entries().len() as u32);
                for (index, quantised) in actor.palette_morph.entries() {
                    word(*index);
                    word(*quantised as u32);
                }
                word(u32::from(actor.palette_morph.dropped()));
            }

            if actor.colour_rate != [1.0; 4] {
                for lane in actor.colour_rate {
                    word(lane.to_bits());
                }
            }
            if !actor.node_colour_rates.is_empty() {
                word(actor.node_colour_rates.len() as u32);
                for row in &actor.node_colour_rates {
                    word(row.node);
                    for lane in row.value {
                        word(lane.to_bits());
                    }
                }
            }
            if !actor.node_scales.is_empty() {
                word(actor.node_scales.len() as u32);
                for row in &actor.node_scales {
                    word(row.node);
                    for lane in row.value {
                        word(lane.to_bits());
                    }
                }
            }
            if !actor.node_palette_morphs.is_empty() {
                word(actor.node_palette_morphs.len() as u32);
                for row in &actor.node_palette_morphs {
                    word(row.mesh.tree_offset as u32);
                    word(row.mesh.node as u32);
                    word(row.segment_offset as u32);
                    word(row.record_offset as u32);
                    word(row.slot as u32);
                    word(row.id);
                    word(row.variant as u32);
                    word(row.value.to_bits());
                }
            }
            // Initial FPS/IDOM values already belong to immutable package
            // identity. Only changed live records alter this presentation's
            // digest; duplicates retain their own attachment identity.
            let changed = actor
                .texture_modifiers
                .iter()
                .filter(|row| row.value != row.initial)
                .collect::<Vec<_>>();
            if !changed.is_empty() {
                word(changed.len() as u32);
                for row in changed {
                    word(row.mesh.tree_offset as u32);
                    word(row.mesh.node as u32);
                    word(row.segment_offset as u32);
                    word(row.record_offset as u32);
                    word(row.slot as u32);
                    word(row.id);
                    for name in row.name {
                        word(name);
                    }
                    fold_texture_modifier_value(row.initial, &mut word);
                    fold_texture_modifier_value(row.value, &mut word);
                }
            }

            if let Some(sub) = actor.sub_animation {
                word(sub.clip_word);
                word(sub.counter.to_bits());
                word(sub.frame.to_bits());
                word(sub.start_frame.to_bits());
                word(sub.end_frame.to_bits());
                word(sub.play_speed.to_bits());
                word(sub.repeats as u32);
                word(sub.tracks as u32);
                word(sub.lanes as u32);
                word(sub.unbound_tracks as u32);
            }
        }
        // The posed node state enters the digest in full, so a seek that lands
        // inside a blend has to reproduce the blended pose — not merely the
        // counter that produced it.
        word(self.poses.len() as u32);
        for pose in &self.poses {
            word(u32::from(pose.actor.index));
            word(pose.actor.generation);
            word(pose.frame.to_bits());
            word(pose.blend.to_bits());
            word(pose.refusals as u32);
            word(pose.blended_channels as u32);
            word(pose.unbound_channels as u32);
            word(pose.cut_channels as u32);
            word(pose.truncated as u32);
            word(pose.tracks.len() as u32);
            // The rows themselves enter through [`PosePage::digest`], which
            // covers every track's sixteen name bytes and every lane with
            // "absent" and "sampled to exactly zero" still distinct. The
            // content is the same content; only its representation moved, so
            // that a Run whose rows did not change re-folds thirty-two bytes
            // instead of re-hashing every track.
            for chunk in pose.tracks.digest().chunks(4) {
                let mut bytes = [0u8; 4];
                for (slot, byte) in bytes.iter_mut().zip(chunk) {
                    *slot = *byte;
                }
                word(u32::from_le_bytes(bytes));
            }
            if !pose.link_parents.is_empty() {
                word(26);
                word(pose.link_parents.len() as u32);
                for link in &pose.link_parents {
                    for identity in [link.object.tree_offset, link.object.node] {
                        word(identity as u64 as u32);
                        word(((identity as u64) >> 32) as u32);
                    }
                    for byte in link.node_name {
                        word(u32::from(byte));
                    }
                    word(link.candidates.len() as u32);
                    for name in &link.candidates {
                        for byte in name {
                            word(u32::from(*byte));
                        }
                    }
                }
            }
            if !pose.target_rolls.is_empty() {
                word(214);
                word(pose.target_rolls.len() as u32);
                for roll in &pose.target_rolls {
                    for identity in [roll.object.tree_offset, roll.object.node] {
                        word(identity as u64 as u32);
                        word(((identity as u64) >> 32) as u32);
                    }
                    for chunk in roll.name.chunks_exact(4) {
                        word(u32::from_le_bytes(chunk.try_into().unwrap()));
                    }
                    word(roll.value.to_bits());
                }
            }
            // Keep owner absence distinct from an owned, unwritten model.
            word(u32::from(pose.object_colours.is_some()));
            if let Some(colours) = &pose.object_colours {
                word(colours.len() as u32);
                for colour in colours {
                    for identity in [colour.object.tree_offset, colour.object.node] {
                        word(identity as u64 as u32);
                        word(((identity as u64) >> 32) as u32);
                    }
                    for chunk in colour.name.chunks_exact(4) {
                        word(u32::from_le_bytes(chunk.try_into().unwrap()));
                    }
                    for value in colour.value {
                        word(value.to_bits());
                    }
                    if !colour.value_written || colour.persistence_flags_59d.is_some() {
                        word(0x5950_059d);
                        word(u32::from(colour.value_written));
                        word(colour.persistence_flags_59d.map_or(u32::MAX, u32::from));
                    }
                }
            }
            word(pose.billboards.len() as u32);
            for billboard in &pose.billboards {
                word(billboard.node);
                for chunk in billboard.name.chunks(4) {
                    let mut bytes = [0u8; 4];
                    bytes.copy_from_slice(chunk);
                    word(u32::from_le_bytes(bytes));
                }
                for value in billboard.rotation {
                    word(value.to_bits());
                }
            }
            word(pose.dynamics.len() as u32);
            for matrix in &pose.dynamics {
                word(matrix.node);
                for chunk in matrix.name.chunks(4) {
                    let mut bytes = [0u8; 4];
                    bytes.copy_from_slice(chunk);
                    word(u32::from_le_bytes(bytes));
                }
                for value in matrix.base.iter().chain(matrix.world.iter()).flatten() {
                    word(value.to_bits());
                }
            }
        }
        for bits in self.camera.position.bits() {
            word(bits);
        }
        for bits in self.camera.target.bits() {
            word(bits);
        }
        word(self.camera.fov.to_bits());
        word(self.camera.selected.unwrap_or(u32::MAX));
        word(u32::from(self.camera.widescreen));
        word(u32::from(self.camera.rail_busy));
        // The camera frame in full: every matrix element, the projection
        // fields and the three derived scales, as bit patterns.
        match &self.camera_frame {
            Some(frame) => {
                word(1);
                for row in frame.world {
                    for value in row {
                        word(value.to_bits());
                    }
                }
                for value in frame
                    .eye
                    .into_iter()
                    .chain(frame.target)
                    .chain([frame.roll, frame.ratio_27c])
                    .chain(frame.viewport_290)
                    .chain(frame.viewport_2a0)
                    .chain([
                        frame.scale_254,
                        frame.scale_258,
                        frame.angle_260,
                        frame.field_274,
                        frame.shake_3f0,
                        frame.shake_3f4,
                        frame.scale_x,
                        frame.scale_y,
                        frame.near_z,
                    ])
                {
                    word(value.to_bits());
                }
                word(u32::from(frame.flag_3dd));
            }
            None => word(0),
        }
        word(self.messages.open_windows.len() as u32);
        for id in &self.messages.open_windows {
            word(*id);
        }
        word(self.messages.unresolved_commands as u32);
        // The message runtime, field for field: a seek that lands mid-page has
        // to reproduce the reveal cursor, the dwell and the signal, not merely
        // the fact that a window is open.
        word(i32::from(self.message.file_slot) as u32);
        word(u32::from(self.message.packet));
        word(self.message.text_slot as u32);
        word(self.message.text_pool_words.len() as u32);
        for value in &self.message.text_pool_words {
            word(*value);
        }
        word(self.message.page.map_or(u32::MAX, |page| page as u32));
        word(self.message.revealed as u32);
        word(self.message.total as u32);
        word(u32::from(self.message.signal));
        word(self.message.wait_remaining.to_bits());
        word(u32::from(self.message.wait_flags));
        word(u32::from(self.message.skip_lock));
        word(u32::from(self.message.waiting));
        word(self.message.cursor.map_or(u32::MAX, f32::to_bits));
        match self.message.speaker {
            Some((index, entry)) => {
                word(1);
                word(index as u32);
                word(u32::from(entry.character));
                word(u32::from(entry.variant));
            }
            None => word(0),
        }
        word(self.message.style.colour);
        word(self.message.style.speed);
        word(self.message.box_extent[0] as u32);
        word(self.message.box_extent[1] as u32);
        word(u32::from(self.message.ended));
        word(self.message.portraits.len() as u32);
        for portrait in &self.message.portraits {
            word(portrait.speaker as u32);
            word(u32::from(portrait.visible));
            word(u32::from(portrait.create_parameter.unwrap_or(0xff)));
            word(u32::from(portrait.release_count));
        }
        word(self.map.displayed.unwrap_or(u32::MAX));
        match self.map.transition {
            Some(transition) => {
                word(1);
                word(transition.map);
                word(transition.to_slot as u32);
                word(transition.fade_frames);
            }
            None => word(0),
        }
        for (map, status) in self.map.slots {
            word(u32::from(map));
            word(u32::from(status));
        }
        // The world clock is published state, so it is digested: a seek that
        // restored a checkpoint and replayed must land on the same counters.
        for counter in self.map.clock.counters {
            word(counter as u32);
        }
        word(u32::from(self.map.clock.selected));
        word(u32::from(self.map.clock.running[0]) | (u32::from(self.map.clock.running[1]) << 1));
        word(u32::from(self.map.clock.enabled));
        match self.map.clock.saved {
            Some(saved) => {
                word(1);
                for counter in saved.counters {
                    word(counter as u32);
                }
                word(u32::from(saved.selected));
                word(u32::from(saved.running[0]) | (u32::from(saved.running[1]) << 1));
                word(u32::from(saved.enabled));
            }
            None => word(0),
        }

        word(self.map.animation.frame.to_bits());
        word(self.map.animation.speed.to_bits());
        word(u32::from(self.map.animation.halt));
        word(u32::from(self.map.animation.settled));
        match self.map.animation.evaluated {
            Some(frame) => {
                word(1);
                word(frame.to_bits());
            }
            None => word(0),
        }
        if let Some(ambient) = self.map.ambient {
            word(0x414d_4249);
            for lane in ambient {
                word(lane.to_bits());
            }
        }
        if self.map.environment_colour.is_some() || self.map.environment_colour_animation_active {
            word(0x464f_4720);
            word(u32::from(self.map.environment_colour.is_some()));
            word(self.map.environment_colour.unwrap_or(0));
            word(u32::from(self.map.environment_colour_animation_active));
        }
        if self.map.camera_fog != Default::default() {
            word(0x4647_5354);
            self.map.camera_fog.fold_digest(&mut word);
        }
        for (tag, colour) in [0x4845_4d49u32, 0x4845_4d4a]
            .into_iter()
            .zip(self.map.hemisphere)
        {
            if let Some(colour) = colour {
                word(tag);
                for lane in colour {
                    word(lane.to_bits());
                }
            }
        }
        word(self.map.visibility.display(0).map_or(2, u32::from));
        // The slot-0 zone change's zone, ordered against that display.
        if let Some((zone, after_display)) = self.map.visibility.zone_state(0) {
            word(0x5a4f_4e45);
            word(u32::from(zone) | (u32::from(after_display) << 8));
        }

        if self.map.colour_rate != [1.0; 4] {
            for lane in self.map.colour_rate {
                word(lane.to_bits());
            }
        }
        if self.map.background_tint != neutral_tint() {
            let [r, g, b] = self.map.background_tint;
            word(u32::from_le_bytes([r, g, b, 0x54]));
        }
        if self.map.object_registration != 0 {
            word(self.map.object_registration as u32);
            word((self.map.object_registration >> 32) as u32);
        }
        if let Some(flags) = self.map.renderer_constructor_flags_59d {
            word(0x59d0_0000 | u32::from(flags));
        }
        if !self.map.object_animation.frames.is_empty()
            || self
                .map
                .object_animation
                .entries
                .iter()
                .any(Option::is_some)
        {
            self.map.object_animation.digest_words(&mut word);
        }
        for &(node, alpha) in &self.map.object_display {
            word(node as u32);
            word(alpha.to_bits());
        }
        for row in &self.map.object_rates {
            word(0x4d00_0000 | row.node as u32);
            for lane in row.colour {
                word(lane.to_bits());
            }
            word(row.visibility.map_or(u32::MAX, f32::to_bits));
            for lane in row.scale.unwrap_or([f32::NAN; 3]) {
                word(lane.to_bits());
            }
        }
        for wave in &self.map.waves {
            word(0x4600_0000);
            wave.fold_digest(&mut word);
        }
        for flare in self.map.lens_flares.iter() {
            word(0x1e00_0000);
            flare.fold_digest(&mut word);
        }
        for row in &self.map.palette_morphs {
            word(0x4d02_0000 | row.mesh.node as u32);
            word(row.record_offset as u32);
            word(row.value.to_bits());
        }
        for op in self.map.visibility.ops() {
            word(u32::from(op.slot));
            word(op.value.to_bits());
            word(u32::from(op.with_children));
            for chunk in op.prefix().chunks(4) {
                let mut bytes = [0; 4];
                bytes[..chunk.len()].copy_from_slice(chunk);
                word(u32::from_le_bytes(bytes));
            }
        }
        for op in self.map.visibility.light_shadows() {
            word(0x47_0000 | u32::from(op.value));
            for chunk in op.prefix().chunks(4) {
                let mut bytes = [0; 4];
                bytes[..chunk.len()].copy_from_slice(chunk);
                word(u32::from_le_bytes(bytes));
            }
        }
        for op in self.map.landscape_visibility.ops() {
            word(u32::from(op.slot) | (u32::from(op.kind) << 8) | (u32::from(op.id) << 16));
            word(u32::from(op.hidden));
        }
        for op in self.map.landscape_visibility.positions() {
            word(u32::from(op.slot) | (u32::from(op.kind) << 8) | (u32::from(op.id) << 16));
            for bits in op.position_bits {
                word(bits);
            }
        }
        self.map.object_visibility.fold_digest(&mut word);
        for (map, members) in &self.map.lod_members {
            word(0x4c4f_4408);
            word(*map);
            members.fold_digest(&mut word);
        }
        word(0x4247_5031);
        word(self.map.background_owner.is_some() as u32);
        if let Some(resource) = self.map.background_owner {
            word(resource.map);
            word(resource.serial as u32);
            word((resource.serial >> 32) as u32);
            word(resource.disk.is_some() as u32);
            if let Some(disk) = resource.disk {
                word(disk.0);
            }
        }
        word(self.map.environment_phases.is_some() as u32);
        if let Some(phases) = self.map.environment_phases {
            phases.fold_digest(&mut word);
        }
        word(self.map.root_position_before_animation.is_some() as u32);
        if let Some(root) = self.map.root_position_before_animation {
            root.fold_digest(&mut word);
        }
        if let Some(digest) = self.map.field_landscape_digest {
            word(0x5445_5252);
            for bytes in digest.chunks_exact(4) {
                word(u32::from_le_bytes(bytes.try_into().unwrap()));
            }
        }
        for slot in self.fade {
            match slot {
                Some(colors) => {
                    word(1);
                    for value in colors {
                        word(value);
                    }
                }
                None => word(0),
            }
        }
        if !self.script_sprites.is_empty() {
            word(0x5350_5254);
            word(self.script_sprites.len() as u32);
            for sprite in &self.script_sprites {
                sprite.fold_digest(&mut word);
            }
        }
        // The particle region. Births, deaths and both draw counts enter, so a
        // seek that restores the wrong generator position produces a different
        // digest instead of a quietly different cloud; every element's own
        // state follows, as bit patterns.
        word(self.particles.emitters as u32);
        word(self.particles.engines as u32);
        word(self.particles.live as u32);
        word(self.particles.births as u32);
        word(self.particles.dropped as u32);
        word(self.particles.deaths as u32);
        word(self.particles.fast_draws as u32);
        word(self.particles.knuth_draws as u32);
        word(self.sprites.len() as u32);
        for element in &self.sprites {
            word(element.engine as u32);
            word(element.slot as u32);
            word(u32::from(element.layer));
            word(element.record as u32);
            for value in element
                .position
                .into_iter()
                .chain(element.previous)
                .chain(element.previous_colour)
                .chain(element.quad)
                .chain(element.element_colour)
                .chain(element.colour)
                .chain(element.corners.into_iter().flatten())
                .chain(element.uvs.into_iter().flatten())
            {
                word(value.to_bits());
            }
        }
        if let Some(map) = &self.particle_map {
            // Absent map particles preserve the historical digest. The marker
            // and immutable identity distinguish material changes without
            // hashing a whole map package on every Run.
            word(0x5054_434c);
            word(map.pack.map);
            for byte in map.pack.content_digest.bytes() {
                word(u32::from(byte));
            }
            word(map.bindings.len() as u32);
            for binding in &map.bindings {
                word(binding.engine as u32);
                word(binding.material as u32);
                if let Some(alpha) = binding.facing_alpha_bits {
                    word(alpha);
                }
            }
        }
        // Actor-owned trees. An absent list writes nothing, so a session with
        // no actor effects keeps the historical digest byte for byte; a
        // published one folds the owner, the package identity and every
        // binding, so a seek that rebuilt a different tree cannot match.
        if !self.particle_actors.is_empty() {
            word(0x4143_5054);
            word(self.particle_actors.len() as u32);
            for actor in &self.particle_actors {
                word(actor.actor.index as u32);
                word(actor.actor.generation);
                word(actor.disk.0);
                word(u32::from(actor.selector.unwrap_or(0xFF)));
                word(u32::from(actor.selector.is_some()));
                word(u32::from(actor.drawn));
                for lane in actor.colour_rate {
                    word(lane.to_bits());
                }
                word(actor.node_visibility.len() as u32);
                for visibility in &actor.node_visibility {
                    word(visibility.node);
                    word(visibility.value.to_bits());
                    if let Some(hidden) = visibility.hidden_6c_40 {
                        word(0x6c40_0000 | u32::from(hidden));
                    }
                }
                for byte in actor.pack.content_digest.bytes() {
                    word(u32::from(byte));
                }
                word(actor.bindings.len() as u32);
                for (index, binding) in actor.bindings.iter().enumerate() {
                    word(binding.engine as u32);
                    word(binding.material as u32);
                    if let Some(alpha) = binding.facing_alpha_bits {
                        word(alpha);
                    }
                    for lane in actor
                        .object_colour_rates
                        .get(index)
                        .copied()
                        .unwrap_or([1.0; 4])
                    {
                        word(lane.to_bits());
                    }
                }
                // The animated rate pair, so a seek that restored a different
                // emitter clock cannot report an equal digest. Absent and
                // "sampled to exactly zero" stay different, exactly as the
                // pose page's presence mask keeps them apart.
                word(actor.drives.len() as u32);
                for drive in &actor.drives {
                    word(u32::from(drive.rate.is_some()));
                    word(drive.rate.unwrap_or(0.0).to_bits());
                    word(u32::from(drive.percent.is_some()));
                    word(drive.percent.unwrap_or(0.0).to_bits());
                }
            }
        }
        word(self.active_slots.len() as u32);
        for slot in &self.active_slots {
            word(*slot as u32);
        }
        word(self.commands as u32);

        self.audio.fold_digest(&mut word);
        // The face publication: a blink's phase and a mouth flap's weight are
        // published state, so a seek that lands mid-blink has to restore the
        // same channel level or the picture would differ from uninterrupted
        // play at the same tick.
        self.face.fold_digest(&mut word);
        if let Some(frame) = &self.battle_in {
            word(0x4249_4e46);
            frame.fold_digest(&mut word);
        }
        if let Some(frame) = &self.myopia {
            word(0x4d59_4f50);
            frame.fold_digest(&mut word);
        }
        if let Some(frame) = &self.battle_windows {
            word(0x4257_494e);
            frame.fold_digest(&mut word);
        }
        hasher.finish_hex()
    }
}

// ---------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------

/// Explicit session inputs. None of these has a defensible default, so none is
/// invented: the flag array comes from a save/config load, the RNG seed from an
/// EE timer at boot (see [`crate::rng::boot_seed`]), and the policy from the
/// caller.
pub struct SessionOptions {
    pub flags: EventFlags,
    pub random: EngineRandom,
    pub policy: PlaybackPolicy,
    pub history: HistoryLimits,
    pub rate: TickRate,
    /// Preset global event values, applied before the entry script starts.
    pub event_values: Vec<(i32, u32)>,

    pub playtime: Option<u32>,
}

impl SessionOptions {
    pub fn new(flags: EventFlags, random: EngineRandom) -> Self {
        Self {
            flags,
            random,
            policy: PlaybackPolicy::default(),
            history: HistoryLimits::default(),
            rate: TickRate::default(),
            event_values: Vec::new(),
            playtime: None,
        }
    }
}

/// What one Run did.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RunOutcome {
    pub tick: Tick,
    /// This Run's audio remains deliverable even when picture history is full.
    pub audio: crate::world::AudioPublication,
    /// Final kept motor request after this Run commits. Whether the host uses it is separate.
    pub vibration: crate::vibration::MotorPair,
    /// What drives that request, for hosts that shape their output by it.
    pub motor_feel: crate::vibration::MotorFeel,
    pub generation: SessionGeneration,
    pub report: RunReport,
    /// The digest of the snapshot this Run published.
    pub digest: String,
    /// Set when the history refused the publication. The Run still executed:
    /// every engine Run executes, so a full history is backpressure on the
    /// *reader*, never a dropped simulation step.
    pub publication_refused: Option<HistoryError>,
    /// Typed events the application must act on.
    pub events: Vec<SessionEvent>,
    /// The current manager state and every bounded Play/Stop request emitted
    /// during this Run. The decoder/presenter returns progress through
    /// [`PlaybackSession::submit_movie_feedback`].
    pub movie: MoviePublication,
    /// True once no script slot is live.
    pub finished: bool,
}

/// A picture published between Runs: the entry picture, or the one a
/// snapshot install restored.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PictureReport {
    pub target: Tick,
    pub digest: String,
    pub generation: SessionGeneration,
}

/// Lifecycle. A closed or failed session refuses further work and releases its
/// resources exactly once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SessionState {
    Running,
    /// No script slot is live.
    Completed,
    Failed,
    Closed,
}

// Version 80 restores tutorial counters, controller selection, map
// script retirement and polar hit launch. These change simulation/replay
// behavior, not ordinary game-save bytes or the BGS2 runtime fingerprint.
// Older transcripts are rejected by the ordinary exact-version guard.
pub const REPLAY_TRANSCRIPT_VERSION: u32 = 84;

/// Reported diagnostics a session keeps after a trim. Each non-silent Run
/// appends what the world reported; nothing simulated reads them back, so a
/// long session keeps the newest window instead of every report since tick 0.
pub const SESSION_DIAGNOSTICS_KEPT: usize = 4096;

/// Append one Run's diagnostics, trimming the oldest in amortized batches
/// once the list reaches twice [`SESSION_DIAGNOSTICS_KEPT`]. The Run just
/// appended is always kept whole, so a host reading
/// [`PlaybackSession::diagnostics_since`] after the Run misses nothing.
pub(crate) fn append_reported_diagnostics(
    diagnostics: &mut Vec<DiagnosticEvent>,
    trimmed: &mut u64,
    taken: Vec<DiagnosticEvent>,
) {
    let batch = taken.len();
    diagnostics.extend(taken);
    if diagnostics.len() > 2 * SESSION_DIAGNOSTICS_KEPT {
        let excess = diagnostics.len() - SESSION_DIAGNOSTICS_KEPT.max(batch);
        diagnostics.drain(..excess);
        *trimmed = trimmed.saturating_add(excess as u64);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MapReadiness {
    pub tick: u64,
    pub map: u32,
    pub serial: u64,
}

struct PreparedMapAdmissions {
    tick: u64,
    replay: bool,
    owns: bool,
    recorded: Vec<MapReadiness>,
    observations: Vec<(
        crate::world::MapResource,
        bool,
        crate::world::MapPreparation,
    )>,
}

pub fn validate_map_readiness(records: &[MapReadiness], base: u64, target: u64) -> io::Result<()> {
    if records.len() > 262_144 {
        return Err(io::Error::other("map readiness journal exceeds bound"));
    }
    let mut previous = (0, 0);
    let mut admitted = std::collections::BTreeSet::new();
    for record in records {
        let key = (record.tick, record.serial);
        if record.tick <= base
            || record.tick > target
            || record.serial == 0
            || record.map >= 1000
            || key <= previous
            || !admitted.insert(record.serial)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid map readiness journal order or ownership",
            ));
        }
        previous = key;
    }
    Ok(())
}

/// External save-menu window service facts, applied only at a journalled Run boundary.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SaveLoadHostEvent {
    Catalog {
        sequence: u64,
        #[serde_as(as = "Result<[_; 99], _>")]
        result: Result<[crate::message::save_load_window::SlotKind; 99], String>,
        #[serde_as(as = "[_; 99]")]
        completed: [bool; 99],
        /// The listed saves, for the slot the cursor opens on.
        saves: Vec<crate::message::save_load_window::SaveStamp>,
    },
    Io {
        sequence: u64,
        result: Result<(), String>,
    },
    Animation {
        sequence: u64,
        settled: bool,
    },
    Close {
        sequence: u64,
    },
}
impl SaveLoadHostEvent {
    /// `own_crc` is the game's own save checksum (global 64).
    fn apply(
        &self,
        windows: &mut crate::message::window_manager::WindowRuntime,
        own_crc: u32,
    ) -> io::Result<()> {
        match self {
            Self::Catalog {
                sequence,
                result,
                completed,
                saves,
            } => windows.complete_save_load_catalog_with_completed(
                *sequence,
                result.clone(),
                *completed,
                crate::message::save_load_window::opening_slot(saves, Some(own_crc)),
            ),
            Self::Io { sequence, result } => {
                windows.complete_save_load_io(*sequence, result.clone())
            }
            Self::Animation { sequence, settled } => {
                windows.set_save_load_animation_settled(*sequence, *settled)
            }
            Self::Close { sequence } => windows.complete_save_load_close(*sequence),
        }
    }
}

/// One complete set of host observations consumed at an engine Run boundary.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReplayBoundary {
    pub tick: u64,
    pub movie_input: MovieInput,
    pub movie_feedback: Option<MovieFeedback>,
    pub pad: Option<crate::pad::Ps2PadState>,
    pub dissolve_capture: Option<u64>,
    pub battle_capture: Option<u64>,
    pub wide_display: Option<bool>,
    pub dialogue_mode: Option<crate::game_state::DialogueMode>,
    /// Config menu sound output selection, applied at this recorded Sync.
    pub sound_output: Option<u8>,
    pub battle_camera_homing: Option<bool>,
    pub settings_completion: Option<crate::world::game_mode::CampSettingsCompletion>,
    pub window_inputs: Vec<crate::message::WindowInput>,
    pub save_load_events: Vec<SaveLoadHostEvent>,
    /// Save-screen preparation performed after this Run's script writes.
    pub prepare_normal_save: bool,
    pub native_save: Option<crate::normal_save_native::NativeSaveRequest>,
    /// The opening title's init on the kept main loop after an in-game
    /// reset.
    pub title_after_reset: Option<bool>,
    /// Kept-title sound manager fields observed before this Sync.
    pub title_sound_observation: Option<crate::world::audio::TitleSoundObservation>,
    /// A live Audio Language change, in effect from this Run on.
    pub primary_voice_source: Option<VoiceSourceSwitch>,
    /// Speaker Settings: the config's four speaker-angle words from this Run on.
    pub speaker_angles: Option<[u32; 4]>,
}

/// The primary spoken-audio source a live Audio Language change selects;
/// `None` returns speech to the game's own source. Voice lengths time the game's
/// page waits, so the switch is a recorded host boundary like Dialogue Mode.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceSourceSwitch {
    pub path: Option<std::path::PathBuf>,
    /// Which speakers take `path`; the default is every one of them.
    #[serde(default)]
    pub plan: lycoris_formats::voice_cast::VoicePlan,
}

/// Exact generator values at a verification boundary. The recipient
/// signature also distinguishes equal-count draws assigned to different tasks.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RandomCheckpoint {
    table: EngineRandom,
    fast: u32,
    face: u32,
    camera: u32,
    recipients: u64,
}

impl RandomCheckpoint {
    pub(super) fn capture(interpreter: &Interpreter, world: &World) -> Self {
        let particles = world.particles.random();
        Self {
            table: interpreter.random.clone(),
            fast: particles.parts().0.seed(),
            face: world.faces.fast_random_state().seed(),
            camera: world.camera_system.system.noise_seed(),
            recipients: particles.recipient_order(),
        }
    }
    fn difference(&self, current: &Self) -> Option<&'static str> {
        if self.table.state() != current.table.state() {
            Some("table or cursor")
        } else if self.table.vector_state() != current.table.vector_state() {
            Some("vector register")
        } else if self.fast != current.fast {
            Some("fast word")
        } else if self.face != current.face {
            Some("face handoff")
        } else if self.camera != current.camera {
            Some("camera handoff")
        } else if self.recipients != current.recipients {
            Some("recipient order")
        } else {
            None
        }
    }
}

/// Recorded inputs ([`PlaybackSession::take_recorded_inputs`]) that carry a
/// session from `base_tick` to `target_tick`: from a fresh start of the same
/// prepared event and launch options (base 0), or from a snapshot of the same
/// session at `base_tick`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReplayTranscript {
    /// The tick the inputs follow.
    #[serde(default)]
    pub base_tick: u64,
    pub map_readiness: Vec<MapReadiness>,
    /// Exact portable IOP/DMA inputs, losslessly encoded across ordinary Runs
    /// and fixed-EE host holds. Source work must still execute during replay.
    pub bgm_credits: Vec<crate::bgm_service::BgmCreditSpan>,
    pub accuracy_stop: Option<crate::accuracy::UnsupportedBehavior>,
    pub version: u32,
    /// Session ownership token used by movie/audio/dissolve publications.
    pub generation: u64,
    pub target_tick: u64,
    /// The session digest at `target_tick`; empty skips the check.
    pub target_digest: String,
    /// Original seed source description folded into the saved digest. A restored
    /// session starts against its local source revision, then transcript install
    /// restores this value before the first Run.
    pub seed_source_revision: Option<String>,
    /// Pre-Run config writes made by the launch host (debug/title services).
    pub initial_config_flags: Vec<(u32, bool)>,
    pub initial_playtime: Option<u32>,
    pub boundaries: Vec<ReplayBoundary>,
    #[serde(default)]
    pub target_random: Option<RandomCheckpoint>,
}

impl ReplayTranscript {
    /// The same inputs ending at `tick`, inside this transcript's span:
    /// boundaries and map readiness after it are dropped, and of the music
    /// credits only those before it and its own Run's are kept, so a replay
    /// lands right after Run `tick`. The target digest is cleared unless
    /// `tick` is the current target.
    pub fn until(&self, tick: u64) -> io::Result<Self> {
        if tick < self.base_tick || tick > self.target_tick {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "replay transcript cut tick out of range",
            ));
        }
        let mut cut = self.clone();
        cut.boundaries.retain(|boundary| boundary.tick <= tick);
        cut.map_readiness.retain(|record| record.tick <= tick);
        let held = crate::bgm_service::BgmCreditKind::Held;
        let mut spans = Vec::new();
        for span in &self.bgm_credits {
            let mut kept = 0u32;
            while kept < span.count {
                let credit = span.credit(kept)?;
                if credit.ee_tick > tick || (credit.ee_tick == tick && span.kind == held) {
                    break;
                }
                kept += 1;
            }
            if kept > 0 {
                spans.push(crate::bgm_service::BgmCreditSpan {
                    count: kept,
                    ..*span
                });
            }
            if kept < span.count {
                break;
            }
        }
        cut.bgm_credits = spans;
        if tick != self.target_tick {
            cut.target_digest.clear();
            cut.target_random = None;
        }
        cut.target_tick = tick;
        Ok(cut)
    }

    /// Continue with the segment recorded after this one (`next` follows
    /// this transcript's target): one transcript from this base to `next`'s
    /// target.
    pub fn append(&mut self, next: Self) -> io::Result<()> {
        if next.base_tick != self.target_tick
            || next.generation != self.generation
            || next.version != self.version
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "replay transcript segments not contiguous",
            ));
        }
        self.boundaries.extend(next.boundaries);
        self.map_readiness.extend(next.map_readiness);
        self.bgm_credits.extend(next.bgm_credits);
        self.accuracy_stop = next.accuracy_stop;
        self.target_tick = next.target_tick;
        self.target_digest = next.target_digest;
        self.target_random = next.target_random;
        Ok(())
    }
}

type MovieBoundaryRecord = ReplayBoundary;

/// The authoritative simulation.
pub struct PlaybackSession {
    prepared: PreparedEvent,
    options_rate: TickRate,
    generation: SessionGeneration,
    interpreter: Interpreter,
    world: World,
    assets: Box<dyn EventAssets>,
    history: TickHistory,
    /// The per-actor published pose pages. It is a cache of what publication
    /// already produced, never a second copy of world state: a page is rebuilt
    /// the moment the rows it holds stop matching the actor's own pose.
    publication: PublicationCache,
    state: SessionState,
    accuracy_stop: Option<crate::accuracy::UnsupportedBehavior>,
    transcript_replay: bool,
    replay_target: Option<(u64, String, Option<RandomCheckpoint>)>,
    /// Transcript Runs short of the target skip their digest; callers that
    /// read only the target's (restore, research replays) opt in.
    skip_unread_replay_digests: bool,
    /// Ordinary live Runs defer their seeded digest until something reads it.
    defer_unread_live_digests: bool,
    /// The latest live Run's snapshot digest when its seeded fold was
    /// deferred. Valid only until the next Run.
    deferred_digest: Option<String>,
    replay_accuracy_stop: Option<crate::accuracy::UnsupportedBehavior>,
    replay_boundary_cursor: usize,
    /// The latest pad sample a Run boundary applied, and its tick. A later
    /// Run without a new sample keeps it held with no edges.
    held_pad: Option<(crate::pad::Ps2PadState, u64)>,
    initial_config_flags: Vec<(u32, bool)>,
    initial_playtime: Option<u32>,
    /// The newest reported diagnostics, at most [`SESSION_DIAGNOSTICS_KEPT`]
    /// after each trim; `diagnostics_trimmed` counts the older ones released.
    diagnostics: Vec<DiagnosticEvent>,
    diagnostics_trimmed: u64,
    last_digest: String,
    /// At most one host status and one pad word are accepted for the next Run.
    /// This is a boundary latch, not simulation state; the accepted record is
    /// copied to `movie_boundaries` when the Run begins.
    pending_movie_feedback: Option<MovieFeedback>,
    pending_movie_input: MovieInput,
    pending_pad_state: Option<crate::pad::Ps2PadState>,
    pending_dissolve_capture: Option<u64>,
    pending_battle_capture: Option<u64>,
    pending_wide_display: Option<bool>,
    pending_dialogue_mode: Option<crate::game_state::DialogueMode>,
    pending_primary_voice_source: Option<VoiceSourceSwitch>,
    pending_speaker_angles: Option<[u32; 4]>,
    /// The spoken-audio source in effect: the launch source until a Run
    /// boundary applies a live Audio Language change.
    voice_source: Option<std::path::PathBuf>,
    /// Which speakers take `voice_source` ([`VoiceSourceSwitch::plan`]).
    voice_plan: lycoris_formats::voice_cast::VoicePlan,
    pending_sound_output: Option<u8>,
    pending_battle_camera_homing: Option<bool>,
    pending_settings_completion: Option<crate::world::game_mode::CampSettingsCompletion>,
    settings_input_release: bool,
    pending_window_inputs: Vec<crate::message::WindowInput>,
    pending_save_load_events: Vec<SaveLoadHostEvent>,
    pending_normal_save: bool,
    pending_native_save: Option<crate::normal_save_native::NativeSaveRequest>,
    pending_title_after_reset: Option<bool>,
    pending_title_sound_observation: Option<crate::world::audio::TitleSoundObservation>,
    prepared_reset_title: Option<title_reset::PreparedResetTitle>,
    native_save_result: Option<io::Result<Vec<u8>>>,
    normal_save_result: Option<io::Result<crate::normal_save::SaveGame>>,
    /// Run-boundary inputs and map readiness: while [`Self::record_inputs`]
    /// is on, the ones recorded since `recorded_from`; during a transcript
    /// replay, the installed ones. Otherwise empty: the game keeps no history.
    movie_boundaries: Vec<MovieBoundaryRecord>,
    map_readiness: Vec<MapReadiness>,
    map_readiness_tip: u64,
    /// Whether Runs record their inputs for [`Self::take_recorded_inputs`].
    recording: bool,
    /// The tick a snapshot install restored; its picture may be published
    /// before the next Run.
    restored_tick: Option<u64>,
    /// The tick the recorded (or installed) inputs follow.
    recorded_from: u64,
    bgm_service: Option<std::sync::Arc<dyn crate::bgm_service::BgmServicePort>>,
    bgm_run_base: Option<crate::bgm_service::BgmFrozenCut>,
    bgm_staged_run: Option<crate::bgm_service::BgmStagedRun>,
    bgm_control_step: Option<crate::bgm_control::BgmControlStep>,
    bgm_replay_credits: Option<crate::bgm_service::BgmCreditJournal>,
    bgm_last_run_credit: u64,
    bgm_attachment: u64,
    /// The music cut at session start, before any held credit: the entry
    /// picture's digest describes it.
    entry_bgm_cut: Option<crate::bgm_service::BgmFrozenCut>,
    bgm_replay_sink:
        Option<Arc<dyn Fn(&crate::bgm_service::BgmCommittedBatch) -> io::Result<()> + Send + Sync>>,
    bgm_replay_delivery_error: Option<String>,
    bgm_host_error: Option<String>,
    /// A field session survives the map initialization script ending.
    field_active: bool,
    field_pad: crate::pad::Ps2PadState,
    pending_event_skip: Option<bool>,
    /// A partial skip's event file and script.
    event_skip_scope: Option<(i32, u32)>,
    event_skip_silence: bool,
    /// Source-backed map requests waiting for the application's loading
    /// service. This is host state rather than checkpointed simulation state:
    /// preparation fills provider caches, then `complete_map_load` publishes
    /// readiness at the next Run boundary.
    pending_map_loads: Vec<u32>,
    /// Cumulative map ids discovered by dynamic mode-1 event starts. This is
    /// host preparation metadata, not checkpointed simulation state.
    visual_map_dependencies: Vec<u32>,
}

/// A script an Event Skip is not offered for: one that only turns the player
/// back with a short message, or a system script such as a save point.
fn event_skip_exempt_script(file: i32, script: u32) -> bool {
    let scripts: &[u32] = match file {
        801..=810 => return true,
        500 => &[11, 12],
        501 => &[11, 12, 13, 14, 15, 18, 19, 20],
        502 => &[12, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27],
        504 => &[5, 10],
        506 => &[11],
        507 => &[7],
        513 => &[10, 11, 12, 13, 14],
        601 => &[12, 13, 14],
        650 => &[11, 12, 13],
        651 => &[7, 8],
        700 => &[8, 9],
        703 => &[9, 10, 11, 12],
        704 => &[13],
        750 => &[11, 12, 13, 14],
        751 => &[11, 12],
        752 => &[7, 9],
        753 => &[5, 7],
        800 => &[3, 6, 7, 8],
        _ => return false,
    };
    scripts.contains(&script)
}

impl PlaybackSession {
    /// Start a session on a prepared event.
    pub fn start(
        prepared: PreparedEvent,
        assets: Box<dyn EventAssets>,
        options: SessionOptions,
    ) -> io::Result<Self> {
        Self::start_with_seed(prepared, assets, options, None, None, false)
    }

    pub fn start_seeded(
        prepared: PreparedEvent,
        assets: Box<dyn EventAssets>,
        options: SessionOptions,
        seed: &crate::game_state::SessionSeed,
    ) -> io::Result<Self> {
        let ready = seed.ready().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "an uninitialized SessionSeed cannot start playback",
            )
        })?;
        if ready.provenance.build != prepared.identity.build {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "session seed game build does not match the prepared event",
            ));
        }
        if ready.provenance.source_revision != prepared.identity.source_revision {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "session seed source revision does not match the prepared event",
            ));
        }
        Self::start_with_seed(prepared, assets, options, Some(ready.clone()), None, false)
    }

    /// Resume the title's settled map boundary before mode-3 script 256.
    /// No field trigger, player profile or hero initializer is substituted.
    pub fn start_map_script(
        prepared: PreparedEvent,
        assets: Box<dyn EventAssets>,
        options: SessionOptions,
        map: u32,
    ) -> io::Result<Self> {
        if prepared.entry.mode != 3
            || map != u32::from(crate::boot::TITLE_MAP)
            || prepared.entry.script != u32::from(crate::boot::TITLE_EVENT)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "native title map entry requires mode3/map990/script256",
            ));
        }
        Self::start_with_seed(prepared, assets, options, None, Some(map), false)
    }

    /// Begin a persistent field using a development seed checked against the source data.
    /// The real map-local initializer is the prepared entry; no synthetic script.
    pub fn start_field(
        prepared: PreparedEvent,
        assets: Box<dyn EventAssets>,
        options: SessionOptions,
        seed: &crate::game_state::SessionSeed,
    ) -> io::Result<Self> {
        let ready = seed
            .ready()
            .ok_or_else(|| io::Error::other("field seed is not initialized"))?;
        if !matches!(prepared.identity.build, GameBuild::Usa | GameBuild::Japan)
            || ready.provenance.build != prepared.identity.build
            || ready.provenance.source_revision != prepared.identity.source_revision
        {
            return Err(io::Error::other("Invalid game source"));
        }
        let mut ready = ready.clone();
        if ready.provenance.source == crate::game_state::SeedSource::NormalSave {
            // Reflecting the title's loaded data sets normal mode 2, whose
            // step 0 clears the saved menu gate before the map initializer.
            ready.state.enter_normal_field_step0();
        }
        let startup = ready.state.config.startup_script();
        let map = if let Some((file, script)) = startup {
            if prepared.entry.mode != 1
                || prepared.entry.file != i32::from(file)
                || prepared.entry.script != u32::from(script)
            {
                return Err(io::Error::other(
                    "field startup script does not match saved config",
                ));
            }
            ready.state.config.take_startup_script();
            None
        } else {
            if prepared.entry.mode != crate::world::map_change::MAP_SCRIPT_MODE
                || prepared.entry.script != crate::world::map_change::MAP_SCRIPT_NUMBER
            {
                return Err(io::Error::other(
                    "field entry: no startup script and not map initializer",
                ));
            }
            Some(
                ready
                    .entry
                    .active_map
                    .ok_or_else(|| io::Error::other("field seed has no map"))?,
            )
        };
        Self::start_with_seed(prepared, assets, options, Some(ready), map, true)
    }

    pub fn is_field(&self) -> bool {
        self.field_active
            && self
                .world
                .application
                .reset
                .is_none_or(|reset| reset.title_started_tick.is_none())
    }

    fn start_with_seed(
        prepared: PreparedEvent,
        mut assets: Box<dyn EventAssets>,
        options: SessionOptions,
        seed: Option<crate::game_state::ReadySessionSeed>,
        title_map: Option<u32>,
        field_active: bool,
    ) -> io::Result<Self> {
        let build = prepared.identity.build;
        let SessionOptions {
            flags,
            random,
            policy,
            history,
            rate,
            event_values,
            playtime,
        } = options;
        let flags = seed.as_ref().map_or(flags, |seed| seed.state.flags.clone());
        let mut interpreter = Interpreter::new(flags, random);
        interpreter.context.build = build;
        interpreter.context.event = u16::try_from(prepared.entry.file & 0x7fff)
            .ok()
            .map(EventId);
        interpreter.context.script = u16::try_from(prepared.entry.script).ok().map(ScriptId);
        if let Some(seed) = &seed {
            interpreter.values.global = seed.state.global_values;
        }
        for (id, value) in &event_values {
            interpreter.values.set(*id, *value, None);
        }
        let mut world = World::new_session(build, policy);
        // The standalone title keeps its own separate music route.
        // A field/event provider explicitly opts in after its source is checked.
        let bgm_service = if title_map == Some(u32::from(crate::boot::TITLE_MAP)) {
            None
        } else {
            assets.bgm_service_port()?
        };
        if let Some(port) = &bgm_service {
            let cut = port.freeze(crate::bgm_service::BgmBarrierKind::Checkpoint)?;
            let mut controller =
                crate::bgm_control::BgmController::new(port.profile()).map_err(io::Error::other)?;
            controller.restore(&cut.control).map_err(io::Error::other)?;
            world.audio.native_bgm = Some(controller);
            port.restore(cut.clone(), 1)?;
            world.bgm_work = Some(cut.clone());
            port.resume(cut.cut)?;
        }
        if assets.owns_map_readiness() {
            world.policy.map_load_completes_immediately = false;
        }
        world.playtime = playtime.map(crate::playtime::PlayTime::new);
        world.storage_queue_idle = assets.storage_queue_idle();
        world.model_reads_idle = assets.model_reads_idle();
        if let Some(seed) = seed {
            world.install_session_seed(seed);
            world.install_person_form_names(assets.as_mut())?;
            world.sync_session_seed(&interpreter.flags, interpreter.values.global);
            world.initialize_fresh_equipment_effects(assets.as_mut(), &mut interpreter.random)?;
            interpreter.values.global[52] =
                world.session_seed.as_ref().unwrap().state.global_values[52];
            for flag in crate::world::special_effects::field_effect_flags() {
                interpreter.flags.set(
                    flag,
                    world.session_seed.as_ref().unwrap().state.flags.get(flag),
                );
            }
        }
        world.event_file = Some(prepared.entry.file);
        world.script_files.seed(world.event_file);
        let voice_source = assets.primary_voice_source();
        let voice_plan = assets.primary_voice_plan();
        let mut session = Self {
            options_rate: rate,
            generation: SessionGeneration(1),
            interpreter,
            world,
            assets,
            history: TickHistory::new(history),
            publication: PublicationCache::default(),
            state: SessionState::Running,
            accuracy_stop: None,
            transcript_replay: false,
            replay_target: None,
            skip_unread_replay_digests: false,
            defer_unread_live_digests: false,
            deferred_digest: None,
            replay_accuracy_stop: None,
            replay_boundary_cursor: 0,
            held_pad: None,
            initial_config_flags: Vec::new(),
            initial_playtime: playtime,
            diagnostics: Vec::new(),
            diagnostics_trimmed: 0,
            last_digest: String::new(),
            pending_movie_feedback: None,
            pending_dissolve_capture: None,
            pending_battle_capture: None,
            pending_wide_display: None,
            pending_dialogue_mode: None,
            pending_primary_voice_source: None,
            pending_speaker_angles: None,
            voice_source,
            voice_plan,
            pending_sound_output: None,
            pending_battle_camera_homing: None,
            pending_settings_completion: None,
            settings_input_release: false,
            pending_window_inputs: Vec::new(),
            pending_save_load_events: Vec::new(),
            pending_normal_save: false,
            pending_native_save: None,
            pending_title_after_reset: None,
            pending_title_sound_observation: None,
            prepared_reset_title: None,
            native_save_result: None,
            normal_save_result: None,
            pending_movie_input: MovieInput::default(),
            pending_pad_state: None,
            movie_boundaries: Vec::new(),
            map_readiness: Vec::new(),
            map_readiness_tip: 0,
            recording: false,
            restored_tick: None,
            recorded_from: 0,
            bgm_attachment: u64::from(bgm_service.is_some()),
            entry_bgm_cut: None,
            bgm_service,
            bgm_run_base: None,
            bgm_staged_run: None,
            bgm_control_step: None,
            bgm_replay_credits: None,
            bgm_last_run_credit: 0,
            bgm_replay_sink: None,
            bgm_replay_delivery_error: None,
            bgm_host_error: None,
            field_active,
            field_pad: crate::pad::Ps2PadState::default(),
            pending_event_skip: None,
            event_skip_scope: None,
            event_skip_silence: false,
            pending_map_loads: Vec::new(),
            visual_map_dependencies: Vec::new(),
            prepared,
        };
        if field_active {
            let startup_script = session.prepared.entry.mode == 1;
            let Self {
                world,
                assets,
                interpreter,
                ..
            } = &mut session;

            if !world.application.register_title_preloads() {
                return Err(io::Error::other(
                    "native title preload registration refused",
                ));
            }
            let camp = assets.prepare_process_task(3)?.ok_or_else(|| {
                crate::accuracy::UnsupportedBehavior::new(
                    "FL02",
                    "camp preload source is unavailable at field transition",
                    0,
                )
                .into_error()
            })?;
            if !world.publish_camp_application_artifact(camp) {
                return Err(io::Error::other("camp preload publication refused"));
            }
            // Before the field task and the map's first script.
            world.install_loaded_save_bgm();
            let source = world
                .session_seed
                .as_ref()
                .map(|seed| seed.provenance.source);
            if startup_script {
                world.enter_native_script_field(assets.as_mut())?;
                // Step 0 route 1 (New Game and Strong seeds) only: the default
                // live flags are initialized after registration.
                if source == Some(crate::game_state::SeedSource::NewGame) {
                    world.initialize_default_chara_put_live_flags(assets.as_mut(), interpreter)?;
                }
            } else {
                world.enter_native_field(assets.as_mut())?;
                // The R1/R2 development entry sets them too, after the hero
                // and party; saved games keep their own.
                if matches!(
                    source,
                    Some(
                        crate::game_state::SeedSource::FreshR1
                            | crate::game_state::SeedSource::DebugR2
                    )
                ) {
                    world.initialize_default_chara_put_live_flags(assets.as_mut(), interpreter)?;
                }
            }

            for (flag, value) in std::mem::take(&mut world.field_transition_flags) {
                interpreter.flags.set(flag, value);
            }
            let field = assets.prepare_process_task(2)?.ok_or_else(|| {
                crate::accuracy::UnsupportedBehavior::new(
                    "FL02",
                    "field task source is unavailable",
                    0,
                )
                .into_error()
            })?;
            if !world.install_field_application_task(field) {
                return Err(io::Error::other("field task start refused"));
            }
            world.install_native_persistence_main_loop(assets.as_ref())?;
            // enter_native_field left the field step in state 4. Its ordinary
            // actor-phase owner waits for the initializer gate before task4
            // registration; the host then prepares the requested task artifact.
        } else if let Some(map) = title_map {
            let Self { world, assets, .. } = &mut session;
            world.enter_native_title_map(assets.as_mut(), map)?;
            let title = assets.prepare_process_task(1)?.ok_or_else(|| {
                crate::accuracy::UnsupportedBehavior::new(
                    "FL02",
                    "title task source is unavailable",
                    0,
                )
                .into_error()
            })?;
            if !world.install_title_application_task(title) {
                return Err(io::Error::other("title task runtime start refused"));
            }
            world.install_native_persistence_main_loop(assets.as_ref())?;
            let camp = assets.prepare_process_task(3)?.ok_or_else(|| {
                crate::accuracy::UnsupportedBehavior::new(
                    "FL02",
                    "title camp preload source is unavailable",
                    0,
                )
                .into_error()
            })?;
            if !world.publish_camp_application_artifact(camp) {
                return Err(io::Error::other("title camp preload publication refused"));
            }
            let field = assets.prepare_process_task(2)?.ok_or_else(|| {
                crate::accuracy::UnsupportedBehavior::new(
                    "FL02",
                    "title field preload source is unavailable",
                    0,
                )
                .into_error()
            })?;
            if !world.application.publish_artifact(field)
                || !world.application.publish_source_loaded(2)
            {
                return Err(io::Error::other("title field preload publication refused"));
            }
        }

        if title_map.is_none() && !field_active {
            let Self { world, assets, .. } = &mut session;
            // The main loop builds the persistence filter and the display
            // dimensions before any task runs a script, so every isolated
            // route, seeded or not, has the ordinary display from the source data
            // (command 0x68's persistence filter, command 0x67's battle-in)
            // before its first script command.
            world.install_source_visual_main_loop(assets.as_ref())?;
            world.hero_loading(assets.as_mut())?;
        }
        if title_map.is_none() && !field_active {
            session.enter_trigger_map()?;
            // An event script runs inside the field task, whose windows are
            // loaded with it.
            session
                .world
                .messages
                .windows
                .set_overlay_running(crate::message::window::Overlay::Field, true);
        }

        // Setting the map clears skipped initializer guards before the
        // event is installed. Preload has no interpreter borrow, so publish
        // its queued flag writes now, before an authored prologue can set them.
        for (flag, value) in std::mem::take(&mut session.world.field_transition_flags) {
            session.interpreter.flags.set(flag, value);
        }

        let entry_world = session.world.clone();
        let entry_interpreter = session.interpreter.transaction_snapshot();
        let entry_trace_len = session.interpreter.trace().len();
        if let Err(error) = session.install_entry() {
            if error.kind() != io::ErrorKind::Unsupported {
                return Err(error);
            }
            let fault = error
                .get_ref()
                .and_then(|e| e.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
                .cloned()
                .unwrap_or_else(|| {
                    crate::accuracy::UnsupportedBehavior::new("IN01", error.to_string(), 0)
                });
            session.world = entry_world;
            session
                .interpreter
                .rollback(entry_interpreter, entry_trace_len);
            session.accuracy_stop = Some(fault);
        }
        session.collect_visual_map_dependencies();
        session.entry_bgm_cut = session.world.bgm_work.clone();
        Ok(session)
    }

    fn install_entry(&mut self) -> io::Result<()> {
        let entry = self.prepared.entry;
        let outcome = self.interpreter.set_prepared_script_number(
            &mut WorldHost {
                world: &mut self.world,
                assets: self.assets.as_mut(),
            },
            Arc::clone(&self.prepared.payload),
            entry.mode,
            entry.script,
            0,
            0,
            entry.schedule_percent,
        )?;
        if outcome.failed && !outcome.completed_during_install {
            self.state = SessionState::Failed;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "entry script {}/{} not installed in a script slot",
                    entry.file, entry.script
                ),
            ));
        }
        Ok(())
    }

    /// Enter the map whose own trigger launches this event, before tick 1.
    ///
    /// Direct field-origin events begin with their source map already attached,
    /// settled and populated. The table names every source-valid map; an
    /// explicit session override must be one of those maps, while the
    /// default is the unique or first source map.
    ///
    /// The selected map's script 0 also supplies a conservative standalone-BGM
    /// fallback. Its flag-8000 setup is what the game's script tester uses to
    /// reconstruct field state that ordinary gameplay already owns. Only one
    /// unambiguous Set/Play pair is installed, before the map and the initial
    /// checkpoint; competing controls are diagnosed rather than guessed.
    fn enter_trigger_map(&mut self) -> io::Result<()> {
        if !self.world.policy.preload_trigger_map {
            return Ok(());
        }
        let file = self.prepared.entry.file;
        let script = self.prepared.entry.script;
        let Some(entry) = self.assets.trigger_map_entry(file, script)? else {
            return Ok(());
        };
        let map = crate::trigger_entry::entry_map_with_override(
            &entry,
            self.world.policy.starting_map_override,
        )
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let Some(map) = map else {
            self.world.note(
                lycoris_core::Severity::Warning,
                "session.entry.starting_map_unresolved",
                format!(
                    "{} directly launches this event, but source analysis recovered no map; \
                     set PlaybackPolicy::starting_map_override to supply the external field \
                     context",
                    entry.entry_source.as_str(),
                ),
                Some(0x40),
            );
            return Ok(());
        };
        let origin = entry.origin(map).cloned().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("selected starting map {map} has no matching source-origin row"),
            )
        })?;
        let preview_pose = (entry.entry_source
            == crate::trigger_entry::EntrySource::AuthoredPreview)
            .then(|| {
                crate::trigger_entry::authored_preview_pose(
                    &self.prepared.payload,
                    map,
                    self.world.policy.current_character,
                    crate::trigger_entry::DECODE_LIMIT,
                    crate::trigger_entry::MARKER_LIMIT,
                )
            })
            .flatten();
        // The walked launch gate: what the config block held when the trigger
        // fired. The five global gates are already stripped, so these are
        // story flags only, written as `set_config_event_flag` writes flag
        // 8000. **Except for an init trigger**: its map script has already
        // consumed these preconditions and launched the event (map 393 script
        // 0 clears flag 1683 right before starting 660/2), so reapplying them
        // would rewind the launcher. A contact (100-199) or map-local
        // (RBAD/RLF) trigger is armed by data this session lacks, so nothing
        // re-launches and its gate is written. The gate is reported either way.
        let init_launched = origin
            .kinds
            .contains(&crate::trigger_entry::TriggerKind::Init);
        // This copy is the selected field's state immediately before the event
        // exists. Init-trigger flags may be withheld from the live interpreter
        // below to avoid launching a duplicate event, but they still belong to
        // the map script branch that established the inherited BGM.
        let mut field_flags = self.interpreter.flags.clone();
        for flag in &origin.flags_set {
            field_flags.set(*flag, true);
        }
        for flag in &origin.flags_clear {
            field_flags.set(*flag, false);
        }
        field_flags.set(0, false);
        let mut written = Vec::new();
        if !init_launched {
            for flag in &origin.flags_set {
                if self.set_config_event_flag(*flag, true) {
                    written.push(format!("{flag}=1"));
                }
            }
            for flag in &origin.flags_clear {
                if self.set_config_event_flag(*flag, false) {
                    written.push(format!("{flag}=0"));
                }
            }
        } else if !origin.flags_set.is_empty() || !origin.flags_clear.is_empty() {
            self.world.note(
                lycoris_core::Severity::Info,
                "session.entry.trigger_gate_withheld",
                format!(
                    "the launch gate of this event's map trigger (set {:?}, clear {:?}) is \
                     reported and not written: the trigger is the map's own init script, which \
                     already consumed those preconditions, launched this event and ended before \
                     the direct-session boundary. They describe how the launch was reached, not \
                     state to write after it; no event in the table reads a flag of its own \
                     launch gate",
                    origin.flags_set, origin.flags_clear,
                ),
                Some(0x40),
            );
        }
        if !written.is_empty() {
            self.world.note(
                lycoris_core::Severity::Info,
                "session.entry.trigger_gate_flags",
                format!(
                    "the walked launch gate of this event's map trigger is applied before tick 1: \
                     config event flags {}. They are save state the console held when the trigger \
                     fired, not engine behaviour",
                    written.join(", ")
                ),
                Some(0x40),
            );
        }
        // A launch gated on condition base 04 fixes the earliest world clock at
        // which the trigger can fire. A run that stated its own
        // `world_clock_start_ticks` keeps it: an explicit session input always
        // wins over a derived one.
        if let Some(ticks) = origin.clock_ticks
            && self.world.policy.world_clock_start_ticks.is_none()
        {
            self.world.map.world_clock.counters[0] = ticks;
            self.world.note(
                lycoris_core::Severity::Info,
                "session.entry.trigger_clock",
                format!(
                    "[cfg+0x08] is started at {ticks} ticks, the earliest the launch gate's \
                     time condition allows ({}); the run stated no world_clock_start_ticks of \
                     its own",
                    origin.clock_window
                ),
                Some(0x40),
            );
        }
        if origin.context_ambiguous {
            self.world.note(
                lycoris_core::Severity::Warning,
                "session.entry.starting_map_context_ambiguous",
                format!(
                    "selected map {map} has {} source launch alternatives with different field \
                     contexts; the deterministic source-order choice {} supplies this session's \
                     complete flags and clock",
                    origin.alternative_count, origin.selected_trigger,
                ),
                Some(0x40),
            );
        }
        let map_script = self.assets.map_script(map, 0)?;
        let exclusive_init = origin.kinds.as_slice() == [crate::trigger_entry::TriggerKind::Init]
            && !origin.context_ambiguous;
        let terminal_init = if exclusive_init {
            match &map_script {
                Some(payload) => {
                    let assets = &mut self.assets;
                    crate::entry_bgm::terminal_init_launch(
                        payload,
                        &field_flags,
                        file,
                        script,
                        &mut |mode, child| {
                            if mode != 3 {
                                return Err(io::Error::new(
                                    io::ErrorKind::Unsupported,
                                    "init-launch scan resolves selected-map mode-3 scripts only",
                                ));
                            }
                            assets.map_script(map, child)
                        },
                    )?
                }
                None => false,
            }
        } else {
            false
        };
        if origin
            .kinds
            .contains(&crate::trigger_entry::TriggerKind::Init)
            && !terminal_init
        {
            self.world.note(
                lycoris_core::Severity::Info,
                "session.entry.init_resume_unproven",
                format!(
                    "selected map {map} has an init launch, but its source path does not prove \
                     one unambiguous start of {file}/{script} followed immediately by End; \
                     the ordinary map-script entry is preserved"
                ),
                Some(0x04),
            );
        }
        let entry_bgm = match &map_script {
            Some(payload) => {
                let assets = &mut self.assets;
                crate::entry_bgm::scan_map_script(payload, &field_flags, &mut |mode, script| {
                    if mode != 3 {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "entry music scan resolves selected-map mode-3 scripts only",
                        ));
                    }
                    assets.map_script(map, script)
                })?
            }
            None => crate::entry_bgm::EntryBgmScan::Absent,
        };
        match entry_bgm {
            crate::entry_bgm::EntryBgmScan::Ready(bgm) => {
                let accepted = self.world.install_entry_bgm(bgm);
                self.world.note(
                    if accepted {
                        lycoris_core::Severity::Info
                    } else {
                        lycoris_core::Severity::Warning
                    },
                    "session.entry.bgm_inherited",
                    format!(
                        "selected map {map} script 0's pre-event field path supplies \
                         set_bgm at payload offset {} then play_bgm at {}: bank {}, music {}, \
                         volume {}, field_08 {}, field_0c {}, flags {}; the pair is installed at \
                         tick 0 before event audio (accepted={accepted})",
                        bgm.set_offset,
                        bgm.play_offset,
                        bgm.bank,
                        bgm.music,
                        bgm.volume,
                        bgm.field_08,
                        bgm.field_0c,
                        bgm.flags,
                    ),
                    Some(0x70),
                );
            }
            crate::entry_bgm::EntryBgmScan::Absent => self.world.note(
                lycoris_core::Severity::Info,
                "session.entry.bgm_not_sourced",
                format!(
                    "selected map {map} script 0 reaches no BGM Set/Play pair on the known \
                     pre-event field path; no inherited track is invented"
                ),
                Some(0x70),
            ),
            crate::entry_bgm::EntryBgmScan::Ambiguous(ambiguous) => self.world.note(
                lycoris_core::Severity::Warning,
                "session.entry.bgm_ambiguous",
                format!(
                    "selected map {map} script 0 cannot prove one inherited set_bgm/play_bgm \
                     pair at payload offset {} (opcode {:#04x}, argument {:#04x}, operands \
                     {:?}: {}); the map needs source review before an inherited state can be \
                     installed",
                    ambiguous.offset,
                    ambiguous.opcode,
                    ambiguous.argument,
                    ambiguous.operands,
                    ambiguous.reason,
                ),
                Some(0x70),
            ),
        }
        let inherited_visibility = if terminal_init {
            match map_script.as_ref() {
                Some(payload) => {
                    match self.reconstruct_entry_visibility(&origin, preview_pose, payload) {
                        Ok(result) => Some(result),
                        Err(error) => {
                            self.world.note(
                                lycoris_core::Severity::Warning,
                                "session.entry.visibility_reconstruction_refused",
                                format!(
                                    "map {map} script 0's pre-event field visibility could not be \
                                 reconstructed ({error}); no partial visibility state is inherited"
                                ),
                                Some(0x47),
                            );
                            None
                        }
                    }
                }
                None => None,
            }
        } else {
            None
        };
        {
            let Self { world, assets, .. } = self;
            world.enter_trigger_map(
                assets.as_mut(),
                &origin,
                preview_pose,
                exclusive_init,
                terminal_init,
            )?;
        }
        if let Some(result) = inherited_visibility {
            match result {
                EntryVisibilityReconstruction::Complete { visibility, runs } => {
                    self.world.inherit_entry_visibility(
                        map,
                        visibility,
                        runs,
                        ENTRY_FIELD_SETUP_RUN_LIMIT,
                    )?;
                }
                EntryVisibilityReconstruction::Refused(reason) => self.world.note(
                    lycoris_core::Severity::Warning,
                    "session.entry.visibility_reconstruction_refused",
                    format!(
                        "map {map} script 0's pre-event field visibility reconstruction was \
                         refused: {reason}; no partial visibility state is inherited"
                    ),
                    Some(0x47),
                ),
            }
        }
        if let Some(pose) = preview_pose {
            let map_starts = std::mem::take(&mut self.world.pending_script_starts);
            {
                let Self { world, assets, .. } = self;
                world.prewarm_authored_preview_ground(assets.as_mut(), pose)?;
            }
            self.drain_pending_script_starts()?;
            self.world.pending_script_starts = map_starts;
        }
        Ok(())
    }

    /// Recreate only the completed scene-node visibility that an exclusive,
    /// terminal init launcher inherited from an earlier ordinary field entry.
    ///
    /// The source map script is run in a disposable world with the launcher's
    /// positive gates cleared. This supplies the same saved inventory and
    /// global event values as the real session, so field branches select their
    /// usual path. The pass must end map script 0 inside the explicit policy
    /// bound; otherwise no state is accepted. Its clocks, flags, actors,
    /// audio, fades, messages and both RNG families are discarded. BGM and
    /// the field step's held-black fade have their own source-backed entry rules above.
    fn reconstruct_entry_visibility(
        &mut self,
        origin: &crate::trigger_entry::TriggerMapOrigin,
        preview_pose: Option<crate::trigger_entry::AuthoredPreviewPose>,
        map_script: &Arc<[u8]>,
    ) -> io::Result<EntryVisibilityReconstruction> {
        let mut setup_flags = self.interpreter.flags.clone();
        for flag in &origin.flags_set {
            setup_flags.set(*flag, false);
        }
        setup_flags.set(0, false);
        let mut interpreter = Interpreter::new(setup_flags, self.interpreter.random.clone());
        interpreter.context.build = self.world.build;
        interpreter.values = self.interpreter.values.clone();

        let mut world = World::new_session(self.world.build, self.world.policy.clone());
        world.set_view_extent(self.world.view_extent());
        if let Some(seed) = self.world.session_seed.clone() {
            world.install_session_seed(seed);
        }
        world.event_file = self.world.event_file;
        world.script_files = self.world.script_files;
        world.event_file_ready_tick = self.world.event_file_ready_tick;
        world.storage_queue_idle = self.assets.storage_queue_idle();
        world.model_reads_idle = self.assets.model_reads_idle();
        {
            let assets = self.assets.as_mut();
            world.hero_loading(assets)?;
            world.enter_trigger_map(assets, origin, preview_pose, false, true)?;
        }
        let installed = interpreter.set_prepared_script_number(
            &mut WorldHost {
                world: &mut world,
                assets: self.assets.as_mut(),
            },
            Arc::clone(map_script),
            map_change::MAP_SCRIPT_MODE,
            map_change::MAP_SCRIPT_NUMBER,
            0,
            0,
            0.0,
        )?;
        if installed.failed && !installed.completed_during_install {
            return Ok(EntryVisibilityReconstruction::Refused(
                "the ordinary map script could not be installed",
            ));
        }

        for run in 1..=ENTRY_FIELD_SETUP_RUN_LIMIT {
            interpreter.refresh_scene_random();
            let sync = world.latch_frame_sync();
            world.advance_world_clock_gated(sync, &interpreter.flags);
            world.set_tick(interpreter.tick().saturating_add(1));
            world.begin_task_dispatch(self.assets.as_mut())?;
            world.script_sprites.run(sync)?;
            {
                let mut host = WorldHost {
                    world: &mut world,
                    assets: self.assets.as_mut(),
                };
                interpreter.run(&mut host)?;
            }
            if let Some(value) = world.pending_event_value_17.take() {
                interpreter.values.set(17, value, None);
            }
            for (id, value) in std::mem::take(&mut world.pending_event_values) {
                interpreter.values.set(id, value, None);
            }
            if interpreter
                .slots()
                .iter()
                .any(|slot| slot.live() && slot.mode() == 1)
                || world
                    .pending_script_starts
                    .iter()
                    .any(|start| start.mode == 1)
            {
                return Ok(EntryVisibilityReconstruction::Refused(
                    "event script still started with launch gates cleared",
                ));
            }
            if !interpreter
                .script_running(map_change::MAP_SCRIPT_MODE, map_change::MAP_SCRIPT_NUMBER)
            {
                if world.map.displayed != Some(origin.map) {
                    return Ok(EntryVisibilityReconstruction::Refused(
                        "the ordinary setup changed the displayed map",
                    ));
                }
                return Ok(EntryVisibilityReconstruction::Complete {
                    visibility: world.map.visibility.clone(),
                    runs: run,
                });
            }

            world.map_script_running = true;
            world.run_actor_animation(self.assets.as_mut(), sync, &mut interpreter)?;
            world.process_scene_camera(self.assets.as_mut(), sync)?;
            world.run_background_with_scripts(
                self.assets.as_mut(),
                sync,
                Some(&mut interpreter),
            )?;
            drain_entry_setup_starts(&mut interpreter, &mut world, self.assets.as_mut())?;
            world.run_actor_managers(self.assets.as_mut(), sync, &mut interpreter)?;
            drain_entry_setup_starts(&mut interpreter, &mut world, self.assets.as_mut())?;
            world.run_message_pass(self.assets.as_mut(), sync, &mut interpreter, true)?;
            world.run_battle_presentation_fade(sync, &mut interpreter.random)?;
            world.run_movie_boundary(sync, MovieInput::default(), None);
            world.run_shared_model_resources(self.assets.as_mut())?;
            world.run_late_simulation(self.assets.as_mut(), sync, &mut interpreter)?;
            world.finish_camera_tasks(self.assets.as_mut());
            world.run_auto_focus(self.assets.as_mut(), sync);
            world.run_vibration(sync, interpreter.tick())?;
        }
        Ok(EntryVisibilityReconstruction::Refused(
            "map script 0 unfinished after 64 frames",
        ))
    }

    pub fn generation(&self) -> SessionGeneration {
        self.generation
    }
    pub fn state(&self) -> SessionState {
        self.state
    }
    pub fn tick(&self) -> Tick {
        Tick(self.interpreter.tick())
    }
    pub fn rate(&self) -> TickRate {
        self.options_rate
    }
    pub fn prepared(&self) -> &PreparedEvent {
        &self.prepared
    }
    pub fn world(&self) -> &World {
        &self.world
    }
    /// Available only after the in-game parameter reset completed its task and
    /// character teardown and registered the fresh title task 1.
    pub fn native_title_reset(&self) -> Option<crate::world::application_reset::TitleResetReceipt> {
        self.world.native_title_reset()
    }
    /// Install ordinary game playtime before the first Run; kept in replay.
    /// The lens flare coverage values the renderer last held (the game keeps
    /// them in EE state), handed over just before a snapshot so the restored
    /// picture starts from them.
    pub fn set_lens_flare_coverage(&mut self, rows: Vec<crate::lens_flare::FlareCoverage>) {
        self.world.set_lens_flare_coverage(rows);
    }

    pub fn set_initial_playtime(&mut self, seconds: u32) -> io::Result<()> {
        self.resolve_deferred_digest();
        if self.interpreter.tick() != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "playtime initialization requires an unrun session",
            ));
        }
        self.initial_playtime = Some(seconds);
        self.world.playtime = Some(crate::playtime::PlayTime::new(seconds));
        Ok(())
    }
    /// Queue a service reply without mutating the live window until Sync.
    /// Validate the pending batch on a clone: stale/duplicate replies fail now.
    pub fn queue_save_load_event(&mut self, event: SaveLoadHostEvent) -> io::Result<()> {
        if self.transcript_replay
            || matches!(self.state, SessionState::Closed | SessionState::Failed)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "save/load reply requires a live session",
            ));
        }
        let mut windows = self.world.messages.windows.clone();
        let own_crc = self.interpreter.values.global[64];
        for pending in &self.pending_save_load_events {
            pending.apply(&mut windows, own_crc)?;
        }
        event.apply(&mut windows, own_crc)?;
        self.pending_save_load_events.push(event);
        Ok(())
    }

    pub fn push_window_input(&mut self, input: crate::message::WindowInput) {
        if self.camp_settings_request().is_some() || self.settings_input_release {
            return;
        }
        self.pending_window_inputs.push(input);
    }

    #[must_use]
    pub fn camp_settings_request(&self) -> Option<crate::world::game_mode::CampSettingsRequest> {
        if self.pending_settings_completion.is_some() {
            None
        } else {
            self.world.camp_settings_request()
        }
    }

    /// Accept a matching host result while simulation is frozen. The result
    /// is consumed and journalled at the next Sync; accepting it never runs or
    /// resumes a debug-paused session.
    pub fn complete_camp_settings(
        &mut self,
        request: crate::world::game_mode::CampSettingsRequest,
        outcome: crate::world::game_mode::CampSettingsOutcome,
    ) -> io::Result<()> {
        self.resolve_deferred_digest();
        self.complete_camp_settings_with_vibration(request, outcome, None)
    }

    /// Record the final host settings choice at the same validated Sync as its
    /// modal completion. Host device access never mutates the game's vibration player.
    pub fn complete_camp_settings_with_vibration(
        &mut self,
        request: crate::world::game_mode::CampSettingsRequest,
        outcome: crate::world::game_mode::CampSettingsOutcome,
        vibration: Option<crate::world::game_mode::NativeVibrationOption>,
    ) -> io::Result<()> {
        self.complete_camp_settings_with_native_options(request, outcome, vibration, None)
    }

    pub fn complete_camp_settings_with_native_options(
        &mut self,
        request: crate::world::game_mode::CampSettingsRequest,
        outcome: crate::world::game_mode::CampSettingsOutcome,
        vibration: Option<crate::world::game_mode::NativeVibrationOption>,
        battle_camera_homing: Option<bool>,
    ) -> io::Result<()> {
        if battle_camera_homing.is_some() && self.world.session_seed.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "battle camera option requires native configuration",
            ));
        }
        if self.transcript_replay
            || matches!(self.state, SessionState::Closed | SessionState::Failed)
            || self.pending_settings_completion.is_some()
            || self.world.camp_settings_request() != Some(request)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "settings completion requires its matching live camp request",
            ));
        }
        self.pending_settings_completion = Some(crate::world::game_mode::CampSettingsCompletion {
            request,
            outcome,
            vibration,
            battle_camera_homing,
        });
        self.settings_input_release = true;
        self.pending_window_inputs.clear();
        self.field_pad = crate::pad::Ps2PadState::default();
        self.flush_pad_state();
        Ok(())
    }

    pub fn set_config_event_flag(&mut self, index: u32, value: bool) -> bool {
        self.resolve_deferred_digest();
        if index > crate::debug_block::LAST_EVENT_FLAG {
            return false;
        }
        self.interpreter.flags.set(index, value);
        if self.interpreter.tick() == 0 {
            self.initial_config_flags.push((index, value));
        }
        if let Some(seed) = self.world.session_seed.as_mut() {
            seed.state.flags.set(index, value);
        }
        true
    }

    pub fn set_title_return_state(&mut self) -> io::Result<()> {
        self.resolve_deferred_digest();
        if self.interpreter.tick() != 0
            || self.prepared.entry.mode != 3
            || self.prepared.entry.script != u32::from(crate::boot::TITLE_SCRIPT)
            || self.world.map.displayed != Some(u32::from(crate::boot::TITLE_MAP))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "title return state requires unrun mode3/map990/script256",
            ));
        }
        self.set_config_event_flag(930, false);
        self.set_config_event_flag(931, true);
        Ok(())
    }

    pub fn set_title_resume_flags(
        &mut self,
        flags: crate::boot::TitleScriptFlags,
    ) -> io::Result<()> {
        if self.interpreter.tick() != 0
            || self.prepared.entry.mode != 3
            || self.prepared.entry.script != u32::from(crate::boot::TITLE_SCRIPT)
            || self.world.map.displayed != Some(u32::from(crate::boot::TITLE_MAP))
            || flags.progress > 3
            || flags.selection > 3
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "title resume flags require unrun mode3/map990/script256, values 0..3",
            ));
        }
        self.set_config_event_flag(928, flags.selection & 1 != 0);
        self.set_config_event_flag(929, flags.selection & 2 != 0);
        self.set_config_event_flag(930, flags.progress & 1 != 0);
        self.set_config_event_flag(931, flags.progress & 2 != 0);
        Ok(())
    }

    pub fn set_title_save_available(&mut self, available: bool) -> io::Result<()> {
        self.resolve_deferred_digest();
        if self.interpreter.tick() != 0
            || self.prepared.entry.mode != 3
            || self.prepared.entry.script != u32::from(crate::boot::TITLE_SCRIPT)
            || self.world.map.displayed != Some(u32::from(crate::boot::TITLE_MAP))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "title save availability requires unrun mode3/map990/script256",
            ));
        }
        self.set_config_event_flag(928, available);
        self.set_config_event_flag(929, false);
        Ok(())
    }
    pub fn session_seed(&self) -> Option<&crate::game_state::ReadySessionSeed> {
        self.world.session_seed.as_ref()
    }
    /// The running persistent copy. Script-slot locals/status are available
    /// only through interpreter checkpoints and cannot leak through this API.
    pub fn persistent_state(&self) -> Option<&crate::game_state::PersistentGameState> {
        self.world.session_seed.as_ref().map(|seed| &seed.state)
    }
    pub fn interpreter(&self) -> &Interpreter {
        &self.interpreter
    }
    /// Bound the diagnostic command trace for a host that never reads it.
    /// Nothing simulated, digested or checkpointed depends on the trace.
    pub fn set_command_trace_limit(&mut self, entries: usize) {
        self.resolve_deferred_digest();
        self.interpreter.set_trace_limit(entries);
    }
    /// Read host-only provider accounting without changing simulation state.
    pub fn parsed_clip_cache_stats(&self) -> Option<crate::world::ParsedClipCacheStats> {
        self.assets.parsed_clip_cache_stats()
    }

    pub fn particle_cache_stats(&self) -> Option<crate::world::ParticleCacheStats> {
        self.assets.particle_cache_stats()
    }

    /// Every map a dynamically started event has named so far. Presentation
    /// consumes this cumulative host-preparation list; checkpoints and seeks do
    /// not roll it back because already prepared immutable assets remain valid.
    #[must_use]
    pub fn visual_map_dependencies(&self) -> &[u32] {
        &self.visual_map_dependencies
    }

    fn collect_visual_map_dependencies(&mut self) {
        for map in self.assets.take_visual_map_dependencies() {
            if !self.visual_map_dependencies.contains(&map) {
                self.visual_map_dependencies.push(map);
            }
        }
    }

    /// Which kind-0 entry each `(disk, selector)` the provider was asked for
    /// resolved to. Host reporting only, like the two cache-stat hooks above.
    pub fn model_packages(&self) -> Vec<crate::actors::ModelPackage> {
        self.assets.model_packages()
    }

    pub fn history(&self) -> &TickHistory {
        &self.history
    }
    pub fn history_mut(&mut self) -> &mut TickHistory {
        &mut self.history
    }
    pub fn stats(&self) -> WorldStats {
        self.world.stats()
    }
    /// The kept reported diagnostics, oldest first. A long session keeps
    /// the newest [`SESSION_DIAGNOSTICS_KEPT`] or more; see
    /// [`Self::diagnostics_total`] for everything ever reported.
    pub fn diagnostics(&self) -> &[DiagnosticEvent] {
        &self.diagnostics
    }
    /// Diagnostics reported over the session, including trimmed ones. A host
    /// marks this before a Run and reads [`Self::diagnostics_since`] after it.
    pub fn diagnostics_total(&self) -> u64 {
        self.diagnostics_trimmed + self.diagnostics.len() as u64
    }
    /// The kept diagnostics reported after `total` was marked.
    pub fn diagnostics_since(&self, total: u64) -> &[DiagnosticEvent] {
        let start = total.saturating_sub(self.diagnostics_trimmed);
        usize::try_from(start)
            .ok()
            .and_then(|start| self.diagnostics.get(start..))
            .unwrap_or(&[])
    }
    /// The latest computed Run digest: empty while a live Run's digest is
    /// deferred (see [`Self::resolved_digest`]).
    pub fn last_digest(&self) -> &str {
        &self.last_digest
    }

    #[must_use]
    pub fn movie_state(&self) -> MovieState {
        self.world.movie.state()
    }

    pub fn submit_movie_feedback(&mut self, feedback: MovieFeedback) -> io::Result<()> {
        if matches!(self.state, SessionState::Closed | SessionState::Failed) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a closed or failed session refuses movie feedback",
            ));
        }
        if self.pending_movie_feedback.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "movie feedback already pending",
            ));
        }
        self.pending_movie_feedback = Some(feedback);
        Ok(())
    }

    pub fn set_movie_input(&mut self, input: MovieInput) {
        if self.camp_settings_request().is_some() || self.settings_input_release {
            return;
        }
        self.pending_movie_input = input;
    }
    /// Queue an active-high physical pad sample for the next Run.
    /// The same boundary history used for movie feedback retains it for seeks.
    pub fn set_dissolve_capture_ready(&mut self, id: u64) {
        self.pending_dissolve_capture = Some(id);
    }

    /// A completed battle image capture is a replayable Run-boundary input.
    pub fn set_battle_capture_ready(&mut self, id: u64) {
        self.pending_battle_capture = Some(id);
    }

    pub fn set_pad_state(&mut self, pad: crate::pad::Ps2PadState) {
        if self.camp_settings_request().is_some() {
            return;
        }
        if self.settings_input_release {
            if pad.held == 0
                && pad.pressed == 0
                && pad.sticks.iter().all(|axis| axis.abs_diff(128) <= 32)
                && pad.pressure.iter().all(|pressure| *pressure == 0)
            {
                self.settings_input_release = false;
            }
            self.pending_pad_state = Some(crate::pad::Ps2PadState::default());
            return;
        }
        if let Some(pending) = &mut self.pending_pad_state {
            pending.accumulate_sample(pad);
        } else {
            self.pending_pad_state = Some(pad);
        }
    }
    /// Event Skip: scenes play with their waits finished at once while on.
    pub fn set_event_skip(&mut self, on: bool) {
        self.world.event_skip = on;
    }
    #[must_use]
    pub fn event_skip(&self) -> bool {
        self.world.event_skip
    }
    /// End a running Event Skip from outside. The next Run settles the sound
    /// and the music it held back.
    pub fn stop_event_skip(&mut self) {
        if self.world.event_skip {
            self.world.event_skip = false;
            self.event_skip_silence = true;
        }
    }
    /// Why an Event Skip cannot go on from here, if anything stops it.
    #[must_use]
    pub fn event_skip_barrier(&self) -> Option<EventSkipBarrier> {
        if self.world.battle.active() || self.world.battle_field_starting() {
            return Some(EventSkipBarrier::Battle);
        }
        if !self.interpreter.flags.get(0) && !self.interpreter.flags.get(99) {
            return Some(EventSkipBarrier::ControlReturned);
        }
        if self.world.talk.runtime.balloon.is_live() {
            return Some(EventSkipBarrier::Choice);
        }
        if self.world.event_skip_window_choice() {
            return Some(EventSkipBarrier::Window);
        }
        None
    }
    /// A scene of the event file holds control and nothing stops a skip.
    #[must_use]
    pub fn event_skip_available(&self) -> bool {
        self.world
            .event_file
            .is_some_and(|file| file >= 0 && file & 0x8000 == 0)
            && self
                .interpreter
                .slots()
                .iter()
                .any(|slot| slot.live() && slot.mode() == 1)
            && !self
                .event_skip_script()
                .is_some_and(|(file, script)| event_skip_exempt_script(file, script))
            && !self.world.in_game_pause.holds_simulation()
            && self.event_skip_barrier().is_none()
    }
    /// Ask for an Event Skip. It starts at the next Run if a scene can be
    /// skipped, and then runs until something stops it. A `partial` one also
    /// stops where the script that is running hands over to another.
    pub fn request_event_skip(&mut self, partial: bool) {
        self.pending_event_skip = Some(partial);
    }
    /// The event file and script that hold control: the first live event
    /// script.
    fn event_skip_script(&self) -> Option<(i32, u32)> {
        let file = self.world.event_file?;
        self.interpreter
            .slots()
            .iter()
            .find(|slot| slot.live() && slot.mode() == 1)
            .map(|slot| (file, slot.script_number))
    }
    /// A partial skip's script no longer runs: it ended, another replaced
    /// it, or another event file was loaded.
    fn event_skip_script_left(&self) -> bool {
        self.event_skip_scope.is_some_and(|(file, script)| {
            self.world.event_file != Some(file)
                || !self
                    .interpreter
                    .slots()
                    .iter()
                    .any(|slot| slot.live() && slot.mode() == 1 && slot.script_number == script)
        })
    }
    /// A scheduled sample owns this Run's pad: input the host queued since
    /// the last Run is dropped. The Settings release gates still apply.
    pub fn replace_pad_state(&mut self, pad: crate::pad::Ps2PadState) {
        self.pending_pad_state = None;
        self.set_pad_state(pad);
    }
    /// Focus/pause boundary: discard pending edges and release persistent held
    /// input at the next Sync, where it is a recorded input like any other.
    pub fn flush_pad_state(&mut self) {
        self.pending_pad_state = Some(crate::pad::Ps2PadState::default());
        self.pending_movie_input = MovieInput::default();
    }

    pub fn set_wide_display(&mut self, on: bool) {
        self.pending_wide_display = Some(on);
    }

    /// Swap the buttons that confirm and cancel in windows and menus. A host
    /// preference like the key bindings, so it is neither a recorded input
    /// nor part of a snapshot; the next Run reads it.
    pub fn set_confirm_swapped(&mut self, swapped: bool) {
        self.world.set_confirm_swapped(swapped);
    }

    /// Fit to window: how far the host's picture extends the camera's window
    /// ([`World::set_view_extent`]). The host's window, so it is neither a
    /// recorded input nor part of a snapshot.
    pub fn set_view_extent(&mut self, extent: [f32; 2]) {
        if self.world.view_extent() != extent {
            self.resolve_deferred_digest();
            self.world.set_view_extent(extent);
        }
    }

    /// Host launch choice: the development Select menu and its processing
    /// overlay. Without the debug feature there is no menu to enable.
    pub fn set_debug_menu_enabled(&mut self, enabled: bool) {
        self.resolve_deferred_digest();
        #[cfg(feature = "step2-debug")]
        {
            self.world.debug_menu_enabled = enabled;
        }
        #[cfg(not(feature = "step2-debug"))]
        let _ = enabled;
    }

    /// An in-game configuration choice, applied and kept in the ordinary
    /// host-boundary journal so changing preferences cannot alter a replay.
    pub fn set_dialogue_mode(&mut self, mode: crate::game_state::DialogueMode) {
        self.pending_dialogue_mode = Some(mode);
    }

    /// A live Audio Language change: the next Run boundary records it and
    /// switches the spoken-audio source whose voice lengths time page waits.
    pub fn set_primary_voice_source(
        &mut self,
        path: Option<std::path::PathBuf>,
        plan: lycoris_formats::voice_cast::VoicePlan,
    ) {
        self.pending_primary_voice_source = Some(VoiceSourceSwitch { path, plan });
    }

    /// Speaker Settings: journaled at the next Run boundary like the output
    /// mode, since positional volumes are part of the replayed state.
    pub fn set_speaker_angles(&mut self, angles: [f32; 4]) {
        self.pending_speaker_angles = Some(angles.map(f32::to_bits));
    }

    /// The host's Speaker Settings before the first Run, like the output mode.
    pub fn configure_entry_speaker_angles(&mut self, angles: [f32; 4]) -> io::Result<()> {
        self.resolve_deferred_digest();
        if self.interpreter.tick() != 0
            || self.transcript_replay
            || matches!(self.state, SessionState::Closed | SessionState::Failed)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "entry speaker angles require a fresh playback session",
            ));
        }
        self.world.set_speaker_angles(angles);
        Ok(())
    }

    /// Hand the provider the spoken-audio source in effect, after a rollback
    /// or a snapshot install replaced the session's own.
    fn sync_primary_voice_source(&mut self) -> io::Result<()> {
        self.assets
            .set_primary_voice_source(self.voice_source.as_deref(), &self.voice_plan)
    }

    /// The config menu records output changes at Sync. The sound driver applies
    /// them on its next credited wake, including already keyed voices.
    pub fn set_sound_output(&mut self, mode: u8) {
        self.pending_sound_output = Some(mode & 3);
    }

    /// Host Settings keeps the same bit owner as Camp. Its accepted
    /// edit is journaled at Sync so pauses and replays agree.
    pub fn set_battle_camera_homing(&mut self, homing: bool) -> io::Result<()> {
        self.resolve_deferred_digest();
        if self.world.session_seed.is_none()
            || self.transcript_replay
            || matches!(self.state, SessionState::Closed | SessionState::Failed)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "battle camera setting requires a live native game configuration",
            ));
        }
        self.pending_battle_camera_homing = Some(homing);
        Ok(())
    }

    pub fn configure_entry_sound_output(&mut self, mode: u8) -> io::Result<()> {
        self.resolve_deferred_digest();
        if mode > 3
            || self.interpreter.tick() != 0
            || self.transcript_replay
            || matches!(self.state, SessionState::Closed | SessionState::Failed)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "entry sound output requires mode 0..3 and a fresh session",
            ));
        }
        // A seeded session's Sound phase sends its saved choice each Run
        // (run_native_bgm_sound), so Run 1 sets the output on its own
        // boundary. Sending it here would stamp a music operation at tick 0,
        // which belongs to no Run, and Run 1's commit refuses it.
        if let Some(seed) = self.world.session_seed.as_mut() {
            seed.state.config.set_sound_output(mode);
        } else {
            self.world.set_sound_output(mode)?;
        }
        Ok(())
    }

    /// The entry configuration comes from the launch baseline.
    /// Install it before an initial picture or Run so a replay from tick zero
    /// cannot discard it as a later live preference. Launch DTOs keep it.
    pub fn configure_entry_dialogue_mode(
        &mut self,
        mode: crate::game_state::DialogueMode,
    ) -> io::Result<()> {
        if self.interpreter.tick() != 0
            || self.transcript_replay
            || matches!(self.state, SessionState::Closed | SessionState::Failed)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "entry dialogue mode requires a fresh playback session",
            ));
        }
        self.world.set_dialogue_mode(mode);
        Ok(())
    }

    /// Mod feature `camp-save` for this launch: the camp's Load row offers
    /// Save as well. A host launch choice, like the debug menu, set before the
    /// first Run; a restored snapshot keeps the live session's choice.
    pub fn configure_camp_save(&mut self, enabled: bool) -> io::Result<()> {
        if self.interpreter.tick() != 0
            || self.transcript_replay
            || matches!(self.state, SessionState::Closed | SessionState::Failed)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "camp save requires a fresh playback session",
            ));
        }
        self.world.set_camp_save(enabled);
        Ok(())
    }

    /// Mod feature `global-friend-exp` for this launch: after a won battle's
    /// EXP award, every recruited friend who earned no award of their own
    /// gets `percent`% of the battle's EXP (`None` is off). A host launch choice,
    /// like camp save, set before the first Run; a restored snapshot keeps the
    /// live session's choice.
    /// Mod feature `kh2-combo` for this launch: Jack's Circle combo follows
    /// the mod's KH2 data (`None` is off). A host launch choice, set before the
    /// first Run; a restored snapshot keeps the live session's choice.
    pub fn configure_kh2_combo(
        &mut self,
        data: Option<crate::combat::kh2_combo::Data>,
    ) -> io::Result<()> {
        if self.interpreter.tick() != 0
            || self.transcript_replay
            || matches!(self.state, SessionState::Closed | SessionState::Failed)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the KH2 combo requires a fresh playback session",
            ));
        }
        self.world.set_kh2_combo(data);
        Ok(())
    }

    /// Debug launches only: Jack casts `spell` (0–5) at `level` (1–3) from
    /// each game tick listed, once a cast can start.
    pub fn configure_kh2_debug_casts(&mut self, casts: Vec<(u64, u8, u8)>) {
        self.world.set_kh2_debug_casts(casts);
    }

    /// Debug launches only: from each game tick listed, Jack starts his
    /// limit (command 0) or answers its prompt with the command given, once
    /// it is taken.
    pub fn configure_kh2_debug_limits(&mut self, commands: Vec<(u64, u16)>) {
        self.world.set_kh2_debug_limits(commands);
    }

    pub fn configure_global_friend_exp(&mut self, percent: Option<u32>) -> io::Result<()> {
        if self.interpreter.tick() != 0
            || self.transcript_replay
            || matches!(self.state, SessionState::Closed | SessionState::Failed)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "global friend EXP requires a fresh playback session",
            ));
        }
        self.world.set_global_friend_exp(percent);
        Ok(())
    }

    /// Queue one save-screen preparation for the next completed Run.
    pub fn request_prepare_normal_save(&mut self) -> io::Result<()> {
        if self.pending_normal_save || self.normal_save_result.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "a normal save request is already pending",
            ));
        }
        if self.transcript_replay
            || matches!(self.state, SessionState::Closed | SessionState::Failed)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "save request outside a live session",
            ));
        }
        self.pending_normal_save = true;
        Ok(())
    }

    /// Discard an unconsumed host request before a transport discontinuity.
    pub fn cancel_prepare_normal_save(&mut self) {
        self.pending_normal_save = false;
        self.normal_save_result = None;
    }

    /// Save payload creation is a simulation event: timestamp and encoding
    /// are recorded, and the shared fast RNG advances on this completed Run.
    pub fn request_native_save(
        &mut self,
        request: crate::normal_save_native::NativeSaveRequest,
    ) -> io::Result<()> {
        if self.pending_native_save.is_some() || self.native_save_result.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "native save already pending",
            ));
        }
        if self.transcript_replay
            || matches!(self.state, SessionState::Closed | SessionState::Failed)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "native save requires live session",
            ));
        }
        self.pending_native_save = Some(request);
        Ok(())
    }
    pub fn take_native_save_result(&mut self) -> Option<io::Result<Vec<u8>>> {
        self.native_save_result.take()
    }
    pub fn cancel_native_save(&mut self) {
        self.pending_native_save = None;
        self.native_save_result = None;
    }

    /// Consume the result only after the request's Run completed.
    pub fn take_normal_save_result(&mut self) -> Option<io::Result<crate::normal_save::SaveGame>> {
        self.normal_save_result.take()
    }
    /// What publication did with the shared pose pages: how many it built, how
    /// many it re-used, and what its own buffers retain.
    pub fn publication_stats(&self) -> PublicationStats {
        self.publication.stats()
    }

    /// Hold the newest published tick.
    pub fn latest(&mut self) -> Option<TickLease> {
        self.history.acquire_latest()
    }
    /// Hold one published tick.
    pub fn lease(&mut self, tick: Tick) -> Option<TickLease> {
        self.history.acquire(tick)
    }

    /// Retire this timeline. Outstanding leases stay readable but are now
    /// stale: their generation no longer matches [`Self::generation`], which is
    /// how queued work is invalidated without touching the reader.
    pub fn invalidate(&mut self) {
        self.generation = SessionGeneration(self.generation.0.saturating_add(1));
        self.history.retire();
        self.pending_movie_feedback = None;
        self.pending_dissolve_capture = None;
        self.pending_battle_capture = None;
        self.pending_wide_display = None;
        self.pending_dialogue_mode = None;
        self.pending_primary_voice_source = None;
        self.pending_speaker_angles = None;
        self.pending_sound_output = None;
        self.pending_battle_camera_homing = None;
        self.pending_settings_completion = None;
        self.settings_input_release = false;
        self.pending_window_inputs.clear();
        self.pending_save_load_events.clear();
        self.pending_normal_save = false;
        self.normal_save_result = None;
        self.pending_native_save = None;
        self.native_save_result = None;
        self.pending_movie_input = MovieInput::default();
        self.pending_title_after_reset = None;
        self.pending_title_sound_observation = None;
        self.prepared_reset_title = None;
        self.pending_pad_state = None;
        self.pending_map_loads.clear();
        self.assets.reset_map_preparation();
        self.transcript_replay = false;
        self.replay_target = None;
        self.replay_boundary_cursor = 0;
    }

    /// Close the session. The history stops accepting appends and existing
    /// leases stay readable; nothing is released twice.
    pub fn close(&mut self) {
        self.assets.reset_map_preparation();
        self.history.close();
        self.state = SessionState::Closed;
    }

    pub fn run(&mut self) -> io::Result<RunOutcome> {
        self.run_once().map(|(outcome, _)| outcome)
    }

    pub fn accuracy_stop(&self) -> Option<&crate::accuracy::UnsupportedBehavior> {
        self.accuracy_stop.as_ref()
    }

    /// Latch a typed refusal from an asynchronous output consumer at the current
    /// complete simulation boundary. That consumer must reject its unsupported
    /// output before calling this. Completed faithful Runs are not rolled back.
    /// The ordinary transcript/capture path preserves this stop across restore.
    pub fn halt_for_accuracy(&mut self, fault: crate::accuracy::UnsupportedBehavior) {
        if self.world.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict
            && self.accuracy_stop.is_none()
        {
            self.accuracy_stop = Some(fault);
        }
    }

    /// An asynchronous consumer has rejected its unsupported output and named
    /// a safe continuation. Return the sparse notice so the host can persist it
    /// immediately, even while no next Run is currently scheduled.
    pub fn record_preview_limitation(
        &mut self,
        fault: crate::accuracy::UnsupportedBehavior,
        action: &str,
    ) -> io::Result<Option<String>> {
        let opcode = fault.opcode;
        let message = self.world.preview_limitations.encounter(
            self.world.policy.accuracy,
            fault,
            self.world.map.displayed,
            action,
        )?;
        if let Some(message) = &message {
            self.world.note(
                Severity::Warning,
                "runtime.fallback",
                message.clone(),
                opcode,
            );
        }
        Ok(message)
    }

    pub fn run_once(&mut self) -> io::Result<(RunOutcome, RunTimings)> {
        if let Some(fault) = &self.accuracy_stop {
            return Err(fault.clone().into_error());
        }
        if let Some(reason) = self.bgm_service.as_ref().and_then(|port| port.failure()) {
            self.freeze_bgm_for_host()?;
            let fault = crate::accuracy::UnsupportedBehavior::new(
                "SC17",
                format!("music service: {reason}"),
                self.tick().0.saturating_add(1),
            );
            self.halt_for_accuracy(fault.clone());
            return Err(fault.into_error());
        }
        if let Some(error) = &self.bgm_host_error {
            return Err(self.bgm_dependency(format!("music service stopped: {error}")));
        }
        if self.world.policy.accuracy == crate::accuracy::AccuracyPolicy::Preview {
            let native_bgm = self.world.audio.native_bgm.clone();
            let result = self.run_once_inner();
            if result.is_err() {
                // Nothing rolls a failed Preview Run back, so World may differ
                // from the tick a deferred digest belongs to, and the guards
                // the failure latched must not refuse the next Run.
                self.deferred_digest = None;
                self.world.release_failed_run_guards();
                // The aborted BGM Run hands its callbacks to the next Run, so
                // the controller returns to before it observed them.
                self.world.audio.native_bgm = native_bgm;
                self.abort_native_bgm_run()?;
            } else {
                self.finish_native_bgm_run()?;
                self.release_unrecorded_bgm_journal();
            }
            return result;
        }
        let transaction_started = Instant::now();
        // Immutable provider caches may grow during a trial Run. All simulation,
        // pending requests and host input latches roll back before any publication.
        let world = self.world.clone();
        let trace_len = self.interpreter.trace().len();
        let interpreter = self.interpreter.transaction_snapshot();
        let state = self.state;
        let pending = (
            self.pending_movie_feedback,
            self.pending_movie_input,
            self.pending_pad_state,
            self.pending_dissolve_capture,
            self.pending_battle_capture,
            self.pending_wide_display,
            self.pending_dialogue_mode,
            self.pending_primary_voice_source.clone(),
            self.pending_speaker_angles,
            self.pending_sound_output,
            self.pending_battle_camera_homing,
            self.pending_settings_completion,
            self.pending_window_inputs.clone(),
            self.pending_save_load_events.clone(),
            self.pending_normal_save,
            self.pending_native_save,
            self.pending_title_after_reset,
            self.pending_title_sound_observation,
        );
        let replay = (
            self.replay_boundary_cursor,
            self.held_pad,
            self.voice_source.clone(),
            self.field_pad,
            self.settings_input_release,
        );
        let boundaries = self.movie_boundaries.clone();
        let map_readiness = self.map_readiness.clone();
        let map_readiness_tip = self.map_readiness_tip;
        let pending_maps = self.pending_map_loads.clone();
        let digest_before = self
            .defer_unread_live_digests
            .then(|| (self.deferred_digest.clone(), self.last_digest.clone()));
        match self.run_once_inner() {
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                // The rollback below returns World to the previous tick, so its
                // (possibly deferred) digest is current again.
                if let Some((deferred, last)) = digest_before {
                    self.deferred_digest = deferred;
                    self.last_digest = last;
                }
                let fault = error
                    .get_ref()
                    .and_then(|e| e.downcast_ref::<crate::accuracy::UnsupportedBehavior>())
                    .cloned()
                    .unwrap_or_else(|| {
                        crate::accuracy::UnsupportedBehavior::new(
                            "IN01",
                            error.to_string(),
                            self.world.tick(),
                        )
                    });
                self.world = world;
                self.assets.reset_map_preparation();
                self.assets.set_packing_files(&self.world.packing_files);
                self.interpreter.rollback(interpreter, trace_len);
                self.state = state;
                (
                    self.pending_movie_feedback,
                    self.pending_movie_input,
                    self.pending_pad_state,
                    self.pending_dissolve_capture,
                    self.pending_battle_capture,
                    self.pending_wide_display,
                    self.pending_dialogue_mode,
                    self.pending_primary_voice_source,
                    self.pending_speaker_angles,
                    self.pending_sound_output,
                    self.pending_battle_camera_homing,
                    self.pending_settings_completion,
                    self.pending_window_inputs,
                    self.pending_save_load_events,
                    self.pending_normal_save,
                    self.pending_native_save,
                    self.pending_title_after_reset,
                    self.pending_title_sound_observation,
                ) = pending;
                self.normal_save_result = None;
                self.native_save_result = None;
                (
                    self.replay_boundary_cursor,
                    self.held_pad,
                    self.voice_source,
                    self.field_pad,
                    self.settings_input_release,
                ) = replay;
                self.movie_boundaries = boundaries;
                self.map_readiness = map_readiness;
                self.map_readiness_tip = map_readiness_tip;
                self.pending_map_loads = pending_maps;
                self.sync_primary_voice_source()?;
                self.accuracy_stop = Some(fault.clone());
                self.abort_native_bgm_run()?;
                Err(fault.into_error())
            }
            Ok((outcome, mut timings)) => {
                self.finish_native_bgm_run()?;
                self.release_unrecorded_bgm_journal();
                drop((world, interpreter, pending, boundaries, pending_maps));
                let overhead = transaction_started.elapsed().saturating_sub(timings.total);
                timings.epilogue = timings.epilogue.saturating_add(overhead);
                timings.total = timings.total.saturating_add(overhead);
                Ok((outcome, timings))
            }
            result => {
                // No rollback: World may no longer match a deferred digest.
                self.deferred_digest = None;
                self.abort_native_bgm_run()?;
                result
            }
        }
    }

    /// One gameplay task's Run. Preview keeps playing past a task the engine
    /// cannot finish ([`Self::recover_phase`]); the Run loop itself owns Sync,
    /// Script, Sound and Publication.
    fn run_gameplay_phase(
        &mut self,
        phase: RunPhase,
        sync: f32,
        session_field: bool,
    ) -> io::Result<()> {
        match phase {
            RunPhase::BattleScene => {
                self.world.run_title_mode()?;
                // The game-mode change dispatches an accepted field mode 1 to
                // its field branch in the Scene Run.
                self.world
                    .run_field_mode(self.assets.as_mut(), &mut self.interpreter)?;
                if !self.world.native_reset_active() {
                    self.world.run_battle_scene(
                        self.assets.as_mut(),
                        &mut self.interpreter,
                        sync,
                    )?;
                }
            }
            RunPhase::EquipmentEffects => {
                // The global level-2 SE task comes after Scene but before
                // Script/actors. Its own gate still performs cleanup during
                // pause, so this phase remains in the outer loop.
                self.world.battle_tick_effects(
                    self.assets.as_mut(),
                    &mut self.interpreter,
                    sync,
                )?;
                if let Some(seed) = self.world.session_seed.as_ref() {
                    self.interpreter.values.global[52] = seed.state.global_values[52];
                    for flag in crate::world::special_effects::field_effect_flags() {
                        self.interpreter.flags.set(flag, seed.state.flags.get(flag));
                    }
                }
            }
            RunPhase::ActorAnimation => {
                #[cfg(feature = "step2-debug")]
                self.world.debug_menu_latch_field_step();
                self.world
                    .run_time_transition_scripts(&mut self.interpreter, self.assets.as_mut())?;

                self.world.battle.pad = self.field_pad;
                self.world.run_actor_animation(
                    self.assets.as_mut(),
                    sync,
                    &mut self.interpreter,
                )?;
            }
            RunPhase::Camera => {
                if !self.world.time_transition_camera_halted() {
                    self.world
                        .process_scene_camera(self.assets.as_mut(), sync)?;
                }
            }
            RunPhase::Background => {
                self.world.map_script_running = self.interpreter.script_running(
                    crate::world::map_change::MAP_SCRIPT_MODE,
                    crate::world::map_change::MAP_SCRIPT_NUMBER,
                );
                {
                    let Self {
                        world,
                        assets,
                        interpreter,
                        ..
                    } = self;
                    world.run_background_with_scripts(assets.as_mut(), sync, Some(interpreter))?;
                }

                self.drain_pending_script_starts()?;
            }
            RunPhase::Actors => {
                {
                    let Self {
                        world,
                        assets,
                        interpreter,
                        ..
                    } = self;
                    // The person submanager takes part in the actor phase
                    // from the game task's step 0 enabling the person manager
                    // until its task end disables it;
                    // World::field_active spans exactly that, whichever
                    // route started the session.
                    if world.field_active && !world.battle.active() {
                        // Derive script ownership before the actor manager consumes it.
                        world.refresh_person_script_ownership(interpreter);
                        world.sync_session_seed(&interpreter.flags, interpreter.values.global);
                    } else if !world.battle.active()
                        && (world.persons.requested_refresh || world.persons.rebuild_stage != 0)
                    {
                        crate::person::run_selection(world, assets.as_mut(), interpreter)?;
                    }
                    world.run_actor_managers(assets.as_mut(), sync, interpreter)?;
                    // Event Skip plays a walk or an animation a script waits
                    // on to its end, and the length of an event script's
                    // timer, fade or camera move, without cloth or particles.
                    const PASSES: u32 = 900;
                    let timed = |record: &crate::wait::TriggerRecord| {
                        record.kind == 1
                            && !record.non_blocking()
                            && f32::from_bits(record.payload) > 0.0
                    };
                    const STILL: u32 = 30;
                    let placed = |world: &World| -> Vec<crate::placement::Placement> {
                        world.actors.iter().map(|actor| actor.placement).collect()
                    };
                    let mut extra = 0;
                    let mut waited = 0;
                    let mut still = 0;
                    // The passes stand for Runs the world clock is stopped in;
                    // while it runs, the wait takes its own Runs.
                    while world.event_skip
                        && extra < PASSES
                        && !(0..2)
                            .any(|counter| world.world_time_enabled(counter, &interpreter.flags))
                    {
                        // A character's own script waiting on its walk is
                        // not the event's wait unless an event script waits
                        // for that script to end.
                        let own: Vec<usize> = {
                            let slots = interpreter.slots();
                            let mut awaited: Vec<usize> = Vec::new();
                            let mut from: Vec<usize> = (0..slots.len())
                                .filter(|&index| slots[index].live() && slots[index].mode() == 1)
                                .collect();
                            while let Some(index) = from.pop() {
                                for record in slots[index].triggers.iter().flatten() {
                                    if record.kind != 7 {
                                        continue;
                                    }
                                    let query = record.script_query();
                                    let query = crate::interpreter::SlotQuery {
                                        character: 0,
                                        variant: 0,
                                        mode: query.mode,
                                        script: query.script.map(u32::from),
                                    };
                                    let mut previous = -1;
                                    while let Some(found) = crate::interpreter::search_script_slot(
                                        slots, query, previous,
                                    ) {
                                        if !awaited.contains(&found) {
                                            awaited.push(found);
                                            from.push(found);
                                        }
                                        previous = found as i32;
                                    }
                                }
                            }
                            (0..slots.len())
                                .filter(|&index| {
                                    slots[index].live()
                                        && matches!(slots[index].mode(), 2 | 4)
                                        && !awaited.contains(&index)
                                })
                                .collect()
                        };
                        let pending = world.event_skip_backoff == 0 && {
                            let records: Vec<crate::wait::TriggerRecord> = interpreter
                                .slots()
                                .iter()
                                .filter(|slot| slot.live() && !own.contains(&slot.index))
                                .flat_map(|slot| slot.triggers.iter().flatten().copied())
                                .filter(|record| record.kind == 6 && record.flags & 0x0103 != 0)
                                .collect();
                            use crate::interpreter::ScriptHost;
                            let mut host = WorldHost {
                                world: &mut *world,
                                assets: assets.as_mut(),
                            };
                            records
                                .into_iter()
                                .any(|mut record| host.check_trigger_mut(&mut record) == Some(true))
                        };
                        // An event script's timer runs the actors for its
                        // length.
                        let timer = interpreter
                            .slots()
                            .iter()
                            .filter(|slot| slot.live() && slot.mode() == 1)
                            .flat_map(|slot| slot.triggers.iter().flatten())
                            .any(timed);
                        // So does its wait on a running fade or camera move.
                        let fading = world.event_skip_fading();
                        let panning = world.camera_system.system.has_timed_moves()
                            && !world.time_transition_camera_halted();
                        let showing = !pending && (fading || panning) && {
                            let records: Vec<crate::wait::TriggerRecord> = interpreter
                                .slots()
                                .iter()
                                .filter(|slot| slot.live() && slot.mode() == 1)
                                .flat_map(|slot| slot.triggers.iter().flatten().copied())
                                .filter(|record| {
                                    !record.non_blocking()
                                        && (record.kind == 3 && fading
                                            || record.kind == 5 && panning)
                                })
                                .collect();
                            use crate::interpreter::ScriptHost;
                            let mut host = WorldHost {
                                world: &mut *world,
                                assets: assets.as_mut(),
                            };
                            records
                                .into_iter()
                                .any(|mut record| host.check_trigger_mut(&mut record) == Some(true))
                        };
                        let timing = !pending && (timer || showing);
                        if pending {
                            waited += 1;
                        } else if !timing {
                            break;
                        }
                        // The Run's own actor step was the first of the wait:
                        // each pass first takes its time off the timers, the
                        // fade and the camera, and stops where they end.
                        if timing {
                            let mut ended = false;
                            for index in 0..interpreter.slots().len() {
                                let Some(slot) = interpreter.slot_mut(index) else {
                                    continue;
                                };
                                if !slot.live() || slot.mode() != 1 {
                                    continue;
                                }
                                for record in slot.triggers.iter_mut().flatten() {
                                    if timed(record) {
                                        let left = f32::from_bits(record.payload) - sync;
                                        record.payload = left.to_bits();
                                        ended |= left <= 0.0;
                                    }
                                }
                            }
                            if ended {
                                break;
                            }
                            world.event_skip_step_fades(sync)?;
                            if world.camera_system.system.has_timed_moves()
                                && !world.time_transition_camera_halted()
                            {
                                world.run_camera(assets.as_mut(), sync)?;
                            }
                            // The script's own wait says when the fade or
                            // the camera move is over.
                            let waiting = timer || {
                                let records: Vec<crate::wait::TriggerRecord> = interpreter
                                    .slots()
                                    .iter()
                                    .filter(|slot| slot.live() && slot.mode() == 1)
                                    .flat_map(|slot| slot.triggers.iter().flatten().copied())
                                    .filter(|record| {
                                        !record.non_blocking()
                                            && (record.kind == 3 || record.kind == 5)
                                    })
                                    .collect();
                                use crate::interpreter::ScriptHost;
                                let mut host = WorldHost {
                                    world: &mut *world,
                                    assets: assets.as_mut(),
                                };
                                records.into_iter().any(|mut record| {
                                    host.check_trigger_mut(&mut record) == Some(true)
                                })
                            };
                            if !waiting {
                                break;
                            }
                        }
                        // A choice is the player's: the passes stop at it.
                        if world.talk.runtime.balloon.is_live() || world.event_skip_window_choice()
                        {
                            break;
                        }
                        // An open dialogue takes each pass as a Run too.
                        if world.talk.runtime.window_state() != crate::message::WindowState::Closed
                        {
                            world.run_message_with_interpreter(
                                assets.as_mut(),
                                sync,
                                interpreter,
                            )?;
                        }
                        let before = timing.then(|| placed(world));
                        world.run_actor_stages(
                            assets.as_mut(),
                            sync,
                            Some(&mut *interpreter),
                            &crate::animation_driver::ENGINE_STAGES[..7],
                            true,
                        )?;
                        extra += 1;
                        // Time nobody moves in is passed over.
                        if before.is_some_and(|before| before == placed(world)) {
                            still += 1;
                        } else {
                            still = 0;
                        }
                        if still == STILL {
                            let mut passed_over = 0.0_f32;
                            for index in 0..interpreter.slots().len() {
                                let Some(slot) = interpreter.slot_mut(index) else {
                                    continue;
                                };
                                if !slot.live() || slot.mode() != 1 {
                                    continue;
                                }
                                for record in slot.triggers.iter_mut().flatten() {
                                    if timed(record) {
                                        passed_over =
                                            passed_over.max(f32::from_bits(record.payload));
                                        record.payload = 0.0_f32.to_bits();
                                    }
                                }
                            }
                            // The fade and the camera still take the time
                            // passed over.
                            while passed_over > sync && sync > 0.0 {
                                world.event_skip_step_fades(sync)?;
                                if world.camera_system.system.has_timed_moves()
                                    && !world.time_transition_camera_halted()
                                {
                                    world.run_camera(assets.as_mut(), sync)?;
                                }
                                passed_over -= sync;
                            }
                            break;
                        }
                    }
                    // A wait that outlasts the passes is not one the actors
                    // end on their own; leave it to ordinary Runs for a while.
                    if waited == PASSES {
                        world.event_skip_backoff = 120;
                    } else {
                        world.event_skip_backoff = world.event_skip_backoff.saturating_sub(1);
                    }
                }
                // Collision's immediate map starts precede the game task's pad
                // control.
                self.drain_pending_script_starts()?;
            }
            RunPhase::DynamicsParticles => {
                self.world
                    .run_late_simulation(self.assets.as_mut(), sync, &mut self.interpreter)?
            }
            RunPhase::CameraTasks => {
                if !self.world.time_transition_camera_halted() {
                    self.world.finish_camera_tasks(self.assets.as_mut());
                }
                #[cfg(feature = "step2-debug")]
                self.world.publish_debug_camera_output(sync)?;
            }
            RunPhase::SourceMatrices => self.world.update_spatial_sources(self.assets.as_mut())?,
            RunPhase::AutoFocus => {
                if !self.world.time_transition_camera_halted() {
                    self.world.run_auto_focus(self.assets.as_mut(), sync);
                }
            }
            RunPhase::PrimitiveAnimation => {
                self.world.script_sprites.run(sync)?;
                self.world.run_battle_presentation_primitives(sync)?;
            }
            RunPhase::Message => {
                let Self {
                    world,
                    assets,
                    interpreter,
                    ..
                } = self;
                world.run_battle_countdown_window(assets.as_mut(), interpreter)?;
                world.run_battle_tactics_window(
                    assets.as_mut(),
                    world.battle.pad,
                    sync,
                    interpreter,
                )?;
                world.run_battle_results_window(
                    assets.as_mut(),
                    world.battle.pad,
                    sync,
                    interpreter,
                )?;
                world.run_battle_presentation_windows_with_assets(assets.as_mut(), sync)?;

                world.run_message_pass(assets.as_mut(), sync, interpreter, true)?;
            }
            RunPhase::Fade => {
                self.world
                    .run_battle_presentation_fade(sync, &mut self.interpreter.random)?;
            }
            RunPhase::ModelResources => {
                self.world
                    .run_shared_model_resources(self.assets.as_mut())?;
            }
            RunPhase::BattleMain => {
                if !self.world.native_reset_active() {
                    self.world.run_battle_main(
                        self.assets.as_mut(),
                        &mut self.interpreter,
                        sync,
                    )?;
                }
            }
            RunPhase::FieldControl => {
                {
                    let Self {
                        world,
                        assets,
                        interpreter,
                        ..
                    } = self;
                    let field_starting = world.battle_field_starting();
                    if world.battle.field_boot.is_some() {
                        world.run_battle_field_return(assets.as_mut(), interpreter)?;
                    }
                    // The game task runs after the scene's after-step. In
                    // particular, Collision's map script gets the Circle edge
                    // before the look-around check can start an NPC. A
                    // released field row has left the task list.
                    let field_removed = world.field_task_removed();
                    if (session_field || world.field_active)
                        && !world.battle.active()
                        && !world.native_reset_active()
                        && !field_starting
                        && !field_removed
                    {
                        #[cfg(feature = "step2-debug")]
                        world.poll_debug_map_change();
                        world.refresh_person_script_ownership(interpreter);
                        world.sync_session_seed(&interpreter.flags, interpreter.values.global);

                        world.run_field_control(
                            assets.as_mut(),
                            sync,
                            self.field_pad,
                            interpreter,
                        )?;
                        world.run_hero_speed_smoke(sync, interpreter)?;
                        world.refresh_person_script_ownership(interpreter);
                        crate::person::run(world, assets.as_mut(), interpreter)?;
                        world.run_event_leave_field(interpreter.flags.get(0));
                        world.event_leave.apply_pauses(&world.actors, interpreter);
                        world.sync_session_seed(&interpreter.flags, interpreter.values.global);
                    }
                    if (session_field || world.field_active)
                        && !world.battle.active()
                        && !field_starting
                    {
                        let hero = u32::from(world.policy.current_character);
                        if let Some(player) = world.actors.find_any_variant(hero)
                            && !field_removed
                        {
                            world.run_field_transition(
                                assets.as_mut(),
                                player,
                                hero,
                                |world, assets, condition| {
                                    let mut host = WorldHost { world, assets };
                                    let result = interpreter.field_condition(
                                        &mut host,
                                        condition.id,
                                        condition.operand,
                                    );
                                    if let Some(diagnostic) = result.diagnostic {
                                        return Err(io::Error::other(format!(
                                            "field exit condition unavailable: {}",
                                            diagnostic.message
                                        )));
                                    }
                                    Ok(result.result)
                                },
                            )?;
                        }
                        for (flag, value) in std::mem::take(&mut world.field_transition_flags) {
                            interpreter.flags.set(flag, value);
                        }
                    }
                }
                self.drain_pending_script_starts()?;
            }
            RunPhase::Vibration => self.world.run_vibration(sync, self.interpreter.tick())?,
            RunPhase::FormationPause => self.world.battle_formation_pause_run(sync)?,
            RunPhase::BattleVisuals => {
                self.world
                    .battle_run_visual_synchronizers(self.assets.as_mut())?;
                self.world.battle_run_hitmark_rotation_tasks(
                    self.assets.as_mut(),
                    &mut self.interpreter.random,
                )?;
                self.world
                    .battle_run_ailment_visual_tasks(self.assets.as_mut(), sync)?;
                self.world
                    .battle_myopia_mosaic_run(self.world.in_game_pause.last_mask != 0);
            }
            RunPhase::CharacterTails => self.world.run_character_tails(self.assets.as_mut())?,
            RunPhase::Projectors => self
                .world
                .run_map_projectors_task(self.assets.as_mut(), sync)?,
            RunPhase::ViewCulling => self.world.run_view_culling(self.assets.as_mut())?,
            RunPhase::Modifiers => self.world.run_wave_modifiers(
                self.assets.as_mut(),
                sync,
                &mut self.interpreter.random,
            )?,
            RunPhase::CharaDisp => self.world.run_chara_disp(&mut self.interpreter),
            RunPhase::BattleVisualTail => self.world.battle_myopia_cure_run()?,
            RunPhase::Sync
            | RunPhase::CampTask
            | RunPhase::Script
            | RunPhase::Sound
            | RunPhase::Movie
            | RunPhase::Publication => {}
        }
        Ok(())
    }

    /// Whether Preview keeps playing past this failure. Waits and
    /// cancellations are control flow, not failures.
    fn preview_recovers(&self, error: &io::Error) -> bool {
        self.world.policy.accuracy == crate::accuracy::AccuracyPolicy::Preview
            && !matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            )
    }

    /// Preview keeps playing past a gameplay task the engine cannot finish:
    /// the rest of that task's Run is skipped, the failure is logged (and
    /// shown as a notice), and the Run continues with the next phase. Strict
    /// stops, as before.
    fn recover_phase(&mut self, phase: RunPhase, result: io::Result<()>) -> io::Result<()> {
        let error = match result {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        if !self.preview_recovers(&error) {
            return Err(error);
        }
        let fault = crate::accuracy::UnsupportedBehavior::new(
            "RC02",
            format!("{phase:?} phase: {error}"),
            self.world.tick(),
        );
        self.world.release_failed_run_guards();
        self.world
            .accuracy_limitation(fault, "rest of the phase skipped for this frame")
    }

    fn run_once_inner(&mut self) -> io::Result<(RunOutcome, RunTimings)> {
        if matches!(self.state, SessionState::Closed | SessionState::Failed) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "closed or failed session cannot run",
            ));
        }
        self.world.apply_confirm_layout();
        // In the field a requested Event Skip starts when a scene can be
        // skipped, and a running one ends at the first thing that stops it.
        if self.is_field() {
            let requested = self.pending_event_skip.take();
            if self.world.event_skip {
                self.world.event_skip =
                    self.event_skip_barrier().is_none() && !self.event_skip_script_left();
                self.event_skip_silence = !self.world.event_skip;
            } else if let Some(partial) = requested
                && self.event_skip_available()
            {
                self.event_skip_scope = partial.then(|| self.event_skip_script()).flatten();
                self.event_skip_silence = true;
                self.world.event_skip = true;
            }
        }
        let title_after_reset = self
            .pending_title_after_reset
            .or_else(|| self.recorded_title_after_reset(self.tick().0.saturating_add(1)));
        // Starting the title changes World before the camp-settings wait below
        // can still refuse this Run, and the host may save during that wait.
        // Fold the previous tick's deferred digest while World is unchanged.
        if title_after_reset.is_some() || self.world.camp_settings_request().is_some() {
            self.resolve_deferred_digest();
        }
        if let Some(save_available) = title_after_reset {
            self.admit_native_title_after_reset(save_available)?;
        }
        if let Some(request) = self.world.camp_settings_request() {
            let recorded_completion = self
                .transcript_replay
                .then(|| {
                    self.movie_boundaries
                        .iter()
                        .find(|record| record.tick == self.tick().0.saturating_add(1))
                        .and_then(|record| record.settings_completion)
                })
                .flatten();
            if self
                .pending_settings_completion
                .or(recorded_completion)
                .is_none_or(|completion| completion.request != request)
            {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "camp settings is waiting for its host completion",
                ));
            }
        }
        // `MapLoadRequested` is raised by a completed Run (or by initial field
        // entry before tick one). Prepare its complete map archive here, at the
        // application boundary before the next Sync. No source I/O can leak
        // into Background, Script, Actors or Publication.
        let mut preparation_probe =
            PreparationProbe::start(self.tick().0 + 1, self.world.map.displayed);
        self.world.prepare_battle_sources(self.assets.as_mut())?;
        let mut banks = Vec::new();
        if self.world.battle.active()
            || self.world.battle.field_boot.is_some()
            || self
                .world
                .audio
                .native_bgm
                .as_ref()
                .is_some_and(|owner| owner.has_native_sound())
        {
            let pending: Vec<_> = self.world.audio.pending_sound_banks().collect();
            for request in pending {
                let admission = match self
                    .assets
                    .prepare_sound_bank(request.kind(), request.alias)
                {
                    Ok(admission) => admission,
                    // Preview: an unreadable source loads nothing, like an
                    // absent one, and the Run goes on.
                    Err(error) if self.preview_recovers(&error) => {
                        let fault = crate::accuracy::UnsupportedBehavior::new(
                            "RC04",
                            format!(
                                "battle sound source {}/{}: {error}",
                                request.kind(),
                                request.alias
                            ),
                            self.world.tick(),
                        );
                        self.world
                            .accuracy_limitation(fault, "sound bank skipped")?;
                        None
                    }
                    Err(error) => return Err(error),
                };
                let Some(admission) = admission else {
                    self.world.audio.abandon_sound_bank(request);
                    continue;
                };
                banks.push(crate::world::audio::SoundBankSource {
                    request,
                    content_digest: admission.content_digest,
                    bytes: admission.bytes,
                    sequence_count: Some(admission.sequence_count),
                });
            }
        }
        self.queue_world_map_load_requests();
        let map_admissions = self.service_pending_map_loads()?;
        self.world.bind_field_landscape(self.assets.as_mut())?;
        if let Some(probe) = &mut preparation_probe {
            probe.mark("maps");
        }
        self.world
            .prepare_pending_script_resources(self.assets.as_mut())?;
        if let Some(probe) = &mut preparation_probe {
            probe.mark("script-resources");
        }
        if ((self.world.game_mode.menu.active && self.world.game_mode.menu.kind == 3)
            || self.world.messages.windows.get(22).is_some())
            && self.world.camp_cursor_layout.is_none()
        {
            if let Some(archive) = self.assets.script_paf(5)? {
                self.world.camp_cursor_layout = Some(std::sync::Arc::new(
                    crate::world::camp_cursor_layout::CampCursorLayout::load(&archive)?,
                ));
            } else {
                self.world.refuse_accuracy(
                    "CB10c",
                    "Camp cursor PAF5 geometry unavailable; cursor position kept",
                );
            }
        }
        if self.world.game_mode.menu.active
            && self.world.game_mode.menu.kind == 3
            && self.world.camp_item_sort_keys.is_none()
        {
            // The camp item list binds the item sort table at init.
            self.world.camp_item_sort_keys = self.assets.camp_item_sort_keys()?;
        }
        if self.world.messages.windows.needs_card_cursor_layout()
            && self.world.card_cursor_layout.is_none()
        {
            if let Some(archive) = self.assets.script_paf(8)? {
                self.world.card_cursor_layout = Some(std::sync::Arc::new(
                    crate::world::card_cursor_layout::CardCursorLayout::load(&archive)?,
                ));
            } else {
                self.world.refuse_accuracy(
                    "CB10c",
                    "field window cursor PAF8 geometry unavailable; cursor position kept",
                );
            }
        }
        if self
            .world
            .application
            .records
            .iter()
            .enumerate()
            .any(|(index, row)| {
                row.number == 3
                    && row.status != 0
                    && self.world.application.artifacts[index].is_none()
            })
        {
            match self.assets.prepare_process_task(3)? {
                Some(artifact) => {
                    if !self.world.publish_camp_application_artifact(artifact) {
                        return Err(io::Error::other(
                            "camp task artifact no longer owns its pending row",
                        ));
                    }
                }
                None => {
                    return Err(crate::accuracy::UnsupportedBehavior::new(
                        "FL02",
                        "camp task source preparation has no owner",
                        self.tick().0 + 1,
                    )
                    .into_error());
                }
            }
        }
        if self
            .world
            .application
            .records
            .iter()
            .enumerate()
            .any(|(index, row)| {
                row.number == 4
                    && row.status == 1
                    && self.world.application.artifacts[index].is_none()
            })
        {
            match self.assets.prepare_process_task(4)? {
                Some(artifact) => {
                    if !self
                        .world
                        .publish_battle_preload_application_artifact(artifact)
                    {
                        return Err(io::Error::other(
                            "battle preload artifact no longer owns its pending row",
                        ));
                    }
                }
                None => {
                    return Err(crate::accuracy::UnsupportedBehavior::new(
                        "FL02",
                        "battle preload source preparation has no owner",
                        self.tick().0 + 1,
                    )
                    .into_error());
                }
            }
        }
        if self.world.battle.runtime.is_some()
            && self
                .world
                .application
                .records
                .iter()
                .enumerate()
                .any(|(index, row)| {
                    row.number == 5
                        && row.status == 1
                        && self.world.application.artifacts[index].is_none()
                })
        {
            let artifact = self.assets.prepare_process_task(5)?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "battle results task source is absent",
                )
            })?;
            if artifact.number != 5 || artifact.disk != 31 || artifact.overlay_index != 6 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "battle results task source binding mismatch",
                ));
            }
            // Task 5 is a code overlay without a task class. Window 3's
            // overlay-running test admits the loaded readiness-3 owner,
            // including while the process task's hold flag remains set.
            if !self.world.application.publish_artifact(artifact)
                || !self.world.application.publish_preloaded(5)
            {
                return Err(io::Error::other(
                    "battle results task source lost its pending row",
                ));
            }
            self.world
                .messages
                .windows
                .set_overlay_running(crate::message::window::Overlay::BattleEnd, true);
        }
        // The field game-mode change's process task (2, 3) also asks for the
        // field source when no field row was live.
        if (self.world.battle.runtime.is_some() || self.world.game_mode.pending == 1)
            && self
                .world
                .application
                .records
                .iter()
                .enumerate()
                .any(|(index, row)| {
                    row.number == 2
                        && row.status == 1
                        && self.world.application.artifacts[index].is_none()
                })
        {
            let artifact = self.assets.prepare_process_task(2)?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "battle return field task source is absent",
                )
            })?;
            if !self.world.application.publish_artifact(artifact)
                || !self.world.application.publish_source_loaded(2)
            {
                return Err(io::Error::other(
                    "field return task source lost its pending row",
                ));
            }
        }
        if self.world.application.talk_paf_slot3_loading() == Some(true) {
            match self.assets.script_paf(2)? {
                Some(archive) if self.world.application.publish_talk_primitive(&archive) => {
                    self.world.script_sprites.admit_prepared_paf(3, archive)?;
                }
                _ => {
                    return Err(crate::accuracy::UnsupportedBehavior::new(
                        "WG01",
                        "requested talk PAF slot3 has no prepared source archive",
                        self.tick().0 + 1,
                    )
                    .into_error());
                }
            }
        }
        self.world
            .prepare_pending_model_reads(self.assets.as_mut())?;
        if let Some(probe) = &mut preparation_probe {
            probe.mark("task-and-model-resources");
        }
        self.world.storage_queue_idle = self.assets.storage_queue_idle();
        if self.world.event_file_ready_tick == u64::MAX {
            self.world.refresh_script_file(self.assets.as_mut())?;
        }
        // No readiness input commits until every pre-Sync provider operation
        // has succeeded. A transient IO retry cannot lose a ready map.
        self.stage_bgm_with_banks(&banks)?;
        // Publish only after the sound service accepted the bindings. A failed
        // or replaced request cannot complete a newer request for this slot.
        for bank in banks {
            self.world.audio.admit_sound_bank_with_count(
                bank.request,
                bank.content_digest,
                bank.bytes,
                bank.sequence_count,
            );
        }
        self.commit_map_readiness(map_admissions)?;
        // The previous Run's published list was painted.
        self.world.global_visual.finish_persistence_painting();
        if self.world.global_visual.source_qualified_host_aa() {
            // Host source preparation can fail before a Run. Commit the
            // early header only once those admissions succeed, still
            // before Sync/task callbacks and the published prepared list.
            self.world
                .global_visual
                .begin_main_loop(&mut self.world.application.flags_174)?;
        }
        let mut timer = RunTimer::start();
        let mut report = RunReport::default();
        let mut sync = 1.0f32;
        let mut publication_refused = None;
        let mut digest = String::new();
        let mut movie = MoviePublication::default();
        let mut audio = crate::world::AudioPublication::default();
        let mut prepare_normal_save = false;
        let mut recorded_normal_save = false;
        let mut native_save = None;
        let mut recorded_native_save = false;
        let session_field = self.is_field();
        let mut simulation_held = false;
        let mut scene_after_held = false;
        let mut host_held = false;
        let mut camp_window_directions = 0u16;
        let mut camp_window_edges = 0u16;
        let mut movie_input = MovieInput::default();
        let mut movie_feedback = None;
        // Host diagnostics only, like `LYCORIS_ANIMATION_PROBE`: read once,
        // bounded, never part of a Run's state, a report or a digest. The
        // value is a millisecond threshold; a phase slower than it names
        // itself once per occurrence, at most 4,096 times per process.
        static PHASE_PROBE: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
        static PHASE_PROBE_ROWS: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let phase_probe = *PHASE_PROBE.get_or_init(|| {
            std::env::var("LYCORIS_RUN_PHASE_PROBE")
                .ok()
                .and_then(|value| value.parse::<f64>().ok())
        });
        for phase in RUN_ORDER {
            if phase == RunPhase::Script {
                scene_after_held = self.world.scene_pause_mask() != 0;
                if scene_after_held && !host_held {
                    self.interpreter.set_tick(self.world.tick());
                    report.tick = self.world.tick();
                    report.active = self.interpreter.active_slots();
                }
            }
            // Pausing the scene clears elapsed time. Independently scheduled
            // callbacks retain sync. A host-only debug stop is separate.
            if self.world.in_game_pause.holds_simulation() {
                match phase {
                    RunPhase::DynamicsParticles => {
                        self.world.held_dynamics_tasks(sync);
                        self.world.held_particle_tasks(
                            self.assets.as_mut(),
                            sync,
                            &mut self.interpreter.random,
                        );
                    }
                    RunPhase::CameraTasks | RunPhase::AutoFocus | RunPhase::Modifiers => {
                        let result = self.run_gameplay_phase(phase, 0., session_field);
                        self.recover_phase(phase, result)?;
                    }
                    _ => {}
                }
            }
            let skip = match phase {
                RunPhase::Script
                | RunPhase::ActorAnimation
                | RunPhase::Camera
                | RunPhase::Background
                | RunPhase::Actors
                | RunPhase::Message
                | RunPhase::Fade
                | RunPhase::Sound => scene_after_held || host_held,
                _ => simulation_held,
            };
            if skip
                && !(phase == RunPhase::BattleScene && self.world.in_game_pause.last_mask & 3 == 0)
                && !phase.runs_while_held()
            {
                timer.charge(phase.stage());
                continue;
            }
            let phase_started = phase_probe.map(|_| Instant::now());
            let mut publication_probe = None;
            match phase {
                RunPhase::Sync => {
                    // Elapsed playtime belongs to the vsync handler, outside
                    // the scene's pause gate.
                    if let Some(clock) = self.world.playtime.as_mut() {
                        clock.advance();
                    }
                    // The scene samples a random number before its pause test; that outer
                    // scene sample still occurs while gameplay is suspended.
                    self.interpreter.refresh_scene_random();

                    // Input uses the previous update's frame clock.
                    let pad_sync = self.world.frame_sync();
                    sync = self.world.latch_frame_sync();
                    self.world.battle.presentation.set_sync(sync)?;

                    self.world
                        .set_tick(self.interpreter.tick().saturating_add(1));
                    // The skip's sound stop belongs to this Run's tick.
                    if std::mem::take(&mut self.event_skip_silence) {
                        if self.world.event_skip {
                            self.world.silence_for_event_skip();
                        } else {
                            self.world.silence_after_event_skip();
                        }
                    }
                    // Music asked for after the last Run's sound step.
                    self.flush_event_skip_music();
                    self.world.movie.set_generation(self.generation.0);
                    let boundary_tick = self.world.tick();
                    let boundary = if self.transcript_replay {
                        let boundary = self
                            .movie_boundaries
                            .get(self.replay_boundary_cursor)
                            .filter(|record| record.tick == boundary_tick)
                            .cloned();
                        if boundary.is_some() {
                            self.replay_boundary_cursor += 1;
                        }
                        boundary
                    } else {
                        let input = std::mem::take(&mut self.pending_movie_input);
                        let feedback = self.pending_movie_feedback.take();
                        let pad = self.pending_pad_state.take();
                        let dissolve_capture = self.pending_dissolve_capture.take();
                        let battle_capture = self.pending_battle_capture.take();
                        let wide_display = self.pending_wide_display.take();
                        let dialogue_mode = self.pending_dialogue_mode.take();
                        let primary_voice_source = self.pending_primary_voice_source.take();
                        let speaker_angles = self.pending_speaker_angles.take();
                        let sound_output = self.pending_sound_output.take();
                        let battle_camera_homing = self.pending_battle_camera_homing.take();
                        let settings_completion = self.pending_settings_completion.take();
                        let title_after_reset = self.pending_title_after_reset.take();
                        let title_sound_observation = self.pending_title_sound_observation.take();
                        let window_inputs = std::mem::take(&mut self.pending_window_inputs);
                        let save_load_events = std::mem::take(&mut self.pending_save_load_events);
                        if input != MovieInput::default()
                            || feedback.is_some()
                            || pad.is_some()
                            || dissolve_capture.is_some()
                            || battle_capture.is_some()
                            || wide_display.is_some()
                            || dialogue_mode.is_some()
                            || primary_voice_source.is_some()
                            || speaker_angles.is_some()
                            || sound_output.is_some()
                            || battle_camera_homing.is_some()
                            || settings_completion.is_some()
                            || title_after_reset.is_some()
                            || title_sound_observation.is_some()
                            || !window_inputs.is_empty()
                            || !save_load_events.is_empty()
                            || self.pending_normal_save
                            || self.pending_native_save.is_some()
                        {
                            let record = MovieBoundaryRecord {
                                tick: boundary_tick,
                                movie_input: input,
                                movie_feedback: feedback,
                                pad,
                                dissolve_capture,
                                battle_capture,
                                wide_display,
                                dialogue_mode,
                                sound_output,
                                battle_camera_homing,
                                settings_completion,
                                window_inputs,
                                save_load_events,
                                primary_voice_source,
                                speaker_angles,
                                prepare_normal_save: false,
                                native_save: None,
                                title_after_reset,
                                title_sound_observation,
                            };
                            if self.recording {
                                self.movie_boundaries.push(record.clone());
                            }
                            Some(record)
                        } else {
                            None
                        }
                    };
                    let title_sound_observation = boundary
                        .as_ref()
                        .and_then(|record| record.title_sound_observation);
                    if title_sound_observation.is_some() {
                        self.validate_retained_title_sound_observation()?;
                    }
                    // A host readout belongs to exactly one Run. Missing input
                    // is unknown, including after a checkpoint or host stop.
                    self.world.audio.title_sound_observation = title_sound_observation;
                    recorded_normal_save = boundary
                        .as_ref()
                        .is_some_and(|record| record.prepare_normal_save);
                    prepare_normal_save =
                        recorded_normal_save || std::mem::take(&mut self.pending_normal_save);
                    native_save = boundary.as_ref().and_then(|record| record.native_save);
                    recorded_native_save = native_save.is_some();
                    if native_save.is_none() {
                        native_save = self.pending_native_save.take();
                    }
                    if let Some(on) = boundary.as_ref().and_then(|record| record.wide_display) {
                        self.world.set_wide_display(on);
                    }
                    if let Some(mode) = boundary.as_ref().and_then(|record| record.dialogue_mode) {
                        self.world.set_dialogue_mode(mode);
                    }
                    if let Some(angles) = boundary.as_ref().and_then(|record| record.speaker_angles)
                    {
                        self.world.set_speaker_angles(angles.map(f32::from_bits));
                    }
                    if let Some(switch) = boundary
                        .as_ref()
                        .and_then(|record| record.primary_voice_source.as_ref())
                    {
                        self.assets
                            .set_primary_voice_source(switch.path.as_deref(), &switch.plan)?;
                        self.voice_source.clone_from(&switch.path);
                        self.voice_plan.clone_from(&switch.plan);
                    }
                    if let Some(mode) = boundary.as_ref().and_then(|record| record.sound_output) {
                        self.world.set_sound_output(mode)?;
                    }
                    if let Some(homing) = boundary
                        .as_ref()
                        .and_then(|record| record.battle_camera_homing)
                    {
                        self.world
                            .session_seed
                            .as_mut()
                            .ok_or_else(|| {
                                io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "replayed battle camera setting has no native configuration",
                                )
                            })?
                            .state
                            .config
                            .set_battle_camera_homing(homing);
                    }
                    if let Some(completion) = boundary
                        .as_ref()
                        .and_then(|record| record.settings_completion)
                    {
                        self.world
                            .game_mode
                            .menu
                            .complete_settings(completion.request, completion.outcome)?;
                        if let Some(option) = completion.vibration {
                            self.world
                                .set_native_vibration_option(option.enabled, option.confirmation);
                        }
                        if let Some(homing) = completion.battle_camera_homing {
                            self.world
                                .session_seed
                                .as_mut()
                                .ok_or_else(|| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "replayed battle camera option has no native configuration",
                                    )
                                })?
                                .state
                                .config
                                .set_battle_camera_homing(homing);
                        }
                        // Reset the pad's held/repeat state at the recorded
                        // Sync, equally for live, seek and portable replay.
                        // Clearing it on host acknowledgment would leave
                        // replay's original confirm held after child return.
                        self.world.pad.held = 0;
                        self.world.pad.edge = 0;
                        self.world.pad.reset_window_repeat();
                    }
                    if let Some(boundary) = &boundary {
                        for event in &boundary.save_load_events {
                            event.apply(
                                &mut self.world.messages.windows,
                                self.interpreter.values.global[64],
                            )?;
                            self.world.sync_save_load_audio();
                            // A written save becomes the game's own save.
                            if let Some(crc) =
                                self.world.messages.windows.take_save_load_saved_crc()
                            {
                                self.interpreter.values.global[64] = crc;
                                if let Some(seed) = self.world.session_seed.as_mut() {
                                    let flags = seed.state.flags.clone();
                                    let mut values = seed.state.global_values;
                                    values[64] = crc;
                                    seed.state.update_script_domains(&flags, values);
                                }
                            }
                        }
                        for input in &boundary.window_inputs {
                            self.world.push_window_input(*input);
                        }
                    }
                    let mut input = boundary
                        .as_ref()
                        .map_or_else(MovieInput::default, |record| record.movie_input);

                    if let Some(pad) = boundary.as_ref().and_then(|record| record.pad) {
                        self.held_pad = Some((pad, boundary_tick));
                    }
                    if let Some((mut pad, pad_tick)) = self.held_pad {
                        if pad_tick != boundary_tick {
                            pad.pressed = 0;
                            pad.released = 0;
                        }
                        // The pad read compares this sample with the words the
                        // previous Run stored (held here as warp/right axes).
                        let [lx, ly] = self.world.warp_axis.map(i32::from);
                        let [rx, ry] = self.world.right_stick_axis.map(i32::from);
                        pad.zero_sign_flips([lx, ly, rx, ry]);
                        self.field_pad = pad;
                        // The pad read ORs the left stick's directions into the
                        // held word only while the "left stick acts as D-pad"
                        // byte is non-zero; with it clear the stick sets no
                        // direction bit, so the new-press and repeat words
                        // carry none either.
                        let directions = if *self.world.stick_as_dpad_mut() != 0 {
                            pad.native_direction_bits()
                        } else {
                            0
                        };
                        // The pad's edge word is held & !the previous Run's
                        // held, which carried the directions that Run folded,
                        // if any.
                        let previous_directions =
                            std::mem::replace(&mut self.world.pad.stick_directions, directions);
                        let pressed = pad.pressed | (directions & !previous_directions);
                        self.world.pad.held |= pad.held | directions;
                        self.world.pad.edge |= pressed;
                        let window_repeat = self.world.pad.window_repeat_with_sync(
                            pad.held | directions,
                            pressed,
                            pad_sync,
                        );
                        self.world
                            .messages
                            .windows
                            .set_save_load_pad(pressed, window_repeat);
                        // Camp lists also page from this repeat word, so keep
                        // L2/R2.
                        camp_window_directions =
                            window_repeat & (0x00f0 | crate::pad::L2 | crate::pad::R2);
                        camp_window_edges = pressed & 0x00f0;
                        if self.world.run_input.is_none() {
                            // A newly pressed button drops the directions.
                            let shoulder = self.world.messages.windows.shoulder_input(pressed);
                            self.world.run_input = crate::world::pad::window_input_from_words(
                                pressed,
                                window_repeat,
                                shoulder,
                            );
                        }
                        // The movie manager stops a skippable movie on the
                        // repeat word's Start, not the held one.
                        input.buttons |= window_repeat;
                    }
                    self.world.warp_axis = self
                        .field_pad
                        .native_stick_position()
                        .map(|axis| axis as i16);
                    self.world.right_stick_axis = self
                        .field_pad
                        .native_right_stick_position()
                        .map(|axis| axis as i16);
                    self.world.run_pause_watcher(pad_sync);
                    #[cfg(feature = "step2-debug")]
                    let debug_clears_input_pulses = self.world.debug_menu.clears_input_pulses();
                    #[cfg(feature = "step2-debug")]
                    let debug_held = {
                        let can_open = self.world.debug_menu_enabled
                            && self.world.application.flags_176 & 0x10 != 0
                            && self.world.native_pause_gate().admission()
                                == crate::world::script_pause::PauseAdmission::Allowed
                            && self.world.system_parameters.app_flags_177() & 0x80 == 0;
                        self.world.debug_menu_run_pad(
                            self.assets.as_mut(),
                            &mut self.interpreter,
                            self.field_pad,
                            can_open,
                        )?
                    };
                    #[cfg(not(feature = "step2-debug"))]
                    let debug_held = false;
                    #[cfg(feature = "step2-debug")]
                    if debug_clears_input_pulses {
                        // The task end clears both pads' pressed/repeat words
                        // after the pad read. Held buttons, analog axes and held history
                        // survive; a held Start must not synthesize a new edge.
                        self.field_pad.pressed = 0;
                        self.world.pad.edge = 0;
                        self.world.run_input = None;
                        camp_window_directions = 0;
                        camp_window_edges = 0;
                        while self.world.messages.windows.take_input().is_some() {}
                        self.world.messages.windows.set_save_load_pad(0, 0);
                    }
                    let pause = self.world.run_native_pause(
                        self.field_pad.connected && self.field_pad.pressed & crate::pad::START != 0,
                    );
                    host_held = debug_held;
                    simulation_held = pause.holds_simulation() || debug_held;
                    #[cfg(feature = "step2-debug")]
                    if simulation_held {
                        self.world.debug_menu_latch_field_step();
                    }
                    if let Some(id) = boundary.as_ref().and_then(|record| record.dissolve_capture)
                        && let Some(effect) = self.world.dissolve.as_mut()
                    {
                        effect.capture_ready(id);
                    }
                    if let Some(id) = boundary.as_ref().and_then(|record| record.battle_capture) {
                        self.world.battle.presentation.capture_ready(id);
                    }
                    movie_input = input;
                    movie_feedback = boundary.as_ref().and_then(|record| record.movie_feedback);
                    self.world
                        .run_battle_task_watcher(self.assets.as_mut(), &mut self.interpreter)?;
                    self.world.begin_task_dispatch(self.assets.as_mut())?;
                    if simulation_held {
                        // The pad read still samples and repeats during a scene
                        // pause, but the frozen window owners cannot buffer
                        // those pulses for their next Run. The semantic queue
                        // only bridges the viewer and Run clocks; discard its
                        // paused inputs while retaining the live pad state.
                        self.world.run_input = None;
                        while self.world.messages.windows.take_input().is_some() {}
                        self.world.messages.windows.set_save_load_pad(0, 0);
                        #[cfg(feature = "step2-debug")]
                        let stand_preview = self.world.debug_runtime.stand_preview_pending;
                        #[cfg(not(feature = "step2-debug"))]
                        let stand_preview = false;
                        if host_held && !stand_preview {
                            self.interpreter.set_tick(self.world.tick());
                            report.tick = self.world.tick();
                            report.active = self.interpreter.active_slots();
                        }
                        #[cfg(feature = "step2-debug")]
                        if stand_preview {
                            report = self.world.run_debug_stand_preview(
                                self.assets.as_mut(),
                                &mut self.interpreter,
                                sync,
                            )?;
                        }
                    } else {
                        self.world.run_scene_mode_change(&mut self.interpreter)?;
                    }
                }
                RunPhase::CampTask => {
                    self.world.fill_camp_technique_costs(self.assets.as_mut())?;
                    self.world.fill_map_camp_points(self.assets.as_mut())?;
                    self.world.load_camp_book(self.assets.as_mut())?;
                    self.world.prepare_camp_equipment_return_with_scripts(
                        self.assets.as_mut(),
                        Some(&mut self.interpreter),
                    )?;
                    self.world.run_camp_task(
                        &mut self.interpreter,
                        self.field_pad,
                        camp_window_directions,
                        camp_window_edges,
                        sync,
                    )?;
                    self.world
                        .battle_flush_camp_item_use(self.assets.as_mut(), &mut self.interpreter)?;
                    if let Some(seed) = self.world.session_seed.as_mut() {
                        seed.state
                            .set_hero_speed_setting(self.interpreter.values.global[52] as i32);
                        for flag in crate::world::special_effects::field_effect_flags() {
                            seed.state
                                .set_config_event_flag(flag, self.interpreter.flags.get(flag));
                        }
                    }
                    self.world.commit_camp_equipment_with_scripts(
                        self.assets.as_mut(),
                        Some(&mut self.interpreter),
                    )?;
                    if let Some(seed) = self.world.session_seed.as_ref() {
                        self.interpreter.values.global[52] = seed.state.global_values[52];
                        for flag in crate::world::special_effects::field_effect_flags() {
                            self.interpreter.flags.set(flag, seed.state.flags.get(flag));
                        }
                    }
                }
                RunPhase::Script => {
                    let Self {
                        interpreter,
                        world,
                        assets,
                        ..
                    } = self;
                    let mut host = WorldHost {
                        world,
                        assets: assets.as_mut(),
                    };
                    report = match interpreter.run(&mut host) {
                        Ok(report) => report,
                        Err(error) => {
                            if !self.preview_recovers(&error) {
                                if error.kind() != io::ErrorKind::Unsupported {
                                    self.state = SessionState::Failed;
                                }
                                return Err(error);
                            }
                            // Preview: the slots that ran keep their effects and the
                            // rest of the frame still runs.
                            self.recover_phase(RunPhase::Script, Err(error))?;
                            RunReport {
                                tick: self.interpreter.tick(),
                                ..RunReport::default()
                            }
                        }
                    };

                    if let Some(value) = self.world.pending_event_value_17.take() {
                        self.interpreter.values.set(17, value, None);
                    }

                    let parked = std::mem::take(&mut self.world.pending_event_values);
                    for (id, value) in &parked {
                        self.interpreter.values.set(*id, *value, None);
                    }
                    self.world.pending_event_values = parked;
                    self.world.pending_event_values.clear();
                }
                RunPhase::Sound => {
                    // The music owner takes this Run's requests in this Run,
                    // as it does outside a skip.
                    self.flush_event_skip_music();
                    self.world.capture_sound_listener(self.assets.as_mut())?;
                    self.run_native_bgm_sound(sync)?
                }
                RunPhase::Movie => {
                    if scene_after_held {
                        self.world.poll_character_loads(
                            self.assets.as_mut(),
                            Some(&mut self.interpreter),
                        )?;
                    }
                    // Receipt was latched with input. Script waits above
                    // observe the last completed movie-manager pass.
                    self.world
                        .run_movie_boundary(sync, movie_input, movie_feedback);
                }
                RunPhase::Publication => {
                    if let Some(reset_step) = self
                        .world
                        .run_application_reset(self.assets.as_mut(), &mut self.interpreter)?
                    {
                        if let Some(step) = self.bgm_control_step.as_mut() {
                            step.commands.extend(reset_step.commands);
                            step.effects.extend(reset_step.effects);
                            step.snapshot = reset_step.snapshot;
                        } else {
                            self.bgm_control_step = Some(reset_step);
                        }
                    }
                    #[cfg(feature = "step2-debug")]
                    {
                        // Task list: scene after-step 3, game task 3, free
                        // camera 3, target 12.
                        // Camera/listener consumed the pre-control copy above.
                        self.world.run_debug_free_camera(self.field_pad, sync);
                        self.world.run_debug_free_camera_target()?;
                        self.world.publish_debug_camera_output(sync)?;
                    }
                    publication_probe = PublicationPhaseProbe::start(self.interpreter.tick());

                    if let Some(probe) = &mut publication_probe {
                        probe.mark(0);
                    }
                    self.world
                        .sync_session_seed(&self.interpreter.flags, self.interpreter.values.global);
                    if prepare_normal_save {
                        match self.world.prepare_normal_save() {
                            Ok(save) => {
                                if !recorded_normal_save {
                                    if let Some(record) = self.movie_boundaries.last_mut()
                                        && record.tick == self.world.tick()
                                    {
                                        record.prepare_normal_save = true;
                                    }
                                    self.normal_save_result = Some(Ok(save));
                                }
                            }
                            Err(error) if recorded_normal_save => {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    format!("recorded save failed: {error}"),
                                ));
                            }
                            Err(error) => {
                                self.normal_save_result = Some(Err(error));
                                // A failed save-only request is not a replay input.
                                if let Some(record) = self.movie_boundaries.last()
                                    && record.tick == self.world.tick()
                                    && record.movie_input == MovieInput::default()
                                    && record.movie_feedback.is_none()
                                    && record.pad.is_none()
                                    && record.dissolve_capture.is_none()
                                    && record.battle_capture.is_none()
                                    && record.wide_display.is_none()
                                    && record.dialogue_mode.is_none()
                                    && record.primary_voice_source.is_none()
                                    && record.speaker_angles.is_none()
                                    && record.sound_output.is_none()
                                    && record.battle_camera_homing.is_none()
                                    && record.settings_completion.is_none()
                                    && record.window_inputs.is_empty()
                                    && record.save_load_events.is_empty()
                                    && record.native_save.is_none()
                                    && record.title_after_reset.is_none()
                                    && record.title_sound_observation.is_none()
                                    && native_save.is_none()
                                {
                                    self.movie_boundaries.pop();
                                }
                            }
                        }
                    }
                    if let Some(probe) = &mut publication_probe {
                        probe.mark(1);
                    }
                    if let Some(request) = native_save {
                        match self.world.encode_native_save(&request) {
                            Ok(bytes) => {
                                if !recorded_native_save {
                                    if let Some(record) = self.movie_boundaries.last_mut()
                                        && record.tick == self.world.tick()
                                    {
                                        record.native_save = Some(request);
                                    }
                                    self.native_save_result = Some(Ok(bytes));
                                }
                            }
                            Err(error) if recorded_native_save => {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    format!("recorded native save failed: {error}"),
                                ));
                            }
                            Err(error) => self.native_save_result = Some(Err(error)),
                        }
                    }
                    movie = self.world.take_movie_publication(self.generation.0, sync);
                    if let Some(probe) = &mut publication_probe {
                        probe.mark(2);
                    }
                    if !simulation_held {
                        self.world
                            .refresh_camp_presentations(Some(&self.interpreter.flags))?;
                    }
                    self.world
                        .validate_background_environment(self.assets.as_mut())?;
                    let mut snapshot = self.publish(sync, &report, publication_probe.as_mut())?;
                    if let Some(fault) = &self.world.accuracy_fault {
                        return Err(fault.clone().into_error());
                    }
                    self.commit_native_bgm_run(&mut snapshot.audio)?;
                    audio = snapshot.audio.clone();
                    if let Some(probe) = &mut publication_probe {
                        probe.mark(7);
                    }
                    // A transcript Run short of its target publishes a digest
                    // nothing reads: the target Run compares its own.
                    let tick = self.interpreter.tick();
                    let digest_unread = self.skip_unread_replay_digests
                        && self.transcript_replay
                        && self
                            .replay_target
                            .as_ref()
                            .is_some_and(|(target, _, _)| tick < *target);
                    // An ordinary live Run's digest is read only if the host
                    // saves this tick before the next Run. The seeded fold is
                    // most of a field Run's publication cost, so a host that
                    // opts in keeps the snapshot digest and folds it on demand
                    // from this Run's unchanged world (see
                    // `resolve_deferred_digest`).
                    let defer_seeded =
                        !digest_unread && self.defer_unread_live_digests && !self.transcript_replay;
                    let snapshot_digest = (!digest_unread).then(|| snapshot.digest());
                    if let Some(probe) = &mut publication_probe {
                        probe.mark(8);
                    }
                    self.deferred_digest = None;
                    digest = match snapshot_digest {
                        Some(snapshot_digest) if defer_seeded => {
                            self.deferred_digest = Some(snapshot_digest);
                            String::new()
                        }
                        Some(snapshot_digest) => self
                            .interpreter
                            .signal_digest(self.world.seeded_digest(snapshot_digest)),
                        None => String::new(),
                    };
                    if let Some(probe) = &mut publication_probe {
                        probe.mark(9);
                    }
                    self.last_digest = digest.clone();
                    if let Some(probe) = &mut publication_probe {
                        probe.mark(10);
                    }
                    if let Err(error) = self.history.append(snapshot) {
                        publication_refused = Some(error);
                    }
                    if let Some(probe) = &mut publication_probe {
                        probe.mark(11);
                    }
                }
                // Every other phase is a gameplay task; it must stay the last
                // arm so it never shadows the ones above.
                gameplay => {
                    let result = self.run_gameplay_phase(gameplay, sync, session_field);
                    self.recover_phase(gameplay, result)?;
                    // The scene's own Run ends with the world clock, after its
                    // game-mode change and only when it is not paused.
                    if gameplay == RunPhase::BattleScene && !simulation_held {
                        self.world
                            .advance_world_clock_gated(sync, &self.interpreter.flags);
                    }
                }
            }
            if let Some(fault) = &self.world.accuracy_fault {
                return Err(fault.clone().into_error());
            }
            // One clock read per phase, charged to the stage the phase belongs
            // to. The cursor makes the intervals exclusive by construction: no
            // wall time inside the walk falls outside every stage or inside
            // two.
            timer.charge(phase.stage());
            if let (Some(started), Some(threshold)) = (phase_started, phase_probe) {
                let millis = started.elapsed().as_secs_f64() * 1000.0;
                if millis >= threshold
                    && PHASE_PROBE_ROWS
                        .fetch_update(
                            std::sync::atomic::Ordering::Relaxed,
                            std::sync::atomic::Ordering::Relaxed,
                            |rows| (rows < 4_096).then_some(rows + 1),
                        )
                        .is_ok()
                {
                    eprintln!(
                        "RUNPHASE tick={} phase={phase:?} ms={millis:.3}",
                        self.interpreter.tick(),
                    );
                }
            }
            if let Some(probe) = publication_probe {
                probe.print();
            }
        }
        let tick = self.interpreter.tick();
        let taken = std::mem::take(&mut self.world.take_diagnostics());
        append_reported_diagnostics(&mut self.diagnostics, &mut self.diagnostics_trimmed, taken);
        let finished = self.world.native_title_reset().is_some()
            || (report.active.is_empty()
                && !self.is_field()
                && !self.world.field_active
                && !self.world.battle.active()
                && !self.world.battle_field_starting());
        if finished {
            self.state = SessionState::Completed;
        }
        let world_events = self.world.take_events();
        self.queue_map_load_requests(&world_events);
        self.collect_visual_map_dependencies();
        let events = world_events;
        self.map_readiness_tip = self.map_readiness_tip.max(tick);
        Ok((
            RunOutcome {
                tick: Tick(tick),
                audio,
                vibration: self.world.committed_vibration_pair(),
                motor_feel: self.world.committed_motor_feel(),
                generation: self.generation,
                report,
                digest,
                publication_refused,
                events,
                movie,
                finished,
            },
            // The epilogue above — draining diagnostics and events — belongs
            // to no plan stage, so it is the remainder rather than being
            // charged to publication.
            timer.finish(),
        ))
    }

    fn queue_world_map_load_requests(&mut self) {
        let resident = self.world.resident_maps();
        for map in resident.into_iter().flatten() {
            if !self.pending_map_loads.contains(&map) {
                self.pending_map_loads.push(map);
            }
        }
        let Self {
            world,
            pending_map_loads,
            ..
        } = self;
        for map in world.events().iter().filter_map(|event| match event {
            crate::world::SessionEvent::MapLoadRequested { map, .. } => Some(*map),
            _ => None,
        }) {
            if !pending_map_loads.contains(&map) {
                pending_map_loads.push(map);
            }
        }
    }

    fn queue_map_load_requests(&mut self, events: &[crate::world::SessionEvent]) {
        for map in events.iter().filter_map(|event| match event {
            crate::world::SessionEvent::MapLoadRequested { map, .. } => Some(*map),
            _ => None,
        }) {
            if !self.pending_map_loads.contains(&map) {
                self.pending_map_loads.push(map);
            }
        }
    }

    pub fn take_map_preparation_hold(&mut self) -> bool {
        self.assets.take_map_preparation_hold()
    }

    fn service_pending_map_loads(&mut self) -> io::Result<PreparedMapAdmissions> {
        use crate::world::MapPreparation;
        self.pending_map_loads.clear();
        let tick = self.tick().0 + 1;
        let replay = tick <= self.map_readiness_tip && self.transcript_replay;
        let mut admissions = PreparedMapAdmissions {
            tick,
            replay,
            owns: false,
            recorded: Vec::new(),
            observations: Vec::new(),
        };
        let mut live: Vec<_> = self
            .world
            .map
            .slots
            .slots()
            .iter()
            .filter_map(|slot| slot.resource.map(|resource| (resource, slot.status)))
            .collect();
        live.sort_by_key(|(resource, _)| resource.serial);
        let resources: Vec<_> = live.iter().map(|(resource, _)| *resource).collect();
        let displayed_without_slot = self
            .world
            .map
            .displayed
            .filter(|map| !resources.iter().any(|resource| resource.map == *map));
        self.world
            .map
            .landscape_runtimes
            .retain(|_, runtime| resources.contains(&runtime.resource));
        self.assets
            .reconcile_map_preparation(&resources, self.world.map.displayed)?;
        let recorded: Vec<_> = if replay {
            self.map_readiness
                .iter()
                .filter(|record| record.tick == tick)
                .copied()
                .collect()
        } else {
            Vec::new()
        };
        for (resource, status) in live {
            let already_ready = status & 3 == 0 || self.world.map.ready_maps.contains(&resource);
            let scheduled = recorded
                .iter()
                .any(|record| record.serial == resource.serial);
            // Restored slots the game already marks ready require real host
            // data even if no later journal entry exists for them.
            let answer = self
                .assets
                .poll_map_preparation(resource, already_ready || scheduled)?;
            admissions.owns |= answer != MapPreparation::Unowned;
            admissions
                .observations
                .push((resource, already_ready, answer));
        }
        if let Some(map) = displayed_without_slot {
            self.assets.require_displayed_map(map)?;
        }
        admissions.recorded = recorded;
        Ok(admissions)
    }

    fn commit_map_readiness(&mut self, admissions: PreparedMapAdmissions) -> io::Result<()> {
        use crate::world::MapPreparation;
        let PreparedMapAdmissions {
            tick,
            replay,
            owns,
            recorded,
            observations,
        } = admissions;
        let live: Vec<_> = self
            .world
            .map
            .slots
            .slots()
            .iter()
            .filter_map(|s| s.resource)
            .collect();
        if observations
            .iter()
            .any(|(resource, _, _)| !live.contains(resource))
        {
            return Err(io::Error::other("map slot changed during map preparation"));
        }
        if replay {
            for record in &recorded {
                if !observations.iter().any(|(resource, ready, _)| {
                    resource.map == record.map && resource.serial == record.serial && !ready
                }) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "map readiness at frame {tick}: map {}/{} not pending",
                            record.map, record.serial
                        ),
                    ));
                }
            }
        }
        let mut resources = Vec::new();
        for (resource, already_ready, answer) in observations {
            let scheduled = replay
                && recorded
                    .iter()
                    .any(|record| record.serial == resource.serial);
            match answer {
                MapPreparation::Pending if already_ready || scheduled => {
                    return Err(io::Error::other("map not ready at replay or restore point"));
                }
                MapPreparation::Unowned if scheduled => {
                    return Err(io::Error::other("recorded map readiness has no provider"));
                }
                MapPreparation::Ready if !already_ready && (!replay || scheduled) => {
                    resources.push(resource)
                }
                _ => {}
            }
        }
        let keep = self.map_readiness.partition_point(|r| r.tick < tick);
        if !replay && keep + resources.len() > 262_144 {
            return Err(io::Error::other("map readiness journal exceeds bound"));
        }
        if !replay {
            self.map_readiness.truncate(keep);
            self.map_readiness_tip = tick - 1;
        }
        if owns {
            self.world.policy.map_load_completes_immediately = false;
        }
        self.world.map.ready_maps.retain(|r| live.contains(r));
        for resource in resources {
            if !replay && self.recording {
                self.map_readiness.push(MapReadiness {
                    tick,
                    map: resource.map,
                    serial: resource.serial,
                });
            }
            self.world.complete_map_request(resource);
            self.assets.map_preparation_admitted(resource, tick);
        }
        self.world
            .restore_background_globals(self.assets.as_mut())?;
        Ok(())
    }

    fn drain_pending_script_starts(&mut self) -> io::Result<()> {
        self.world
            .dispatch_pending_script_starts(self.assets.as_mut(), &mut self.interpreter)
    }

    /// Execute Runs until `ticks` have passed or no slot is live. Every Run
    /// executes; none is dropped or coalesced.
    pub fn advance(&mut self, ticks: u64) -> io::Result<Vec<RunOutcome>> {
        let mut out = Vec::new();
        for _ in 0..ticks {
            let outcome = self.run()?;
            let finished = outcome.finished;
            out.push(outcome);
            if finished {
                break;
            }
        }
        Ok(out)
    }

    fn publish(
        &mut self,
        sync: f32,
        report: &RunReport,
        mut probe: Option<&mut PublicationPhaseProbe>,
    ) -> io::Result<TickSnapshot> {
        #[cfg(feature = "step2-debug")]
        self.world.debug_menu_refresh_processing(&self.interpreter);
        let particle_state = particles(&self.world, self.world.limits.particle_sprites);
        if let Some(probe) = &mut probe {
            probe.mark(3);
        }
        let poses = {
            let Self {
                publication, world, ..
            } = self;
            publication.poses(&world.actors, world.animation.limits())
        };
        if let Some(probe) = &mut probe {
            probe.mark(4);
        }
        let actors = presentation(&self.world.actors, &self.world.object_registration);
        if let Some(probe) = &mut probe {
            probe.mark(5);
        }
        // TalkRuntime refreshes its own message state independently of the
        // portrait manager. Publish the live portrait owner with its actors,
        // even if a battle script refreshed talk.snapshot after run_bustup.
        let mut message = self.world.talk.snapshot.clone();
        message.bustup = self.world.messages.bustup.publish();
        let snapshot = TickSnapshot {
            tick: Tick(self.interpreter.tick()),
            generation: self.generation,
            sync,
            global_visual: self.world.global_visual.clone(),
            background_query: self.world.background_query.clone(),
            actors,
            poses,
            camera: camera(
                &self.world.camera,
                &self.world.camera_system.system,
                self.world.display_option(),
                self.interpreter.flags.get(0) && !self.world.battle.active(),
            ),
            camera_frame: self.world.camera_system.frame,
            message,
            debug_text: self.world.debug_text.clone(),
            in_game_pause: self.world.in_game_pause.snapshot(),
            #[cfg(feature = "step2-debug")]
            debug_menu: self.world.debug_menu_frame(),
            #[cfg(feature = "step2-debug")]
            debug_free_camera: self.world.debug_free_camera_frame(),
            face: self.world.face_publication().clone(),
            camp_menu: self
                .world
                .game_mode
                .menu
                .active
                .then(|| self.world.game_mode.menu.clone()),
            camp_presentation: self.world.camp_presentation(),
            messages: MessagePresentation {
                open_windows: self.world.messages.open_windows.clone(),
                unresolved_commands: self.world.messages.unresolved_commands,
            },
            map: MapPresentation {
                displayed: self.world.map.displayed,
                object_registration: self
                    .world
                    .map
                    .primary_background_owner()?
                    .map_or(0, |owner| {
                        self.world.object_registration.map(owner.resource)
                    }),
                renderer_constructor_flags_59d: self
                    .world
                    .map
                    .primary_background_owner()?
                    .and_then(|owner| {
                        self.world
                            .object_registration
                            .map_renderer_constructor_flags(owner.resource)
                    }),
                transition: self.world.map.transition,
                slots: std::array::from_fn(|index| {
                    self.world
                        .map
                        .slots
                        .slots()
                        .get(index)
                        .map_or((0, 0), |slot| (slot.map, slot.status))
                }),
                clock: self.world.map.world_clock,
                background_owner: self
                    .world
                    .map
                    .primary_background_owner()?
                    .map(|owner| owner.resource),
                environment_phases: self.world.map.environment_phases()?,
                animation: self.world.map.animation,
                root_position_before_animation: self.world.map.root_position_before_animation(),
                object_display: self.world.map.object_display.alphas(),
                object_rates: self.world.map.object_display.object_rates(),
                palette_morphs: self.world.map.object_display.palette_rows(),
                waves: self.world.map.object_display.wave_rows(),
                lens_flares: self.world.map.object_display.lens_flare_rows(),
                projectors: self.world.map.object_display.projector_presentation(),
                object_animation: self.world.map.object_animation.clone(),
                environment_colour: self.world.map.environment_colour,
                camp_clear: self
                    .world
                    .game_mode
                    .environment
                    .as_ref()
                    .is_some_and(|environment| environment.display.is_some()),
                ambient: self.world.map.environment.manager_colour(),
                environment_colour_animation_active: self
                    .world
                    .camera_system
                    .system
                    .fog_colour_anim()
                    .is_some(),
                camera_fog: self.world.camera_system.system.lens().fog,
                hemisphere: [
                    self.world.map.environment.hemisphere_370,
                    self.world.map.environment.hemisphere_380,
                ]
                .map(|colour| colour.map(|bits| bits.map(f32::from_bits))),
                light_filters: self.world.map.environment.lights,
                visibility: self.world.map.visibility.clone(),
                landscape_visibility: self.world.map.landscape_visibility.clone(),
                object_visibility: self.world.map.object_visibility.clone(),
                lod_members: self.world.lod_presentation(),
                field_landscape_digest: crate::world::field_landscape::digest(
                    &self.world.map.landscape_runtimes,
                ),
                colour_rate: self.world.map.auto_rate.colour_rate_product(),
                background_tint: self.world.kh2_background_tint(),

                focus: match self.world.camera_system.frame.as_ref() {
                    Some(frame) => crate::depth_of_field::FocusDepthState::from_lens(
                        {
                            #[cfg(feature = "step2-debug")]
                            {
                                self.world.active_camera_lens()
                            }
                            #[cfg(not(feature = "step2-debug"))]
                            {
                                self.world.camera_system.system.lens()
                            }
                        },
                        frame.scale_x,
                        frame.viewport_290[2],
                    ),
                    None => crate::depth_of_field::FocusDepthState::off(),
                },
            },
            fade: self.world.fade_colors,
            dissolve: self.world.dissolve_frame,
            battle_in: self.world.battle.presentation.battle_in_frame(),
            myopia: self.world.battle_myopia_frame(),
            mosaics: self.world.tails.mosaic_draws.clone(),
            battle_windows: self.world.battle_window_frame(),
            script_sprites: self.world.script_sprites.published(),
            particles: particle_state.0,
            sprites: particle_state.1,
            tails: self.world.tails.draws.clone(),
            kh2_trails: self
                .world
                .tails
                .kh2
                .draws()
                .iter()
                .chain(self.world.tails.kh2_casters.draws())
                .cloned()
                .collect(),
            kh2_frame_history: self.world.tails.kh2_casters.frame_history(),
            particle_map: map_particles(&self.world),
            particle_actors: actor_particles(&self.world),
            active_slots: report.active.clone(),
            script_files: self.world.script_files,
            script_file_ready_tick: self.world.event_file_ready_tick,
            commands: report.commands,
            audio: {
                let generation = self.generation.0;
                self.world.take_audio_publication(generation, sync)
            },
        };
        if let Some(probe) = &mut probe {
            probe.mark(6);
        }
        Ok(snapshot)
    }

    /// Record each Run's host inputs, map readiness and music credits for
    /// [`Self::take_recorded_inputs`], from the current tick on. Off by
    /// default: a session keeps no input history. A host that rewinds (the
    /// viewer) turns it on and pairs each take with [`Self::export_snapshot`].
    pub fn record_inputs(&mut self, on: bool) {
        if on == self.recording {
            return;
        }
        self.recording = on;
        if !self.transcript_replay && self.replay_target.is_none() {
            self.movie_boundaries.clear();
            self.map_readiness.clear();
            self.recorded_from = self.interpreter.tick();
        }
    }

    /// Whether Runs record their inputs ([`Self::record_inputs`]).
    #[must_use]
    pub fn records_inputs(&self) -> bool {
        self.recording
    }

    /// Hand over the inputs recorded since recording started, the previous
    /// take or a snapshot install, whichever was last, and release them. The
    /// result replays on a session restored at its
    /// [`ReplayTranscript::base_tick`] ([`Self::install_replay_transcript`]).
    ///
    /// Freezes music for a Save like [`Self::export_snapshot`]; the
    /// caller resumes it with [`Self::resume_bgm_after_export`].
    pub fn take_recorded_inputs(&mut self) -> io::Result<ReplayTranscript> {
        self.resolve_deferred_digest();
        if !self.recording
            || self.transcript_replay
            || self.replay_target.is_some()
            || self.state == SessionState::Closed
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "input recording off or replay running",
            ));
        }
        let bgm_credits = match self.bgm_service.clone() {
            Some(port) => {
                let cut = port.freeze(crate::bgm_service::BgmBarrierKind::Save)?;
                let spans = port.journal_through(cut.cut.accepted_credit)?;
                self.world.bgm_work = Some(cut);
                spans
            }
            None => Vec::new(),
        };
        if self.tick().0 == 0 && self.last_digest.is_empty() {
            self.publish_initial_picture()?;
        }
        let tick = self.interpreter.tick();
        let base = self.recorded_from;
        let later = self
            .movie_boundaries
            .partition_point(|record| record.tick <= tick);
        let mut boundaries = std::mem::take(&mut self.movie_boundaries);
        self.movie_boundaries = boundaries.split_off(later);
        let later = self
            .map_readiness
            .partition_point(|record| record.tick <= tick);
        let mut map_readiness = std::mem::take(&mut self.map_readiness);
        self.map_readiness = map_readiness.split_off(later);
        let transcript = ReplayTranscript {
            base_tick: base,
            map_readiness,
            bgm_credits,
            accuracy_stop: self.accuracy_stop.clone(),
            version: REPLAY_TRANSCRIPT_VERSION,
            generation: self.generation.0,
            target_tick: tick,
            target_digest: self.bgm_current_digest(),
            target_random: Some(RandomCheckpoint::capture(&self.interpreter, &self.world)),
            seed_source_revision: self
                .world
                .session_seed
                .as_ref()
                .map(|seed| seed.provenance.source_revision.clone()),
            initial_config_flags: if base == 0 {
                self.initial_config_flags.clone()
            } else {
                Vec::new()
            },
            initial_playtime: self.initial_playtime,
            boundaries,
        };
        self.recorded_from = tick;
        self.release_bgm_journal_through_cut();
        Ok(transcript)
    }

    /// Install recorded inputs on a session that has not run since it started
    /// (base tick 0) or since [`Self::install_snapshot`] restored the tick the
    /// inputs follow. [`Self::replay_transcript_step`] then advances one
    /// normally published Run at a time, allowing host audio and presentation
    /// services to rebuild too. A non-empty target digest is checked at the
    /// target Run.
    pub fn install_replay_transcript(&mut self, transcript: ReplayTranscript) -> io::Result<()> {
        self.resolve_deferred_digest();
        if transcript.version != REPLAY_TRANSCRIPT_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "unsupported replay transcript version {}",
                    transcript.version
                ),
            ));
        }
        let base = transcript.base_tick;
        if self.interpreter.tick() != base
            || self.recorded_from != base
            || self.transcript_replay
            || self.replay_target.is_some()
            || !self.movie_boundaries.is_empty()
            || !self.map_readiness.is_empty()
            || matches!(self.state, SessionState::Closed | SessionState::Failed)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "replay transcript install: session not at transcript start",
            ));
        }
        if transcript.target_tick < base {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "replay transcript target precedes its base",
            ));
        }
        validate_map_readiness(&transcript.map_readiness, base, transcript.target_tick)?;
        let mut previous = base;
        for boundary in &transcript.boundaries {
            if boundary.tick <= previous || boundary.tick > transcript.target_tick {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "replay transcript boundaries unordered or past target",
                ));
            }
            if boundary.sound_output.is_some_and(|mode| mode > 3) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "replay sound output is outside native config bits2..3",
                ));
            }
            previous = boundary.tick;
        }
        if transcript.generation == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "replay transcript generation must be nonzero",
            ));
        }
        if transcript
            .initial_config_flags
            .iter()
            .any(|(index, _)| *index >= 8192)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "replay transcript config flag is outside 0..8192",
            ));
        }
        if base == 0 {
            self.install_bgm_replay_credits(&transcript.bgm_credits, transcript.target_tick)?;
        } else {
            if transcript.generation != self.generation.0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "replay transcript belongs to another session generation",
                ));
            }
            self.install_bgm_replay_credits_after_cut(
                &transcript.bgm_credits,
                transcript.target_tick,
            )?;
        }
        self.generation = SessionGeneration(transcript.generation);
        // The recorded boundaries own configuration until the target: drop
        // launch-time host preferences instead of applying them afterward.
        self.pending_dialogue_mode = None;
        self.pending_primary_voice_source = None;
        self.pending_speaker_angles = None;
        self.pending_sound_output = None;
        self.pending_battle_camera_homing = None;
        self.pending_settings_completion = None;
        self.pending_title_sound_observation = None;
        self.settings_input_release = false;
        if base == 0 {
            if let Some(source_revision) = transcript.seed_source_revision.as_ref()
                && let Some(seed) = self.world.session_seed.as_mut()
            {
                seed.provenance.source_revision.clone_from(source_revision);
            }
            // The fresh start already carries its own launch playtime; only a
            // different recorded one replaces it.
            if transcript.initial_playtime != self.initial_playtime {
                self.initial_playtime = transcript.initial_playtime;
                self.world.playtime = transcript
                    .initial_playtime
                    .map(crate::playtime::PlayTime::new);
            }
            self.initial_config_flags.clear();
            for (index, value) in transcript.initial_config_flags.iter().copied() {
                if !self.set_config_event_flag(index, value) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("replay transcript config flag {index} is outside 0..8192"),
                    ));
                }
            }
        }
        self.movie_boundaries = transcript.boundaries;
        self.map_readiness = transcript.map_readiness;
        self.map_readiness_tip = transcript.target_tick;
        self.assets.reset_map_preparation();
        self.world.warp_preparation_owner = None;
        self.replay_boundary_cursor = 0;
        self.replay_accuracy_stop = transcript.accuracy_stop;
        if transcript.target_tick == base {
            // A stopped first Run may have published only its unchanged entry
            // picture for inspection. Rebuild that picture before comparing.
            if base == 0 && !transcript.target_digest.is_empty() && self.last_digest.is_empty() {
                self.publish_initial_picture()?;
            }
            self.transcript_replay = true;
            let held_result = self.replay_bgm_held_credits();
            self.transcript_replay = false;
            held_result?;
            self.check_bgm_replay_delivery()?;
            if let Some(expected) = &transcript.target_random
                && let Some(part) =
                    expected.difference(&RandomCheckpoint::capture(&self.interpreter, &self.world))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("replay random state differs at base ({part})"),
                ));
            }
            if !transcript.target_digest.is_empty()
                && transcript.target_digest != self.bgm_current_digest()
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "replay transcript digest differs from session at base",
                ));
            }
            self.finish_transcript();
        } else {
            self.replay_target = Some((
                transcript.target_tick,
                transcript.target_digest,
                transcript.target_random,
            ));
        }
        Ok(())
    }

    /// The installed inputs are spent: release them, and record (when on)
    /// from the tick replay reached.
    fn finish_transcript(&mut self) {
        self.replay_target = None;
        self.accuracy_stop = self.replay_accuracy_stop.take();
        self.movie_boundaries.clear();
        self.map_readiness.clear();
        self.map_readiness_tip = self.interpreter.tick();
        self.replay_boundary_cursor = 0;
        self.bgm_replay_credits = None;
        self.recorded_from = self.interpreter.tick();
        self.release_bgm_journal_through_cut();
    }

    /// Forget the music service's accepted-credit journal through the current
    /// cut. Only recorded inputs read it, so a session that records nothing
    /// releases it after every Run.
    fn release_bgm_journal_through_cut(&self) {
        if let (Some(port), Some(cut)) = (&self.bgm_service, &self.world.bgm_work)
            && cut.cut.accepted_credit > 0
        {
            // Memory bound only: a port that keeps its journal costs memory,
            // never correctness.
            let _ = port.forget_journal_before(cut.cut.accepted_credit);
        }
    }

    pub(super) fn release_unrecorded_bgm_journal(&self) {
        if !self.recording {
            self.release_bgm_journal_through_cut();
        }
    }

    /// Replay exactly one installed transcript Run and publish its ordinary
    /// outcome. The target Run checks the recorded digest (when the transcript
    /// carries one) before control returns.
    pub fn replay_transcript_step(&mut self) -> io::Result<RunOutcome> {
        let Some(target) = self.replay_target.as_ref().map(|t| t.0) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no replay transcript is installed",
            ));
        };
        if self.interpreter.tick() >= target {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the installed replay transcript is already at its target",
            ));
        }
        self.transcript_replay = true;
        let result = self.run();
        if result
            .as_ref()
            .is_ok_and(|outcome| outcome.tick.0 == target)
        {
            if let Err(error) = self.replay_bgm_held_credits() {
                self.transcript_replay = false;
                return Err(error);
            }
        }
        self.transcript_replay = false;
        let mut outcome = result?;
        self.check_bgm_replay_delivery()?;
        if outcome.tick.0 == target {
            outcome.digest = self.bgm_current_digest();
            let (_, expected, random) = self
                .replay_target
                .as_ref()
                .ok_or_else(|| io::Error::other("replay target was cleared during playback"))?;
            let mismatch = random.as_ref().and_then(|saved| {
                saved.difference(&RandomCheckpoint::capture(&self.interpreter, &self.world))
            });
            if mismatch.is_some() || (!expected.is_empty() && outcome.digest != *expected) {
                let message = if let Some(part) = mismatch {
                    format!("replay random state mismatch at tick {target} ({part})")
                } else {
                    format!(
                        "replay transcript digest mismatch at tick {target}: expected {expected}, got {}",
                        outcome.digest
                    )
                };
                if self.world.policy.accuracy == crate::accuracy::AccuracyPolicy::Strict {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, message));
                }
                // Preview: this build replays the recorded inputs to a
                // different state. Continue from the state it reached and
                // say so.
                self.world.note(
                    lycoris_core::Severity::Warning,
                    "session.replay.digest_mismatch",
                    message,
                    None,
                );
            }
            self.finish_transcript();
        }
        Ok(outcome)
    }

    /// Opt in to skipping the digest of transcript Runs short of the target.
    /// Their outcomes then carry an empty digest; the target Run and checkpoint
    /// ticks still compute theirs.
    pub fn skip_unread_replay_digests(&mut self, skip: bool) {
        self.skip_unread_replay_digests = skip;
    }

    /// Opt in to deferring the seeded digest of ordinary live Runs, the
    /// largest part of a Run's publication cost. Their outcomes then carry an
    /// empty digest. A save, a take of recorded inputs and every other entry
    /// point that can change digested state between Runs completes the
    /// deferred digest first, so saved states carry exactly the digest replay
    /// reproduces. Replays always compute theirs.
    pub fn defer_unread_live_digests(&mut self, defer: bool) {
        self.resolve_deferred_digest();
        self.defer_unread_live_digests = defer;
    }

    /// The latest Run's digest, completing a deferred one.
    pub fn resolved_digest(&mut self) -> &str {
        self.resolve_deferred_digest();
        &self.last_digest
    }

    /// Fold the latest live Run's deferred seeded digest. Nothing the digest
    /// covers has changed since that Run's publication: Runs clear the
    /// deferral before they mutate, and between-Run mutators call this first.
    fn resolve_deferred_digest(&mut self) {
        if let Some(snapshot_digest) = self.deferred_digest.take() {
            self.last_digest = self
                .interpreter
                .signal_digest(self.world.seeded_digest(snapshot_digest));
        }
    }

    #[must_use]
    pub fn replay_transcript_target(&self) -> Option<u64> {
        self.replay_target.as_ref().map(|(tick, _, _)| *tick)
    }
}

fn camera(
    state: &CameraState,
    system: &crate::camera_runtime::CameraSystem,
    display: crate::world::camera::DisplayOption,
    event_framing: bool,
) -> CameraPresentation {
    CameraPresentation {
        position: state.position,
        target: state.target,
        fov: state.fov,
        selected: state.selected,
        // The live byte, not the camera frame's copy: that one lags until
        // the next camera frame runs and is cleared by a title reset.
        widescreen: display.widescreen(),
        rail_busy: system.rail_busy(),
        event_framing,
    }
}

/// The actor whose palettes a draw uses. A clone owns no texture animation:
/// texture animations are added only when a tree is created, and a clone
/// points its replace-CLUT table and hooks at the source's buffers (not
/// owned). The CLUTs the source's palette morphing writes are therefore what
/// the clone, e.g. a battle bust-up, draws, so a cure reaches it at once.
fn palette_owner<'a>(
    actors: &'a ActorStore,
    actor: &'a crate::actors::Actor,
) -> &'a crate::actors::Actor {
    actor
        .clone_of
        .and_then(|source| actors.get(source))
        .unwrap_or(actor)
}

fn presentation(
    actors: &ActorStore,
    registrations: &crate::world::object_registration::ObjectRegistration,
) -> Vec<ActorPresentation> {
    actors
        .iter()
        .map(|actor| ActorPresentation {
            id: actor.id,
            object_registration: registrations.actor(actor.id),
            shadows: crate::animation_shadow::ShadowPublication {
                registration: registrations.actor(actor.id),
                sorted_at_map_attach: registrations.actor_shadow_sorted(actor.id),
                rejected_sources: actor
                    .clip_out_list
                    .iter()
                    .flat_map(|list| list.meshes.iter())
                    .filter(|m| m.culled || m.hidden)
                    .map(|m| m.node)
                    .collect(),
                objects: actor
                    .animation
                    .colours
                    .as_ref()
                    .map_or_else(Vec::new, crate::animation_shadow::admitted_objects),
            },
            character: actor.number,
            variant: actor.packed as u8,
            file: actor.file.map(|file| file.disk),
            modelling_selector: actor.modelling_selector,
            placement: actor.drawn_placement(),
            rotate_target: actor.rotate_target,
            visible: actor.render.drawn(actor.data_attached),

            camera_alpha: if actor.animation.colours.is_some() {
                actor.auto_rate.programmable_extra_rate()[3]
            } else {
                actor.auto_rate.transparency_product()
            },
            node_visibility: node_visibility_rows(actor),
            data_attached: actor.data_attached,
            animation_counter: actor.anim.counter(),
            animation_blend: actor.anim.blend(),
            animation_index: actor.anim.running().map(|request| request.index),
            animation_serial: actor.anim.serial(),
            animation_clip: actor.animation.clip,
            animation_switches: actor.animation.switches,
            animation_blends: actor.animation.blends,
            animation_parked: actor.anim.parked(),
            sub_animation: actor
                .animation
                .sub
                .running()
                .map(|block| SubAnimationPresentation {
                    clip_word: block.clip_word(),
                    clip: actor.animation.sub_clip,
                    counter: actor.animation.sub.counter(),
                    frame: actor.animation.sub_frame,
                    start_frame: block.start_frame,
                    end_frame: block.end_frame,
                    play_speed: block.play_speed,
                    repeats: block.repeats,
                    tracks: actor.animation.sub_overlay.tracks,
                    lanes: actor.animation.sub_overlay.lanes,
                    unbound_tracks: actor.animation.sub_overlay.unbound_tracks,
                    serial: actor.animation.sub.serial(),
                }),
            root_delta: actor.animation.root_delta,
            parent: match actor.attachment {
                Some(crate::placement::Attachment::CharacterBone { parent, .. }) => Some(parent),
                _ => None,
            },
            eye_uv: actor.eye_uv_output,
            head_look: HeadLookPresentation {
                flags: actor.head_look.flags,
                raw: actor.head_look.raw,
                target: actor.head_look.target,
                current: actor.head_look.current,
                counters: actor.head_look.counters,
                duration: actor.head_look.duration,
                gaze: actor.head_look_output.gaze,
                joints: actor.head_look_output.joints().len(),
                chain: actor.look_attributes.map(|attributes| LookChain {
                    joints: attributes.joints,
                    weights: attributes.weights,
                    axis_z: attributes.axis_z,
                }),
                copied_chain: actor
                    .clone_of
                    .map(|_| CopiedLookChain::from_output(&actor.head_look_output)),
            },
            move_state: actor.movement.state(),
            move_index: actor.movement.index(),
            move_remaining: actor.movement.remaining(),
            floor_follow: actor.floor.landscape_follow,
            collision_attribute: actor.floor.attribute,
            floor_height: actor.floor.last_height,
            dynamics_managers: actor
                .dynamics
                .as_ref()
                .map_or(0, |rig| rig.rig.active_managers()),
            dynamics_joints: actor.dynamics.as_ref().map_or(0, |rig| rig.rig.joints()),
            dynamics_overrides: actor.dynamics_overrides,
            dynamics_applied: actor.dynamics_applied,
            face: actor.face,
            waves: actors.wave_rows(actor.id),
            lens_flares: actor
                .waves
                .as_ref()
                .map_or_else(|| Arc::from([]), |waves| Arc::clone(&waves.lens_flares)),
            palette_morph: {
                let owner = palette_owner(actors, actor);
                let mut live = lycoris_formats::palette_morph::LiveParameters::default();
                if !owner.animation.texture_modifiers.installed() {
                    for channel in owner.auto_rate.palette_morphs() {
                        live.set(channel.index, channel.value);
                    }
                }
                live
            },
            colour_rate: if actor.animation.colours.is_some() {
                actor.auto_rate.programmable_extra_rate()
            } else {
                actor.auto_rate.colour_rate_product()
            },
            node_colour_rates: actor
                .auto_rate
                .named_rates()
                .iter()
                .map(|row| {
                    let value = if actor.animation.colours.is_some() {
                        row.rates.programmable_extra_rate()
                    } else {
                        let mut rate = row.rates.colour_rate_product();
                        rate[3] = row.rates.transparency_product();
                        rate
                    };
                    NodeColourRatePresentation {
                        node: row.node,
                        value,
                    }
                })
                .collect(),
            node_scales: actor
                .auto_rate
                .node_scales()
                .iter()
                .filter_map(|row| {
                    actor
                        .animation
                        .node_scale(row.node)
                        .map(|value| NodeScalePresentation {
                            node: row.node,
                            value,
                        })
                })
                .collect(),
            node_palette_morphs: palette_owner(actors, actor)
                .animation
                .colours
                .as_ref()
                .map_or_else(Vec::new, |model| {
                    model
                        .layout
                        .nodes
                        .iter()
                        .filter_map(|node| {
                            matches!(
                                node.destination,
                                crate::animation_colour::ColourDestination::Mesh(_)
                            )
                            .then_some(node.object)
                        })
                        .flat_map(|mesh| {
                            palette_owner(actors, actor)
                                .animation
                                .texture_modifiers
                                .palette_values_for_mesh(mesh)
                                .map(|value| NodePaletteMorphPresentation {
                                    mesh: value.mesh,
                                    segment_offset: value.segment_offset,
                                    record_offset: value.record_offset,
                                    slot: value.slot,
                                    id: value.id,
                                    variant: value.variant,
                                    value: value.value,
                                })
                        })
                        .collect()
                }),
            texture_modifiers: actor
                .animation
                .colours
                .as_ref()
                .map_or_else(Vec::new, |model| {
                    model
                        .layout
                        .nodes
                        .iter()
                        .filter_map(|node| {
                            matches!(
                                node.destination,
                                crate::animation_colour::ColourDestination::Mesh(_)
                            )
                            .then_some(node.object)
                        })
                        .flat_map(|mesh| {
                            actor
                                .animation
                                .texture_modifiers
                                .texture_values_for_mesh(mesh)
                                .map(|value| NodeTextureModifierPresentation {
                                    mesh: value.mesh,
                                    segment_offset: value.segment_offset,
                                    record_offset: value.record_offset,
                                    slot: value.slot,
                                    id: value.id,
                                    name: value.name,
                                    initial: value.initial,
                                    value: value.value,
                                })
                        })
                        .collect()
                }),
            bustup_camera: actor.specified_camera,
            clone_of: actor.clone_of,
            scissor: actor.scissor,
            fog: actor.fog,
        })
        .collect()
}

/// The particle half of one Run's publication.
///
/// The counters are the tick's own report, cleared and refilled by
/// [`crate::particles::ParticleWorld::tick`], so a Run that emitted nothing
/// publishes zeroes rather than the last burst's figures.
fn particles(
    world: &crate::world::World,
    limit: usize,
) -> (ParticlePresentation, Vec<crate::particles::SpriteElement>) {
    use crate::particles::ParticleEvent;
    let report = world.particles.report();
    let mut presentation = ParticlePresentation {
        emitters: world.particles.emitters.len(),
        engines: world.particles.engines.len(),
        live: world.particles.live_elements(),
        ..ParticlePresentation::default()
    };
    for event in &report.events {
        match event {
            ParticleEvent::Born { .. } => presentation.births += 1,
            ParticleEvent::Dropped { .. } => presentation.dropped += 1,
            ParticleEvent::Died { .. } => presentation.deaths += 1,
        }
    }
    presentation.fast_draws = report.draws.fast as usize;
    presentation.knuth_draws = report.draws.knuth as usize;
    let mut sprites = Vec::new();
    world.particles.world_sprite_elements(limit, &mut sprites);
    (presentation, sprites)
}

pub(crate) fn particle_object_rate(
    actor_state: &crate::actors::Actor,
    node_index: usize,
) -> [f32; 4] {
    let rates = actor_state
        .auto_rate
        .named_rate(node_index as u32)
        .unwrap_or(&actor_state.auto_rate);
    let renderer = actor_state
        .animation
        .colours
        .as_ref()
        .filter(|colours| {
            colours.layout.nodes.get(node_index).is_some_and(|node| {
                matches!(
                    node.destination,
                    crate::animation_colour::ColourDestination::ParticleEngine(_)
                )
            })
        })
        .and_then(|colours| colours.colour_value_for_node(node_index).ok());
    let programmable = if renderer.is_some() {
        rates.programmable_extra_rate()
    } else {
        let mut rate = rates.colour_rate_product();
        rate[3] = rates.transparency_product();
        rate
    };
    let renderer = renderer.unwrap_or([1.0; 4]);
    std::array::from_fn(|lane| programmable[lane] * renderer[lane])
}

fn map_particles(world: &crate::world::World) -> Option<MapParticlePresentation> {
    let owner = world.map_particle_owner.as_ref()?;
    let bindings = owner
        .emitters
        .iter()
        .enumerate()
        .filter_map(|(material, emitter)| {
            let node = owner.pack.tree.get(material)?;
            if node.parameters.together {
                return None;
            }
            let engine = world.particles.emitters.get(*emitter)?.engine;
            Some(ParticleEngineBinding {
                engine,
                material,
                facing_alpha_bits: world
                    .particles
                    .engines
                    .get(engine)?
                    .clip_out
                    .auto_transparent
                    .map(f32::to_bits),
            })
        })
        .collect();
    Some(MapParticlePresentation {
        pack: Arc::clone(&owner.pack),
        bindings,
    })
}

/// One row per live actor whose own package declares an effect tree, with a
/// draw binding per engine-owning node — the same rule
/// [`map_particles`] publishes the map's under, so a consumer that already
/// draws the map's engines draws these with no new kind.
fn actor_particles(world: &crate::world::World) -> Vec<ActorParticlePresentation> {
    world
        .actor_particle_owners
        .iter()
        .filter_map(|owner| {
            let pack = owner.pack.as_ref()?;
            let actor_state = world.actors.get(owner.actor)?;
            let bindings = owner
                .emitters
                .iter()
                .enumerate()
                .filter_map(|(material, emitter)| {
                    let node = pack.tree.get(material)?;
                    if node.parameters.together {
                        return None;
                    }
                    let engine = world.particles.emitters.get(*emitter)?.engine;
                    Some(ParticleEngineBinding {
                        engine,
                        material,
                        facing_alpha_bits: world
                            .particles
                            .engines
                            .get(engine)?
                            .clip_out
                            .auto_transparent
                            .map(f32::to_bits),
                    })
                })
                .collect::<Vec<_>>();
            if bindings.is_empty() {
                return None;
            }
            let object_colour_rates = bindings
                .iter()
                .map(|binding| {
                    let Some(node_index) =
                        pack.tree.get(binding.material).map(|node| node.node_index)
                    else {
                        return [1.0; 4];
                    };
                    particle_object_rate(actor_state, node_index)
                })
                .collect();
            Some(ActorParticlePresentation {
                actor: owner.actor,
                disk: owner.disk,
                selector: owner.selector,
                pack: Arc::clone(pack),
                bindings,
                object_colour_rates,
                drives: owner.drives.clone(),
                drawn: actor_state.render.drawn(actor_state.data_attached),
                colour_rate: {
                    let mut rate = actor_state.auto_rate.colour_rate_product();
                    rate[3] = actor_state.auto_rate.transparency_product();
                    rate
                },
                node_visibility: node_visibility_rows(actor_state),
            })
        })
        .collect()
}

/// What one Run's publication did with the shared pose pages.
///
/// `rotated + reused` is the number of actors published with a pose, so the
/// pair says directly how much of a snapshot was copied and hashed and how much
/// was an `Arc` clone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PublicationStats {
    /// Pages built this session: a pose whose rows differ from the page the
    /// actor last published.
    pub pages_rotated: u64,
    /// Publications that re-used the page the actor already had.
    pub pages_reused: u64,
    /// Pages the cache is holding — at most one per live posed actor.
    pub cached_pages: usize,
    /// Bytes those pages retain, and the encoding buffer's own capacity. Both
    /// are steady once the session is warm; the second never grows again.
    pub cached_bytes: usize,
    pub scratch_capacity: usize,
}

/// The publication path's per-actor pose pages.
///
/// A warm Run allocates nothing and leased state is never overwritten, yet the
/// rows a Run publishes must outlive it: a page is immutable once built, and a
/// Run that finds an actor's rows unchanged publishes the same page again (no
/// copy, allocation or hash). The change test is the rows themselves, not a
/// revision counter, so a restored checkpoint is compared like any other Run.
#[derive(Debug, Default)]
pub struct PublicationCache {
    slots: Vec<Option<CachedPage>>,
    /// The page encoder's reusable buffer.
    scratch: Vec<u8>,
    stats: PublicationStats,
}

#[derive(Debug)]
struct CachedPage {
    actor: ActorId,
    page: Arc<PosePage>,
}

impl PublicationCache {
    pub fn stats(&self) -> PublicationStats {
        let mut stats = self.stats;
        stats.scratch_capacity = self.scratch.capacity();
        stats.cached_pages = self.slots.iter().flatten().count();
        stats.cached_bytes = self
            .slots
            .iter()
            .flatten()
            .map(|cached| cached.page.retained_bytes())
            .sum();
        stats
    }

    /// The posed node state of every actor whose clip was sampled this Run.
    ///
    /// An actor with no running clip, or one whose provider sampled no pose,
    /// contributes no row at all: the absence is the honest publication of "this
    /// session posed nothing for it", and a consumer keeps whatever it had.
    #[doc(hidden)]
    pub fn poses(
        &mut self,
        actors: &ActorStore,
        limits: AnimationLimits,
    ) -> Vec<ActorPosePresentation> {
        let mut out = Vec::new();
        for actor in actors.iter() {
            let pose = &actor.animation.pose;
            if (pose.is_empty() || pose.clip().is_none())
                && actor.billboards.is_empty()
                && actor.animation.colours.is_none()
                && actor.animation.applied.link_candidates().next().is_none()
            {
                continue;
            }
            let published = pose.len().min(limits.published_tracks);
            let Some(page) = self.page(actor, pose, published) else {
                continue;
            };
            out.push(ActorPosePresentation {
                actor: actor.id,
                clip: pose.clip(),
                frame: pose.frame(),
                blend: pose.blend(),
                refusals: pose.refusals(),
                blended_channels: pose.blended_channels(),
                unbound_channels: pose.unbound_channels(),
                cut_channels: pose.cut_channels(),
                tracks: page,
                link_parents: publish_link_parents(
                    actor.animation.colours.as_ref(),
                    &actor.animation.applied,
                ),
                target_rolls: publish_target_rolls(
                    actor.animation.colours.as_ref(),
                    &actor.animation.applied,
                ),
                object_colours: publish_object_colours(actor.animation.colours.as_ref()),
                billboards: actor
                    .billboards
                    .rotations()
                    .map(|billboard| PublishedBillboardRotation {
                        node: billboard.node,
                        name: billboard.name,
                        rotation: billboard.rotation,
                    })
                    .collect(),
                dynamics: actor
                    .dynamics
                    .as_ref()
                    .into_iter()
                    .flat_map(|rig| rig.rig.outputs())
                    .filter_map(|output| {
                        let rig = actor.dynamics.as_ref()?;
                        let node = usize::try_from(output.node).ok()?;
                        Some(PublishedDynamicsMatrix {
                            node: output.node,
                            name: *rig.node_names.get(node)?,
                            base: output.base,
                            world: output.world,
                        })
                    })
                    .collect(),
                truncated: pose.len().saturating_sub(published),
            });
        }
        out
    }

    /// The page for one actor: the one it already published when the rows are
    /// unchanged, a freshly built one when they are not.
    ///
    /// A slot is keyed by the generational [`ActorId`], so a recycled slot never
    /// inherits the previous occupant's rows however similar they look.
    fn page(
        &mut self,
        actor: &crate::actors::Actor,
        pose: &crate::animation_driver::ActorPose,
        published: usize,
    ) -> Option<Arc<PosePage>> {
        let id = actor.id;
        let index = usize::from(id.index);
        if self.slots.len() <= index {
            let extra = index + 1 - self.slots.len();
            self.slots.try_reserve(extra).ok()?;
            self.slots.resize_with(index + 1, || None);
        }
        if let Some(cached) = self.slots.get(index).and_then(Option::as_ref)
            && cached.actor == id
            && cached.page.tracks.len() == published
            && cached.page.tracks.iter().enumerate().all(|(track, row)| {
                pose.row(track).is_some_and(|current| {
                    // Compare the page's encoded lanes. Application-only
                    // colour_rate_lanes is not part of that encoding.
                    current.link_parent_name == row.pose.link_parent_name
                        && current.lanes().map(|lane| lane.map(f32::to_bits))
                            == row.pose.lanes().map(|lane| lane.map(f32::to_bits))
                }) && pose.raw_name(track) == row.name
            })
            && cached
                .page
                .morph_writes
                .iter()
                .map(|write| {
                    (
                        write.track,
                        write.channel,
                        write.target_id,
                        write.weight.to_bits(),
                    )
                })
                .eq(pose
                    .morph_writes()
                    .iter()
                    .filter(|write| write.track < published)
                    .map(|write| {
                        (
                            write.track,
                            write.channel,
                            write.target_id,
                            write.weight.to_bits(),
                        )
                    }))
            && cached
                .page
                .local_transforms
                .iter()
                .map(|local| {
                    (
                        local.object,
                        local.name,
                        local.position.map(f32::to_bits),
                        local.rotation.map(f32::to_bits),
                        local.scale.map(f32::to_bits),
                    )
                })
                .eq(retained_local_transforms(actor).map(|local| {
                    (
                        local.object,
                        local.name,
                        local.position.map(f32::to_bits),
                        local.rotation.map(f32::to_bits),
                        local.scale.map(f32::to_bits),
                    )
                }))
            && cached
                .page
                .rgba_modifiers
                .iter()
                .map(|row| (row.mesh, row.modifier, row.value.map(f32::to_bits)))
                .eq(retained_rgba_modifiers(actor)
                    .map(|row| (row.mesh, row.modifier, row.value.map(f32::to_bits))))
            && cached
                .page
                .object_visibilities
                .iter()
                .map(|row| (row.object, row.name, row.value.to_bits()))
                .eq(retained_object_visibilities(actor)
                    .map(|row| (row.object, row.name, row.value.to_bits())))
        {
            self.stats.pages_reused = self.stats.pages_reused.saturating_add(1);
            return Some(Arc::clone(&cached.page));
        }
        let mut tracks = Vec::new();
        tracks.try_reserve_exact(published).ok()?;
        for track in 0..published {
            tracks.push(PublishedTrack {
                name: pose.raw_name(track),
                pose: pose.row(track).unwrap_or_default(),
            });
        }
        let morph_writes = pose
            .morph_writes()
            .iter()
            .filter(|write| write.track < published)
            .copied()
            .collect();
        let local_transforms = retained_local_transforms(actor).collect();
        let rgba_modifiers = retained_rgba_modifiers(actor).collect();
        let object_visibilities = retained_object_visibilities(actor).collect();
        let page = Arc::new(PosePage::build_retained(
            tracks,
            morph_writes,
            local_transforms,
            rgba_modifiers,
            object_visibilities,
            &mut self.scratch,
        ));
        self.stats.pages_rotated = self.stats.pages_rotated.saturating_add(1);
        if let Some(slot) = self.slots.get_mut(index) {
            *slot = Some(CachedPage {
                actor: id,
                page: Arc::clone(&page),
            });
        }
        Some(page)
    }
}

fn retained_object_visibilities(
    actor: &crate::actors::Actor,
) -> impl Iterator<Item = PublishedObjectVisibility> + '_ {
    actor.animation.colours.iter().flat_map(|model| {
        model
            .layout
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| {
                let value = actor
                    .animation
                    .applied
                    .object_fields(index)?
                    .visibility_200?;
                (actor.animation.applied.raw_name(index) == Some(node.name)).then_some(
                    PublishedObjectVisibility {
                        object: node.object,
                        name: node.name,
                        value,
                    },
                )
            })
    })
}

fn retained_rgba_modifiers(
    actor: &crate::actors::Actor,
) -> impl Iterator<Item = PublishedRgbaModifier> + '_ {
    actor
        .animation
        .modifiers
        .changed_rgba_values()
        .map(|(owner, value)| PublishedRgbaModifier {
            mesh: owner.mesh,
            modifier: owner.modifier,
            value,
        })
}

fn retained_local_transforms(
    actor: &crate::actors::Actor,
) -> impl Iterator<Item = PublishedLocalTransform> + '_ {
    actor.animation.colours.iter().flat_map(|model| {
        model
            .layout
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| {
                let local = actor.animation.applied.point(index)?;
                (local.stamped && actor.animation.applied.raw_name(index) == Some(node.name))
                    .then_some(PublishedLocalTransform {
                        object: node.object,
                        name: node.name,
                        position: local.position,
                        rotation: local.rotation,
                        scale: local.scale,
                    })
            })
    })
}

/// The animation stage's counters, for a report.
pub fn animation_stats(world: &World) -> AnimationStats {
    world.animation.stats()
}

/// The animation stage order, re-exported so a report can print it beside
/// [`RUN_ORDER`] without importing the driver module.
pub const ANIMATION_STAGES: [crate::animation_driver::AnimationStage; ENGINE_STAGES.len()] =
    ENGINE_STAGES;

/// The command table row for an opcode, re-exported so a report can name a
/// handler without depending on the command module directly.
pub fn opcode_row(opcode: u8) -> table::CommandInfo {
    table::info(opcode)
}

/// `Placement`, `Posture` and `CharacterAnim` are re-exported for callers that
/// build a session report without importing three modules.
pub use crate::placement::Attachment;
#[doc(hidden)]
pub type SessionCharacterAnim = CharacterAnim;

#[cfg(test)]
#[path = "../tests/unit/session/persistent_colour_publication_tests.rs"]
mod persistent_colour_publication_tests;

#[cfg(test)]
#[path = "../tests/unit/session/background_query_publication_tests.rs"]
mod background_query_publication_tests;

#[cfg(test)]
#[path = "../tests/unit/session/palette_record_presentation_tests.rs"]
mod palette_record_presentation_tests;

#[cfg(test)]
#[path = "../tests/unit/session_native_save_tests.rs"]
mod native_save_tests;

#[cfg(test)]
#[path = "../tests/unit/session_save_load_events.rs"]
mod save_load_event_tests;

#[cfg(test)]
#[path = "../tests/unit/session_settings.rs"]
mod settings_tests;

#[cfg(test)]
#[path = "../tests/unit/session_native_controls.rs"]
mod native_controls_tests;

#[cfg(test)]
#[path = "../tests/unit/session_stick_dpad.rs"]
mod stick_dpad_tests;

#[cfg(test)]
#[path = "../tests/unit/session/battle_digest_publication_tests.rs"]
pub(crate) mod battle_digest_publication_tests;

#[cfg(test)]
#[path = "../tests/unit/session/clock_after_mode_change_tests.rs"]
mod clock_after_mode_change_tests;

#[cfg(test)]
#[path = "../tests/unit/session/model_camera_publication_tests.rs"]
mod model_camera_publication_tests;

#[cfg(test)]
#[path = "../tests/unit/session/camera_display_publication_tests.rs"]
mod camera_display_publication_tests;

#[cfg(test)]
#[path = "../tests/unit/session/seeded_event_visual_bootstrap_tests.rs"]
mod seeded_event_visual_bootstrap_tests;

/// Rewinds for the engine's unit tests, the way a host does them: a session
/// keeps no history.
#[cfg(test)]
pub(crate) mod test_replay {
    use super::*;

    /// Everything `session` recorded since `record_inputs(true)` (or its last
    /// take), with music resumed afterwards.
    pub(crate) fn recorded(session: &mut PlaybackSession) -> io::Result<ReplayTranscript> {
        let transcript = session.take_recorded_inputs()?;
        session.resume_bgm_after_export()?;
        Ok(transcript)
    }

    /// Replay `recorded` (inputs recorded since tick 0) on `fresh`, an
    /// identically started session, up to `target`. Returns the replayed
    /// session and the digest of its picture at `target`.
    pub(crate) fn replay_to(
        mut fresh: PlaybackSession,
        recorded: &ReplayTranscript,
        target: u64,
    ) -> io::Result<(PlaybackSession, String)> {
        fresh.install_replay_transcript(recorded.until(target)?)?;
        if target == 0 {
            let digest = fresh.publish_initial_picture()?.digest;
            return Ok((fresh, digest));
        }
        let mut digest = String::new();
        while fresh.replay_target.is_some() {
            digest = fresh.replay_transcript_step()?.digest;
        }
        Ok((fresh, digest))
    }
}
