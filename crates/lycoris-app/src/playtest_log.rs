//! Bounded host journal. Diagnostic producers only enqueue; the worker owns I/O.
//! Counts are lower bounds from sparse reports, and states capture a later safe
//! host boundary rather than claiming to reproduce the exact faulting Run.
use lycoris_core::sha256::Sha256;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const SCHEMA_VERSION: u32 = 2;
const QUEUE_CAPACITY: usize = 256;
const MAX_MESSAGE_BYTES: usize = 4096;
const MAX_JSON_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ISSUES: usize = 256;
const MAX_CATALOG: usize = 2048;
const MAX_AUXILIARY: usize = 128;
const MAX_CONTEXTS: usize = 128;
const MAX_COUNTERS: usize = 1024;
const MAX_PENDING: usize = 8;
const MAX_CAPTURES: usize = 32;
const MAX_ATTEMPTS: usize = 64;
const MAX_AUTOMATIC_CAPTURES: usize = 16;
const MAX_MANUAL_CAPTURES: usize = 12;
const MAX_ROLLING_CHECKPOINTS: usize = 3;
const MAX_EVENTS: usize = 1024;
const MAX_MARK_SUMMARIES: usize = 64;
const MAX_UNFINISHED_MANUAL_MARKS: u64 = 64;
const MAX_SCREENSHOT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_QUEUED_SCREENSHOT_BYTES: u64 = 128 * 1024 * 1024;
const SCREENSHOT_BUDGET: u64 = 128 * 1024 * 1024;
const MARK_BUDGET: u64 = 16 * 1024 * 1024;
const DIAGNOSTIC_BUDGET: u64 = 32 * 1024 * 1024;
const MANUAL_BYTE_RESERVE: u64 = 64 * 1024 * 1024;
const CHECKPOINT_BYTE_RESERVE: u64 = 64 * 1024 * 1024;
const MAX_STATE_BYTES: u64 = 64 * 1024 * 1024;
const STATE_BUDGET: u64 = 512 * 1024 * 1024;
const EXECUTABLE_BUDGET: u64 = 256 * 1024 * 1024;
/// The game binary's name inside `builds/<hash>/`.
const ARCHIVED_EXECUTABLE: &str = if cfg!(windows) {
    "lycoris-game.exe"
} else {
    "lycoris-game"
};
const FLUSH_INTERVAL: Duration = Duration::from_secs(5);
const ISSUE_SETTLE: Duration = Duration::from_millis(250);
const CAPTURE_RETRY: Duration = Duration::from_secs(30);
const AUTOMATIC_INTERVAL: Duration = Duration::from_secs(5);
const CAPTURE_TIMING: &str = "next_safe_host_boundary_after_diagnostic_not_fault_exact";
const COUNT_INTERPRETATION: &str = "reported_occurrence_lower_bound is cumulative from sparse form counters; shared_overflow counts are retained as context and prove at most one current-form observation per changed count; diagnostic_messages counts reports, not exact occurrences";

static ACTIVE: OnceLock<Mutex<Option<Recorder>>> = OnceLock::new();
static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CaptureKind {
    Initial,
    Periodic,
    Manual,
    Issue,
}

impl CaptureKind {
    fn name(self) -> &'static str {
        match self {
            Self::Initial => "initial",
            Self::Periodic => "periodic",
            Self::Manual => "manual",
            Self::Issue => "issue",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CaptureRequest {
    pub id: u64,
    pub path: PathBuf,
    pub kind: CaptureKind,
    pub issue_ids: Vec<String>,
    pub max_bytes: u64,
    pub manual_mark_id: Option<u64>,
    pub requested_context: BoundaryContext,
    pub requested_elapsed_ms: u64,
}

/// The map is supplied by the current simulation boundary, never an old live hint.
/// Shell runtime replacement and playback transport epochs are separate owners.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BoundaryContext {
    pub runtime_epoch: Option<u64>,
    pub playback_epoch: Option<u64>,
    pub field_generation: u64,
    pub tick: Option<u64>,
    pub map: Option<u32>,
    pub map_tick: Option<u64>,
    pub presented_frame: Option<u64>,
}

#[derive(Debug, Clone)]
pub(crate) struct ScreenshotRequest {
    pub mark_id: u64,
    pub path: PathBuf,
    pub max_bytes: u64,
    pub requested_elapsed_ms: u64,
    pub requested_context: BoundaryContext,
}

#[derive(Debug, Clone)]
pub(crate) struct PresentedScreenshot {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub presented_context: BoundaryContext,
    pub presented_frame: u64,
    pub presented_elapsed_ms: u64,
    pub picture_tick: Option<u64>,
    pub movie_frame: Option<u64>,
    pub picture_kind: String,
}

#[derive(Debug, Clone)]
pub(crate) enum RecorderEvent {
    ManualMarkDurable {
        mark_id: u64,
        requested_elapsed_ms: u64,
        durable_elapsed_ms: u64,
        screenshot: ScreenshotRequest,
    },
    ManualMarkFailed {
        mark_id: u64,
        error: String,
        completed_elapsed_ms: u64,
    },
    CaptureAdmitted {
        capture_id: u64,
        manual_mark_id: Option<u64>,
        requested_elapsed_ms: u64,
        admitted_elapsed_ms: u64,
    },
    CaptureRefused {
        manual_mark_id: Option<u64>,
        kind: CaptureKind,
        error: String,
        requested_elapsed_ms: u64,
        completed_elapsed_ms: u64,
    },
    CaptureCompleted {
        capture_id: u64,
        manual_mark_id: Option<u64>,
        result: Result<(), String>,
        completed_elapsed_ms: u64,
        boundary: BoundaryContext,
    },
    ScreenshotCompleted {
        mark_id: u64,
        result: Result<(), String>,
        completed_elapsed_ms: u64,
    },
}

impl RecorderEvent {
    fn manual_lifecycle(&self) -> bool {
        match self {
            Self::ManualMarkDurable { .. }
            | Self::ManualMarkFailed { .. }
            | Self::ScreenshotCompleted { .. } => true,
            Self::CaptureAdmitted { manual_mark_id, .. }
            | Self::CaptureRefused { manual_mark_id, .. }
            | Self::CaptureCompleted { manual_mark_id, .. } => manual_mark_id.is_some(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Status {
    pub session_dir: PathBuf,
    pub elapsed: Duration,
    pub unique_issues: usize,
    pub new_issues: usize,
    pub captures: usize,
    pub historical_captures: u64,
    pub capture_attempts: u64,
    pub manual_marks: u64,
    pub event_overflow: u64,
    pub capture_bytes: u64,
    pub pending_captures: usize,
    pub dropped_diagnostics: u64,
    pub last_error: Option<String>,
}

struct Shared {
    started: Instant,
    status: Mutex<Status>,
    requests: Mutex<VecDeque<CaptureRequest>>,
    dropped: AtomicU64,
    boundary: Mutex<BoundaryContext>,
    events: Mutex<VecDeque<RecorderEvent>>,
    event_overflow: AtomicU64,
    next_mark: AtomicU64,
    screenshot_bytes: AtomicU64,
    unfinished_manual_marks: AtomicU64,
    #[cfg(test)]
    clock_ms: Mutex<Option<u64>>,
}

impl Shared {
    fn elapsed_ms(&self) -> u64 {
        #[cfg(test)]
        if let Ok(clock) = self.clock_ms.lock()
            && let Some(elapsed) = *clock
        {
            return elapsed;
        }
        elapsed_ms(self.started)
    }
}

struct Recorder {
    sender: SyncSender<Command>,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<io::Result<()>>>,
    session_dir: PathBuf,
}

enum Command {
    Record {
        message: String,
        truncated: bool,
        boundary: BoundaryContext,
    },
    Capture(CaptureKind, String, BoundaryContext, u64),
    Manual {
        id: u64,
        note: String,
        context: BoundaryContext,
        requested_elapsed_ms: u64,
        requested_unix_ms: u64,
    },
    Screenshot {
        mark_id: u64,
        result: Result<PresentedScreenshot, String>,
        charged_bytes: u64,
    },
    Complete {
        id: u64,
        path: PathBuf,
        result: Result<(), String>,
        boundary: BoundaryContext,
    },
    Stop,
    #[cfg(test)]
    Barrier(SyncSender<()>),
}

pub(crate) fn start(root: impl AsRef<Path>) -> io::Result<PathBuf> {
    if active().lock().map_err(poisoned)?.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "playtest recording is already active",
        ));
    }
    // Initialization and joining are outside the global lock used by producers.
    let recorder = Recorder::start(root.as_ref())?;
    let directory = recorder.session_dir.clone();
    let mut current = active().lock().map_err(poisoned)?;
    if current.is_some() {
        drop(current);
        recorder.stop()?;
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "playtest recording is already active",
        ));
    }
    *current = Some(recorder);
    Ok(directory)
}

pub(crate) fn stop() -> io::Result<Option<PathBuf>> {
    let recorder = active().lock().map_err(poisoned)?.take();
    recorder.map(Recorder::stop).transpose()
}

pub(crate) fn status() -> Option<Status> {
    active().lock().ok()?.as_ref()?.status()
}

/// True means an active journal handled the diagnostic, including queue drops.
/// The caller must then avoid its synchronous legacy file writer.
pub(crate) fn record(message: &str) -> bool {
    let Ok(current) = active().lock() else {
        return false;
    };
    let Some(recorder) = current.as_ref() else {
        return false;
    };
    recorder.record(message);
    true
}

pub(crate) fn request_capture(kind: CaptureKind, note: &str) -> bool {
    active()
        .lock()
        .ok()
        .and_then(|current| {
            current
                .as_ref()
                .map(|recorder| recorder.request_capture(kind, note))
        })
        .unwrap_or(false)
}

/// The returned ID means only that the worker command was accepted. The UI may
/// acknowledge durability only after receiving ManualMarkDurable.
pub(crate) fn request_manual_mark(context: BoundaryContext, note: &str) -> Result<u64, String> {
    let current = active()
        .lock()
        .map_err(|_| "playtest recorder lock poisoned".to_owned())?;
    current
        .as_ref()
        .ok_or_else(|| "playtest recording is not active".to_owned())?
        .request_manual_mark(context, note)
}

pub(crate) fn publish_boundary_context(context: BoundaryContext) -> bool {
    let Ok(current) = active().lock() else {
        return false;
    };
    let Some(recorder) = current.as_ref() else {
        return false;
    };
    let Ok(mut boundary) = recorder.shared.boundary.lock() else {
        return false;
    };
    *boundary = context;
    true
}

pub(crate) fn recording_elapsed_ms() -> Option<u64> {
    Some(active().lock().ok()?.as_ref()?.shared.elapsed_ms())
}

pub(crate) fn take_event() -> Option<RecorderEvent> {
    active().lock().ok()?.as_ref()?.take_event()
}

pub(crate) fn complete_manual_screenshot(
    mark_id: u64,
    result: Result<PresentedScreenshot, String>,
) -> bool {
    active()
        .lock()
        .ok()
        .and_then(|current| {
            current
                .as_ref()
                .map(|recorder| recorder.complete_manual_screenshot(mark_id, result))
        })
        .unwrap_or(false)
}

pub(crate) fn take_capture_request() -> Option<CaptureRequest> {
    active().lock().ok()?.as_ref()?.take_capture_request()
}

/// A false return asks the capture owner to retry this completion later.
pub(crate) fn complete_capture(request: &CaptureRequest, result: Result<(), String>) -> bool {
    complete_capture_with_context(request, result, BoundaryContext::default())
}

pub(crate) fn complete_capture_with_context(
    request: &CaptureRequest,
    result: Result<(), String>,
    boundary: BoundaryContext,
) -> bool {
    active()
        .lock()
        .ok()
        .and_then(|current| {
            current
                .as_ref()
                .map(|recorder| recorder.complete_capture_with_context(request, result, boundary))
        })
        .unwrap_or(false)
}

fn active() -> &'static Mutex<Option<Recorder>> {
    ACTIVE.get_or_init(|| Mutex::new(None))
}

