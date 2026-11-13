//! Sparse opt-in playtest recording and exact state capture coordination.
//! Diagnostic snapshots represent the next safe host boundary after a report.
use super::*;
use crate::playtest_log::{
    self, BoundaryContext, CaptureKind, CaptureRequest, PresentedScreenshot, RecorderEvent,
    ScreenshotRequest,
};
use std::collections::{BTreeSet, VecDeque};

const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(120);
const CAPTURE_ADMISSION_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HOST_MANUAL_MARKS: usize = 64;
const NOTICE_LIFETIME: Duration = Duration::from_secs(12);

struct PendingCapture {
    request: CaptureRequest,
    queued_at: Instant,
    origin_context: BoundaryContext,
    started: bool,
    completion: Option<Result<(), String>>,
    boundary: BoundaryContext,
}

struct PendingScreenshot {
    request: ScreenshotRequest,
    queued_at: Instant,
    readback_queued: bool,
    completion: Option<Result<PresentedScreenshot, String>>,
}

#[derive(Clone)]
pub(super) struct PresentedMoment {
    pub(super) context: BoundaryContext,
    pub(super) frame: u64,
    pub(super) picture_tick: Option<u64>,
    pub(super) movie_frame: Option<u64>,
    pub(super) picture_kind: String,
    pub(super) native_picture_epoch: Option<u64>,
}

#[derive(PartialEq, Eq)]
struct HudStatus {
    seconds: u64,
    issues: usize,
    new_issues: usize,
    captures: usize,
    historical_captures: u64,
    capture_attempts: u64,
    manual_marks: u64,
    event_overflow: u64,
    pending: usize,
    dropped: u64,
    failed: bool,
}

pub(super) struct PlaytestIo {
    root: PathBuf,
    auto_start: bool,
    stop_requested: bool,
    stop_started: Option<Instant>,
    initial_requested: bool,
    next_checkpoint: Option<Instant>,
    pending: Option<PendingCapture>,
    /// Launched with `--playtest`. Only then are runtime accuracy notices
    /// (a skipped Run, an omitted output) drawn on screen; ordinary play
    /// records them in the accuracy log alone.
    launched_for_playtest: bool,
    /// The recorder's last result and when it was shown; it leaves after
    /// [`NOTICE_LIFETIME`].
    last_message: Option<(String, Instant)>,
    notices: VecDeque<(String, Instant)>,
    last_status: Option<HudStatus>,
    last_checkpoint: Option<(u64, u64)>,
    pending_screenshots: VecDeque<PendingScreenshot>,
    inflight_manual_marks: BTreeSet<u64>,
    last_presented: Option<PresentedMoment>,
    mark_ticks: Vec<u64>,
    mark_movie_frames: Vec<u64>,
}

impl PlaytestIo {
    pub(super) fn new(
        root: Option<PathBuf>,
        auto_start: bool,
        mut mark_ticks: Vec<u64>,
        mut mark_movie_frames: Vec<u64>,
    ) -> Self {
        mark_ticks.sort_unstable();
        mark_ticks.dedup();
        mark_movie_frames.sort_unstable();
        mark_movie_frames.dedup();
        let root = root.unwrap_or_else(|| {
            crate::config::documents_dir()
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."))
                .join("playtests")
        });
        Self {
            root,
            auto_start,
            stop_requested: false,
            stop_started: None,
            initial_requested: false,
            next_checkpoint: None,
            pending: None,
            launched_for_playtest: auto_start,
            last_message: None,
            notices: VecDeque::new(),
            last_status: None,
            last_checkpoint: None,
            pending_screenshots: VecDeque::new(),
            inflight_manual_marks: BTreeSet::new(),
            last_presented: None,
            mark_ticks,
            mark_movie_frames,
        }
    }

    /// Whether runtime accuracy notices are drawn on screen: only in a
    /// `--playtest` launch.
    pub(super) fn shows_runtime_notices(&self) -> bool {
        self.launched_for_playtest
    }

    fn notice(&mut self, message: String) {
        eprintln!("playtest: {message}");
        self.notices.push_back((message, Instant::now()));
        while self.notices.len() > 8 {
            self.notices.pop_front();
        }
    }

