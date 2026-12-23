//! The shared vocabulary of the real-time playback pipeline: a main thread
//! for window, GUI and GPU submission, one authoritative simulation worker,
//! one picture preparation worker, an audio callback fed from a bounded queue
//! and a bounded loading service. This module owns the types those threads
//! exchange; no thread is started here.
//!
//! The session's asset provider is [`lycoris_session_assets::SourceAssets`]
//! (aliased as [`SessionSource`]), the same type `lycoris session-run` drives.
//! [`TransportCommand`] carries no display state, so nothing a window does can
//! reach a Run. [`PictureSelector`] follows the audio timeline and falls back
//! to the wall clock only when nothing plays, saying which it used. Every
//! queue has a fixed capacity and a named refusal.
use gate_miss::GateMiss;
use lycoris_core::{DiskIndex, GameBuild, SessionGeneration, Tick};
use lycoris_engine::{
    actors::ActorId,
    camera_runtime::CameraFrame,
    flags::EventFlags,
    history::{HistoryLimits, TickLease},
    message::MessageSnapshot,
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions, TickRate,
    },
    world::{EventAssets, PlaybackPolicy},
};
use std::{
    io,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

/// The number of reusable frame-buffer sets.
pub const FRAME_BUFFER_SETS: usize = 3;
/// The rate `device::OutputDevice` is opened at and every logical sample
/// position is counted in. It is stated here so a
/// selector that has no timeline attached still reports a real rate rather than
/// zero; nothing in this module opens a device.
pub const PREPARED_SAMPLE_RATE: u32 = 48_000;

pub const DEFAULT_WORLD_CLOCK_TICKS: i32 = 13 * lycoris_engine::world::clock::HOUR_TICKS;

pub const DEFAULT_CURRENT_CHARACTER: u16 = 1;

#[must_use]
pub fn world_clock_ticks(day: i32, hour: u8, minute: u8) -> i32 {
    day.wrapping_mul(lycoris_engine::world::clock::DAY_TICKS)
        .wrapping_add(i32::from(hour).wrapping_mul(lycoris_engine::world::clock::HOUR_TICKS))
        .wrapping_add(i32::from(minute).wrapping_mul(lycoris_engine::world::clock::MINUTE_TICKS))
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// What the application asks a session to play. Widescreen is saved user
/// configuration consumed by the engine camera and message systems; window
/// dimensions and redraw state remain outside the request.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayRequest {
    pub game_path: PathBuf,
    /// The event file in the engine's own form: the high bit selects the
    /// disk-187 table.
    pub file: u32,
    pub script: u32,

    pub mode: u8,
    /// The Knuth RNG seed. The game takes it from a timer at boot, so there is
    /// no fixed default and it is stated.
    pub seed: u32,

    pub fast_seed: Option<u32>,
    /// The saved world's current character, used whenever a script names `0x26AC`.
    pub current_character: u16,

    pub widescreen: bool,
    pub dialogue_mode: lycoris_engine::game_state::DialogueMode,
    /// The game config's sound output (byte 0, bits 2..3); part of the
    /// portable launch baseline.
    pub sound_output: u8,
    /// Speaker Settings' angles (radians); `None` keeps the
    /// seed's own. Part of the portable launch baseline.
    pub speaker_angles: Option<[f32; 4]>,

    pub world_clock_start_ticks: i32,
    /// Stop after this many Runs. `None` plays until no script slot is live.
    pub ticks: Option<u64>,
    /// A tick whose published digest is kept during uninterrupted playback
    /// ([`crate::simulation_worker::SimulationStatus::witness_digest`]), for a
    /// host that checks a replay of the same tick against it.
    pub witness: Option<u64>,
    /// Execute the Runs below this count **unpaced**, then hand the session
    /// back to the fixed-step clock.
    ///
    /// A host pacing value only: every Run below it is the same Run in the
    /// same order publishing the same snapshot, and the clock is rebased
    /// afterwards so the paced stretch starts at zero debt. Nothing the session
    /// runs can read it, so a fast-forwarded capture is byte-identical to a
    /// paced one. `None` is ordinary paced playback.
    pub fast_forward: Option<u64>,
    /// Hold the session at this tick until the host says the picture of that
    /// tick was painted, then carry on.
    ///
    /// Picture selection takes the newest due tick, so a targeted capture
    /// could otherwise be skipped when the presenter falls a frame behind.
    /// Holding makes the tick the newest published one; the wait is a host
    /// pause (no playback time accrues, no Run is dropped, added or
    /// reordered). The hold is bounded and expires with a note rather than a
    /// failure. `None` for every session that captures nothing.
    pub capture_hold: Option<u64>,
    /// Ordered post-egui window captures. Each requested tick uses the same
    /// exact-picture hold as `capture_hold`; empty for ordinary runs and runs
    /// that capture only through `capture_hold`.
    pub window_capture_holds: Vec<u64>,
    /// Paced Runs kept before each [`Self::window_capture_holds`] tick.
    /// `None` keeps the complete sequence paced.
    pub window_capture_fast_forward_lead: Option<u64>,
    /// Start an event a map's own trigger launches **on that map**, entered
    /// settled before tick 1 with the trigger's stand position applied.
    ///
    /// [`lycoris_engine::world::PlaybackPolicy::preload_trigger_map`] carries
    /// the whole rule and its addresses. The viewer always asks for it; the
    /// game's field follows its own map lifecycle. It is a session input
    /// like the clock, so the request states it.
    pub preload_trigger_map: bool,
    /// Optional preview-map choice for an event with several source-derived
    /// starting maps. None uses the engine's deterministic automatic choice.
    pub starting_map: Option<u32>,

    pub session_seed: Option<lycoris_engine::game_state::SessionSeed>,
    /// Temporary game-shell development entry; runs the fresh initializer and
    /// starts the game's field loop rather than an isolated viewer event.
    pub field_entry: Option<lycoris_engine::game_state::SeedSource>,

    pub normal_playtime: Option<u32>,
    /// Initial title file-presence observation; damaged occupied slots still count.
    pub title_save_available: Option<bool>,
    /// Actual authored flag pairs 928..931 captured before title load-menu entry.
    pub title_resume_flags: Option<lycoris_engine::boot::TitleScriptFlags>,

    pub debug_block: bool,

    pub player_attached: bool,
    /// `--play-window-auto-confirm`, the explicit override a **verification**
    /// run states.
    ///
    /// `None` follows [`Self::player_attached`], which is what every
    /// interactive Play takes. `Some(n)` with `n >= 0` supplies the confirm
    /// `n` Runs after the window's own stage machine reaches its input stage,
    /// and a negative value waits forever. It exists because a
    /// capture or a scoreboard run is unattended and may need to walk *past* a
    /// window that a player would dismiss; naming it on the command line keeps
    /// that a stated session input instead of a silent default.
    pub window_auto_confirm: Option<i64>,
    /// `--play-message-auto-advance`, the same idea for the dialogue: press
    /// the pad on a page whose `0F 20` dwell is `0xFFFF` and on no other
    /// (`lycoris_engine::world::PlaybackPolicy::message_auto_advance`). False
    /// waits for the player.
    pub message_auto_advance: bool,
    /// The recording tracks' voices. Attached to the session provider so a
    /// voiced page can be held against each track's clip. `None` leaves the
    /// session exactly as it was.
    pub recording: Option<crate::audio_language::RecordingVoices>,
    /// Validated primary spoken source, selected at this session boundary.
    /// Text/scripts/lip data still belong to the active game; primary waits
    /// use this source's duration independently of recording-only dual wait.
    pub primary_voice_source: Option<std::path::PathBuf>,
    /// Which speakers take `primary_voice_source` (Mixed, Custom); the
    /// default is every one of them.
    pub primary_voice_plan: lycoris_formats::voice_cast::VoicePlan,
    /// Wait for All Voices
    /// ([`lycoris_engine::world::PlaybackPolicy::dual_voice_wait`]). Off by
    /// default; it departs from the game's page timing.
    pub dual_voice_wait: bool,
}

impl PlayRequest {
    pub fn label(&self) -> String {
        format!("{}/{}", self.file, self.script)
    }

    /// Parse `FILE/SCRIPT`.
    pub fn parse_event(spec: &str) -> Result<(u32, u32), String> {
        let (file, script) = spec
            .split_once('/')
            .ok_or_else(|| format!("expected FILE/SCRIPT, got {spec:?}"))?;
        Ok((
            file.parse::<u32>().map_err(|error| error.to_string())?,
            script.parse::<u32>().map_err(|error| error.to_string())?,
        ))
    }
}

// ---------------------------------------------------------------------------
// Event files and the session's asset provider
// ---------------------------------------------------------------------------

pub type SessionSource = lycoris_session_assets::SourceAssets;

pub const HEADLESS_WINDOW_AUTO_CONFIRM_RUNS: u32 = 0;

/// Launch-wide development menu choice. Library callers and tests keep the
/// engine's menu; `LycorisTales` clears it unless `--debug-menu` is given.
static DEBUG_MENU_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_debug_menu_enabled(enabled: bool) {
    DEBUG_MENU_ENABLED.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

#[must_use]
pub fn debug_menu_enabled() -> bool {
    DEBUG_MENU_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Debug launches: the KH2 spell casts `--kh2-cast` scripts.
static KH2_DEBUG_CASTS: std::sync::Mutex<Vec<(u64, u8, u8)>> = std::sync::Mutex::new(Vec::new());

pub fn set_kh2_debug_casts(casts: Vec<(u64, u8, u8)>) {
    if let Ok(mut slot) = KH2_DEBUG_CASTS.lock() {
        *slot = casts;
    }
}

/// Debug launches: the limit commands `--kh2-limit` scripts.
static KH2_DEBUG_LIMITS: std::sync::Mutex<Vec<(u64, u16)>> = std::sync::Mutex::new(Vec::new());

pub fn set_kh2_debug_limits(commands: Vec<(u64, u16)>) {
    if let Ok(mut slot) = KH2_DEBUG_LIMITS.lock() {
        *slot = commands;
    }
}

/// Whether sessions defer the seeded digest of ordinary live Runs
/// ([`lycoris_engine::session::PlaybackSession::defer_unread_live_digests`]).
/// The game reads a Run's digest only when it saves a state, so it opts in;
/// the viewer shows every digest and verification tools compare them.
static DEFER_LIVE_DIGESTS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn set_defer_live_digests(defer: bool) {
    DEFER_LIVE_DIGESTS.store(defer, std::sync::atomic::Ordering::Relaxed);
}

/// [`PlaybackPolicy::window_auto_confirm`] for one request.
///
/// `None` — wait for a real button, forever if need be — whenever a player is
/// attached; the headless stand-in otherwise. Split out so the rule is one
/// named function a test can assert both sides of.
#[must_use]
pub fn window_auto_confirm(player_attached: bool) -> Option<u32> {
    if player_attached {
        None
    } else {
        Some(HEADLESS_WINDOW_AUTO_CONFIRM_RUNS)
    }
}

fn playback_policy(request: &PlayRequest, fast_seed: u32) -> PlaybackPolicy {
    PlaybackPolicy {
        // Play never stops on behaviour that is not implemented: it is
        // logged and play continues.
        accuracy: lycoris_engine::accuracy::AccuracyPolicy::Preview,
        current_character: request.current_character,
        widescreen: request.widescreen,
        world_clock_start_ticks: Some(request.world_clock_start_ticks),
        particle_fast_seed: fast_seed,
        window_auto_confirm: match request.window_auto_confirm {
            Some(stated) => u32::try_from(stated).ok(),
            None => window_auto_confirm(request.player_attached),
        },
        message_auto_advance: request.message_auto_advance,
        preload_trigger_map: request.preload_trigger_map,
        starting_map_override: request.starting_map,
        // Only with recording tracks; without them the provider answers
        // `None` and the predicate is the single-lane one.
        dual_voice_wait: request.dual_voice_wait && request.recording.is_some(),
        ..PlaybackPolicy::default()
    }
}

/// Build a prepared event and start a session, on the thread that will own it.
///
/// Discovery walks the entry script and every nested start it can resolve
/// **statically**; it executes nothing and advances no RNG. Mode 1 resolves
/// within the event file. Mode 3 conservatively visits every literal map
/// operand, keying each script by its map; this does not predict
/// the runtime displayed map. Starts requiring dynamic operands or live person
/// records remain explicitly unresolved.
pub fn start_session(
    request: &PlayRequest,
    cancelled: impl FnMut() -> bool,
) -> io::Result<(PlaybackSession, PreparationFacts)> {
    start_session_with_preparation(request, cancelled, None)
}

pub fn start_session_with_preparation(
    request: &PlayRequest,
    mut cancelled: impl FnMut() -> bool,
    preparation: Option<Arc<lycoris_session_assets::preparation_service::Service>>,
) -> io::Result<(PlaybackSession, PreparationFacts)> {
    let mut phase_started = Instant::now();
    let mut mark_phase = |phase: &str| {
        crate::metrics::cadence_probe::record(
            "session_prepare",
            &format!(
                "{phase},{:.3}",
                phase_started.elapsed().as_secs_f64() * 1000.0
            ),
        );
        phase_started = Instant::now();
    };
    let (mut assets, build, revision) = SessionSource::open(&request.game_path)
        .map_err(|error| io::Error::new(error.kind(), "Invalid game source"))?;
    mark_phase("source-open");
    let mut field_request;
    let request = if let Some(entry_source) = request.field_entry {
        if !matches!(build, GameBuild::Usa | GameBuild::Japan) {
            return Err(invalid("Invalid game source".into()));
        }

        let field_seed_fixture = request.session_seed.clone();
        let (seed, report) = if let Some(seed) = field_seed_fixture {
            let report = lycoris_engine::profile_init::TitleInitializerReport {
                finished: seed.ready().is_some(),
                ..Default::default()
            };
            (seed, report)
        } else {
            let initializer = assets.session_initializer_assets()?;
            match entry_source {
                lycoris_engine::game_state::SeedSource::NewGame => {
                    initializer.new_game_executed()?
                }
                lycoris_engine::game_state::SeedSource::FreshR1 => {
                    initializer.fresh_r1_executed()?
                }
                lycoris_engine::game_state::SeedSource::DebugR2 => {
                    initializer.debug_r2_executed()?
                }
                _ => {
                    return Err(invalid(
                        "field entry requires original R1 or R2 source".into(),
                    ));
                }
            }
        };
        if !report.finished {
            return Err(invalid("fresh field initializer did not finish".into()));
        }
        let ready = seed
            .ready()
            .ok_or_else(|| invalid("field seed is not initialized".into()))?;
        field_request = request.clone();
        if let Some((file, script)) = ready.state.config.startup_script() {
            // Field Step1 consumes this authored startup pair once. No debug
            // map bootstrap or map-init script is substituted for it.
            field_request.file = u32::from(file);
            field_request.script = u32::from(script);
            field_request.mode = 1;
            field_request.starting_map = None;
            field_request.preload_trigger_map = false;
        } else {
            let map = ready
                .entry
                .active_map
                .ok_or_else(|| invalid("field seed has neither startup script nor map".into()))?;
            field_request.file = map;
            field_request.script = lycoris_engine::world::map_change::MAP_SCRIPT_NUMBER;
            field_request.mode = lycoris_engine::world::map_change::MAP_SCRIPT_MODE;
            field_request.starting_map = Some(map);
        }
        field_request.session_seed = Some(seed);
        &field_request
    } else {
        request
    };
    mark_phase("field-initializer");
    if let Some(path) = request.primary_voice_source.as_deref() {
        assets
            .attach_primary_voice_source(path, &request.primary_voice_plan)
            .map_err(|error| {
                invalid(format!(
                    "the primary voice source {} could not be opened: {error}",
                    path.display()
                ))
            })?;
    }
    // The recording tracks' source, attached before the first Run so the
    // first voiced page can already ask it. A source that will not open is a
    // named failure of the tracks, not of the run.
    if let Some(recording) = &request.recording
        && let Err(error) = assets.attach_recording_voices(&recording.source, &recording.plans)
    {
        return Err(invalid(format!(
            "the recording tracks' voice source {} could not be opened: {error}",
            recording.source.display()
        )));
    }
    // A complete discovery/prewarm is one preparation boundary. Validate its
    // original source revision before publishing any of the resulting caches,
    // instead of enumerating every game file twice for each possible map.
    let entry_map = (request.mode == 3)
        .then_some(request.starting_map)
        .flatten();
    let (mut assets, prepared) = assets.prepare_batch(|assets| {
        let high = request.file & 0x8000 != 0;
        let number = request.file & 0x7fff;
        let payload = if let Some(map) = entry_map {
            assets.prepare_map_for_script(map, &mut cancelled)?;
            assets.map_script(map, request.script)?
        } else {
            assets.payload(high, number, request.script)?
        }
        .ok_or_else(|| {
            invalid(format!(
                "event {}/{} has no EVD payload",
                request.file, request.script
            ))
        })?;
        mark_phase("entry-payload");
        let identity = PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        };
        let entry = EventEntry {
            file: request.file as i32,
            script: request.script,
            mode: request.mode,
            schedule_percent: 0.0,
        };
        let mut prewarm = lycoris_session_assets::PrewarmReport::default();
        let mut prepared = {
            let mut resolve = |nested: lycoris_engine::session::NestedScript| {
                if cancelled() {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "playback discovery cancelled",
                    ));
                }
                match (nested.map, nested.mode) {
                    (_, 1) => {
                        let (nested_high, nested_number) = match nested.file {
                            Some(id) if id >= 0 => (id & 0x8000 != 0, (id & 0x7fff) as u32),
                            _ => (high, number),
                        };
                        assets.payload(nested_high, nested_number, nested.script)
                    }
                    (Some(map), 3) => {
                        prewarm.merge(assets.prepare_map_for_script(map, &mut cancelled)?);
                        assets.map_script(map, nested.script)
                    }
                    _ => Ok(None),
                }
            };
            PreparedEvent::discover_with_files(
                identity,
                entry,
                Arc::clone(&payload),
                DiscoveryLimits::default(),
                &mut resolve,
            )?
        };
        mark_phase("script-discovery");
        // The map a trigger-launched event enters on is named by no command in the
        // event's own script, so discovery cannot see it
        // (`lycoris_engine::trigger_entry`). Naming it here keeps the loading
        // service from meeting it in play.
        if let Some(map) = entry_map {
            prepared.add_map_dependency(map);
        }
        if entry_map.is_none() && request.starting_map.is_some() && !request.preload_trigger_map {
            return Err(invalid(
                "a starting-map choice requires map preloading".to_owned(),
            ));
        }
        if entry_map.is_none() && request.preload_trigger_map {
            let row = lycoris_engine::world::EventAssets::trigger_map_entry(
                assets,
                request.file as i32,
                request.script,
            )?;
            if request.starting_map.is_some() && row.is_none() {
                return Err(invalid(
                    "this event has no starting-map entry to override".to_owned(),
                ));
            }
            if let Some(row) = row
                && let Some(map) = lycoris_engine::trigger_entry::entry_map_with_override(
                    &row,
                    request.starting_map,
                )
                .map_err(|error| invalid(error.to_string()))?
            {
                prepared.add_map_dependency(map);
            }
        }
        prewarm.merge(assets.prewarm(&prepared.dependencies, cancelled)?);
        mark_phase("provider-prewarm");
        prepared.diagnostics.push(lycoris_core::DiagnosticEvent {
        severity: lycoris_core::Severity::Info,
        code: "session.prepare.provider_prewarm".to_owned(),
        message: format!(
            "static provider caches prepared before the first Run: {} packages, {} model chains, \
             {} landscapes, {} map script tables, {} authored scene cameras; {} unavailable/error \
             notes; no script or pose replay",
            prewarm.packages,
            prewarm.models,
            prewarm.landscapes,
            prewarm.map_scripts,
            prewarm.scene_cameras,
            prewarm.notes.len(),
        ),
        build,
        source: None,
        event: u16::try_from(request.file).ok().map(lycoris_core::EventId),
        script: u16::try_from(request.script)
            .ok()
            .map(lycoris_core::ScriptId),
        opcode: None,
        tick: None,
    });
        for note in prewarm.notes {
            prepared.diagnostics.push(lycoris_core::DiagnosticEvent {
                severity: lycoris_core::Severity::Warning,
                code: "session.prepare.provider_prewarm_unavailable".to_owned(),
                message: note,
                build,
                source: None,
                event: u16::try_from(request.file).ok().map(lycoris_core::EventId),
                script: u16::try_from(request.script)
                    .ok()
                    .map(lycoris_core::ScriptId),
                opcode: None,
                tick: None,
            });
        }
        Ok(prepared)
    })?;
    mark_phase("batch-validate");
    if let Some(service) = preparation {
        assets.attach_preparation(service)?;
    }
    let facts = PreparationFacts {
        build,
        maps: prepared.dependencies.maps.len(),
        characters: prepared.dependencies.characters.len(),
        animations: prepared.dependencies.animations.len(),
        scripts_walked: prepared.discovery.scripts_walked,
        commands_walked: prepared.discovery.commands_walked,
        unresolved: prepared.discovery.unresolved.len(),
        truncated: prepared.discovery.truncated,
        character_disks: prepared
            .dependencies
            .characters
            .iter()
            .filter_map(|reference| reference.disk)
            .collect(),

        map_ids: prepared
            .dependencies
            .maps
            .iter()
            .map(|reference| reference.value)
            .collect(),
    };

    let (random, fast_seed) =
        EngineRandom::startup(request.seed, request.fast_seed, build != GameBuild::Debug);
    let mut launch_flags = EventFlags::from_words([0; 256]);

    if let Some(flags) = request.title_resume_flags {
        launch_flags.set(928, flags.selection & 1 != 0);
        launch_flags.set(929, flags.selection & 2 != 0);
        launch_flags.set(930, flags.progress & 1 != 0);
        launch_flags.set(931, flags.progress & 2 != 0);
    } else if let Some(available) = request.title_save_available {
        launch_flags.set(928, available);
    }
    let options = SessionOptions {
        flags: launch_flags,
        random,
        policy: playback_policy(request, fast_seed),
        history: HistoryLimits::default(),
        rate: TickRate::default(),
        event_values: Vec::new(),
        playtime: request.normal_playtime,
    };
    let preview_seed = if request.session_seed.is_none() && request.mode == 1 {
        let mut seed = assets
            .session_initializer_assets()?
            .event_preview(request.current_character)?;
        seed.ready_mut()
            .expect("preview seed is ready")
            .state
            .config
            .set_world_clock(lycoris_engine::world::clock::WorldClock {
                counters: [options.policy.world_clock_start_ticks.unwrap_or(0), 0],
                running: [options.policy.world_clock_running, false],
                ..Default::default()
            });
        Some(seed)
    } else {
        None
    };
    let mut session = if request.field_entry.is_some() {
        PlaybackSession::start_field(
            prepared,
            Box::new(assets),
            options,
            request
                .session_seed
                .as_ref()
                .ok_or_else(|| invalid("missing field seed".into()))?,
        )?
    } else if let Some(map) = entry_map {
        PlaybackSession::start_map_script(prepared, Box::new(assets), options, map)?
    } else {
        match request.session_seed.as_ref().or(preview_seed.as_ref()) {
            Some(seed) => PlaybackSession::start_seeded(prepared, Box::new(assets), options, seed)?,
            None => PlaybackSession::start(prepared, Box::new(assets), options)?,
        }
    };
    mark_phase("session-install");
    session.set_debug_menu_enabled(debug_menu_enabled());
    session
        .defer_unread_live_digests(DEFER_LIVE_DIGESTS.load(std::sync::atomic::Ordering::Relaxed));
    session.configure_entry_dialogue_mode(request.dialogue_mode)?;
    // Mods were resolved at game load, before the session opened.
    session.configure_camp_save(crate::mods_state::feature_enabled("camp-save"))?;
    session.configure_global_friend_exp(global_friend_exp_percent())?;
    session.configure_kh2_combo(kh2_combo_data())?;
    if debug_menu_enabled()
        && let Ok(casts) = KH2_DEBUG_CASTS.lock()
    {
        session.configure_kh2_debug_casts(casts.clone());
    }
    if debug_menu_enabled()
        && let Ok(commands) = KH2_DEBUG_LIMITS.lock()
    {
        session.configure_kh2_debug_limits(commands.clone());
    }
    session.configure_entry_sound_output(request.sound_output)?;
    if let Some(angles) = request.speaker_angles {
        session.configure_entry_speaker_angles(angles)?;
    }
    if let Some(flags) = request.title_resume_flags {
        session.set_title_resume_flags(flags)?;
    } else if let Some(available) = request.title_save_available {
        session.set_title_save_available(available)?;
    }

    if request.debug_block {
        session.set_config_event_flag(lycoris_engine::debug_block::DEBUG_BLOCK_FLAG, true);
    }
    Ok((session, facts))
}

