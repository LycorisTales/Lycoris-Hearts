//! The one authoritative simulation worker.
//!
//! Plan section 3: "One authoritative simulation worker … The simulation
//! executes every engine Run at the established rate. Display refresh never
//! advances scripts." Both halves are structural here:
//!
//! * The worker owns the [`PlaybackSession`] outright. It is created on this
//!   thread — `Box<dyn AssetSource>` is not `Send` and plan section 2 forbids
//!   inventing an `unsafe impl` — so no other thread can reach the session at
//!   all, and the compiler, not a `threading.get_ident()` check, is what
//!   enforces it (`runtime-modules-audit.md` finding 7).
//! * Transport carries no display value. A separate epoch-tagged preparation
//!   admission opens the clock before the first Run; it never changes a trigger.
//!
//! # Sequential engine Runs and host time
//!
//! Engine ticks execute sequentially: neither display refresh nor a clock
//! correction skips script execution or invents completed ticks. Viewer
//! playback retains fixed-step debt and admits at most
//! [`FixedStepClock::MAX_DEBT_TICKS`] per batch, reporting saturation as
//! `Buffering`. Interactive field sessions instead reanchor elapsed host time
//! to the next sequential tick after a stall, preventing accelerated replay
//! of held movement. This field policy discards wall-time backlog, not engine
//! ticks; it does not promise to repay every elapsed wall-clock deadline.
//!
//! A stalled consumer cannot stop the simulation either. When the bounded
//! history refuses a publication because its oldest entry is leased, the Run
//! has already executed; the refusal is counted and reported
//! (`HistoryError::Leased`), which is backpressure on the reader.
#[path = "simulation_worker_title_reset.rs"]
mod title_reset;

use crate::movie_view::MovieBridge;
use crate::{
    audio_lane::AudioSeek,
    bgm_bridge::NativeBgm,
    metrics::{RunStageRow, SimulationCalibration, Stage, StageSamples},
    playback::{MailboxRefusal, PlayRequest, PlaybackPhase, PreparationFacts, SnapshotMailbox},
};
use lycoris_audio::playback_service::SessionPublicationSender;
use lycoris_core::{SessionGeneration, Tick};
use lycoris_engine::{
    bgm_service::BgmDispatch,
    history::HistoryStats,
    session::{PlaybackSession, ReplayTranscript, SessionState, TickRate},
    timing::RunStage as EngineStage,
    world::{PlaybackPolicy, WorldStats},
};
use std::{
    collections::VecDeque,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub use crate::playback::TransportCommand;

/// Bound on the transport queue. A UI that fills it is told so; the queue never
/// grows (`runtime-modules-audit.md` finding 1 is the unbounded one this
/// replaces).
pub const COMMAND_CAPACITY: usize = 64;
// Session construction and checkpoint copies need more stack in debug builds
// than the platform's default worker stack. Reserve it here so desktop launches
// behave the same way as launches from a shell with RUST_MIN_STACK configured.
const SIMULATION_STACK_BYTES: usize = 32 * 1024 * 1024;
const FIRST_PICTURE_TIMEOUT: Duration = Duration::from_secs(10);
// A cold restored picture may name the full field party, NPCs and effects at
// once. Measured pending-Warp restore needed >10s; keep a separate finite host
// budget without changing native transition admission or executing extra Runs.
const RESTORED_PICTURE_TIMEOUT: Duration = Duration::from_secs(30);
/// Runs executed per iteration of the loop while [`PlayRequest::fast_forward`]
/// is in force. One checkpoint interval: long enough that the unpaced span is
/// bounded by the Runs and not by the loop, short enough that a transport
/// command, a preparation completion and the first-picture admission are still
/// applied within a few tens of milliseconds of arriving.
const FAST_FORWARD_BATCH_RUNS: u64 = 120;

/// Sample interactive field control between every Run, including catch-up.
/// Keep every owed Run; only the number admitted per control boundary changes.
fn control_boundary_batch(field: bool, due: u64) -> u64 {
    if field { due.min(1) } else { due }
}

/// Interactive host policy: elapsed loading/slow-work time must not replay
/// held player input at accelerated speed. Retain the next sequential Run's
/// deadline, without changing executed ticks or any engine state. Viewer
/// playback keeps its existing wall-clock debt policy.
fn paced_control_due(field: bool, clock: &mut FixedStepClock) -> u64 {
    if field && clock.due() > 1 {
        clock.active_nanos = clock
            .rate
            .deadline_nanos(clock.executed().saturating_add(1));
    }
    clock.due()
}

/// How long the session waits at [`PlayRequest::capture_hold`] for the host to
/// paint that tick. Generous, because the picture it is waiting for may be the
/// first one after a layout rebuild, and **not** fatal: on expiry the run
/// carries on and the report says the hold expired, which is the same policy
/// the capture wait on the host side already has.
pub const CAPTURE_HOLD_TIMEOUT_SECONDS: u64 = 30;
const CAPTURE_HOLD_TIMEOUT: Duration = Duration::from_secs(CAPTURE_HOLD_TIMEOUT_SECONDS);

/// Host tokens span worker lifetimes. Engine generations remain session-owned.
static HOST_EPOCH: AtomicU64 = AtomicU64::new(0);

fn mint_epoch_from(counter: &AtomicU64, after: u64) -> Result<u64, String> {
    counter
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
            value.max(after).checked_add(1)
        })
        .map(|previous| previous.max(after).saturating_add(1))
        .map_err(|_| "host presentation epoch exhausted".to_owned())
}

// ---------------------------------------------------------------------------
// The fixed-step clock
// ---------------------------------------------------------------------------

/// A rational fixed-step clock that accrues debt rather than skipping Runs.
///
/// `docs/fixed_step_runtime.md` and `session::TickRate` state the rate exactly:
/// tick N is due at `ceil(N * 1e9 / 60)` **active** nanoseconds. "Active" means
/// time while the session is playing: a pause, a seek replay and a preparation
/// stall all add nothing, so no burst of catch-up Runs follows a pause.
#[derive(Debug, Clone, Copy)]
pub struct FixedStepClock {
    rate: TickRate,
    active_nanos: u128,
    executed: u64,
    peak_debt: f64,
}

impl FixedStepClock {
    /// The debt ceiling, in ticks. At the ceiling the clock stops accruing new
    /// work — the already-due Runs still execute — and the caller reports an
    /// explicit stall. Four seconds of 60 Hz playback is the same order as the
    /// legacy history's own four-second refusal, without its hard failure.
    pub const MAX_DEBT_TICKS: u64 = 240;

    pub fn new(rate: TickRate) -> Self {
        Self {
            rate,
            active_nanos: 0,
            executed: 0,
            peak_debt: 0.0,
        }
    }

    /// Add active playback time. Time while paused must never reach here.
    pub fn advance(&mut self, delta: Duration) {
        self.active_nanos = self.active_nanos.saturating_add(delta.as_nanos());
        let debt = self.debt_ticks();
        if debt > self.peak_debt {
            self.peak_debt = debt;
        }
    }

    /// Runs whose deadline has passed and which have not executed yet.
    ///
    /// This is a *count of outstanding Runs*, never a decision to skip any of
    /// them: the caller executes them one after another, and each one it
    /// completes reduces the count by exactly one.
    pub fn due(&self) -> u64 {
        let ticks = self.elapsed_ticks_floor();
        let outstanding = ticks.saturating_sub(self.executed);
        outstanding.min(Self::MAX_DEBT_TICKS)
    }

    /// True when the outstanding work has reached the ceiling: the consumer or
    /// the machine is not keeping up and the caller must say so explicitly.
    pub fn saturated(&self) -> bool {
        self.elapsed_ticks_floor().saturating_sub(self.executed) >= Self::MAX_DEBT_TICKS
    }

    fn elapsed_ticks_floor(&self) -> u64 {
        let numerator = self
            .active_nanos
            .saturating_mul(u128::from(self.rate.numerator.max(1)));
        let denominator =
            1_000_000_000u128.saturating_mul(u128::from(self.rate.denominator.max(1)));
        u64::try_from(numerator / denominator.max(1)).unwrap_or(u64::MAX)
    }

    /// One Run finished. The clock never invents progress: only this moves the
    /// executed count, so a Run the session refused is not counted as done.
    pub fn completed(&mut self) {
        self.executed = self.executed.saturating_add(1);
    }

    pub fn executed(&self) -> u64 {
        self.executed
    }

    pub fn active_nanos(&self) -> u128 {
        self.active_nanos
    }

    /// Outstanding work in fractional ticks. Plan section 6 gates the
    /// steady-state value at ≤1 tick with no accumulation.
    pub fn debt_ticks(&self) -> f64 {
        let numerator = self.active_nanos as f64 * f64::from(self.rate.numerator.max(1));
        let denominator = 1e9 * f64::from(self.rate.denominator.max(1));
        (numerator / denominator) - self.executed as f64
    }

    pub fn peak_debt_ticks(&self) -> f64 {
        self.peak_debt
    }

    /// Wall time until the next Run is due, or zero when one already is.
    pub fn until_next(&self) -> Duration {
        let next = self.executed.saturating_add(1);
        let deadline = self.rate.deadline_nanos(next);
        let remaining = deadline.saturating_sub(self.active_nanos);
        Duration::from_nanos(u64::try_from(remaining).unwrap_or(u64::MAX))
    }

    /// Reset for a restart or a seek destination, keeping the rate.
    pub fn rebase(&mut self, executed: u64) {
        self.active_nanos = self.rate.deadline_nanos(executed);
        self.executed = executed;
    }
}

// ---------------------------------------------------------------------------
// Published status
// ---------------------------------------------------------------------------

/// Copy-only window scheduling view. The 1 ms presentation opportunity poll
/// must not clone `SimulationStatus`'s growing run/stage/diagnostic vectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentationPhase {
    Idle,
    Preparing,
    Playing,
    Paused,
    Seeking,
    Buffering,
    Completed,
    Stopped,
    Failed,
}

impl From<&PlaybackPhase> for PresentationPhase {
    fn from(phase: &PlaybackPhase) -> Self {
        match phase {
            PlaybackPhase::Idle => Self::Idle,
            PlaybackPhase::Preparing => Self::Preparing,
            PlaybackPhase::Playing => Self::Playing,
            PlaybackPhase::Paused => Self::Paused,
            PlaybackPhase::Seeking { .. } => Self::Seeking,
            PlaybackPhase::Buffering { .. } => Self::Buffering,
            PlaybackPhase::Completed => Self::Completed,
            PlaybackPhase::Stopped => Self::Stopped,
            PlaybackPhase::Failed { .. } => Self::Failed,
        }
    }
}

/// Host presentation boundaries, without adding or skipping a native Run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionPicture {
    FadeIn,
    DisplayedMap(u32),
    OpaqueFade,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentationStatus {
    pub phase: PresentationPhase,
    pub accuracy_paused: bool,
    pub epoch: u64,
    pub tick: Tick,
    pub runs_executed: u64,
    pub seek_reports: usize,
    pub step_runs_pending: u64,
    pub step_target_runs: Option<u64>,
    pub preparation_pending: bool,
    pub first_picture_pending: Option<Tick>,
    pub capture_hold_pending: Option<Tick>,
    pub transition_picture_pending: Option<(Tick, TransitionPicture)>,
}

/// One committed logical motor result, attributed to its current runtime.
/// Physical selected-device output is owned by the game/UI thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotorPublication {
    pub generation: SessionGeneration,
    pub epoch: u64,
    pub completed_tick: Tick,
    pub pair: lycoris_engine::vibration::MotorPair,
    pub eligible: bool,
}

impl PresentationStatus {
    /// An event picture must reach the surface before another picture owner
    /// can hide it. These holds are released only by the actual paint path.
    pub fn picture_paint_pending(&self) -> bool {
        self.first_picture_pending.is_some()
            || self.capture_hold_pending.is_some()
            || self.transition_picture_pending.is_some()
    }
}

fn acknowledge_step_application(status: &mut SimulationStatus, step_budget: u32, count: u32) {
    status.step_runs_pending = status.step_runs_pending.saturating_sub(u64::from(count));
    status.step_target_runs = Some(
        status
            .runs_executed
            .saturating_add(u64::from(step_budget))
            .saturating_add(status.step_runs_pending),
    );
}

/// Everything the GUI and the report read from the worker. Read-only: no field
/// here is an input to a Run.
#[derive(Debug, Clone)]
pub struct SimulationStatus {
    pub input_context: lycoris_engine::pad::InputContext,
    /// CSoundManager `+0x38 >= 0` after the last Run: a music track is current.
    pub music_current: bool,
    pub battle_transition_sequence: u64,
    pub battle_unavailable: bool,
    pub(crate) preview_field_recovery: Option<Arc<crate::preview_recovery::PreviewFieldRecovery>>,
    /// Current event-file context and foreground mode-1 script, sampled after Run.
    pub current_event: Option<(u32, u32)>,
    pub phase: PlaybackPhase,
    /// Strict accuracy refusal at the last completed Run. The session remains inspectable.
    pub unsupported_pause: Option<String>,
    pub epoch: u64,
    pub generation: SessionGeneration,
    pub tick: Tick,
    pub motor_publication: Option<MotorPublication>,
    /// Accepted native config bit, absent when this session has no seeded owner.
    pub native_vibration: Option<bool>,
    pub native_battle_camera_mode: Option<u8>,
    /// The controlled character and its camp face selector (person `+0x77`),
    /// for the host window icon. None without a seeded owner.
    pub controlled_face: Option<(u16, u8)>,
    /// Actual World map at the completed boundary, independent of the sparse
    /// persistent-state view. None also represents an absent displayed map.
    pub boundary_map: Option<u32>,
    pub boundary_map_tick: Option<Tick>,
    pub runs_executed: u64,
    /// The cumulative Run target of the newest accepted Step command.
    ///
    /// Published synchronously by [`SimulationWorker::send`] before the worker
    /// can apply the command, so a paused window cannot go to sleep in the
    /// enqueue/apply race. This is display scheduling evidence only; the
    /// worker's private `step_budget` remains the sole execution input.
    pub step_target_runs: Option<u64>,

    pub step_runs_pending: u64,
    pub debt_ticks: f64,
    pub peak_debt_ticks: f64,
    pub active_nanos: u128,
    pub session_state: Option<SessionState>,
    pub title_flags: lycoris_engine::boot::TitleScriptFlags,
    pub save_load: Option<lycoris_engine::message::window_manager::SaveLoadRuntime>,
    pub settings_request: Option<lycoris_engine::world::game_mode::CampSettingsRequest>,
    pub native_save_bgm_state: u16,

    pub title_field_task_readiness: Option<u8>,
    pub native_title_reset: Option<lycoris_engine::world::application_reset::TitleResetReceipt>,
    pub native_title_after_reset_prepared: bool,
    pub native_reset_display_masked: bool,
    /// Source-qualified persistent state captured only when playback reaches a
    /// user-visible result boundary (pause, Stop, tick limit, or natural end).
    /// It is never fed back into the session automatically.
    pub session_result: Option<Arc<lycoris_engine::game_state::ReadySessionSeed>>,
    /// The **running** persistent copy, republished while playback is under
    /// way so a reader can watch the game change it.
    ///
    /// It is the same `World::session_seed` the boundary result captures — the
    /// copy `World::sync_session_seed` rejoins with the interpreter's own flag
    /// array and global values in every Run's Publication phase — sampled
    /// every [`LIVE_STATE_INTERVAL_TICKS`] ticks rather than at every Run, so a
    /// reader pays one clone at 10 Hz instead of sixty. Nothing reads it back
    /// into the session; it is a view.
    pub live_state: Option<Arc<lycoris_engine::game_state::ReadySessionSeed>>,
    /// The executed tick [`Self::live_state`] was taken at.
    pub live_state_tick: Tick,
    pub publication_refusals: u64,
    pub last_refusal: Option<String>,
    pub superseded_snapshots: u64,
    pub buffering_events: u64,
    pub world: WorldStats,
    pub history: HistoryStats,
    pub history_entries: usize,
    pub history_bytes: usize,
    pub checkpoints: usize,
    pub checkpoint_bytes: usize,
    pub parsed_clip_cache: Option<lycoris_engine::world::ParsedClipCacheStats>,
    pub particle_cache: Option<lycoris_engine::world::ParticleCacheStats>,
    /// Actual policy copied once from the created session, outside all Runs.
    /// Retained after Stop for its report; cleared before any new start attempt.
    /// Shared ownership keeps status polling from cloning its equipment vector.
    pub playback_policy: Option<Arc<PlaybackPolicy>>,
    pub preparation: PreparationFacts,
    /// Map dependencies discovered by mode-1 entries admitted after startup.
    /// Cumulative for this epoch so the asynchronous picture loader cannot miss
    /// an id between status polls.
    pub visual_map_ids: Vec<u32>,
    /// Static visual dependencies must be ready before any Run or seek replay.
    pub preparation_pending: bool,
    /// First publication whose host picture must be painted before time resumes.
    pub first_picture_pending: Option<Tick>,
    /// Exact worker-owned boundary, published with the pending hold. Numeric
    /// ticks alone cannot authorize admission after an epoch change.
    pub first_picture_admission: Option<(u64, Tick)>,
    pub last_digest: String,
    /// The digest published at `PlayRequest::witness` during uninterrupted
    /// playback. A seek to the same tick must reproduce it exactly.
    pub witness_digest: Option<(u64, String)>,
    pub diagnostics: Vec<String>,
    pub finished: bool,
    /// Milliseconds of the last Run, retained for the report's joined window.
    pub run_samples: StageSamples,
    /// Outstanding fixed-step work in ticks, sampled once per Run. Plan section
    /// 6 gates the steady-state value at ≤1 tick with no accumulation, which is
    /// a statement about the whole distribution, not about its last value.
    pub debt_samples: StageSamples,
    /// The `(tick, milliseconds)` rows the combined gate joins against. Bounded
    /// like every other diagnostic buffer.
    pub run_rows: Vec<(i64, Option<f64>)>,
    /// One row per measured Run: plan section 6's three per-Run stages,
    /// exclusive, tick-tagged. Bounded by the same `MAX_RUN_ROWS`.
    ///
    /// Tick-tagged so a report can state both the whole run and the frozen
    /// legacy window `legacy-cpu-baseline.md` §3 rule 1 requires, from one
    /// measurement.
    pub stage_rows: Vec<RunStageRow>,
    /// The worker's own answer to "did this thread do anything else inside a
    /// measured window". Decides `calibrated` on every per-stage report.
    pub calibration: SimulationCalibration,
    pub seek_reports: Vec<SeekOutcome>,
    /// Runs executed **unpaced** by [`PlayRequest::fast_forward`], and the tick
    /// the unpaced span ended at. Both are zero in an ordinary paced run, so a
    /// report can state the mode from the run rather than from the flag.
    pub fast_forward_runs: u64,
    pub fast_forward_until: u64,
    /// The tick the session is holding at until the host paints it
    /// ([`PlayRequest::capture_hold`]). `None` whenever nothing is held.
    pub capture_hold_pending: Option<Tick>,
    /// A displayed-map identity change held until that exact picture is painted.
    pub transition_picture_pending: Option<(Tick, TransitionPicture)>,

    pub capture_holds_released: u64,
    pub capture_holds_expired: u64,
}

/// What one completed seek did, kept so the report can prove the equality.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeekOutcome {
    /// Host presentation epoch minted for this seek. The engine generation is
    /// unchanged; this distinguishes a current target picture from an older
    /// seek to the same tick or a new session that reused the tick number.
    pub epoch: u64,
    pub target: u64,
    pub from_checkpoint: u64,
    pub replayed: u64,
    pub digest: String,
    pub cancelled: bool,
}

fn live_page_at(
    session: &PlaybackSession,
    epoch: u64,
    tick: Tick,
) -> Option<crate::live_message::LivePage> {
    let world = session.world();
    let snapshot = &world.talk.snapshot;
    snapshot
        .window_open()
        .then(|| crate::live_message::LivePage {
            epoch,
            tick: tick.0,
            page: world.talk.runtime.page().cloned(),
            name_character: snapshot
                .name_window
                .and_then(|window| window.speaker)
                .and_then(|index| world.talk.speakers.get(index))
                .map(|entry| u32::from(entry.character)),
            name_packet: world.talk.name_packet(),
            local_tiles: world.talk.local_name_tiles(),
        })
}

/// `config.current_character()` and that person's camp face selector, the
/// pair `FaceIcons::icon` takes; character 0 is nobody.
fn controlled_face_of(session: &PlaybackSession) -> Option<(u16, u8)> {
    let seed = session.world().session_seed.as_ref()?;
    let character = seed.state.config.current_character();
    let person = seed.state.people.get(u32::from(character))?;
    (character != 0).then_some((character, person.prefix()[0x77]))
}

impl SimulationStatus {
    fn publish_boundary(&mut self, tick: Tick, map: Option<u32>) {
        self.tick = tick;
        self.boundary_map = map;
        self.boundary_map_tick = Some(tick);
    }

    fn clear_boundary_map(&mut self) {
        self.boundary_map = None;
        self.boundary_map_tick = None;
    }
}

impl Default for SimulationStatus {
    fn default() -> Self {
        Self {
            input_context: Default::default(),
            music_current: false,
            battle_transition_sequence: 0,
            battle_unavailable: false,
            preview_field_recovery: None,
            phase: PlaybackPhase::Idle,
            unsupported_pause: None,
            current_event: None,
            epoch: 0,
            generation: SessionGeneration(0),
            tick: Tick(0),
            motor_publication: None,
            native_vibration: None,
            native_battle_camera_mode: None,
            controlled_face: None,
            boundary_map: None,
            boundary_map_tick: None,
            runs_executed: 0,
            step_target_runs: None,
            step_runs_pending: 0,
            debt_ticks: 0.0,
            peak_debt_ticks: 0.0,
            active_nanos: 0,
            session_state: None,
            title_flags: Default::default(),
            save_load: None,
            settings_request: None,
            native_save_bgm_state: u16::MAX,
            title_field_task_readiness: None,
            native_title_reset: None,
            native_title_after_reset_prepared: false,
            native_reset_display_masked: false,
            session_result: None,
            live_state: None,
            live_state_tick: Tick(0),
            publication_refusals: 0,
            last_refusal: None,
            superseded_snapshots: 0,
            buffering_events: 0,
            world: WorldStats::default(),
            history: HistoryStats::default(),
            history_entries: 0,
            history_bytes: 0,
            checkpoints: 0,
            checkpoint_bytes: 0,
            parsed_clip_cache: None,
            particle_cache: None,
            playback_policy: None,
            preparation: PreparationFacts::default(),
            visual_map_ids: Vec::new(),
            preparation_pending: false,
            first_picture_pending: None,
            first_picture_admission: None,
            last_digest: String::new(),
            witness_digest: None,
            diagnostics: Vec::new(),
            finished: false,
            run_samples: StageSamples::default(),
            debt_samples: StageSamples::default(),
            run_rows: Vec::new(),
            stage_rows: Vec::new(),
            calibration: SimulationCalibration::default(),
            seek_reports: Vec::new(),
            fast_forward_runs: 0,
            fast_forward_until: 0,
            capture_hold_pending: None,
            transition_picture_pending: None,
            capture_holds_released: 0,
            capture_holds_expired: 0,
        }
    }
}

