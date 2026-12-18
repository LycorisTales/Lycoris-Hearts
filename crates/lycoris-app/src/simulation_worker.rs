//! The one simulation worker. It owns the [`PlaybackSession`]
//! outright: the session is created on this thread (`Box<dyn AssetSource>` is
//! not `Send`), so no other thread can reach it. Display refresh never
//! advances scripts; transport carries no display value, and an epoch-tagged
//! preparation step opens the clock before the first Run.
//!
//! Engine ticks execute sequentially; nothing skips script execution or
//! invents completed ticks. Viewer playback keeps fixed-step debt and runs at
//! most [`FixedStepClock::MAX_DEBT_TICKS`] per batch, reporting saturation as
//! `Buffering`; interactive field sessions reanchor host time to the next tick
//! after a stall instead. A publication the bounded history refuses (its oldest
//! entry still held by a reader) is counted as `HistoryError::Leased`; the Run already executed.
#[path = "simulation_worker_title_reset.rs"]
mod title_reset;

use crate::movie_view::MovieBridge;
use crate::{
    audio_lane::AudioControl,
    bgm_bridge::{DriverActivity, NativeBgm},
    lycostate::SessionSnapshot,
    metrics::{RunStageRow, SimulationCalibration, Stage, StageSamples},
    playback::{MailboxRefusal, PlayRequest, PlaybackPhase, PreparationFacts, SnapshotMailbox},
};
use lycoris_audio::playback_service::SessionPublicationSender;
use lycoris_core::{SessionGeneration, Tick};
use lycoris_engine::{
    bgm_service::BgmDispatch,
    history::HistoryStats,
    session::{PlaybackSession, SessionState, TickRate},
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
/// grows.
pub const COMMAND_CAPACITY: usize = 64;
// Session construction and checkpoint copies need more stack in debug builds
// than the platform's default worker stack. Reserve it here so desktop launches
// behave the same way as launches from a shell with RUST_MIN_STACK configured.
const SIMULATION_STACK_BYTES: usize = 32 * 1024 * 1024;
const FIRST_PICTURE_TIMEOUT: Duration = Duration::from_secs(10);
// A cold restored picture may name the full field party, NPCs and effects at
// once and can take over ten seconds; keep a separate finite host budget
// without changing transition holds or executing extra Runs.
const RESTORED_PICTURE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long after its last frame showing the game picture the host still
/// counts as showing it. Picture holds time out only while the game is on
/// screen: Settings or a menu over the game stop their clocks, since no
/// picture can be painted then.
const HOST_FRAME_GRACE: Duration = Duration::from_millis(250);
/// Runs executed per iteration of the loop while [`PlayRequest::fast_forward`]
/// is in force. One checkpoint interval: long enough that the unpaced span is
/// bounded by the Runs and not by the loop, short enough that a transport
/// command, a preparation completion and the first-picture hold are still
/// applied within a few tens of milliseconds of arriving.
const FAST_FORWARD_BATCH_RUNS: u64 = 120;
/// The longest an Event Skip may run before it gives the scene back.
const EVENT_SKIP_LIMIT: Duration = Duration::from_secs(20);

/// Sample interactive field control between every Run, including catch-up.
/// Keep every owed Run; only the number run per control boundary changes.
fn control_boundary_batch(field: bool, due: u64) -> u64 {
    if field { due.min(1) } else { due }
}

/// Interactive host policy: elapsed loading/slow-work time must not replay
/// held player input at accelerated speed. Retain the next sequential Run's
/// deadline, without changing executed ticks or any engine state. Viewer
/// playback keeps its existing wall-clock debt policy.
pub(crate) fn paced_control_due(field: bool, clock: &mut FixedStepClock) -> u64 {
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
        .map_err(|_| "presentation epoch counter overflow".to_owned())
}

// ---------------------------------------------------------------------------
// The fixed-step clock
// ---------------------------------------------------------------------------

/// A rational fixed-step clock that accrues debt rather than skipping Runs.
///
/// `session::TickRate` states the rate exactly:
/// tick N is due at `ceil(N * 1e9 / 60)` **active** nanoseconds. "Active" means
/// time while the session is playing: a pause, a restore and a preparation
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
    /// explicit stall. Four seconds of 60 Hz playback.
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

    /// Outstanding work in fractional ticks; at steady state it stays at or
    /// below one tick with no accumulation.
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

    /// Reset for a restart or a restored boundary, keeping the rate.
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
            PlaybackPhase::Buffering { .. } => Self::Buffering,
            PlaybackPhase::Completed => Self::Completed,
            PlaybackPhase::Stopped => Self::Stopped,
            PlaybackPhase::Failed { .. } => Self::Failed,
        }
    }
}

/// Host presentation boundaries, without adding or skipping a game Run.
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
    pub boundary_reports: usize,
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
    pub feel: lycoris_engine::vibration::MotorFeel,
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
    /// Whether a music track is current after the last Run.
    pub music_current: bool,
    pub battle_transition_sequence: u64,
    /// Current event-file context and foreground mode-1 script, sampled after Run.
    pub current_event: Option<(u32, u32)>,
    pub phase: PlaybackPhase,
    /// The stop that halted playback at the last completed Run: a restored
    /// accuracy stop, a stopped audio or BGM service. The session remains
    /// inspectable.
    pub unsupported_pause: Option<String>,
    pub epoch: u64,
    pub generation: SessionGeneration,
    pub tick: Tick,
    pub motor_publication: Option<MotorPublication>,
    /// Accepted game vibration bit, absent when this session has no seeded owner.
    pub native_vibration: Option<bool>,
    pub native_battle_camera_mode: Option<u8>,
    /// The controlled character and its camp face selector, for the host
    /// window icon. None without a seeded owner.
    pub controlled_face: Option<(u16, u8)>,
    /// The party, Volty, money and clock the macOS Touch Bar shows. None
    /// without a seeded owner, and always None off macOS.
    pub party: Option<crate::touch_bar_art::PartyFacts>,
    /// What the touch controls read (`touch_context`). None without touch
    /// controls.
    pub touch: Option<crate::touch_context::TouchFacts>,
    /// Actual World map at the completed boundary, independent of the sparse
    /// persistent-state view. None also represents an absent displayed map.
    pub boundary_map: Option<u32>,
    pub boundary_map_tick: Option<Tick>,
    pub runs_executed: u64,
    /// The cumulative Run target of the newest accepted Step command.
    ///
    /// Published synchronously by [`SimulationWorker::send`] before the worker
    /// can apply the command, so a paused window cannot go to sleep in the
    /// enqueue/apply race. This is for display scheduling only; the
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
    /// Persistent state for this source, captured only when playback reaches a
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
    pub parsed_clip_cache: Option<lycoris_engine::world::ParsedClipCacheStats>,
    pub particle_cache: Option<lycoris_engine::world::ParticleCacheStats>,
    /// Actual policy copied once from the created session, outside all Runs.
    /// Kept after Stop for its report; cleared before any new start attempt.
    /// Shared ownership keeps status polling from cloning its equipment vector.
    pub playback_policy: Option<Arc<PlaybackPolicy>>,
    pub preparation: PreparationFacts,
    /// Map dependencies discovered by mode-1 entries started after startup.
    /// Cumulative for this epoch so the asynchronous picture loader cannot miss
    /// an id between status polls.
    pub visual_map_ids: Vec<u32>,
    /// Static visual dependencies must be ready before any Run.
    pub preparation_pending: bool,
    /// First publication whose host picture must be painted before time resumes.
    pub first_picture_pending: Option<Tick>,
    /// An Event Skip is running or its end state is being brought back.
    pub event_skip: bool,
    /// A scene that may be skipped holds control.
    pub event_skip_available: bool,
    /// Exact worker epoch and tick, published with the pending hold. A numeric
    /// tick alone cannot release the hold after an epoch change.
    pub first_picture_admission: Option<(u64, Tick)>,
    pub last_digest: String,
    /// The digest published at `PlayRequest::witness` during uninterrupted
    /// playback, for a host that checks a replay against it.
    pub witness_digest: Option<(u64, String)>,
    pub diagnostics: Vec<String>,
    pub finished: bool,
    /// Outstanding fixed-step work in ticks, sampled once per Run. The
    /// steady-state bound (at most one tick, no accumulation) is about the
    /// whole distribution, not its last value.
    pub debt_samples: StageSamples,
    /// The `(tick, milliseconds)` rows the combined gate joins against. Bounded
    /// like every other diagnostic buffer.
    pub run_rows: Vec<(i64, Option<f64>)>,
    /// One row per measured Run: the three per-Run stages, exclusive and
    /// tick-tagged, so a report can state the whole run and any window of it
    /// from one measurement. Bounded by the same `MAX_RUN_ROWS`.
    pub stage_rows: Vec<RunStageRow>,
    /// The worker's own answer to "did this thread do anything else inside a
    /// measured window". Decides `calibrated` on every per-stage report.
    pub calibration: SimulationCalibration,
    pub boundary_reports: Vec<BoundaryOutcome>,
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

/// A boundary picture republished between Runs (a state capture or a
/// restore), so the presenter may admit it as a first picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundaryOutcome {
    /// Host presentation epoch of the republished picture.
    pub epoch: u64,
    pub target: u64,
    pub digest: String,
}

/// Called on the simulation thread after every completed Run with the live
/// session; see [`SimulationWorker::set_run_observer`]. The game sets none.
pub type RunObserver = Box<dyn FnMut(&mut PlaybackSession) + Send>;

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