/// Mod feature `kh2-combo`: the KH2 combo data its `[kh2-combo]` table
/// carries. `None` when no active mod switches the feature on or the table
/// does not read (the combo then stays the game's own).
fn kh2_combo_data() -> Option<lycoris_engine::combat::kh2_combo::Data> {
    if !crate::mods_state::feature_enabled("kh2-combo") {
        return None;
    }
    let settings = crate::mods_state::feature_settings("kh2-combo")?;
    match lycoris_engine::combat::kh2_combo::Data::from_settings(&settings) {
        Ok(mut data) => {
            attach_kh2_trail_effect(&mut data);
            attach_kh2_caster_effects(&mut data);
            attach_kh2_magic(&mut data);
            Some(data)
        }
        Err(error) => {
            eprintln!("mods: kh2-combo data refused: {error}");
            None
        }
    }
}

/// The weapon trail's effect program, from the mod's effect table. Without
/// it, or when it does not read, the attacks play without the trail.
fn attach_kh2_trail_effect(data: &mut lycoris_engine::combat::kh2_combo::Data) {
    let Some(trail) = lycoris_engine::combat::kh2_trail::of_mut(data) else {
        return;
    };
    let Some(bytes) = crate::mods_state::kh2_effects() else {
        eprintln!("mods: kh2-combo has a trail but no builtin/kh2/effects");
        return;
    };
    if let Err(error) = trail.attach_effects(&bytes) {
        eprintln!("mods: kh2-combo trail effect refused: {error}");
    }
}

/// The attack effects' table and textures, from the mod's effect file.
/// Without them the attacks play without their effects.
fn attach_kh2_caster_effects(data: &mut lycoris_engine::combat::kh2_combo::Data) {
    let Some(casters) = lycoris_engine::combat::kh2_casters::of_mut(data) else {
        return;
    };
    let Some(bytes) = crate::mods_state::kh2_effects() else {
        eprintln!("mods: kh2-combo has attack effects but no builtin/kh2/effects");
        return;
    };
    match lycoris_engine::combat::kh2_casters::CasterEffects::parse(&bytes) {
        Ok(effects) => casters.effects = Some(effects),
        Err(error) => eprintln!("mods: kh2-combo attack effects refused: {error}"),
    }
}