pub const LIVE_STATE_INTERVAL_TICKS: u64 = 6;

const MAX_RUN_ROWS: usize = 32_768;
/// Retained diagnostic lines.
const MAX_DIAGNOSTICS: usize = 256;
/// Interpreter command-trace rows a worker-owned session retains. Worker
/// output never reads the trace; replay a saved state in the research harness
/// for a command listing.
pub(crate) const WORKER_COMMAND_TRACE_ENTRIES: usize = 0;

// ---------------------------------------------------------------------------
// The worker
// ---------------------------------------------------------------------------

/// The owner's handle. Dropping it shuts the worker down and joins it.
pub struct SimulationWorker {
    commands: SyncSender<WorkerCommand>,
    status: Arc<Mutex<SimulationStatus>>,
    cancel_seek: Arc<AtomicBool>,
    freeze_for_capture: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

/// A picture consumer can stop the authoritative session without owning it.
#[derive(Clone)]
pub struct AccuracyFaultSender {
    commands: SyncSender<WorkerCommand>,
}

impl AccuracyFaultSender {
    pub fn submit(
        &self,
        epoch: u64,
        fault: lycoris_engine::accuracy::UnsupportedBehavior,
    ) -> Result<(), TransportError> {
        self.commands
            .send(WorkerCommand::AccuracyFault { epoch, fault })
            .map_err(|_| TransportError::Gone)
    }
}

/// Asset admission is host preparation, never an engine trigger or script input.
enum WorkerCommand {
    RetainTitleSound {
        reply: SyncSender<Result<Option<crate::bgm_bridge::RetainedTitleSound>, String>>,
    },
    AccuracyFault {
        epoch: u64,
        fault: lycoris_engine::accuracy::UnsupportedBehavior,
    },
    Transport(TransportCommand),
    MovieSkip,

    WideDisplay(bool),
    DialogueMode(lycoris_engine::game_state::DialogueMode),
    SoundOutput(u8),
    BattleCamera {
        epoch: u64,
        homing: bool,
        reply: SyncSender<Result<(), String>>,
    },
    Prepared {
        epoch: u64,
        result: Result<(), String>,
    },
    FirstPicture {
        epoch: u64,
        tick: Tick,
        result: Result<(), String>,
    },
    /// A qualified native Draw/Copy owner cannot skip its refused boundary.
    NativePictureFailed {
        epoch: u64,
        tick: Tick,
        message: String,
    },
    /// The host painted the tick the session is holding at for a capture.
    CaptureHeld {
        epoch: u64,
        tick: Tick,
    },
    /// The host painted the first picture carrying a new displayed map.
    CaptureNormalSave {
        reply: SyncSender<Result<lycoris_engine::normal_save::SaveGame, String>>,
    },
    PrepareNormalSave {
        reply: SyncSender<Result<lycoris_engine::normal_save::SaveGame, String>>,
    },
    SaveLoadEvent {
        event: lycoris_engine::session::SaveLoadHostEvent,
        reply: SyncSender<Result<(), String>>,
    },
    CompleteSettings {
        epoch: u64,
        request: lycoris_engine::world::game_mode::CampSettingsRequest,
        outcome: lycoris_engine::world::game_mode::CampSettingsOutcome,
        vibration: Option<lycoris_engine::world::game_mode::NativeVibrationOption>,
        battle_camera_homing: Option<bool>,
        reply: SyncSender<Result<(), String>>,
    },
    SettingsMusic {
        epoch: u64,
        reply: SyncSender<Result<Option<crate::audio_lane::SettingsMusicHold>, String>>,
    },
    EncodeNativeSave {
        request: lycoris_engine::normal_save_native::NativeSaveRequest,
        reply: SyncSender<Result<Vec<u8>, String>>,
    },
    CaptureLycoState {
        reply: SyncSender<Result<ReplayTranscript, String>>,
    },
    RefreshPicture {
        epoch: u64,
        reply: SyncSender<Result<(), String>>,
    },
    TransitionPicture {
        epoch: u64,
        tick: Tick,
        result: Result<(), String>,
    },
}

/// Host admission, independent of engine/script policy. Callers without a
/// presenter explicitly remain unobserved and cannot wait for a nonexistent UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstPicturePolicy {
    #[cfg(test)]
    Unobserved,
    WaitForPresenter,
}

/// Why a transport command could not be queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportError {
    /// The bounded queue is full. Explicit backpressure on the UI, never a
    /// silently discarded command.
    QueueFull,
    /// The worker has exited.
    Gone,
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::QueueFull => f.write_str(
                "the transport queue is full; the simulation worker has not reached a Run boundary \
                 yet",
            ),
            Self::Gone => f.write_str("the simulation worker is not running"),
        }
    }
}

impl SimulationWorker {
    pub fn skip_movie(&self) -> Result<(), TransportError> {
        self.commands
            .try_send(WorkerCommand::MovieSkip)
            .map_err(|error| match error {
                TrySendError::Full(_) => TransportError::QueueFull,
                TrySendError::Disconnected(_) => TransportError::Gone,
            })
    }
    /// Move the live widescreen option, applied at the next Run boundary the
    /// way the console's own config menu moves it under a running scene.
    pub fn set_wide_display(&self, on: bool) -> Result<(), TransportError> {
        self.commands
            .try_send(WorkerCommand::WideDisplay(on))
            .map_err(|error| match error {
                TrySendError::Full(_) => TransportError::QueueFull,
                TrySendError::Disconnected(_) => TransportError::Gone,
            })
    }

