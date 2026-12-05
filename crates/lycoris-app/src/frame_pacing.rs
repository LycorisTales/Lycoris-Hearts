//! Window pacing shared by the game and the viewer: when a redraw may acquire
//! a surface image, the present mode and MSAA requests, how many refreshes
//! each picture stays up, and the audio-clock present pacer.

use crate::{config, metrics, simulation_worker};
use egui_wgpu::wgpu;
use egui_winit::winit::event::WindowEvent;
use std::time::{Duration, Instant};

pub fn requested_present_mode() -> Result<Option<wgpu::PresentMode>, String> {
    let Some(value) = std::env::var_os("LYCORIS_PRESENT_MODE") else {
        return Ok(None);
    };
    let value = value
        .to_str()
        .ok_or("LYCORIS_PRESENT_MODE is not valid Unicode")?
        .to_ascii_lowercase();
    match value.as_str() {
        "fifo" => Ok(Some(wgpu::PresentMode::Fifo)),
        "mailbox" => Ok(Some(wgpu::PresentMode::Mailbox)),
        "fifo-relaxed" => Ok(Some(wgpu::PresentMode::FifoRelaxed)),
        _ => Err(format!(
            "LYCORIS_PRESENT_MODE={value:?} is invalid; use fifo, mailbox, or fifo-relaxed"
        )),
    }
}

/// The live picture's requested MSAA sample count: the persisted
/// Anti-Aliasing setting, unless `LYCORIS_MSAA` names 1, 2, 4 or 8.
/// Diagnostics only; any other value is ignored and the setting stands. The
/// adapter cap (`msaa_support`) applies once the device exists.
pub fn picture_msaa_samples(setting: config::AntiAliasing) -> u32 {
    std::env::var("LYCORIS_MSAA")
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|samples| matches!(samples, 1 | 2 | 4 | 8))
        .unwrap_or_else(|| setting.samples())
}

/// The window surface's own MSAA, which covers only the UI and the picture
/// quad: 4x whenever the picture is multisampled, as before, else none.
pub fn window_msaa_samples(picture: u32) -> u32 {
    if picture > 1 { 4 } else { 1 }
}