fn poisoned<T>(_: std::sync::PoisonError<T>) -> io::Error {
    io::Error::other("playtest journal lock poisoned")
}

impl Recorder {
    fn start(root: &Path) -> io::Result<Self> {
        Self::start_with_archive(root, true)
    }

    fn start_with_archive(root: &Path, archive: bool) -> io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
        let (ready, initialized) = mpsc::sync_channel(1);
        let shared = Arc::new(Shared {
            started: Instant::now(),
            status: Mutex::new(Status {
                session_dir: PathBuf::new(),
                elapsed: Duration::ZERO,
                unique_issues: 0,
                new_issues: 0,
                captures: 0,
                historical_captures: 0,
                capture_attempts: 0,
                manual_marks: 0,
                event_overflow: 0,
                capture_bytes: 0,
                pending_captures: 0,
                dropped_diagnostics: 0,
                last_error: None,
            }),
            requests: Mutex::new(VecDeque::new()),
            dropped: AtomicU64::new(0),
            boundary: Mutex::new(BoundaryContext::default()),
            events: Mutex::new(VecDeque::new()),
            event_overflow: AtomicU64::new(0),
            next_mark: AtomicU64::new(1),
            screenshot_bytes: AtomicU64::new(0),
            unfinished_manual_marks: AtomicU64::new(0),
            #[cfg(test)]
            clock_ms: Mutex::new(None),
        });
        let worker_shared = shared.clone();
        let root = root.to_path_buf();
        let worker = thread::Builder::new()
            .name("lycoris-playtest-log".into())
            .spawn(move || {
                let mut journal = match Journal::new(&root, worker_shared, archive) {
                    Ok(journal) => journal,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return Ok(());
                    }
                };
                let _ = ready.send(Ok(journal.report.session_dir.clone()));
                journal.run(receiver)
            })?;
        let session_dir = initialized
            .recv()
            .map_err(|_| io::Error::other("playtest worker initialization failed"))??;
        Ok(Self {
            sender,
            shared,
            worker: Some(worker),
            session_dir,
        })
    }

    fn record(&self, message: &str) {
        let truncated = message.len() > MAX_MESSAGE_BYTES;
        let command = Command::Record {
            message: bounded(message, MAX_MESSAGE_BYTES),
            truncated,
            boundary: self
                .shared
                .boundary
                .lock()
                .map(|value| value.clone())
                .unwrap_or_default(),
        };
        if self.sender.try_send(command).is_err() {
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn request_capture(&self, kind: CaptureKind, note: &str) -> bool {
        if kind == CaptureKind::Manual {
            return self
                .request_manual_mark(
                    self.shared
                        .boundary
                        .lock()
                        .map(|value| value.clone())
                        .unwrap_or_default(),
                    note,
                )
                .is_ok();
        }
        self.sender
            .try_send(Command::Capture(
                kind,
                bounded(note, MAX_MESSAGE_BYTES),
                self.shared
                    .boundary
                    .lock()
                    .map(|value| value.clone())
                    .unwrap_or_default(),
                self.shared.elapsed_ms(),
            ))
            .is_ok()
    }

    fn request_manual_mark(&self, context: BoundaryContext, note: &str) -> Result<u64, String> {
        if self
            .shared
            .unfinished_manual_marks
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                (count < MAX_UNFINISHED_MANUAL_MARKS).then_some(count + 1)
            })
            .is_err()
        {
            return Err("unfinished manual mark limit reached; this mark was not persisted".into());
        }
        let id = self.shared.next_mark.fetch_add(1, Ordering::Relaxed);
        let sent = self
            .sender
            .try_send(Command::Manual {
                id,
                note: bounded(note, MAX_MESSAGE_BYTES),
                context,
                requested_elapsed_ms: self.shared.elapsed_ms(),
                requested_unix_ms: unix_ms(),
            })
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => {
                    "playtest command queue is full; this mark was not persisted".to_owned()
                }
                mpsc::TrySendError::Disconnected(_) => {
                    "playtest worker disconnected; this mark was not persisted".to_owned()
                }
            });
        if let Err(error) = sent {
            self.shared
                .unfinished_manual_marks
                .fetch_sub(1, Ordering::Relaxed);
            return Err(error);
        }
        Ok(id)
    }

    fn complete_manual_screenshot(
        &self,
        mark_id: u64,
        result: Result<PresentedScreenshot, String>,
    ) -> bool {
        let result = result
            .and_then(|image| {
                if image.rgba.len() as u64 > MAX_STATE_BYTES {
                    Err("presented screenshot exceeds the raw RGBA byte budget".into())
                } else {
                    Ok(image)
                }
            })
            .map_err(|error| bounded(&error, MAX_MESSAGE_BYTES));
        let charged_bytes = result.as_ref().map_or(0, |image| image.rgba.len() as u64);
        if self
            .shared
            .screenshot_bytes
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |bytes| {
                bytes
                    .checked_add(charged_bytes)
                    .filter(|total| *total <= MAX_QUEUED_SCREENSHOT_BYTES)
            })
            .is_err()
        {
            return false;
        }
        if self
            .sender
            .try_send(Command::Screenshot {
                mark_id,
                result,
                charged_bytes,
            })
            .is_err()
        {
            self.shared
                .screenshot_bytes
                .fetch_sub(charged_bytes, Ordering::Relaxed);
            return false;
        }
        true
    }

    fn take_capture_request(&self) -> Option<CaptureRequest> {
        self.shared.requests.lock().ok()?.pop_front()
    }

    fn take_event(&self) -> Option<RecorderEvent> {
        let event = self.shared.events.lock().ok()?.pop_front()?;
        if matches!(
            event,
            RecorderEvent::ManualMarkFailed { .. } | RecorderEvent::ScreenshotCompleted { .. }
        ) {
            let _ = self.shared.unfinished_manual_marks.fetch_update(
                Ordering::Relaxed,
                Ordering::Relaxed,
                |count| Some(count.saturating_sub(1)),
            );
        }
        Some(event)
    }

    fn complete_capture(&self, request: &CaptureRequest, result: Result<(), String>) -> bool {
        self.complete_capture_with_context(request, result, BoundaryContext::default())
    }

    fn complete_capture_with_context(
        &self,
        request: &CaptureRequest,
        result: Result<(), String>,
        boundary: BoundaryContext,
    ) -> bool {
        self.sender
            .try_send(Command::Complete {
                id: request.id,
                path: request.path.clone(),
                result: result.map_err(|error| bounded(&error, MAX_MESSAGE_BYTES)),
                boundary,
            })
            .is_ok()
    }

    fn status(&self) -> Option<Status> {
        let mut status = self.shared.status.lock().ok()?.clone();
        status.elapsed = Duration::from_millis(self.shared.elapsed_ms());
        status.dropped_diagnostics = self.shared.dropped.load(Ordering::Relaxed);
        Some(status)
    }

    fn stop(mut self) -> io::Result<PathBuf> {
        let _ = self.sender.send(Command::Stop);
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| io::Error::other("playtest worker panicked"))??;
        }
        Ok(self.session_dir.clone())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if self.worker.is_some() {
            // Best effort on unwinding; ordinary shutdown uses stop and joins.
            let _ = self.sender.try_send(Command::Stop);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Identity {
    #[serde(default = "legacy_identity_version")]
    version: u32,
    finding: String,
    opcode: Option<u64>,
    reason: String,
}

impl Identity {
    fn fingerprint(&self) -> String {
        let mut hasher = Sha256::new();
        // Length framing prevents ambiguities in user-facing semantic reasons.
        for component in [
            &self.finding,
            &self.opcode.map_or_else(|| "none".into(), |v| v.to_string()),
            &self.reason,
        ] {
            hasher.update(&(component.len() as u64).to_le_bytes());
            hasher.update(component.as_bytes());
        }
        format!("issue-v{}-{}", self.version, hasher.finish_hex())
    }
}

fn legacy_identity_version() -> u32 {
    1
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Context {
    mode: String,
    qualification: String,
    tick: Option<u64>,
    map: Option<u64>,
    offset: Option<u64>,
    slot: Option<u64>,
    script: Option<u64>,
    #[serde(default)]
    runtime_epoch: Option<u64>,
    #[serde(default)]
    playback_epoch: Option<u64>,
    #[serde(default)]
    actor_index: Option<u64>,
    #[serde(default)]
    actor_generation: Option<u64>,
    #[serde(default)]
    voice_alias: Option<u64>,
    #[serde(default)]
    source_character: Option<u64>,
    #[serde(default)]
    source_variant: Option<u64>,
    #[serde(default)]
    counter_scope: Option<String>,
    #[serde(default)]
    reported_counter_value: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Encounter {
    elapsed_ms: u64,
    context: Context,
    continuation: String,
    message: String,
    raw_reason: String,
    producer_key: String,
}

struct Diagnostic {
    identity: Identity,
    context: Context,
    continuation: String,
    count: Option<u64>,
    raw_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Evidence {
    path: PathBuf,
    bytes: u64,
    sha256: String,
    application_identity: String,
    saved_tick: u64,
    saved_digest: String,
    source_hint: PathBuf,
    source_fingerprint: Option<String>,
    timing: String,
    capture_metadata: Option<serde_json::Value>,
}

fn evidence_receipt(evidence: &Evidence) -> (&Path, u64, &str, &str) {
    (
        &evidence.path,
        evidence.bytes,
        &evidence.sha256,
        &evidence.application_identity,
    )
}

fn same_evidence_receipt(left: &Evidence, right: &Evidence) -> bool {
    evidence_receipt(left) == evidence_receipt(right)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KnownIssue {
    identity: Identity,
    resolved: bool,
    reopened_count: u64,
    first_session: PathBuf,
    last_session: PathBuf,
    sessions_seen: u64,
    evidence: Option<Evidence>,
    #[serde(default)]
    evidence_history: Vec<Evidence>,
    #[serde(default)]
    raw_issue_ids: Vec<String>,
    #[serde(default)]
    resolved_raw_issue_ids: Vec<String>,
    #[serde(default)]
    resolution_history: VecDeque<serde_json::Value>,
    #[serde(default)]
    resolution_history_discarded: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Catalog {
    schema_version: u32,
    issues: BTreeMap<String, KnownIssue>,
    /// Immutable original v1 rows, including every evidence and resolution flag.
    #[serde(default)]
    legacy_issues: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
struct IssueReport {
    id: String,
    identity: Identity,
    known_before_session: bool,
    reopened: bool,
    diagnostic_messages: u64,
    reported_occurrence_lower_bound: u64,
    counter_resets_observed: u64,
    counter_context_overflow: bool,
    first: Encounter,
    last: Encounter,
    contexts: Vec<Context>,
    context_overflow: u64,
    previous_checkpoint: Option<Evidence>,
    evidence: Option<Evidence>,
    capture_error: Option<String>,
    raw_forms: BTreeMap<String, String>,
    raw_form_overflow: u64,
    producer_counters: BTreeMap<String, Counter>,
    shared_counter_messages: u64,
    shared_counter_observations: BTreeMap<String, Counter>,
}

#[derive(Debug, Clone, Default, Serialize)]
struct Counter {
    last: u64,
    lower_bound: u64,
    resets: u64,
    messages: u64,
}

struct Issue {
    report: IssueReport,
    counters: BTreeMap<String, Counter>,
    shared_counters: BTreeMap<String, Counter>,
    pending: Option<u64>,
    needs_capture: bool,
    retry_after: Instant,
}

#[derive(Debug, Clone, Serialize)]
struct CaptureRecord {
    id: u64,
    path: PathBuf,
    kind: CaptureKind,
    issue_ids: Vec<String>,
    note: String,
    timing: String,
    status: String,
    error: Option<String>,
    evidence: Option<Evidence>,
    max_bytes: u64,
    manual_mark_id: Option<u64>,
    requested_context: BoundaryContext,
    requested_elapsed_ms: u64,
    admitted_elapsed_ms: Option<u64>,
    completed_elapsed_ms: Option<u64>,
    boundary: Option<BoundaryContext>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ScreenshotEvidence {
    path: PathBuf,
    bytes: u64,
    sha256: String,
    width: u32,
    height: u32,
    presented_context: BoundaryContext,
    presented_frame: u64,
    presented_elapsed_ms: u64,
    picture_tick: Option<u64>,
    movie_frame: Option<u64>,
    picture_kind: String,
    relation_to_request: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManualMark {
    schema_version: u32,
    id: u64,
    requested_unix_ms: u64,
    requested_elapsed_ms: u64,
    durable_elapsed_ms: Option<u64>,
    requested_context: BoundaryContext,
    note: String,
    state_status: String,
    capture_id: Option<u64>,
    state_admitted_elapsed_ms: Option<u64>,
    state_completed_elapsed_ms: Option<u64>,
    state_error: Option<String>,
    state_evidence: Option<Evidence>,
    state_boundary: Option<BoundaryContext>,
    screenshot_status: String,
    screenshot_error: Option<String>,
    screenshot_completed_elapsed_ms: Option<u64>,
    screenshot: Option<ScreenshotEvidence>,
}

#[derive(Debug, Clone, Serialize)]
struct Auxiliary {
    elapsed_ms: u64,
    truncated: bool,
    message: String,
}

#[derive(Debug, Default, Serialize)]
struct ExecutableInfo {
    package_version: String,
    application_identity: Option<String>,
    sha256: Option<String>,
    current_path: Option<PathBuf>,
    archived_path: Option<PathBuf>,
    archive_bytes: u64,
    error: Option<String>,
}

#[derive(Serialize)]
struct SessionReport {
    schema_version: u32,
    session_dir: PathBuf,
    started_unix_ms: u64,
    elapsed_ms: u64,
    finalized: bool,
    count_interpretation: &'static str,
    capture_timing: &'static str,
    source_required_for_replay: bool,
    executable: ExecutableInfo,
    state_budget_bytes: u64,
    executable_budget_bytes: u64,
    retained_state_bytes: u64,
    retained_executable_bytes: u64,
    dropped_diagnostics: u64,
    issue_overflow: u64,
    catalog_overflow: u64,
    auxiliary_discarded: u64,
    filtered_fixture_diagnostics: u64,
    capture_requests_refused: u64,
    capture_attempts: u64,
    historical_saved_captures: u64,
    capture_history_discarded: u64,
    manual_marks: u64,
    manual_mark_history_discarded: u64,
    manual_mark_bytes: u64,
    retained_screenshot_bytes: u64,
    diagnostic_journal_bytes: u64,
    diagnostic_journal_dropped: u64,
    event_overflow: u64,
    automatic_capacity: usize,
    manual_capacity: usize,
    rolling_checkpoint_capacity: usize,
    boundary: BoundaryContext,
    last_error: Option<String>,
    issues: BTreeMap<String, IssueReport>,
    auxiliary: VecDeque<Auxiliary>,
    captures: Vec<CaptureRecord>,
    marks: VecDeque<ManualMark>,
    marks_directory: PathBuf,
    diagnostic_journal: PathBuf,
}

struct Journal {
    root: PathBuf,
    _root_lock: File,
    evidence_allowed: bool,
    shared: Arc<Shared>,
    report: SessionReport,
    catalog: Catalog,
    issues: BTreeMap<String, Issue>,
    next_capture: u64,
    dirty: bool,
    next_flush: Instant,
    checked_evidence: BTreeMap<String, bool>,
    next_automatic: Instant,
}

impl Journal {
    fn new(root: &Path, shared: Arc<Shared>, archive: bool) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        let root = fs::canonicalize(root)?;
        ensure_directory(&root)?;
        let lock_path = root.join(".recorder.lock");
        if lock_path.exists() {
            ordinary_file(&lock_path)?;
        }
        let root_lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        root_lock.try_lock().map_err(|error| {
            io::Error::other(format!(
                "playtest root is already in use or could not be locked: {error}"
            ))
        })?;
        // Corrupt/unsupported catalogs must remain intact for repair. Starting
        // an empty replacement would silently discard persistent deduplication.
        let versioned_catalog = root.join("known-issues-v2.json");
        let legacy_catalog = root.join("known-issues.json");
        let catalog = load_catalog(if versioned_catalog.exists() {
            &versioned_catalog
        } else {
            &legacy_catalog
        })?;
        let sessions = root.join("sessions");
        fs::create_dir_all(&sessions)?;
        ensure_directory(&sessions)?;
        let stamp = unix_ms();
        let session_dir = sessions.join(format!(
            "session-{stamp}-{}-{}",
            std::process::id(),
            NEXT_SESSION.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&session_dir)?;
        fs::create_dir(session_dir.join("captures"))?;
        fs::create_dir(session_dir.join("marks"))?;
        let executable = if archive {
            archive_executable(&root)
        } else {
            ExecutableInfo {
                package_version: env!("CARGO_PKG_VERSION").into(),
                error: Some("executable archiving disabled for isolated unit fixture".into()),
                ..ExecutableInfo::default()
            }
        };
        let retained_state_bytes = retained_bytes(&root, false)?;
        let retained_executable_bytes = retained_bytes(&root, true)?;
        let evidence_allowed = !archive || executable.archived_path.is_some();
        let mut journal = Self {
            root: root.clone(),
            _root_lock: root_lock,
            evidence_allowed,
            shared,
            report: SessionReport {
                schema_version: SCHEMA_VERSION,
                session_dir: session_dir.clone(),
                started_unix_ms: stamp,
                elapsed_ms: 0,
                finalized: false,
                count_interpretation: COUNT_INTERPRETATION,
                capture_timing: CAPTURE_TIMING,
                source_required_for_replay: true,
                executable,
                state_budget_bytes: STATE_BUDGET,
                executable_budget_bytes: EXECUTABLE_BUDGET,
                retained_state_bytes,
                retained_executable_bytes,
                dropped_diagnostics: 0,
                issue_overflow: 0,
                catalog_overflow: 0,
                auxiliary_discarded: 0,
                filtered_fixture_diagnostics: 0,
                capture_requests_refused: 0,
                capture_attempts: 0,
                historical_saved_captures: 0,
                capture_history_discarded: 0,
                manual_marks: 0,
                manual_mark_history_discarded: 0,
                manual_mark_bytes: 0,
                retained_screenshot_bytes: retained_screenshot_bytes(&root)?,
                diagnostic_journal_bytes: 0,
                diagnostic_journal_dropped: 0,
                event_overflow: 0,
                automatic_capacity: MAX_AUTOMATIC_CAPTURES,
                manual_capacity: MAX_MANUAL_CAPTURES,
                rolling_checkpoint_capacity: MAX_ROLLING_CHECKPOINTS,
                boundary: BoundaryContext::default(),
                last_error: None,
                issues: BTreeMap::new(),
                auxiliary: VecDeque::new(),
                captures: Vec::new(),
                marks: VecDeque::new(),
                marks_directory: relative_path(&root, &session_dir.join("marks")),
                diagnostic_journal: relative_path(&root, &session_dir.join("diagnostics.jsonl")),
            },
            catalog,
            issues: BTreeMap::new(),
            next_capture: 1,
            dirty: true,
            next_flush: Instant::now() + FLUSH_INTERVAL,
            checked_evidence: BTreeMap::new(),
            next_automatic: Instant::now(),
        };
        if let Some(error) = journal.report.executable.error.clone() {
            journal.note_error(error);
        }
        journal.publish_status();
        journal.flush()?;
        Ok(journal)
    }

    fn run(&mut self, receiver: Receiver<Command>) -> io::Result<()> {
        loop {
            match receiver.recv_timeout(Duration::from_millis(100)) {
                Ok(Command::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Command::Record {
                    message,
                    truncated,
                    boundary,
                }) => self.record_message_at(message, truncated, boundary),
                Ok(Command::Capture(kind, note, context, requested_elapsed_ms)) => {
                    self.queue_capture_at(
                        kind,
                        note,
                        Vec::new(),
                        None,
                        context,
                        requested_elapsed_ms,
                    );
                }
                Ok(Command::Manual {
                    id,
                    note,
                    context,
                    requested_elapsed_ms,
                    requested_unix_ms,
                }) => {
                    self.manual_mark(id, note, context, requested_elapsed_ms, requested_unix_ms);
                }
                Ok(Command::Screenshot {
                    mark_id,
                    result,
                    charged_bytes,
                }) => {
                    self.complete_screenshot(mark_id, result);
                    self.shared
                        .screenshot_bytes
                        .fetch_sub(charged_bytes, Ordering::Relaxed);
                }
                Ok(Command::Complete {
                    id,
                    path,
                    result,
                    boundary,
                }) => self.complete_at(id, &path, result, boundary),
                #[cfg(test)]
                Ok(Command::Barrier(sender)) => {
                    self.schedule_issues(true);
                    self.publish_status();
                    let _ = sender.send(());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            self.schedule_issues(false);
            self.publish_status();
            if Instant::now() >= self.next_flush {
                if let Err(error) = self.flush() {
                    self.note_error(format!("playtest report save failed: {error}"));
                }
                self.next_flush = Instant::now() + FLUSH_INTERVAL;
            }
        }
        for capture in &mut self.report.captures {
            if capture.status == "pending" {
                capture.status = "failed".into();
                capture.completed_elapsed_ms = Some(self.shared.elapsed_ms());
                capture.error = Some("recording ended before capture completion".into());
            }
        }
        self.finalize_marks();
        if let Ok(mut requests) = self.shared.requests.lock() {
            requests.clear();
        }
        self.report.finalized = true;
        self.dirty = true;
        self.flush()
    }

    fn finalize_marks(&mut self) {
        // The report has only a bounded recent summary. All durable files must
        // receive a terminal outcome even after their summaries were evicted.
        let directory = self.root.join(&self.report.marks_directory);
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) => {
                self.note_error(format!("manual mark finalization scan failed: {error}"));
                return;
            }
        };
        for entry in entries {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(error) => {
                    self.note_error(format!("manual mark finalization entry failed: {error}"));
                    continue;
                }
            };
            let Some(id) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix("mark-"))
                .and_then(|name| name.strip_suffix(".json"))
                .and_then(|id| id.parse::<u64>().ok())
            else {
                continue;
            };
            if let Some(mut mark) = self.load_mark(id) {
                if mark.state_status != "pending" && mark.screenshot_status != "pending" {
                    continue;
                }
                if mark.state_status == "pending" {
                    mark.state_status = "failed".into();
                    mark.state_error = Some("recording ended before capture completion".into());
                    mark.state_completed_elapsed_ms = Some(self.shared.elapsed_ms());
                }
                if mark.screenshot_status == "pending" {
                    mark.screenshot_status = "failed".into();
                    mark.screenshot_error =
                        Some("recording ended before a presented screenshot was supplied".into());
                    mark.screenshot_completed_elapsed_ms = Some(self.shared.elapsed_ms());
                }
                if let Err(error) = self.save_mark(mark) {
                    self.note_error(format!("manual mark finalization failed: {error}"));
                }
            }
        }
    }

    fn record_message(&mut self, message: String, truncated: bool) {
        let boundary = self
            .shared
            .boundary
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default();
        self.record_message_at(message, truncated, boundary);
    }

    fn record_message_at(&mut self, message: String, truncated: bool, boundary: BoundaryContext) {
        eprintln!("simulation: {message}");
        self.dirty = true;
        let Some(mut diagnostic) = (!truncated).then(|| parse_diagnostic(&message)).flatten()
        else {
            self.auxiliary(message, truncated);
            return;
        };
        if fixture_diagnostic(&diagnostic) {
            self.report.filtered_fixture_diagnostics += 1;
            return;
        }
        diagnostic.context.runtime_epoch = boundary.runtime_epoch;
        diagnostic.context.playback_epoch = boundary.playback_epoch;
        let id = diagnostic.identity.fingerprint();
        let raw_id = Identity {
            version: 1,
            finding: diagnostic.identity.finding.clone(),
            opcode: diagnostic.identity.opcode,
            reason: semantic_reason(&diagnostic.raw_reason),
        }
        .fingerprint();
        let returned_resolved_raw = self
            .catalog
            .issues
            .get(&id)
            .is_some_and(|known| known.resolved_raw_issue_ids.contains(&raw_id));
        // Matches PreviewLimitations::encounter's raw producer key; semantic
        // coalescing must never merge alias/generation count=1 streams.
        let counter_key = format!(
            "{:?}:{:?}:{}:{:?}:{:?}:{}:{}",
            boundary.runtime_epoch,
            boundary.playback_epoch,
            diagnostic.identity.finding,
            diagnostic.context.map,
            diagnostic.identity.opcode,
            diagnostic.raw_reason,
            diagnostic.continuation
        );
        let encounter = Encounter {
            elapsed_ms: self.shared.elapsed_ms(),
            context: diagnostic.context.clone(),
            continuation: diagnostic.continuation.clone(),
            message,
            raw_reason: diagnostic.raw_reason.clone(),
            producer_key: counter_key.clone(),
        };
        self.append_encounter(&encounter);
        if !self.issues.contains_key(&id) {
            if self.issues.len() >= MAX_ISSUES {
                self.report.issue_overflow += 1;
                return;
            }
            let known = self.catalog.issues.get(&id).cloned();
            let reopened =
                returned_resolved_raw || known.as_ref().is_some_and(|entry| entry.resolved);
            let evidence = known.as_ref().filter(|_| !reopened).and_then(|entry| {
                entry
                    .evidence
                    .iter()
                    .chain(entry.evidence_history.iter())
                    .find(|evidence| {
                        // Each receipt has its own integrity claim. A matching
                        // path cannot qualify a conflicting hash or build receipt.
                        let key = format!("{:?}", evidence_receipt(evidence));
                        if let Some(valid) = self.checked_evidence.get(&key) {
                            return *valid;
                        }
                        let valid = usable_evidence(&self.root, evidence);
                        self.checked_evidence.insert(key, valid);
                        valid
                    })
                    .cloned()
            });
            let previous_checkpoint = self
                .report
                .captures
                .iter()
                .rev()
                .filter(|capture| {
                    matches!(capture.kind, CaptureKind::Initial | CaptureKind::Periodic)
                        && capture.status == "saved"
                        && capture.boundary.as_ref().is_none_or(|context| {
                            context.runtime_epoch == boundary.runtime_epoch
                                && context.playback_epoch == boundary.playback_epoch
                        })
                })
                .find_map(|capture| capture.evidence.clone());
            self.issues.insert(
                id.clone(),
                Issue {
                    report: IssueReport {
                        id: id.clone(),
                        identity: diagnostic.identity.clone(),
                        known_before_session: known.is_some(),
                        reopened,
                        diagnostic_messages: 0,
                        reported_occurrence_lower_bound: 0,
                        counter_resets_observed: 0,
                        counter_context_overflow: false,
                        first: encounter.clone(),
                        last: encounter.clone(),
                        contexts: Vec::new(),
                        context_overflow: 0,
                        previous_checkpoint,
                        evidence: evidence.clone(),
                        capture_error: None,
                        raw_forms: BTreeMap::new(),
                        raw_form_overflow: 0,
                        producer_counters: BTreeMap::new(),
                        shared_counter_messages: 0,
                        shared_counter_observations: BTreeMap::new(),
                    },
                    counters: BTreeMap::new(),
                    shared_counters: BTreeMap::new(),
                    pending: None,
                    needs_capture: evidence.is_none(),
                    retry_after: Instant::now() + ISSUE_SETTLE,
                },
            );
            if known.is_some() || self.catalog.issues.len() < MAX_CATALOG {
                let entry = self
                    .catalog
                    .issues
                    .entry(id.clone())
                    .or_insert_with(|| KnownIssue {
                        identity: diagnostic.identity.clone(),
                        resolved: false,
                        reopened_count: 0,
                        first_session: relative_path(&self.root, &self.report.session_dir),
                        last_session: relative_path(&self.root, &self.report.session_dir),
                        sessions_seen: 0,
                        evidence: None,
                        evidence_history: Vec::new(),
                        raw_issue_ids: Vec::new(),
                        resolved_raw_issue_ids: Vec::new(),
                        resolution_history: VecDeque::new(),
                        resolution_history_discarded: 0,
                    });
                entry.resolved = false;
                entry.reopened_count = entry.reopened_count.saturating_add(u64::from(reopened));
                entry.last_session = relative_path(&self.root, &self.report.session_dir);
                entry.sessions_seen = entry.sessions_seen.saturating_add(1);
                if reopened {
                    entry
                        .resolved_raw_issue_ids
                        .retain(|resolved| *resolved != raw_id);
                    if let Some(evidence) = entry.evidence.take() {
                        if !entry
                            .evidence_history
                            .iter()
                            .any(|old| same_evidence_receipt(old, &evidence))
                        {
                            entry.evidence_history.push(evidence);
                        }
                    }
                    if entry.resolution_history.len() >= MAX_ATTEMPTS {
                        entry.resolution_history.pop_front();
                        entry.resolution_history_discarded += 1;
                    }
                    entry.resolution_history.push_back(serde_json::json!({ "event": "reopened", "session": entry.last_session, "elapsed_ms": encounter.elapsed_ms }));
                    entry.evidence = None;
                }
            } else {
                self.report.catalog_overflow += 1;
            }
        }
        let Some(issue) = self.issues.get_mut(&id) else {
            return;
        };
        if returned_resolved_raw {
            let newly_reopened = !issue.report.reopened;
            issue.report.reopened = true;
            issue.needs_capture = true;
            issue.report.evidence = None;
            if let Some(known) = self.catalog.issues.get_mut(&id) {
                known
                    .resolved_raw_issue_ids
                    .retain(|resolved| *resolved != raw_id);
                known.resolved = false;
                if let Some(evidence) = known.evidence.take()
                    && !known
                        .evidence_history
                        .iter()
                        .any(|old| same_evidence_receipt(old, &evidence))
                {
                    known.evidence_history.push(evidence);
                }
                if newly_reopened {
                    known.reopened_count += 1;
                    if known.resolution_history.len() >= MAX_ATTEMPTS {
                        known.resolution_history.pop_front();
                        known.resolution_history_discarded += 1;
                    }
                    known.resolution_history.push_back(serde_json::json!({ "event": "reopened_raw_form", "raw_issue_id": raw_id, "session": known.last_session }));
                }
            }
        }
        issue.report.diagnostic_messages = issue.report.diagnostic_messages.saturating_add(1);
        issue.report.last = encounter;
        if !issue.report.contexts.contains(&diagnostic.context) {
            if issue.report.contexts.len() < MAX_CONTEXTS {
                issue.report.contexts.push(diagnostic.context.clone());
            } else {
                issue.report.context_overflow += 1;
            }
        }
        // The engine counter's scope includes map and continuation, not script
        // slot/offset. Summing emitted counts (1+2+4) would wrongly claim seven.
        if issue.report.raw_forms.contains_key(&raw_id)
            || issue.report.raw_forms.len() < MAX_COUNTERS
        {
            issue
                .report
                .raw_forms
                .insert(raw_id, diagnostic.raw_reason.clone());
        } else {
            issue.report.raw_form_overflow += 1;
        }
        if diagnostic.context.counter_scope.as_deref() == Some("shared_overflow") {
            // The producer's cumulative count now spans unrelated fault forms.
            // Only this emitted message proves an observation of this form.
            issue.report.counter_context_overflow = true;
            issue.report.shared_counter_messages =
                issue.report.shared_counter_messages.saturating_add(1);
            if issue.shared_counters.contains_key(&counter_key)
                || issue.shared_counters.len() < MAX_COUNTERS
            {
                let counter = issue.shared_counters.entry(counter_key).or_default();
                counter.messages = counter.messages.saturating_add(1);
                let count = diagnostic.count.unwrap_or(1).max(1);
                if counter.messages == 1 || counter.last != count {
                    if counter.last > count {
                        counter.resets += 1;
                        issue.report.counter_resets_observed += 1;
                    }
                    counter.lower_bound = counter.lower_bound.saturating_add(1);
                    counter.last = count;
                }
                issue.report.shared_counter_observations = issue.shared_counters.clone();
            }
            let observed = issue
                .shared_counters
                .values()
                .fold(0u64, |sum, counter| sum.saturating_add(counter.lower_bound));
            issue.report.reported_occurrence_lower_bound =
                issue.counters.values().fold(observed, |sum, counter| {
                    sum.saturating_add(counter.lower_bound)
                });
        } else if issue.counters.contains_key(&counter_key) || issue.counters.len() < MAX_COUNTERS {
            let counter = issue.counters.entry(counter_key).or_default();
            counter.messages = counter.messages.saturating_add(1);
            let count = diagnostic.count.unwrap_or(1).max(1);
            if diagnostic.count.is_none() {
                counter.lower_bound = counter.lower_bound.saturating_add(1);
            } else if count < counter.last {
                issue.report.counter_resets_observed += 1;
                counter.resets += 1;
                counter.lower_bound = counter.lower_bound.saturating_add(count);
            } else {
                counter.lower_bound = counter.lower_bound.saturating_add(count - counter.last);
            }
            counter.last = count;
            issue.report.producer_counters = issue.counters.clone();
            issue.report.reported_occurrence_lower_bound = issue.counters.values().fold(
                issue
                    .shared_counters
                    .values()
                    .fold(0u64, |sum, counter| sum.saturating_add(counter.lower_bound)),
                |sum, counter| sum.saturating_add(counter.lower_bound),
            );
        } else {
            issue.report.counter_context_overflow = true;
        }
    }

    fn auxiliary(&mut self, message: String, truncated: bool) {
        if self.report.auxiliary.len() >= MAX_AUXILIARY {
            self.report.auxiliary.pop_front();
            self.report.auxiliary_discarded += 1;
        }
        self.report.auxiliary.push_back(Auxiliary {
            elapsed_ms: self.shared.elapsed_ms(),
            truncated,
            message,
        });
    }

    fn append_encounter(&mut self, encounter: &Encounter) {
        let result: io::Result<()> = (|| {
            let mut bytes = serde_json::to_vec(encounter).map_err(io::Error::other)?;
            bytes.push(b'\n');
            if self
                .report
                .diagnostic_journal_bytes
                .saturating_add(bytes.len() as u64)
                > DIAGNOSTIC_BUDGET
            {
                return Err(io::Error::other(
                    "raw diagnostic journal byte budget exhausted",
                ));
            }
            let path = self.root.join(&self.report.diagnostic_journal);
            if path.exists() {
                ordinary_file(&path)?;
            }
            let mut file = OpenOptions::new().create(true).append(true).open(path)?;
            file.write_all(&bytes)?;
            file.flush()?;
            self.report.diagnostic_journal_bytes += bytes.len() as u64;
            Ok(())
        })();
        if let Err(error) = result {
            self.report.diagnostic_journal_dropped += 1;
            self.note_error(format!(
                "raw diagnostic context could not be retained: {error}"
            ));
        }
    }

    fn event(&self, event: RecorderEvent) {
        if let Ok(mut events) = self.shared.events.lock() {
            if events.len() >= MAX_EVENTS {
                self.shared.event_overflow.fetch_add(1, Ordering::Relaxed);
                if let Some(index) = events.iter().position(|event| !event.manual_lifecycle()) {
                    events.remove(index);
                } else {
                    // Production admission caps unfinished marks at 64, and
                    // state pending work at eight, so this cannot be reached by
                    // a stalled host. Keep older lifecycle acknowledgments.
                    return;
                }
            }
            events.push_back(event);
        } else {
            self.shared.event_overflow.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn mark_path(&self, id: u64) -> PathBuf {
        self.root
            .join(&self.report.marks_directory)
            .join(format!("mark-{id:06}.json"))
    }

    fn load_mark(&self, id: u64) -> Option<ManualMark> {
        if let Some(mark) = self.report.marks.iter().find(|mark| mark.id == id) {
            return Some(mark.clone());
        }
        let path = self.mark_path(id);
        ensure_directory(path.parent()?).ok()?;
        if ordinary_file(&path).ok()?.len() > MAX_JSON_BYTES {
            return None;
        }
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }

    /// This record is the durability boundary. Admission never precedes it.
    fn save_mark(&mut self, mark: ManualMark) -> io::Result<()> {
        let path = self.mark_path(mark.id);
        let previous_bytes = if path.exists() {
            ordinary_file(&path)?.len()
        } else {
            0
        };
        let next_bytes = serde_json::to_vec_pretty(&mark)
            .map_err(io::Error::other)?
            .len() as u64;
        let total = self
            .report
            .manual_mark_bytes
            .saturating_sub(previous_bytes)
            .saturating_add(next_bytes);
        if total > MARK_BUDGET {
            return Err(io::Error::other(
                "durable manual mark journal byte budget exhausted; this update was not persisted",
            ));
        }
        atomic_json(&path, &mark)?;
        self.report.manual_mark_bytes = total;
        if let Some(previous) = self
            .report
            .marks
            .iter_mut()
            .find(|previous| previous.id == mark.id)
        {
            *previous = mark;
        } else {
            if self.report.marks.len() >= MAX_MARK_SUMMARIES {
                self.report.marks.pop_front();
                self.report.manual_mark_history_discarded += 1;
            }
            self.report.marks.push_back(mark);
        }
        self.dirty = true;
        Ok(())
    }

    fn manual_mark(
        &mut self,
        id: u64,
        note: String,
        context: BoundaryContext,
        requested_elapsed_ms: u64,
        requested_unix_ms: u64,
    ) {
        let mut mark = ManualMark {
            schema_version: SCHEMA_VERSION,
            id,
            requested_unix_ms,
            requested_elapsed_ms,
            durable_elapsed_ms: None,
            requested_context: context.clone(),
            note: note.clone(),
            state_status: "pending".into(),
            capture_id: None,
            state_admitted_elapsed_ms: None,
            state_completed_elapsed_ms: None,
            state_error: None,
            state_evidence: None,
            state_boundary: None,
            screenshot_status: "pending".into(),
            screenshot_error: None,
            screenshot_completed_elapsed_ms: None,
            screenshot: None,
        };
        if let Err(error) = self.save_mark(mark.clone()) {
            let error = format!("manual mark was not persisted: {error}");
            self.note_error(error.clone());
            self.event(RecorderEvent::ManualMarkFailed {
                mark_id: id,
                error,
                completed_elapsed_ms: self.shared.elapsed_ms(),
            });
            return;
        }
        let durable_elapsed_ms = self.shared.elapsed_ms();
        mark.durable_elapsed_ms = Some(durable_elapsed_ms);
        if let Err(error) = self.save_mark(mark) {
            let error = format!(
                "manual mark durability receipt could not be persisted: {error}; original pending record remains"
            );
            self.note_error(error.clone());
            self.event(RecorderEvent::ManualMarkFailed {
                mark_id: id,
                error,
                completed_elapsed_ms: self.shared.elapsed_ms(),
            });
            return;
        }
        self.report.manual_marks += 1;
        self.event(RecorderEvent::ManualMarkDurable {
            mark_id: id,
            requested_elapsed_ms,
            durable_elapsed_ms,
            screenshot: ScreenshotRequest {
                mark_id: id,
                path: self
                    .report
                    .session_dir
                    .join("captures")
                    .join(format!("capture-mark-{id:06}.png")),
                max_bytes: MAX_SCREENSHOT_BYTES,
                requested_elapsed_ms,
                requested_context: context.clone(),
            },
        });
        self.queue_capture_at(
            CaptureKind::Manual,
            note,
            Vec::new(),
            Some(id),
            context,
            requested_elapsed_ms,
        );
    }

    fn complete_screenshot(&mut self, mark_id: u64, result: Result<PresentedScreenshot, String>) {
        let Some(mut mark) = self.load_mark(mark_id) else {
            return;
        };
        if mark.screenshot_status != "pending" {
            return;
        }
        let path = self
            .report
            .session_dir
            .join("captures")
            .join(format!("capture-mark-{mark_id:06}.png"));
        let result = result.and_then(|image| {
            self.save_screenshot(&mark, &path, image)
                .map_err(|error| error.to_string())
        });
        let completion = self.shared.elapsed_ms();
        mark.screenshot_completed_elapsed_ms = Some(completion);
        let mut receipt = match result {
            Ok(evidence) => {
                self.report.retained_screenshot_bytes += evidence.bytes;
                mark.screenshot_status = "saved".into();
                mark.screenshot = Some(evidence);
                Ok(())
            }
            Err(error) => {
                mark.screenshot_status = "failed".into();
                mark.screenshot_error = Some(error.clone());
                Err(error)
            }
        };
        if let Err(error) = self.save_mark(mark) {
            receipt = Err(format!(
                "PNG result could not be persisted in its mark: {error}; original mark remains"
            ));
            self.note_error(receipt.as_ref().unwrap_err().clone());
        }
        self.event(RecorderEvent::ScreenshotCompleted {
            mark_id,
            result: receipt,
            completed_elapsed_ms: completion,
        });
    }

    fn save_screenshot(
        &self,
        mark: &ManualMark,
        path: &Path,
        image: PresentedScreenshot,
    ) -> io::Result<ScreenshotEvidence> {
        ensure_capture_path(&self.root, path)?;
        if image.presented_context.runtime_epoch != mark.requested_context.runtime_epoch
            || image.presented_context.playback_epoch != mark.requested_context.playback_epoch
        {
            return Err(io::Error::other(
                "runtime changed before the marked picture was captured",
            ));
        }
        let required = u64::from(image.width)
            .checked_mul(u64::from(image.height))
            .and_then(|count| count.checked_mul(4));
        if image.width == 0
            || image.height == 0
            || required != Some(image.rgba.len() as u64)
            || image.rgba.len() as u64 > MAX_STATE_BYTES
        {
            return Err(io::Error::other(
                "presented screenshot dimensions or RGBA byte budget are invalid",
            ));
        }
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, image.width, image.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().map_err(io::Error::other)?;
            writer
                .write_image_data(&image.rgba)
                .map_err(io::Error::other)?;
            writer.finish().map_err(io::Error::other)?;
        }
        if bytes.len() as u64 > MAX_SCREENSHOT_BYTES
            || self
                .report
                .retained_screenshot_bytes
                .saturating_add(bytes.len() as u64)
                > SCREENSHOT_BUDGET
        {
            return Err(io::Error::other("manual screenshot byte budget exhausted"));
        }
        let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
        if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            drop(file);
            // We just created this file; no pre-existing evidence can be removed.
            let _ = fs::remove_file(path);
            return Err(error);
        }
        Ok(ScreenshotEvidence {
            path: relative_path(&self.root, path),
            bytes: bytes.len() as u64,
            sha256: Sha256::digest_hex(&bytes),
            width: image.width,
            height: image.height,
            presented_context: image.presented_context,
            presented_frame: image.presented_frame,
            presented_elapsed_ms: image.presented_elapsed_ms,
            picture_tick: image.picture_tick,
            movie_frame: image.movie_frame,
            picture_kind: bounded(&image.picture_kind, 128),
            relation_to_request: if mark.requested_context.presented_frame
                == Some(image.presented_frame)
            {
                "requested_presented_frame"
            } else {
                "later_presented_frame_after_request"
            }
            .into(),
        })
    }

    fn schedule_issues(&mut self, force_settle: bool) {
        let now = Instant::now();
        if !force_settle && now < self.next_automatic {
            return;
        }
        let context = self
            .shared
            .boundary
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default();
        let compatible = |issue: &Issue| {
            issue
                .report
                .last
                .context
                .runtime_epoch
                .is_none_or(|epoch| Some(epoch) == context.runtime_epoch)
                && issue
                    .report
                    .last
                    .context
                    .playback_epoch
                    .is_none_or(|epoch| Some(epoch) == context.playback_epoch)
        };
        for issue in self
            .issues
            .values_mut()
            .filter(|issue| issue.needs_capture && issue.pending.is_none() && !compatible(issue))
        {
            let reason = "last diagnostic belongs to a different runtime epoch; awaiting an observation in the current runtime before capturing evidence";
            if issue.report.capture_error.as_deref() != Some(reason) {
                issue.report.capture_error = Some(reason.into());
                self.dirty = true;
            }
        }
        let issue_ids: Vec<_> = self
            .issues
            .iter()
            .filter(|(_, issue)| {
                issue.needs_capture
                    && issue.pending.is_none()
                    && compatible(issue)
                    && (force_settle || issue.retry_after <= now)
            })
            .map(|(id, _)| id.clone())
            .collect();
        if issue_ids.is_empty() {
            return;
        }
        self.next_automatic = now + AUTOMATIC_INTERVAL;
        if let Some(id) = self.queue_capture(
            CaptureKind::Issue,
            "automatically detected accuracy limitations".into(),
            issue_ids.clone(),
        ) {
            for issue_id in issue_ids {
                if let Some(issue) = self.issues.get_mut(&issue_id) {
                    issue.pending = Some(id);
                }
            }
        } else {
            for issue_id in issue_ids {
                if let Some(issue) = self.issues.get_mut(&issue_id) {
                    issue.retry_after = now + CAPTURE_RETRY;
                }
            }
        }
    }

    fn queue_capture(
        &mut self,
        kind: CaptureKind,
        note: String,
        issue_ids: Vec<String>,
    ) -> Option<u64> {
        let context = self
            .shared
            .boundary
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default();
        self.queue_capture_at(
            kind,
            note,
            issue_ids,
            None,
            context,
            self.shared.elapsed_ms(),
        )
    }

    fn queue_capture_at(
        &mut self,
        kind: CaptureKind,
        note: String,
        issue_ids: Vec<String>,
        manual_mark_id: Option<u64>,
        requested_context: BoundaryContext,
        requested_elapsed_ms: u64,
    ) -> Option<u64> {
        let id = self.next_capture;
        self.next_capture += 1;
        self.report.capture_attempts += 1;
        if kind == CaptureKind::Periodic {
            self.rotate_periodic_to(MAX_ROLLING_CHECKPOINTS.saturating_sub(1));
        }
        let pending = self
            .report
            .captures
            .iter()
            .filter(|capture| capture.status == "pending")
            .count();
        let pool = self
            .report
            .captures
            .iter()
            .filter(|capture| {
                capture.kind == kind && matches!(capture.status.as_str(), "saved" | "pending")
            })
            .count();
        let manual_bytes = self
            .report
            .captures
            .iter()
            .filter(|capture| capture.kind == CaptureKind::Manual)
            .map(|capture| {
                if capture.status == "pending" {
                    capture.max_bytes
                } else {
                    capture
                        .evidence
                        .as_ref()
                        .map_or(0, |evidence| evidence.bytes)
                }
            })
            .fold(0u64, u64::saturating_add);
        let available = STATE_BUDGET
            .saturating_sub(self.report.retained_state_bytes)
            .saturating_sub(
                self.report
                    .captures
                    .iter()
                    .filter(|capture| capture.status == "pending")
                    .map(|capture| capture.max_bytes)
                    .fold(0u64, u64::saturating_add),
            );
        let protected = match kind {
            CaptureKind::Issue => MANUAL_BYTE_RESERVE
                .saturating_sub(manual_bytes)
                .saturating_add(CHECKPOINT_BYTE_RESERVE),
            CaptureKind::Manual => CHECKPOINT_BYTE_RESERVE,
            CaptureKind::Initial | CaptureKind::Periodic => 0,
        };
        let available = available.saturating_sub(protected);
        let refusal = if !self.evidence_allowed {
            Some("matching executable archive unavailable; state evidence cannot be replayed")
        } else if pending >= MAX_PENDING
            || (kind == CaptureKind::Issue && pending >= MAX_PENDING.saturating_sub(3))
            || (kind == CaptureKind::Manual && pending >= MAX_PENDING.saturating_sub(1))
        {
            Some("state capture queue is full for this capacity pool")
        } else if kind == CaptureKind::Issue && pool >= MAX_AUTOMATIC_CAPTURES {
            Some(
                "automatic issue state capacity exhausted; manual and checkpoint capacity remains reserved",
            )
        } else if kind == CaptureKind::Manual && pool >= MAX_MANUAL_CAPTURES {
            Some("manual state capacity exhausted; the durable mark and its image request remain")
        } else if kind == CaptureKind::Initial && pool >= 1 {
            Some("initial checkpoint is already retained or pending")
        } else if kind == CaptureKind::Periodic
            && self
                .report
                .captures
                .iter()
                .any(|capture| capture.kind == kind && capture.status == "pending")
        {
            Some("a rolling checkpoint is already pending")
        } else if available == 0 {
            Some("state byte budget exhausted for this capacity pool")
        } else {
            None
        };
        let path = self
            .report
            .session_dir
            .join("captures")
            .join(format!("capture-{id:04}-{}.lycostate", kind.name()));
        if let Some(error) = refusal {
            self.report.capture_requests_refused += 1;
            let completed_elapsed_ms = self.shared.elapsed_ms();
            self.report.captures.push(CaptureRecord {
                id,
                path: relative_path(&self.root, &path),
                kind,
                issue_ids,
                note,
                timing: CAPTURE_TIMING.into(),
                status: "refused".into(),
                error: Some(error.into()),
                evidence: None,
                max_bytes: 0,
                manual_mark_id,
                requested_context,
                requested_elapsed_ms,
                admitted_elapsed_ms: None,
                completed_elapsed_ms: Some(completed_elapsed_ms),
                boundary: None,
            });
            if let Some(mark_id) = manual_mark_id
                && let Some(mut mark) = self.load_mark(mark_id)
            {
                mark.state_status = "refused".into();
                mark.state_error = Some(error.into());
                mark.capture_id = Some(id);
                mark.state_completed_elapsed_ms = Some(completed_elapsed_ms);
                if let Err(save_error) = self.save_mark(mark) {
                    self.note_error(format!(
                        "manual state refusal could not be persisted: {save_error}"
                    ));
                }
            }
            self.event(RecorderEvent::CaptureRefused {
                manual_mark_id,
                kind,
                error: error.into(),
                requested_elapsed_ms,
                completed_elapsed_ms,
            });
            self.compact_capture_history();
            self.dirty = true;
            return None;
        }
        let admitted_elapsed_ms = self.shared.elapsed_ms();
        let request = CaptureRequest {
            id,
            path: path.clone(),
            kind,
            issue_ids: issue_ids.clone(),
            max_bytes: available.min(MAX_STATE_BYTES),
            manual_mark_id,
            requested_context: requested_context.clone(),
            requested_elapsed_ms,
        };
        if let Some(mark_id) = manual_mark_id
            && let Some(mut mark) = self.load_mark(mark_id)
        {
            mark.capture_id = Some(id);
            mark.state_admitted_elapsed_ms = Some(admitted_elapsed_ms);
            if let Err(error) = self.save_mark(mark) {
                self.note_error(format!(
                    "manual state admission was not persisted: {error}; no state was admitted"
                ));
                self.event(RecorderEvent::CaptureRefused {
                    manual_mark_id,
                    kind,
                    error: format!("manual admission receipt write failed: {error}"),
                    requested_elapsed_ms,
                    completed_elapsed_ms: self.shared.elapsed_ms(),
                });
                return None;
            }
        }
        let queued = match self.shared.requests.lock() {
            Ok(mut requests) => {
                if kind == CaptureKind::Manual {
                    requests.push_front(request.clone());
                } else {
                    requests.push_back(request.clone());
                }
                true
            }
            Err(_) => false,
        };
        if !queued {
            self.note_error("playtest capture request lock poisoned".into());
            return None;
        }
        self.report.captures.push(CaptureRecord {
            id,
            path: relative_path(&self.root, &path),
            kind,
            issue_ids,
            note,
            timing: CAPTURE_TIMING.into(),
            status: "pending".into(),
            error: None,
            evidence: None,
            max_bytes: request.max_bytes,
            manual_mark_id,
            requested_context,
            requested_elapsed_ms,
            admitted_elapsed_ms: Some(admitted_elapsed_ms),
            completed_elapsed_ms: None,
            boundary: None,
        });
        self.event(RecorderEvent::CaptureAdmitted {
            capture_id: id,
            manual_mark_id,
            requested_elapsed_ms,
            admitted_elapsed_ms,
        });
        self.compact_capture_history();
        self.dirty = true;
        Some(id)
    }

    fn compact_capture_history(&mut self) {
        while self.report.captures.len() > MAX_ATTEMPTS {
            let Some(index) = self.report.captures.iter().position(|capture| {
                matches!(
                    capture.status.as_str(),
                    "rotated" | "failed" | "refused" | "cancelled"
                )
            }) else {
                break;
            };
            self.report.captures.remove(index);
            self.report.capture_history_discarded += 1;
        }
    }

    fn complete(&mut self, id: u64, supplied_path: &Path, result: Result<(), String>) {
        self.complete_at(id, supplied_path, result, BoundaryContext::default());
    }

    fn complete_at(
        &mut self,
        id: u64,
        supplied_path: &Path,
        result: Result<(), String>,
        mut boundary: BoundaryContext,
    ) {
        let Some(index) = self
            .report
            .captures
            .iter()
            .position(|capture| capture.id == id && capture.status == "pending")
        else {
            return;
        };
        let capture = self.report.captures[index].clone();
        let result = if supplied_path != self.root.join(&capture.path) {
            Err("capture completion path differs from recorder destination".into())
        } else if result.is_ok()
            && capture.requested_context.runtime_epoch.is_some()
            && (boundary.runtime_epoch != capture.requested_context.runtime_epoch
                || boundary.playback_epoch != capture.requested_context.playback_epoch)
        {
            Err("runtime changed before the requested state boundary; no state is linked to the original moment".into())
        } else {
            result.and_then(|()| {
                self.validate_capture(&capture, &boundary)
                    .map_err(|error| error.to_string())
            })
        };
        if let Ok(evidence) = &result
            && let Some(actual) = evidence
                .capture_metadata
                .as_ref()
                .and_then(|metadata| metadata.get("boundary_context"))
        {
            // validate_capture proved this is the state envelope's boundary.
            if let Ok(actual) = serde_json::from_value(actual.clone()) {
                boundary = actual;
            }
        }
        let mut receipt = result.as_ref().map(|_| ()).map_err(Clone::clone);
        let completion = self.shared.elapsed_ms();
        self.report.captures[index].completed_elapsed_ms = Some(completion);
        self.report.captures[index].boundary =
            (boundary != BoundaryContext::default()).then(|| boundary.clone());
        match result {
            Ok(evidence) => {
                self.report.retained_state_bytes = self
                    .report
                    .retained_state_bytes
                    .saturating_add(evidence.bytes);
                self.report.captures[index].status = "saved".into();
                self.report.captures[index].evidence = Some(evidence.clone());
                self.report.historical_saved_captures += 1;
                for issue_id in &capture.issue_ids {
                    if let Some(issue) = self.issues.get_mut(issue_id) {
                        issue.pending = None;
                        issue.needs_capture = false;
                        issue.report.capture_error = None;
                        issue.report.evidence = Some(evidence.clone());
                    }
                    if let Some(known) = self.catalog.issues.get_mut(issue_id) {
                        if let Some(previous) = known.evidence.take()
                            && !same_evidence_receipt(&previous, &evidence)
                            && !known
                                .evidence_history
                                .iter()
                                .any(|old| same_evidence_receipt(old, &previous))
                        {
                            known.evidence_history.push(previous);
                        }
                        known.evidence = Some(evidence.clone());
                    }
                }
                self.rotate_periodic();
            }
            Err(error) => {
                self.report.captures[index].status = "failed".into();
                self.report.captures[index].error = Some(error.clone());
                self.note_error(format!("playtest capture {id} failed: {error}"));
                for issue_id in &capture.issue_ids {
                    if let Some(issue) = self.issues.get_mut(issue_id) {
                        issue.pending = None;
                        issue.needs_capture = true;
                        issue.retry_after = Instant::now() + CAPTURE_RETRY;
                        issue.report.capture_error = Some(error.clone());
                    }
                }
                // The writer owns staging cleanup. Its error may mean that a
                // destination already existed, so preserve every failed path.
                match retained_bytes(&self.root, false) {
                    Ok(bytes) => self.report.retained_state_bytes = bytes,
                    Err(error) => self
                        .note_error(format!("playtest retained byte accounting failed: {error}")),
                }
            }
        }
        if let Some(mark_id) = capture.manual_mark_id
            && let Some(mut mark) = self.load_mark(mark_id)
        {
            mark.state_status = self.report.captures[index].status.clone();
            mark.state_error = self.report.captures[index].error.clone();
            mark.state_evidence = self.report.captures[index].evidence.clone();
            mark.state_boundary = self.report.captures[index].boundary.clone();
            mark.state_completed_elapsed_ms = Some(completion);
            if let Err(error) = self.save_mark(mark) {
                receipt = Err(format!(
                    "state completion receipt could not be persisted in its durable mark: {error}"
                ));
                self.note_error(receipt.as_ref().unwrap_err().clone());
            }
        }
        self.event(RecorderEvent::CaptureCompleted {
            capture_id: id,
            manual_mark_id: capture.manual_mark_id,
            result: receipt,
            completed_elapsed_ms: completion,
            boundary,
        });
        self.compact_capture_history();
        self.dirty = true;
    }

    fn validate_capture(
        &self,
        capture: &CaptureRecord,
        supplied_boundary: &BoundaryContext,
    ) -> io::Result<Evidence> {
        let path = self.root.join(&capture.path);
        ensure_capture_path(&self.root, &path)?;
        let metadata = ordinary_file(&path)?;
        if metadata.len() == 0 || metadata.len() > capture.max_bytes {
            return Err(io::Error::other(
                "capture exceeds its reserved byte budget or is empty",
            ));
        }
        let state = crate::lycostate::LycoState::read(&path)?;
        let capture_metadata = state
            .media()
            .get("playtest_capture")
            .filter(|value| {
                serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() <= MAX_MESSAGE_BYTES)
            })
            .cloned();
        if capture_metadata
            .as_ref()
            .and_then(|metadata| metadata.get("request_id"))
            .and_then(serde_json::Value::as_u64)
            != Some(capture.id)
        {
            return Err(io::Error::other(
                "state capture metadata does not identify this request",
            ));
        }
        let capture_header = capture_metadata
            .as_ref()
            .ok_or_else(|| io::Error::other("state capture metadata is unavailable"))?;
        let actual_boundary: BoundaryContext = serde_json::from_value(
            capture_header
                .get("boundary_context")
                .cloned()
                .ok_or_else(|| io::Error::other("state capture boundary context is missing"))?,
        )
        .map_err(io::Error::other)?;
        let transcript = state.transcript()?;
        if actual_boundary.tick != Some(state.saved_tick())
            || actual_boundary.map.is_some() && actual_boundary.map_tick != Some(state.saved_tick())
            || actual_boundary.runtime_epoch != capture.requested_context.runtime_epoch
            || actual_boundary.playback_epoch != capture.requested_context.playback_epoch
            || (*supplied_boundary != BoundaryContext::default()
                && *supplied_boundary != actual_boundary)
            || capture_header
                .get("tick")
                .and_then(serde_json::Value::as_u64)
                != Some(state.saved_tick())
            || capture_header
                .get("digest")
                .and_then(serde_json::Value::as_str)
                != Some(state.saved_digest())
            || capture_header
                .get("generation")
                .and_then(serde_json::Value::as_u64)
                != Some(transcript.generation)
            || capture_header
                .get("epoch")
                .and_then(serde_json::Value::as_u64)
                != actual_boundary.playback_epoch
        {
            return Err(io::Error::other(
                "state capture boundary, epoch, generation or digest metadata disagrees with the saved state or completion",
            ));
        }
        Ok(Evidence {
            path: capture.path.clone(),
            bytes: metadata.len(),
            sha256: hash_file(&path)?,
            application_identity: crate::lycostate::executable_identity()?,
            saved_tick: state.saved_tick(),
            saved_digest: state.saved_digest().into(),
            source_hint: state.source_hint().to_path_buf(),
            source_fingerprint: state.source_fingerprint().map(str::to_owned),
            timing: CAPTURE_TIMING.into(),
            capture_metadata,
        })
    }

    fn rotate_periodic(&mut self) {
        self.rotate_periodic_to(MAX_ROLLING_CHECKPOINTS);
    }

    fn rotate_periodic_to(&mut self, keep: usize) {
        if ensure_capture_path(
            &self.root,
            &self
                .report
                .session_dir
                .join("captures")
                .join("capture-check.lycostate"),
        )
        .is_err()
        {
            return;
        }
        let saved: Vec<_> = self
            .report
            .captures
            .iter()
            .enumerate()
            .filter(|(_, capture)| {
                capture.kind == CaptureKind::Periodic
                    && capture.status == "saved"
                    && !self.issues.values().any(|issue| {
                        issue
                            .report
                            .previous_checkpoint
                            .as_ref()
                            .is_some_and(|evidence| evidence.path == capture.path)
                    })
            })
            .map(|(index, _)| index)
            .collect();
        for index in saved.iter().take(saved.len().saturating_sub(keep)) {
            let capture = &mut self.report.captures[*index];
            let path = self.root.join(&capture.path);
            if let Ok(metadata) = ordinary_file(&path) {
                if fs::remove_file(&path).is_ok() {
                    self.report.retained_state_bytes = self
                        .report
                        .retained_state_bytes
                        .saturating_sub(metadata.len());
                    capture.status = "rotated".into();
                }
            }
        }
    }

    fn note_error(&mut self, error: String) {
        self.report.last_error = Some(bounded(&error, MAX_MESSAGE_BYTES));
        self.dirty = true;
    }

    fn publish_status(&self) {
        if let Ok(mut status) = self.shared.status.lock() {
            status.session_dir = self.report.session_dir.clone();
            status.unique_issues = self.issues.len();
            status.new_issues = self
                .issues
                .values()
                .filter(|issue| !issue.report.known_before_session || issue.report.reopened)
                .count();
            status.captures = self
                .report
                .captures
                .iter()
                .filter(|capture| capture.status == "saved")
                .count();
            status.historical_captures = self.report.historical_saved_captures;
            status.capture_attempts = self.report.capture_attempts;
            status.manual_marks = self.report.manual_marks;
            status.event_overflow = self.shared.event_overflow.load(Ordering::Relaxed);
            status.capture_bytes = self.report.retained_state_bytes;
            status.pending_captures = self
                .report
                .captures
                .iter()
                .filter(|capture| capture.status == "pending")
                .count();
            status.last_error = self.report.last_error.clone();
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        let dropped = self.shared.dropped.load(Ordering::Relaxed);
        if !self.dirty && dropped == self.report.dropped_diagnostics {
            return Ok(());
        }
        self.report.elapsed_ms = self.shared.elapsed_ms();
        self.report.dropped_diagnostics = dropped;
        self.report.event_overflow = self.shared.event_overflow.load(Ordering::Relaxed);
        self.report.boundary = self
            .shared
            .boundary
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default();
        self.report.issues = self
            .issues
            .iter()
            .map(|(id, issue)| (id.clone(), issue.report.clone()))
            .collect();
        atomic_json(&self.report.session_dir.join("session.json"), &self.report)?;
        // The imported v1 catalog remains byte-for-byte at its original path.
        atomic_json(&self.root.join("known-issues-v2.json"), &self.catalog)?;
        self.dirty = false;
        Ok(())
    }
}

fn parse_diagnostic(message: &str) -> Option<Diagnostic> {
    if let Some(start) = message.find("accuracy stop [") {
        let rest = &message[start + "accuracy stop [".len()..];
        let (finding, rest) = rest.split_once(']')?;
        let (fields, reason) = rest.split_once(": ")?;
        let tokens: Vec<_> = fields.split_whitespace().collect();
        let field = |name: &str| {
            tokens
                .windows(2)
                .find(|pair| pair[0] == name)
                .and_then(|pair| number(pair[1]))
        };
        return Some(Diagnostic {
            identity: Identity {
                version: SCHEMA_VERSION,
                finding: finding.into(),
                opcode: field("opcode"),
                reason: semantic_identity(finding, reason),
            },
            context: Context {
                mode: "strict".into(),
                qualification: "strict-accuracy-stop".into(),
                tick: field("tick"),
                map: None,
                offset: field("offset"),
                slot: field("slot"),
                script: field("script"),
                ..form_context(reason)
            },
            continuation: String::new(),
            count: None,
            raw_reason: reason.into(),
        });
    }
    if let Some(recovery) = message.strip_prefix("mode=preview code=") {
        let (finding, fields) = recovery.split_once(' ')?;
        let operation = fields
            .split_whitespace()
            .find_map(|token| token.strip_prefix("operation="))?;
        if operation != "battle-transition" {
            return None;
        }
        let get = |name: &str| {
            fields
                .split_whitespace()
                .find_map(|token| token.strip_prefix(name))
        };
        let continuation = fields
            .split_once(" action=")
            .map_or(fields, |(_, action)| action);
        return Some(Diagnostic {
            identity: Identity {
                version: SCHEMA_VERSION,
                finding: finding.into(),
                opcode: None,
                reason: "battle-transition native lifecycle owner is unavailable".into(),
            },
            context: Context {
                mode: "preview".into(),
                qualification: "preview-fallback-not-engine-accurate".into(),
                tick: get("tick=").and_then(number),
                map: get("map=").and_then(number),
                offset: None,
                slot: None,
                script: None,
                ..Context::default()
            },
            continuation: continuation.into(),
            count: None,
            raw_reason: "battle-transition native lifecycle owner is unavailable".into(),
        });
    }
    let preview = message.strip_prefix("accuracy limitation ")?;
    let (fields, tail) = preview.split_once(" reason=")?;
    let (reason, tail) = tail.split_once(" continuation=")?;
    let (continuation, qualification) = tail.rsplit_once(" qualification=")?;
    let get = |name: &str| {
        fields
            .split_whitespace()
            .find_map(|token| token.strip_prefix(name))
    };
    Some(Diagnostic {
        identity: Identity {
            version: SCHEMA_VERSION,
            finding: get("code=")?.into(),
            opcode: get("opcode=").and_then(number),
            reason: semantic_identity(get("code=")?, reason),
        },
        context: Context {
            mode: get("mode=")?.into(),
            qualification: qualification.into(),
            tick: get("tick=").and_then(number),
            map: get("map=").and_then(number),
            offset: get("offset=").and_then(number),
            slot: get("slot=").and_then(number),
            script: get("script=").and_then(number),
            counter_scope: get("counter_scope=").map(str::to_owned),
            reported_counter_value: get("count=").and_then(number),
            ..form_context(reason)
        },
        continuation: continuation.into(),
        count: get("count=").and_then(number),
        raw_reason: reason.into(),
    })
}

/// Only documented encounter identities are coalesced. All condition operands,
/// flags, targets, channel classes and unrelated messages remain semantic.
fn semantic_identity(finding: &str, reason: &str) -> String {
    if finding == "LC01"
        && let Some((_, tail)) = actor_form(reason)
    {
        return format!("life controller {tail}");
    }
    if finding == "MA07"
        && let Some(rest) = reason.strip_prefix("live dialogue voice alias ")
        && let Some((alias, tail)) = rest.split_once(' ')
        && alias.parse::<u64>().is_ok()
        && tail
            == "was stopped logically, but the voice playback schedule received no stop type se(2, 6) fade"
    {
        return format!("live dialogue voice {tail}");
    }
    if finding == "MA01" && detach_form(reason).is_some() {
        return "character detach cannot resolve pad-vibration sequence ownership after a vibration request".into();
    }
    semantic_reason(reason)
}

fn actor_form(reason: &str) -> Option<((u64, u64), &str)> {
    let rest = reason.strip_prefix("life controller actor ActorId { index: ")?;
    let (index, rest) = rest.split_once(", generation: ")?;
    let (generation, tail) = rest.split_once(" } ")?;
    if !tail.starts_with("condition ") {
        return None;
    }
    Some(((index.parse().ok()?, generation.parse().ok()?), tail))
}

fn detach_form(reason: &str) -> Option<(u64, u64)> {
    let rest = reason.strip_prefix("character ")?;
    let (character, rest) = rest.split_once(" variant ")?;
    let (variant, tail) = rest.split_once(' ')?;
    if tail != "detach cannot resolve pad-vibration sequence ownership after a vibration request" {
        return None;
    }
    Some((character.parse().ok()?, variant.parse().ok()?))
}

fn form_context(reason: &str) -> Context {
    let mut context = Context::default();
    if let Some(((index, generation), _)) = actor_form(reason) {
        context.actor_index = Some(index);
        context.actor_generation = Some(generation);
    }
    if let Some(rest) = reason.strip_prefix("live dialogue voice alias ") {
        context.voice_alias = rest
            .split_once(' ')
            .and_then(|(alias, _)| alias.parse().ok());
    }
    if let Some((character, variant)) = detach_form(reason) {
        context.source_character = Some(character);
        context.source_variant = Some(variant);
    }
    context
}

fn semantic_reason(reason: &str) -> String {
    // The audio owner embeds a volatile tick in the semantic form. Only this
    // documented prefix is removed; operands, masks, channels, etc. stay intact.
    let reason = if let Some(rest) = reason.strip_prefix("audio block tick ") {
        if let Some((tick, detail)) = rest.split_once(": ") {
            if tick.parse::<u64>().is_ok() {
                return format!(
                    "audio block: {}",
                    detail.split_whitespace().collect::<Vec<_>>().join(" ")
                );
            }
        }
        reason
    } else {
        reason
    };
    reason.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn number(value: &str) -> Option<u64> {
    let value = value
        .strip_prefix("Some(")
        .and_then(|value| value.strip_suffix(')'))
        .unwrap_or(value);
    if let Some(hex) = value.strip_prefix("0x") {
        u64::from_str_radix(hex, 16).ok()
    } else {
        value.parse().ok()
    }
}

fn fixture_diagnostic(diagnostic: &Diagnostic) -> bool {
    let code = diagnostic.identity.finding.to_ascii_uppercase();
    code == "TEST"
        || code.starts_with("TEST_")
        || code.starts_with("TEST-")
        || code.starts_with("FIXTURE")
        || diagnostic
            .identity
            .reason
            .starts_with("test-fixture diagnostic:")
        || diagnostic
            .identity
            .reason
            .starts_with("fixture-only diagnostic:")
}

fn load_catalog(path: &Path) -> io::Result<Catalog> {
    if !path.exists() {
        return Ok(Catalog {
            schema_version: SCHEMA_VERSION,
            ..Catalog::default()
        });
    }
    let metadata = ordinary_file(path)?;
    if metadata.len() > MAX_JSON_BYTES {
        return Err(io::Error::other("known issue catalog exceeds byte budget"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let mut catalog: Catalog = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if !matches!(catalog.schema_version, 1 | SCHEMA_VERSION)
        || catalog.issues.len() > MAX_CATALOG
        || catalog.legacy_issues.len() > MAX_CATALOG
    {
        return Err(io::Error::other(
            "known issue catalog version or capacity is unsupported",
        ));
    }
    if catalog.issues.iter().any(|(id, issue)| {
        issue.identity.version != catalog.schema_version || issue.identity.fingerprint() != *id
    }) {
        return Err(io::Error::other(
            "known issue catalog fingerprint disagrees with identity",
        ));
    }
    let root = path
        .parent()
        .ok_or_else(|| io::Error::other("known issue catalog has no evidence root"))?;
    if catalog.schema_version == 1 {
        let original: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        catalog.legacy_issues = original
            .get("issues")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| io::Error::other("legacy catalog issues are missing"))?
            .iter()
            .map(|(id, value)| (id.clone(), value.clone()))
            .collect();
        let mut merged: BTreeMap<String, KnownIssue> = BTreeMap::new();
        for (raw_id, mut known) in catalog.issues {
            let raw_reason = known.identity.reason.clone();
            known.identity = Identity {
                version: SCHEMA_VERSION,
                finding: known.identity.finding.clone(),
                opcode: known.identity.opcode,
                reason: semantic_identity(&known.identity.finding, &raw_reason),
            };
            known.raw_issue_ids.push(raw_id.clone());
            if known.resolved {
                known.resolved_raw_issue_ids.push(raw_id.clone());
            }
            known.resolution_history.push_back(serde_json::json!({ "event": "imported_v1", "raw_issue_id": raw_id,
                "resolved": known.resolved, "reopened_count": known.reopened_count, "first_session": known.first_session,
                "last_session": known.last_session, "sessions_seen": known.sessions_seen }));
            normalize_known_paths(root, &mut known);
            let id = known.identity.fingerprint();
            if let Some(existing) = merged.get_mut(&id) {
                existing.resolved &= known.resolved;
                existing.reopened_count =
                    existing.reopened_count.saturating_add(known.reopened_count);
                // Coalesced rows may have visited the same session. Summing
                // their counts would invent sessions; retain raw counts above.
                existing.sessions_seen = existing.sessions_seen.max(known.sessions_seen);
                existing.raw_issue_ids.extend(known.raw_issue_ids);
                existing
                    .resolved_raw_issue_ids
                    .extend(known.resolved_raw_issue_ids);
                existing.resolution_history.extend(known.resolution_history);
                for evidence in known.evidence.into_iter().chain(known.evidence_history) {
                    if !existing
                        .evidence
                        .iter()
                        .chain(existing.evidence_history.iter())
                        .any(|old| same_evidence_receipt(old, &evidence))
                    {
                        existing.evidence_history.push(evidence);
                    }
                }
            } else {
                merged.insert(id, known);
            }
        }
        catalog.issues = merged;
        catalog.schema_version = SCHEMA_VERSION;
    } else {
        for known in catalog.issues.values_mut() {
            normalize_known_paths(root, known);
        }
    }
    Ok(catalog)
}

fn normalize_known_paths(root: &Path, known: &mut KnownIssue) {
    for evidence in known
        .evidence
        .iter_mut()
        .chain(known.evidence_history.iter_mut())
    {
        if let Some(path) = portable_capture_path(root, &evidence.path) {
            evidence.path = path;
        }
    }
    for session in [&mut known.first_session, &mut known.last_session] {
        let text = session.to_string_lossy().replace('\\', "/");
        let parts: Vec<_> = text.split('/').collect();
        if let Some(index) = parts.iter().position(|part| *part == "sessions")
            && parts.len() == index + 2
            && parts[index + 1].starts_with("session-")
        {
            *session = PathBuf::from("sessions").join(parts[index + 1]);
        }
    }
}

fn relative_path(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root)
        .map(Path::to_path_buf)
        .unwrap_or_else(|_| path.to_path_buf())
}

/// Historical absolute paths identify a logical artifact inside the supplied
/// root. They are never opened on the original PC's path or outside this root.
fn portable_capture_path(root: &Path, path: &Path) -> Option<PathBuf> {
    let path = path.strip_prefix(root).unwrap_or(path);
    let text = path.to_string_lossy().replace('\\', "/");
    let parts: Vec<_> = text.split('/').collect();
    if parts.iter().any(|part| matches!(*part, "." | "..")) {
        return None;
    }
    let index = parts.iter().position(|part| *part == "sessions")?;
    if parts.len() != index + 4
        || !parts[index + 1].starts_with("session-")
        || parts[index + 2] != "captures"
        || !parts[index + 3].starts_with("capture-")
    {
        return None;
    }
    Some(
        PathBuf::from("sessions")
            .join(parts[index + 1])
            .join("captures")
            .join(parts[index + 3]),
    )
}

fn usable_evidence(root: &Path, evidence: &Evidence) -> bool {
    let Some(relative) = portable_capture_path(root, &evidence.path) else {
        return false;
    };
    let path = root.join(relative);
    if ensure_capture_path(root, &path).is_err() {
        return false;
    }
    let Ok(metadata) = ordinary_file(&path) else {
        return false;
    };
    if metadata.len() != evidence.bytes || metadata.len() == 0 || metadata.len() > MAX_STATE_BYTES {
        return false;
    }
    let Some(hash) = identity_hash(&evidence.application_identity) else {
        return false;
    };
    let archive = root.join("builds").join(hash).join(ARCHIVED_EXECUTABLE);
    ensure_directory(&root.join("builds")).is_ok()
        && ensure_directory(&root.join("builds").join(hash)).is_ok()
        && ordinary_file(&archive).is_ok_and(|metadata| metadata.len() <= EXECUTABLE_BUDGET)
        && hash_file(&archive).is_ok_and(|actual| actual.eq_ignore_ascii_case(hash))
        && hash_file(&path).is_ok_and(|actual| actual.eq_ignore_ascii_case(&evidence.sha256))
}

fn ensure_capture_path(root: &Path, path: &Path) -> io::Result<()> {
    let sessions = root.join("sessions");
    let relative = path.strip_prefix(&sessions).map_err(io::Error::other)?;
    let components: Vec<_> = relative.components().collect();
    if components.len() != 3
        || !components[0]
            .as_os_str()
            .to_string_lossy()
            .starts_with("session-")
        || components[1].as_os_str() != "captures"
        || !components[2]
            .as_os_str()
            .to_string_lossy()
            .starts_with("capture-")
    {
        return Err(io::Error::other(
            "capture path is outside recorder-owned directories",
        ));
    }
    ensure_directory(&sessions)?;
    ensure_directory(&sessions.join(components[0]))?;
    ensure_directory(&sessions.join(components[0]).join("captures"))
}

fn archive_executable(root: &Path) -> ExecutableInfo {
    let mut info = ExecutableInfo {
        package_version: env!("CARGO_PKG_VERSION").into(),
        ..ExecutableInfo::default()
    };
    let result: io::Result<()> = (|| {
        let identity = crate::lycostate::executable_identity()?;
        let hash = identity_hash(&identity)
            .ok_or_else(|| io::Error::other("application identity is not SHA256"))?
            .to_owned();
        info.application_identity = Some(identity);
        info.sha256 = Some(hash.clone());
        let source = std::env::current_exe()?;
        info.current_path = Some(source.clone());
        let source_metadata = ordinary_file(&source)?;
        let builds = root.join("builds");
        fs::create_dir_all(&builds)?;
        ensure_directory(&builds)?;
        let build_dir = builds.join(&hash);
        fs::create_dir_all(&build_dir)?;
        ensure_directory(&build_dir)?;
        let archive = build_dir.join(ARCHIVED_EXECUTABLE);
        if archive.exists() {
            if ordinary_file(&archive)?.len() > EXECUTABLE_BUDGET {
                return Err(io::Error::other(
                    "existing replay executable archive exceeds byte budget",
                ));
            }
            if hash_file(&archive)? != hash {
                return Err(io::Error::other(
                    "existing replay executable archive hash mismatch; archive was preserved",
                ));
            }
        } else {
            if retained_bytes(root, true)?.saturating_add(source_metadata.len()) > EXECUTABLE_BUDGET
            {
                return Err(io::Error::other(
                    "executable archive budget exhausted; this build cannot be replayed after its original executable is replaced",
                ));
            }
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&archive)?;
            let copy = (|| {
                io::copy(&mut File::open(&source)?, &mut output)?;
                output.sync_all()?;
                if hash_file(&archive)? != hash {
                    return Err(io::Error::other(
                        "new replay executable archive hash mismatch",
                    ));
                }
                Ok(())
            })();
            drop(output);
            if let Err(error) = copy {
                if ordinary_file(&archive).is_ok() {
                    let _ = fs::remove_file(&archive);
                }
                return Err(error);
            }
        }
        info.archive_bytes = ordinary_file(&archive)?.len();
        info.archived_path = Some(relative_path(root, &archive));
        Ok(())
    })();
    if let Err(error) = result {
        info.error = Some(error.to_string());
    }
    info
}

fn identity_hash(identity: &str) -> Option<&str> {
    let (_, hash) = identity.rsplit_once(':')?;
    (hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(hash)
}

/// Scan only recorder-owned shallow directories and ordinary files.
fn retained_bytes(root: &Path, executable: bool) -> io::Result<u64> {
    let base = root.join(if executable { "builds" } else { "sessions" });
    if !base.exists() {
        return Ok(0);
    }
    ensure_directory(&base)?;
    let mut total = 0u64;
    for entry in fs::read_dir(&base)? {
        let path = entry?.path();
        if ensure_directory(&path).is_err() {
            continue;
        }
        if executable {
            if let Ok(metadata) = ordinary_file(&path.join(ARCHIVED_EXECUTABLE)) {
                total = total.saturating_add(metadata.len());
            }
        } else {
            if !path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("session-"))
            {
                continue;
            }
            let captures = path.join("captures");
            if ensure_directory(&captures).is_err() {
                continue;
            }
            for capture in fs::read_dir(captures)? {
                let path = capture?.path();
                if path.file_name().is_some_and(|name| {
                    let name = name.to_string_lossy();
                    name.starts_with("capture-") && name.ends_with(".lycostate")
                }) && let Ok(metadata) = ordinary_file(&path)
                {
                    total = total.saturating_add(metadata.len());
                }
            }
        }
    }
    Ok(total)
}

fn retained_screenshot_bytes(root: &Path) -> io::Result<u64> {
    let sessions = root.join("sessions");
    if !sessions.exists() {
        return Ok(0);
    }
    ensure_directory(&sessions)?;
    let mut total = 0u64;
    for entry in fs::read_dir(&sessions)? {
        let session = entry?.path();
        if ensure_directory(&session).is_err()
            || !session
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("session-"))
        {
            continue;
        }
        let captures = session.join("captures");
        if ensure_directory(&captures).is_err() {
            continue;
        }
        for entry in fs::read_dir(captures)? {
            let path = entry?.path();
            if path.file_name().is_some_and(|name| {
                let name = name.to_string_lossy();
                name.starts_with("capture-mark-") && name.ends_with(".png")
            }) && let Ok(metadata) = ordinary_file(&path)
            {
                total = total.saturating_add(metadata.len());
            }
        }
    }
    Ok(total)
}

fn hash_file(path: &Path) -> io::Result<String> {
    ordinary_file(path)?;
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hasher.finish_hex())
}

fn ordinary_file(path: &Path) -> io::Result<Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || reparse(&metadata) {
        return Err(io::Error::other(
            "artifact must be an ordinary file, not a link or reparse point",
        ));
    }
    Ok(metadata)
}

fn ensure_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() || reparse(&metadata) {
        return Err(io::Error::other(
            "playtest directory must not be a link or reparse point",
        ));
    }
    Ok(())
}

fn reparse(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = metadata;
        false
    }
}

fn atomic_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    if bytes.len() as u64 > MAX_JSON_BYTES {
        return Err(io::Error::other(
            "playtest JSON exceeds its retained byte budget",
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("report has no parent"))?;
    ensure_directory(parent)?;
    if path.exists() {
        ordinary_file(path)?;
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("report has no name"))?
        .to_string_lossy();
    let temporary = parent.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut created = false;
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        created = true;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        // Flush the named artifact after replacement, before any durable ack.
        File::options().write(true).open(path)?.sync_all()
    })();
    if result.is_err() && created && ordinary_file(&temporary).is_ok() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn bounded(value: &str, max: usize) -> String {
    let mut end = value.len().min(max);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

fn elapsed_ms(start: Instant) -> u64 {
    start.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
}

#[cfg(test)]
#[path = "../tests/unit/playtest_log/tests.rs"]
mod tests;