    pub fn set_dialogue_mode(
        &self,
        mode: lycoris_engine::game_state::DialogueMode,
    ) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::DialogueMode(mode))
    }

    pub fn set_sound_output(&self, mode: u8) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::SoundOutput(mode & 3))
    }
    pub fn set_battle_camera_homing(
        &self,
        epoch: u64,
        homing: bool,
    ) -> Result<Receiver<Result<(), String>>, TransportError> {
        let (reply, receiver) = sync_channel(1);
        self.enqueue(WorkerCommand::BattleCamera {
            epoch,
            homing,
            reply,
        })?;
        Ok(receiver)
    }

    /// Start the worker with the audio lane attached.
    ///
    /// The session is *not* built yet: the first [`TransportCommand::Play`]
    /// builds it, so the startup trace measures a real click-to-first-picture
    /// rather than a constructor.
    ///
    /// The lane's two halves are handed over together and both are optional:
    /// the sender takes each Run's `TickSnapshot::audio`, and the seeker is
    /// what makes a session seek and an audio seek one event under one new
    /// generation. Everything below is a no-op when the lane is detached, so a
    /// run with no audio behaves exactly as it did before this hook existed.
    pub fn spawn_with_audio(
        request: PlayRequest,
        mailbox: Arc<SnapshotMailbox>,
        audio: AudioAttachment,
        overlay: Option<Arc<crate::live_message::LiveOverlayChannel>>,
        first_picture_policy: FirstPicturePolicy,
        movie: MovieBridge,
    ) -> Self {
        Self::spawn_with_preparation(
            request,
            mailbox,
            audio,
            overlay,
            first_picture_policy,
            movie,
            None,
            Vec::new(),
            crate::playback::VisualRestoreMode::Host,
            None,
        )
    }

    /// Start a fresh worker that reconstructs a saved Run-boundary transcript.
    /// Session creation and replay stay on the simulation thread.
    pub fn spawn_with_lycostate(
        request: PlayRequest,
        mailbox: Arc<SnapshotMailbox>,
        audio: AudioAttachment,
        overlay: Option<Arc<crate::live_message::LiveOverlayChannel>>,
        first_picture_policy: FirstPicturePolicy,
        movie: MovieBridge,
        transcript: ReplayTranscript,
        audio_holds: Vec<lycoris_audio::playback_service::HostAudioHold>,
    ) -> Self {
        Self::spawn_with_preparation(
            request,
            mailbox,
            audio,
            overlay,
            first_picture_policy,
            movie,
            Some(transcript),
            audio_holds,
            crate::playback::VisualRestoreMode::Host,
            None,
        )
    }

    pub fn spawn_with_preparation(
        request: PlayRequest,
        mailbox: Arc<SnapshotMailbox>,
        audio: AudioAttachment,
        overlay: Option<Arc<crate::live_message::LiveOverlayChannel>>,
        first_picture_policy: FirstPicturePolicy,
        movie: MovieBridge,
        restore_transcript: Option<ReplayTranscript>,
        restore_audio_holds: Vec<lycoris_audio::playback_service::HostAudioHold>,
        restore_visual_mode: crate::playback::VisualRestoreMode,
        preparation: Option<Arc<lycoris_session_assets::preparation_service::Service>>,
    ) -> Self {
        let (commands, receiver) = sync_channel(COMMAND_CAPACITY);
        let status = Arc::new(Mutex::new(SimulationStatus::default()));
        let cancel_seek = Arc::new(AtomicBool::new(false));
        let freeze_for_capture = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(0));
        let thread = {
            let status = Arc::clone(&status);
            let cancel_seek = Arc::clone(&cancel_seek);
            let freeze_for_capture = Arc::clone(&freeze_for_capture);
            let epoch = Arc::clone(&epoch);
            std::thread::Builder::new()
                .name("lycoris-simulation".to_owned())
                .stack_size(SIMULATION_STACK_BYTES)
                .spawn(move || {
                    let fast_forward = request.fast_forward.filter(|target| *target > 0);
                    let capture_hold = request.capture_hold;
                    let window_capture_holds =
                        request.window_capture_holds.iter().copied().collect();
                    let window_capture_fast_forward_lead = request.window_capture_fast_forward_lead;
                    let mut worker = Worker {
                        preparation,
                        request,
                        fast_forward,
                        fast_forward_runs: 0,
                        live_state_tick: 0,
                        capture_hold,
                        window_capture_holds,
                        window_capture_fast_forward_lead,
                        awaiting_capture: None,
                        capture_hold_started: None,
                        capture_holds_released: 0,
                        capture_holds_expired: 0,
                        displayed_map: None,
                        awaiting_transition_picture: None,
                        transition_picture_started: None,
                        previous_opaque_fade: false,
                        mailbox,
                        audio,
                        bgm: None,
                        bgm_frozen_for_host: false,
                        committed_motor: None,
                        committed_motor_unpaced: false,
                        audio_lifecycle_fault: None,
                        finish_audio_on_completion: false,
                        preparing_native_title: false,
                        native_title_admission_pending: false,
                        movie,
                        overlay,
                        status,
                        cancel_seek,
                        freeze_for_capture,
                        epoch,
                        session: None,
                        pending_normal_save_reply: None,
                        pending_native_save_reply: None,
                        clock: FixedStepClock::new(TickRate::default()),
                        playing: false,
                        strict_paused: false,
                        run_recoveries: Default::default(),
                        awaiting_preparation: None,
                        first_picture_policy,
                        first_picture_armed: false,
                        awaiting_first_picture: None,
                        first_picture_started: None,
                        first_picture_timeout: FIRST_PICTURE_TIMEOUT,
                        deferred_seek: None,
                        initial_picture_requested: false,
                        step_budget: 0,
                        resync: true,
                        measuring: std::cell::Cell::new(false),
                        interrupted_runs: std::cell::Cell::new(0),
                        seeks: 0,
                        silent_replays: 0,
                        runs_measured: 0,
                        restore_transcript,
                        restore_audio_holds,
                        restore_visual_mode,
                    };
                    if worker.restore_transcript.is_some() {
                        worker.start();
                    }
                    worker.run(&receiver);
                })
                .ok()
        };
        Self {
            commands,
            status,
            cancel_seek,
            freeze_for_capture,
            epoch,
            thread,
        }
    }

    /// Clone normal game save domains at the next completed Run boundary.
    /// The caller owns storage and UI; this never exports replay state.
    pub fn capture_normal_save(
        &self,
    ) -> Result<Receiver<Result<lycoris_engine::normal_save::SaveGame, String>>, TransportError>
    {
        let (reply, receiver) = sync_channel(1);
        self.enqueue(WorkerCommand::CaptureNormalSave { reply })?;
        Ok(receiver)
    }

    /// Admit a native normal save during the next Run, then return its state.
    pub fn save_load_event(
        &self,
        event: lycoris_engine::session::SaveLoadHostEvent,
    ) -> Result<Receiver<Result<(), String>>, TransportError> {
        let (reply, receiver) = sync_channel(1);
        self.enqueue(WorkerCommand::SaveLoadEvent { event, reply })?;
        Ok(receiver)
    }

    pub fn complete_settings(
        &self,
        request: lycoris_engine::world::game_mode::CampSettingsRequest,
        outcome: lycoris_engine::world::game_mode::CampSettingsOutcome,
    ) -> Result<Receiver<Result<(), String>>, TransportError> {
        self.complete_settings_with_vibration(request, outcome, None)
    }

    pub fn complete_settings_with_vibration(
        &self,
        request: lycoris_engine::world::game_mode::CampSettingsRequest,
        outcome: lycoris_engine::world::game_mode::CampSettingsOutcome,
        vibration: Option<lycoris_engine::world::game_mode::NativeVibrationOption>,
    ) -> Result<Receiver<Result<(), String>>, TransportError> {
        self.complete_settings_with_native_options(request, outcome, vibration, None)
    }

    pub fn complete_settings_with_native_options(
        &self,
        request: lycoris_engine::world::game_mode::CampSettingsRequest,
        outcome: lycoris_engine::world::game_mode::CampSettingsOutcome,
        vibration: Option<lycoris_engine::world::game_mode::NativeVibrationOption>,
        battle_camera_homing: Option<bool>,
    ) -> Result<Receiver<Result<(), String>>, TransportError> {
        let (reply, receiver) = sync_channel(1);
        self.enqueue(WorkerCommand::CompleteSettings {
            epoch: self.epoch(),
            request,
            outcome,
            vibration,
            battle_camera_homing,
            reply,
        })?;
        Ok(receiver)
    }
    pub(crate) fn settings_music(
        &self,
    ) -> Result<
        Receiver<Result<Option<crate::audio_lane::SettingsMusicHold>, String>>,
        TransportError,
    > {
        let (reply, receiver) = sync_channel(1);
        self.enqueue(WorkerCommand::SettingsMusic {
            epoch: self.epoch(),
            reply,
        })?;
        Ok(receiver)
    }
    pub fn encode_native_save(
        &self,
        request: lycoris_engine::normal_save_native::NativeSaveRequest,
    ) -> Result<Receiver<Result<Vec<u8>, String>>, TransportError> {
        let (reply, receiver) = sync_channel(1);
        self.enqueue(WorkerCommand::EncodeNativeSave { request, reply })?;
        Ok(receiver)
    }

    pub fn prepare_normal_save(
        &self,
    ) -> Result<Receiver<Result<lycoris_engine::normal_save::SaveGame, String>>, TransportError>
    {
        let (reply, receiver) = sync_channel(1);
        self.enqueue(WorkerCommand::PrepareNormalSave { reply })?;
        Ok(receiver)
    }

    /// Pause at the next completed Run boundary and return its portable transcript.
    pub fn capture_lycostate(
        &self,
    ) -> Result<Receiver<Result<ReplayTranscript, String>>, TransportError> {
        let (reply, receiver) = sync_channel(1);
        self.freeze_for_capture.store(true, Ordering::Release);
        if let Err(error) = self.enqueue(WorkerCommand::CaptureLycoState { reply }) {
            self.freeze_for_capture.store(false, Ordering::Release);
            return Err(error);
        }
        Ok(receiver)
    }

    /// Republish the retained current picture without changing transport or
    /// executing a Run. Settings previews use this after retiring a GPU view.
    pub fn refresh_picture(&self) -> Result<Receiver<Result<(), String>>, TransportError> {
        let (reply, receiver) = sync_channel(1);
        self.enqueue(WorkerCommand::RefreshPicture {
            epoch: self.epoch(),
            reply,
        })?;
        Ok(receiver)
    }

    pub fn send(&self, command: TransportCommand) -> Result<(), TransportError> {
        let step_announcement = if let TransportCommand::Step(count) = command
            && count > 0
        {
            self.status.lock().ok().map(|mut status| {
                let count = u64::from(count);
                let previous = status.step_target_runs;
                let base = previous
                    .unwrap_or(status.runs_executed)
                    .max(status.runs_executed);
                let announced = base.saturating_add(count);
                status.step_runs_pending = status.step_runs_pending.saturating_add(count);
                status.step_target_runs = Some(announced);
                (previous, announced, count)
            })
        } else {
            None
        };
        if matches!(
            command,
            TransportCommand::Play | TransportCommand::Restart | TransportCommand::Step(_)
        ) {
            self.cancel_seek.store(false, Ordering::Release);
        }
        if matches!(
            command,
            TransportCommand::CancelSeek | TransportCommand::Stop | TransportCommand::Shutdown
        ) {
            self.cancel_seek.store(true, Ordering::Release);
        }
        let result = self.enqueue(WorkerCommand::Transport(command));
        if result.is_err()
            && let Some((previous, announced, count)) = step_announcement
            && let Ok(mut status) = self.status.lock()
        {
            status.step_runs_pending = status.step_runs_pending.saturating_sub(count);
            if status.step_target_runs == Some(announced) {
                status.step_target_runs = previous;
            } else if let Some(target) = status.step_target_runs.as_mut() {
                *target = target.saturating_sub(count);
            }
        }
        result
    }

    pub fn accuracy_fault_sender(&self) -> AccuracyFaultSender {
        AccuracyFaultSender {
            commands: self.commands.clone(),
        }
    }

    pub fn finish_preparation(
        &self,
        epoch: u64,
        result: Result<(), String>,
    ) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::Prepared { epoch, result })
    }

    pub fn finish_first_picture(
        &self,
        epoch: u64,
        tick: Tick,
        result: Result<(), String>,
    ) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::FirstPicture {
            epoch,
            tick,
            result,
        })
    }

    pub fn fail_native_picture(
        &self,
        epoch: u64,
        tick: Tick,
        message: String,
    ) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::NativePictureFailed {
            epoch,
            tick,
            message,
        })
    }

    /// Acknowledge the painted picture of a tick the session is holding at for
    /// a capture. Ignored unless that exact `(epoch, tick)` is being held.
    pub fn finish_capture_hold(&self, epoch: u64, tick: Tick) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::CaptureHeld { epoch, tick })
    }

    /// Admit a painted map boundary or completed opaque fade endpoint.
    pub fn finish_transition_picture(
        &self,
        epoch: u64,
        tick: Tick,
        result: Result<(), String>,
    ) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::TransitionPicture {
            epoch,
            tick,
            result,
        })
    }

    fn enqueue(&self, command: WorkerCommand) -> Result<(), TransportError> {
        match self.commands.try_send(command) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(TransportError::QueueFull),
            Err(TrySendError::Disconnected(_)) => Err(TransportError::Gone),
        }
    }

    pub fn status(&self) -> SimulationStatus {
        self.status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default()
    }

    /// A nonblocking, copy-only status read for window presentation pacing.
    /// Contention means "try again", never a reason to clone or block behind a
    /// Run publication on the window thread.
    pub fn presentation_status(&self) -> Option<PresentationStatus> {
        self.status
            .try_lock()
            .ok()
            .map(|status| PresentationStatus {
                phase: PresentationPhase::from(&status.phase),
                accuracy_paused: status.unsupported_pause.is_some(),
                epoch: status.epoch,
                tick: status.tick,
                runs_executed: status.runs_executed,
                seek_reports: status.seek_reports.len(),
                step_runs_pending: status.step_runs_pending,
                step_target_runs: status.step_target_runs,
                preparation_pending: status.preparation_pending,
                first_picture_pending: status.first_picture_pending,
                capture_hold_pending: status.capture_hold_pending,
                transition_picture_pending: status.transition_picture_pending,
            })
    }

    /// The shared status the picture worker reads its active-time base from.
    /// Read-only in practice: nothing outside this module writes it, and no
    /// field of it is an input to a Run.
    pub fn status_handle(&self) -> Arc<Mutex<SimulationStatus>> {
        Arc::clone(&self.status)
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    /// Transfer native sound at a completed boundary and join its old producer.
    pub(crate) fn take_title_sound(
        &mut self,
    ) -> io::Result<Option<crate::bgm_bridge::RetainedTitleSound>> {
        let (reply, received) = sync_channel(1);
        self.commands
            .send(WorkerCommand::RetainTitleSound { reply })
            .map_err(|_| io::Error::other("title sound producer is no longer available"))?;
        let result = received
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| io::Error::other(format!("title sound handoff failed: {error}")))?
            .map_err(io::Error::other)?;
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| io::Error::other("title sound producer panicked"))?;
        }
        Ok(result)
    }

    /// Stop the worker and join it. Called by `Drop` too, so a session's
    /// resources are released exactly once at a deterministic point.
    pub fn shutdown(&mut self) {
        self.cancel_seek.store(true, Ordering::Release);
        let _ = self
            .commands
            .send(WorkerCommand::Transport(TransportCommand::Shutdown));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for SimulationWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The audio lane's two halves, as the simulation worker holds them.
///
/// `Default` is the detached lane, which is what every run that did not ask for
/// audio takes: nothing is published and no seek is mirrored.
#[derive(Clone, Debug, Default)]
pub struct AudioAttachment {
    /// Only a retained native title/menu lifecycle may translate legacy title records.
    pub(crate) retained_title_sound: Option<crate::bgm_bridge::RetainedTitleSound>,
    /// Takes one `TickSnapshot::audio` per Run.
    pub sender: Option<SessionPublicationSender>,
    /// Flushes the adapter and re-primes the service under a new generation.
    pub seek: Option<AudioSeek>,
}

struct Worker {
    preparation: Option<Arc<lycoris_session_assets::preparation_service::Service>>,
    request: PlayRequest,
    /// [`PlayRequest::fast_forward`], as the loop reads it: Runs below this
    /// executed count are unpaced. `None` is ordinary paced playback.
    fast_forward: Option<u64>,
    /// Runs this worker actually executed unpaced, so the report states what
    /// the run did rather than what was asked for.
    fast_forward_runs: u64,
    /// The executed tick the running persistent copy was last republished at
    /// ([`LIVE_STATE_INTERVAL_TICKS`]).
    live_state_tick: u64,
    /// [`PlayRequest::capture_hold`]. Retained rather than consumed, so a seek
    /// that replays past the tick holds there again.
    capture_hold: Option<u64>,
    /// Ordered native-window capture holds. The front is removed only after
    /// the host confirms the acquired post-egui PNG and JSON were saved, or
    /// after the existing bounded hold expires with an explicit failure note.
    window_capture_holds: VecDeque<u64>,
    window_capture_fast_forward_lead: Option<u64>,
    /// The `(epoch, tick)` the session is holding at, and when the hold began.
    awaiting_capture: Option<(u64, Tick)>,
    capture_hold_started: Option<Instant>,
    capture_holds_released: u64,
    capture_holds_expired: u64,
    /// Last displayed-map identity admitted by the host.
    displayed_map: Option<u32>,
    /// Exact first picture of a new displayed map, held before the next Run.
    awaiting_transition_picture: Option<(u64, Tick, TransitionPicture)>,
    transition_picture_started: Option<Instant>,
    previous_opaque_fade: bool,
    mailbox: Arc<SnapshotMailbox>,
    audio: AudioAttachment,
    bgm: Option<NativeBgm>,
    bgm_frozen_for_host: bool,
    committed_motor: Option<MotorPublication>,
    committed_motor_unpaced: bool,
    /// A reached audio gap terminates this runtime's service. Only a fresh
    /// PlaybackRuntime owns enough state to construct another one.
    audio_lifecycle_fault: Option<lycoris_audio::timeline::UnsupportedAudioEffect>,
    finish_audio_on_completion: bool,
    preparing_native_title: bool,
    native_title_admission_pending: bool,
    movie: MovieBridge,
    /// The presenter's half of the message overlay: the laid page of each Run
    /// that had an open window, keyed by tick. `crate::live_message`'s
    /// `LiveOverlayChannel` states why the snapshot cannot carry it.
    overlay: Option<Arc<crate::live_message::LiveOverlayChannel>>,
    status: Arc<Mutex<SimulationStatus>>,
    cancel_seek: Arc<AtomicBool>,
    freeze_for_capture: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    session: Option<PlaybackSession>,
    pending_normal_save_reply:
        Option<SyncSender<Result<lycoris_engine::normal_save::SaveGame, String>>>,
    pending_native_save_reply: Option<SyncSender<Result<Vec<u8>, String>>>,
    clock: FixedStepClock,
    playing: bool,
    /// An Unsupported Run cannot be retried by Play, Step or Seek.
    strict_paused: bool,
    /// Preview Runs that failed and were skipped, counted for the log.
    run_recoveries: lycoris_engine::accuracy::PreviewLimitations,
    awaiting_preparation: Option<u64>,
    first_picture_policy: FirstPicturePolicy,
    first_picture_armed: bool,
    awaiting_first_picture: Option<(u64, Tick)>,
    first_picture_started: Option<Instant>,
    first_picture_timeout: Duration,
    deferred_seek: Option<Tick>,
    initial_picture_requested: bool,
    /// Runs still owed to a `Step` command.
    step_budget: u32,
    /// Set when the timing base must be retaken: preparing a session, resuming
    /// from a pause and finishing a seek all take wall time that is **not**
    /// active playback time, and charging it as debt would make the pipeline
    /// look behind when nothing had been skipped.
    resync: bool,
    /// Open while a Run's timing window is open. Every other entry point on
    /// this thread checks it; see [`Worker::outside_the_run_window`].
    measuring: std::cell::Cell<bool>,
    /// Windows some other worker work was observed inside. Zero by
    /// construction — the window covers exactly `PlaybackSession::run_once` —
    /// and counted so the construction is a live assertion rather than a
    /// comment that a later edit could quietly falsify.
    interrupted_runs: std::cell::Cell<u64>,
    /// Seeks and the Runs they replayed silently, so the difference between
    /// Runs executed and Runs measured is visible in the report.
    seeks: u64,
    silent_replays: u64,
    runs_measured: u64,
    restore_transcript: Option<ReplayTranscript>,
    restore_audio_holds: Vec<lycoris_audio::playback_service::HostAudioHold>,
    restore_visual_mode: crate::playback::VisualRestoreMode,
}

impl Worker {
    fn mute_motor_publication(&self) {
        self.update(|status| status.motor_publication = None);
    }

    fn retire_motor_commit(&mut self) {
        self.committed_motor = None;
        self.committed_motor_unpaced = false;
        self.mute_motor_publication();
    }

    fn refresh_motor_publication(&self) {
        let epoch = self.epoch.load(Ordering::Acquire);
        let controlled_face = self.session.as_ref().and_then(controlled_face_of);
        let native_vibration = self.session.as_ref().and_then(|session| {
            session
                .world()
                .session_seed
                .as_ref()
                .map(|seed| seed.state.config.vibration_enabled())
        });
        let native_battle_camera_mode = self.session.as_ref().and_then(|session| {
            session
                .world()
                .session_seed
                .as_ref()
                .map(|seed| seed.state.config.battle_camera_mode())
        });
        let eligible = self.playing
            && !self.strict_paused
            && !self.committed_motor_unpaced
            && self.fast_forward_remaining() == 0
            && !self.freeze_for_capture.load(Ordering::Acquire)
            && self.awaiting_preparation.is_none()
            && self.awaiting_first_picture.is_none()
            && self.awaiting_capture.is_none()
            && self.awaiting_transition_picture.is_none()
            && !self.settings_pending()
            && !self
                .bgm
                .as_ref()
                .is_some_and(|bgm| bgm.bridge.is_reconstructing())
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.state() == SessionState::Running);
        let publication = self.committed_motor.filter(|commit| {
            eligible
                && commit.epoch == epoch
                && self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.generation() == commit.generation)
        });
        self.update(|status| {
            status.native_vibration = native_vibration;
            status.controlled_face = controlled_face;
            status.native_battle_camera_mode = native_battle_camera_mode;
            status.motor_publication = publication
                .filter(|_| {
                    matches!(
                        &status.phase,
                        PlaybackPhase::Playing | PlaybackPhase::Buffering { .. }
                    )
                })
                .map(|mut publication| {
                    publication.eligible = true;
                    publication
                });
        });
    }

    fn retain_title_sound(&mut self) -> io::Result<Option<crate::bgm_bridge::RetainedTitleSound>> {
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| io::Error::other("no title session owns this sound handoff"))?;
        if session.world().map.displayed != Some(u32::from(lycoris_engine::boot::TITLE_MAP))
            || self.strict_paused
            || self.audio_lifecycle_fault.is_some()
        {
            return Err(io::Error::other(
                "sound retention requires a healthy completed title",
            ));
        }
        let clock = session.world().map.world_clock.current() as u32;
        self.playing = false;
        self.step_budget = 0;
        self.resume_bgm_host()?;
        if let Some(owner) = self.audio.retained_title_sound.clone() {
            owner.set_driver_activity(true, false)?;
            owner.set_paused(false)?;
            // The menu now owns continuous sound; release must not stop it.
            self.audio.retained_title_sound = None;
            return Ok(Some(owner));
        }
        self.bgm
            .take()
            .map(|bgm| crate::bgm_bridge::RetainedTitleSound::new(bgm, clock))
            .transpose()
    }

    fn update_bgm_host_activity(&self) -> io::Result<()> {
        let running = self.playing
            && self.fast_forward_remaining() == 0
            && !self.strict_paused
            && !self.bgm_frozen_for_host;
        let held = !self.strict_paused
            && !self.bgm_frozen_for_host
            && (self.settings_pending()
                || self.awaiting_transition_picture.is_some()
                || (self.mailbox.ordered()
                    && !self
                        .mailbox
                        .has_capacity_in_epoch(self.epoch.load(Ordering::Acquire))));
        if let Some(bgm) = &self.bgm {
            bgm.set_running(running);
            bgm.set_held(held);
        }
        if let Some(owner) = &self.audio.retained_title_sound {
            owner.set_driver_activity(running, held)?;
        }
        Ok(())
    }

    fn freeze_bgm_host(&mut self) -> io::Result<()> {
        if let Some(owner) = &self.audio.retained_title_sound {
            owner.set_paused(true)?;
        }
        self.mute_motor_publication();
        if let Some(bgm) = &self.bgm {
            bgm.set_running(false);
            bgm.set_held(false);
        }
        if let Some(session) = &mut self.session {
            session.freeze_bgm_for_host()?;
        }
        self.bgm_frozen_for_host = true;
        Ok(())
    }

    fn resume_bgm_host(&mut self) -> io::Result<()> {
        if let Some(owner) = &self.audio.retained_title_sound {
            owner.set_paused(false)?;
        }
        if self.bgm_frozen_for_host {
            if let Some(session) = &self.session {
                session.resume_bgm_after_export()?;
            }
            self.bgm_frozen_for_host = false;
        }
        Ok(())
    }

    /// A physical delivery overrun (a starved audio worker or bridge under
    /// host load) detached the music. Between Runs, move the engine's music
    /// owner to its next delivery epoch and reattach the consumer there, so
    /// music and source sound resume after a short gap instead of staying off.
    fn rebind_bgm_delivery(&mut self) {
        let (Some(bgm), Some(session)) = (&self.bgm, self.session.as_mut()) else {
            return;
        };
        if let Err(error) = bgm.bridge.rebind_with(|| session.rebind_bgm_delivery()) {
            self.note(format!("native BGM delivery rebind failed: {error}"));
        }
    }

    fn apply_bgm_source_fault(&mut self, error: io::Error) {
        // A source callback can fail after committing its exact Held credit.
        // Absorb that accepted head before recording the stop on the World.
        if let Err(barrier_error) = self.freeze_bgm_host() {
            self.note(format!("native BGM fault barrier failed: {barrier_error}"));
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let fault = error
            .get_ref()
            .and_then(|error| error.downcast_ref::<lycoris_engine::accuracy::UnsupportedBehavior>())
            .cloned()
            .unwrap_or_else(|| {
                lycoris_engine::accuracy::UnsupportedBehavior::new(
                    "SC17",
                    error.to_string(),
                    session.tick().0,
                )
            });
        if session.world().policy.accuracy == lycoris_engine::accuracy::AccuracyPolicy::Preview {
            if let Ok(Some(message)) = session.record_preview_limitation(fault.clone(),
                "native BGM work has no qualified continuation; preserve the last accepted boundary and stop this runtime") {
                crate::accuracy_log::record(&message);
            }
        } else {
            session.halt_for_accuracy(fault.clone());
        }
        self.playing = false;
        self.step_budget = 0;
        self.strict_paused = true;
        self.resync = true;
        if let Some(audio) = &self.audio.seek {
            audio.pause();
        }
        let message = fault.to_string();
        self.update(|status| {
            status.unsupported_pause = Some(message.clone());
            status.step_target_runs = None;
        });
        self.set_phase(PlaybackPhase::Paused);
        self.note(format!("native BGM source stopped: {message}"));
    }

    fn settings_music(
        &mut self,
        epoch: u64,
    ) -> Result<Option<crate::audio_lane::SettingsMusicHold>, String> {
        if epoch != self.epoch.load(Ordering::Acquire) || self.session.is_none() {
            return Err("the Camp music caller is no longer available".into());
        }
        if self.playing || self.step_budget > 0 {
            return Err("the Camp caller must be paused before retaining its music".into());
        }
        if self.strict_paused || self.audio_lifecycle_fault.is_some() {
            return Err("the Camp audio service stopped at an unsupported operation".into());
        }
        if self
            .bgm
            .as_ref()
            .is_some_and(|bgm| bgm.bridge.is_reconstructing())
        {
            return Err("native BGM reconstruction must finish before retaining Camp music".into());
        }
        self.resume_bgm_host().map_err(|error| error.to_string())?;
        if let Some(bgm) = &self.bgm {
            bgm.set_held(true);
        }
        let hold = self
            .audio
            .seek
            .as_ref()
            .map(crate::audio_lane::AudioSeek::settings_music_hold)
            .transpose()
            .map_err(|error| error.to_string())?;
        eprintln!(
            "settings.audio stage=caller-music-hold epoch={epoch} world_tick={} attached={}",
            self.session.as_ref().unwrap().tick().0,
            hold.is_some(),
        );
        Ok(hold)
    }
    /// The assertion behind `calibrated`.
    ///
    /// Called from every worker entry point that is *not* the Run itself. If
    /// the timing window is open when one of them runs, the thread did
    /// something other than the Run inside a measured window and the proxy —
    /// exclusive wall time on this thread — no longer describes the sample, so
    /// the window is counted as interrupted and `calibrated` becomes false for
    /// the whole report.
    fn outside_the_run_window(&self) {
        if self.measuring.get() {
            self.interrupted_runs
                .set(self.interrupted_runs.get().saturating_add(1));
        }
    }

    fn calibration(&self) -> SimulationCalibration {
        SimulationCalibration {
            runs_measured: self.runs_measured,
            interrupted_runs: self.interrupted_runs.get(),
            seeks: self.seeks,
            silent_replays: self.silent_replays,
        }
    }

    fn update(&self, edit: impl FnOnce(&mut SimulationStatus)) {
        self.outside_the_run_window();
        if let Ok(mut status) = self.status.lock() {
            edit(&mut status);
            // Publish the existing live wait under the same lock as its pending
            // tick. Acknowledgement, timeout and transport changes retire it
            // through this update; selection never invents a clock advance.
            status.first_picture_admission = self.awaiting_first_picture;
        }
    }

    fn set_phase(&self, phase: PlaybackPhase) {
        self.update(|status| {
            if !matches!(
                &phase,
                PlaybackPhase::Playing | PlaybackPhase::Buffering { .. }
            ) {
                status.motor_publication = None;
            }
            status.phase = phase;
        });
    }

    fn note(&self, message: String) {
        // Pauses must reach the process log: in the game window a stopped
        // simulation otherwise looks like a silent freeze.
        if message.starts_with("accuracy")
            || message.starts_with("audio service stopped")
            || message.starts_with("run failed")
            || message.starts_with("first picture preparation failed")
            || message.contains("picture admission failed")
        {
            crate::accuracy_log::record(&message);
        }
        self.update(|status| {
            if status.diagnostics.len() >= MAX_DIAGNOSTICS {
                status.diagnostics.remove(0);
            }
            status.diagnostics.push(message);
        });
    }

    /// Play skips the audio resume while a picture handshake or Camp settings
    /// is pending. The clearing side must then resume, or a service paused by
    /// a released settings music hold stays paused while the EE keeps
    /// committing sound, until its bounded delivery overflows.
    fn resume_audio_if_ready(&self) {
        if self.playing
            && self.awaiting_preparation.is_none()
            && !self.settings_pending()
            && self.awaiting_first_picture.is_none()
            && self.awaiting_capture.is_none()
            && let Some(seek) = self.audio.seek.as_ref()
        {
            seek.resume();
        }
    }

    fn settings_pending(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.camp_settings_request().is_some())
    }

    fn set_battle_camera_homing(&mut self, epoch: u64, homing: bool) -> Result<(), String> {
        self.outside_the_run_window();
        if epoch != self.epoch.load(Ordering::Acquire) {
            return Err("The settings game changed before the camera option was accepted.".into());
        }
        if self.strict_paused {
            return Err("The accuracy-paused session cannot accept a camera option.".into());
        }
        self.session
            .as_mut()
            .ok_or_else(|| "No active game configuration is available.".to_owned())?
            .set_battle_camera_homing(homing)
            .map_err(|error| error.to_string())
    }

    fn complete_settings(
        &mut self,
        epoch: u64,
        request: lycoris_engine::world::game_mode::CampSettingsRequest,
        outcome: lycoris_engine::world::game_mode::CampSettingsOutcome,
        vibration: Option<lycoris_engine::world::game_mode::NativeVibrationOption>,
        battle_camera_homing: Option<bool>,
    ) -> Result<(), String> {
        self.outside_the_run_window();
        if epoch != self.epoch.load(Ordering::Acquire) {
            return Err("settings completion belongs to an expired runtime".into());
        }
        if self.strict_paused {
            return Err("cannot complete settings while accuracy-paused".into());
        }
        self.session
            .as_mut()
            .ok_or_else(|| "no active camp settings session".to_owned())?
            .complete_camp_settings_with_native_options(
                request,
                outcome,
                vibration,
                battle_camera_homing,
            )
            .map_err(|error| error.to_string())?;
        // A changed native option has not committed until the next Sync.
        // Do not resurrect an older pair while that completion is pending.
        if vibration.is_some() {
            self.retire_motor_commit();
        }
        self.update(|status| status.settings_request = None);
        self.resync = true;
        self.resume_audio_if_ready();
        Ok(())
    }

    fn run(&mut self, commands: &Receiver<WorkerCommand>) {
        let mut last = Instant::now();
        loop {
            // Commands are applied here, between Runs — the plan's
            // "boundary-applied commands". Nothing below this point can accept
            // one, so no command can land mid-Run.
            while let Ok(command) = commands.try_recv() {
                let keep_running = match command {
                    WorkerCommand::Transport(command) => self.apply(command),
                    WorkerCommand::AccuracyFault { epoch, fault } => {
                        self.apply_accuracy_fault(epoch, fault);
                        true
                    }
                    WorkerCommand::MovieSkip => {
                        if self.strict_paused || self.settings_pending() {
                            continue;
                        }
                        if let Some(session) = self.session.as_mut() {
                            session.set_movie_input(lycoris_engine::movie::MovieInput::new(
                                lycoris_engine::movie::PAD_START,
                            ));
                        }
                        true
                    }
                    WorkerCommand::WideDisplay(on) => {
                        if self.strict_paused {
                            continue;
                        }
                        if let Some(session) = self.session.as_mut() {
                            session.set_wide_display(on);
                        }
                        true
                    }
                    WorkerCommand::DialogueMode(mode) => {
                        if self.strict_paused {
                            continue;
                        }
                        if let Some(session) = self.session.as_mut() {
                            session.set_dialogue_mode(mode);
                        }
                        true
                    }
                    WorkerCommand::SoundOutput(mode) => {
                        if self.strict_paused {
                            continue;
                        }
                        if let Some(session) = self.session.as_mut() {
                            session.set_sound_output(mode);
                        }
                        true
                    }
                    WorkerCommand::BattleCamera {
                        epoch,
                        homing,
                        reply,
                    } => {
                        let result = self.set_battle_camera_homing(epoch, homing);
                        let _ = reply.try_send(result);
                        true
                    }
                    WorkerCommand::Prepared { epoch, result } => {
                        self.finish_preparation(epoch, result);
                        true
                    }
                    WorkerCommand::FirstPicture {
                        epoch,
                        tick,
                        result,
                    } => {
                        self.finish_first_picture(epoch, tick, result);
                        true
                    }
                    WorkerCommand::NativePictureFailed {
                        epoch,
                        tick,
                        message,
                    } => {
                        self.fail_native_picture(epoch, tick, message);
                        true
                    }
                    WorkerCommand::CaptureHeld { epoch, tick } => {
                        self.release_capture_hold(epoch, tick, true);
                        true
                    }
                    WorkerCommand::CaptureNormalSave { reply } => {
                        let result = self
                            .session
                            .as_ref()
                            .ok_or_else(|| "there is no active game session to save".to_owned())
                            .and_then(|session| {
                                if session.accuracy_stop().is_some() {
                                    return Err("cannot save an accuracy-stopped game".to_owned());
                                }
                                session
                                    .world()
                                    .capture_normal_save()
                                    .map_err(|error| error.to_string())
                            });
                        let _ = reply.try_send(result);
                        true
                    }
                    WorkerCommand::PrepareNormalSave { reply } => {
                        if self.pending_normal_save_reply.is_some() {
                            let _ = reply.try_send(Err(
                                "a normal save request is already pending".to_owned()
                            ));
                        } else if self.strict_paused {
                            let _ = reply
                                .try_send(Err("cannot save an accuracy-stopped game".to_owned()));
                        } else {
                            let result = self
                                .session
                                .as_mut()
                                .ok_or_else(|| "there is no active game session to save".to_owned())
                                .and_then(|session| {
                                    session
                                        .request_prepare_normal_save()
                                        .map_err(|error| error.to_string())
                                });
                            match result {
                                Ok(()) => {
                                    self.pending_normal_save_reply = Some(reply);
                                    if !self.playing {
                                        self.step_budget = self.step_budget.saturating_add(1);
                                    }
                                }
                                Err(message) => {
                                    let _ = reply.try_send(Err(message));
                                }
                            }
                        }
                        true
                    }
                    WorkerCommand::SaveLoadEvent { event, reply } => {
                        let result = if self.strict_paused {
                            Err("cannot complete menu operation while accuracy-paused".to_owned())
                        } else {
                            self.session
                                .as_mut()
                                .ok_or_else(|| "no active menu session".to_owned())
                                .and_then(|session| {
                                    session
                                        .queue_save_load_event(event)
                                        .map_err(|error| error.to_string())
                                })
                        };
                        let _ = reply.try_send(result);
                        true
                    }
                    WorkerCommand::CompleteSettings {
                        epoch,
                        request,
                        outcome,
                        vibration,
                        battle_camera_homing,
                        reply,
                    } => {
                        let result = self.complete_settings(
                            epoch,
                            request,
                            outcome,
                            vibration,
                            battle_camera_homing,
                        );
                        let _ = reply.try_send(result);
                        true
                    }
                    WorkerCommand::RetainTitleSound { reply } => {
                        let result = self.retain_title_sound();
                        let transferred = result.is_ok();
                        let _ = reply.try_send(result.map_err(|error| error.to_string()));
                        !transferred
                    }
                    WorkerCommand::SettingsMusic { epoch, reply } => {
                        let _ = reply.try_send(self.settings_music(epoch));
                        true
                    }
                    WorkerCommand::EncodeNativeSave { request, reply } => {
                        if self.pending_native_save_reply.is_some() {
                            let _ = reply.try_send(Err(
                                "a native save request is already pending".to_owned()
                            ));
                        } else if self.strict_paused {
                            let _ = reply
                                .try_send(Err("cannot save an accuracy-stopped game".to_owned()));
                        } else {
                            let result = self
                                .session
                                .as_mut()
                                .ok_or_else(|| "there is no active game session to save".to_owned())
                                .and_then(|session| {
                                    session
                                        .request_native_save(request)
                                        .map_err(|error| error.to_string())
                                });
                            match result {
                                Ok(()) => {
                                    self.pending_native_save_reply = Some(reply);
                                    if !self.playing {
                                        self.step_budget = self.step_budget.saturating_add(1);
                                    }
                                }
                                Err(message) => {
                                    let _ = reply.try_send(Err(message));
                                }
                            }
                        }
                        true
                    }
                    WorkerCommand::CaptureLycoState { reply } => {
                        self.capture_lycostate(reply);
                        true
                    }
                    WorkerCommand::RefreshPicture { epoch, reply } => {
                        let _ = reply.try_send(self.refresh_picture(epoch));
                        true
                    }
                    WorkerCommand::TransitionPicture {
                        epoch,
                        tick,
                        result,
                    } => {
                        self.finish_transition_picture(epoch, tick, result);
                        true
                    }
                };
                if !keep_running {
                    self.release();
                    return;
                }
            }
            // The audio service can discover an unsupported sequence only
            // when its loaded bank reaches the synthesis consumer. It has
            // paused the endpoint before publishing this typed status.
            if let Some(error) = self.bgm.as_ref().and_then(NativeBgm::take_error) {
                self.apply_bgm_source_fault(error);
            }
            if let Err(error) = self.update_bgm_host_activity() {
                self.apply_bgm_source_fault(error);
            }
            self.rebind_bgm_delivery();
            if !self.strict_paused
                && let Some(fault) = self
                    .audio
                    .seek
                    .as_ref()
                    .and_then(|audio| audio.unsupported())
            {
                self.apply_audio_accuracy_fault(fault);
            }
            self.poll_native_title_preparation();
            let now = Instant::now();
            if self.resync {
                self.resync = false;
                last = now;
            }
            let delta = now.saturating_duration_since(last);
            last = now;
            self.expire_first_picture(now);
            self.expire_capture_hold(now);
            self.expire_transition_picture(now);
            self.refresh_motor_publication();
            if self.settings_pending() {
                // A settings child is a host modal hold. Keep transport pause
                // ownership and accrue no playback debt, even during Step.
                self.resync = true;
                std::thread::sleep(Duration::from_millis(4));
                continue;
            }
            if self.awaiting_preparation.is_some()
                || self.preparing_native_title
                || self.awaiting_first_picture.is_some()
                || self.awaiting_capture.is_some()
                || self.awaiting_transition_picture.is_some()
            {
                // No active-time debt, Run, publication, or RNG draw can depend
                // on the order or wall time in which asset jobs finish.
                std::thread::sleep(Duration::from_millis(4));
                continue;
            }
            if self
                .bgm
                .as_ref()
                .is_some_and(|bgm| bgm.bridge.is_reconstructing())
            {
                self.playing = false;
                self.step_budget = 0;
                std::thread::sleep(Duration::from_millis(4));
                continue;
            }
            if (self.playing || self.step_budget > 0)
                && !self.strict_paused
                && let Err(error) = self.resume_bgm_host()
            {
                self.apply_bgm_source_fault(error);
                continue;
            }
            // Runs still owed to the unpaced span, read once per iteration so
            // the two decisions below cannot disagree about the mode.
            let unpaced = self.fast_forward_remaining();
            if !self.playing || self.session.is_none() {
                // Paused, stopped or idle: no active time accrues, so no Run
                // becomes due and no catch-up burst follows a resume.
                if self.step_budget == 0 {
                    std::thread::sleep(Duration::from_millis(4));
                    continue;
                }
            } else if unpaced > 0 {
                // The unpaced span: the fixed step is not consulted about when
                // a Run is due, and the clock is rebased to the Runs already
                // executed so the wall time this span takes is charged as
                // neither debt nor active playback time. The paced stretch that
                // follows therefore starts exactly where a paced run would be
                // at the same tick — zero debt, `active_nanos` the deadline of
                // the executed tick — which is what makes the two comparable.
                self.clock.rebase(self.clock.executed());
                self.resync = true;
            } else {
                self.clock.advance(delta);
            }
            let due = if self.step_budget > 0 {
                u64::from(self.step_budget)
            } else if self.playing && unpaced > 0 {
                // Bounded, so a transport command, a preparation completion and
                // the first-picture admission are still applied promptly during
                // a span that may be thousands of Runs long.
                unpaced.min(FAST_FORWARD_BATCH_RUNS)
            } else if self.playing {
                paced_control_due(
                    self.session.as_ref().is_some_and(PlaybackSession::is_field),
                    &mut self.clock,
                )
            } else {
                0
            };
            let due = control_boundary_batch(
                self.session.as_ref().is_some_and(PlaybackSession::is_field),
                due,
            );
            if due == 0 {
                let wait = self
                    .clock
                    .until_next()
                    .min(Duration::from_millis(4))
                    .max(Duration::from_micros(100));
                std::thread::sleep(if self.playing {
                    wait
                } else {
                    Duration::from_millis(4)
                });
                continue;
            }
            if self.playing && self.clock.saturated() {
                self.update(|status| {
                    status.buffering_events = status.buffering_events.saturating_add(1)
                });
                self.set_phase(PlaybackPhase::Buffering {
                    reason: format!(
                        "the simulation is {} ticks behind its fixed step; every due Run still \
                         executes and none is dropped",
                        FixedStepClock::MAX_DEBT_TICKS
                    ),
                });
            }
            for _ in 0..due {
                let before = self.clock.executed();
                let keep_running = self.execute_one();
                if self.clock.executed() > before {
                    self.step_budget = self.step_budget.saturating_sub(1);
                }
                if !keep_running
                    || self.awaiting_first_picture.is_some()
                    || self.awaiting_capture.is_some()
                    || self.awaiting_transition_picture.is_some()
                {
                    break;
                }
            }
            if unpaced > 0 && self.fast_forward_remaining() == 0 {
                let executed = self.clock.executed();
                let runs = self.fast_forward_runs;
                if let Some(capture) = self.window_capture_holds.front().copied() {
                    self.note(format!(
                        "playback.fast_forward: unpaced gap reached tick {executed}; the final {} \
                         Run(s) before required window capture tick {capture} are paced ({runs} \
                         cumulative unpaced Run(s))",
                        capture.saturating_sub(executed)
                    ));
                } else {
                    self.note(format!(
                        "playback.fast_forward: ticks 0..{executed} unpaced ({runs} Run(s) executed \
                         without the fixed-step clock); the fixed step resumes here, at zero debt, and \
                         every remaining Run is paced"
                    ));
                }
            }
        }
    }

    /// Runs still owed to the unpaced span, zero in an ordinary paced run.
    fn fast_forward_target(&self) -> Option<u64> {
        self.window_capture_holds
            .front()
            .copied()
            .zip(self.window_capture_fast_forward_lead)
            .map(|(tick, lead)| tick.saturating_sub(lead))
            .or(self.fast_forward)
    }

    fn fast_forward_remaining(&self) -> u64 {
        self.fast_forward_target()
            .map_or(0, |target| target.saturating_sub(self.clock.executed()))
    }

    /// One engine Run, timed and published. Returns false when the session can
    /// no longer run.
    fn execute_one(&mut self) -> bool {
        let ordered_video = self.session.as_ref().is_some_and(|session| {
            session.is_field() || session.world().global_visual.source_qualified_video()
        }) || self.mailbox.ordered();
        if ordered_video {
            self.mailbox
                .require_ordered(self.epoch.load(Ordering::Acquire));
        }
        if ordered_video
            && !self
                .mailbox
                .has_capacity_in_epoch(self.epoch.load(Ordering::Acquire))
        {
            // Reserve FIFO capacity before Run. No committed native prepared
            // boundary can be superseded to make room for its successor.
            // A slow picture/asset consumer is host work too: let the IOP keep
            // sounding while the bounded queue stops new EE publications.
            if self.playing
                && let Some(audio) = self.audio.seek.as_ref()
            {
                audio.host_work().retain_for_presentation();
            }
            self.mailbox.wait_for_capacity(Duration::from_millis(2));
            return false;
        }
        if self.settings_pending()
            || self.awaiting_preparation.is_some()
            || self.awaiting_first_picture.is_some()
            || self.awaiting_capture.is_some()
            || self.awaiting_transition_picture.is_some()
        {
            return false;
        }
        // Whether *this* Run belongs to the unpaced span, read before it
        // executes: the Run itself is identical either way, and this is only
        // the accounting that lets the report state the mode.
        let unpaced_run = self.fast_forward_remaining() > 0;
        // Host preparation is not a new committed motor result. Mute the
        // selected-device view before a provider can block outside Sync.
        self.mute_motor_publication();
        // Asset preparation may block inside Run. The IOP sources continue;
        // only the EE publication clock is held while no committed Run exists.
        let mut audio_work = self
            .playing
            .then(|| self.audio.seek.as_ref().map(|audio| audio.host_work()))
            .flatten();
        // Source preparation remains a native IOP hold during Play or Step.
        // The engine freezes it for the Run; close the host scope at Run return
        // before its normal publication, capture, or status work can be delayed.
        let native_preparation = self
            .bgm
            .as_ref()
            .map(|bgm| bgm.preparation_hold(!self.strict_paused && !self.bgm_frozen_for_host));
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if let Some(feedback) = self.movie.take_feedback()
            && let Err(error) = session.submit_movie_feedback(feedback)
        {
            eprintln!("movie feedback refused: {error}");
        }
        // Feedback is a possible live branch input. Latch it before deciding
        // whether this Run reuses a recorded sound observation.
        if let Some(owner) = self.audio.retained_title_sound.as_ref() {
            let observation = owner
                .port()
                .and_then(|port| session.observe_retained_title_sound(port.as_ref()));
            if let Err(error) = observation {
                self.apply_bgm_source_fault(error);
                return false;
            }
        }

        let started = Instant::now();
        self.measuring.set(true);
        let diagnostic_start = session.diagnostics_total();
        let previous_battle_sequence = session.world().battle_transition.sequence;
        let run = session.run_once();
        drop(native_preparation);
        if session.take_map_preparation_hold() {
            self.resync = true;
        }
        if started.elapsed() > Duration::from_micros(16_667)
            && let Some(preparation) = &self.preparation
        {
            preparation.hold_speculation(Duration::from_millis(250));
        }
        self.measuring.set(false);
        let (outcome, timings) = match run {
            Ok(pair) => pair,
            Err(error) => {
                self.committed_motor = None;
                self.committed_motor_unpaced = false;
                let parsed_clip_cache = session.parsed_clip_cache_stats();
                let particle_cache = session.particle_cache_stats();
                let session_state = session.state();
                let session_tick = session.tick();
                let boundary_map = session.world().map.displayed;
                let session_seed = session.session_seed().cloned().map(Arc::new);
                let strict = session.world().policy.accuracy
                    == lycoris_engine::accuracy::AccuracyPolicy::Strict;
                self.update(|status| {
                    status.parsed_clip_cache = parsed_clip_cache;
                    status.particle_cache = particle_cache;
                });
                // Preview keeps playing: the failed Run is logged (once per
                // doubling, with an on-screen notice) and the next Run starts
                // on schedule. Waits and cancellations are control flow, and a
                // session that refuses further Runs still stops.
                if !strict
                    && !matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    )
                    && !matches!(session_state, SessionState::Failed | SessionState::Closed)
                {
                    if let Some(reply) = self.pending_normal_save_reply.take() {
                        let _ = reply.try_send(Err(format!("normal save Run failed: {error}")));
                    }
                    if let Some(reply) = self.pending_native_save_reply.take() {
                        let _ = reply.try_send(Err(format!("native save Run failed: {error}")));
                    }
                    let fault = lycoris_engine::accuracy::UnsupportedBehavior::new(
                        "RC03",
                        error.to_string(),
                        session_tick.0,
                    );
                    if let Ok(Some(line)) = self.run_recoveries.encounter(
                        lycoris_engine::accuracy::AccuracyPolicy::Preview,
                        fault,
                        boundary_map,
                        "Run skipped; playback continues",
                    ) {
                        crate::accuracy_log::record(&line);
                    }
                    self.clock.completed();
                    return true;
                }
                let message = if error.kind() == io::ErrorKind::Unsupported && !strict {
                    format!(
                        "mode=preview fatal continuation unavailable: {error}; no safe owner fallback is registered for this interrupted Run"
                    )
                } else {
                    error.to_string()
                };
                if let Some(reply) = self.pending_normal_save_reply.take() {
                    let _ = reply.try_send(Err(format!("normal save Run failed: {message}")));
                }
                if let Some(reply) = self.pending_native_save_reply.take() {
                    let _ = reply.try_send(Err(format!("native save Run failed: {message}")));
                }
                self.playing = false;
                self.step_budget = 0;
                self.resync = true;
                if let Err(barrier_error) = self.freeze_bgm_host() {
                    self.note(format!("failed-Run BGM barrier refused: {barrier_error}"));
                }
                if let Some(audio) = self.audio.seek.as_ref() {
                    audio.pause();
                }
                if error.kind() == io::ErrorKind::Unsupported && strict {
                    if let Err(media_error) = self.movie.halt_for_accuracy() {
                        self.note(format!("accuracy media pause failed: {media_error}"));
                    }
                    // The engine rolled this Run back. Keep the last complete
                    // boundary, its picture, seed and replay transcript alive.
                    self.strict_paused = true;
                    self.update(|status| {
                        status.session_state = Some(session_state);
                        status.publish_boundary(session_tick, boundary_map);
                        status.live_state_tick = session_tick;
                        status.live_state = session_seed.clone();
                        status.session_result = session_seed;
                        status.step_target_runs = None;
                        status.unsupported_pause = Some(message.clone());
                    });
                    self.set_phase(PlaybackPhase::Paused);
                    self.note(format!("accuracy pause: {message}"));
                } else {
                    self.set_phase(PlaybackPhase::Failed {
                        message: message.clone(),
                    });
                    self.note(format!("run failed: {message}"));
                }
                return false;
            }
        };
        self.bgm_frozen_for_host = false;
        self.committed_motor = Some(MotorPublication {
            generation: session.generation(),
            epoch: self.epoch.load(Ordering::Acquire),
            completed_tick: outcome.tick,
            pair: outcome.vibration,
            eligible: false,
        });
        self.committed_motor_unpaced = unpaced_run;
        for diagnostic in session.diagnostics_since(diagnostic_start) {
            if diagnostic.code == "accuracy.preview.fallback" {
                crate::accuracy_log::record(&diagnostic.message);
            }
        }
        if let Some(reply) = self.pending_normal_save_reply.take() {
            let result = session
                .take_normal_save_result()
                .map(|result| result.map_err(|error| error.to_string()))
                .unwrap_or_else(|| {
                    Err("normal save request completed without an admission result".to_owned())
                });
            let _ = reply.try_send(result);
        }
        if let Some(reply) = self.pending_native_save_reply.take() {
            let result = session
                .take_native_save_result()
                .map(|result| result.map_err(|error| error.to_string()))
                .unwrap_or_else(|| {
                    Err("native save request completed without an admission result".to_owned())
                });
            let _ = reply.try_send(result);
        }
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        // The engine's own total, from inside the window. `elapsed` brackets
        // the same call from outside it; the two differ only by the call
        // itself, and the stage rows use the engine's, so a row's parts sum to
        // its whole exactly.
        let stage_row = RunStageRow {
            tick: outcome.tick.0 as i64,
            script_world_ms: timings.stage_ms(EngineStage::ScriptWorld),
            animation_dynamics_ms: timings.stage_ms(EngineStage::AnimationDynamics),
            publication_ms: timings.stage_ms(EngineStage::Publication),
            epilogue_ms: timings.epilogue_ms(),
            total_ms: timings.total_ms(),
        };
        self.runs_measured = self.runs_measured.saturating_add(1);
        self.clock.completed();
        if session.is_field() && crate::metrics::cadence_probe::enabled() {
            // field_run, timestamp_ms, tick, outer_run_ms, remaining_debt_ticks,
            // script_world_ms, animation_dynamics_ms, publication_ms,
            // epilogue_ms, engine_total_ms. All timings were already measured;
            // formatting and trace I/O are confined to an enabled probe.
            crate::metrics::cadence_probe::record(
                "field_run",
                &format!(
                    "{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3}",
                    outcome.tick.0,
                    elapsed,
                    self.clock.debt_ticks(),
                    stage_row.script_world_ms,
                    stage_row.animation_dynamics_ms,
                    stage_row.publication_ms,
                    stage_row.epilogue_ms,
                    stage_row.total_ms,
                ),
            );
        }
        if unpaced_run {
            self.fast_forward_runs = self.fast_forward_runs.saturating_add(1);
        }
        // Publication is offered to the picture worker as a lease. The lease is
        // taken from the session's own bounded history, so the picture worker
        // reads the very bytes the Run published, never a copy that could
        // diverge.
        let mut native_publication_failure = if ordered_video {
            outcome.publication_refused.map(|error| {
                format!(
                    "native prepared boundary {} could not be retained: {}: {error}",
                    outcome.tick.0,
                    error.code()
                )
            })
        } else {
            None
        };
        let lease = if native_publication_failure.is_none() {
            session.latest()
        } else {
            None
        };
        let tick = outcome.tick;
        let boundary_map = session.world().map.displayed;
        let generation = outcome.generation;
        let refusal = outcome.publication_refused;
        let finished = outcome.finished;
        let executed = self.clock.executed();
        let limit_reached = self
            .request
            .ticks
            .is_some_and(|limit| executed.saturating_add(1) >= limit);
        let input_context = session.world().input_context();
        let field_control_probe = (session.is_field() && crate::metrics::cadence_probe::enabled())
            .then(|| {
                (
                    session.world().map.displayed,
                    session.world().session_seed.as_ref().map(|seed| {
                        (
                            seed.state.flags.get(0),
                            seed.state.flags.get(99),
                            seed.state.flags.get(892),
                        )
                    }),
                )
            });
        let battle_transition_sequence = session.world().battle_transition.sequence;
        let music_current = session.world().audio.bgm_playing_bank.is_some();
        let battle_unavailable = session.world().battle_transition.unavailable();
        let preview_field_recovery =
            crate::preview_recovery::PreviewFieldRecovery::battle_boundary(
                session.world(),
                previous_battle_sequence,
            )
            .map(Arc::new);
        let title_flags =
            lycoris_engine::boot::TitleScriptFlags::from_event_flags(&session.interpreter().flags);
        let opaque_fade = session
            .world()
            .fade_colors
            .iter()
            .flatten()
            .any(|corners| corners.iter().all(|colour| colour >> 24 >= 128));
        let newly_opaque_fade = opaque_fade && !self.previous_opaque_fade;
        let beginning_fade_in = self.previous_opaque_fade && !opaque_fade;
        self.previous_opaque_fade = opaque_fade;
        let save_load = session.world().messages.windows.save_load_snapshot();
        let settings_request = session.camp_settings_request();
        let native_save_bgm_state = session.world().native_save_bgm_state();
        let controlled_face = controlled_face_of(session);
        let native_vibration = session
            .world()
            .session_seed
            .as_ref()
            .map(|seed| seed.state.config.vibration_enabled());
        let native_battle_camera_mode = session
            .world()
            .session_seed
            .as_ref()
            .map(|seed| seed.state.config.battle_camera_mode());
        let result_boundary = finished || limit_reached || !self.playing;
        let session_result = result_boundary
            .then(|| session.session_seed().cloned())
            .flatten()
            .map(Arc::new);
        // The live view of the same copy, on its own display cadence. A
        // boundary always republishes it so the last thing shown is the last
        // thing the run produced.
        let live_state = if result_boundary
            || tick.0 == 1
            || tick.0.saturating_sub(self.live_state_tick) >= LIVE_STATE_INTERVAL_TICKS
        {
            self.live_state_tick = tick.0;
            session_result
                .clone()
                .or_else(|| session.session_seed().cloned().map(Arc::new))
        } else {
            None
        };
        let digest = outcome.digest;
        let witness = self.request.witness.filter(|witness| *witness == tick.0);
        let world = session.stats();
        let native_title_reset = session.native_title_reset();
        if native_title_reset.is_none() {
            self.native_title_admission_pending = false;
        }
        let native_title_after_reset_prepared = session.native_title_after_reset_prepared();
        let native_reset_display_masked = session.native_reset_display_masked();
        let title_field_task_readiness = session
            .world()
            .application
            .records
            .iter()
            .any(|row| row.status != 0 && row.number == 2)
            .then(|| session.world().application.task_readiness(2));
        let current_event = session
            .world()
            .event_file
            .and_then(|file| u32::try_from(file).ok())
            .zip(
                session
                    .interpreter()
                    .slots()
                    .iter()
                    .find(|slot| slot.live() && slot.mode() == 1)
                    .map(|slot| slot.script_number),
            );
        let history = session.history().stats();
        let history_entries = session.history().len();
        let history_bytes = session.history().retained_bytes();
        let checkpoints = session.checkpoints().len();
        let checkpoint_bytes = session.checkpoints().retained_bytes();
        let parsed_clip_cache = session.parsed_clip_cache_stats();
        let particle_cache = session.particle_cache_stats();
        let visual_map_ids = session.visual_map_dependencies().to_vec();
        let displayed_map = session.world().map.displayed;
        let state = session.state();

        if self.window_capture_holds.front().copied() == Some(tick.0) {
            report_field_camera(session.world(), tick.0);
            if session.is_field()
                && let Some(directory) = std::env::var_os("LYCORIS_INPUT_CAPTURE_DIR")
            {
                let path =
                    std::path::PathBuf::from(directory).join(format!("inputs-{:06}.json", tick.0));
                let receipt = (|| -> std::io::Result<()> {
                    if let Some(bgm) = &self.bgm {
                        bgm.set_held(false);
                    }
                    let transcript = session.export_replay_transcript_checked()?;
                    if transcript.boundaries.len() > 200_000 {
                        return Err(std::io::Error::other(
                            "input capture boundary budget exceeded",
                        ));
                    }
                    let mut previous = None;
                    let mut inputs = Vec::new();
                    for boundary in &transcript.boundaries {
                        if let Some(pad) = boundary.pad {
                            let held = (pad.connected, pad.held, pad.sticks, pad.pressure);
                            if previous != Some(held) {
                                inputs.push(serde_json::json!({"tick": boundary.tick, "connected": pad.connected,
                                    "held": pad.held, "sticks": pad.sticks, "pressure": pad.pressure}));
                                previous = Some(held);
                            }
                        }
                    }
                    let file = std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&path)?;
                    serde_json::to_writer_pretty(file, &serde_json::json!({"version": 1,
                        "target_tick": transcript.target_tick, "target_digest": transcript.target_digest,
                        "inputs": inputs})).map_err(std::io::Error::other)
                })();
                self.bgm_frozen_for_host = self.bgm.is_some();
                eprintln!(
                    "FIELD_INPUT_CAPTURE tick={} path={} result={receipt:?}",
                    tick.0,
                    path.display()
                );
            }
            let slots = session
                .interpreter()
                .slots()
                .iter()
                .filter(|slot| slot.live())
                .map(|slot| {
                    (
                        slot.index,
                        slot.live(),
                        slot.mode(),
                        slot.script_number,
                        slot.cursor.0,
                        slot.defaults.status,
                        slot.pause_mask,
                        slot.defaults.character,
                        slot.defaults.variant,
                        slot.triggers,
                    )
                })
                .collect::<Vec<_>>();
            eprintln!(
                "FIELD_SCRIPT_CAPTURE tick={} event_file={:?} slots(index,live,mode,script,pc,status,pause,character,variant,triggers)={:?}",
                tick.0,
                session.world().event_file,
                slots
            );
            eprintln!(
                "FIELD_AUDIO_CAPTURE tick={} sync={} pause={:?} voice={:?} requests={:?} message={:?}",
                tick.0,
                outcome.audio.sync,
                outcome.audio.pause,
                outcome.audio.state.voice,
                outcome.audio.requests,
                session.world().talk.snapshot
            );
        }
        let live_page = self
            .overlay
            .is_some()
            .then(|| live_page_at(session, 0, tick))
            .flatten();
        // Picture retention can refuse this Run while latest() still leases
        // an older picture. Audio must come from the Run itself: publishing
        // that old lease repeats its batch and loses the new sound commands.
        let mut audio_refused = None;
        if let Some(order) = outcome.audio.camp_settings_opening_order {
            let caller_copy = outcome
                .audio
                .requests
                .iter()
                .filter(|r| r.order == order)
                .count();
            eprintln!(
                "settings.audio stage=camp-entry tick={} order={order} retained=1 caller_copy={caller_copy} replayed_confirm=0",
                outcome.audio.tick,
            );
        }
        if self.audio.sender.is_some()
            && let BgmDispatch::NativeCommitted(batch) = &outcome.audio.bgm_dispatch
            && let Some(bgm) = &self.bgm
            && let Err(error) = bgm.bridge.flush_prior(batch.service_serial)
        {
            audio_refused = Some(format!("native BGM predecessor fence failed: {error}"));
        }
        if let Some(owner) = &self.audio.retained_title_sound {
            let published = (|| -> io::Result<()> {
                let port = owner.port()?;
                let prepared = session.prepare_retained_title_music(port.as_ref())?;
                owner.publish(
                    &outcome.audio,
                    session.world().map.displayed,
                    prepared,
                    Some(session.world().map.world_clock.current() as u32),
                )
            })();
            if let Err(error) = published {
                audio_refused = Some(error.to_string());
            }
        } else if let Some(sender) = self.audio.sender.as_ref()
            && let Err(error) =
                sender.publish_with_map(&outcome.audio, session.world().map.displayed)
        {
            audio_refused = Some(error.to_string());
        }
        if let Some(bgm) = &self.bgm {
            bgm.finish_publication();
        }
        if let Some(message) = audio_refused {
            if self.audio.retained_title_sound.is_some() {
                self.apply_bgm_source_fault(io::Error::other(message));
                return false;
            }
            self.note(format!("audio publication refused: {message}"));
        }
        if finished
            && native_title_reset.is_some()
            && let Some(audio) = self.audio.seek.as_ref()
        {
            // Logos and source warming execute no engine Runs. Retain this
            // logical audio cut rather than draining its lane past the reset.
            audio.pause();
        }
        if finished
            && native_title_reset.is_none()
            && self.finish_audio_on_completion
            && let Some(sender) = self.audio.sender.as_ref()
        {
            sender.close();
        }
        let peak = self.clock.peak_debt_ticks();
        // The capture hold. Arming it here — after the Run that produced the
        // tick published, before any further Run — is what makes the tick the
        // newest published one for as long as the host needs to paint it, so
        // "the newest eligible picture" and "the picture that was asked for"
        // are the same picture. It stops time; it does not touch the Run.
        let mut armed = false;
        let mut transition_picture = newly_opaque_fade.then_some(TransitionPicture::OpaqueFade);
        // The first visible picture can introduce actor packages absent from
        // the preceding black map picture. Settle and paint it before the
        // remaining authored fade Runs, otherwise loading can consume all of
        // the fade while the surface still displays black.
        if beginning_fade_in {
            transition_picture = Some(TransitionPicture::FadeIn);
        }
        if displayed_map != self.displayed_map {
            self.displayed_map = displayed_map;
            if let Some(map) = displayed_map {
                transition_picture = Some(TransitionPicture::DisplayedMap(map));
            }
        }
        // Field/native playback retains every boundary in bounded FIFOs. Its
        // picture worker settles each boundary's assets before publishing it,
        // and a full mailbox stops Run before it can overwrite a predecessor.
        // Waiting for surface paint as well drains that pipeline at every fade
        // endpoint, queuing fixed-EE audio and delaying the following pictures.
        // Let those ordinary transitions use the existing ordered pipeline.
        //
        // A movie takes ownership of the surface, so it still needs an actual
        // painted endpoint before its Play request is exposed. The Play can
        // arrive after the Run that first became opaque; retain this black
        // boundary too, which also drains every earlier native fade picture.
        let movie_play = outcome.movie.requests.iter().any(|request| {
            matches!(
                request.kind,
                lycoris_engine::movie::MovieRequestKind::Play(_)
            )
        });
        if ordered_video {
            transition_picture = if movie_play {
                transition_picture.or(opaque_fade.then_some(TransitionPicture::OpaqueFade))
            } else {
                None
            };
        }
        // The superseding viewer path still needs the exact-picture hold to
        // retain its fade endpoints while preparing the next map.
        if self.first_picture_policy == FirstPicturePolicy::WaitForPresenter
            && let Some(boundary) = transition_picture
        {
            let epoch = self.epoch.load(Ordering::Acquire);
            self.awaiting_transition_picture = Some((epoch, tick, boundary));
            self.transition_picture_started = Some(Instant::now());
            if let Some(work) = audio_work.as_mut() {
                work.retain_for_presentation();
            }
            self.clock.rebase(executed);
            self.resync = true;
            armed = true;
            crate::picture_worker::admission_trace::record(
                "simulation",
                &format!("epoch {epoch} tick {} holds for {boundary:?}", tick.0),
            );
        }
        let window_capture_due = self.window_capture_holds.front().copied() == Some(tick.0);
        if (self.capture_hold == Some(tick.0) || window_capture_due)
            && self.awaiting_capture.is_none()
        {
            self.awaiting_capture = Some((self.epoch.load(Ordering::Acquire), tick));
            self.capture_hold_started = Some(Instant::now());
            self.clock.rebase(executed);
            self.resync = true;
            armed = true;
        }
        if self.first_picture_armed {
            self.first_picture_armed = false;
            self.awaiting_first_picture = Some((self.epoch.load(Ordering::Acquire), tick));
            self.first_picture_started = Some(Instant::now());
            // The startup reserve remains host preparation until its first
            // picture is painted. It creates no outstanding simulation work.
            self.clock.rebase(executed);
            self.resync = true;
            armed = true;
        }
        // **Both holds are published before the lease is offered.** The picture
        // worker decides whether a tick is held the moment it takes that lease
        // (`picture_worker::Picture::settle_held_picture`), and a hold written
        // into the shared status after the offer would be read too late: the
        // held tick's one and only picture would be prepared as if it were an
        // ordinary one. Arming touches no Run — it stops host time — so this
        // costs one extra status write on the Run that arms a hold, and
        // nothing at all on every other Run. The full status update below
        // rewrites the same two fields with the same values.
        if armed {
            let capture_hold_pending = self.awaiting_capture.map(|(_, tick)| tick);
            let first_picture_pending = self.awaiting_first_picture.map(|(_, tick)| tick);
            let transition_picture_pending = self
                .awaiting_transition_picture
                .map(|(_, tick, map)| (tick, map));
            self.update(|status| {
                status.capture_hold_pending = capture_hold_pending;
                status.first_picture_pending = first_picture_pending;
                status.transition_picture_pending = transition_picture_pending;
            });
        }
        // Publish admitted map ids before offering the lease that may first
        // display one of them. The picture thread can take the lease as soon as
        // the mailbox offer returns, independently of the fuller status update below.
        self.update(|status| status.visual_map_ids.clone_from(&visual_map_ids));
        let mut superseded = 0u64;
        if let Some(lease) = lease {
            match self
                .mailbox
                .offer(lease, self.epoch.load(Ordering::Acquire))
            {
                Ok(()) => {}
                Err(error) if ordered_video => {
                    native_publication_failure = Some(format!(
                        "native prepared boundary {} lost FIFO admission: {error:?}",
                        tick.0
                    ));
                }
                Err(MailboxRefusal::Superseded { .. }) => superseded = 1,
                Err(_) => {}
            }
        }
        let debt = self.clock.debt_ticks();
        let active = self.clock.active_nanos();
        let epoch = self.epoch.load(Ordering::Acquire);
        if let (Some(channel), Some(mut page)) = (self.overlay.as_ref(), live_page) {
            page.epoch = epoch;
            channel.publish(page);
        }
        let calibration = self.calibration();
        let fast_forward_runs = self.fast_forward_runs;
        let fast_forward_until = self.fast_forward_target().unwrap_or(0);
        let capture_hold_pending = self.awaiting_capture.map(|(_, tick)| tick);
        let first_picture_pending = self.awaiting_first_picture.map(|(_, tick)| tick);
        let transition_picture_pending = self
            .awaiting_transition_picture
            .map(|(_, tick, map)| (tick, map));
        let mut control_changed = false;
        self.update(|status| {
            status.fast_forward_runs = fast_forward_runs;
            status.fast_forward_until = fast_forward_until;
            status.capture_hold_pending = capture_hold_pending;
            status.first_picture_pending = first_picture_pending;
            status.transition_picture_pending = transition_picture_pending;
            status.publish_boundary(tick, boundary_map);
            status.generation = generation;
            status.epoch = epoch;
            status.runs_executed = executed;
            status.debt_ticks = debt;
            status.peak_debt_ticks = peak;
            status.active_nanos = active;
            status.session_state = Some(state);
            status.title_flags = title_flags;
            status.save_load = save_load;
            status.settings_request = settings_request;
            status.native_save_bgm_state = native_save_bgm_state;
            status.native_vibration = native_vibration;
            status.controlled_face = controlled_face;
            status.native_battle_camera_mode = native_battle_camera_mode;
            status.title_field_task_readiness = title_field_task_readiness;
            status.native_title_reset = native_title_reset;
            status.native_title_after_reset_prepared = native_title_after_reset_prepared;
            status.native_reset_display_masked = native_reset_display_masked;
            control_changed = status.input_context != input_context;
            status.input_context = input_context;
            status.battle_transition_sequence = battle_transition_sequence;
            status.music_current = music_current;
            status.battle_unavailable = battle_unavailable;
            if preview_field_recovery.is_some() {
                status.preview_field_recovery = preview_field_recovery;
            }
            if session_result.is_some() {
                status.session_result = session_result;
            }
            if live_state.is_some() {
                status.live_state = live_state;
                status.live_state_tick = tick;
            }
            status.world = world;
            if current_event.is_some() || native_reset_display_masked {
                status.current_event = current_event;
            }
            status.history = history;
            status.history_entries = history_entries;
            status.history_bytes = history_bytes;
            status.checkpoints = checkpoints;
            status.checkpoint_bytes = checkpoint_bytes;
            status.parsed_clip_cache = parsed_clip_cache;
            status.particle_cache = particle_cache;
            status.visual_map_ids = visual_map_ids;
            if let Some(witness) = witness {
                status.witness_digest = Some((witness, digest.clone()));
            }
            status.last_digest = digest;
            status.finished = finished;
            status.superseded_snapshots = status.superseded_snapshots.saturating_add(superseded);
            status.run_samples.record(elapsed);
            status.debt_samples.record(debt);
            if status.run_rows.len() < MAX_RUN_ROWS {
                status.run_rows.push((tick.0 as i64, Some(elapsed)));
            }
            if status.stage_rows.len() < MAX_RUN_ROWS {
                status.stage_rows.push(stage_row);
            }
            status.calibration = calibration;
            if let Some(error) = refusal {
                status.publication_refusals = status.publication_refusals.saturating_add(1);
                status.last_refusal = Some(format!("{}: {error}", error.code()));
            }
            if !matches!(status.phase, PlaybackPhase::Failed { .. }) {
                status.phase = if finished {
                    PlaybackPhase::Completed
                } else {
                    PlaybackPhase::Playing
                };
            }
        });
        // A movie request can share its Run with the opaque fade endpoint.
        // Publish its paint hold first: the host must paint that event picture
        // before consuming this request and giving the surface to the movie.
        for request in outcome.movie.requests.iter().copied() {
            if let Err(message) = self.movie.publish(request) {
                eprintln!("{message}");
            }
        }
        // Emit only control transitions, after releasing the shared status
        // lock. This measures source input readiness without capturing every
        // frame or putting diagnostic I/O inside a simulation critical section.
        if control_changed && let Some((map, gates)) = field_control_probe {
            crate::metrics::cadence_probe::record(
                "field_control",
                &format!("{},{input_context:?},{map:?},{gates:?}", tick.0,),
            );
        }
        if let Some(message) = native_publication_failure {
            // A missing CPU boundary cannot be repaired by collecting a later
            // picture: its old-bank Swap and retained Draw would be skipped.
            self.playing = false;
            self.step_budget = 0;
            self.resync = true;
            if let Some(audio) = self.audio.seek.as_ref() {
                audio.pause();
            }
            if let Err(error) = self.freeze_bgm_host() {
                self.note(format!(
                    "native publication failure BGM barrier refused: {error}"
                ));
            }
            self.set_phase(PlaybackPhase::Failed {
                message: message.clone(),
            });
            self.note(message);
            return false;
        }
        if settings_request.is_some() {
            self.step_budget = 0;
            self.resync = true;
            // The IOP keeps sounding into Camp's settings music hold; BGM is
            // held below. Pausing the device here clipped the confirm cue
            // (hitch) and starved ordinary publication while held BGM batches
            // filled the bounded reorder stage until delivery overflowed.
            // Retain this Run's host scope (as a transition picture does): a
            // plain hold would be cleared when the scope drops at Run return.
            if let Some(work) = audio_work.as_mut() {
                work.retain_for_presentation();
            }
            if let Some(bgm) = &self.bgm {
                bgm.set_held(true);
            }
            return false;
        }
        if self.awaiting_capture.is_some() || self.awaiting_first_picture.is_some() {
            if let Err(error) = self.freeze_bgm_host() {
                self.apply_bgm_source_fault(error);
                return false;
            }
        } else if let Some(bgm) = &self.bgm {
            bgm.set_held(self.awaiting_transition_picture.is_some());
        }
        if self.freeze_for_capture.load(Ordering::Acquire) {
            self.playing = false;
            self.step_budget = 0;
            if let Some(audio) = self.audio.seek.as_ref() {
                audio.pause();
            }
            self.resync = true;
            self.set_phase(PlaybackPhase::Paused);
            if let Err(error) = self.freeze_bgm_host() {
                self.apply_bgm_source_fault(error);
            }
            return false;
        }
        if finished {
            self.playing = false;
            if let Err(error) = self.freeze_bgm_host() {
                self.apply_bgm_source_fault(error);
            }
            return false;
        }
        if let Some(limit) = self.request.ticks
            && executed >= limit
        {
            self.playing = false;
            self.set_phase(PlaybackPhase::Paused);
            if let Err(error) = self.freeze_bgm_host() {
                self.apply_bgm_source_fault(error);
            }
            return false;
        }
        self.refresh_motor_publication();
        true
    }

    /// Apply one transport command. Returns false to exit the thread.
    ///
    /// Commands are applied between Runs, never inside one; the assertion at
    /// the top is what keeps that a fact rather than an intention.
    fn apply(&mut self, command: TransportCommand) -> bool {
        self.outside_the_run_window();
        if self.strict_paused
            && !matches!(
                command,
                TransportCommand::Stop
                    | TransportCommand::Restart
                    | TransportCommand::Shutdown
                    | TransportCommand::Pause
                    | TransportCommand::CancelSeek
            )
        {
            if let TransportCommand::Step(count) = command {
                self.update(|status| {
                    status.step_runs_pending =
                        status.step_runs_pending.saturating_sub(u64::from(count));
                    status.step_target_runs = None;
                });
            }
            return true;
        }
        if self.settings_pending()
            && let TransportCommand::Step(count) = command
        {
            self.update(|status| {
                status.step_runs_pending =
                    status.step_runs_pending.saturating_sub(u64::from(count));
                status.step_target_runs = None;
            });
            return true;
        }
        match command {
            TransportCommand::FinishAudioOnCompletion => {
                self.finish_audio_on_completion = true;
            }
            TransportCommand::PrepareInitialPicture => {
                self.initial_picture_requested = true;
                if self.session.is_none() {
                    self.start();
                }
                if self.awaiting_preparation.is_none() {
                    self.prepare_initial_picture();
                }
            }
            TransportCommand::PrepareTitleAfterReset => self.prepare_native_reset_title(),
            TransportCommand::StartTitleAfterReset { save_available } => {
                if self.start_native_reset_title(save_available) {
                    return self.apply(TransportCommand::Play);
                }
            }
            TransportCommand::TitleReturn => {
                if let Some(session) = self.session.as_mut()
                    && let Err(error) = session.set_title_return_state()
                {
                    self.set_phase(PlaybackPhase::Failed {
                        message: error.to_string(),
                    });
                }
            }
            TransportCommand::Play => {
                if self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.native_title_reset().is_some())
                    && !self.native_title_admission_pending
                {
                    // Reset1 waits for the genuine title host. An ordinary
                    // resume cannot advance its completed cut without admission.
                    self.playing = false;
                    return true;
                }
                if self.session.is_none() {
                    self.start();
                }
                if self.session.is_some() {
                    if self
                        .bgm
                        .as_ref()
                        .is_some_and(|bgm| bgm.bridge.is_reconstructing())
                    {
                        self.note("native BGM reconstruction is incomplete; seek or replace this runtime before playing".to_owned());
                        return true;
                    }
                    if self.awaiting_preparation.is_none()
                        && self.awaiting_first_picture.is_none()
                        && self.awaiting_capture.is_none()
                        && let Err(error) = self.resume_bgm_host()
                    {
                        self.apply_bgm_source_fault(error);
                        return true;
                    }
                    self.playing = true;
                    self.resync = true;
                    // The audio worker is paused with the transport, so a
                    // paused session's device stops consuming rather than
                    // draining its queue into an underrun.
                    // A transition picture holds the EE, not the device: its
                    // realtime host hold keeps consuming. Leaving the service
                    // paused there while BGM resumed overflowed delivery.
                    self.resume_audio_if_ready();
                    self.set_phase(if self.awaiting_preparation.is_some() {
                        PlaybackPhase::Preparing
                    } else {
                        PlaybackPhase::Playing
                    });
                }
            }
            TransportCommand::Window(input) => {
                if let Some(session) = self.session.as_mut() {
                    session.push_window_input(input);
                }
            }
            TransportCommand::DissolveCaptureReady { epoch, id } => {
                if epoch == self.epoch.load(Ordering::Acquire)
                    && let Some(session) = self.session.as_mut()
                {
                    session.set_dissolve_capture_ready(id);
                }
            }
            TransportCommand::BattleCaptureReady { epoch, id } => {
                if epoch == self.epoch.load(Ordering::Acquire)
                    && let Some(session) = self.session.as_mut()
                {
                    session.set_battle_capture_ready(id);
                }
            }
            TransportCommand::Pad(pad) => {
                if let Some(session) = self.session.as_mut() {
                    session.set_pad_state(pad);
                }
            }
            TransportCommand::Pause => {
                self.playing = false;
                if let Err(error) = self.freeze_bgm_host() {
                    self.apply_bgm_source_fault(error);
                    return true;
                }
                if let Some(reply) = self.pending_normal_save_reply.take() {
                    let _ = reply.try_send(Err(
                        "normal save request cancelled: session paused".to_owned()
                    ));
                    if let Some(session) = self.session.as_mut() {
                        session.cancel_prepare_normal_save();
                        session.cancel_native_save();
                    }
                }
                if let Some(reply) = self.pending_native_save_reply.take() {
                    let _ = reply.try_send(Err(
                        "native save request cancelled: session paused".to_owned()
                    ));
                    if let Some(session) = self.session.as_mut() {
                        session.cancel_prepare_normal_save();
                        session.cancel_native_save();
                    }
                }
                if let Some(seek) = self.audio.seek.as_ref() {
                    if self.settings_pending() {
                        // Camp ConfigLoop: the music hold follows this Pause.
                        seek.hold_for_host();
                    } else {
                        seek.pause();
                    }
                }
                self.capture_session_result();
                self.set_phase(PlaybackPhase::Paused);
            }
            TransportCommand::Stop => {
                self.playing = false;
                if let Some(seek) = self.audio.seek.as_ref() {
                    seek.pause();
                }
                self.capture_session_result();
                self.release();
                self.set_phase(PlaybackPhase::Stopped);
            }
            TransportCommand::Restart => {
                // This worker only has a control handle. The owning runtime
                // must be replaced to create a service after an audio gap.
                if self.refuse_dead_audio_restart() {
                    return true;
                }
                self.playing = false;
                if let Some(seek) = self.audio.seek.as_ref() {
                    seek.pause();
                }
                self.release();
                self.start();
                if self.session.is_some() {
                    self.playing = true;
                    self.resync = true;
                    self.set_phase(PlaybackPhase::Preparing);
                }
            }
            TransportCommand::Step(count) => {
                if self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.native_title_reset().is_some())
                    && !self.native_title_admission_pending
                {
                    self.update(|status| {
                        status.step_runs_pending =
                            status.step_runs_pending.saturating_sub(u64::from(count));
                        status.step_target_runs = None;
                    });
                    return true;
                }
                if self.session.is_none() {
                    self.start();
                }
                if self
                    .bgm
                    .as_ref()
                    .is_some_and(|bgm| bgm.bridge.is_reconstructing())
                {
                    self.update(|status| {
                        status.step_runs_pending =
                            status.step_runs_pending.saturating_sub(u64::from(count));
                        status.step_target_runs = None;
                    });
                    self.note("native BGM reconstruction is incomplete; seek or replace this runtime before stepping".to_owned());
                    return true;
                }
                self.playing = false;
                self.step_budget = self.step_budget.saturating_add(count);
                let step_budget = self.step_budget;
                self.update(|status| acknowledge_step_application(status, step_budget, count));
                self.set_phase(if self.awaiting_preparation.is_some() {
                    PlaybackPhase::Preparing
                } else {
                    PlaybackPhase::Paused
                });
            }
            TransportCommand::Seek(target) => self.seek(target),
            TransportCommand::CancelSeek => {
                self.deferred_seek = None;
                self.cancel_seek.store(true, Ordering::Release);
            }
            TransportCommand::Shutdown => {
                self.retire_motor_commit();
                return false;
            }
        }
        self.refresh_motor_publication();
        true
    }

    fn audio_restart_fault(&self) -> Option<lycoris_audio::timeline::UnsupportedAudioEffect> {
        self.audio_lifecycle_fault.clone().or_else(|| {
            self.audio
                .seek
                .as_ref()
                .and_then(|audio| audio.unsupported())
        })
    }

    fn refuse_dead_audio_restart(&mut self) -> bool {
        let Some(fault) = self.audio_restart_fault() else {
            return false;
        };
        let message = format!(
            "audio service stopped at block {} on {}: a fresh playback runtime is required to restart",
            fault.tick, fault.finding
        );
        self.playing = false;
        self.step_budget = 0;
        self.note(message.clone());
        if self.session.is_some() {
            // Keep the stopped World and transcript inspectable. In
            // particular, do not construct a new engine session which would
            // immediately encounter the old service's sticky fault.
            self.strict_paused = true;
            self.update(|status| {
                status.unsupported_pause.get_or_insert(message);
            });
            self.set_phase(PlaybackPhase::Paused);
        } else {
            self.set_phase(PlaybackPhase::Failed { message });
        }
        true
    }

    fn start(&mut self) {
        self.retire_motor_commit();
        self.first_picture_timeout = FIRST_PICTURE_TIMEOUT;
        if self.refuse_dead_audio_restart() {
            return;
        }
        self.movie.reset_accuracy_stop();
        self.strict_paused = false;
        self.live_state_tick = 0;
        self.update(|status| {
            status.playback_policy = None;
            status.unsupported_pause = None;
            status.native_vibration = None;
            status.controlled_face = None;
            status.native_battle_camera_mode = None;
            status.session_result = None;
            status.live_state = None;
            status.clear_boundary_map();
            status.title_flags = Default::default();
            status.save_load = None;
            status.settings_request = None;
            status.native_save_bgm_state = u16::MAX;
            status.title_field_task_readiness = None;
            status.native_title_reset = None;
            status.native_title_after_reset_prepared = false;
            status.native_reset_display_masked = false;
            status.input_context = Default::default();
            status.music_current = false;
            status.battle_transition_sequence = 0;
            status.battle_unavailable = false;
            status.preview_field_recovery = None;
            status.live_state_tick = Tick(0);
        });
        self.set_phase(PlaybackPhase::Preparing);
        let epoch = match mint_epoch_from(&HOST_EPOCH, self.epoch.load(Ordering::Acquire)) {
            Ok(epoch) => epoch,
            Err(message) => {
                self.set_phase(PlaybackPhase::Failed { message });
                return;
            }
        };
        self.epoch.store(epoch, Ordering::Release);
        self.update(|status| status.epoch = epoch);
        match crate::playback::start_session_with_preparation(
            &self.request,
            || self.cancel_seek.load(Ordering::Acquire),
            self.preparation.clone(),
        ) {
            Ok((mut session, facts)) => {
                // Nothing the worker publishes reads the per-command trace, whose
                // default ceiling is a million rows (~130 MB once a long session
                // fills it, copied again by every seek). Research harnesses
                // that inspect it start their own sessions and keep the default.
                session.set_command_trace_limit(WORKER_COMMAND_TRACE_ENTRIES);
                // Select a validated saved native reference BEFORE transcript
                // admission/replay. Ordinary source startup remains host mode.
                if let Err(error) = self.restore_visual_mode.configure(&mut session) {
                    self.set_phase(PlaybackPhase::Failed {
                        message: format!("saved visual mode could not start: {error}"),
                    });
                    self.restore_transcript = None;
                    return;
                }
                let bgm = match session
                    .bgm_service_port()
                    .map(|port| {
                        NativeBgm::attach(port, self.audio.sender.clone(), self.audio.seek.clone())
                    })
                    .transpose()
                {
                    Ok(bgm) => bgm,
                    Err(error) => {
                        self.set_phase(PlaybackPhase::Failed {
                            message: format!("native BGM host driver could not start: {error}"),
                        });
                        return;
                    }
                };
                let native_reconstruction = bgm.is_some() && self.restore_transcript.is_some();
                if let (Some(bgm), Some(transcript)) = (&bgm, &self.restore_transcript) {
                    // Target-zero installation itself replays Held credits.
                    // Arm the physical consumer before the engine validates
                    // any part of this portable source prefix.
                    let result = (|| -> io::Result<()> {
                        session.freeze_bgm_for_host()?;
                        bgm.bridge.begin_reconstruction();
                        session.set_bgm_reconstruction_sink(Some(bgm.bridge.reconstruction_sink()));
                        if let Some(audio) = &self.audio.seek {
                            audio.begin_bgm_reconstruction(
                                transcript.target_tick,
                                session.bgm_attachment(),
                                false,
                            )?;
                        }
                        Ok(())
                    })();
                    if let Err(error) = result {
                        self.set_phase(PlaybackPhase::Failed {
                            message: format!(
                                "native BGM cold reconstruction could not start: {error}"
                            ),
                        });
                        self.restore_transcript = None;
                        return;
                    }
                }
                if let Some(transcript) = self.restore_transcript.as_ref()
                    && let Err(error) = session.install_replay_transcript(transcript.clone())
                {
                    let message = format!("state restore validation failed: {error}");
                    self.note(message.clone());
                    self.set_phase(PlaybackPhase::Failed { message });
                    self.restore_transcript = None;
                    return;
                }
                // The restore loop reads only the target Run's digest.
                session.skip_unread_replay_digests(true);
                self.clock = FixedStepClock::new(session.rate());
                let generation = session.generation();
                let parsed_clip_cache = session.parsed_clip_cache_stats();
                let particle_cache = session.particle_cache_stats();
                let visual_map_ids = session.visual_map_dependencies().to_vec();
                self.displayed_map = session.world().map.displayed;
                let boundary_map = self.displayed_map;
                let playback_policy = Arc::new(session.world().policy.clone());
                let controlled_face = controlled_face_of(&session);
                let native_vibration = session
                    .world()
                    .session_seed
                    .as_ref()
                    .map(|seed| seed.state.config.vibration_enabled());
                let native_battle_camera_mode = session
                    .world()
                    .session_seed
                    .as_ref()
                    .map(|seed| seed.state.config.battle_camera_mode());
                self.session = Some(session);
                self.bgm = bgm;
                self.bgm_frozen_for_host = native_reconstruction;
                self.awaiting_preparation = Some(epoch);
                self.first_picture_armed =
                    self.first_picture_policy == FirstPicturePolicy::WaitForPresenter;
                self.awaiting_first_picture = None;
                self.first_picture_started = None;
                self.mailbox.retire(generation, epoch);
                self.update(|status| {
                    status.preparation = facts;
                    status.visual_map_ids = visual_map_ids;
                    status.parsed_clip_cache = parsed_clip_cache;
                    status.particle_cache = particle_cache;
                    status.playback_policy = Some(playback_policy);
                    status.preparation_pending = true;
                    status.first_picture_pending = None;
                    status.epoch = epoch;
                    status.generation = generation;
                    status.native_vibration = native_vibration;
                    status.controlled_face = controlled_face;
                    status.native_battle_camera_mode = native_battle_camera_mode;
                    status.publish_boundary(Tick(0), boundary_map);
                    status.runs_executed = 0;
                    status.debt_ticks = 0.0;
                    status.peak_debt_ticks = 0.0;
                    status.active_nanos = 0;
                    status.finished = false;
                    status.session_state = Some(SessionState::Running);
                });
                self.set_phase(PlaybackPhase::Preparing);
            }
            Err(error) => {
                self.set_phase(PlaybackPhase::Failed {
                    message: error.to_string(),
                });
            }
        }
    }

    fn finish_preparation(&mut self, epoch: u64, result: Result<(), String>) {
        self.outside_the_run_window();
        if self.awaiting_preparation != Some(epoch) {
            return;
        }
        self.awaiting_preparation = None;
        self.update(|status| status.preparation_pending = false);
        if let Err(message) = result {
            self.playing = false;
            self.release();
            self.note(format!("visual asset preparation failed: {message}"));
            self.set_phase(PlaybackPhase::Failed { message });
            return;
        }
        self.resync = true;
        if self.restore_transcript.is_some() {
            self.restore_lycostate();
            return;
        }
        if self.initial_picture_requested && !self.prepare_initial_picture() {
            return;
        }
        if let Some(target) = self.deferred_seek.take() {
            self.seek(target);
        } else {
            self.set_phase(if self.playing {
                PlaybackPhase::Playing
            } else {
                PlaybackPhase::Paused
            });
        }
        if self.playing
            && self.awaiting_first_picture.is_none()
            && let Some(seek) = self.audio.seek.as_ref()
        {
            seek.resume();
        }
        self.refresh_motor_publication();
    }

    /// GPU admission of the already initialized scene. This is deliberately
    /// separate from transport seeking: no audio seek/resume or host epoch
    /// change occurs, and no native Run executes.
    fn restore_lycostate(&mut self) {
        self.retire_motor_commit();
        let Some(transcript) = self.restore_transcript.take() else {
            return;
        };
        let target = Tick(transcript.target_tick);
        let restored_accuracy_stop = transcript.accuracy_stop.is_some();
        self.playing = false;
        self.step_budget = 0;
        let native_bridge = self.bgm.as_ref().map(|bgm| Arc::clone(&bgm.bridge));
        // start() already armed this attachment before transcript admission,
        // including the target-zero Held prefix. Rewinding here would discard
        // that accepted source head after it passed the production validator.
        let native_attachment = native_bridge.as_ref().map(|_| {
            self.session
                .as_ref()
                .expect("restore session exists")
                .bgm_attachment()
        });
        if restored_accuracy_stop {
            if let Some(audio) = self.audio.seek.as_ref() {
                audio.pause();
            }
            if let Err(error) = self.movie.halt_for_accuracy() {
                self.note(format!("accuracy media pause failed: {error}"));
            }
            self.restore_audio_holds.clear();
        }
        self.set_phase(PlaybackPhase::Seeking {
            target,
            reached: Tick(0),
        });
        let audio_completion = match self.audio.seek.as_ref() {
            Some(audio) if target.0 > 0 && !restored_accuracy_stop => match audio
                .reconstruct_with_holds(
                    target.0.saturating_add(1),
                    std::mem::take(&mut self.restore_audio_holds),
                ) {
                Ok(receiver) => Some(receiver),
                Err(error) => {
                    self.fail_restore(format!("audio reconstruction could not start: {error}"));
                    return;
                }
            },
            _ => None,
        };
        let mut target_outcome = None;
        if target.0 == 0 {
            let result = self
                .session
                .as_mut()
                .ok_or_else(|| io::Error::other("restore session disappeared"))
                .and_then(|session| {
                    if session.lease(Tick(0)).is_none() {
                        session.publish_initial_picture()?;
                    }
                    Ok(())
                });
            if let Err(error) = result {
                self.fail_restore(error.to_string());
                return;
            }
        } else {
            while self
                .session
                .as_ref()
                .is_some_and(|session| session.tick().0 < target.0)
            {
                if self.cancel_seek.load(Ordering::Acquire) {
                    self.fail_restore("state restore was cancelled".to_owned());
                    return;
                }
                let outcome = match self
                    .session
                    .as_mut()
                    .expect("restore session checked above")
                    .replay_transcript_step()
                {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        self.fail_restore(error.to_string());
                        return;
                    }
                };
                let displayed_map = self
                    .session
                    .as_ref()
                    .and_then(|session| session.world().map.displayed);
                if !restored_accuracy_stop
                    && let Some(sender) = self.audio.sender.as_ref()
                    && let Err(error) = if native_bridge.is_some() {
                        sender.publish_reconstruction_after_bgm(&outcome.audio, displayed_map)
                    } else {
                        sender.publish_reconstruction_with_map(&outcome.audio, displayed_map)
                    }
                {
                    self.fail_restore(format!("audio reconstruction failed: {error}"));
                    return;
                }
                if outcome.tick.0 == target.0 {
                    target_outcome = Some(outcome);
                }
                let reached = self.session.as_ref().map_or(Tick(0), PlaybackSession::tick);
                self.update(|status| {
                    status.phase = PlaybackPhase::Seeking { target, reached };
                    status.publish_boundary(reached, displayed_map);
                    status.runs_executed = reached.0;
                });
            }
        }
        if let Some(completion) = audio_completion {
            let started = Instant::now();
            loop {
                if self.cancel_seek.load(Ordering::Acquire) {
                    self.fail_restore("state restore was cancelled".to_owned());
                    return;
                }
                match completion.recv_timeout(Duration::from_millis(100)) {
                    Ok(Ok(())) => break,
                    Ok(Err(error)) => {
                        self.fail_restore(format!("audio reconstruction failed: {error}"));
                        return;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                        if started.elapsed() < Duration::from_secs(60) => {}
                    Err(error) => {
                        self.fail_restore(format!("audio reconstruction did not finish: {error}"));
                        return;
                    }
                }
            }
        }
        if let (Some(bridge), Some(attachment)) = (&native_bridge, native_attachment) {
            if let Err(error) = self.freeze_bgm_host() {
                self.fail_restore(format!(
                    "native BGM restored boundary barrier failed: {error}"
                ));
                return;
            }
            let cut = match bridge.consumer_cut() {
                Ok(cut) => cut,
                Err(error) => {
                    self.fail_restore(format!("native BGM reconstructed cut unavailable: {error}"));
                    return;
                }
            };
            if let Some(audio) = &self.audio.seek
                && let Err(error) = audio.finish_bgm_reconstruction(attachment, cut)
            {
                self.fail_restore(format!(
                    "native BGM canonical reconstruction failed: {error}"
                ));
                return;
            }
            if let Some(session) = &mut self.session {
                session.set_bgm_reconstruction_sink(None);
            }
            bridge.finish_reconstruction();
            self.bgm_frozen_for_host = true;
        }
        let Some(session) = self.session.as_mut() else {
            self.fail_restore("restore session disappeared".to_owned());
            return;
        };
        let Some(lease) = session.lease(target) else {
            self.fail_restore(format!("restored tick {} has no exact picture", target.0));
            return;
        };
        let digest = if native_bridge.is_some() {
            transcript.target_digest.clone()
        } else {
            target_outcome.as_ref().map_or_else(
                || transcript.target_digest.clone(),
                |outcome| outcome.digest.clone(),
            )
        };
        let generation = session.generation();
        let visual_map_ids = session.visual_map_dependencies().to_vec();
        let session_state = session.state();
        let accuracy_pause = session.accuracy_stop().map(ToString::to_string);
        let movie_active = session.movie_state().state_4c;
        let input_context = session.world().input_context();
        let battle_transition_sequence = session.world().battle_transition.sequence;
        let music_current = session.world().audio.bgm_playing_bank.is_some();
        let battle_unavailable = session.world().battle_transition.unavailable();
        let title_flags =
            lycoris_engine::boot::TitleScriptFlags::from_event_flags(&session.interpreter().flags);
        let save_load = session.world().messages.windows.save_load_snapshot();
        let settings_request = session.camp_settings_request();
        let native_save_bgm_state = session.world().native_save_bgm_state();
        let controlled_face = controlled_face_of(session);
        let native_vibration = session
            .world()
            .session_seed
            .as_ref()
            .map(|seed| seed.state.config.vibration_enabled());
        let native_battle_camera_mode = session
            .world()
            .session_seed
            .as_ref()
            .map(|seed| seed.state.config.battle_camera_mode());
        let native_title_reset = session.native_title_reset();
        let native_title_after_reset_prepared = session.native_title_after_reset_prepared();
        let native_reset_display_masked = session.native_reset_display_masked();
        let title_field_task_readiness = session
            .world()
            .application
            .records
            .iter()
            .any(|row| row.status != 0 && row.number == 2)
            .then(|| session.world().application.task_readiness(2));
        let current_event = session
            .world()
            .event_file
            .and_then(|file| u32::try_from(file).ok())
            .zip(
                session
                    .interpreter()
                    .slots()
                    .iter()
                    .find(|slot| slot.live() && slot.mode() == 1)
                    .map(|slot| slot.script_number),
            );
        self.displayed_map = session.world().map.displayed;
        let boundary_map = self.displayed_map;
        self.clock.rebase(target.0);
        self.strict_paused = accuracy_pause.is_some();
        if self.strict_paused {
            if let Some(audio) = self.audio.seek.as_ref() {
                audio.pause();
            }
            if let Err(error) = self.movie.halt_for_accuracy() {
                self.note(format!("accuracy media pause failed: {error}"));
            }
        }
        self.silent_replays = self.silent_replays.saturating_add(target.0);
        let epoch = self.epoch.load(Ordering::Acquire);
        self.first_picture_armed = false;
        self.awaiting_first_picture = (!movie_active).then_some((epoch, target));
        self.first_picture_started = (!movie_active).then(Instant::now);
        self.first_picture_timeout = RESTORED_PICTURE_TIMEOUT;
        self.resync = true;
        self.update(|status| {
            status.phase = PlaybackPhase::Paused;
            status.unsupported_pause = accuracy_pause.clone();
            status.publish_boundary(target, boundary_map);
            status.runs_executed = target.0;
            status.generation = generation;
            status.last_digest = digest.clone();
            status.visual_map_ids = visual_map_ids;
            status.first_picture_pending = (!movie_active).then_some(target);
            status.session_state = Some(session_state);
            status.title_flags = title_flags;
            status.save_load = save_load;
            status.settings_request = settings_request;
            status.native_save_bgm_state = native_save_bgm_state;
            status.native_vibration = native_vibration;
            status.controlled_face = controlled_face;
            status.native_battle_camera_mode = native_battle_camera_mode;
            status.title_field_task_readiness = title_field_task_readiness;
            status.native_title_reset = native_title_reset;
            status.native_title_after_reset_prepared = native_title_after_reset_prepared;
            status.native_reset_display_masked = native_reset_display_masked;
            status.input_context = input_context;
            status.battle_transition_sequence = battle_transition_sequence;
            status.music_current = music_current;
            status.battle_unavailable = battle_unavailable;
            status.current_event = current_event;
            // Seek does not inherit a recovery captured from the old world.
            status.preview_field_recovery = None;
            status.seek_reports.push(SeekOutcome {
                epoch,
                target: target.0,
                from_checkpoint: 0,
                replayed: target.0,
                digest,
                cancelled: false,
            });
        });
        if let (Some(channel), Some(page)) = (
            self.overlay.as_ref(),
            self.session
                .as_ref()
                .and_then(|session| live_page_at(session, epoch, target)),
        ) {
            channel.publish(page);
        }
        if let Err(error) = self.mailbox.offer(lease, epoch) {
            self.fail_restore(format!(
                "restored tick {} picture was refused: {error:?}",
                target.0
            ));
        }
    }

    fn fail_restore(&mut self, message: String) {
        self.playing = false;
        self.restore_transcript = None;
        self.note(format!("state restore failed: {message}"));
        self.set_phase(PlaybackPhase::Failed { message });
    }

    fn prepare_initial_picture(&mut self) -> bool {
        self.mute_motor_publication();
        self.initial_picture_requested = false;
        let epoch = self.epoch.load(Ordering::Acquire);
        let outcome = (|| -> io::Result<_> {
            let session = self
                .session
                .as_mut()
                .ok_or_else(|| io::Error::other("initial picture has no prepared session"))?;
            if session.tick() != Tick(0) {
                return Err(io::Error::other(
                    "initial picture requires an unrun session",
                ));
            }
            // Publish the entry without restoring or reattaching music. Its
            // entry audio queue is preserved for the first real Run.
            session.publish_initial_picture()?;
            session
                .lease(Tick(0))
                .ok_or_else(|| io::Error::other("initial picture publication produced no lease"))
        })();
        match outcome {
            Ok(lease) => {
                self.first_picture_armed = false;
                self.awaiting_first_picture = Some((epoch, Tick(0)));
                self.first_picture_started = Some(Instant::now());
                self.resync = true;
                // Publish the hold before offering the exact picture so the
                // picture worker preserves its one admission packet.
                self.update(|status| status.first_picture_pending = Some(Tick(0)));
                if let Err(error) = self.mailbox.offer(lease, epoch) {
                    self.finish_first_picture(
                        epoch,
                        Tick(0),
                        Err(format!("initial picture refused: {error:?}")),
                    );
                    return false;
                }
                true
            }
            Err(error) => {
                self.playing = false;
                self.step_budget = 0;
                self.note(format!("initial picture publication failed: {error}"));
                self.set_phase(PlaybackPhase::Failed {
                    message: error.to_string(),
                });
                false
            }
        }
    }

    fn release(&mut self) {
        self.retire_motor_commit();
        if let Some(owner) = &self.audio.retained_title_sound
            && let Err(error) = owner.set_driver_activity(false, false)
        {
            self.note(format!("retained sound release failed: {error}"));
        }
        // Join the independent host driver before invalidating its session cut.
        self.bgm.take();
        self.bgm_frozen_for_host = false;
        if let Some(reply) = self.pending_normal_save_reply.take() {
            let _ = reply.try_send(Err(
                "normal save request cancelled: session stopped".to_owned()
            ));
        }
        if let Some(reply) = self.pending_native_save_reply.take() {
            let _ = reply.try_send(Err(
                "native save request cancelled: session stopped".to_owned()
            ));
        }
        self.strict_paused = false;
        self.awaiting_preparation = None;
        self.first_picture_armed = false;
        self.awaiting_first_picture = None;
        self.first_picture_started = None;
        self.awaiting_capture = None;
        self.capture_hold_started = None;
        self.awaiting_transition_picture = None;
        self.transition_picture_started = None;
        self.previous_opaque_fade = false;
        self.displayed_map = None;
        self.deferred_seek = None;
        self.initial_picture_requested = false;
        self.preparing_native_title = false;
        self.native_title_admission_pending = false;
        if let Some(mut session) = self.session.take() {
            session.invalidate();
            session.close();
        }
        let epoch = self.epoch.load(Ordering::Acquire);
        self.mailbox.retire(SessionGeneration(epoch), epoch);
        self.step_budget = 0;
        self.update(|status| {
            status.session_state = None;
            status.native_title_reset = None;
            status.native_title_after_reset_prepared = false;
            status.native_reset_display_masked = false;
            status.clear_boundary_map();
            status.settings_request = None;
            status.native_vibration = None;
            status.controlled_face = None;
            status.native_battle_camera_mode = None;
            // Keep the last session's policy as report evidence until start().
            status.preparation_pending = false;
            status.visual_map_ids.clear();
            status.first_picture_pending = None;
            status.step_target_runs = None;
            status.capture_hold_pending = None;
            status.transition_picture_pending = None;
            status.history_entries = 0;
            status.history_bytes = 0;
            status.checkpoints = 0;
            status.checkpoint_bytes = 0;
            status.parsed_clip_cache = None;
            status.particle_cache = None;
        });
    }

    fn refresh_picture(&mut self, epoch: u64) -> Result<(), String> {
        self.outside_the_run_window();
        if epoch != self.epoch.load(Ordering::Acquire) {
            return Err("picture refresh belongs to an expired runtime".into());
        }
        let session = self
            .session
            .as_mut()
            .ok_or_else(|| "there is no active playback picture to refresh".to_owned())?;
        let tick = session.tick();
        let lease = session
            .lease(tick)
            .ok_or_else(|| format!("tick {} has no retained picture to refresh", tick.0))?;
        if !session.world().global_visual.source_qualified_video() {
            self.mailbox.retire(session.generation(), epoch);
        }
        if let (Some(channel), Some(page)) =
            (self.overlay.as_ref(), live_page_at(session, epoch, tick))
        {
            channel.publish(page);
        }
        self.mailbox
            .offer(lease, epoch)
            .map_err(|error| format!("tick {} picture refresh was refused: {error:?}", tick.0))
    }

    fn capture_lycostate(&mut self, reply: SyncSender<Result<ReplayTranscript, String>>) {
        self.mute_motor_publication();
        self.playing = false;
        self.step_budget = 0;
        self.freeze_for_capture.store(false, Ordering::Release);
        if let Some(bgm) = &self.bgm {
            bgm.set_running(false);
            bgm.set_held(false);
        }
        if let Some(audio) = self.audio.seek.as_ref() {
            audio.pause();
        }
        let result = (|| -> Result<ReplayTranscript, String> {
            if let Some(owner) = &self.audio.retained_title_sound {
                owner
                    .set_driver_activity(false, false)
                    .map_err(|error| error.to_string())?;
                owner.set_paused(true).map_err(|error| error.to_string())?;
            }
            let session = self
                .session
                .as_mut()
                .ok_or_else(|| "there is no active playback session to save".to_owned())?;
            let target = session.tick();
            let boundary_map = session.world().map.displayed;
            if target == Tick(0) && session.lease(target).is_none() {
                // A first-Run accuracy stop has no committed Run snapshot.
                // Publish the unchanged entry boundary for exact capture.
                session
                    .publish_initial_picture()
                    .map_err(|error| error.to_string())?;
            }
            let transcript = session
                .export_replay_transcript_checked()
                .map_err(|error| format!("native BGM save barrier failed: {error}"))?;
            let generation = session.generation();
            let movie_active = session.movie_state().state_4c;
            let lease = session
                .lease(target)
                .ok_or_else(|| format!("saved tick {} has no retained picture", target.0))?;
            // Keep the presentation epoch: movie/dissolve media belongs to it and
            // must remain available while the shell serializes the save. Clear
            // only queued leases, then republish the exact frozen boundary.
            let epoch = self.epoch.load(Ordering::Acquire);
            let native_fifo = session.world().global_visual.source_qualified_video();
            if !native_fifo {
                self.mailbox.retire(generation, epoch);
            }
            self.awaiting_first_picture = (!movie_active).then_some((epoch, target));
            self.first_picture_started = (!movie_active).then(Instant::now);
            self.first_picture_timeout = FIRST_PICTURE_TIMEOUT;
            self.first_picture_armed = false;
            self.resync = true;
            self.update(|status| {
                status.epoch = epoch;
                status.publish_boundary(target, boundary_map);
                status.runs_executed = target.0;
                status.last_digest = transcript.target_digest.clone();
                status.first_picture_pending = (!movie_active).then_some(target);
                status.seek_reports.push(SeekOutcome {
                    epoch,
                    target: target.0,
                    from_checkpoint: target.0,
                    replayed: 0,
                    digest: transcript.target_digest.clone(),
                    cancelled: false,
                });
                status.phase = PlaybackPhase::Paused;
            });
            if let (Some(channel), Some(page)) = (
                self.overlay.as_ref(),
                self.session
                    .as_ref()
                    .and_then(|session| live_page_at(session, epoch, target)),
            ) {
                channel.publish(page);
            }
            if !native_fifo {
                self.mailbox.offer(lease, epoch).map_err(|error| {
                    format!("saved tick {} picture was refused: {error:?}", target.0)
                })?;
            }
            Ok(transcript)
        })();
        if let Err(message) = &result {
            self.note(format!("state capture failed: {message}"));
        }
        let _ = reply.try_send(result);
        self.bgm_frozen_for_host = self.bgm.is_some() || self.audio.retained_title_sound.is_some();
    }

    fn capture_session_result(&self) {
        let result = self
            .session
            .as_ref()
            .and_then(PlaybackSession::session_seed)
            .cloned()
            .map(Arc::new);
        if result.is_some() {
            self.update(|status| status.session_result = result);
        }
    }

    fn seek(&mut self, target: Tick) {
        self.preparing_native_title = false;
        self.native_title_admission_pending = false;
        self.retire_motor_commit();
        self.outside_the_run_window();
        if let Some(reply) = self.pending_normal_save_reply.take() {
            let _ = reply.try_send(Err(
                "normal save request cancelled: session seeked".to_owned()
            ));
        }
        if let Some(reply) = self.pending_native_save_reply.take() {
            let _ = reply.try_send(Err(
                "native save request cancelled: session seeked".to_owned()
            ));
        }
        if let Some(session) = self.session.as_mut() {
            session.cancel_prepare_normal_save();
            session.cancel_native_save();
        }
        if self.session.is_none() {
            return;
        }
        if self.awaiting_preparation.is_some() {
            self.deferred_seek = Some(target);
            return;
        }
        self.awaiting_first_picture = None;
        self.first_picture_started = None;
        self.first_picture_timeout = FIRST_PICTURE_TIMEOUT;
        // A transport discontinuity cancels the old picture hold. If the new
        // destination is the configured capture tick, the exact target lease
        // arms a fresh hold below under the new host epoch.
        self.awaiting_capture = None;
        self.capture_hold_started = None;
        self.awaiting_transition_picture = None;
        self.transition_picture_started = None;
        self.previous_opaque_fade = false;
        self.first_picture_armed =
            self.first_picture_policy == FirstPicturePolicy::WaitForPresenter;
        self.update(|status| {
            status.first_picture_pending = None;
            status.capture_hold_pending = None;
            status.transition_picture_pending = None;
        });
        // A seek replays Runs silently on this thread. None of them is
        // measured, and their presence in the run means the measured windows
        // were not the only work the thread did during the report's span, so
        // `SimulationCalibration` refuses to call the report calibrated.
        self.seeks = self.seeks.saturating_add(1);
        self.cancel_seek.store(false, Ordering::Release);
        let was_playing = self.playing;
        self.playing = false;
        self.step_budget = 0;
        let Some(generation) = self.session.as_ref().map(PlaybackSession::generation) else {
            return;
        };
        let epoch = match mint_epoch_from(&HOST_EPOCH, self.epoch.load(Ordering::Acquire)) {
            Ok(epoch) => epoch,
            Err(message) => {
                self.release();
                self.set_phase(PlaybackPhase::Failed { message });
                return;
            }
        };
        self.epoch.store(epoch, Ordering::Release);
        // Retire the old presentation before replay starts. Cancellation leaves
        // no stale future picture visible from the timeline being abandoned.
        self.mailbox.retire(generation, epoch);
        self.update(|status| {
            status.epoch = epoch;
            status.clear_boundary_map();
        });
        let cancel_flag = Arc::clone(&self.cancel_seek);
        let status = Arc::clone(&self.status);
        if let Ok(mut status) = status.lock() {
            status.phase = PlaybackPhase::Seeking {
                target,
                reached: self.session.as_ref().expect("seek session exists").tick(),
            };
        }
        let progress = move |tick| {
            if let Ok(mut status) = status.lock() {
                status.phase = PlaybackPhase::Seeking {
                    target,
                    reached: Tick(tick),
                };
            }
            cancel_flag.load(Ordering::Acquire)
        };
        let native_bridge = self.bgm.as_ref().map(|bgm| Arc::clone(&bgm.bridge));
        let mut native_audio_generation = None;
        let outcome = (|| -> io::Result<_> {
            if let Some(bridge) = &native_bridge {
                self.freeze_bgm_host()?;
                bridge.begin_reconstruction();
                let attachment = self
                    .session
                    .as_mut()
                    .expect("seek session exists")
                    .reserve_bgm_attachment()?;
                if let Some(audio) = &self.audio.seek {
                    native_audio_generation =
                        Some(audio.begin_bgm_reconstruction(target.0, attachment, true)?);
                }
                let sink = bridge.reconstruction_sink();
                let report = self
                    .session
                    .as_mut()
                    .expect("seek session exists")
                    .seek_with_bgm(target, progress, move |batch| sink(batch))?;
                self.freeze_bgm_host()?;
                if let Some(audio) = &self.audio.seek {
                    let attachment = self
                        .session
                        .as_ref()
                        .expect("seek session exists")
                        .bgm_attachment();
                    audio.finish_bgm_reconstruction(attachment, bridge.consumer_cut()?)?;
                }
                bridge.finish_reconstruction();
                Ok(report)
            } else {
                self.session
                    .as_mut()
                    .expect("seek session exists")
                    .seek(target, progress)
            }
        })();
        match outcome {
            Ok(report) => {
                let reached = report.target;
                self.silent_replays = self.silent_replays.saturating_add(report.replayed);
                self.clock.rebase(reached.0);
                let target_lease = self
                    .session
                    .as_mut()
                    .and_then(|session| session.lease(reached));
                let Some(target_lease) = target_lease else {
                    let message = format!(
                        "seek reached tick {} but published no exact target picture",
                        reached.0
                    );
                    self.release();
                    self.note(message.clone());
                    self.set_phase(PlaybackPhase::Failed { message });
                    return;
                };
                // One event, one new generation, both halves: the adapter
                // flushes everything still queued for the generation the seek
                // left behind, and the service restores its own checkpoint and
                // re-primes the device at the destination sample
                // (`audio-playback-service.md` §3).
                //
                // The token is the **adapter's**, not `report.generation`:
                // `PlaybackSession::seek` reports the generation it was already
                // running under — only `invalidate` moves it — so passing that
                // on is refused by both halves, which is what the first
                // attached run measured before this was corrected.
                let audio_seek = if native_bridge.is_some() {
                    native_audio_generation.map(Some)
                } else {
                    self.audio.seek.as_ref().map(|audio| audio.seek(reached.0))
                };
                match audio_seek {
                    Some(Some(generation)) => self.note(format!(
                        "audio seek to {}, generation {generation}: the adapter flushed what was \
                         queued for the generation left behind and the service re-primed at the \
                         destination",
                        reached.0
                    )),
                    Some(None) => self.note(format!(
                        "the audio service refused a seek to {}: its worker is gone",
                        reached.0
                    )),
                    None => {}
                }
                let held_at = Instant::now();
                if self.first_picture_armed {
                    self.first_picture_armed = false;
                    self.awaiting_first_picture = Some((epoch, reached));
                    self.first_picture_started = Some(held_at);
                }
                if self.capture_hold == Some(reached.0) {
                    self.awaiting_capture = Some((epoch, reached));
                    self.capture_hold_started = Some(held_at);
                }
                let record = SeekOutcome {
                    epoch,
                    target: report.target.0,
                    from_checkpoint: report.from.0,
                    replayed: report.replayed,
                    digest: report.digest.clone(),
                    cancelled: false,
                };
                let visual_map_ids = self.session.as_ref().map_or_else(Vec::new, |session| {
                    session.visual_map_dependencies().to_vec()
                });
                self.update(|status| {
                    status.epoch = epoch;
                    status.tick = reached;
                    status.runs_executed = reached.0;
                    status.last_digest = report.digest.clone();
                    status.first_picture_pending =
                        self.awaiting_first_picture.map(|(_, tick)| tick);
                    status.capture_hold_pending = self.awaiting_capture.map(|(_, tick)| tick);
                    status.visual_map_ids = visual_map_ids;
                    status.seek_reports.push(record);
                });
                if let (Some(channel), Some(page)) = (
                    self.overlay.as_ref(),
                    self.session
                        .as_ref()
                        .and_then(|session| live_page_at(session, epoch, reached)),
                ) {
                    // The target Run already derived this page. Republish only
                    // the host overlay record under the new epoch; its audio
                    // publication is deliberately not resent because
                    // `AudioSeek::seek` above already flushed and re-primed the
                    // service at the logical destination.
                    channel.publish(page);
                }
                if let Err(error) = self.mailbox.offer(target_lease, epoch) {
                    let message = format!(
                        "seek reached tick {} but its exact target picture was refused: {error:?}",
                        reached.0
                    );
                    self.release();
                    self.note(message.clone());
                    self.set_phase(PlaybackPhase::Failed { message });
                    return;
                }
                self.playing = was_playing;
                self.resync = true;
                self.set_phase(if was_playing {
                    PlaybackPhase::Playing
                } else {
                    PlaybackPhase::Paused
                });
            }
            Err(error) => {
                if let Some(bridge) = &native_bridge {
                    bridge.begin_reconstruction();
                    // A cancelled/failed engine seek restores a fresh BGM
                    // attachment. Retire the partial physical prefix at that
                    // actual epoch and keep transport paused until a complete
                    // canonical reconstruction succeeds.
                    if let Some(audio) = self.audio.seek.clone() {
                        audio.pause();
                        if let (Some(session), Ok(cut)) = (&self.session, bridge.consumer_cut()) {
                            let attachment = session.bgm_attachment();
                            // The rollback's epoch is newer than the partial
                            // prefix. Reset it before scoped detachment; an
                            // earlier pre-seek failure may leave the reserved
                            // consumer epoch ahead and is kept paused too.
                            let reset =
                                audio.begin_bgm_reconstruction(cut.ee_tick, attachment, false);
                            if let Err(reset_error) = reset {
                                self.note(format!(
                                    "native BGM failed-seek reset refused: {reset_error}"
                                ));
                            } else if let Err(detach_error) =
                                bridge.detach_reconstruction(attachment, cut)
                            {
                                self.note(format!(
                                    "native BGM failed-seek detach refused: {detach_error}"
                                ));
                            }
                        }
                    }
                }
                let cancelled = error.kind() == std::io::ErrorKind::Interrupted;
                let message = error.to_string();
                let reached = self
                    .session
                    .as_ref()
                    .map(PlaybackSession::tick)
                    .unwrap_or(Tick(self.clock.executed()));
                self.clock.rebase(reached.0);
                self.update(|status| {
                    status.epoch = epoch;
                    status.tick = reached;
                    status.runs_executed = reached.0;
                    status.seek_reports.push(SeekOutcome {
                        epoch,
                        target: target.0,
                        from_checkpoint: 0,
                        replayed: 0,
                        digest: String::new(),
                        cancelled,
                    });
                });
                self.note(format!("seek to {}: {message}", target.0));
                if cancelled {
                    self.set_phase(PlaybackPhase::Paused);
                } else {
                    self.set_phase(PlaybackPhase::Failed { message });
                }
            }
        }
        self.displayed_map = self
            .session
            .as_ref()
            .and_then(|session| session.world().map.displayed);
        let boundary = self
            .session
            .as_ref()
            .map(|session| (session.tick(), session.world().map.displayed));
        let calibration = self.calibration();
        let parsed_clip_cache = self
            .session
            .as_ref()
            .and_then(PlaybackSession::parsed_clip_cache_stats);
        let particle_cache = self
            .session
            .as_ref()
            .and_then(PlaybackSession::particle_cache_stats);
        let visual_map_ids = self.session.as_ref().map_or_else(Vec::new, |session| {
            session.visual_map_dependencies().to_vec()
        });
        let controlled_face = self.session.as_ref().and_then(controlled_face_of);
        let native_vibration = self.session.as_ref().and_then(|session| {
            session
                .world()
                .session_seed
                .as_ref()
                .map(|seed| seed.state.config.vibration_enabled())
        });
        let native_battle_camera_mode = self.session.as_ref().and_then(|session| {
            session
                .world()
                .session_seed
                .as_ref()
                .map(|seed| seed.state.config.battle_camera_mode())
        });
        self.update(|status| {
            if let Some((tick, map)) = boundary {
                status.publish_boundary(tick, map);
            } else {
                status.clear_boundary_map();
            }
            status.calibration = calibration;
            status.parsed_clip_cache = parsed_clip_cache;
            status.particle_cache = particle_cache;
            status.visual_map_ids = visual_map_ids;
            status.native_vibration = native_vibration;
            status.controlled_face = controlled_face;
            status.native_battle_camera_mode = native_battle_camera_mode;
        });
        if !self.playing {
            self.capture_session_result();
        }
        self.publish_native_title_reset_status();
        self.cancel_seek.store(false, Ordering::Release);
    }

    fn apply_accuracy_fault(
        &mut self,
        epoch: u64,
        fault: lycoris_engine::accuracy::UnsupportedBehavior,
    ) {
        if self.strict_paused || self.epoch.load(Ordering::Acquire) != epoch {
            return;
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.world().policy.accuracy == lycoris_engine::accuracy::AccuracyPolicy::Preview {
            if let Ok(Some(message)) = session.record_preview_limitation(fault,
                "picture consumer omitted unsupported output; continue simulation and subsequent picture preparation") {
                crate::accuracy_log::record(&message);
            }
            return;
        }
        session.halt_for_accuracy(fault.clone());
        if session.accuracy_stop().is_none() {
            return;
        }
        if let Err(error) = self.freeze_bgm_host() {
            self.note(format!("accuracy-stop BGM barrier refused: {error}"));
        }
        let message = fault.to_string();
        self.playing = false;
        self.step_budget = 0;
        self.resync = true;
        if let Some(audio) = self.audio.seek.as_ref() {
            audio.pause();
        }
        if let Err(error) = self.movie.halt_for_accuracy() {
            self.note(format!("accuracy media pause failed: {error}"));
        }
        self.strict_paused = true;
        self.update(|status| {
            status.unsupported_pause = Some(message.clone());
            status.step_target_runs = None;
        });
        self.set_phase(PlaybackPhase::Paused);
        self.note(format!("accuracy pause: {message}"));
    }

    fn apply_audio_accuracy_fault(
        &mut self,
        fault: lycoris_audio::timeline::UnsupportedAudioEffect,
    ) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let stop = lycoris_engine::accuracy::UnsupportedBehavior::new(
            fault.finding,
            format!("audio block tick {}: {}", fault.tick, fault.detail),
            session.tick().0,
        );
        if session.world().policy.accuracy == lycoris_engine::accuracy::AccuracyPolicy::Preview {
            if let Ok(Some(message)) = session.record_preview_limitation(stop,
                "detach the failed audio service and continue testing without its audio until a new playback runtime; no accurate sound output claimed") {
                crate::accuracy_log::record(&message);
            }
            // UnsupportedAudioEffect is sticky only after the service has
            // stopped. Do not publish into its dead queue or leave simulation
            // waiting for its clock. This is an explicit Preview omission.
            self.audio = AudioAttachment::default();
            self.resync = true;
            return;
        }
        session.halt_for_accuracy(stop.clone());
        if let Err(error) = self.freeze_bgm_host() {
            self.note(format!("audio accuracy-stop BGM barrier refused: {error}"));
        }
        self.audio_lifecycle_fault = Some(fault);
        let message = stop.to_string();
        self.playing = false;
        self.step_budget = 0;
        self.resync = true;
        if let Some(audio) = self.audio.seek.as_ref() {
            audio.pause();
        }
        if let Err(error) = self.movie.halt_for_accuracy() {
            self.note(format!("accuracy media pause failed: {error}"));
        }
        self.strict_paused = true;
        if let Some(reply) = self.pending_normal_save_reply.take() {
            let _ = reply.try_send(Err(format!(
                "normal save cancelled by accuracy pause: {message}"
            )));
        }
        if let Some(reply) = self.pending_native_save_reply.take() {
            let _ = reply.try_send(Err(format!(
                "native save cancelled by accuracy pause: {message}"
            )));
        }
        if let Some(session) = self.session.as_mut() {
            session.cancel_prepare_normal_save();
            session.cancel_native_save();
        }
        self.update(|status| {
            status.unsupported_pause = Some(message.clone());
            status.step_target_runs = None;
        });
        self.set_phase(PlaybackPhase::Paused);
        self.note(format!("accuracy pause: {message}"));
    }

    fn finish_first_picture(&mut self, epoch: u64, tick: Tick, result: Result<(), String>) {
        self.outside_the_run_window();
        if self.awaiting_first_picture != Some((epoch, tick)) {
            return;
        }
        self.awaiting_first_picture = None;
        self.first_picture_started = None;
        self.first_picture_timeout = FIRST_PICTURE_TIMEOUT;
        self.update(|status| status.first_picture_pending = None);
        self.resync = true;
        if let Err(message) = result {
            self.playing = false;
            self.release();
            self.note(format!("first picture preparation failed: {message}"));
            self.set_phase(PlaybackPhase::Failed { message });
        }
        self.refresh_motor_publication();
    }

    fn fail_native_picture(&mut self, epoch: u64, tick: Tick, message: String) {
        self.outside_the_run_window();
        if epoch != self.epoch.load(Ordering::Acquire)
            || self.session.as_ref().is_none_or(|session| {
                !session.world().global_visual.source_qualified_video() || tick > session.tick()
            })
            || self.strict_paused
        {
            return;
        }
        // Retain the CPU session and completed video/list owners. An invalid
        // S cannot be repaired by Play, Step, Seek or a later prepared list.
        self.playing = false;
        self.step_budget = 0;
        self.strict_paused = true;
        self.resync = true;
        if let Some(audio) = self.audio.seek.as_ref() {
            audio.pause();
        }
        if let Err(error) = self.freeze_bgm_host() {
            self.note(format!(
                "native picture failure BGM barrier refused: {error}"
            ));
        }
        if let Err(error) = self.movie.halt_for_accuracy() {
            self.note(format!(
                "native picture failure movie pause refused: {error}"
            ));
        }
        self.awaiting_preparation = None;
        self.awaiting_first_picture = None;
        self.first_picture_started = None;
        self.first_picture_armed = false;
        self.awaiting_capture = None;
        self.capture_hold_started = None;
        self.awaiting_transition_picture = None;
        self.transition_picture_started = None;
        if let Some(reply) = self.pending_normal_save_reply.take() {
            let _ = reply.try_send(Err(message.clone()));
        }
        if let Some(reply) = self.pending_native_save_reply.take() {
            let _ = reply.try_send(Err(message.clone()));
        }
        if let Some(session) = self.session.as_mut() {
            session.cancel_prepare_normal_save();
            session.cancel_native_save();
        }
        self.retire_motor_commit();
        self.update(|status| {
            status.preparation_pending = false;
            status.first_picture_pending = None;
            status.capture_hold_pending = None;
            status.transition_picture_pending = None;
            status.step_runs_pending = 0;
            status.step_target_runs = None;
            status.publication_refusals = status.publication_refusals.saturating_add(1);
            status.last_refusal = Some(format!("native picture {tick:?} failed: {message}"));
        });
        self.set_phase(PlaybackPhase::Failed {
            message: message.clone(),
        });
        self.note(format!("native picture {tick:?} failed: {message}"));
    }

    /// Let the held session carry on: the host painted the tick, or the hold
    /// ran out of time. Either way no Run is affected — only when the next one
    /// is allowed to execute.
    fn release_capture_hold(&mut self, epoch: u64, tick: Tick, painted: bool) {
        self.outside_the_run_window();
        if self.awaiting_capture != Some((epoch, tick)) {
            return;
        }
        self.awaiting_capture = None;
        self.capture_hold_started = None;
        self.resume_audio_if_ready();
        if self.window_capture_holds.front().copied() == Some(tick.0) {
            self.window_capture_holds.pop_front();
        }
        if painted {
            self.capture_holds_released = self.capture_holds_released.saturating_add(1);
        } else {
            self.capture_holds_expired = self.capture_holds_expired.saturating_add(1);
            self.note(format!(
                "playback.capture_hold: tick {} was held for {} seconds and no painted picture of \
                 it was acknowledged; playback continued and the capture may be missing",
                tick.0,
                CAPTURE_HOLD_TIMEOUT.as_secs(),
            ));
        }
        let released = self.capture_holds_released;
        let expired = self.capture_holds_expired;
        self.update(|status| {
            status.capture_hold_pending = None;
            status.capture_holds_released = released;
            status.capture_holds_expired = expired;
        });
        self.resync = true;
        self.refresh_motor_publication();
    }

    fn expire_capture_hold(&mut self, now: Instant) {
        if let (Some((epoch, tick)), Some(started)) =
            (self.awaiting_capture, self.capture_hold_started)
            && now.saturating_duration_since(started) >= CAPTURE_HOLD_TIMEOUT
        {
            self.release_capture_hold(epoch, tick, false);
        }
    }

    fn finish_transition_picture(&mut self, epoch: u64, tick: Tick, result: Result<(), String>) {
        self.outside_the_run_window();
        let Some((pending_epoch, pending_tick, boundary)) = self.awaiting_transition_picture else {
            return;
        };
        if (pending_epoch, pending_tick) != (epoch, tick) {
            return;
        }
        self.awaiting_transition_picture = None;
        self.transition_picture_started = None;
        if let Some(audio) = self.audio.seek.as_ref() {
            audio.finish_host_work();
        }
        self.update(|status| status.transition_picture_pending = None);
        self.resync = true;
        match result {
            Ok(()) => {
                self.resume_audio_if_ready();
                crate::picture_worker::admission_trace::record(
                    "simulation",
                    &format!("epoch {epoch} tick {} admitted {boundary:?}", tick.0),
                );
                crate::metrics::cadence_probe::record(
                    "transition_painted",
                    &format!("{},{boundary:?}", tick.0),
                );
            }
            Err(message) => {
                self.playing = false;
                self.release();
                self.note(format!("{boundary:?} picture admission failed: {message}"));
                self.set_phase(PlaybackPhase::Failed { message });
            }
        }
        self.refresh_motor_publication();
    }

    fn expire_transition_picture(&mut self, now: Instant) {
        if let (Some((epoch, tick, boundary)), Some(started)) = (
            self.awaiting_transition_picture,
            self.transition_picture_started,
        ) && now.saturating_duration_since(started) >= FIRST_PICTURE_TIMEOUT
        {
            self.finish_transition_picture(
                epoch,
                tick,
                Err(format!(
                    "{boundary:?} picture admission timed out after {} seconds at tick {}",
                    FIRST_PICTURE_TIMEOUT.as_secs(),
                    tick.0
                )),
            );
        }
    }

    fn expire_first_picture(&mut self, now: Instant) {
        if let (Some((epoch, tick)), Some(started)) =
            (self.awaiting_first_picture, self.first_picture_started)
            && now.saturating_duration_since(started) >= self.first_picture_timeout
        {
            let seconds = self.first_picture_timeout.as_secs();
            self.finish_first_picture(
                epoch,
                tick,
                Err(format!(
                    "first picture admission timed out after {seconds} seconds: epoch {epoch}, tick {}; \
                 no painted image was acknowledged",
                    tick.0
                )),
            );
        }
    }
}