    fn shutdown_ready(&self, worker_pending: usize, automatic_active: bool) -> bool {
        self.pending.is_none()
            && self.pending_screenshots.is_empty()
            && self.inflight_manual_marks.is_empty()
            && worker_pending == 0
            && !automatic_active
    }

    fn notice_text(&self) -> String {
        self.notices
            .iter()
            .filter(|(_, at)| at.elapsed() < NOTICE_LIFETIME)
            .map(|(notice, _)| format!("\n{notice}"))
            .collect()
    }

    pub(super) fn status_text(&self) -> Option<String> {
        if let Some(status) = playtest_log::status() {
            let seconds = status.elapsed.as_secs();
            let finishing = if self.stop_requested {
                " · finishing"
            } else {
                ""
            };
            let capturing = if self.pending.is_some() {
                " · snapshot pending"
            } else {
                ""
            };
            let error = if status.last_error.is_some() {
                " · error; see report"
            } else {
                ""
            };
            let notice = self.notice_text();
            Some(format!(
                "Playtest {:02}:{:02} · {} new / {} distinct issues\n{} retained / {} saved historically · {} attempts · {} marks · {} pending{}{capturing}{finishing}{error}{}{notice}",
                seconds / 60,
                seconds % 60,
                status.new_issues,
                status.unique_issues,
                status.captures,
                status.historical_captures,
                status.capture_attempts,
                status.manual_marks,
                status.pending_captures,
                if status.dropped_diagnostics == 0 {
                    String::new()
                } else {
                    format!(" · {} diagnostics dropped", status.dropped_diagnostics)
                },
                if status.event_overflow == 0 {
                    String::new()
                } else {
                    format!(
                        " · {} UI acknowledgements lost; see durable report",
                        status.event_overflow
                    )
                },
            ))
        } else if self.auto_start {
            Some("Playtest recorder starting…".into())
        } else {
            let notices = self.notice_text();
            let message = self
                .last_message
                .as_ref()
                .filter(|(_, at)| at.elapsed() < NOTICE_LIFETIME)
                .map(|(message, _)| message.as_str());
            match (message, notices.is_empty()) {
                (Some(message), _) => Some(format!("{message}{notices}")),
                (None, false) => Some(notices.trim_start().to_owned()),
                (None, true) => None,
            }
        }
    }
}

impl Game {
    /// The recorder keys answer only with `--debug-menu` or in a
    /// `--playtest` launch.
    pub(super) fn playtest_available(&self) -> bool {
        crate::playback::debug_menu_enabled() || self.playtest.launched_for_playtest
    }

    pub(super) fn toggle_playtest(&mut self) {
        self.playtest.auto_start = false;
        if playtest_log::status().is_some() {
            self.playtest.stop_requested = true;
            self.playtest.stop_started.get_or_insert_with(Instant::now);
            if let Some(pending) = &mut self.playtest.pending
                && !pending.started
                && pending.completion.is_none()
            {
                pending.completion = Some(Err("The player stopped this playtest before a safe capture boundary was available.".into()));
            }
            self.flush_playtest_capture_completion();
        } else {
            self.start_playtest_recording();
        }
        self.ui_redraw_pending = true;
    }

    pub(super) fn mark_playtest_issue(&mut self) {
        if playtest_log::status().is_none() || self.playtest.stop_requested {
            self.playtest.last_message = Some((
                "Start a playtest before marking a moment.".into(),
                Instant::now(),
            ));
            self.playtest
                .notice("Moment was not recorded: the recorder is inactive or finishing.".into());
            self.ui_redraw_pending = true;
            return;
        }
        if self.playtest.inflight_manual_marks.len() >= MAX_HOST_MANUAL_MARKS {
            self.playtest.notice(
                "Moment was not recorded: the bounded host manual-mark queue is full.".into(),
            );
            self.ui_redraw_pending = true;
            return;
        }
        let note = self.playtest_boundary_note("Player marked this moment");
        match playtest_log::request_manual_mark(self.playtest_boundary_context(), &note) {
            Ok(mark_id) => {
                self.playtest.inflight_manual_marks.insert(mark_id);
                self.playtest
                    .notice(format!("Mark #{mark_id} is waiting for a durable write."));
            }
            Err(error) => self
                .playtest
                .notice(format!("Moment was not recorded: {error}")),
        }
        self.ui_redraw_pending = true;
    }