/// The touch controls' facts; only touch platforms (and the desktop
/// preview) read them.
fn touch_facts_of(session: &PlaybackSession) -> Option<crate::touch_context::TouchFacts> {
    crate::touch_overlay::active().then(|| crate::touch_context::facts(session.world()))
}

/// The Touch Bar's facts; only macOS reads them.
fn party_facts_of(session: &PlaybackSession) -> Option<crate::touch_bar_art::PartyFacts> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let world = session.world();
    let camp = world.party_presentation()?;
    let info = std::array::from_fn(|slot| {
        camp.party[slot]
            .as_ref()
            .and_then(|card| world.party_character_info(card.character))
    });
    Some(crate::touch_bar_art::PartyFacts { camp, info })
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
            party: None,
            touch: None,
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
            parsed_clip_cache: None,
            particle_cache: None,
            playback_policy: None,
            preparation: PreparationFacts::default(),
            visual_map_ids: Vec::new(),
            preparation_pending: false,
            first_picture_pending: None,
            event_skip: false,
            event_skip_available: false,
            first_picture_admission: None,
            last_digest: String::new(),
            witness_digest: None,
            diagnostics: Vec::new(),
            finished: false,
            debt_samples: StageSamples::default(),
            run_rows: Vec::new(),
            stage_rows: Vec::new(),
            calibration: SimulationCalibration::default(),
            boundary_reports: Vec::new(),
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
/// Diagnostic lines kept.
const MAX_DIAGNOSTICS: usize = 256;
/// Interpreter command-trace rows a worker-owned session keeps. Worker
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
    /// Abandons a session start in progress (Stop, Shutdown).
    cancel_start: Arc<AtomicBool>,
    freeze_for_capture: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    lens_flare_coverage: LensFlareCoverageSender,
    view_extent: ViewExtentSlot,
    host_frames: HostFrameSlot,
    thread: Option<JoinHandle<()>>,
}

/// Fit to window: how far the shown picture extends the camera's window,
/// across and down (`World::set_view_extent`). A latest-value slot the worker
/// reads before each Run, so it reaches every session it starts or restores
/// and never competes for the command queue.
#[derive(Clone)]
struct ViewExtentSlot(Arc<AtomicU64>);

impl Default for ViewExtentSlot {
    fn default() -> Self {
        let slot = Self(Arc::new(AtomicU64::new(0)));
        slot.set([1.0; 2]);
        slot
    }
}

impl ViewExtentSlot {
    fn set(&self, extent: [f32; 2]) {
        let bits = u64::from(extent[0].to_bits()) | (u64::from(extent[1].to_bits()) << 32);
        self.0.store(bits, Ordering::Release);
    }

    fn get(&self) -> [f32; 2] {
        let bits = self.0.load(Ordering::Acquire);
        [
            f32::from_bits(bits as u32),
            f32::from_bits((bits >> 32) as u32),
        ]
    }
}

/// Frames the host painted with the game picture showing, and whether its
/// window can be seen at all, written by the host and read by the worker.
/// Picture holds of a host that never counts a frame keep timing out on
/// wall-clock time.
#[derive(Clone, Default)]
struct HostFrameSlot(Arc<HostFrames>);
#[derive(Default)]
struct HostFrames {
    painted: AtomicU64,
    hidden: AtomicBool,
}

impl HostFrameSlot {
    fn mark(&self) {
        self.0.painted.fetch_add(1, Ordering::Release);
    }

    fn count(&self) -> u64 {
        self.0.painted.load(Ordering::Acquire)
    }

    fn set_hidden(&self, hidden: bool) {
        self.0.hidden.store(hidden, Ordering::Release);
    }

    fn hidden(&self) -> bool {
        self.0.hidden.load(Ordering::Acquire)
    }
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

/// The lens flare pass reports its coverage rows
/// (`LensFlarePass::coverage_rows`) for each picture it prepared. A
/// `.lycostate` capture stores the latest rows at or before its boundary, so
/// the restored picture draws with the coverage the session held.
/// It is a latest-value slot, not a command: a report per picture never
/// competes with transport commands for the bounded queue.
#[derive(Clone, Debug, Default)]
pub struct LensFlareCoverageSender {
    latest: Arc<Mutex<Option<LensFlareCoverageReport>>>,
}

/// One prepared picture's rows.
#[derive(Clone, Debug)]
struct LensFlareCoverageReport {
    epoch: u64,
    tick: Tick,
    rows: Vec<lycoris_engine::lens_flare::FlareCoverage>,
}

impl LensFlareCoverageSender {
    /// Replace the latest report. Never blocks on the simulation; a poisoned
    /// slot drops the report, and a capture with no rows restores its flares
    /// as new investigators.
    pub fn submit(
        &self,
        epoch: u64,
        tick: Tick,
        rows: Vec<lycoris_engine::lens_flare::FlareCoverage>,
    ) {
        if let Ok(mut latest) = self.latest.lock() {
            *latest = Some(LensFlareCoverageReport { epoch, tick, rows });
        }
    }

    /// The rows a capture at `boundary` in `epoch` stores: the latest
    /// report of this epoch at or before the boundary, else none.
    fn rows_for(
        &self,
        epoch: u64,
        boundary: Tick,
    ) -> Vec<lycoris_engine::lens_flare::FlareCoverage> {
        self.latest
            .lock()
            .ok()
            .and_then(|latest| latest.clone())
            .filter(|report| report.epoch == epoch && report.tick.0 <= boundary.0)
            .map(|report| report.rows)
            .unwrap_or_default()
    }
}

/// Asset loading is host preparation, never an engine trigger or script input.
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
    ConfirmSwapped(bool),
    DialogueMode(lycoris_engine::game_state::DialogueMode),
    PrimaryVoiceSource(
        Option<std::path::PathBuf>,
        lycoris_formats::voice_cast::VoicePlan,
    ),
    SpeakerAngles([f32; 4]),
    SoundOutput(u8),
    /// Verification pad schedule `(tick, buttons, sticks)`.
    ScriptedPad(Vec<(u64, u16, [u8; 4])>),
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
        reply: SyncSender<Result<SessionSnapshot, String>>,
    },
    RunObserver(Option<RunObserver>),
    RunObserverNow,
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