/// The spells' attack rows and scripts, from the mod's effect file.
/// Without them no spell can be cast.
fn attach_kh2_magic(data: &mut lycoris_engine::combat::kh2_combo::Data) {
    let Some(magic) = data.magic.as_mut() else {
        return;
    };
    let Some(bytes) = crate::mods_state::kh2_effects() else {
        eprintln!("mods: kh2-combo has spells but no builtin/kh2/effects");
        return;
    };
    if let Err(error) = magic.attach(&bytes) {
        eprintln!("mods: kh2-combo spells refused: {error}");
    }
}

/// Mod feature `global-friend-exp`: the percent its `[global-friend-exp]`
/// table gives, or 50 when it gives none. A negative percent awards
/// nothing. `None` when no active mod switches the feature on.
fn global_friend_exp_percent() -> Option<u32> {
    if !crate::mods_state::feature_enabled("global-friend-exp") {
        return None;
    }
    match crate::mods_state::feature_number("global-friend-exp", "percent") {
        Some(percent) => Some(percent.clamp(0, i64::from(u32::MAX)) as u32),
        None => Some(50),
    }
}

/// What preparation discovered, for the report and the inspectors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparationFacts {
    pub build: GameBuild,
    pub maps: usize,
    pub characters: usize,
    pub animations: usize,
    pub scripts_walked: usize,
    pub commands_walked: usize,
    pub unresolved: usize,
    pub truncated: bool,
    /// The character package disk files preparation named, so the loading
    /// service can start before the first Run.
    pub character_disks: Vec<DiskIndex>,
    /// The map ids preparation named, for the same reason and with the same
    /// consequence: anything the session displays that is not here enters
    /// explicit buffering and fails uninterrupted-playback acceptance.
    pub map_ids: Vec<u32>,
}

impl Default for PreparationFacts {
    /// `GameBuild` has no default, and inventing one would let a report claim a
    /// build it never identified, so the unknown build is named.
    fn default() -> Self {
        Self {
            build: GameBuild::Unknown,
            maps: 0,
            characters: 0,
            animations: 0,
            scripts_walked: 0,
            commands_walked: 0,
            unresolved: 0,
            truncated: false,
            character_disks: Vec::new(),
            map_ids: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------------

/// A command the simulation worker applies **at a Run boundary**.
///
/// Nothing here is a display value: play, pause, stop, restart and tick
/// stepping, plus the shutdown the owner needs to join the thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportCommand {
    /// Publish the prepared tick-zero picture for GPU upload, without a Run.
    PrepareInitialPicture,
    /// Close audio publications at final Run completion. This runtime is
    /// terminal afterward and must be discarded instead of restarting.
    FinishAudioOnCompletion,

    TitleReturn,
    /// Warm the title sources after a game reset without running or replacing
    /// the session.
    PrepareTitleAfterReset,
    /// Admit OpeningTitleInit at the next recorded real Run.
    StartTitleAfterReset {
        save_available: bool,
    },
    Play,
    Pause,
    /// Stop and release the session's resources. The worker stays alive so the
    /// same window can Play again; ten such cycles are a release gate.
    Stop,

    #[allow(dead_code)]
    Restart,
    /// Execute exactly this many Runs while paused, then pause again.
    Step(u32),

    Window(lycoris_engine::message::WindowInput),
    /// Physical controller snapshot delivered at a Run boundary and recorded
    /// by the session's deterministic input replay.
    Pad(lycoris_engine::pad::Ps2PadState),
    /// Skip the scene that holds control, if one can be skipped.
    EventSkip {
        /// Only the script that is running, up to where it hands over.
        partial: bool,
    },
    /// GPU captured-image submission completed for this runtime epoch.
    DissolveCaptureReady {
        epoch: u64,
        id: u64,
    },
    BattleCaptureReady {
        epoch: u64,
        id: u64,
    },
    Shutdown,
}

/// Where the pipeline is, as one explicit state rather than a set of flags.
///
/// `Buffering` and `Failed` are explicit buffering/error states in place of
/// unbounded queues and dropped Runs. Any time
/// spent in `Buffering` during play fails the uninterrupted-playback gate, so
/// it is a state the report can count, not a silent stall.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybackPhase {
    Idle,
    Preparing,
    Playing,
    Paused,
    /// A dependency the manifest did not name, or a frame-buffer set that is
    /// not free. Named, counted, and never a dropped Run.
    Buffering {
        reason: String,
    },
    Completed,
    Stopped,
    Failed {
        message: String,
    },
}

impl PlaybackPhase {
    pub fn label(&self) -> String {
        match self {
            Self::Idle => "idle".to_owned(),
            Self::Preparing => "preparing".to_owned(),
            Self::Playing => "playing".to_owned(),
            Self::Paused => "paused".to_owned(),
            Self::Buffering { reason } => format!("buffering: {reason}"),
            Self::Completed => "completed".to_owned(),
            Self::Stopped => "stopped".to_owned(),
            Self::Failed { message } => format!("failed: {message}"),
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self, Self::Playing | Self::Buffering { .. })
    }
}

// ---------------------------------------------------------------------------
// Audio timeline hook
// ---------------------------------------------------------------------------

/// The typed hook the audio timeline plugs into.
///
/// The pipeline consumes `lycoris_audio::clock`'s logical sample position
/// through this trait. The implementation is read from the picture worker, so
/// it must be `Send` and must not block, allocate or log — the same discipline
/// the audio callback itself is held to.
pub trait AudioTimeline: Send {
    /// The logical media sample frame the *output* is at, or `None` when no
    /// audio is playing. Never a device timestamp guess dressed as a fact.
    fn position_frames(&self) -> Option<u64>;
    /// The prepared sample rate the position is counted in.
    fn sample_rate(&self) -> u32;
    /// A short description for the report, e.g. the device and rate.
    fn describe(&self) -> String;
}

/// No audio is playing. Selection falls back to the wall clock and says so.
#[derive(Debug, Clone, Copy, Default)]
pub struct SilentTimeline;

impl AudioTimeline for SilentTimeline {
    fn position_frames(&self) -> Option<u64> {
        None
    }
    fn sample_rate(&self) -> u32 {
        PREPARED_SAMPLE_RATE
    }
    fn describe(&self) -> String {
        "no audio timeline attached; picture selection uses the wall clock".to_owned()
    }
}

/// A timeline driven by a shared logical [`lycoris_audio::clock::SampleClock`]
/// position. The audio side advances the counter for rendered frames only;
/// this side never writes it. Nothing constructs one yet: the pipeline runs on
/// [`SilentTimeline`] and says so in every report.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct SampleClockTimeline {
    position: Arc<std::sync::atomic::AtomicU64>,
    playing: Arc<std::sync::atomic::AtomicBool>,
    sample_rate: u32,
    description: String,
}

#[allow(dead_code)]
impl SampleClockTimeline {
    pub fn new(sample_rate: u32, description: String) -> Self {
        Self {
            position: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            playing: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            sample_rate: sample_rate.max(1),
            description,
        }
    }

    /// Publish a rendered position. Called by the audio wave, never by the
    /// picture worker.
    pub fn publish(&self, frames: u64) {
        self.position
            .store(frames, std::sync::atomic::Ordering::Release);
        self.playing
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub fn silence(&self) {
        self.playing
            .store(false, std::sync::atomic::Ordering::Release);
    }
}

impl AudioTimeline for SampleClockTimeline {
    fn position_frames(&self) -> Option<u64> {
        self.playing
            .load(std::sync::atomic::Ordering::Acquire)
            .then(|| self.position.load(std::sync::atomic::Ordering::Acquire))
    }
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
    fn describe(&self) -> String {
        self.description.clone()
    }
}

/// A device position that advances between the device's own reports.
///
/// A host endpoint publishes its consumed position only from inside its
/// callback, so the raw position is a staircase of one callback period (often
/// 10 ms) against a 16.7 ms tick, and a vsync presenter would find two new
/// ticks on some frames and none on others. Here the position free-runs at the
/// timeline's own rate and is servoed onto the device's report, within
/// `[raw, raw + one callback]` (the bound `AudioClockReading::uncertainty_frames`
/// publishes). The correction is a first-order pull, never a snap: vsync and
/// tick boundaries share a nominal rate, so a snap near zero phase would flip
/// frames between a redraw and a doubled tick. It advances no Run, alters
/// nothing audible, and the reported drift is still read off the clock.
#[derive(Debug, Default)]
pub struct DevicePositionFilter {
    /// The tracked position in timeline frames, and the instant it is for.
    tracked: std::cell::Cell<Option<(f64, Instant)>>,
    /// The last position handed out; the answer never steps back.
    published: std::cell::Cell<u64>,
    /// A host-granted lead for one resume, see [`Self::begin_lead`].
    lead: std::cell::Cell<Option<PictureLead>>,
}

/// The window [`DevicePositionFilter::begin_lead`] opens.
#[derive(Debug, Clone, Copy)]
struct PictureLead {
    /// The answer when the window opened, and when that was.
    anchor_frames: f64,
    anchor: Instant,
    /// How far past the device's own interval the answer may run at first.
    max_frames: f64,
}

impl Clone for DevicePositionFilter {
    fn clone(&self) -> Self {
        Self {
            tracked: std::cell::Cell::new(self.tracked.get()),
            published: std::cell::Cell::new(self.published.get()),
            lead: std::cell::Cell::new(self.lead.get()),
        }
    }
}

impl DevicePositionFilter {
    /// How fast the tracked position is pulled onto the device's own report.
    ///
    /// Long against the 10 ms tread — 25 treads — so the staircase averages out
    /// instead of stepping the phase; short against a run, so a device whose
    /// real rate differs is followed within a quarter of a second. A *jump*
    /// here would be as bad as the staircase: the whole point is that the tick
    /// boundary arrives at a predictable instant, and the presenter's vsync
    /// dwells near it for seconds at a time.
    const TIME_CONSTANT_SECONDS: f64 = 0.25;

    /// How long a granted lead takes to give back. Its full size spread over
    /// a second costs a few single repeated pictures, not one long hold.
    pub const LEAD_SECONDS: f64 = 1.0;

    /// Forget the position. A stopped service has none, and the next
    /// one starts fresh rather than extrapolating across the gap.
    pub fn reset(&self) {
        self.tracked.set(None);
        self.published.set(0);
        self.lead.set(None);
    }

    /// Let the answer run on the wall clock, up to `max_frames` ahead of the
    /// device's own interval, from now; the allowance shrinks linearly to zero
    /// over [`Self::LEAD_SECONDS`], so the answer eases back onto the device.
    ///
    /// Port-only presentation policy, granted by the host for one resume:
    /// after the Camp Config music hold the audible clock
    /// stands still until the held music tail has played, and pictures that
    /// waited for it froze for about 60 ms. The sound is unchanged; pictures
    /// briefly lead it instead. Nothing else opens a window.
    pub fn begin_lead(&self, max_frames: u64, now: Instant) {
        self.lead.set((max_frames > 0).then(|| PictureLead {
            anchor_frames: self.published.get() as f64,
            anchor: now,
            max_frames: max_frames as f64,
        }));
    }

    /// The position to select against, given the device's own latest report.
    ///
    /// `callback_frames` is the tread in timeline frames; zero answers `raw`
    /// verbatim, which is what this pipeline did before the filter existed.
    pub fn position(&self, raw: u64, callback_frames: u64, sample_rate: u32, now: Instant) -> u64 {
        let rate = f64::from(sample_rate.max(1));
        let low = raw as f64;
        let high = low + callback_frames as f64;
        // The device reported `raw` at its last callback and will report
        // `raw + callback_frames` at its next, so the position it is at *now*
        // is inside that interval and its expectation is the middle of it.
        let target = f64::midpoint(low, high);
        let mut position = match self.tracked.get() {
            Some((position, last)) => {
                let elapsed = now.saturating_duration_since(last).as_secs_f64();
                // Free-run at the timeline's own rate, then pull onto the
                // device. One exponential, so the correction is continuous and
                // a long stall converges rather than snapping.
                let advanced = position + rate * elapsed;
                let gain = 1.0 - (-elapsed / Self::TIME_CONSTANT_SECONDS).exp();
                advanced + (target - advanced) * gain
            }
            None => target,
        };
        // The device's own interval is the hard bound the servo lives inside:
        // this never claims a frame the endpoint will not have consumed by its
        // next callback, which is the same bound `uncertainty_frames` states.
        let servo = position;
        position = position.clamp(low, high);
        self.tracked.set(Some((position, now)));
        let mut answer = position;
        if let Some(lead) = self.lead.get() {
            let since = now.saturating_duration_since(lead.anchor).as_secs_f64();
            if since >= Self::LEAD_SECONDS {
                self.lead.set(None);
            } else {
                let allowance = lead.max_frames * (1.0 - since / Self::LEAD_SECONDS);
                let wall = lead.anchor_frames.max(low) + rate * since;
                answer = answer.max(wall.min(high + allowance));
            }
        }
        let frames = (answer as u64).max(self.published.get());
        self.published.set(frames);
        if crate::metrics::cadence_probe::enabled() {
            crate::metrics::cadence_probe::record(
                "pos",
                &format!("{raw},{callback_frames},{servo:.0},{frames}"),
            );
        }
        frames
    }
}

// ---------------------------------------------------------------------------
// Picture selection
// ---------------------------------------------------------------------------

/// What decided which tick a picture shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionBasis {
    /// The audio timeline's logical sample position mapped onto ticks.
    AudioTimeline,
    /// No audio was playing, so the session's own active wall clock was used.
    /// Stated in every report, so a fallback is never silent.
    WallClock,
}