    pub(super) fn poll_playtest(&mut self) {
        if std::mem::take(&mut self.playtest.auto_start) {
            self.start_playtest_recording();
        }
        self.publish_playtest_boundary();
        self.poll_playtest_events();
        self.poll_playtest_screenshot();
        self.accept_playtest_state_result();
        self.flush_playtest_capture_completion();
        // Results and notices leave on their own, recorder or not.
        if self
            .playtest
            .last_message
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= NOTICE_LIFETIME)
        {
            self.playtest.last_message = None;
            self.ui_redraw_pending = true;
        }
        if self
            .playtest
            .notices
            .front()
            .is_some_and(|(_, at)| at.elapsed() >= NOTICE_LIFETIME)
        {
            self.playtest
                .notices
                .retain(|(_, at)| at.elapsed() < NOTICE_LIFETIME);
            self.ui_redraw_pending = true;
        }
        let Some(status) = playtest_log::status() else {
            return;
        };
        let hud_status = HudStatus {
            seconds: status.elapsed.as_secs(),
            issues: status.unique_issues,
            new_issues: status.new_issues,
            captures: status.captures,
            historical_captures: status.historical_captures,
            capture_attempts: status.capture_attempts,
            manual_marks: status.manual_marks,
            event_overflow: status.event_overflow,
            pending: status.pending_captures,
            dropped: status.dropped_diagnostics,
            failed: status.last_error.is_some(),
        };
        if self.playtest.last_status.as_ref() != Some(&hud_status) {
            self.playtest.last_status = Some(hud_status);
            self.ui_redraw_pending = true;
        }
        if self.playtest.stop_requested {
            if let Some(pending) = &mut self.playtest.pending
                && !pending.started
                && pending.completion.is_none()
            {
                pending.completion = Some(Err(
                    "The playtest stopped before a safe capture boundary was available.".into(),
                ));
            }
            self.cancel_waiting_playtest_captures();
            let worker_pending = playtest_log::status().map_or(0, |status| status.pending_captures);
            let timed_out = self
                .playtest
                .stop_started
                .is_some_and(|at| at.elapsed() >= CAPTURE_ADMISSION_TIMEOUT)
                && !self.state_io.automatic_active();
            if timed_out && !self.playtest.shutdown_ready(worker_pending, false) {
                self.playtest.notice("Recorder completion acknowledgements did not arrive within 15 seconds; unresolved marks remain unconfirmed and will receive explicit finalization results in the report.".into());
            }
            if timed_out
                || self
                    .playtest
                    .shutdown_ready(worker_pending, self.state_io.automatic_active())
            {
                self.stop_playtest_recording();
            }
            return;
        }
        self.poll_playtest_verification_marks();
        let now = Instant::now();
        if self.playtest.next_checkpoint.is_some_and(|due| now >= due)
            && self.playtest_checkpoint_ready()
        {
            let kind = if self.playtest.initial_requested {
                CaptureKind::Periodic
            } else {
                CaptureKind::Initial
            };
            let note = self.playtest_boundary_note("Rolling checkpoint for possible later issues");
            let queued = playtest_log::request_capture(kind, &note);
            if queued {
                self.playtest.initial_requested = true;
            }
            self.playtest.next_checkpoint = Some(
                now + if queued {
                    CHECKPOINT_INTERVAL
                } else {
                    Duration::from_secs(10)
                },
            );
        }
        if self.playtest.pending.is_none()
            && !self.state_io.automatic_active()
            && let Some(request) = playtest_log::take_capture_request()
        {
            self.playtest.pending = Some(PendingCapture {
                origin_context: request.requested_context.clone(),
                request,
                queued_at: now,
                started: false,
                completion: None,
                boundary: BoundaryContext::default(),
            });
        }
        let Some(pending) = &self.playtest.pending else {
            return;
        };
        if pending.started || pending.completion.is_some() {
            return;
        }
        let error: Option<String> = if pending.request.kind == CaptureKind::Manual
            && pending.origin_context.runtime_epoch.is_none()
        {
            Some("The marked moment had no playback runtime; its image may still be saved, but no replay state can reproduce that host boundary.".into())
        } else if pending.origin_context.runtime_epoch.is_some()
            && !same_runtime_context(&pending.origin_context, &self.playtest_boundary_context())
        {
            Some("The playback runtime changed while this capture was waiting for a safe boundary; no state was written for the original request.".into())
        } else if self.error.is_some() {
            Some("The game failed before a portable playtest snapshot could be taken.".into())
        } else if now.saturating_duration_since(pending.queued_at) >= CAPTURE_ADMISSION_TIMEOUT {
            Some("No safe picture and portable playback boundary became available within 15 seconds; no state was written.".into())
        } else {
            None
        };
        if let Some(error) = error {
            if let Some(pending) = &mut self.playtest.pending {
                pending.completion = Some(Err(error));
            }
            self.flush_playtest_capture_completion();
            return;
        }
        if !self.playtest_capture_ready() {
            return;
        }
        let Some(pending) = self.playtest.pending.as_ref() else {
            return;
        };
        let result = self.begin_automatic_state_save(
            pending.request.id,
            pending.request.path.clone(),
            pending.request.max_bytes,
        );
        let Some(pending) = self.playtest.pending.as_mut() else {
            return;
        };
        match result {
            Ok(()) => pending.started = true,
            Err(error) => pending.completion = Some(Err(error)),
        }
        self.flush_playtest_capture_completion();
    }

    pub(super) fn finish_playtest_on_exit(&mut self) {
        self.playtest.auto_start = false;
        self.playtest.stop_requested = true;
        self.playtest.stop_started.get_or_insert_with(Instant::now);
        self.poll_playtest_events();
        for pending in &mut self.playtest.pending_screenshots {
            if pending.completion.is_none() {
                pending.completion = Some(Err("The game closed before this mark's window frame could be presented and read back; no PNG was saved.".into()));
            }
        }
        self.finish_automatic_state_on_exit();
        self.accept_playtest_state_result();
        if let Some(pending) = &mut self.playtest.pending
            && pending.completion.is_none()
        {
            pending.completion = Some(Err(
                "The game closed before the requested safe-boundary snapshot completed.".into(),
            ));
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while (!self.playtest.shutdown_ready(
            playtest_log::status().map_or(0, |status| status.pending_captures),
            false,
        )) && Instant::now() < deadline
        {
            self.poll_playtest_events();
            self.poll_playtest_screenshot();
            self.cancel_waiting_playtest_captures();
            if !self.playtest.shutdown_ready(
                playtest_log::status().map_or(0, |status| status.pending_captures),
                false,
            ) {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        if !self.playtest.shutdown_ready(
            playtest_log::status().map_or(0, |status| status.pending_captures),
            false,
        ) {
            eprintln!(
                "playtest: capture completion could not reach the recorder before exit; the final report must treat it as unconfirmed."
            );
        }
        self.stop_playtest_recording();
    }

    fn start_playtest_recording(&mut self) {
        match playtest_log::start(&self.playtest.root) {
            Ok(path) => {
                self.publish_playtest_boundary();
                self.playtest.stop_requested = false;
                self.playtest.stop_started = None;
                self.playtest.initial_requested = false;
                self.playtest.next_checkpoint = Some(Instant::now());
                self.playtest.last_message = Some((
                    format!("Playtest recording to {}", path.display()),
                    Instant::now(),
                ));
                self.playtest.notices.clear();
                self.playtest.last_status = None;
                self.playtest.last_checkpoint = None;
                self.playtest.inflight_manual_marks.clear();
                self.playtest.pending_screenshots.clear();
            }
            Err(error) => {
                let message = format!("Could not start the playtest recorder: {error}");
                eprintln!("playtest: {message}");
                self.playtest.last_message = Some((message, Instant::now()));
            }
        }
        self.ui_redraw_pending = true;
    }

    fn stop_playtest_recording(&mut self) {
        let counts = playtest_log::status().map(|status| {
            format!(
                "{} retained / {} saved historically · {} attempts · {} marks",
                status.captures,
                status.historical_captures,
                status.capture_attempts,
                status.manual_marks,
            )
        });
        match playtest_log::stop() {
            Ok(Some(path)) => {
                let message = format!(
                    "Playtest complete · {}{}",
                    path.display(),
                    counts.map_or(String::new(), |counts| format!("\n{counts}"))
                );
                eprintln!("playtest: {message}");
                self.playtest.last_message = Some((message, Instant::now()));
            }
            Ok(None) => {}
            Err(error) => {
                let message = format!("Could not finalize the playtest report: {error}");
                eprintln!("playtest: {message}");
                self.playtest.last_message = Some((message, Instant::now()));
            }
        }
        self.playtest.stop_requested = false;
        self.playtest.stop_started = None;
        self.playtest.next_checkpoint = None;
        self.playtest.pending = None;
        self.playtest.pending_screenshots.clear();
        self.playtest.inflight_manual_marks.clear();
        self.ui_redraw_pending = true;
    }

    fn accept_playtest_state_result(&mut self) {
        let Some(result) = self.take_automatic_state_result() else {
            return;
        };
        let Some(pending) = &mut self.playtest.pending else {
            eprintln!(
                "playtest: an automatic state completed without its recorder request; completion is unconfirmed."
            );
            return;
        };
        if pending.request.id != result.id {
            pending.completion = Some(Err("Automatic state response belongs to a different capture request; it was not linked.".into()));
            return;
        }
        if let Ok(artifact) = &result.result
            && matches!(
                pending.request.kind,
                CaptureKind::Initial | CaptureKind::Periodic
            )
            && let Some(epoch) = artifact.boundary.playback_epoch
        {
            self.playtest.last_checkpoint = Some((epoch, artifact.tick));
        }
        if let Ok(artifact) = &result.result {
            pending.boundary = artifact.boundary.clone();
        }
        pending.completion = Some(
            result
                .result
                .map(|artifact| {
                    eprintln!(
                        "playtest: published next safe boundary file tick {} digest {} at {}; recorder acknowledgement pending",
                        artifact.tick,
                        artifact.digest,
                        artifact.path.display()
                    );
                })
                .map_err(|error| {
                    eprintln!("playtest capture: {error}");
                    error
                }),
        );
    }

    fn flush_playtest_capture_completion(&mut self) {
        let Some(pending) = &self.playtest.pending else {
            return;
        };
        let Some(result) = &pending.completion else {
            return;
        };
        if playtest_log::complete_capture_with_context(
            &pending.request,
            result.clone(),
            pending.boundary.clone(),
        ) {
            self.playtest.pending = None;
            self.ui_redraw_pending = true;
        }
    }

    fn cancel_waiting_playtest_captures(&mut self) {
        self.flush_playtest_capture_completion();
        if self.playtest.pending.is_some() || self.state_io.automatic_active() {
            return;
        }
        while let Some(request) = playtest_log::take_capture_request() {
            self.playtest.pending = Some(PendingCapture {
                origin_context: request.requested_context.clone(),
                request,
                queued_at: Instant::now(),
                started: false,
                completion: Some(Err("The playtest stopped after worker admission and before a safe capture boundary was available; no state was written.".into())),
                boundary: BoundaryContext::default(),
            });
            self.flush_playtest_capture_completion();
            if self.playtest.pending.is_some() {
                break;
            }
        }
    }

    fn playtest_capture_ready(&self) -> bool {
        if self.state_io.busy_for_settings()
            || self.state_io.automatic_active()
            || self.settings_session.is_some()
            || self.title_load_menu.is_some()
            || self.field_save_menu.is_some()
            || self.window.is_none()
            || self.error.is_some()
            || (!self.field_mode && self.boot.state() != BootState::TitleScript)
        {
            return false;
        }
        self.runtime.as_ref().is_some_and(|runtime| {
            let status = runtime.game_status();
            !status.preparation_pending
                && status.first_picture_pending.is_none()
                && status.settings_request.is_none()
                && self.state_io.automatic_boundary_ready(
                    &status.phase,
                    status.unsupported_pause.is_some(),
                    !self.field_mode && self.title_picture_epoch.is_some(),
                )
        })
    }

    fn playtest_checkpoint_ready(&self) -> bool {
        self.playtest_capture_ready()
            && (!self.playtest.initial_requested
                || self.runtime.as_ref().is_some_and(|runtime| {
                    let status = runtime.game_status();
                    matches!(
                        status.phase,
                        PlaybackPhase::Playing | PlaybackPhase::Buffering { .. }
                    ) && self.playtest.last_checkpoint.is_none_or(|(epoch, tick)| {
                        runtime.epoch() != epoch || status.tick.0 > tick
                    })
                }))
    }

    fn playtest_boundary_note(&self, label: &str) -> String {
        let context = self.playtest_boundary_context();
        let last_picture = self.playtest.last_presented.as_ref();
        format!(
            "{label}; requested boundary={context:?}; last presented native tick={:?} movie frame={:?} kind={:?}; PNG is the next successfully presented surface after durable admission; replay state is the next safe boundary",
            last_picture.and_then(|picture| picture.picture_tick),
            last_picture.and_then(|picture| picture.movie_frame),
            last_picture.map(|picture| picture.picture_kind.as_str()),
        )
    }

    pub(super) fn playtest_boundary_context(&self) -> BoundaryContext {
        let mut context = BoundaryContext {
            field_generation: u64::from(self.field_generation),
            presented_frame: (self.frames > 0).then_some(self.frames),
            ..BoundaryContext::default()
        };
        if let Some(runtime) = &self.runtime {
            let status = runtime.game_status();
            context.runtime_epoch = Some(self.runtime_generation);
            context.playback_epoch = (runtime.epoch() != 0).then_some(runtime.epoch());
            if !status.preparation_pending {
                context.tick = Some(status.tick.0);
                if status.boundary_map_tick == Some(status.tick) {
                    context.map = status.boundary_map;
                    context.map_tick = Some(status.tick.0);
                }
            }
        }
        context
    }

    pub(super) fn publish_playtest_boundary(&self) {
        let _ = playtest_log::publish_boundary_context(self.playtest_boundary_context());
    }

    fn poll_playtest_verification_marks(&mut self) {
        let tick = self.runtime.as_ref().and_then(|runtime| {
            let field_required = self.smoke_field || self.capture_field;
            ((!field_required || self.field_mode)
                && (self.field_mode || self.boot.state() == BootState::TitleScript))
                .then(|| runtime.game_status().tick.0)
        });
        while tick.is_some_and(|tick| {
            self.playtest
                .mark_ticks
                .first()
                .is_some_and(|at| *at <= tick)
        }) {
            let target = self.playtest.mark_ticks.remove(0);
            eprintln!("verification.playtest.mark boundary_target={target} actual={tick:?}");
            self.mark_playtest_issue();
        }
        let movie_frame = self
            .movie_owns_picture()
            .then_some(self.last_movie_picture)
            .flatten()
            .map(|(frame, _)| frame);
        while movie_frame.is_some_and(|frame| {
            self.playtest
                .mark_movie_frames
                .first()
                .is_some_and(|at| *at <= frame)
        }) {
            let target = self.playtest.mark_movie_frames.remove(0);
            eprintln!("verification.playtest.mark movie_target={target} presented={movie_frame:?}");
            self.mark_playtest_issue();
        }
    }

    fn poll_playtest_events(&mut self) {
        while let Some(event) = playtest_log::take_event() {
            match event {
                RecorderEvent::ManualMarkDurable {
                    mark_id,
                    requested_elapsed_ms,
                    durable_elapsed_ms,
                    screenshot,
                } => {
                    self.playtest.notice(format!("Mark #{mark_id} recorded · requested {requested_elapsed_ms} ms · durable {durable_elapsed_ms} ms."));
                    self.playtest
                        .pending_screenshots
                        .push_back(PendingScreenshot {
                            request: screenshot,
                            queued_at: Instant::now(),
                            readback_queued: false,
                            completion: None,
                        });
                }
                RecorderEvent::ManualMarkFailed {
                    mark_id,
                    error,
                    completed_elapsed_ms,
                } => {
                    self.playtest.inflight_manual_marks.remove(&mark_id);
                    self.playtest.notice(format!(
                        "Mark #{mark_id} was not durable at {completed_elapsed_ms} ms: {error}"
                    ));
                }
                RecorderEvent::CaptureAdmitted {
                    capture_id,
                    manual_mark_id,
                    requested_elapsed_ms,
                    admitted_elapsed_ms,
                } => {
                    let owner = request_label(capture_id, manual_mark_id);
                    self.playtest.notice(format!("{owner} state admitted · requested {requested_elapsed_ms} ms · admitted {admitted_elapsed_ms} ms · waiting for a safe boundary."));
                }
                RecorderEvent::CaptureRefused {
                    manual_mark_id,
                    kind,
                    error,
                    requested_elapsed_ms,
                    completed_elapsed_ms,
                } => {
                    let owner = manual_mark_id
                        .map_or_else(|| format!("{kind:?}"), |id| format!("Mark #{id}"));
                    self.playtest.notice(format!("{owner} state refused · requested {requested_elapsed_ms} ms · completed {completed_elapsed_ms} ms: {error}"));
                }
                RecorderEvent::CaptureCompleted {
                    capture_id,
                    manual_mark_id,
                    result,
                    completed_elapsed_ms,
                    boundary,
                } => {
                    let owner = request_label(capture_id, manual_mark_id);
                    let outcome = result.map_or_else(
                        |error| format!("failed: {error}"),
                        |()| {
                            format!(
                                "saved at tick {:?}, runtime {:?}/{:?}",
                                boundary.tick, boundary.runtime_epoch, boundary.playback_epoch
                            )
                        },
                    );
                    self.playtest.notice(format!(
                        "{owner} state {outcome} · completed {completed_elapsed_ms} ms."
                    ));
                }
                RecorderEvent::ScreenshotCompleted {
                    mark_id,
                    result,
                    completed_elapsed_ms,
                } => {
                    self.playtest.inflight_manual_marks.remove(&mark_id);
                    let outcome =
                        result.map_or_else(|error| format!("failed: {error}"), |()| "saved".into());
                    self.playtest.notice(format!(
                        "Mark #{mark_id} PNG {outcome} · completed {completed_elapsed_ms} ms."
                    ));
                }
            }
            self.ui_redraw_pending = true;
        }
    }

    fn poll_playtest_screenshot(&mut self) {
        let current = self.playtest_boundary_context();
        let Some(pending) = self.playtest.pending_screenshots.front_mut() else {
            return;
        };
        if let Some(result) = &pending.completion {
            if playtest_log::complete_manual_screenshot(pending.request.mark_id, result.clone()) {
                self.playtest.pending_screenshots.pop_front();
                self.ui_redraw_pending = true;
            } else if pending.queued_at.elapsed() >= CAPTURE_ADMISSION_TIMEOUT {
                pending.completion = Some(Err("The recorder command queue did not admit the screenshot result within 15 seconds; its PNG was not acknowledged as saved.".into()));
            }
            return;
        }
        let error: Option<String> = if self.playtest.stop_requested {
            Some("The playtest stopped before this marked window frame could be presented and read back; no PNG was saved.".into())
        } else if !same_runtime_context(&pending.request.requested_context, &current) {
            Some("The playback runtime or transport epoch changed after the mark; a later runtime's picture was not substituted for the requested moment.".into())
        } else if pending.request.max_bytes == 0 {
            Some("The recorder has no remaining screenshot byte budget; the durable mark is retained without a PNG.".into())
        } else if pending.queued_at.elapsed() >= CAPTURE_ADMISSION_TIMEOUT {
            Some("No successfully presented window frame became available for readback within 15 seconds; no PNG was saved.".into())
        } else {
            None
        };
        if let Some(error) = error {
            if let Some(window) = &mut self.window {
                window
                    .surface
                    .cancel_manual_readback(pending.request.mark_id, error.clone());
                let _ = window.surface.take_manual_readback();
            }
            pending.completion = Some(Err(error));
            self.ui_redraw_pending = true;
        } else if !pending.readback_queued {
            if let Some(window) = &mut self.window {
                match window
                    .surface
                    .queue_manual_readback(pending.request.mark_id)
                {
                    Ok(()) => pending.readback_queued = true,
                    Err(error) => pending.completion = Some(Err(error)),
                }
            }
            self.ui_redraw_pending = true;
        }
    }
}

fn same_runtime_context(requested: &BoundaryContext, actual: &BoundaryContext) -> bool {
    requested.runtime_epoch == actual.runtime_epoch
        && requested.playback_epoch == actual.playback_epoch
        && requested.field_generation == actual.field_generation
}

fn request_label(capture_id: u64, mark_id: Option<u64>) -> String {
    mark_id.map_or_else(
        || format!("Capture #{capture_id}"),
        |mark_id| format!("Mark #{mark_id} / state #{capture_id}"),
    )
}

/// Account for a presented surface even if a later readback failed. A readback
/// result alone cannot acknowledge a frame. Successful frame accounting stays
/// with redraw's ordinary metrics and picture acknowledgments.
pub(super) fn finish_surface_paint(
    io: &mut PlaytestIo,
    frames: &mut u64,
    presented: bool,
    readback: Option<(u64, Result<frame_surface::PresentedSurfaceImage, String>)>,
    moment: PresentedMoment,
    result: Result<f64, String>,
) -> Result<f64, String> {
    if presented {
        record_presented_frame(io, readback, moment);
        if result.is_err() {
            *frames = frames.saturating_add(1);
        }
    }
    result
}

pub(super) fn record_presented_frame(
    io: &mut PlaytestIo,
    readback: Option<(u64, Result<frame_surface::PresentedSurfaceImage, String>)>,
    moment: PresentedMoment,
) {
    io.last_presented = Some(moment.clone());
    let Some((mark_id, result)) = readback else {
        return;
    };
    let Some(pending) = io.pending_screenshots.front_mut() else {
        eprintln!(
            "playtest: screenshot #{mark_id} has no matching durable mark request; it was not saved."
        );
        return;
    };
    if pending.request.mark_id != mark_id {
        pending.completion = Some(Err(
            "The screenshot readback belongs to a different manual mark; it was not linked.".into(),
        ));
        return;
    }
    pending.completion = Some(result.and_then(|image| {
        let readback_delay_ms =
            u64::try_from(image.presented_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        let presented_elapsed_ms = playtest_log::recording_elapsed_ms()
            .ok_or("The recorder stopped before screenshot admission.")?
            .saturating_sub(readback_delay_ms);
        presented_screenshot(
            &pending.request.requested_context,
            image,
            moment,
            presented_elapsed_ms,
        )
    }));
}

fn presented_screenshot(
    requested: &BoundaryContext,
    image: frame_surface::PresentedSurfaceImage,
    moment: PresentedMoment,
    presented_elapsed_ms: u64,
) -> Result<PresentedScreenshot, String> {
    if !same_runtime_context(requested, &moment.context)
        || moment
            .native_picture_epoch
            .is_some_and(|epoch| moment.context.playback_epoch != Some(epoch))
    {
        return Err("The successfully presented image belongs to a different runtime or picture epoch; it was not saved as the marked moment.".into());
    }
    Ok(PresentedScreenshot {
        width: image.width,
        height: image.height,
        rgba: image.rgba,
        presented_context: moment.context,
        presented_frame: moment.frame,
        presented_elapsed_ms,
        picture_tick: moment.picture_tick,
        movie_frame: moment.movie_frame,
        picture_kind: moment.picture_kind,
    })
}

#[cfg(test)]
#[path = "../tests/unit/game_playtest/tests.rs"]
mod tests;