/// How the host waits for the first picture, independent of engine/script policy. Callers without a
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
            Self::QueueFull => f.write_str("transport queue full"),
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
    /// Fit to window: the picture's extent past the camera's window, read by
    /// the worker before its next Run.
    pub fn set_view_extent(&self, extent: [f32; 2]) {
        self.view_extent.set(extent);
    }

    /// The host painted a frame showing the game picture. Picture holds count
    /// toward their time limit only while these keep arriving.
    pub fn host_showed_game_picture(&self) {
        self.host_frames.mark();
    }

    /// The window can't be seen (another Space, minimised). Nothing can be
    /// painted until it is back, so picture holds let the game carry on.
    pub fn set_window_hidden(&self, hidden: bool) {
        self.host_frames.set_hidden(hidden);
    }

    /// Move the live widescreen option, applied at the next Run boundary the
    /// way the game's own config menu moves it under a running scene.
    pub fn set_wide_display(&self, on: bool) -> Result<(), TransportError> {
        self.commands
            .try_send(WorkerCommand::WideDisplay(on))
            .map_err(|error| match error {
                TrySendError::Full(_) => TransportError::QueueFull,
                TrySendError::Disconnected(_) => TransportError::Gone,
            })
    }

    /// Swap the buttons that confirm and cancel in menus, from the next Run.
    pub fn set_confirm_swapped(&self, swapped: bool) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::ConfirmSwapped(swapped))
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
    /// Speaker Settings, recorded at the next Run boundary.
    pub fn set_speaker_angles(&self, angles: [f32; 4]) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::SpeakerAngles(angles))
    }
    /// Each field Run reads the latest entry at or before its own tick,
    /// in place of the host's pad.
    pub fn set_scripted_pad(
        &self,
        schedule: Vec<(u64, u16, [u8; 4])>,
    ) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::ScriptedPad(schedule))
    }
    /// A live Audio Language change, recorded at the next Run boundary.
    pub fn set_primary_voice_source(
        &self,
        path: Option<std::path::PathBuf>,
        plan: lycoris_formats::voice_cast::VoicePlan,
    ) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::PrimaryVoiceSource(path, plan))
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
    /// the sender takes each Run's `TickSnapshot::audio`, and the control
    /// pauses, holds and re-primes the service. Everything below is a no-op
    /// when the lane is detached, so a run with no audio behaves exactly as it
    /// did before this hook existed.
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
            None,
        )
    }

    /// Start a fresh worker that installs a saved session snapshot.
    /// Session creation and installation stay on the simulation thread.
    pub fn spawn_with_lycostate(
        request: PlayRequest,
        mailbox: Arc<SnapshotMailbox>,
        audio: AudioAttachment,
        overlay: Option<Arc<crate::live_message::LiveOverlayChannel>>,
        first_picture_policy: FirstPicturePolicy,
        movie: MovieBridge,
        snapshot: SessionSnapshot,
    ) -> Self {
        Self::spawn_with_preparation(
            request,
            mailbox,
            audio,
            overlay,
            first_picture_policy,
            movie,
            Some(snapshot),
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
        restore_snapshot: Option<SessionSnapshot>,
        preparation: Option<Arc<lycoris_session_assets::preparation_service::Service>>,
    ) -> Self {
        let (commands, receiver) = sync_channel(COMMAND_CAPACITY);
        let status = Arc::new(Mutex::new(SimulationStatus::default()));
        let cancel_start = Arc::new(AtomicBool::new(false));
        let freeze_for_capture = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(0));
        let lens_flare_coverage = LensFlareCoverageSender::default();
        let view_extent = ViewExtentSlot::default();
        let host_frames = HostFrameSlot::default();
        // The spawning thread holds the Confirm Button setting; the session
        // puts it over its own disc's confirm button.
        let confirm_swapped = lycoris_engine::pad::confirm_swapped();
        let thread = {
            let view_extent = view_extent.clone();
            let host_frames = host_frames.clone();
            let status = Arc::clone(&status);
            let cancel_start = Arc::clone(&cancel_start);
            let freeze_for_capture = Arc::clone(&freeze_for_capture);
            let epoch = Arc::clone(&epoch);
            let lens_flare_coverage = lens_flare_coverage.clone();
            std::thread::Builder::new()
                .name("lycoris-simulation".to_owned())
                .stack_size(SIMULATION_STACK_BYTES)
                .spawn(move || {
                    // Every Run is due on a 60 Hz deadline; a late wake is a
                    // late picture (no-op off Apple platforms).
                    lycoris_platform::thread_qos::user_interactive();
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
                        scripted_pad: Vec::new(),
                        confirm_swapped,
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
                        title_bgm: None,
                        bgm_frozen_for_host: false,
                        settings_music_retained: false,
                        committed_motor: None,
                        committed_motor_unpaced: false,
                        finish_audio_on_completion: false,
                        preparing_native_title: false,
                        native_title_admission_pending: false,
                        movie,
                        overlay,
                        status,
                        cancel_start,
                        freeze_for_capture,
                        epoch,
                        session: None,
                        pending_normal_save_reply: None,
                        pending_native_save_reply: None,
                        clock: FixedStepClock::new(TickRate::default()),
                        playing: false,
                        halted: false,
                        run_recoveries: Default::default(),
                        awaiting_preparation: None,
                        first_picture_policy,
                        first_picture_armed: false,
                        awaiting_first_picture: None,
                        first_picture_started: None,
                        first_picture_timeout: FIRST_PICTURE_TIMEOUT,
                        initial_picture_requested: false,
                        step_budget: 0,
                        resync: true,
                        measuring: std::cell::Cell::new(false),
                        interrupted_runs: std::cell::Cell::new(0),
                        runs_measured: 0,
                        restore_snapshot,
                        restored: None,
                        event_skipping: false,
                        event_skip_runs: 0,
                        event_skip_started: None,
                        event_skip_resume: false,
                        run_observer: None,
                        lens_flare_coverage,
                        view_extent,
                        host_frames,
                        host_frames_seen: 0,
                        host_frame_at: None,
                        hold_clock_at: Instant::now(),
                    };
                    if worker.restore_snapshot.is_some() {
                        worker.start();
                    }
                    worker.run(&receiver);
                })
                .ok()
        };
        Self {
            commands,
            status,
            cancel_start,
            freeze_for_capture,
            epoch,
            lens_flare_coverage,
            view_extent,
            host_frames,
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

    /// Admit the game's own normal save during the next Run, then return its state.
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

    /// Call `observer` on the simulation thread after every completed Run,
    /// with the live session, until it is replaced or cleared. It must leave
    /// the session between Runs as it found it: a snapshot export it makes is
    /// followed by `PlaybackSession::resume_bgm_after_export`.
    pub fn set_run_observer(&self, observer: Option<RunObserver>) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::RunObserver(observer))
    }

    /// Call the run observer once at the next command boundary, between Runs
    /// and also while paused.
    pub fn run_observer_now(&self) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::RunObserverNow)
    }

    /// Pause at the next completed Run boundary and return its session snapshot.
    pub fn capture_lycostate(
        &self,
    ) -> Result<Receiver<Result<SessionSnapshot, String>>, TransportError> {
        let (reply, receiver) = sync_channel(1);
        self.freeze_for_capture.store(true, Ordering::Release);
        if let Err(error) = self.enqueue(WorkerCommand::CaptureLycoState { reply }) {
            self.freeze_for_capture.store(false, Ordering::Release);
            return Err(error);
        }
        Ok(receiver)
    }

    /// Republish the kept current picture without changing transport or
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
            self.cancel_start.store(false, Ordering::Release);
        }
        if matches!(command, TransportCommand::Stop | TransportCommand::Shutdown) {
            self.cancel_start.store(true, Ordering::Release);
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

    /// Acknowledge the painted picture of a tick the session is holding at for
    /// a capture. Ignored unless that exact `(epoch, tick)` is being held.
    pub fn finish_capture_hold(&self, epoch: u64, tick: Tick) -> Result<(), TransportError> {
        self.enqueue(WorkerCommand::CaptureHeld { epoch, tick })
    }

    /// The renderer's half of the lens flare coverage report
    /// ([`LensFlareCoverageSender`]), handed to the picture worker the way
    /// [`Self::accuracy_fault_sender`] is.
    pub fn lens_flare_coverage_sender(&self) -> LensFlareCoverageSender {
        self.lens_flare_coverage.clone()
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
                boundary_reports: status.boundary_reports.len(),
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

    /// Transfer the game's sound at a completed boundary and join its old producer.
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
        self.cancel_start.store(true, Ordering::Release);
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
/// audio takes: nothing is published.
#[derive(Clone, Debug, Default)]
pub struct AudioAttachment {
    /// The kept title/menu sound service. When present, each Run's audio
    /// records go to it instead of `sender`.
    pub(crate) retained_title_sound: Option<crate::bgm_bridge::RetainedTitleSound>,
    /// Takes one `TickSnapshot::audio` per Run.
    pub sender: Option<SessionPublicationSender>,
    /// Pauses, holds and re-primes the service.
    pub control: Option<AudioControl>,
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
    /// [`PlayRequest::capture_hold`].
    capture_hold: Option<u64>,
    /// Ordered game-window capture holds. The front is removed only after
    /// the host confirms the acquired post-egui PNG and JSON were saved, or
    /// after the existing bounded hold expires with an explicit failure note.
    window_capture_holds: VecDeque<u64>,
    window_capture_fast_forward_lead: Option<u64>,
    /// [`SimulationWorker::set_scripted_pad`]; empty when the host owns the pad.
    scripted_pad: Vec<(u64, u16, [u8; 4])>,
    /// The Confirm Button setting each session this worker opens starts with.
    confirm_swapped: bool,
    /// The `(epoch, tick)` the session is holding at, and when the hold began.
    awaiting_capture: Option<(u64, Tick)>,
    capture_hold_started: Option<Instant>,
    capture_holds_released: u64,
    capture_holds_expired: u64,
    /// Last displayed-map identity accepted by the host.
    displayed_map: Option<u32>,
    /// Exact first picture of a new displayed map, held before the next Run.
    awaiting_transition_picture: Option<(u64, Tick, TransitionPicture)>,
    transition_picture_started: Option<Instant>,
    previous_opaque_fade: bool,
    mailbox: Arc<SnapshotMailbox>,
    audio: AudioAttachment,
    bgm: Option<NativeBgm>,
    /// The standalone title's own sound service, attached with the session
    /// and started at its first Run when no owner was carried over.
    title_bgm: Option<NativeBgm>,
    bgm_frozen_for_host: bool,
    /// The Camp Config music hold keeps the bridge held until the caller's
    /// next Run, after the settings request itself has cleared.
    settings_music_retained: bool,
    committed_motor: Option<MotorPublication>,
    committed_motor_unpaced: bool,
    finish_audio_on_completion: bool,
    preparing_native_title: bool,
    native_title_admission_pending: bool,
    movie: MovieBridge,
    /// The presenter's half of the message overlay: the laid page of each Run
    /// that had an open window, keyed by tick. `crate::live_message`'s
    /// `LiveOverlayChannel` states why the snapshot cannot carry it.
    overlay: Option<Arc<crate::live_message::LiveOverlayChannel>>,
    status: Arc<Mutex<SimulationStatus>>,
    cancel_start: Arc<AtomicBool>,
    freeze_for_capture: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    view_extent: ViewExtentSlot,
    host_frames: HostFrameSlot,
    /// The host frame count last read, and when it last moved.
    host_frames_seen: u64,
    host_frame_at: Option<Instant>,
    /// When the picture holds' clocks were last advanced.
    hold_clock_at: Instant,
    session: Option<PlaybackSession>,
    pending_normal_save_reply:
        Option<SyncSender<Result<lycoris_engine::normal_save::SaveGame, String>>>,
    pending_native_save_reply: Option<SyncSender<Result<Vec<u8>, String>>>,
    clock: FixedStepClock,
    playing: bool,
    /// Playback stopped where no continuation exists (a restored accuracy
    /// stop, a stopped audio or BGM service). Play and Step cannot resume it.
    halted: bool,
    /// Runs that failed and were skipped, counted for the log.
    run_recoveries: lycoris_engine::accuracy::PreviewLimitations,
    awaiting_preparation: Option<u64>,
    first_picture_policy: FirstPicturePolicy,
    first_picture_armed: bool,
    awaiting_first_picture: Option<(u64, Tick)>,
    first_picture_started: Option<Instant>,
    first_picture_timeout: Duration,
    initial_picture_requested: bool,
    /// Runs still owed to a `Step` command.
    step_budget: u32,
    /// Set when the timing base must be retaken: preparing a session, resuming
    /// from a pause and restoring a state all take wall time that is **not**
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
    runs_measured: u64,
    /// A `.lycostate` load: the saved snapshot until [`Worker::start`]
    /// installs it into the fresh session.
    restore_snapshot: Option<SessionSnapshot>,
    /// The installed boundary until [`Worker::restore_lycostate`] publishes
    /// its picture after visual preparation.
    restored: Option<RestoredBoundary>,
    /// An Event Skip is running: Runs execute unpaced and publish nothing.
    event_skipping: bool,
    event_skip_runs: u64,
    event_skip_started: Option<Instant>,
    /// The skip's end state is being brought back; play resumes with its
    /// first picture.
    event_skip_resume: bool,
    /// [`SimulationWorker::set_run_observer`].
    run_observer: Option<RunObserver>,
    /// [`LensFlareCoverageSender`]: the latest prepared picture's rows.
    lens_flare_coverage: LensFlareCoverageSender,
}

/// A snapshot [`Worker::start`] installed, awaiting its picture.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RestoredBoundary {
    tick: u64,
    saved_digest: String,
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
        let party = self.session.as_ref().and_then(party_facts_of);
        let touch = self.session.as_ref().and_then(touch_facts_of);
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
            && !self.halted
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
            status.party = party;
            status.touch = touch;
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
            .ok_or_else(|| io::Error::other("menu sound: no title session"))?;
        if session.world().map.displayed != Some(u32::from(lycoris_engine::boot::TITLE_MAP))
            || self.halted
        {
            return Err(io::Error::other(
                "menu sound: session not on title or halted",
            ));
        }
        let clock = session.world().map.world_clock.current() as u32;
        self.playing = false;
        self.step_budget = 0;
        self.resume_bgm_host()?;
        if let Some(owner) = self.audio.retained_title_sound.clone() {
            owner.set_driver_activity(DriverActivity::Running)?;
            owner.set_paused(false)?;
            // The menu now owns continuous sound; release must not stop it.
            self.audio.retained_title_sound = None;
            return Ok(Some(owner));
        }
        self.bgm
            .take()
            .or_else(|| self.title_bgm.take())
            .map(|bgm| crate::bgm_bridge::RetainedTitleSound::new(bgm, clock))
            .transpose()
    }

    fn update_bgm_host_activity(&mut self) -> io::Result<()> {
        // Camp normally keeps producing music while the game is stopped.
        // Stop that clock while the menu's audio endpoint is paused too.
        let menu_paused = self.settings_music_retained
            && self
                .audio
                .control
                .as_ref()
                .is_some_and(|audio| audio.bgm_delivery_paused());
        if self.settings_music_retained && !menu_paused && self.bgm_frozen_for_host && !self.halted
        {
            // A manual snapshot freezes the music source. The menu resumes
            // its hold without a Play command or another game tick.
            self.resume_bgm_host()?;
        }
        // An Event Skip's Runs take their own music clock credits, as an
        // unpaced span's do; the host driver must not credit beside them.
        let active = !self.halted
            && !self.bgm_frozen_for_host
            && !self.event_skipping
            && self.fast_forward_remaining() == 0;
        let running = self.playing && active;
        let host_hold = self.settings_pending()
            || self.settings_music_retained
            || self.awaiting_transition_picture.is_some();
        let activity = if running
            && !host_hold
            && self.mailbox.ordered()
            && !self
                .mailbox
                .has_capacity_in_epoch(self.epoch.load(Ordering::Acquire))
        {
            DriverActivity::WaitingForPicture
        } else {
            DriverActivity::new(running, active && !menu_paused && host_hold)
        };
        if let Some(bgm) = &self.bgm {
            bgm.set_activity(activity);
        }
        if let Some(owner) = &self.audio.retained_title_sound {
            owner.set_driver_activity(activity)?;
        }
        Ok(())
    }

    fn freeze_bgm_host(&mut self) -> io::Result<()> {
        if let Some(owner) = &self.audio.retained_title_sound {
            owner.set_paused(true)?;
        }
        self.mute_motor_publication();
        if let Some(bgm) = &self.bgm {
            bgm.set_activity(DriverActivity::Stopped);
        }
        if let Some(session) = &mut self.session {
            session.freeze_bgm_for_host()?;
        }
        self.settings_music_retained = false;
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
            self.note(format!("music reattach failed: {error}"));
        }
    }

    fn apply_bgm_source_fault(&mut self, error: io::Error) {
        // A source callback can fail after committing its exact Held credit.
        // Absorb that accepted head before recording the stop on the World.
        if let Err(barrier_error) = self.freeze_bgm_host() {
            self.note(format!("music freeze failed: {barrier_error}"));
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
        if let Ok(Some(message)) = session
            .record_preview_limitation(fault.clone(), "music cannot continue; playback stopped")
        {
            crate::accuracy_log::record(&message);
        }
        self.playing = false;
        self.step_budget = 0;
        self.halted = true;
        self.resync = true;
        if let Some(audio) = &self.audio.control {
            audio.pause();
        }
        let message = fault.to_string();
        self.update(|status| {
            status.unsupported_pause = Some(message.clone());
            status.step_target_runs = None;
        });
        self.set_phase(PlaybackPhase::Paused);
        self.note(format!("music source stopped: {message}"));
    }

    fn settings_music(
        &mut self,
        epoch: u64,
    ) -> Result<Option<crate::audio_lane::SettingsMusicHold>, String> {
        if epoch != self.epoch.load(Ordering::Acquire) || self.session.is_none() {
            return Err("Camp music: no active session".into());
        }
        if self.playing || self.step_budget > 0 {
            return Err("Camp music: game not paused".into());
        }
        if self.halted {
            return Err("Camp music: session halted".into());
        }
        if self
            .bgm
            .as_ref()
            .is_some_and(|bgm| bgm.bridge.is_reconstructing())
        {
            return Err("Camp music: music restore unfinished".into());
        }
        self.resume_bgm_host().map_err(|error| error.to_string())?;
        if let Some(bgm) = &self.bgm {
            bgm.set_held(true);
        }
        self.settings_music_retained = true;
        let hold = self
            .audio
            .control
            .as_ref()
            .map(crate::audio_lane::AudioControl::settings_music_hold)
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
            || message.contains("picture admission")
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
            && !self.halted
            && !self.event_skipping
            && self.awaiting_preparation.is_none()
            && !self.settings_pending()
            && self.awaiting_first_picture.is_none()
            && self.awaiting_capture.is_none()
            && let Some(control) = self.audio.control.as_ref()
        {
            control.resume();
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
        if self.halted {
            return Err("A session paused by a runtime stop cannot accept a camera option.".into());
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
        if self.halted {
            return Err("cannot complete settings while paused by a runtime stop".into());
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
        // A changed game option has not committed until the next Sync.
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
                        if self.halted || self.settings_pending() {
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
                        // Queued even while accuracy-paused: it only applies
                        // at the next Run boundary, and a restore that comes
                        // back halted must not lose the post-load host choice.
                        if let Some(session) = self.session.as_mut() {
                            session.set_wide_display(on);
                        }
                        true
                    }
                    WorkerCommand::ConfirmSwapped(swapped) => {
                        // A host preference, kept for the next session too.
                        self.confirm_swapped = swapped;
                        if let Some(session) = self.session.as_mut() {
                            session.set_confirm_swapped(swapped);
                        }
                        true
                    }
                    WorkerCommand::DialogueMode(mode) => {
                        if self.halted {
                            continue;
                        }
                        if let Some(session) = self.session.as_mut() {
                            session.set_dialogue_mode(mode);
                        }
                        true
                    }
                    WorkerCommand::SpeakerAngles(angles) => {
                        if self.halted {
                            continue;
                        }
                        if let Some(session) = self.session.as_mut() {
                            session.set_speaker_angles(angles);
                        }
                        true
                    }
                    WorkerCommand::PrimaryVoiceSource(path, plan) => {
                        if self.halted {
                            continue;
                        }
                        if let Some(session) = self.session.as_mut() {
                            session.set_primary_voice_source(path, plan);
                        }
                        true
                    }
                    WorkerCommand::ScriptedPad(schedule) => {
                        self.scripted_pad = schedule;
                        true
                    }
                    WorkerCommand::SoundOutput(mode) => {
                        if self.halted {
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
                        } else if self.halted {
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
                        let result = if self.halted {
                            Err(
                                "cannot complete menu operation while paused by a runtime stop"
                                    .to_owned(),
                            )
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
                        } else if self.halted {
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
                    WorkerCommand::RunObserver(observer) => {
                        self.run_observer = observer;
                        true
                    }
                    WorkerCommand::RunObserverNow => {
                        if let (Some(observer), Some(session)) =
                            (self.run_observer.as_mut(), self.session.as_mut())
                        {
                            observer(session);
                        }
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
            self.poll_native_title_preparation();
            let now = Instant::now();
            if self.resync {
                self.resync = false;
                last = now;
            }
            let delta = now.saturating_duration_since(last);
            last = now;
            self.stop_hold_clocks_while_unseen(now);
            self.release_holds_while_hidden();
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
                && !self.halted
                && let Err(error) = self.resume_bgm_host()
            {
                self.apply_bgm_source_fault(error);
                continue;
            }
            if self.event_skipping {
                // A pause holds the skip where it is; Play carries it on.
                if self.playing {
                    self.run_event_skip_batch();
                } else {
                    std::thread::sleep(Duration::from_millis(4));
                }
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
                // the first-picture hold are still applied promptly during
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
                        "simulation {} ticks behind fixed step",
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
                if self.playing
                    && self
                        .session
                        .as_ref()
                        .is_some_and(|session| session.is_field() && session.event_skip())
                {
                    self.begin_event_skip();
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
        let ordered_video = self
            .session
            .as_ref()
            .is_some_and(|session| session.is_field())
            || self.mailbox.ordered();
        if ordered_video {
            self.mailbox
                .require_ordered(self.epoch.load(Ordering::Acquire));
        }
        if ordered_video
            && !self
                .mailbox
                .has_capacity_in_epoch(self.epoch.load(Ordering::Acquire))
        {
            // Reserve FIFO capacity before Run. No committed ordered picture
            // can be superseded to make room for its successor.
            // A slow picture/asset consumer is host work too: let the IOP keep
            // sounding while the bounded queue stops new EE publications.
            if self.playing
                && let Some(audio) = self.audio.control.as_ref()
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
            .then(|| self.audio.control.as_ref().map(|audio| audio.host_work()))
            .flatten();
        // Source preparation remains an IOP-side hold during Play or Step.
        // The engine freezes it for the Run; close the host scope at Run return
        // before its normal publication, capture, or status work can be delayed.
        // The caller's Run takes the music back from the Camp Config hold.
        self.settings_music_retained = false;
        let native_preparation = self.bgm.as_ref().map(|bgm| {
            bgm.preparation_hold(!unpaced_run && !self.halted && !self.bgm_frozen_for_host)
        });
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if let Some(feedback) = self.movie.take_feedback()
            && let Err(error) = session.submit_movie_feedback(feedback)
        {
            eprintln!("movie feedback refused: {error}");
        }
        if self.audio.retained_title_sound.is_none()
            && let Some(native) = self.title_bgm.take()
        {
            let clock = session.world().map.world_clock.current() as u32;
            match crate::bgm_bridge::RetainedTitleSound::new(native, clock) {
                Ok(owner) => self.audio.retained_title_sound = Some(owner),
                Err(error) => {
                    self.apply_bgm_source_fault(error);
                    return false;
                }
            }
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

        // The window's shape as of this Run (Fit to window).
        let extent = self.view_extent.get();
        if session.world().view_extent() != extent {
            eprintln!(
                "fit.view: the engine's on-screen test now spans {}x{} of the camera window",
                extent[0], extent[1]
            );
            session.set_view_extent(extent);
        }
        // A scheduled verification pad reaches the exact Run it names.
        if !self.scripted_pad.is_empty() && session.is_field() {
            session.replace_pad_state(scheduled_pad(&self.scripted_pad, session.tick().0 + 1));
        }
        let started = Instant::now();
        self.measuring.set(true);
        let diagnostic_start = session.diagnostics_total();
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
                // There is no ordinary batch to publish on this path.
                if let Some(bgm) = &self.bgm {
                    bgm.finish_publication();
                }
                self.committed_motor = None;
                self.committed_motor_unpaced = false;
                let parsed_clip_cache = session.parsed_clip_cache_stats();
                let particle_cache = session.particle_cache_stats();
                let session_state = session.state();
                let session_tick = session.tick();
                let boundary_map = session.world().map.displayed;
                self.update(|status| {
                    status.parsed_clip_cache = parsed_clip_cache;
                    status.particle_cache = particle_cache;
                });
                // Play continues: the failed Run is logged
                // (once per doubling; a `--playtest` launch also shows a
                // notice) and the next Run starts on schedule. Waits and
                // cancellations are control flow, and a session that refuses
                // further Runs still stops.
                if !matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) && !matches!(session_state, SessionState::Failed | SessionState::Closed)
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
                        "frame skipped; playback continues",
                    ) {
                        crate::accuracy_log::record(&line);
                    }
                    self.clock.completed();
                    return true;
                }
                let message = if error.kind() == io::ErrorKind::Unsupported {
                    format!("unsupported operation, no fallback: {error}")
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
                    self.note(format!(
                        "music freeze failed after failed frame: {barrier_error}"
                    ));
                }
                if let Some(audio) = self.audio.control.as_ref() {
                    audio.pause();
                }
                self.set_phase(PlaybackPhase::Failed {
                    message: message.clone(),
                });
                self.note(format!("run failed: {message}"));
                return false;
            }
        };
        self.bgm_frozen_for_host = false;
        self.committed_motor = Some(MotorPublication {
            generation: session.generation(),
            epoch: self.epoch.load(Ordering::Acquire),
            completed_tick: outcome.tick,
            pair: outcome.vibration,
            feel: outcome.motor_feel,
            eligible: false,
        });
        self.committed_motor_unpaced = unpaced_run;
        // A `--playtest` launch also logs the engine's `session.*` stand-in
        // notes (counted, never on screen); other launches skip them.
        for diagnostic in session.diagnostics_since(diagnostic_start) {
            if diagnostic.code == "runtime.fallback" {
                crate::accuracy_log::record(&diagnostic.message);
            } else {
                crate::accuracy_log::record_session_note(&diagnostic.code, &diagnostic.message);
            }
        }
        if let Some(reply) = self.pending_normal_save_reply.take() {
            let result = session
                .take_normal_save_result()
                .map(|result| result.map_err(|error| error.to_string()))
                .unwrap_or_else(|| Err("normal save finished without a result".to_owned()));
            let _ = reply.try_send(result);
        }
        if let Some(reply) = self.pending_native_save_reply.take() {
            let result = session
                .take_native_save_result()
                .map(|result| result.map_err(|error| error.to_string()))
                .unwrap_or_else(|| Err("native save finished without a result".to_owned()));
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
        // Publication is offered to the picture worker as a held tick, taken
        // from the session's own bounded history, so the picture worker
        // reads the very bytes the Run published, never a copy that could
        // diverge.
        let mut native_publication_failure = if ordered_video {
            outcome.publication_refused.map(|error| {
                format!(
                    "tick {} picture not stored: {}: {error}",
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
        let event_skip_available = session.is_field() && session.event_skip_available();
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
        let party = party_facts_of(session);
        let touch = touch_facts_of(session);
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
        if live_state.is_some() {
            crate::data_feed::publish(session);
        }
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
        let parsed_clip_cache = session.parsed_clip_cache_stats();
        let particle_cache = session.particle_cache_stats();
        let visual_map_ids = session.visual_map_dependencies().to_vec();
        let displayed_map = session.world().map.displayed;
        let state = session.state();

        if self.window_capture_holds.front().copied() == Some(tick.0) {
            report_field_camera(session.world(), tick.0);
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
        // Picture history can refuse this Run while latest() still holds
        // an older picture. Audio must come from the Run itself: publishing
        // that old tick repeats its batch and loses the new sound commands.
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
            && let Err(error) = bgm.flush_prior(batch.service_serial)
        {
            audio_refused = Some(format!("earlier music flush failed: {error}"));
        }
        if let Some(owner) = &self.audio.retained_title_sound {
            let published = (|| -> io::Result<()> {
                let port = owner.port()?;
                let prepared = session.prepare_retained_title_music(port.as_ref())?;
                owner.publish(
                    &outcome.audio,
                    prepared,
                    Vec::new(),
                    Some(session.world().map.world_clock.current() as u32),
                )
            })();
            if let Err(error) = published {
                audio_refused = Some(error.to_string());
            }
        } else if let Some(sender) = self.audio.sender.as_ref()
            && let Err(error) = sender.publish(&outcome.audio)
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
            && let Some(audio) = self.audio.control.as_ref()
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
        // "the newest due picture" and "the picture that was asked for"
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
        // Field/native playback keeps every boundary in bounded FIFOs. Its
        // picture worker settles each boundary's assets before publishing it,
        // and a full mailbox stops Run before it can overwrite an earlier one.
        // Waiting for surface paint as well drains that pipeline at every fade
        // endpoint, queuing fixed-EE audio and delaying the following pictures.
        // Let those ordinary transitions use the existing ordered pipeline.
        //
        // A movie takes ownership of the surface, so it still needs an actual
        // painted endpoint before its Play request is exposed. The Play can
        // arrive after the Run that first became opaque; retain this black
        // boundary too, which also drains every earlier fade picture.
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
        // Both holds are published before the tick is offered. The picture
        // worker decides whether a tick is held the moment it takes that tick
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
        // Publish accepted map ids before offering the tick that may first
        // display one of them. The picture thread can take the tick as soon as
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
                        "tick {} picture refused by mailbox: {error:?}",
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
            status.event_skip_available = event_skip_available;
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
            status.party = party;
            status.touch = touch;
            status.native_battle_camera_mode = native_battle_camera_mode;
            status.title_field_task_readiness = title_field_task_readiness;
            status.native_title_reset = native_title_reset;
            status.native_title_after_reset_prepared = native_title_after_reset_prepared;
            status.native_reset_display_masked = native_reset_display_masked;
            control_changed = status.input_context != input_context;
            status.input_context = input_context;
            status.battle_transition_sequence = battle_transition_sequence;
            status.music_current = music_current;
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
            status.parsed_clip_cache = parsed_clip_cache;
            status.particle_cache = particle_cache;
            status.visual_map_ids = visual_map_ids;
            if let Some(witness) = witness {
                status.witness_digest = Some((witness, digest.clone()));
            }
            status.last_digest = digest;
            status.finished = finished;
            status.superseded_snapshots = status.superseded_snapshots.saturating_add(superseded);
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
            // picture: its old-bank Swap and kept Draw would be skipped.
            self.playing = false;
            self.step_budget = 0;
            self.resync = true;
            if let Some(audio) = self.audio.control.as_ref() {
                audio.pause();
            }
            if let Err(error) = self.freeze_bgm_host() {
                self.note(format!(
                    "music freeze failed after picture failure: {error}"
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
        if let (Some(observer), Some(session)) = (self.run_observer.as_mut(), self.session.as_mut())
        {
            observer(session);
        }
        if self.freeze_for_capture.load(Ordering::Acquire) {
            self.playing = false;
            self.step_budget = 0;
            if let Some(audio) = self.audio.control.as_ref() {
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
        if self.halted
            && !matches!(
                command,
                TransportCommand::Stop
                    | TransportCommand::Restart
                    | TransportCommand::Shutdown
                    | TransportCommand::Pause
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
                    // resume cannot advance its completed cut until the title host
                    // takes it over.
                    self.playing = false;
                    return true;
                }
                if self.session.is_none() {
                    self.start();
                }
                if self.session.is_some() {
                    if self.restored.is_some() && self.status.lock().is_ok_and(|s| s.event_skip) {
                        // Pause may have cancelled automatic Play while the
                        // skipped scene was reloading. Honor an explicit Play
                        // at its first picture, after audio reconstruction.
                        self.event_skip_resume = true;
                        return true;
                    }
                    if self
                        .bgm
                        .as_ref()
                        .is_some_and(|bgm| bgm.bridge.is_reconstructing())
                    {
                        self.note("music restore unfinished; cannot play".to_owned());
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
            TransportCommand::EventSkip { partial } => {
                if let Some(session) = self.session.as_mut() {
                    session.request_event_skip(partial);
                }
            }
            TransportCommand::Pause => {
                self.playing = false;
                // A pause during an Event Skip's reload stays a pause.
                self.event_skip_resume = false;
                if self.settings_pending() && self.audio.control.is_some() {
                    // The Camp Config menu keeps its music: the bridge stays held
                    // with no Hold freeze, so the IOP clock and the queued
                    // lead continue into the music hold (no dropout at open).
                    self.mute_motor_publication();
                    if let Err(error) = self.update_bgm_host_activity() {
                        self.apply_bgm_source_fault(error);
                        return true;
                    }
                } else if let Err(error) = self.freeze_bgm_host() {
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
                if let Some(control) = self.audio.control.as_ref() {
                    if self.settings_pending() {
                        // Camp Config: the music hold follows this Pause.
                        control.hold_for_host();
                    } else {
                        control.pause();
                    }
                }
                self.capture_session_result();
                self.set_phase(PlaybackPhase::Paused);
            }
            TransportCommand::Stop => {
                self.playing = false;
                if let Some(control) = self.audio.control.as_ref() {
                    control.pause();
                }
                self.capture_session_result();
                self.release();
                self.set_phase(PlaybackPhase::Stopped);
            }
            TransportCommand::Restart => {
                self.playing = false;
                if let Some(control) = self.audio.control.as_ref() {
                    control.pause();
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
                    self.note("music restore unfinished; cannot step".to_owned());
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
            TransportCommand::Shutdown => {
                self.retire_motor_commit();
                return false;
            }
        }
        self.refresh_motor_publication();
        true
    }

    fn start(&mut self) {
        self.retire_motor_commit();
        self.first_picture_timeout = FIRST_PICTURE_TIMEOUT;
        self.movie.reset_accuracy_stop();
        self.halted = false;
        self.live_state_tick = 0;
        crate::data_feed::clear();
        self.update(|status| {
            status.playback_policy = None;
            status.unsupported_pause = None;
            status.native_vibration = None;
            status.controlled_face = None;
            status.party = None;
            status.touch = None;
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
            || self.cancel_start.load(Ordering::Acquire),
            self.preparation.clone(),
        ) {
            Ok((mut session, facts)) => {
                // Nothing the worker publishes reads the per-command trace, whose
                // default ceiling is a million rows (~130 MB once a long session
                // fills it). Research harnesses
                // that inspect it start their own sessions and keep the default.
                session.set_command_trace_limit(WORKER_COMMAND_TRACE_ENTRIES);
                let bgm = match session
                    .bgm_service_port()
                    .map(|port| {
                        NativeBgm::attach(
                            port,
                            self.audio.sender.clone(),
                            self.audio.control.clone(),
                        )
                    })
                    .transpose()
                {
                    Ok(bgm) => bgm,
                    Err(error) => {
                        self.set_phase(PlaybackPhase::Failed {
                            message: format!("music service start failed: {error}"),
                        });
                        return;
                    }
                };
                // The standalone title has no service of its own. Without an
                // owner carried over from a menu or a reset, give it one.
                let title_bgm = if bgm.is_none() && self.audio.retained_title_sound.is_none() {
                    let attached = session.title_sound_port().and_then(|port| {
                        port.map(|port| {
                            NativeBgm::attach(
                                port,
                                self.audio.sender.clone(),
                                self.audio.control.clone(),
                            )
                        })
                        .transpose()
                    });
                    match attached {
                        Ok(title_bgm) => title_bgm,
                        Err(error) => {
                            self.set_phase(PlaybackPhase::Failed {
                                message: format!("title sound start failed: {error}"),
                            });
                            return;
                        }
                    }
                } else {
                    None
                };
                // A load installs its snapshot before visual preparation, so
                // the dependencies below are the restored maps'.
                self.restored = None;
                let native_restore = bgm.is_some() && self.restore_snapshot.is_some();
                if let Some(snapshot) = self.restore_snapshot.take() {
                    if let Some(bgm) = &bgm {
                        // The install restarts the music owner at the saved
                        // cut under a new attachment. Keep its physical
                        // consumer out of delivery until the audio service is
                        // re-primed there (`restore_lycostate`).
                        bgm.bridge.begin_reconstruction();
                    }
                    let installed = match session
                        .install_snapshot(&snapshot.bytes, lycoris_snapshot::CODEC)
                    {
                        Ok(installed) => installed,
                        Err(error) => {
                            let message = format!("saved state could not be installed: {error}");
                            self.note(message.clone());
                            self.set_phase(PlaybackPhase::Failed { message });
                            return;
                        }
                    };
                    if installed.tick != snapshot.tick {
                        let message = format!(
                            "saved state names tick {} but its snapshot installed tick {}",
                            snapshot.tick, installed.tick
                        );
                        self.note(message.clone());
                        self.set_phase(PlaybackPhase::Failed { message });
                        return;
                    }
                    self.restored = Some(RestoredBoundary {
                        tick: installed.tick,
                        saved_digest: snapshot.digest,
                    });
                }
                session.set_confirm_swapped(self.confirm_swapped);
                self.clock = FixedStepClock::new(session.rate());
                let generation = session.generation();
                let parsed_clip_cache = session.parsed_clip_cache_stats();
                let particle_cache = session.particle_cache_stats();
                let visual_map_ids = session.visual_map_dependencies().to_vec();
                self.displayed_map = session.world().map.displayed;
                let boundary_map = self.displayed_map;
                let playback_policy = Arc::new(session.world().policy.clone());
                let controlled_face = controlled_face_of(&session);
                let party = party_facts_of(&session);
                let touch = touch_facts_of(&session);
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
                let boundary_tick = session.tick();
                self.session = Some(session);
                self.bgm = bgm;
                self.title_bgm = title_bgm;
                self.bgm_frozen_for_host = native_restore;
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
                    status.party = party;
                    status.touch = touch;
                    status.native_battle_camera_mode = native_battle_camera_mode;
                    status.publish_boundary(boundary_tick, boundary_map);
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
        if self.restored.is_some() {
            self.restore_lycostate();
            return;
        }
        if self.initial_picture_requested && !self.prepare_initial_picture() {
            return;
        }
        self.set_phase(if self.playing {
            PlaybackPhase::Playing
        } else {
            PlaybackPhase::Paused
        });
        if self.playing
            && self.awaiting_first_picture.is_none()
            && let Some(control) = self.audio.control.as_ref()
        {
            control.resume();
        }
        self.refresh_motor_publication();
    }

    /// Start an Event Skip: sound stops and no Run is published until it ends.
    fn begin_event_skip(&mut self) {
        self.event_skipping = true;
        self.event_skip_runs = 0;
        self.event_skip_started = Some(Instant::now());
        self.mute_motor_publication();
        if let Some(audio) = self.audio.control.as_ref() {
            audio.pause();
        }
        if let Err(error) = self.update_bgm_host_activity() {
            self.note(format!(
                "event skip could not hold the music driver: {error}"
            ));
        }
        self.update(|status| {
            status.event_skip = true;
            status.event_skip_available = false;
        });
        eprintln!(
            "event_skip: started at tick {}",
            self.session.as_ref().map_or(0, |session| session.tick().0)
        );
    }

    /// Up to one batch of an Event Skip's Runs: executed back to back, with no
    /// picture, sound or status published. The skip ends when the session
    /// turns it off (Square released, or something only the player answers).
    fn run_event_skip_batch(&mut self) {
        let mut done = false;
        for _ in 0..FAST_FORWARD_BATCH_RUNS {
            // The skip already disabled the host driver. Reopening a
            // preparation hold here would grant extra credits on slow Runs
            // while the physical endpoint is paused.
            let Some(session) = self.session.as_mut() else {
                done = true;
                break;
            };
            if !session.event_skip() {
                done = true;
                break;
            }
            // A skip that finds no end hands the scene back as it stands.
            if self
                .event_skip_started
                .is_some_and(|started| started.elapsed() > EVENT_SKIP_LIMIT)
            {
                eprintln!("event_skip: no end reached within the limit; stopping here");
                session.stop_event_skip();
                if let Err(error) = session.run_once() {
                    self.note(format!("event skip closing Run failed: {error}"));
                }
                done = true;
                break;
            }
            // The skipped scene reads no buttons from the player: the one
            // held to ask for the skip would answer its button checks.
            session.replace_pad_state(scheduled_pad(&self.scripted_pad, session.tick().0 + 1));
            let run = session.run_once();
            match run {
                Ok((outcome, _)) => {
                    self.event_skip_runs += 1;
                    if outcome.finished {
                        done = true;
                        break;
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    break;
                }
                Err(error) => {
                    self.note(format!("event skip Run failed: {error}"));
                    done = true;
                    break;
                }
            }
        }
        if done {
            self.finish_event_skip();
        }
    }

    /// End an Event Skip: the state it reached is saved in memory and loaded
    /// the way a saved state is, which rebuilds the picture and the sound
    /// from that state alone. Play resumes with its first picture.
    fn finish_event_skip(&mut self) {
        self.event_skipping = false;
        let runs = self.event_skip_runs;
        let elapsed = self
            .event_skip_started
            .take()
            .map_or(0.0, |started| started.elapsed().as_secs_f64());
        let snapshot = (|| -> Result<SessionSnapshot, String> {
            let session = self
                .session
                .as_mut()
                .ok_or_else(|| "the skipped session disappeared".to_owned())?;
            session.set_event_skip(false);
            let export = session
                .export_snapshot(lycoris_snapshot::CODEC)
                .map_err(|error| format!("session snapshot failed: {error}"))?;
            Ok(SessionSnapshot {
                tick: export.tick,
                digest: export.digest,
                generation: session.generation().0,
                bytes: export.bytes,
            })
        })();
        let snapshot = match snapshot {
            Ok(snapshot) => snapshot,
            Err(message) => {
                self.playing = false;
                self.update(|status| status.event_skip = false);
                self.note(format!("event skip could not end: {message}"));
                self.set_phase(PlaybackPhase::Failed { message });
                return;
            }
        };
        eprintln!(
            "event_skip: {runs} Runs in {elapsed:.2} s, ended at tick {} ({} bytes of state)",
            snapshot.tick,
            snapshot.bytes.len()
        );
        self.playing = false;
        self.release();
        self.restore_snapshot = Some(snapshot);
        self.event_skip_resume = true;
        self.start();
        if self.session.is_some() {
            self.resync = true;
            self.set_phase(PlaybackPhase::Preparing);
        } else {
            self.event_skip_resume = false;
            self.update(|status| status.event_skip = false);
        }
    }

    /// Publish an installed snapshot's boundary after visual preparation.
    /// No Run executes, no input is replayed and no host epoch
    /// changes. The restored tick's picture comes
    /// from the installed state, the audio service is re-primed there with no
    /// history, and transport stays Paused.
    fn restore_lycostate(&mut self) {
        self.retire_motor_commit();
        let Some(restored) = self.restored.take() else {
            return;
        };
        let target = Tick(restored.tick);
        self.playing = false;
        self.step_budget = 0;
        let native_bridge = self.bgm.as_ref().map(|bgm| Arc::clone(&bgm.bridge));
        let published = match self
            .session
            .as_mut()
            .ok_or_else(|| io::Error::other("restore session disappeared"))
            .and_then(|session| session.publish_restored_picture())
        {
            Ok(report) => report,
            Err(error) => {
                self.fail_restore(format!("restored picture could not be published: {error}"));
                return;
            }
        };
        if published.target != target {
            self.fail_restore(format!(
                "restored tick {} published tick {}",
                target.0, published.target.0
            ));
            return;
        }
        let digest = published.digest;
        if digest != restored.saved_digest {
            self.note(format!(
                "restored tick {} digest {digest} differs from the saved digest {}",
                target.0, restored.saved_digest
            ));
        }
        if let Some(audio) = self.audio.control.clone() {
            // The game's music resumes from the restored owner's attachment and
            // the cut it produced; nothing before it is replayed.
            let attachment = self.session.as_ref().map(PlaybackSession::bgm_attachment);
            let native = match (&native_bridge, attachment) {
                (Some(bridge), Some(attachment)) => match bridge.consumer_cut() {
                    Ok(cut) => Some((attachment, cut)),
                    Err(error) => {
                        self.fail_restore(format!("restored music position unavailable: {error}"));
                        return;
                    }
                },
                _ => None,
            };
            match audio.restore_snapshot(target.0, native) {
                Ok(generation) => self.note(format!(
                    "audio restored at {}, generation {generation}, with no history",
                    target.0
                )),
                Err(error) => {
                    self.fail_restore(format!("audio could not be restored: {error}"));
                    return;
                }
            }
        }
        if let Some(bridge) = &native_bridge {
            bridge.finish_reconstruction();
            // The host clock driver stays idle (no running or held credit)
            // until Play, which resumes the owner from its restored cut.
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
        let generation = session.generation();
        let visual_map_ids = session.visual_map_dependencies().to_vec();
        let session_state = session.state();
        let accuracy_pause = session.accuracy_stop().map(ToString::to_string);
        let movie_active = session.movie_state().state_4c;
        let input_context = session.world().input_context();
        let battle_transition_sequence = session.world().battle_transition.sequence;
        let music_current = session.world().audio.bgm_playing_bank.is_some();
        let title_flags =
            lycoris_engine::boot::TitleScriptFlags::from_event_flags(&session.interpreter().flags);
        let save_load = session.world().messages.windows.save_load_snapshot();
        let settings_request = session.camp_settings_request();
        let native_save_bgm_state = session.world().native_save_bgm_state();
        let controlled_face = controlled_face_of(session);
        let party = party_facts_of(session);
        let touch = touch_facts_of(session);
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
        self.halted = accuracy_pause.is_some();
        if self.halted {
            if let Some(audio) = self.audio.control.as_ref() {
                audio.pause();
            }
            if let Err(error) = self.movie.halt_for_accuracy() {
                self.note(format!("accuracy media pause failed: {error}"));
            }
        }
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
            status.party = party;
            status.touch = touch;
            status.native_battle_camera_mode = native_battle_camera_mode;
            status.title_field_task_readiness = title_field_task_readiness;
            status.native_title_reset = native_title_reset;
            status.native_title_after_reset_prepared = native_title_after_reset_prepared;
            status.native_reset_display_masked = native_reset_display_masked;
            status.input_context = input_context;
            status.battle_transition_sequence = battle_transition_sequence;
            status.music_current = music_current;
            status.current_event = current_event;
            status.boundary_reports.push(BoundaryOutcome {
                epoch,
                target: target.0,
                digest,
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
        } else if movie_active {
            // A movie owns presentation. No first-picture ACK will arrive.
            self.finish_restored_playback();
        }
    }

    fn fail_restore(&mut self, message: String) {
        self.playing = false;
        self.event_skip_resume = false;
        self.update(|status| status.event_skip = false);
        self.restore_snapshot = None;
        self.restored = None;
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
                .ok_or_else(|| io::Error::other("initial picture not published"))
        })();
        match outcome {
            Ok(lease) => {
                self.first_picture_armed = false;
                self.awaiting_first_picture = Some((epoch, Tick(0)));
                self.first_picture_started = Some(Instant::now());
                self.resync = true;
                // Publish the hold before offering the exact picture so the
                // picture worker keeps its one first-picture packet.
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
            && let Err(error) = owner.set_driver_activity(DriverActivity::Stopped)
        {
            self.note(format!("title sound stop failed: {error}"));
        }
        // Join the independent host driver before invalidating its session cut.
        self.bgm.take();
        self.title_bgm.take();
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
        self.halted = false;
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
            status.party = None;
            status.touch = None;
            status.native_battle_camera_mode = None;
            // Keep the last session's policy for the report until start().
            status.preparation_pending = false;
            status.visual_map_ids.clear();
            status.first_picture_pending = None;
            status.step_target_runs = None;
            status.capture_hold_pending = None;
            status.transition_picture_pending = None;
            status.history_entries = 0;
            status.history_bytes = 0;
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
            .ok_or_else(|| "picture refresh: no active session".to_owned())?;
        let tick = session.tick();
        let lease = session
            .lease(tick)
            .ok_or_else(|| format!("tick {} has no picture to refresh", tick.0))?;
        self.mailbox.retire(session.generation(), epoch);
        if let (Some(channel), Some(page)) =
            (self.overlay.as_ref(), live_page_at(session, epoch, tick))
        {
            channel.publish(page);
        }
        self.mailbox
            .offer(lease, epoch)
            .map_err(|error| format!("tick {} picture refresh was refused: {error:?}", tick.0))
    }

    /// Snapshot the session at its current Run boundary. The export freezes
    /// music with a Save freeze; the next Play resumes it
    /// (`resume_bgm_after_export` through [`Worker::resume_bgm_host`]).
    fn capture_lycostate(&mut self, reply: SyncSender<Result<SessionSnapshot, String>>) {
        self.mute_motor_publication();
        self.playing = false;
        self.step_budget = 0;
        self.freeze_for_capture.store(false, Ordering::Release);
        if let Some(bgm) = &self.bgm {
            bgm.set_activity(DriverActivity::Stopped);
        }
        if let Some(audio) = self.audio.control.as_ref() {
            audio.pause();
        }
        let result = (|| -> Result<SessionSnapshot, String> {
            if let Some(owner) = &self.audio.retained_title_sound {
                owner
                    .set_driver_activity(DriverActivity::Stopped)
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
            // The flare coverage counters are simulation state that the
            // renderer measures, so the boundary carries the rows of
            // the latest painted picture at or before it; with none, a
            // restored flare starts as a new investigator.
            let coverage = self
                .lens_flare_coverage
                .rows_for(self.epoch.load(Ordering::Acquire), target);
            session.set_lens_flare_coverage(coverage);
            let export = session
                .export_snapshot(lycoris_snapshot::CODEC)
                .map_err(|error| format!("session snapshot failed: {error}"))?;
            if export.tick != target.0 {
                return Err(format!(
                    "session snapshot names tick {} at boundary {}",
                    export.tick, target.0
                ));
            }
            let generation = session.generation();
            let movie_active = session.movie_state().state_4c;
            let lease = session
                .lease(target)
                .ok_or_else(|| format!("saved tick {} has no picture", target.0))?;
            // Keep the presentation epoch: movie/dissolve media belongs to it and
            // must remain available while the shell serializes the save. Clear
            // only queued leases, then republish the exact frozen boundary.
            let epoch = self.epoch.load(Ordering::Acquire);
            self.mailbox.retire(generation, epoch);
            self.awaiting_first_picture = (!movie_active).then_some((epoch, target));
            self.first_picture_started = (!movie_active).then(Instant::now);
            self.first_picture_timeout = FIRST_PICTURE_TIMEOUT;
            self.first_picture_armed = false;
            self.resync = true;
            self.update(|status| {
                status.epoch = epoch;
                status.publish_boundary(target, boundary_map);
                status.runs_executed = target.0;
                status.last_digest = export.digest.clone();
                status.first_picture_pending = (!movie_active).then_some(target);
                status.boundary_reports.push(BoundaryOutcome {
                    epoch,
                    target: target.0,
                    digest: export.digest.clone(),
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
            self.mailbox.offer(lease, epoch).map_err(|error| {
                format!("saved tick {} picture was refused: {error:?}", target.0)
            })?;
            Ok(SessionSnapshot {
                tick: export.tick,
                digest: export.digest,
                generation: generation.0,
                bytes: export.bytes,
            })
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

    fn apply_accuracy_fault(
        &mut self,
        epoch: u64,
        fault: lycoris_engine::accuracy::UnsupportedBehavior,
    ) {
        if self.halted || self.epoch.load(Ordering::Acquire) != epoch {
            return;
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Ok(Some(message)) = session
            .record_preview_limitation(fault, "unsupported picture output left out; play continues")
        {
            crate::accuracy_log::record(&message);
        }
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
            self.event_skip_resume = false;
            self.update(|status| status.event_skip = false);
            self.release();
            self.note(format!("first picture preparation failed: {message}"));
            self.set_phase(PlaybackPhase::Failed { message });
        } else if self.restored.is_none() {
            self.finish_restored_playback();
        }
        self.refresh_motor_publication();
    }

    fn finish_restored_playback(&mut self) {
        self.update(|status| status.event_skip = false);
        if std::mem::take(&mut self.event_skip_resume) && !self.halted {
            if let Err(error) = self.resume_bgm_host() {
                self.apply_bgm_source_fault(error);
                return;
            }
            self.playing = true;
            self.set_phase(PlaybackPhase::Playing);
        }
        // Pause cancels auto-play. A subsequent explicit Play may already
        // have arrived while waiting for the picture and deferred audio.
        self.resume_audio_if_ready();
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
                "playback.capture_hold: tick {} not painted after {} seconds; capture may be missing",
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
        if let Some(audio) = self.audio.control.as_ref() {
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

    /// While the window can't be seen, a hold would stop the game until it is
    /// back; the game carries on instead, as it does behind the window.
    fn release_holds_while_hidden(&mut self) {
        if !self.host_frames.hidden() {
            return;
        }
        if let Some((epoch, tick)) = self.awaiting_first_picture {
            self.finish_first_picture(epoch, tick, Ok(()));
        }
        if let Some((epoch, tick)) = self.awaiting_capture {
            self.release_capture_hold(epoch, tick, false);
        }
        if let Some((epoch, tick, _)) = self.awaiting_transition_picture {
            self.finish_transition_picture(epoch, tick, Ok(()));
        }
    }

    /// Push the picture holds' deadlines back by the time the host has not
    /// shown the game picture. A hold waits for a painted picture, and none
    /// can be painted while Settings or a menu covers the game.
    fn stop_hold_clocks_while_unseen(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.hold_clock_at);
        self.hold_clock_at = now;
        let count = self.host_frames.count();
        if count != self.host_frames_seen {
            self.host_frames_seen = count;
            self.host_frame_at = Some(now);
        }
        let unseen = self
            .host_frame_at
            .is_some_and(|at| now.saturating_duration_since(at) > HOST_FRAME_GRACE);
        if !unseen {
            return;
        }
        for started in [
            &mut self.first_picture_started,
            &mut self.capture_hold_started,
            &mut self.transition_picture_started,
        ] {
            if let Some(at) = started.as_mut() {
                *at = at.checked_add(elapsed).unwrap_or(*at);
            }
        }
    }

    /// A transition picture that was never acknowledged while the game was on
    /// screen releases its hold: the boundary may show without its painted
    /// endpoint, and the game carries on.
    fn expire_transition_picture(&mut self, now: Instant) {
        if let (Some((epoch, tick, boundary)), Some(started)) = (
            self.awaiting_transition_picture,
            self.transition_picture_started,
        ) && now.saturating_duration_since(started) >= FIRST_PICTURE_TIMEOUT
        {
            self.note(format!(
                "{boundary:?} picture admission: tick {} not painted after {} seconds; playback continued",
                tick.0,
                FIRST_PICTURE_TIMEOUT.as_secs(),
            ));
            self.finish_transition_picture(epoch, tick, Ok(()));
        }
    }

    /// As [`Self::expire_transition_picture`], for a session's first picture.
    fn expire_first_picture(&mut self, now: Instant) {
        if let (Some((epoch, tick)), Some(started)) =
            (self.awaiting_first_picture, self.first_picture_started)
            && now.saturating_duration_since(started) >= self.first_picture_timeout
        {
            let seconds = self.first_picture_timeout.as_secs();
            self.note(format!(
                "first picture admission: epoch {epoch}, tick {} not painted after {seconds} seconds; playback continued",
                tick.0,
            ));
            self.finish_first_picture(epoch, tick, Ok(()));
        }
    }
}

/// The measurement note for a Run charged whole to [`Stage::ScriptWorld`].
///
/// [`annotate_run_stages`] attaches it to a status carrying no stage rows at
/// all, so its empty rows never read as measured.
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
/// Leaves [`annotate_run_stages`]'s note in place when the status carries no
/// stage rows, so a run that measured nothing reports a note rather than three
/// empty exclusive rows that would read as "measured and fine".
///
/// With rows the three notes are **cleared**: the rows are exclusive now, the
/// budget columns are readable, and the set carries `cpu_proxy` and
/// `calibrated` so the basis travels with the numbers into the JSON.
pub fn record_run_stages(timings: &mut crate::metrics::StageTimings, status: &SimulationStatus) {
    if status.stage_rows.is_empty() {
        annotate_run_stages(timings);
        return;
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
}

/// The pad Run `tick` reads from a verification schedule: the latest entry
/// at or before it, with edges against the Run before.
fn scheduled_pad(schedule: &[(u64, u16, [u8; 4])], tick: u64) -> lycoris_engine::pad::Ps2PadState {
    let entry = |tick: u64| {
        schedule
            .iter()
            .filter(|(at, _, _)| *at <= tick)
            .max_by_key(|(at, _, _)| *at)
            .map_or((0, [128; 4]), |(_, mask, sticks)| (*mask, *sticks))
    };
    let (previous, _) = entry(tick.saturating_sub(1));
    let (held, sticks) = entry(tick);
    let mut pad = lycoris_engine::pad::Ps2PadState {
        connected: true,
        held: previous,
        ..Default::default()
    };
    // Right, left, up, down, triangle, circle, cross, square, L1, R1, L2, R2.
    let pressure = [
        32, 128, 16, 64, 4096, 8192, 16384, 32768, 1024, 2048, 256, 512,
    ]
    .map(|bit: u16| if held & bit != 0 { 255 } else { 0 });
    pad.sample(true, held, sticks, pressure);
    pad
}

#[cfg(test)]
#[path = "../tests/unit/simulation_worker/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/simulation_worker/field_control_boundary_tests.rs"]
mod field_control_boundary_tests;

/// Bounded, verification-only camera report at an explicitly requested capture.
pub(crate) fn report_field_camera(world: &lycoris_engine::world::World, tick: u64) {
    if std::env::var_os("LYCORIS_PERSISTENT_CAPTURE").is_some()
        && let Some(seed) = &world.session_seed
    {
        // Opt-in report at an already requested completed capture boundary.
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
                    "sha256":lycoris_core::digest::Digest::digest_hex(&bytes)})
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
        if let lycoris_engine::message::window::WindowProcessState::FieldItemGet(window) =
            &process.state
        {
            eprintln!(
                "FIELD_WINDOW_CAPTURE tick={tick} id={} item_get phase={:?} item={} result={}",
                process.id, window.phase, window.item, window.result
            );
        }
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
        // `LYCORIS_FIELD_POSE_TRACKS=name,name` also prints those posed rows
        // of every actor that has them, to compare one node against a dump.
        if let Some(names) = std::env::var("LYCORIS_FIELD_POSE_TRACKS").ok() {
            for actor in world.actors.iter() {
                let pose = &actor.animation.pose;
                for name in names.split(',') {
                    if let Some(index) =
                        (0..pose.len()).find(|&i| pose.name(i) == Some(name.as_bytes()))
                    {
                        eprintln!(
                            "FIELD_POSE_TRACK tick={tick} character={} variant={} track={name} row={:?}",
                            actor.number,
                            actor.packed,
                            pose.row(index)
                        );
                    }
                }
            }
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