impl SelectionBasis {
    pub fn code(self) -> &'static str {
        match self {
            Self::AudioTimeline => "audio-timeline",
            Self::WallClock => "wall-clock",
        }
    }
}

/// Chooses the newest due tick, from the audio timeline when one plays.
#[derive(Debug, Clone, Copy, Default)]
pub struct PictureSelector {
    pub rate: TickRate,
}

impl PictureSelector {
    /// The newest tick a picture may show, and what decided it.
    ///
    /// `active_nanos` is the session's own active playback time — time while
    /// paused is not in it — so the wall-clock fallback cannot advance a paused
    /// session's pictures either.
    pub fn eligible(
        &self,
        audio: Option<(u64, u32)>,
        active_nanos: u128,
    ) -> (Tick, SelectionBasis) {
        if let Some((frames, sample_rate)) = audio
            && sample_rate != 0
        {
            let numerator =
                u128::from(frames).saturating_mul(u128::from(self.rate.numerator.max(1)));
            let denominator =
                u128::from(sample_rate).saturating_mul(u128::from(self.rate.denominator.max(1)));
            let tick = numerator / denominator.max(1);
            return (
                Tick(u64::try_from(tick).unwrap_or(u64::MAX)),
                SelectionBasis::AudioTimeline,
            );
        }
        let numerator = active_nanos.saturating_mul(u128::from(self.rate.numerator.max(1)));
        let denominator =
            1_000_000_000u128.saturating_mul(u128::from(self.rate.denominator.max(1)));
        let tick = numerator / denominator.max(1);
        (
            Tick(u64::try_from(tick).unwrap_or(u64::MAX)),
            SelectionBasis::WallClock,
        )
    }

    /// How long until [`Self::eligible`] would answer one tick later.
    ///
    /// The picture worker sleeps for this instead of a fixed poll interval, so
    /// a tick's picture is prepared as soon as it is due rather than up to
    /// a poll late, which can miss its vsync. This is arithmetic on the same
    /// two clocks [`Self::eligible`] reads and advances nothing: the caller may
    /// sleep less, never more. The audio basis counts in the timeline's own
    /// frames, so a slightly slow device makes this slightly short — the safe
    /// direction, and the caller bounds it anyway.
    #[must_use]
    pub fn until_next_tick(&self, audio: Option<(u64, u32)>, active_nanos: u128) -> Duration {
        let numerator = u128::from(self.rate.numerator.max(1));
        let denominator = u128::from(self.rate.denominator.max(1));
        let (elapsed, unit_per_second) = match audio {
            Some((frames, sample_rate)) if sample_rate != 0 => {
                (u128::from(frames), u128::from(sample_rate))
            }
            _ => (active_nanos, 1_000_000_000u128),
        };
        // Units in one tick: `unit_per_second * denominator / numerator`, kept
        // exact by scaling the position rather than rounding the span.
        let scaled = elapsed.saturating_mul(numerator);
        let span = unit_per_second.saturating_mul(denominator).max(1);
        let remaining = span - (scaled % span);
        // `remaining` is in scaled units; divide back out to seconds.
        let nanos = remaining
            .saturating_mul(1_000_000_000u128)
            .checked_div(unit_per_second.saturating_mul(numerator).max(1))
            .unwrap_or(0);
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }

    /// Deadline distance for this exact tick, including after a clock-basis
    /// change. Round upward so a fractional nanosecond cannot admit it early.
    pub fn until_tick(
        &self,
        tick: Tick,
        audio: Option<(u64, u32)>,
        active_nanos: u128,
    ) -> Duration {
        let numerator = u128::from(self.rate.numerator.max(1));
        let denominator = u128::from(self.rate.denominator.max(1));
        let (elapsed, units) = match audio {
            Some((frames, rate)) if rate != 0 => (u128::from(frames), u128::from(rate)),
            _ => (active_nanos, 1_000_000_000u128),
        };
        let remaining = u128::from(tick.0)
            .saturating_mul(denominator)
            .saturating_mul(units)
            .saturating_sub(elapsed.saturating_mul(numerator));
        let nanos = remaining
            .saturating_mul(1_000_000_000)
            .div_ceil(units.saturating_mul(numerator));
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }
}

// ---------------------------------------------------------------------------
// Bounded snapshot mailbox
// ---------------------------------------------------------------------------

/// Why a snapshot offer or a packet transition was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailboxRefusal {
    /// The mailbox already holds its capacity and the oldest entry was
    /// superseded. The **Run still executed**: this is a picture the presenter
    /// never had a chance to show, counted separately from tick-tagged skips.
    Superseded {
        tick: u64,
    },
    Closed,
    Full,
}

/// A bounded ring of published ticks between the simulation worker and the
/// picture worker.
///
/// Capacity matches [`FRAME_BUFFER_SETS`]: there is no point holding more
/// ticks than there are frame-buffer sets to turn them into pictures. When it
/// is full the viewer's oldest entry is superseded, never the newest — the
/// rule is "the newest due picture", so an old tick is the one with no
/// remaining value. A superseded tick is dropped, which releases the history
/// entry for recycling; the snapshot itself remains in the session's bounded
/// history and can still be taken by tick.
/// Field playback keeps every entry in order instead: a full
/// mailbox refuses publication, and the simulation checks capacity before Run.
pub struct SnapshotMailbox {
    inner: Mutex<MailboxState>,
    signal: Condvar,
    capacity: usize,
}

struct MailboxState {
    entries: std::collections::VecDeque<TickLease>,
    superseded: u64,
    starved_full: u64,
    offered: u64,
    taken: u64,
    closed: bool,
    generation: SessionGeneration,
    epoch: u64,
    ordered: bool,
}