pub fn request_redraw_from_event(response_repaint: bool, event: &WindowEvent) -> bool {
    // egui-winit describes RedrawRequested itself as repaint-worthy. Feeding
    // that response back into request_redraw creates a self-sustaining redraw
    // loop in every present mode. The completed redraw and about_to_wait own
    // scheduling; input and system events still request their UI paint here.
    response_repaint && !matches!(event, WindowEvent::RedrawRequested)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacingPhase {
    Idle,
    Preparing,
    Playing,
    Paused,
    Buffering,
    Completed,
    Stopped,
    Failed,
}

impl From<simulation_worker::PresentationPhase> for PacingPhase {
    fn from(phase: simulation_worker::PresentationPhase) -> Self {
        match phase {
            simulation_worker::PresentationPhase::Idle => Self::Idle,
            simulation_worker::PresentationPhase::Preparing => Self::Preparing,
            simulation_worker::PresentationPhase::Playing => Self::Playing,
            simulation_worker::PresentationPhase::Paused => Self::Paused,
            simulation_worker::PresentationPhase::Buffering => Self::Buffering,
            simulation_worker::PresentationPhase::Completed => Self::Completed,
            simulation_worker::PresentationPhase::Stopped => Self::Stopped,
            simulation_worker::PresentationPhase::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedrawAdmission {
    /// Ordinary UI/system work bypasses picture pacing.
    Ui,
    /// A canonical PacketSlot reading says a new picture is due.
    Picture,
    /// No work currently justifies acquiring and painting a surface image.
    Wait,
}

pub fn configured_picture_policy(name: &str, value: Option<&str>) -> Result<bool, String> {
    match value {
        None | Some("1") => Ok(true),
        Some("0") => Ok(false),
        Some(value) => Err(format!("{name}={value:?} is invalid; use 0 or 1")),
    }
}

pub fn retry_picture_before_acquire(
    admission: RedrawAdmission,
    preacquire_attempted: bool,
    picture_ready: bool,
) -> bool {
    admission == RedrawAdmission::Picture && preacquire_attempted && !picture_ready
}

pub fn paced_redraw_admission(
    enabled: bool,
    ui_pending: bool,
    cutscene_visible: bool,
    preacquired_picture: bool,
    status: Option<(u64, PacingPhase)>,
    last_picture: Option<(u64, u64)>,
    ready: Option<(u64, lycoris_core::Tick)>,
) -> RedrawAdmission {
    if ui_pending || !enabled || !cutscene_visible {
        return RedrawAdmission::Ui;
    }
    if preacquired_picture {
        return RedrawAdmission::Picture;
    }
    let Some((epoch, phase)) = status else {
        return RedrawAdmission::Wait;
    };
    // Preparation progress is a UI state. It must remain visible even
    // before the new epoch has a first picture to arm the pacer.
    if matches!(phase, PacingPhase::Preparing | PacingPhase::Buffering) {
        return RedrawAdmission::Ui;
    }
    let due = ready.is_some_and(|(ready_epoch, tick)| {
        ready_epoch == epoch
            && last_picture.is_none_or(|(last_epoch, last_tick)| {
                last_epoch != ready_epoch || tick.0 > last_tick
            })
    });
    if due
        && matches!(
            phase,
            PacingPhase::Playing | PacingPhase::Completed | PacingPhase::Paused
        )
    {
        // Paused accepts one due packet for Step and a restored boundary. It
        // then returns to Wait because the tick is no longer newer than
        // last_picture.
        return RedrawAdmission::Picture;
    }
    RedrawAdmission::Wait
}

/// Whether a display at this refresh shows every 60 Hz picture for the same
/// number of refreshes: whole multiples of 60 Hz, including the 1000/1001
/// rates (reported as 59 or 59.94 Hz).
pub fn holds_pictures_evenly(refresh_millihertz: u32) -> bool {
    let multiple = refresh_millihertz.saturating_add(30_000) / 60_000;
    multiple > 0 && refresh_millihertz.abs_diff(multiple * 60_000) <= multiple * 1_000
}

/// Refreshes each 60 Hz picture should stay on screen: the whole multiple of
/// 60 Hz above 60 (2 at 120 Hz, 4 at 240 Hz), else 1, so the next refresh
/// shows the next picture.
pub fn even_present_interval(refresh_millihertz: u32) -> u32 {
    if holds_pictures_evenly(refresh_millihertz) {
        (refresh_millihertz.saturating_add(30_000) / 60_000).max(1)
    } else {
        1
    }
}

/// Seconds each picture must stay up before the next may replace it, for a
/// hold of more than one refresh: that many refreshes less 2 ms or half a
/// refresh, whichever is shorter, so rounding never adds a refresh. `None`
/// for a hold of one.
pub fn minimum_present_duration(refresh_millihertz: u32) -> Option<f64> {
    let interval = even_present_interval(refresh_millihertz);
    if interval < 2 {
        return None;
    }
    let period = 1000.0 / f64::from(refresh_millihertz);
    Some(f64::from(interval) * period - (period / 2.0).min(0.002))
}

/// Exclusive fullscreen mode order: an even picture hold first, then the
/// highest refresh, then colour depth.
pub fn exclusive_mode_rank(refresh_millihertz: u32, bit_depth: u16) -> (bool, u32, u16) {
    (
        holds_pictures_evenly(refresh_millihertz),
        refresh_millihertz,
        bit_depth,
    )
}

pub fn presentation_work_state(
    status: simulation_worker::PresentationStatus,
    last_picture: Option<(u64, u64)>,
    painted_step_target: Option<(u64, u64)>,
) -> (bool, Option<(u64, u64)>) {
    let painted_current =
        last_picture.is_some_and(|(epoch, tick)| epoch == status.epoch && tick >= status.tick.0);
    if status.preparation_pending
        || status.first_picture_pending.is_some()
        || status.capture_hold_pending.is_some()
        || status.step_runs_pending > 0
    {
        return (true, painted_step_target);
    }
    if status.phase == simulation_worker::PresentationPhase::Completed && !painted_current {
        return (true, painted_step_target);
    }
    let Some(target) = status.step_target_runs else {
        return (false, painted_step_target);
    };
    let key = (status.epoch, target);
    if painted_step_target == Some(key) {
        return (false, painted_step_target);
    }
    if matches!(
        status.phase,
        simulation_worker::PresentationPhase::Stopped
            | simulation_worker::PresentationPhase::Failed
    ) {
        return (false, Some(key));
    }
    if status.runs_executed < target
        && status.phase != simulation_worker::PresentationPhase::Completed
    {
        return (true, painted_step_target);
    }
    if painted_current {
        (false, Some(key))
    } else {
        (true, painted_step_target)
    }
}

#[derive(Default)]
pub struct AudioPresentPacer {
    pub enabled: bool,
    pub dwm_probe_enabled: bool,
    pub last_picture: Option<(u64, u64)>,
    pub(crate) last_refresh: Option<u64>,
    pub(crate) first_sample: Option<(Instant, u64, Option<u64>)>,
    pub(crate) samples: u32,
    pub(crate) same_refresh: u32,
    pub(crate) skipped_refreshes: u64,
    pub(crate) skipped_ticks: u64,
    pub(crate) unavailable_refresh: u32,
    pub(crate) trace_rows: u32,
}

impl AudioPresentPacer {
    pub const POLL_INTERVAL: Duration = Duration::from_millis(1);
    pub(crate) const MAX_TRACE_ROWS: u32 = 1_024;

    pub fn configure(&mut self, present_mode: Option<wgpu::PresentMode>) -> Result<(), String> {
        self.enabled = match std::env::var("LYCORIS_AUDIO_PRESENT_PACER") {
            Err(std::env::VarError::NotPresent) => true,
            Ok(value) => configured_picture_policy("LYCORIS_AUDIO_PRESENT_PACER", Some(&value))?,
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err("LYCORIS_AUDIO_PRESENT_PACER is not valid Unicode".to_owned());
            }
        };
        if self.enabled
            && !matches!(
                present_mode,
                None | Some(
                    wgpu::PresentMode::AutoVsync
                        | wgpu::PresentMode::Fifo
                        | wgpu::PresentMode::Mailbox
                )
            )
        {
            return Err(
                "Audio picture pacing requires AutoVsync, FIFO or Mailbox; use LYCORIS_AUDIO_PRESENT_PACER=0 for other diagnostic modes"
                    .to_owned(),
            );
        }
        self.dwm_probe_enabled = match std::env::var("LYCORIS_DWM_COMPOSITION_PROBE") {
            Err(std::env::VarError::NotPresent) => false,
            Ok(value) if value == "1" => true,
            Ok(value) => {
                return Err(format!(
                    "LYCORIS_DWM_COMPOSITION_PROBE={value:?} is invalid; use 1 or leave it unset"
                ));
            }
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err("LYCORIS_DWM_COMPOSITION_PROBE is not valid Unicode".to_owned());
            }
        };
        Ok(())
    }

    pub fn record(&mut self, frame: u32, epoch: u64, tick: u64, timing: Option<(u64, u64)>) {
        if !self.enabled && !self.dwm_probe_enabled {
            return;
        }
        let refresh = timing.map(|(refresh, _)| refresh);
        if self
            .last_picture
            .is_some_and(|(last_epoch, last_tick)| epoch == last_epoch && tick <= last_tick)
        {
            return;
        }
        if let Some((last_epoch, last_tick)) = self.last_picture
            && epoch == last_epoch
        {
            self.skipped_ticks = self
                .skipped_ticks
                .saturating_add(tick.saturating_sub(last_tick).saturating_sub(1));
        }
        if self.dwm_probe_enabled {
            match (self.last_refresh, refresh) {
                (Some(previous), Some(current)) if current <= previous => {
                    self.same_refresh = self.same_refresh.saturating_add(1);
                }
                (Some(previous), Some(current)) => {
                    self.skipped_refreshes = self
                        .skipped_refreshes
                        .saturating_add(current.saturating_sub(previous).saturating_sub(1));
                }
                (_, None) => {
                    self.unavailable_refresh = self.unavailable_refresh.saturating_add(1);
                }
                _ => {}
            }
        }
        if self.first_sample.is_none() {
            self.first_sample = Some((Instant::now(), tick, refresh));
        }
        self.samples = self.samples.saturating_add(1);
        self.last_picture = Some((epoch, tick));
        self.last_refresh = refresh.or(self.last_refresh);
        if self.dwm_probe_enabled
            && self.trace_rows < Self::MAX_TRACE_ROWS
            && metrics::cadence_probe::enabled()
        {
            metrics::cadence_probe::record(
                "dwm",
                &format!(
                    "{frame},{epoch},{tick},{},{}",
                    refresh.map_or_else(|| "unavailable".to_owned(), |value| value.to_string()),
                    timing.map_or_else(|| "unavailable".to_owned(), |(_, qpc)| qpc.to_string())
                ),
            );
            self.trace_rows += 1;
        }
    }

    pub fn summary(&self) -> Option<String> {
        (self.enabled || self.dwm_probe_enabled).then(|| {
            let (elapsed, tick_span, refresh_span) = match (
                self.first_sample,
                self.last_picture,
                self.last_refresh,
            ) {
                (Some((started, first_tick, first_refresh)), Some((_, last_tick)), last_refresh) => (
                    started.elapsed().as_secs_f64(),
                    last_tick.saturating_sub(first_tick),
                    first_refresh.zip(last_refresh).map(|(first, last)| last.saturating_sub(first)),
                ),
                _ => (0.0, 0, None),
            };
            let mut result = format!(
                "Audio-eligible picture pacer diagnostic: {} tick-tagged presentations over {:.3} s, tick span {} and {} event ticks skipped. The pacer displayed only canonically prepared, audio-eligible pictures; PacketSlot rechecked eligibility at collection or staged promotion.",
                self.samples, elapsed, tick_span, self.skipped_ticks,
            );
            if self.dwm_probe_enabled {
                use std::fmt::Write as _;
                let _ = write!(
                    result,
                    " Optional DWM observation: cRefresh counter-unit span {:?}, {} consecutive presentations with the same sampled cRefresh value, {} intervening cRefresh counter units and {} unavailable samples. cRefresh is not assumed to count physical monitor refreshes. The latest polled DwmGetCompositionTimingInfo sample can trail composition by several milliseconds and reports desktop composition timing, not proof of this surface's physical scanout.",
                    refresh_span,
                    self.same_refresh,
                    self.skipped_refreshes,
                    self.unavailable_refresh,
                );
            }
            result
        })
    }
}

/// What [`PictureSkip`] just decided, for the log.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PictureSkipChange {
    /// The game was held to this many ticks a second; every second picture
    /// is now drawn unseen.
    On { ticks_per_second: f64 },
    /// Skipping did not let the game pass its ticks faster, so it stopped.
    NoGain { ticks_per_second: f64 },
    /// The screen takes pictures quickly again; every picture is shown.
    Probe,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PictureSkipState {
    Watching,
    Skipping { before: f64, settled: bool },
    Off,
}

/// Keeps the game at its own speed when the screen takes pictures slower
/// than the game makes them: every second picture is drawn offscreen and
/// retired unseen, as a hidden window's pictures are, so the simulation is
/// never held for the screen. A game whose pictures are taken on time is
/// never touched.
#[derive(Debug)]
pub struct PictureSkip {
    state: PictureSkipState,
    last: Option<(Instant, u64, u64)>,
    run_started: Option<(Instant, u64)>,
    run_pictures: u32,
    skip_this: bool,
    quick_shows: u32,
    quick_needed: u32,
    probing: bool,
    probe_runs: u32,
    slow_shows: u32,
    recent: std::collections::VecDeque<(Instant, u64)>,
    /// Pictures still to pass unmeasured after a start, a load or a pause.
    settling: u32,
}

impl Default for PictureSkip {
    fn default() -> Self {
        Self {
            state: PictureSkipState::Watching,
            last: None,
            run_started: None,
            run_pictures: 0,
            skip_this: false,
            quick_shows: 0,
            quick_needed: Self::QUICK_SHOWS,
            probing: false,
            probe_runs: 0,
            slow_shows: 0,
            recent: std::collections::VecDeque::new(),
            settling: 0,
        }
    }
}

impl PictureSkip {
    /// Pictures in one measured run.
    pub const RUN: u32 = 20;
    /// A longer wait than this between pictures is a load or a pause, not a
    /// slow screen, and starts the run again.
    pub const GAP: Duration = Duration::from_millis(250);
    /// Skipping starts when a run's ticks passed no faster than this.
    pub const SLOW_TICKS_PER_SECOND: f64 = 40.0;
    /// Skipping stays only while the ticks pass this much faster than
    /// before it started.
    pub const GAIN: f64 = 1.2;
    /// A shown picture whose screen image arrived within this is one the
    /// screen had room for.
    pub const QUICK_SHOW: Duration = Duration::from_millis(6);
    /// Quick shows in a row before every picture is tried again; doubled each
    /// time the try fails, up to [`Self::QUICK_SHOWS_MAX`]. One run, so a
    /// short slowdown that started skipping costs well under a second.
    pub const QUICK_SHOWS: u32 = Self::RUN;
    pub const QUICK_SHOWS_MAX: u32 = 1_800;
    /// A shown picture that waited this long for its screen image was held
    /// back by the screen.
    pub const SLOW_SHOW: Duration = Duration::from_millis(20);
    /// This many slow shows in a row, with the ticks passing slowly across
    /// them, start skipping without waiting for a whole run.
    pub const SLOW_SHOWS: u32 = 4;

    pub fn skipping(&self) -> bool {
        matches!(self.state, PictureSkipState::Skipping { .. })
    }

    /// The window or its screen changed: measure afresh.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Whether the game picture about to be shown should be retired unseen
    /// instead. Ask once per picture, and only for a picture nothing waits to
    /// see.
    pub fn skip_next(&mut self) -> bool {
        if !self.skipping() {
            return false;
        }
        self.skip_this = !self.skip_this;
        self.skip_this
    }

    /// A shown picture waited this long for its screen image.
    pub fn shown_after(&mut self, wait: Duration) -> Option<PictureSkipChange> {
        if !self.skipping() {
            self.slow_shows = if wait >= Self::SLOW_SHOW {
                self.slow_shows.saturating_add(1)
            } else {
                0
            };
            return None;
        }
        if wait >= Self::QUICK_SHOW {
            self.quick_shows = 0;
            return None;
        }
        self.quick_shows += 1;
        if self.quick_shows < self.quick_needed {
            return None;
        }
        self.state = PictureSkipState::Watching;
        self.probing = true;
        self.probe_runs = 0;
        self.quick_shows = 0;
        self.skip_this = false;
        self.restart_run(None);
        Some(PictureSkipChange::Probe)
    }

    /// The game took the picture of `tick`, shown or unseen, at `now`. What
    /// is measured is how fast the ticks pass, since a game that is not held
    /// passes sixty a second however few pictures are shown.
    pub fn consumed(&mut self, now: Instant, epoch: u64, tick: u64) -> Option<PictureSkipChange> {
        // Another session, or its clock set back: nothing learnt carries over.
        if self
            .last
            .is_some_and(|(_, last_epoch, last_tick)| epoch != last_epoch || tick < last_tick)
        {
            self.reset();
        }
        let gap = self
            .last
            .map(|(last, ..)| now.saturating_duration_since(last));
        self.last = Some((now, epoch, tick));
        if self.state == PictureSkipState::Off {
            return None;
        }
        // The first run after a start, a load or a pause is not measured: the
        // GPU is still coming up to speed and its slow pictures pass.
        if gap.is_none_or(|gap| gap > Self::GAP) {
            // This picture and one run after it.
            self.settling = Self::RUN + 1;
        }
        if self.settling > 0 {
            self.settling -= 1;
            self.restart_run(Some((now, tick)));
            self.recent.clear();
            self.recent.push_back((now, tick));
            self.slow_shows = 0;
            return None;
        }
        // The quick start: the last few pictures each waited on the screen
        // and the ticks passed slowly across them.
        self.recent.push_back((now, tick));
        while self.recent.len() > Self::SLOW_SHOWS as usize + 1 {
            self.recent.pop_front();
        }
        if self.state == PictureSkipState::Watching
            && self.slow_shows >= Self::SLOW_SHOWS
            && self.recent.len() == Self::SLOW_SHOWS as usize + 1
            && let Some(&(first, first_tick)) = self.recent.front()
        {
            let seconds = now.saturating_duration_since(first).as_secs_f64();
            let rate = tick.saturating_sub(first_tick) as f64 / seconds.max(f64::EPSILON);
            if rate <= Self::SLOW_TICKS_PER_SECOND {
                self.restart_run(Some((now, tick)));
                return Some(self.start_skipping(rate));
            }
        }
        let Some((started, first_tick)) = self.run_started else {
            self.restart_run(Some((now, tick)));
            return None;
        };
        self.run_pictures += 1;
        if self.run_pictures < Self::RUN {
            return None;
        }
        let seconds = now.saturating_duration_since(started).as_secs_f64();
        self.restart_run(Some((now, tick)));
        if seconds <= 0.0 {
            return None;
        }
        let rate = tick.saturating_sub(first_tick) as f64 / seconds;
        match self.state {
            PictureSkipState::Watching if rate <= Self::SLOW_TICKS_PER_SECOND => {
                Some(self.start_skipping(rate))
            }
            PictureSkipState::Watching => {
                if self.probing {
                    self.probe_runs += 1;
                    if self.probe_runs >= 3 {
                        self.probing = false;
                        self.quick_needed = Self::QUICK_SHOWS;
                    }
                }
                None
            }
            // The first run after the change still holds pictures queued
            // before it.
            PictureSkipState::Skipping {
                before,
                settled: false,
            } => {
                self.state = PictureSkipState::Skipping {
                    before,
                    settled: true,
                };
                None
            }
            PictureSkipState::Skipping { before, .. } if rate < before * Self::GAIN => {
                self.state = PictureSkipState::Off;
                Some(PictureSkipChange::NoGain {
                    ticks_per_second: rate,
                })
            }
            PictureSkipState::Skipping { .. } | PictureSkipState::Off => None,
        }
    }

    fn start_skipping(&mut self, rate: f64) -> PictureSkipChange {
        if self.probing {
            // Showing every picture was still too much: wait longer before
            // trying again.
            self.quick_needed = (self.quick_needed * 2).min(Self::QUICK_SHOWS_MAX);
            self.probing = false;
        }
        self.state = PictureSkipState::Skipping {
            before: rate,
            settled: false,
        };
        self.skip_this = false;
        self.quick_shows = 0;
        self.slow_shows = 0;
        PictureSkipChange::On {
            ticks_per_second: rate,
        }
    }

    fn restart_run(&mut self, now: Option<(Instant, u64)>) {
        self.run_started = now;
        self.run_pictures = 0;
    }
}

/// Shortens the line of pictures waiting for the screen.
///
/// A picture is due when the clock that admits pictures reaches its tick.
/// Ordered playback shows every picture, so one late screen refresh leaves
/// each later picture a tick behind that clock for the rest of the session,
/// and a few of them add up to a tenth of a second between a button and its
/// picture. When the shown picture stays two or more ticks behind, one
/// picture is retired unseen, as a hidden window's pictures are, and the
/// line is one shorter. A picture shown as it falls due is never touched.
#[derive(Debug)]
pub struct PictureCatchUp {
    /// Pictures in a row seen at least [`Self::BEHIND`] ticks late, and the
    /// least late of them.
    run: u32,
    least: u64,
    needed: u32,
    /// How late the run before the last retired picture was.
    retired_at: Option<u64>,
}

impl Default for PictureCatchUp {
    fn default() -> Self {
        Self {
            run: 0,
            least: u64::MAX,
            needed: Self::RUN,
            retired_at: None,
        }
    }
}

impl PictureCatchUp {
    /// One tick behind is the picture after the one that just fell due.
    const BEHIND: u64 = 2;
    /// Half a second of late pictures, so one late picture retires nothing.
    const RUN: u32 = 30;
    const RUN_MAX: u32 = 1_800;

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Whether the picture about to be shown, `behind` ticks past due, is
    /// retired unseen instead. `None` is a clock that could not be read.
    ///
    /// A retired picture that left the next run no less late did not shorten
    /// the line: the game makes pictures slower than the clock asks, and
    /// retiring more would only thin the pictures shown. Each such try waits
    /// twice as long as the last.
    pub fn retire(&mut self, behind: Option<u64>) -> Option<u64> {
        let behind = behind?;
        if behind < Self::BEHIND {
            self.reset();
            return None;
        }
        self.run = self.run.saturating_add(1);
        self.least = self.least.min(behind);
        if self.run < self.needed {
            return None;
        }
        let least = self.least;
        self.needed = if self.retired_at.is_some_and(|before| least >= before) {
            self.needed.saturating_mul(2).min(Self::RUN_MAX)
        } else {
            Self::RUN
        };
        self.retired_at = Some(least);
        self.run = 0;
        self.least = u64::MAX;
        Some(least)
    }
}

#[cfg(test)]
include!("../tests/unit/frame_pacing/helpers.rs");

#[cfg(test)]
#[path = "../tests/unit/frame_pacing/tests.rs"]
mod tests;