/// The measurement note the per-Run stage rows carried **before** the engine
/// grew per-phase hooks.
///
/// `PlaybackSession::run` executed `RUN_ORDER` behind one call, so the app
/// could time the Run but not its phases; the whole Run was charged to
/// [`Stage::ScriptWorld`] with this note attached and the other two rows stayed
/// unmeasured. `PlaybackSession::run_once` and `lycoris_engine::timing` closed
/// that (`playback-pipeline.md` §8 item 4). The constant and
/// [`annotate_run_stages`] remain for the one case that still needs them: a
/// status carrying no stage rows at all, where charging the whole Run to one
/// row with this note is still the honest report.
pub const RUN_STAGE_NOTE: &str = "the whole PlaybackSession::run is charged here: RUN_ORDER's \
     phases are not separately observable at the session boundary, so this is an upper bound over \
     script/world, animation/dynamics and publication together, not an exclusive script/world p95";

/// Attach [`RUN_STAGE_NOTE`] to the per-Run rows of a timing set.
pub fn annotate_run_stages(timings: &mut crate::metrics::StageTimings) {
    timings.note(Stage::ScriptWorld, RUN_STAGE_NOTE);
    timings.note(
        Stage::AnimationDynamics,
        "not separately observable at the PlaybackSession boundary; folded into script_world",
    );
    timings.note(
        Stage::Publication,
        "not separately observable at the PlaybackSession boundary; folded into script_world",
    );
}