impl SnapshotMailbox {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(MailboxState {
                entries: std::collections::VecDeque::new(),
                superseded: 0,
                starved_full: 0,
                offered: 0,
                taken: 0,
                closed: false,
                generation: SessionGeneration(0),
                epoch: 0,
                ordered: false,
            }),
            signal: Condvar::new(),
            capacity: capacity.max(1),
        }
    }

    fn capacity_for(&self, state: &MailboxState) -> usize {
        // The viewer's long selection window permits supersession. An ordered
        // producer must stop much sooner: otherwise a stalled presenter pins
        // that entire window and can exhaust the history's byte budget before
        // it reaches the mailbox limit. Two frame-set rotations leave room for
        // audio priming plus picture preparation without seconds of queued Runs.
        if state.ordered {
            self.capacity.min(2 * FRAME_BUFFER_SETS)
        } else {
            self.capacity
        }
    }

    /// Publish one tick. Never blocks the simulation worker.
    pub fn offer(&self, lease: TickLease, epoch: u64) -> Result<(), MailboxRefusal> {
        let Ok(mut state) = self.inner.lock() else {
            return Err(MailboxRefusal::Closed);
        };
        if state.closed || state.epoch != epoch {
            return Err(MailboxRefusal::Closed);
        }
        let capacity = self.capacity_for(&state);
        if state.ordered {
            if state
                .entries
                .iter()
                .any(|entry| entry.tick() == lease.tick())
            {
                return Ok(());
            }
            if state.entries.len() >= capacity {
                return Err(MailboxRefusal::Full);
            }
        }
        let mut refusal = None;
        while state.entries.len() >= capacity {
            let Some(old) = state.entries.pop_front() else {
                break;
            };
            state.superseded = state.superseded.saturating_add(1);
            refusal = Some(MailboxRefusal::Superseded { tick: old.tick().0 });
        }
        state.offered = state.offered.saturating_add(1);
        state.entries.push_back(lease);
        drop(state);
        self.signal.notify_all();
        match refusal {
            Some(refusal) => Err(refusal),
            None => Ok(()),
        }
    }

    /// Check host identity under the same lock as removal. A worker that read
    /// an old epoch must leave the first new-epoch tick for that epoch's worker.
    pub fn take_newest_in_epoch(&self, eligible: Tick, epoch: u64) -> Option<TickLease> {
        let mut state = self.inner.lock().ok()?;
        if state.epoch != epoch {
            return None;
        }
        if state.ordered {
            if state
                .entries
                .front()
                .is_none_or(|lease| lease.tick().0 > eligible.0)
            {
                return None;
            }
            let lease = state.entries.pop_front();
            state.taken = state.taken.saturating_add(u64::from(lease.is_some()));
            drop(state);
            self.signal.notify_all();
            return lease;
        }
        let Some(index) = state
            .entries
            .iter()
            .rposition(|lease| lease.tick().0 <= eligible.0)
        else {
            // Nothing at or before the due tick. When the mailbox is
            // already at capacity this is starvation, not patience: the tick
            // the selector wants was superseded before it was asked for, and
            // the next offer will supersede another. Counted so a report can
            // say the due tick lags by more than the mailbox depth.
            if state.entries.len() >= self.capacity && !state.entries.is_empty() {
                state.starved_full = state.starved_full.saturating_add(1);
            }
            return None;
        };
        for _ in 0..index {
            if state.entries.pop_front().is_some() {
                state.superseded = state.superseded.saturating_add(1);
            }
        }
        let lease = state.entries.pop_front();
        if lease.is_some() {
            state.taken = state.taken.saturating_add(1);
        }
        lease
    }

    /// Take one exact tick under the current host epoch, dropping only its
    /// older entries.
    ///
    /// An explicit capture hold has stopped simulation at `tick`, so that tick
    /// must already be the newest offer. Equality keeps the capture exception
    /// from consuming an older future-to-audio snapshot while the exact tick
    /// is still in flight.
    pub fn take_exact_in_epoch(&self, tick: Tick, epoch: u64) -> Option<TickLease> {
        let mut state = self.inner.lock().ok()?;
        if state.epoch != epoch {
            return None;
        }
        if state.ordered {
            if state
                .entries
                .front()
                .is_none_or(|lease| lease.tick().0 > tick.0)
            {
                return None;
            }
            let lease = state.entries.pop_front();
            state.taken = state.taken.saturating_add(u64::from(lease.is_some()));
            drop(state);
            self.signal.notify_all();
            return lease;
        }
        let index = state
            .entries
            .iter()
            .position(|lease| lease.tick() == tick)?;
        for _ in 0..index {
            if state.entries.pop_front().is_some() {
                state.superseded = state.superseded.saturating_add(1);
            }
        }
        let lease = state.entries.pop_front();
        if lease.is_some() {
            state.taken = state.taken.saturating_add(1);
        }
        lease
    }

    /// The newest tick the mailbox holds, for the cadence probe only.
    ///
    /// Selection never reads this: "the newest due picture" is decided by
    /// [`Self::take_newest_in_epoch`] against a clock, and a worker that
    /// looked at the newest *published* tick instead would be back on the wall
    /// clock under another name.
    pub fn newest_tick(&self) -> Option<u64> {
        let state = self.inner.lock().ok()?;
        state.entries.back().map(|lease| lease.tick().0)
    }

    /// Field playback keeps every fade/map boundary without waiting for its
    /// surface paint. Select this before Run and apply bounded FIFO
    /// backpressure, including in preview rendering.
    pub fn require_ordered(&self, epoch: u64) {
        if let Ok(mut state) = self.inner.lock()
            && state.epoch == epoch
        {
            state.ordered = true;
        }
    }

    pub fn ordered(&self) -> bool {
        self.inner.lock().is_ok_and(|state| state.ordered)
    }
    pub fn has_capacity_in_epoch(&self, epoch: u64) -> bool {
        self.inner.lock().is_ok_and(|state| {
            !state.closed && state.epoch == epoch && state.entries.len() < self.capacity_for(&state)
        })
    }
    pub fn wait_for_capacity(&self, timeout: Duration) {
        let Ok(state) = self.inner.lock() else {
            return;
        };
        let _ = self.signal.wait_timeout_while(state, timeout, |state| {
            !state.closed && state.entries.len() >= self.capacity_for(state)
        });
    }

    pub fn has_newer_at_or_before(&self, prepared: Tick, eligible: Tick, epoch: u64) -> bool {
        self.inner.lock().is_ok_and(|state| {
            state.epoch == epoch
                && state
                    .entries
                    .iter()
                    .any(|lease| lease.tick().0 > prepared.0 && lease.tick().0 <= eligible.0)
        })
    }

    /// Block until something is offered or the deadline passes.
    pub fn wait(&self, timeout: Duration) -> bool {
        let Ok(state) = self.inner.lock() else {
            return false;
        };
        let Ok((state, _)) = self.signal.wait_timeout(state, timeout) else {
            return false;
        };
        !state.entries.is_empty()
    }

    /// Drop every queued tick of a retired generation and record the new one.
    pub fn retire(&self, generation: SessionGeneration, epoch: u64) {
        let Ok(mut state) = self.inner.lock() else {
            return;
        };
        let dropped = state.entries.len() as u64;
        state.entries.clear();
        state.superseded = state.superseded.saturating_add(dropped);
        state.generation = generation;
        state.epoch = epoch;
        state.ordered = false;
        drop(state);
        self.signal.notify_all();
    }

    /// Refuse further offers. Existing leases stay readable.
    #[allow(dead_code)]
    pub fn close(&self) {
        if let Ok(mut state) = self.inner.lock() {
            state.closed = true;
            state.entries.clear();
        }
        self.signal.notify_all();
    }

    pub fn stats(&self) -> MailboxStats {
        match self.inner.lock() {
            Ok(state) => MailboxStats {
                queued: state.entries.len(),
                offered: state.offered,
                taken: state.taken,
                superseded: state.superseded,
                starved_full: state.starved_full,
                closed: state.closed,
            },
            Err(_) => MailboxStats::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MailboxStats {
    pub queued: usize,
    pub offered: u64,
    pub taken: u64,
    pub superseded: u64,
    /// Polls that found nothing due while the mailbox was full: the
    /// selector's tick lags the newest publication by more than the depth.
    pub starved_full: u64,
    pub closed: bool,
}

// ---------------------------------------------------------------------------
// Frame packets and their reusable buffer sets
// ---------------------------------------------------------------------------

/// One actor's placement in the prepared picture.
///
/// The package bytes are **referenced**, not copied: only dynamic presentation
/// inputs are published, and immutable assets are referenced.
#[derive(Debug, Clone)]
pub struct ScenePlacement {
    pub actor: ActorId,
    pub character: u32,
    pub variant: u8,
    pub disk: Option<DiskIndex>,

    pub selector: Option<u8>,
    /// Ordinary SSF camera binding, separate from SC2D portraits.
    pub model_camera_binding: Option<lycoris_engine::session::ModelCameraBinding>,
    /// The VFS address the package was read from, when one resolved.
    pub address: Option<String>,
    pub package: Option<Arc<Vec<u8>>>,
    /// Immutable loader preparation pinned with the package it decoded.
    pub prepared_materials: Option<Arc<crate::materials::PreparedMaterials>>,
    /// Which `FSS\0` segment of the chain this placement builds.
    pub tree_segment: usize,
    /// That segment's package offset, which is what
    /// [`lycoris_render::pose::ScenePose::applies_to`] scopes a pose to.
    pub tree_offset: usize,

    pub root: lycoris_assets::transform::NodeMatrices,
    /// Index into [`FramePacket::poses`] of the pose this actor is drawn with,
    /// when the picture resolved one. `None` is a placement whose package did
    /// not load, so no tree existed to bind against.
    pub pose: Option<usize>,
    /// Every lane of that pose folded into one word, so the presenter can tell
    /// two pictures apart without holding the previous one's poses.
    pub pose_word: u64,
    /// The immutable published page [`Self::pose`] was written from.
    ///
    /// `lycoris_engine::session::PosePage` is built once, hashed once and
    /// **republished by `Arc`** for as long as an actor's rows do not move, so
    /// two pictures share one page exactly when the actor was not re-posed.
    /// The presenter keeps the pages of the content it has uploaded alive and
    /// compares addresses, which is how a content rewrite skips a placement in
    /// one word instead of walking every track. `None` is an actor the
    /// animation stage sampled nothing for.
    pub page: Option<Arc<lycoris_engine::session::PosePage>>,
    /// What the published pose did, for the report: tracks published, tracks
    /// that bound to a node, and tracks that named no node.
    pub pose_tracks: usize,
    pub pose_bound: usize,
    pub pose_unbound: usize,
    /// Whether the posture composed into [`Self::root`] is the yaw-only case
    /// the Map312 savestate verifies
    /// (`lycoris_render::published::posture_is_yaw_only`).
    pub yaw_only: bool,
    /// Stable package identity derived from the character slot. Registration
    /// order is published separately because slots are reused.
    pub model_index: u32,
    pub object_registration: u64,
    pub position: [f32; 3],
    pub yaw: f32,
    pub visible: bool,
    /// Paint items `build_tree_posed` produced for this placement.
    pub items: usize,
    pub triangles: usize,
    pub hidden_at_spawn: usize,
    /// Why this placement produced no geometry, when it produced none.
    pub unresolved: Option<String>,

    pub palette_morph: lycoris_formats::palette_morph::LiveParameters,

    pub colour_rate: [f32; 4],
    /// Complete named object rates by concatenated FSS node ordinal.
    pub node_colour_rates: Vec<lycoris_engine::session::NodeColourRatePresentation>,
    pub node_palette_morphs: Vec<lycoris_engine::session::NodePaletteMorphPresentation>,
    pub texture_modifiers: Vec<lycoris_engine::session::NodeTextureModifierPresentation>,
    /// The model's wave modifier grids for this Run.
    pub waves: Vec<lycoris_engine::wave_modifier::WavePresentation>,
    /// Full actor programmable rate for non-mesh handler objects. Mesh alpha
    /// already rides the pose; a kept shadow needs the same alpha once.
    pub shadow_colour_rate: [f32; 4],

    pub bustup: Option<crate::scene_pass::BustupDraw>,
}

/// The map scene a picture is drawn on.
///
/// The prepared scene is **referenced**, not copied, and the reference is what
/// keeps the loading service from evicting it: an entry a
/// packet still holds has a strong count above one and is never evicted.
///
/// The facts beside it are the ones a report states without touching the scene:
/// which map, at which preparation revision, whether its terrain made it a
/// shadow receiver, how many draw items it contributes and how many nodes the
/// slot-2 entry script hid.
#[derive(Debug, Clone)]
pub struct MapPlacement {
    pub object_registration: u64,
    /// Renderer constructor flags captured when this kept map tree was constructed.
    /// Each renderer class applies its own post-construction persistence write.
    pub renderer_constructor_flags_59d: Option<u8>,
    pub object_alphas: Vec<(usize, f32)>,
    /// The background manager's per-object colour, visibility and scale.
    pub object_rates: Vec<lycoris_engine::world::map_display::ObjectRate>,
    /// Palette fields written by the background manager's named records.
    pub palette_morphs: Vec<lycoris_engine::session::NodePaletteMorphPresentation>,
    pub map: u32,
    /// The disk holding this map's file.
    pub disk: u32,
    /// [`crate::map_view::EnvironmentControls::revision`] — the second half of
    /// the loading service's cache key.
    pub revision: u64,
    pub address: String,
    /// True when an `RLF2` group bound to a scene object, which is what makes
    /// the map the package painted before the shadow resolve.
    pub receiver: bool,
    pub items: usize,
    pub hidden_by_script: usize,

    pub hidden_nodes: Vec<(usize, u32)>,
    /// The displayed map's first-tree LOD members carrying bit 0x08.
    pub lod_hidden: Vec<u32>,

    pub display_visible: bool,

    pub colour_rate: [f32; 4],

    pub environment_colour: Option<u32>,
    /// The Camp clears the frame to black.
    pub camp_clear: bool,

    pub fog: Option<crate::scene_pass::SceneFog>,

    pub transition: Option<u32>,
    pub scene: Arc<crate::picture_worker::PreparedMapScene>,

    pub lights: Option<crate::materials::LightBindings>,
    /// The frame the list above was sampled at, for the report.
    pub animation_frame: Option<f32>,

    pub pose: Option<std::sync::Arc<lycoris_render::map_pose::MapPose>>,
    /// A static map's stored pose: its wave modifier grids, billboard turns and
    /// named background visibility.
    pub wave_pose: Option<std::sync::Arc<lycoris_render::pose::ScenePose>>,
    /// [`lycoris_render::map_pose::pose_digest`] of [`Self::pose`], computed
    /// once where the pose is sampled. [`FramePacket::content_word`] folds it,
    /// so it is this picture's own pose identity.
    pub pose_digest: u64,

    pub pose_parts: lycoris_render::map_pose::PoseDigestParts,
}

impl MapPlacement {
    #[must_use]
    pub fn lights(&self) -> Option<&crate::materials::LightBindings> {
        self.lights.as_ref().or(self.scene.lights.as_ref())
    }

    #[must_use]
    pub fn pose(
        &self,
    ) -> Option<(
        &lycoris_render::pose::ScenePose,
        lycoris_render::map_pose::PoseDigestParts,
    )> {
        self.pose
            .as_ref()
            .map(|pose| &pose.pose)
            .or(self.wave_pose.as_deref())
            .map(|pose| (pose, self.pose_parts))
    }
}

#[derive(Debug, Clone)]
pub struct MapFacingFade {
    pub pose: lycoris_render::pose::ScenePose,
    /// [`lycoris_render::map_pose::pose_digest_parts`] of that pose — the
    /// content key must move when the alpha does.
    pub parts: lycoris_render::map_pose::PoseDigestParts,

    pub nodes: Vec<(usize, u32, f32)>,
    /// Whether any of them left one, which is the only case in which
    /// [`Self::pose`] differs from the map's own and is worth drawing through.
    pub applied: bool,
}

/// The camera the picture is drawn with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraPlan {
    pub position: [f32; 3],
    pub target: [f32; 3],
    pub fov: f32,
    pub widescreen: bool,

    pub frame: Option<CameraFrame>,
    /// True when a script camera is usable this Run.
    pub script_camera: bool,
    /// The Run's event mode (`CameraPresentation::event_framing`).
    pub event_framing: bool,
    pub selected: Option<u32>,

    pub focus: lycoris_engine::depth_of_field::FocusDepthState,
}

/// The overlay half: fades and the message runtime's own publication.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OverlayPlan {
    pub in_game_pause: Option<lycoris_engine::world::pause::PauseSprite>,
    #[cfg(feature = "step2-debug")]
    pub debug_menu: Option<lycoris_engine::debug_menu::DebugMenuFrame>,
    #[cfg(feature = "step2-debug")]
    pub debug_free_camera: Option<lycoris_engine::debug_actions::DebugFreeCameraFrame>,
    pub camp_menu: Option<lycoris_engine::world::game_mode::CampMenu>,
    pub camp_presentation: Option<lycoris_engine::world::camp_presentation::CampPresentation>,
    pub battle_windows: Option<lycoris_engine::combat::window_frame::BattleWindowFrame>,
    /// The three fade slots' published colours, as the engine's own words.
    pub fade: [Option<[u32; 4]>; 3],
    pub script_sprites: Vec<lycoris_engine::script_sprites::PublishedSprite>,
    pub open_windows: Vec<u32>,
    pub unresolved_message_commands: u64,

    pub message: Option<MessageSnapshot>,

    pub debug_text: lycoris_engine::debug_text::DebugTextState,
}

/// How many canvases one packet's map culling remembers.
pub const MAP_HIDDEN_SLOTS: usize = 4;

/// One canvas's map culling answer.
pub type MapHiddenSlot =
    std::sync::OnceLock<(lycoris_render::view::CanvasExtent, Vec<(usize, u32)>)>;

/// The selected-picture output: what the main thread uploads and submits.
#[derive(Debug, Clone)]
pub struct FramePacket {
    /// Host queue policy only; never changes the engine's video state or draw.
    pub ordered_presentation: bool,
    pub global_visual: lycoris_engine::world::global_visual::GlobalVisualState,
    pub prepared_identity: [u8; 32],
    pub prepared_scene: Arc<crate::scene_pass::PreparedSceneContent>,
    pub tick: Tick,
    pub generation: SessionGeneration,

    pub epoch: u64,
    pub selection: SelectionBasis,
    /// Bumped whenever the placement set changes identity — a new actor, a
    /// removed one, a different package. Compatible layouts are reused across
    /// visibility changes.
    pub layout: u64,
    /// Whether this picture kept the previous picture's layout generation. The
    /// reuse rate a report quotes is the share of pictures for which this is
    /// true.
    pub layout_reused: bool,
    /// The identity of everything **inside** one layout that a drawn picture
    /// depends on: every resolved placement's composed root and every published
    /// pose's frame, blend and track count, folded into one word. Topology is
    /// deliberately absent — that is [`Self::layout`]'s job — so two pictures of
    /// the same actors in the same order differ here exactly when they would be
    /// drawn differently.
    ///
    /// It is a word rather than a comparison against the previous packet
    /// because the presenter holds no previous packet: a frame-buffer set is
    /// released the moment it is submitted.
    pub content: u64,
    /// [`crate::scene_pass::SceneParticles::digest`] for this picture's
    /// particles, zero when it draws none.
    ///
    /// It is folded into [`Self::content`] because the particles **are** part
    /// of what the picture draws: a tick in which only the fire moved is
    /// otherwise an unchanged content word, and a presenter that skips the
    /// rewrite draws this tick's geometry with an earlier tick's quads and
    /// colours.
    pub particle_content: u64,
    pub camera: CameraPlan,

    /// Map culling per Fit to window canvas: a picture re-sent after the
    /// window changed shape keeps every earlier answer.
    pub map_facing_hidden: [MapHiddenSlot; MAP_HIDDEN_SLOTS],

    pub map_facing_fade: std::sync::OnceLock<Option<MapFacingFade>>,
    /// The map scene this picture is drawn on, when the session displays one.
    /// It is drawn **under** the actors: the same paint order, with the map at
    /// `model_index` 0 and every actor offset past it.
    pub map: Option<MapPlacement>,
    pub placements: Vec<ScenePlacement>,
    /// One reusable `ScenePose` per placement that resolved one, indexed by
    /// [`ScenePlacement::pose`]. It lives in the frame-buffer set, so a picture
    /// reuses the previous picture's buffers instead of allocating its own.
    pub poses: lycoris_render::published::PublishedPoses,
    pub overlay: OverlayPlan,
    pub dissolve: Option<lycoris_engine::fade::DissolveFrame>,
    pub battle_in: Option<lycoris_engine::combat::presentation::BattleInFrame>,
    pub myopia: Option<lycoris_engine::combat::myopia::MyopiaFrame>,
    pub mosaics: Vec<lycoris_engine::tail_effects::MosaicDraw>,
    /// Keep this picture for the next to sample (a strip may sample the
    /// frame on display then).
    pub kh2_frame_history: bool,
    /// The live light glare and light flare state.
    pub light_filters: Option<lycoris_engine::world::background_environment::LightSnapshot>,
    /// Exclusive milliseconds the preparation stage spent on this packet.
    pub preparation_ms: f64,
    /// Placements still waiting for the loading service.
    pub buffering: usize,
    pub diagnostics: Vec<String>,
}

