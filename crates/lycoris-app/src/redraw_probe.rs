//! Cadence-probe rows that explain a late or repeated present. Off unless
//! `LYCORIS_CADENCE_PROBE` names a file; nothing here feeds back into pacing.
//!
//! - `redraw_wake`: a RedrawRequested event, and how long after the first
//!   unanswered request it came. `-1,0` when no counted request preceded it
//!   (only the main loop's and the drag/resize loop's requests are counted).
//! - `redraw_skip`: a redraw that took its deadline without showing a new
//!   game picture. `stage` is `not_ready` (a picture redraw found its picture
//!   not ready and painted nothing), `acquire` (no surface image; `reason` is
//!   the acquisition outcome) or `repeat` (a UI redraw painted while the
//!   picture drawn ahead was not yet due, so the game picture repeated).
//! - `redraw_late`: a present 20 ms or more after the previous one, with what
//!   happened once a refresh had passed since that previous present:
//!   admission checks (`polls`, `wait_polls` of them answered Wait,
//!   `lock_polls` on a busy lock), redraw requests and events, skipped
//!   redraws and the last Wait reason; plus the longest gap between checks
//!   and the longest request-to-event delay since that present. A check
//!   counts once per main-loop pass and once per redraw. A hidden window
//!   resets it, so no row spans a hidden stretch.
//!
//! Gate reasons: `sim_lock`, `audio_lock`, `slot_lock` (a busy lock),
//! `not_due` (detail `tick>eligible`), `empty`, `other_epoch`, `restore`,
//! `discard`, and `none` for a collected picture refused for another cause.
//! Wait reasons add `status_lock`, `epoch`, `painted` (detail: the tick
//! already shown), `phase` (detail: the transport phase) and `movie`.
use crate::frame_pacing::{PacingPhase, RedrawAdmission};
use crate::metrics::cadence_probe;
use crate::playback::gate_miss::GateMiss;
use std::time::{Duration, Instant};

/// One 60 Hz refresh.
const PERIOD: Duration = Duration::from_nanos(16_666_667);
/// More than one 60 Hz refresh, as `surface_acquire` uses.
const LATE: Duration = Duration::from_millis(20);

/// Why an admission check answered Wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WaitReason {
    Admitted,
    Movie,
    StatusLock,
    Phase(PacingPhase),
    Epoch,
    Painted(u64),
    Gate(GateMiss),
}

impl WaitReason {
    /// Why `paced_redraw_admission` answered Wait for these inputs.
    pub(crate) fn of(
        status: Option<(u64, PacingPhase)>,
        ready: Option<(u64, lycoris_core::Tick)>,
        last_picture: Option<(u64, u64)>,
        gate: GateMiss,
    ) -> Self {
        let Some((epoch, phase)) = status else {
            return Self::StatusLock;
        };
        let Some((ready_epoch, tick)) = ready else {
            return Self::Gate(gate);
        };
        if ready_epoch != epoch {
            return Self::Epoch;
        }
        if last_picture
            .is_some_and(|(last_epoch, last_tick)| last_epoch == ready_epoch && tick.0 <= last_tick)
        {
            return Self::Painted(tick.0);
        }
        Self::Phase(phase)
    }

    fn is_lock(self) -> bool {
        matches!(
            self,
            Self::StatusLock
                | Self::Gate(GateMiss::SimulationLock | GateMiss::AudioLock | GateMiss::SlotLock)
        )
    }

    fn code(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::Movie => "movie",
            Self::StatusLock => "status_lock",
            Self::Phase(_) => "phase",
            Self::Epoch => "epoch",
            Self::Painted(_) => "painted",
            Self::Gate(gate) => gate.code(),
        }
    }

    fn detail(self) -> String {
        match self {
            Self::Phase(phase) => format!("{phase:?}"),
            Self::Painted(tick) => tick.to_string(),
            Self::Gate(gate) => gate.detail(),
            _ => "-".to_owned(),
        }
    }
}

/// What happened since the last present. The counters cover only the time
/// from a refresh after it.
#[derive(Default)]
struct Span {
    polls: u32,
    wait_polls: u32,
    lock_polls: u32,
    /// The last Wait reason among the counted checks.
    reason: Option<WaitReason>,
    /// The longest gap between two admission checks.
    poll_gap: Duration,
    requests: u32,
    wakes: u32,
    /// The longest request-to-event delay.
    wake: Duration,
    skips: u32,
}

/// State behind the redraw rows. Fed only while the probe is on.
#[derive(Default)]
pub(crate) struct RedrawProbe {
    last_present: Option<Instant>,
    /// This redraw's start and the deadline it took.
    started: Option<(Instant, Instant)>,
    last_poll: Option<Instant>,
    /// The first unanswered redraw request and how many have been made since.
    requested: Option<(Instant, u32)>,
    span: Span,
    /// Rows written: wake and repeat rows can come every frame, so each has
    /// its own bound and cannot use up the rarer late and skip rows'.
    wake_rows: u32,
    repeat_rows: u32,
    rows: u32,
}