/// Fill the three per-Run stage rows from the engine's own per-phase timings.
///
/// Returns false — and leaves [`annotate_run_stages`]'s note in place — when
/// the status carries no stage rows, so a run that measured nothing reports an
/// upper bound with a note rather than three empty exclusive rows that would
/// read as "measured and fine".
///
/// On success the three notes are **cleared**: the rows are exclusive now, the
/// budget columns are readable, and the set carries `cpu_proxy` and
/// `calibrated` so the basis travels with the numbers into the JSON.
pub fn record_run_stages(
    timings: &mut crate::metrics::StageTimings,
    status: &SimulationStatus,
) -> bool {
    if status.stage_rows.is_empty() {
        annotate_run_stages(timings);
        return false;
    }
    timings.clear_note(Stage::ScriptWorld);
    timings.clear_note(Stage::AnimationDynamics);
    timings.clear_note(Stage::Publication);
    for row in &status.stage_rows {
        timings.record(Stage::ScriptWorld, row.script_world_ms);
        timings.record(Stage::AnimationDynamics, row.animation_dynamics_ms);
        timings.record(Stage::Publication, row.publication_ms);
    }
    timings.set_cpu_proxy(crate::metrics::CPU_PROXY, status.calibration.calibrated());
    true
}

#[cfg(test)]
#[path = "../tests/unit/simulation_worker/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/simulation_worker/field_control_boundary_tests.rs"]
mod field_control_boundary_tests;