/// One prepared list kept through the following paint. Its frame-buffer
/// set is returned even when a runtime retires before that Draw is submitted.
pub(crate) struct RetainedPicture {
    pub packet: Option<FramePacket>,
    sets: Arc<FrameBufferSets>,
}
impl RetainedPicture {
    pub fn new(packet: FramePacket, sets: Arc<FrameBufferSets>) -> Self {
        Self {
            packet: Some(packet),
            sets,
        }
    }
}
impl Drop for RetainedPicture {
    fn drop(&mut self) {
        if let Some(packet) = self.packet.take() {
            self.sets.release(packet);
        }
    }
}

impl Default for FramePacket {
    fn default() -> Self {
        Self {
            ordered_presentation: false,
            global_visual: Default::default(),
            prepared_identity: [0; 32],
            prepared_scene: Arc::default(),
            tick: Tick(0),
            generation: SessionGeneration(0),
            epoch: 0,
            selection: SelectionBasis::WallClock,
            layout: 0,
            layout_reused: false,
            content: 0,
            particle_content: 0,
            camera: CameraPlan {
                position: [0.0; 3],
                target: [0.0; 3],
                fov: 0.0,
                widescreen: false,
                frame: None,
                script_camera: false,
                event_framing: false,
                selected: None,
                focus: lycoris_engine::depth_of_field::FocusDepthState::off(),
            },
            map_facing_hidden: Default::default(),
            map_facing_fade: std::sync::OnceLock::new(),
            map: None,
            placements: Vec::new(),
            poses: lycoris_render::published::PublishedPoses::default(),
            overlay: OverlayPlan::default(),
            dissolve: None,
            battle_in: None,
            myopia: None,
            mosaics: Vec::new(),
            kh2_frame_history: false,
            light_filters: None,
            preparation_ms: 0.0,
            buffering: 0,
            diagnostics: Vec::new(),
        }
    }
}

impl FramePacket {
    /// Clear for reuse without releasing the allocations. This is what makes a
    /// frame-buffer set *reusable*: the `Vec`s keep their capacity across the
    /// whole session, so preparation allocates once rather than per picture.
    pub fn reset(&mut self) {
        // Releasing the map reference here is what lets the loading service
        // evict a map no picture is drawn on any more: the packet held the only
        // other `Arc`.
        self.map = None;
        // The facing gate is a function of this picture's map and camera, and
        // both are about to be replaced.
        self.map_facing_hidden = Default::default();
        self.map_facing_fade = std::sync::OnceLock::new();
        self.placements.clear();
        // Rewound, never dropped: the poses are the picture's largest per-tick
        // buffers and the reason this set exists.
        self.poses.begin();
        self.layout_reused = false;
        self.content = 0;
        self.particle_content = 0;
        self.diagnostics.clear();
        self.overlay.open_windows.clear();
        self.overlay.fade = [None; 3];
        self.dissolve = None;
        self.battle_in = None;
        self.myopia = None;
        self.mosaics.clear();
        self.kh2_frame_history = false;
        self.overlay.script_sprites.clear();
        self.overlay.unresolved_message_commands = 0;
        self.overlay.message = None;
        self.overlay.camp_menu = None;
        self.overlay.camp_presentation = None;
        self.overlay.battle_windows = None;
        self.overlay.debug_text = lycoris_engine::debug_text::DebugTextState::default();
        self.overlay.in_game_pause = None;
        #[cfg(feature = "step2-debug")]
        {
            self.overlay.debug_menu = None;
            self.overlay.debug_free_camera = None;
        }
        self.camera.frame = None;
        self.buffering = 0;
        self.preparation_ms = 0.0;
    }

    /// The identity a layout generation is derived from — the ordered
    /// `(model index, disk, tree segment)` of every placement that resolved —
    /// written into a buffer the caller keeps, so building it allocates
    /// nothing per picture.
    pub fn write_layout_key(&self, out: &mut Vec<LayoutEntry>) {
        out.clear();
        // The map is part of the topology and comes first, exactly as it comes
        // first in the paint order: a picture that gained, lost or replaced its
        // map is a different scene and must not keep the previous generation's
        // uploaded geometry. Its "tree segment" slot carries the preparation
        // revision, so the same map re-prepared at another day frame replaces
        // the generation too.
        if let Some(map) = &self.map {
            out.push((
                crate::map_view::MAP_MODEL_INDEX,
                map.disk,
                None,
                map.revision as usize,
            ));
        }
        for placement in &self.placements {
            if placement.package.is_none() {
                continue;
            }
            out.push((
                placement.model_index,
                placement.disk.map_or(u32::MAX, |disk| disk.0),
                placement.selector,
                placement.tree_segment,
            ));
        }
        #[cfg(feature = "step2-debug")]
        if self.overlay.debug_free_camera.is_some() {
            out.push((crate::debug_free_camera::MODEL_INDEX, u32::MAX, None, 0));
        }
    }

    /// [`Self::content`]'s value for the placements this packet now holds.
    ///
    /// FNV-1a over the composed root of every resolved placement and the frame
    /// each published pose was sampled at, in placement order. Floats enter as
    /// **bit patterns**, the same rule `TickSnapshot::digest` states: a picture
    /// whose actor moved by a signed zero is a different picture.
    pub fn content_word(&self) -> u64 {
        const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        let mut hash = OFFSET;
        let mut fold = |value: u32| {
            for byte in value.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(PRIME);
            }
        };
        if self
            .global_visual
            .persistence
            .is_some_and(|state| state.alpha_cap_enabled)
        {
            // An alpha-cap-only change rewrites polygon alpha even when
            // every pose and placement remains identical.
            fold(0x059d_353f);
        }

        if let Some(map) = &self.map {
            for &(node, alpha) in &map.object_alphas {
                fold(node as u32);
                fold(alpha.to_bits());
            }
            for row in &map.object_rates {
                fold(0x4d00_0000 | row.node as u32);
                for lane in row.colour {
                    fold(lane.to_bits());
                }
                fold(row.visibility.map_or(u32::MAX, f32::to_bits));
                for lane in row.scale.unwrap_or([f32::NAN; 3]) {
                    fold(lane.to_bits());
                }
            }
            if map.object_registration != 0 {
                fold(map.object_registration as u32);
                fold((map.object_registration >> 32) as u32);
            }
            if let Some(flags) = map.renderer_constructor_flags_59d {
                fold(0x59d0_0000 | u32::from(flags));
            }
            fold(map.pose_digest as u32);
            fold((map.pose_digest >> 32) as u32);
            fold(u32::from(map.display_visible));
            // Only folded once it has left the constructor's one, so an
            // unaffected fixture's digest is untouched by the field's arrival.
            if map.colour_rate != [1.0; 4] {
                for lane in map.colour_rate {
                    fold(lane.to_bits());
                }
            }
            // Coefficients and colour are camera-uniform inputs and do not
            // rewrite geometry. The prepared threshold and, for a finite
            // threshold, the game camera do: the worker classifies each
            // transformed object sphere and writes FLAG_FOGGED accordingly.
            if let Some(fog) = map.fog.filter(|fog| fog.enabled) {
                fold(1);
                fold(u32::from(fog.always));
                match fog.threshold {
                    Some(threshold) => {
                        fold(1);
                        fold(threshold.to_bits());
                    }
                    None => fold(0),
                }
                if !fog.always {
                    match self.camera.frame.as_ref() {
                        None => fold(u32::MAX),
                        Some(frame) => {
                            for value in frame.world.iter().flatten() {
                                fold(value.to_bits());
                            }
                            for value in
                                frame.viewport_290.iter().chain(&frame.viewport_2a0).chain([
                                    &frame.scale_254,
                                    &frame.scale_258,
                                    &frame.angle_260,
                                    &frame.ratio_27c,
                                ])
                            {
                                fold(value.to_bits());
                            }
                            fold(u32::from(frame.flag_3dd));
                        }
                    }
                }
            }
            fold(map.hidden_nodes.len() as u32);
            for (tree, node) in &map.hidden_nodes {
                fold(*tree as u32);
                fold(*node);
            }
            fold(map.lod_hidden.len() as u32);
            for node in &map.lod_hidden {
                fold(*node);
            }
            let lights = map
                .lights()
                .map_or(0, crate::materials::LightBindings::shading_digest);
            fold(lights as u32);
            fold((lights >> 32) as u32);
        }
        for placement in &self.placements {
            if placement.package.is_none() {
                continue;
            }
            fold(placement.model_index);
            if placement.object_registration != 0 {
                fold(placement.object_registration as u32);
                fold((placement.object_registration >> 32) as u32);
            }
            fold(u32::from(placement.visible));
            fold(match placement.model_camera_binding {
                None => 0,
                Some(lycoris_engine::session::ModelCameraBinding::Attached) => 1,
                Some(lycoris_engine::session::ModelCameraBinding::Inherited) => 2,
            });
            for row in placement.root.world {
                for value in row {
                    fold(value.to_bits());
                }
            }
            fold(u32::from(placement.pose.is_some()));
            fold(placement.pose_word as u32);
            fold((placement.pose_word >> 32) as u32);
            if placement.colour_rate != [1.0; 4] {
                for lane in placement.colour_rate {
                    fold(lane.to_bits());
                }
            }
            if placement.shadow_colour_rate != [1.0; 4] {
                for lane in placement.shadow_colour_rate {
                    fold(lane.to_bits());
                }
            }
        }
        #[cfg(feature = "step2-debug")]
        if let Some(camera) = self.overlay.debug_free_camera.as_ref() {
            fold(crate::debug_free_camera::MODEL_INDEX);
            for value in camera
                .marker_position
                .into_iter()
                .chain(camera.marker_quaternion)
            {
                fold(value.to_bits());
            }
            fold(camera.marker_alpha.to_bits());
        }
        // The tick's particles, which are drawn from the same buffers as the
        // placements and change on ticks where nothing else does.
        fold(self.particle_content as u32);
        fold((self.particle_content >> 32) as u32);
        hash
    }
}

/// The layout generation over the placement set, and how often it was reused.
///
/// Compatible layouts are reused across visibility changes; a generation is
/// replaced when topology, ordering or ownership changes. The key is
/// [`FramePacket::layout_key`] — the ordered `(model index, disk, tree segment)`
/// of every placement that resolved — so a picture in which only a pose, a
/// placement or a visibility flag moved keeps its generation, and a picture
/// that gained, lost or reordered an actor gets a new one.
///
/// It is a type rather than two fields on the worker so the rule is testable
/// without a thread, a mailbox or a device.
#[derive(Debug, Default)]
pub struct LayoutTracker {
    generation: u64,
    key: Vec<LayoutEntry>,
    reused: u64,
    replaced: u64,
}

pub type LayoutEntry = (u32, u32, Option<u8>, usize);

impl LayoutTracker {
    /// The generation this key belongs to, and whether it reused the previous
    /// one. The first observation is a replacement: there was no layout before
    /// it.
    pub fn observe(&mut self, key: &[LayoutEntry]) -> (u64, bool) {
        if self.generation != 0 && self.key == key {
            self.reused = self.reused.saturating_add(1);
            return (self.generation, true);
        }
        self.key.clear();
        self.key.extend_from_slice(key);
        self.generation = self.generation.saturating_add(1);
        self.replaced = self.replaced.saturating_add(1);
        (self.generation, false)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn reused(&self) -> u64 {
        self.reused
    }

    pub fn replaced(&self) -> u64 {
        self.replaced
    }

    /// Share of observed pictures that kept the previous picture's generation.
    /// `None` before the first observation, which is not a rate of zero.
    pub fn reuse_rate(&self) -> Option<f64> {
        let total = self.reused.checked_add(self.replaced)?;
        (total != 0).then(|| self.reused as f64 / total as f64)
    }
}

/// Three reusable frame-buffer sets, with explicit retirement.
///
/// A set is *acquired* by the picture worker, *filled*, handed to
/// presentation, and *released* only after the GPU work that reads it has been
/// submitted; release is a call and not a `Drop` so that ownership point is
/// deterministic.
pub struct FrameBufferSets {
    free: Mutex<Vec<FramePacket>>,
    signal: Condvar,
    total: usize,
    stalls: Mutex<u64>,
}

impl FrameBufferSets {
    pub fn new(total: usize) -> Self {
        let total = total.max(1);
        let mut free = Vec::new();
        for _ in 0..total {
            free.push(FramePacket::default());
        }
        Self {
            free: Mutex::new(free),
            signal: Condvar::new(),
            total,
            stalls: Mutex::new(0),
        }
    }

    #[allow(dead_code)]
    pub fn total(&self) -> usize {
        self.total
    }

    /// Take a free set, or report that none is free. A caller that gets `None`
    /// is in explicit backpressure and must say so; it must not allocate a
    /// fourth set, because the count is the bound.
    pub fn acquire(&self) -> Option<FramePacket> {
        let Ok(mut free) = self.free.lock() else {
            return None;
        };
        match free.pop() {
            Some(mut packet) => {
                packet.reset();
                Some(packet)
            }
            None => {
                if let Ok(mut stalls) = self.stalls.lock() {
                    *stalls = stalls.saturating_add(1);
                }
                None
            }
        }
    }