impl RedrawProbe {
    fn overdue(&self, now: Instant) -> bool {
        self.last_present.is_some_and(|at| now >= at + PERIOD)
    }

    /// An admission check at `now` and its answer.
    pub(crate) fn poll(&mut self, now: Instant, admission: RedrawAdmission, reason: WaitReason) {
        if let Some(last) = self.last_poll {
            self.span.poll_gap = self.span.poll_gap.max(now.saturating_duration_since(last));
        }
        self.last_poll = Some(now);
        if !self.overdue(now) {
            return;
        }
        let span = &mut self.span;
        span.polls = span.polls.saturating_add(1);
        if admission == RedrawAdmission::Wait {
            span.wait_polls = span.wait_polls.saturating_add(1);
            if reason.is_lock() {
                span.lock_polls = span.lock_polls.saturating_add(1);
            }
            span.reason = Some(reason);
        }
    }

    /// A redraw was requested from the window at `now`.
    pub(crate) fn requested(&mut self, now: Instant) {
        let first = self.requested.get_or_insert((now, 0));
        first.1 = first.1.saturating_add(1);
        if self.overdue(now) {
            self.span.requests = self.span.requests.saturating_add(1);
        }
    }

    /// `redraw_wake,ms,delay_ms,requests` for a RedrawRequested event.
    pub(crate) fn redraw_event(&mut self, now: Instant) {
        if self.overdue(now) {
            self.span.wakes = self.span.wakes.saturating_add(1);
        }
        let request = self.requested.take().map(|(at, count)| {
            let delay = now.saturating_duration_since(at);
            self.span.wake = self.span.wake.max(delay);
            (delay, count)
        });
        if self.wake_rows >= cadence_probe::KIND_ROWS {
            return;
        }
        self.wake_rows += 1;
        let fields = match request {
            Some((delay, count)) => format!("{:.3},{count}", ms(delay)),
            None => "-1,0".to_owned(),
        };
        cadence_probe::record("redraw_wake", &fields);
    }

    /// This redraw started at `now` and took the deadline `deadline`.
    pub(crate) fn started(&mut self, now: Instant, deadline: Instant) {
        self.started = Some((now, deadline));
    }

    /// `redraw_skip,ms,late_ms,stage,reason,detail`: this redraw took its
    /// deadline and presented nothing.
    pub(crate) fn skipped(&mut self, stage: &str, reason: &str, detail: &str) {
        self.span.skips = self.span.skips.saturating_add(1);
        if self.take_row() {
            self.skip_row(stage, reason, detail);
        }
    }

    /// A `repeat` skip row: this redraw presents, but the picture drawn
    /// ahead was not due, so the game picture shows again. These can come
    /// every frame, so they have their own bound.
    pub(crate) fn repeated(&mut self, reason: &str, detail: &str) {
        if self.repeat_rows < cadence_probe::KIND_ROWS {
            self.repeat_rows += 1;
            self.skip_row("repeat", reason, detail);
        }
    }

    fn skip_row(&self, stage: &str, reason: &str, detail: &str) {
        let late = self.started.map_or(-1.0, |(at, deadline)| {
            ms(at.saturating_duration_since(deadline))
        });
        cadence_probe::record(
            "redraw_skip",
            &format!("{late:.3},{stage},{reason},{detail}"),
        );
    }

    /// A present at `at`. `redraw_late` when it came 20 ms or more after the
    /// previous one.
    pub(crate) fn presented(&mut self, at: Instant, acquire_ms: f64) {
        if let (Some(previous), Some((start, deadline))) = (self.last_present, self.started)
            && at.saturating_duration_since(previous) >= LATE
            && self.take_row()
        {
            let span = &self.span;
            let (reason, detail) = span.reason.map_or_else(
                || ("-", "-".to_owned()),
                |reason| (reason.code(), reason.detail()),
            );
            let fields = format!(
                "{:.3},{:.3},{:.3},{acquire_ms:.3},{},{},{},{:.3},{},{},{:.3},{},{reason},{detail}",
                ms(at.saturating_duration_since(previous)),
                ms(start.saturating_duration_since(previous)),
                ms(start.saturating_duration_since(deadline)),
                span.polls,
                span.wait_polls,
                span.lock_polls,
                ms(span.poll_gap),
                span.requests,
                span.wakes,
                ms(span.wake),
                span.skips
            );
            cadence_probe::record("redraw_late", &fields);
        }
        self.last_present = Some(at);
        self.span = Span::default();
    }

    /// The window was hidden or shown again, or its pictures are retired
    /// unseen: the next present starts afresh instead of reporting the
    /// hidden stretch as late.
    pub(crate) fn forget_present(&mut self) {
        self.last_present = None;
        self.span = Span::default();
    }

    fn take_row(&mut self) -> bool {
        let free = self.rows < cadence_probe::KIND_ROWS;
        if free {
            self.rows += 1;
        }
        free
    }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

#[cfg(test)]
#[path = "../tests/unit/redraw_probe/tests.rs"]
mod tests;