/// Bounded, verification-only evidence at an explicitly requested capture.
pub(crate) fn report_field_camera(world: &lycoris_engine::world::World, tick: u64) {
    if std::env::var_os("LYCORIS_PERSISTENT_CAPTURE").is_some()
        && let Some(seed) = &world.session_seed
    {
        // Opt-in evidence at an already requested completed capture boundary.
        // Never feeds state back into a Run or writes an ordinary save.
        let party = seed
            .state
            .config
            .party()
            .into_iter()
            .filter(|id| *id != 0)
            .filter_map(|id| {
                seed.state.people.get(u32::from(id)).map(|person| {
                    let bytes = person.to_bytes();
                    serde_json::json!({"character":id,
                    "prefix":person.prefix().as_slice(),
                    "sha256":lycoris_core::sha256::Sha256::digest_hex(&bytes)})
                })
            })
            .collect::<Vec<_>>();
        let receipt = serde_json::json!({"tick":tick, "map":world.map.displayed,
            "party_words":seed.state.config.party_words(),
            "flags":seed.state.flags.words().as_slice(),
            "global_values":seed.state.global_values.as_slice(), "party":party});
        eprintln!("FIELD_PERSISTENT_CAPTURE {receipt}");
    }
    let camera = &world.camera_system;
    for process in world.messages.windows.processes() {
        if let lycoris_engine::message::window::WindowProcessState::CampStyle(window) =
            &process.state
        {
            eprintln!(
                "FIELD_WINDOW_CAPTURE tick={tick} id={} frame={} result={} state={:?} elements={} peak={} cursor={:?} points={:?} animation_clock={}",
                process.id,
                window.frame,
                window.result,
                window.state,
                window.manager_elements,
                window.peak,
                window.warp_cursor_draw_position(),
                window.warp_points(),
                f32::from_bits(window.warp_animation_clock_bits)
            );
        }
    }
    if world.game_mode.menu.active {
        let menu = &world.game_mode.menu;
        eprintln!(
            "FIELD_CAMP_CURSOR_CAPTURE tick={tick} page={:?} selection={} point={:?} position={:?} rounded={:?} moving={} line_clock={} orbit={:?} settings_stage={:?}",
            menu.page,
            menu.selection,
            menu.cursor_point(),
            menu.native_cursor.position(),
            menu.native_cursor.draw_position(),
            menu.native_cursor.moving(),
            menu.native_cursor.line_clock(),
            menu.native_cursor
                .orbit
                .orbit
                .segments()
                .collect::<Vec<_>>(),
            menu.settings_stage
        );
        let use_child = menu.items_use.as_ref();
        let source = use_child
            .map(|child| child.selection)
            .or_else(|| menu.items_action.and_then(|action| action.use_source));
        let row_json = |row: lycoris_engine::world::camp_item_use::CampUseInventoryRow| serde_json::json!({"compact_index":row.index,"bank":format!("{:?}",row.bank),"physical_slot":row.slot,"raw":row.raw.0});
        let live_row = source.and_then(|selection| {
            world.session_seed.as_ref().and_then(|seed| {
                world
                    .capture_camp_use_selection(selection.row.index, &seed.state.flags)
                    .ok()
            })
        });
        let targets = menu.items_use_provider.map(|provider| provider.entries().iter().map(|&character| {
            let live = world.session_seed.as_ref().and_then(|seed| seed.state.people.get(character))
                .map(|person| lycoris_engine::world::camp_item_use::CampUseLife::from_prefix(person.prefix()));
            let card = use_child.and_then(|child| child.cards.iter().find(|card| card.character==character));
            serde_json::json!({"character":character,"eligible_at_entry":card.map(|card|card.eligible),
                "live_hp":live.map(|life|life.hp),"live_ceiling":live.map(|life|life.ceiling()),"life_state54":live.map(|life|life.state),
                "before_hp":card.and_then(|card|card.before_life).map(|life|life.hp),
                "after_hp":card.and_then(|card|card.after_life).map(|life|life.hp),"feedback":card.map(|card|card.feedback),"window_idle":card.map(|card|card.window.idle())})
        }).collect::<Vec<_>>()).unwrap_or_default();
        let receipt = serde_json::json!({"schema":"camp_use_source_capture_v1","tick":tick,"map":world.map.displayed,
            "phase":use_child.map(|child|format!("{:?}",child.phase)),"token":use_child.map(|child|child.token),
            "hp_lease":use_child.is_some_and(|child|child.has_hp_lease()),"selected_target":use_child.map(|child|child.selected),
            "all":use_child.map(|child|child.all),"effect_timer":use_child.map(|child|child.effect_timer()),
            "return_timer":use_child.map(|child|child.return_timer()),
            "ask":use_child.and_then(|child|child.ask.as_ref()).map(|ask|serde_json::json!({"yes":ask.yes,"result":ask.result,
                "entry_clock":f32::from_bits(ask.entry_clock_bits),"window_idle":ask.window.idle()})),
            "action":menu.items_action.map(|action|serde_json::json!({"selected":action.selected,"result":action.result,"count":action.count})),
            "source":source.map(|s|serde_json::json!({"owner":s.inventory_owner,"selector":s.current_selector,
                "item":s.row.raw.item(),"amount":s.amount(),"effect":s.effect(),"mode":s.mode(),"battle":s.battle,"restriction":s.restriction,
                "row":row_json(s.row),"parameter":s.parameter,
                "item_table_sha256":s.item_table_digest.iter().map(|byte|format!("{byte:02x}")).collect::<String>()})),
            "live_row":live_row.map(|s|row_json(s.row)),"source_still_equal":source.zip(live_row).map(|(expected,live)|expected==live),
            "first_consume_stack":use_child.and_then(|child|child.applied.as_ref()).and_then(|applied|applied.first_stack).map(row_json),
            "targets":targets,
            "current_items_rows":menu.items_rows.as_ref().map(|rows|rows.iter().take(8).map(|row|serde_json::json!({"index":row.inventory_index,
                "item":row.item,"quantity":row.quantity,"equipped":row.equipped})).collect::<Vec<_>>())});
        eprintln!("FIELD_CAMP_USE_CAPTURE {receipt}");
        if let Some(map) = &menu.map {
            eprintln!(
                "FIELD_MAP_CURSOR_CAPTURE tick={tick} region={:?} home={:?} position={:?} move_remaining={} clock={} working={} orbit={:?}",
                map.region,
                map.home,
                map.cursor_draw_position(),
                map.move_remaining(),
                map.anim_clock(),
                map.working,
                map.cursor_orbit.orbit.segments().collect::<Vec<_>>()
            );
        }
    }
    if let Some(cursor) = world.messages.windows.dictionary_cursor_state() {
        eprintln!(
            "FIELD_DICTIONARY_CURSOR_CAPTURE tick={tick} position={:?} rounded={:?} moving={} line_clock={} orbit={:?}",
            cursor.position(),
            cursor.draw_position(),
            cursor.moving(),
            cursor.line_clock(),
            cursor.orbit.orbit.segments().collect::<Vec<_>>()
        );
    }
    let hero = world
        .actors
        .find_any_variant(world.policy.current_character as u32)
        .and_then(|id| world.actors.get(id));
    for owner in world.messages.windows.card_cursors() {
        let cursor = &owner.cursor;
        eprintln!(
            "FIELD_CARD_CURSOR_CAPTURE tick={tick} window={} opened={} position={:?} rounded={:?} moving={} line_clock={} orbit={:?}",
            owner.window,
            owner.opened_tick,
            cursor.position(),
            cursor.draw_position(),
            cursor.moving(),
            cursor.line_clock(),
            cursor.orbit.orbit.segments().collect::<Vec<_>>()
        );
        if let Some(line) = owner.held_list_line {
            eprintln!(
                "FIELD_CARD_LINE_CAPTURE tick={tick} window={} held_row={} clock={}",
                owner.window,
                line.visible_row,
                line.clock()
            );
        }
    }
    eprintln!(
        "FIELD_ACTION_CAPTURE tick={tick} context={:?} rebuild={} gates={:?} hero_motion={:?} time_transition={:?}",
        world.input_context(),
        world.persons.rebuild_stage,
        world.session_seed.as_ref().map(|seed| (
            seed.state.flags.get(0),
            seed.state.flags.get(99),
            seed.state.flags.get(892)
        )),
        hero.map(|actor| (
            actor.anim.running().map(|clip| clip.index),
            actor.anim.counter(),
            actor.kick_contact,
            actor.kick_requested,
            actor.placement.posture
        )),
        world.map.time_transition,
    );
    eprintln!(
        "FIELD_LAND_CAPTURE tick={tick} floor(attribute,event,normal,follow,group,height)={:?} pad(held,edge,answered,inputs,decisions)={:?}",
        hero.map(|actor| (
            actor.floor.attribute,
            actor.floor.land_event,
            actor.floor.land_normal,
            actor.floor.landscape_follow,
            actor.floor.group,
            actor.floor.last_height
        )),
        (
            world.pad.held,
            world.pad.edge,
            world.pad.answered,
            world.pad.inputs,
            world.pad.decisions
        )
    );
    if std::env::var_os("LYCORIS_FIELD_ANIMATION_CAPTURE").is_some() {
        let mut active = world.actors.iter().filter(|actor| {
            hero.is_none_or(|hero| hero.id != actor.id)
                && (actor.anim.running().is_some()
                    || actor.anim.parked() != 0
                    || actor.animation.sub.running().is_some())
        });
        for actor in active.by_ref().take(128) {
            eprintln!(
                "FIELD_ACTOR_ANIMATION_CAPTURE tick={tick} character={} variant={} attached={} hidden={} position={:?} clip={:?} sample_frame={} counter={} end={:?} serial={} flags=0x{:02x} running(slot,index,behaviour,repeats)={:?} queued={} direct_count={} motion_status={} sub_clip={:?} sub_frame={}",
                actor.number,
                actor.packed,
                actor.data_attached,
                actor.render.no_render,
                actor.placement.position,
                actor.animation.clip,
                actor.animation.pose.frame(),
                actor.anim.counter(),
                actor.anim.end_frame(),
                actor.anim.serial(),
                actor.anim.flags(),
                actor.anim.running().map(|request| (
                    request.slot,
                    request.index,
                    request.behaviour,
                    request.repeats
                )),
                actor.anim.parked(),
                actor.animation.direct_motion_count,
                actor.animation.motion_status,
                actor.animation.sub_clip,
                actor.animation.sub_frame
            );
        }
        if active.next().is_some() {
            eprintln!("FIELD_ACTOR_ANIMATION_CAPTURE tick={tick} truncated=true limit=128");
        }
    }
    if let Some(actor) = hero {
        let pose = &actor.animation.pose;
        let leg = (0..pose.len()).find(|&i| pose.name(i) == Some(b"Bip01 R Thigh".as_slice()));
        eprintln!(
            "FIELD_POSE_CAPTURE tick={tick} clip={:?} frame={} tracks={} thigh={:?}",
            pose.clip(),
            pose.frame(),
            pose.len(),
            leg.and_then(|i| pose.row(i))
        );
    }
    eprintln!(
        "FIELD_CAPTURE tick={tick} map={:?} transition={:?} fade={:?} mode={:?} rail={:?} solve={:?} forced={:?} unresolved=({},{},{}) hero={:?} frame={:?}",
        world.map.displayed,
        world.map.transition,
        world.fade.get(0).map(|fade| fade.working()),
        camera.system.mode(),
        camera.rail_current,
        camera.rail_solve,
        camera.rail_forced,
        camera.rail_table_unresolved,
        camera.rail_player_unresolved,
        camera.rail_sample_refused,
        hero.map(|actor| (
            actor.number,
            actor.packed,
            actor.placement.position,
            actor.render.no_render,
            actor.data_attached,
            actor.floor.land_camera
        )),
        camera.frame
    );
}

#[cfg(test)]
include!("../tests/unit/simulation_worker/helpers.rs");