    /// Give a set back. Called after submission, never from a destructor.
    pub fn release(&self, packet: FramePacket) {
        if let Ok(mut free) = self.free.lock()
            && free.len() < self.total
        {
            free.push(packet);
        }
        self.signal.notify_all();
    }

    pub fn free_sets(&self) -> usize {
        self.free.lock().map(|free| free.len()).unwrap_or_default()
    }

    pub fn stalls(&self) -> u64 {
        self.stalls.lock().map(|stalls| *stalls).unwrap_or_default()
    }
}

/// Two pending pictures within the three frame-buffer sets. The worker can
/// prepare the next tick while the due picture waits for collection. Collection
/// still selects the newest due picture and explicitly counts older due ones.
pub struct PacketSlot {
    inner: Mutex<PendingPictures>,
    /// Signalled when the presenter collects, so the picture worker learns of
    /// it at once instead of on its next poll. The worker has a whole tick to
    /// prepare the next picture and it needs nearly all of it: a poll interval
    /// spent here comes straight off that budget, and when it overruns the
    /// picture falls a tick late and the swap interval doubles.
    collected: Condvar,
    dropped: Mutex<u64>,
    sets: Arc<FrameBufferSets>,
    clock: Option<CollectionClock>,
}

#[derive(Clone, Copy)]
enum CollectionEligibility {
    Deadline(Instant),
    AtMost { epoch: u64, tick: Tick },
    Exact { epoch: u64, tick: Tick },
}

/// The worker and presenter share one filtered timeline. Its mutex is never
/// touched by the audio callback; both readers defer on contention.
pub type SharedTimeline = Arc<Mutex<Box<dyn AudioTimeline>>>;

struct CollectionClock {
    audio: SharedTimeline,
    simulation: Arc<Mutex<crate::simulation_worker::SimulationStatus>>,
    selector: PictureSelector,
}

/// The one explicitly held picture that may be shown independently of the
/// audio clock.
///
/// [`crate::simulation_worker::Worker`] publishes the hold only after the Run
/// has produced this tick and stops before executing another Run; the held
/// tick must still be the simulation's current tick. A first-picture hold
/// requires the worker's live epoch/tick confirmation or a matching republished
/// boundary record, which breaks the circular wait (held audio cannot earn the
/// next tick while the worker waits for this picture) without advancing the
/// audio clock. An older confirmation at the same numeric tick does not count
/// for a new epoch. Transition endpoints keep the ordinary audio gate, so the fade
/// pictures still due before them are not discarded.
pub(crate) fn held_picture_admission_tick(
    status: &crate::simulation_worker::SimulationStatus,
) -> Option<Tick> {
    let capture = status
        .capture_hold_pending
        .filter(|pending| *pending == status.tick);
    capture.or_else(|| {
        status.first_picture_pending.filter(|pending| {
            *pending == status.tick
                && (status.first_picture_admission == Some((status.epoch, *pending))
                    || status.boundary_reports.last().is_some_and(|boundary| {
                        boundary.epoch == status.epoch && boundary.target == pending.0
                    }))
        })
    })
}

const PENDING_PICTURES: usize = 2;

struct PendingPictures {
    epoch: Option<u64>,
    packets: std::collections::VecDeque<(FramePacket, Instant)>,
}

pub struct AheadPacket {
    packet: Option<FramePacket>,
    due_at: Instant,
    sets: Arc<FrameBufferSets>,
}

impl AheadPacket {
    pub fn packet(&self) -> Option<&FramePacket> {
        self.packet.as_ref()
    }

    fn take(&mut self) -> Option<FramePacket> {
        self.packet.take()
    }
}

impl Drop for AheadPacket {
    fn drop(&mut self) {
        if let Some(packet) = self.packet.take() {
            self.sets.release(packet);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AheadReadiness {
    Due,
    Waiting,
    Restore,
    Discard,
}

fn next_staging_tick(
    phase: &PlaybackPhase,
    epoch: u64,
    after: Option<(u64, Tick)>,
    eligible: Tick,
    held: Option<Tick>,
) -> Option<Tick> {
    if !matches!(phase, PlaybackPhase::Playing) || held.is_some() {
        return None;
    }
    let (painted_epoch, painted) = after?;
    if painted_epoch != epoch {
        return None;
    }
    let next = Tick(painted.0.checked_add(1)?);
    (next.0 <= eligible.0.saturating_add(1)).then_some(next)
}

impl PacketSlot {
    pub fn new(sets: Arc<FrameBufferSets>) -> Self {
        Self {
            inner: Mutex::new(PendingPictures {
                epoch: None,
                packets: std::collections::VecDeque::with_capacity(PENDING_PICTURES),
            }),
            collected: Condvar::new(),
            dropped: Mutex::new(0),
            sets,
            clock: None,
        }
    }

    pub fn with_clock(
        sets: Arc<FrameBufferSets>,
        audio: SharedTimeline,
        simulation: Arc<Mutex<crate::simulation_worker::SimulationStatus>>,
        selector: PictureSelector,
    ) -> Self {
        let mut slot = Self::new(sets);
        slot.clock = Some(CollectionClock {
            audio,
            simulation,
            selector,
        });
        slot
    }

    /// Publish without replacing a pending picture. On capacity, stale epoch,
    /// or poisoned lock, return ownership to the producer for retry/retirement.
    ///
    /// `due_at` is what makes preparing ahead safe. The picture worker prepares
    /// the tick after the due one, so the packet is in this slot a whole
    /// tick before any frame may show it; the deadline is when the picture
    /// itself falls due, computed from the same audio position
    /// [`PictureSelector::eligible`] read, and [`Self::take`] hands nothing out
    /// before it. Outside an explicit current capture hold, no frame shows a
    /// tick the audio clock has not reached. The hold is the bounded exception:
    /// it stopped simulation on the exact picture the host requested, and the
    /// host must paint that picture to release it.
    #[must_use]
    pub fn publish(&self, packet: FramePacket, due_at: Instant) -> Option<FramePacket> {
        let Ok(mut slot) = self.inner.lock() else {
            return Some(packet);
        };
        if slot.epoch.is_some_and(|epoch| packet.epoch < epoch) {
            return Some(packet);
        }
        if slot.epoch != Some(packet.epoch) {
            self.retire_pending(&mut slot);
            slot.epoch = Some(packet.epoch);
        }
        if slot.packets.len() == PENDING_PICTURES {
            return Some(packet);
        }
        slot.packets.push_back((packet, due_at));
        None
    }

    /// Retire earlier epochs and refresh every held tick's own deadline.
    ///
    /// The deadline is a prediction of when the audio clock reaches that tick,
    /// and the picture worker re-reads that clock many times a tick. Refreshing
    /// keeps the prediction from ever being more than one of its own loop
    /// iterations old.
    /// Returns whether the producer can publish another picture.
    pub fn refresh_due(&self, epoch: u64, mut due_at: impl FnMut(Tick) -> Instant) -> bool {
        let Ok(mut slot) = self.inner.lock() else {
            return false;
        };
        if slot.epoch.is_some_and(|current| epoch < current) {
            return false;
        }
        if slot.epoch != Some(epoch) {
            self.retire_pending(&mut slot);
            slot.epoch = Some(epoch);
        }
        for (packet, held) in &mut slot.packets {
            *held = due_at(packet.tick);
        }
        slot.packets.len() < PENDING_PICTURES
    }

    /// Free the bounded packet capacity for one exact held picture.
    ///
    /// While the simulation is held at `tick`, every other packet in this
    /// epoch is an older prepared picture. Keeping both pending positions full
    /// with those predecessors would prevent the exact tick from ever being
    /// prepared, while collection deliberately refuses to treat either as the
    /// held target. Retiring them here is the same supersession that collecting
    /// the exact tick would perform a moment later.
    pub fn refresh_for_held_picture(&self, epoch: u64, tick: Tick) -> bool {
        let Ok(mut slot) = self.inner.lock() else {
            return false;
        };
        if slot.epoch.is_some_and(|current| epoch < current) {
            return false;
        }
        if slot.epoch != Some(epoch) {
            self.retire_pending(&mut slot);
            slot.epoch = Some(epoch);
        }
        let mut index = 0;
        while index < slot.packets.len() {
            if slot.packets[index].0.ordered_presentation && slot.packets[index].0.tick.0 <= tick.0
            {
                slot.packets[index].1 = Instant::now();
                index += 1;
            } else if slot.packets[index].0.tick != tick {
                if let Some((packet, _)) = slot.packets.remove(index) {
                    self.discard(packet);
                }
            } else {
                slot.packets[index].1 = Instant::now();
                index += 1;
            }
        }
        slot.packets.len() < PENDING_PICTURES
    }

    fn retire_pending(&self, slot: &mut PendingPictures) {
        for (packet, _) in slot.packets.drain(..) {
            self.discard(packet);
        }
    }

    /// An explicitly superseded or stale prepared picture returns its set.
    pub fn discard(&self, packet: FramePacket) {
        if let Ok(mut dropped) = self.dropped.lock() {
            *dropped = dropped.saturating_add(1);
        }
        self.sets.release(packet);
    }

    /// Return an ordinary event packet's buffers while a movie owns the
    /// surface. Keep every event paint hold intact, including a transition
    /// armed concurrently with this collection.
    pub fn discard_due_unheld_picture(&self) -> bool {
        let Some(clock) = &self.clock else {
            let Some(packet) = self.take() else {
                return false;
            };
            self.discard(packet);
            return true;
        };
        let Ok(status) = clock.simulation.try_lock() else {
            return false;
        };
        if status.first_picture_pending.is_some()
            || status.capture_hold_pending.is_some()
            || status.transition_picture_pending.is_some()
        {
            return false;
        }
        let Ok(audio) = clock.audio.try_lock() else {
            return false;
        };
        let position = audio
            .position_frames()
            .map(|frames| (frames, audio.sample_rate()));
        let (tick, _) = clock.selector.eligible(position, status.active_nanos);
        // Keep the status guard through collection. The producer cannot arm a
        // hold and publish its packet between the check and taking a packet.
        let packet = self.take_matching(CollectionEligibility::AtMost {
            epoch: status.epoch,
            tick,
        });
        drop(audio);
        drop(status);
        let Some(packet) = packet else {
            return false;
        };
        self.discard(packet);
        true
    }

    /// Collect the picture, if its tick is due. A packet that is not yet due
    /// stays here and the caller records a redraw: nothing new was owed.
    pub fn take(&self) -> Option<FramePacket> {
        let eligibility = if let Some(clock) = &self.clock {
            let Ok(status) = clock.simulation.try_lock() else {
                gate_miss::note(GateMiss::SimulationLock);
                return None;
            };
            let (epoch, active_nanos) = (status.epoch, status.active_nanos);
            if let Some(tick) = held_picture_admission_tick(&status) {
                // Keep the status lock through collection. Expiry and transport
                // changes clear the hold through this same lock, so neither can
                // land between validation and taking a future-to-audio packet.
                return self.take_matching(CollectionEligibility::Exact { epoch, tick });
            }
            drop(status);
            let Ok(audio) = clock.audio.try_lock() else {
                gate_miss::note(GateMiss::AudioLock);
                return None;
            };
            let position = audio
                .position_frames()
                .map(|frames| (frames, audio.sample_rate()));
            let (tick, _) = clock.selector.eligible(position, active_nanos);
            CollectionEligibility::AtMost { epoch, tick }
        } else {
            CollectionEligibility::Deadline(Instant::now())
        };
        self.take_matching(eligibility)
    }

    /// The newest packet a fresh [`Self::take`] may collect right now.
    ///
    /// This is a scheduling hint for the diagnostic window pacer. It reads the
    /// same audio timeline, simulation status, packet deadlines and explicit
    /// hold rule as collection, but takes no ownership. The subsequent
    /// [`Self::take`] re-reads all of them, so a transport or epoch change
    /// between this hint and the redraw cannot admit an old or future packet.
    pub fn newest_due_tick(&self) -> Option<(u64, Tick)> {
        let eligibility = self.collection_eligibility()?;
        // This is only a wake hint. Never block the window thread behind the
        // producer; actual collection keeps its ordinary authoritative lock.
        let Ok(slot) = self.inner.try_lock() else {
            gate_miss::note(GateMiss::SlotLock);
            return None;
        };
        if let Some((packet, due)) = slot.packets.front()
            && packet.ordered_presentation
        {
            let eligible = match eligibility {
                CollectionEligibility::Exact { epoch, tick } => {
                    packet.epoch == epoch && packet.tick.0 <= tick.0
                }
                _ => eligibility.matches(packet, *due),
            };
            if !eligible {
                note_nothing_due(&slot.packets, eligibility);
            }
            return eligible.then_some((packet.epoch, packet.tick));
        }
        let newest = slot
            .packets
            .iter()
            .filter(|(packet, due)| eligibility.matches(packet, *due))
            .max_by_key(|(packet, _)| packet.tick.0)
            .map(|(packet, _)| (packet.epoch, packet.tick));
        if newest.is_none() {
            note_nothing_due(&slot.packets, eligibility);
        }
        newest
    }

    /// Remove exactly the successor of the last painted tick for default-off
    /// offscreen GPU preparation. It may be one tick beyond the tick the audio
    /// has made due, but it is not displayable until
    /// [`Self::ahead_readiness`] returns [`AheadReadiness::Due`].
    /// Paused playback and explicit first/capture holds keep the
    /// synchronous path.
    pub fn take_next_for_stage(&self, after: Option<(u64, Tick)>) -> Option<AheadPacket> {
        let clock = self.clock.as_ref()?;
        let status = clock.simulation.try_lock().ok()?;
        let epoch = status.epoch;
        let active_nanos = status.active_nanos;
        let held = held_picture_admission_tick(&status);
        let phase = status.phase.clone();
        drop(status);
        let audio = clock.audio.try_lock().ok()?;
        let position = audio
            .position_frames()
            .map(|frames| (frames, audio.sample_rate()));
        let (eligible, _) = clock.selector.eligible(position, active_nanos);
        drop(audio);
        let wanted = next_staging_tick(&phase, epoch, after, eligible, held)?;
        let mut slot = self.inner.try_lock().ok()?;
        let selected = slot
            .packets
            .iter()
            .position(|(packet, _)| packet.epoch == epoch && packet.tick == wanted)?;
        let (packet, due_at) = slot.packets.remove(selected)?;
        drop(slot);
        self.collected.notify_all();
        Some(AheadPacket {
            packet: Some(packet),
            due_at,
            sets: Arc::clone(&self.sets),
        })
    }

    /// Recheck a staged packet against the authoritative transport and audio
    /// clocks. `Restore` distinguishes a pause/stop from an ordinary
    /// not-yet-due picture, so lookahead never strands a packet outside the
    /// canonical mailbox while transport is no longer advancing it.
    pub fn ahead_readiness(&self, ahead: &AheadPacket) -> AheadReadiness {
        if !Arc::ptr_eq(&self.sets, &ahead.sets) {
            gate_miss::note(GateMiss::Discard);
            return AheadReadiness::Discard;
        }
        let Some(clock) = &self.clock else {
            return if Instant::now() >= ahead.due_at {
                AheadReadiness::Due
            } else {
                AheadReadiness::Waiting
            };
        };
        let Ok(status) = clock.simulation.try_lock() else {
            gate_miss::note(GateMiss::SimulationLock);
            return AheadReadiness::Waiting;
        };
        let Some(packet) = ahead.packet() else {
            gate_miss::note(GateMiss::Discard);
            return AheadReadiness::Discard;
        };
        if status.epoch != packet.epoch {
            gate_miss::note(GateMiss::Discard);
            return AheadReadiness::Discard;
        }
        let active_nanos = status.active_nanos;
        if held_picture_admission_tick(&status).is_some() {
            // First-picture and post-egui capture holds stay on the
            // synchronous exact path. It handles both showing the held picture
            // early and the acknowledgement that releases the hold.
            gate_miss::note(GateMiss::Restore);
            return AheadReadiness::Restore;
        }
        if !matches!(
            status.phase,
            PlaybackPhase::Playing | PlaybackPhase::Completed
        ) {
            gate_miss::note(GateMiss::Restore);
            return AheadReadiness::Restore;
        }
        drop(status);
        let Ok(audio) = clock.audio.try_lock() else {
            gate_miss::note(GateMiss::AudioLock);
            return AheadReadiness::Waiting;
        };
        let position = audio
            .position_frames()
            .map(|frames| (frames, audio.sample_rate()));
        let (tick, _) = clock.selector.eligible(position, active_nanos);
        if packet.tick.0 <= tick.0 {
            AheadReadiness::Due
        } else {
            gate_miss::note(GateMiss::NotDue {
                tick: packet.tick.0,
                eligible: Some(tick.0),
            });
            AheadReadiness::Waiting
        }
    }

    /// Return an ahead packet when offscreen preparation could not complete, so
    /// the ordinary canonical presenter remains the fallback.
    pub fn restore_ahead(&self, mut ahead: AheadPacket) {
        // A presenter can outlive the runtime that produced this packet. A
        // replacement runtime has its own three-set pool; never insert or
        // recycle the old packet through that new pool.
        if !Arc::ptr_eq(&self.sets, &ahead.sets) {
            return;
        }
        let Some(epoch) = ahead.packet().map(|packet| packet.epoch) else {
            return;
        };
        // Status before the mailbox, the order collection takes them in, so
        // a hold cannot form between reading it and choosing what to retire.
        let status = self.clock.as_ref().map(|clock| {
            clock
                .simulation
                .lock()
                .unwrap_or_else(|error| error.into_inner())
        });
        let held = status
            .as_deref()
            .filter(|status| status.epoch == epoch)
            .and_then(held_picture_admission_tick);
        let Ok(mut slot) = self.inner.lock() else {
            return;
        };
        if slot.epoch != Some(epoch) {
            return;
        }
        let due_at = ahead.due_at;
        let Some(packet) = ahead.take() else {
            return;
        };
        // A first-picture or capture hold collects exactly its tick and
        // supersedes every other packet of its epoch, as
        // `refresh_for_held_picture` does for the producer. The returned
        // packet is older than the hold, so it goes. Retiring the newest
        // instead dropped the held picture itself, and a state save then
        // waited for a picture that never came.
        if let Some(tick) = held
            && packet.tick != tick
            && !packet.ordered_presentation
        {
            drop(slot);
            drop(status);
            self.discard(packet);
            return;
        }
        slot.packets.push_back((packet, due_at));
        slot.packets
            .make_contiguous()
            .sort_by_key(|(packet, _)| packet.tick.0);
        let retired = if slot.packets.len() > PENDING_PICTURES {
            match held {
                Some(tick) => slot
                    .packets
                    .iter()
                    .position(|(packet, _)| packet.tick != tick)
                    .and_then(|index| slot.packets.remove(index)),
                None => slot.packets.pop_back(),
            }
        } else {
            None
        };
        drop(slot);
        drop(status);
        if let Some((packet, _)) = retired {
            self.discard(packet);
        }
    }

    fn collection_eligibility(&self) -> Option<CollectionEligibility> {
        let now = Instant::now();
        let Some(clock) = &self.clock else {
            return Some(CollectionEligibility::Deadline(now));
        };
        let Ok(status) = clock.simulation.try_lock() else {
            gate_miss::note(GateMiss::SimulationLock);
            return None;
        };
        let (epoch, active_nanos) = (status.epoch, status.active_nanos);
        if let Some(tick) = held_picture_admission_tick(&status) {
            return Some(CollectionEligibility::Exact { epoch, tick });
        }
        drop(status);
        let Ok(audio) = clock.audio.try_lock() else {
            gate_miss::note(GateMiss::AudioLock);
            return None;
        };
        let position = audio
            .position_frames()
            .map(|frames| (frames, audio.sample_rate()));
        let (tick, _) = clock.selector.eligible(position, active_nanos);
        Some(CollectionEligibility::AtMost { epoch, tick })
    }

    /// How many ticks the clock that admits pictures is past `tick`: zero for
    /// a picture shown as it falls due. `None` under a hold that names its own
    /// picture, in another epoch, or when a lock is busy; this never waits.
    #[must_use]
    pub fn ticks_past(&self, epoch: u64, tick: u64) -> Option<u64> {
        match self.collection_eligibility()? {
            CollectionEligibility::AtMost {
                epoch: current,
                tick: eligible,
            } if current == epoch => Some(eligible.0.saturating_sub(tick)),
            _ => None,
        }
    }

    fn take_matching(&self, eligibility: CollectionEligibility) -> Option<FramePacket> {
        let mut slot = self.inner.lock().ok()?;
        if slot
            .packets
            .front()
            .is_some_and(|(packet, _)| packet.ordered_presentation)
        {
            let (packet, due) = slot.packets.front()?;
            let eligible = match eligibility {
                CollectionEligibility::Exact { epoch, tick } => {
                    packet.epoch == epoch && packet.tick.0 <= tick.0
                }
                _ => eligibility.matches(packet, *due),
            };
            if !eligible {
                note_nothing_due(&slot.packets, eligibility);
                return None;
            }
            let (packet, _) = slot.packets.pop_front()?;
            drop(slot);
            self.collected.notify_all();
            return Some(packet);
        }
        let Some(selected) = slot
            .packets
            .iter()
            .enumerate()
            .filter(|(_, (packet, due))| eligibility.matches(packet, *due))
            .max_by_key(|(_, (packet, _))| packet.tick.0)
            .map(|(index, _)| index)
        else {
            note_nothing_due(&slot.packets, eligibility);
            return None;
        };
        let (taken, _) = slot.packets.remove(selected)?;
        let mut index = 0;
        while index < slot.packets.len() {
            let superseded = if matches!(eligibility, CollectionEligibility::Exact { .. }) {
                slot.packets[index].0.epoch == taken.epoch
                    && slot.packets[index].0.tick.0 <= taken.tick.0
            } else {
                eligibility.matches(&slot.packets[index].0, slot.packets[index].1)
                    && slot.packets[index].0.tick.0 <= taken.tick.0
            };
            if superseded {
                if let Some((superseded, _)) = slot.packets.remove(index) {
                    self.discard(superseded);
                }
            } else {
                index += 1;
            }
        }
        drop(slot);
        self.collected.notify_all();
        Some(taken)
    }

    /// Block until either of the two pending positions is free or timeout.
    pub fn wait_until_capacity(&self, timeout: Duration) {
        let Ok(slot) = self.inner.lock() else {
            return;
        };
        let _ = self
            .collected
            .wait_timeout_while(slot, timeout, |slot| slot.packets.len() == PENDING_PICTURES);
    }

    /// Pictures prepared and superseded before the main thread collected them.
    pub fn dropped(&self) -> u64 {
        self.dropped.lock().map(|value| *value).unwrap_or_default()
    }

    pub fn sets(&self) -> &Arc<FrameBufferSets> {
        &self.sets
    }
}

/// Why the last packet-gate reading on this thread showed nothing, for the
/// cadence probe's redraw rows. Written only while the probe is on; nothing
/// in presentation reads it.
pub mod gate_miss {
    use std::cell::Cell;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum GateMiss {
        #[default]
        Unknown,
        SimulationLock,
        AudioLock,
        SlotLock,
        Empty,
        OtherEpoch,
        /// The oldest waiting picture and the newest tick the clock allows.
        NotDue {
            tick: u64,
            eligible: Option<u64>,
        },
        Restore,
        Discard,
    }

    impl GateMiss {
        pub fn code(self) -> &'static str {
            match self {
                Self::Unknown => "none",
                Self::SimulationLock => "sim_lock",
                Self::AudioLock => "audio_lock",
                Self::SlotLock => "slot_lock",
                Self::Empty => "empty",
                Self::OtherEpoch => "other_epoch",
                Self::NotDue { .. } => "not_due",
                Self::Restore => "restore",
                Self::Discard => "discard",
            }
        }

        /// `tick>eligible` for a picture not yet due, else `-`.
        pub fn detail(self) -> String {
            match self {
                Self::NotDue { tick, eligible } => format!(
                    "{tick}>{}",
                    eligible.map_or_else(|| "-".to_owned(), |eligible| eligible.to_string())
                ),
                _ => "-".to_owned(),
            }
        }

        /// A busy lock or a staged picture handed back is what kept the
        /// picture off screen, so a later reading in the same redraw does
        /// not replace it.
        fn sticky(self) -> bool {
            matches!(
                self,
                Self::SimulationLock
                    | Self::AudioLock
                    | Self::SlotLock
                    | Self::Restore
                    | Self::Discard
            )
        }
    }

    thread_local! {
        static LAST: Cell<GateMiss> = const { Cell::new(GateMiss::Unknown) };
    }

    pub(crate) fn note(miss: GateMiss) {
        if crate::metrics::cadence_probe::enabled() {
            LAST.with(|last| {
                if !last.get().sticky() {
                    last.set(miss);
                }
            });
        }
    }

    pub fn clear() {
        LAST.with(|last| last.set(GateMiss::Unknown));
    }

    pub fn take() -> GateMiss {
        LAST.with(|last| last.replace(GateMiss::Unknown))
    }
}

impl CollectionEligibility {
    fn matches(self, packet: &FramePacket, due: Instant) -> bool {
        match self {
            Self::Deadline(now) => due <= now,
            Self::AtMost { epoch, tick } => packet.epoch == epoch && packet.tick.0 <= tick.0,
            Self::Exact { epoch, tick } => packet.epoch == epoch && packet.tick == tick,
        }
    }

    fn tick(self) -> Option<u64> {
        match self {
            Self::Deadline(_) => None,
            Self::AtMost { tick, .. } | Self::Exact { tick, .. } => Some(tick.0),
        }
    }

    fn epoch(self) -> Option<u64> {
        match self {
            Self::Deadline(_) => None,
            Self::AtMost { epoch, .. } | Self::Exact { epoch, .. } => Some(epoch),
        }
    }
}

/// Record what the slot held when none of it could be shown.
fn note_nothing_due(
    packets: &std::collections::VecDeque<(FramePacket, Instant)>,
    eligibility: CollectionEligibility,
) {
    gate_miss::note(match packets.front() {
        None => GateMiss::Empty,
        Some((packet, _))
            if eligibility
                .epoch()
                .is_some_and(|epoch| epoch != packet.epoch) =>
        {
            GateMiss::OtherEpoch
        }
        Some((packet, _)) => GateMiss::NotDue {
            tick: packet.tick.0,
            eligible: eligibility.tick(),
        },
    });
}

impl Drop for PacketSlot {
    fn drop(&mut self) {
        if let Ok(slot) = self.inner.get_mut() {
            for (packet, _) in slot.packets.drain(..) {
                self.sets.release(packet);
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/playback/tests.rs"]
mod tests;

#[cfg(test)]
include!("../tests/unit/playback/helpers.rs");
