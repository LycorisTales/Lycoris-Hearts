//! Holding each vsynced picture on screen for a whole number of refreshes.
//!
//! With `VK_KHR_present_id` and `VK_KHR_present_wait`, a waiter thread notes
//! when each held picture reaches the screen, and a present sleeps until the
//! moment that lands its picture the held number of refreshes after the one
//! before. With `VK_GOOGLE_display_timing` (Android), a present instead asks
//! for a display time worked out from earlier pictures' screen times.

use alloc::{collections::VecDeque, sync::Arc};
use core::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use ash::{google, khr, vk};
use parking_lot::{Condvar, Mutex, MutexGuard};
#[allow(clippy::std_instead_of_core)]
use std::time::Instant;

use super::PresentHold;
use crate::vulkan::DeviceShared;

/// How far past a refresh a held picture is handed over, at most a quarter
/// of a refresh.
const MARGIN: Duration = Duration::from_millis(1);
/// The last stretch before a hand-over is spun rather than slept.
const SPIN: Duration = Duration::from_millis(1);
/// How often the waiter looks whether a picture reached the screen.
const POLL: Duration = Duration::from_micros(200);
/// A picture not on screen after this long is no longer waited for.
const WAIT_GIVE_UP: Duration = Duration::from_millis(250);
/// After a picture was given up on, newer ones are not waited for this long.
const GIVE_UP_BACKOFF: Duration = Duration::from_secs(1);
/// A poll that finds its picture shown dates it when the picture was seen
/// pending at most a poll and this long before.
const PENDING_TOLERANCE: Duration = Duration::from_micros(500);
/// A screen time further than this from a hand-over is not extrapolated to it.
const PHASE_FRESH: Duration = Duration::from_millis(250);
/// Recent presents kept to learn how many refreshes a picture takes to show.
const HISTORY: usize = 8;
/// Most pictures a display-time request is extrapolated across.
const TIMING_REACH: u32 = 4;

/// How the pacer arranged one present.
pub(super) enum Paced {
    /// No hold.
    No,
    /// Held, with this `VkPresentIdKHR` id.
    Id(u64),
    /// Held, with this `VkPresentTimeGOOGLE`.
    Time(vk::PresentTimeGOOGLE),
}

impl Paced {
    pub fn id(&self) -> Option<u64> {
        match *self {
            Self::Id(id) => Some(id),
            _ => None,
        }
    }

    pub fn time(&self) -> Option<vk::PresentTimeGOOGLE> {
        match *self {
            Self::Time(time) => Some(time),
            _ => None,
        }
    }
}

/// How a swapchain holds its pictures, chosen from the device's extensions.
pub(super) enum PresentPacing {
    /// Each picture shows from the refresh after it is ready.
    Unpaced,
    /// Sleeps before presenting, timed from when pictures reached the screen.
    Wait(WaitPacing),
    /// Asks the presentation engine for a display time.
    Timing(TimingPacing),
}

impl PresentPacing {
    pub fn new(device: &DeviceShared, swapchain: vk::SwapchainKHR) -> Self {
        let functions = &device.extension_fns;
        if cfg!(target_os = "android") {
            if let Some(functor) = &functions.display_timing {
                return Self::Timing(TimingPacing::new(functor.clone()));
            }
        }
        match &functions.present_wait {
            Some(functor) => Self::Wait(WaitPacing::new(functor.clone(), swapchain)),
            None => Self::Unpaced,
        }
    }

    /// Arranges a present held by `hold`, sleeping until its picture may be
    /// handed over.
    pub fn prepare(&mut self, swapchain: vk::SwapchainKHR, hold: PresentHold) -> Paced {
        match self {
            Self::Unpaced => Paced::No,
            Self::Wait(pacing) => pacing.prepare(hold).map_or(Paced::No, Paced::Id),
            Self::Timing(pacing) => Paced::Time(pacing.prepare(swapchain, hold)),
        }
    }

    /// Notes a present without a hold, which the next held present must not
    /// time itself from.
    pub fn unpaced(&mut self) {
        match self {
            Self::Unpaced => {}
            Self::Wait(pacing) => pacing.history.clear(),
            Self::Timing(pacing) => pacing.restart(),
        }
    }

    /// Records a present arranged by [`Self::prepare`], handed over at
    /// `queued_at`; `presented` is false when the presentation engine
    /// refused it.
    pub fn finish(&mut self, paced: &Paced, queued_at: Option<Instant>, presented: bool) {
        match (self, paced) {
            (Self::Wait(pacing), &Paced::Id(id)) => pacing.presented(id, queued_at, presented),
            (Self::Timing(pacing), &Paced::Time(_)) if !presented => pacing.restart(),
            _ => {}
        }
    }

    /// Keeps the waiter thread off the swapchain for one call on it.
    pub fn lock(&self) -> Option<MutexGuard<'_, ()>> {
        match self {
            Self::Wait(pacing) => pacing.lock(),
            _ => None,
        }
    }

    /// Ends the waiter thread; call before the swapchain is destroyed.
    pub fn stop(&mut self) {
        if let Self::Wait(pacing) = self {
            pacing.stop();
        }
    }
}

/// Pacing with `VK_KHR_present_id` and `VK_KHR_present_wait`.
pub(super) struct WaitPacing {
    functor: khr::present_wait::Device,
    swapchain: vk::SwapchainKHR,
    /// Started at the first held present.
    waiter: Option<Waiter>,
    /// The waiter could not start, failed or was stopped: present unpaced.
    off: bool,
    /// The id of the last present given one; 0 before the first.
    last_id: u64,
    /// Held presents since the last unpaced one: id and hand-over time.
    history: VecDeque<(u64, Instant)>,
    /// Whole refreshes from hand-over to screen for recent pictures.
    latencies: VecDeque<u32>,
    /// The refresh period `latencies` count in.
    latency_period: Duration,
    /// The newest shown id already counted in `latencies`.
    sampled_id: u64,
    /// The last present found no screen time to go by.
    missed: bool,
}

impl WaitPacing {
    fn new(functor: khr::present_wait::Device, swapchain: vk::SwapchainKHR) -> Self {
        Self {
            functor,
            swapchain,
            waiter: None,
            off: false,
            last_id: 0,
            history: VecDeque::with_capacity(HISTORY),
            latencies: VecDeque::with_capacity(HISTORY),
            latency_period: Duration::ZERO,
            sampled_id: 0,
            missed: false,
        }
    }

    fn lock(&self) -> Option<MutexGuard<'_, ()>> {
        self.waiter
            .as_ref()
            .map(|waiter| waiter.shared.access.lock())
    }

    fn stop(&mut self) {
        if let Some(mut waiter) = self.waiter.take() {
            waiter.stop();
        }
        self.off = true;
    }

    /// Sleeps until a present now lands its picture `hold.refreshes`
    /// refreshes after the previous one, and returns the id to present with;
    /// `None` presents unpaced. A picture ready late presents at once.
    fn prepare(&mut self, hold: PresentHold) -> Option<u64> {
        if self.off {
            return None;
        }
        if self.waiter.is_none() {
            self.waiter = Waiter::start(self.functor.clone(), self.swapchain);
            if self.waiter.is_none() {
                self.off = true;
                return None;
            }
        }
        let shared = Arc::clone(&self.waiter.as_ref()?.shared);
        let id = self.last_id + 1;
        let period = hold.period;
        if period != self.latency_period {
            self.latency_period = period;
            self.latencies.clear();
        }
        // Only a held present just before this one times it.
        let Some(&(previous_id, previous_at)) = self.history.back() else {
            return Some(id);
        };
        let lead = period * (hold.refreshes - 1) + MARGIN.min(period / 4);

        let mut state = shared.state.lock();
        if state.failed {
            drop(state);
            self.stop();
            return None;
        }
        // The first refresh after the previous hand-over, from the newest
        // screen time.
        let predicted = state
            .shown
            .filter(|&(_, at)| abs_diff(at, previous_at) <= PHASE_FRESH)
            .and_then(|(_, at)| next_refresh(at, period, previous_at))
            .map(|refresh| refresh + lead);
        if state.finished < previous_id && !self.missed {
            // Waits for the previous picture to show, no later than the
            // predicted hand-over.
            let deadline = predicted.unwrap_or_else(|| Instant::now() + period * 4);
            while state.finished < previous_id && !state.failed {
                if shared.changed.wait_until(&mut state, deadline).timed_out() {
                    break;
                }
            }
        }
        let shown = state.shown;
        drop(state);

        self.learn_latency(shown);
        let appeared = shown.filter(|&(shown_id, _)| shown_id == previous_id);
        // Until pictures show again, no present waits for the one before.
        self.missed = appeared.is_none() && predicted.is_none();
        let target = match appeared {
            // The previous picture went out on the refresh `latency`
            // refreshes before it showed.
            Some((_, at)) => at
                .checked_sub(period * self.latency())
                .map(|refresh| refresh + lead),
            None => predicted,
        };
        if let Some(target) = target.filter(|&target| target > Instant::now()) {
            sleep_until(target);
        }
        Some(id)
    }

    fn presented(&mut self, id: u64, queued_at: Option<Instant>, presented: bool) {
        self.last_id = id;
        let queued_at = queued_at.filter(|_| presented);
        match queued_at {
            Some(queued_at) => {
                if self.history.len() == HISTORY {
                    self.history.pop_front();
                }
                self.history.push_back((id, queued_at));
            }
            None => self.history.clear(),
        }
        if let Some(waiter) = &self.waiter {
            let mut state = waiter.shared.state.lock();
            if queued_at.is_some() {
                state.queued = state.queued.max(id);
                waiter.shared.changed.notify_all();
            }
        }
    }

    /// Counts the refreshes the newest shown picture took from hand-over to
    /// screen.
    fn learn_latency(&mut self, shown: Option<(u64, Instant)>) {
        let Some((shown_id, at)) = shown else {
            return;
        };
        if shown_id <= self.sampled_id {
            return;
        }
        self.sampled_id = shown_id;
        let Some(&(_, queued_at)) = self.history.iter().find(|&&(id, _)| id == shown_id) else {
            return;
        };
        let refreshes = at.saturating_duration_since(queued_at).as_nanos()
            / self.latency_period.as_nanos().max(1);
        if self.latencies.len() == HISTORY {
            self.latencies.pop_front();
        }
        self.latencies
            .push_back(u32::try_from(refreshes).unwrap_or(u32::MAX).min(8));
    }

    /// Whole refreshes an on-time picture takes from hand-over to screen;
    /// late pictures take more, so the fewest seen recently.
    fn latency(&self) -> u32 {
        self.latencies.iter().copied().min().unwrap_or(0)
    }
}

/// A thread that notes when each held picture reaches the screen.
struct Waiter {
    shared: Arc<WaiterShared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Waiter {
    fn start(functor: khr::present_wait::Device, swapchain: vk::SwapchainKHR) -> Option<Self> {
        let shared = Arc::new(WaiterShared {
            functor,
            swapchain,
            access: Mutex::new(()),
            state: Mutex::new(WaiterState::default()),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        let thread_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("wgpu-hal present wait".into())
            .spawn(move || thread_shared.run())
            .ok()?;
        Some(Self {
            shared,
            thread: Some(thread),
        })
    }

    fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        {
            let _state = self.shared.state.lock();
            self.shared.changed.notify_all();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        self.stop();
    }
}

struct WaiterShared {
    functor: khr::present_wait::Device,
    swapchain: vk::SwapchainKHR,
    /// Held around every call on the swapchain while the waiter runs, as
    /// Vulkan wants those calls externally synchronised.
    access: Mutex<()>,
    state: Mutex<WaiterState>,
    changed: Condvar,
    stop: AtomicBool,
}

#[derive(Default)]
struct WaiterState {
    /// The newest id handed to the presentation engine.
    queued: u64,
    /// The newest id the waiter is done with, shown or given up on.
    finished: u64,
    /// The newest id seen reaching the screen, and when.
    shown: Option<(u64, Instant)>,
    /// A wait failed and the waiter has ended.
    failed: bool,
}

enum Shown {
    At(Instant),
    Unknown,
    GaveUp,
    Failed,
}

impl WaiterShared {
    fn run(&self) {
        let mut backoff_until: Option<Instant> = None;
        loop {
            let id = {
                let mut state = self.state.lock();
                loop {
                    if self.stop.load(Ordering::Acquire) {
                        return;
                    }
                    if state.queued > state.finished {
                        break state.queued;
                    }
                    self.changed.wait(&mut state);
                }
            };
            let outcome = if backoff_until.is_some_and(|until| Instant::now() < until) {
                Shown::Unknown
            } else {
                self.wait_for(id)
            };
            let mut state = self.state.lock();
            state.finished = state.finished.max(id);
            match outcome {
                Shown::At(at) => state.shown = Some((id, at)),
                Shown::Unknown => {}
                Shown::GaveUp => backoff_until = Some(Instant::now() + GIVE_UP_BACKOFF),
                Shown::Failed => state.failed = true,
            }
            self.changed.notify_all();
            if state.failed {
                return;
            }
        }
    }

    /// Polls picture `id` until it reaches the screen, never blocking while
    /// the swapchain is held. Its time counts only when a poll saw it pending
    /// just before.
    fn wait_for(&self, id: u64) -> Shown {
        let started = Instant::now();
        // The last moment the picture was seen still pending.
        let mut pending_at: Option<Instant> = None;
        loop {
            if self.stop.load(Ordering::Acquire) {
                return Shown::Unknown;
            }
            let result = {
                let _access = self.access.lock();
                // SAFETY: the swapchain outlives this thread, which is joined
                // before the swapchain is destroyed, and `access` keeps this
                // call apart from the owner's calls on the swapchain.
                unsafe { self.functor.wait_for_present(self.swapchain, id, 0) }
            };
            let now = Instant::now();
            match result {
                Ok(()) | Err(vk::Result::SUBOPTIMAL_KHR) => {
                    let recent = pending_at.is_some_and(|at| now - at <= POLL + PENDING_TOLERANCE);
                    return if recent {
                        Shown::At(now)
                    } else {
                        Shown::Unknown
                    };
                }
                Err(vk::Result::TIMEOUT) => {
                    if now - started >= WAIT_GIVE_UP {
                        return Shown::GaveUp;
                    }
                    pending_at = Some(now);
                    std::thread::sleep(POLL);
                }
                Err(_) => return Shown::Failed,
            }
        }
    }
}

/// Pacing with `VK_GOOGLE_display_timing`.
pub(super) struct TimingPacing {
    functor: google::display_timing::Device,
    /// The id of the last present given one; 0 before the first.
    last_id: u32,
    /// The first id of the current run of held presents.
    first_id: u32,
    /// The newest held picture with a known screen time, in nanoseconds.
    shown: Option<(u32, u64)>,
}

impl TimingPacing {
    fn new(functor: google::display_timing::Device) -> Self {
        Self {
            functor,
            last_id: 0,
            first_id: 1,
            shown: None,
        }
    }

    /// Starts a new run of held presents, timed only from each other.
    fn restart(&mut self) {
        self.shown = None;
        self.first_id = self.last_id.checked_add(1).unwrap_or(1);
    }

    /// This present's id and the earliest display time to ask for: the
    /// newest known screen time plus the held refreshes for each picture
    /// since, less half a refresh; 0 (any time) when none is known.
    fn prepare(&mut self, swapchain: vk::SwapchainKHR, hold: PresentHold) -> vk::PresentTimeGOOGLE {
        // SAFETY: the swapchain is alive, and only its owner calls on it.
        if let Ok(timings) = unsafe { self.functor.get_past_presentation_timing(swapchain) } {
            for timing in timings {
                let ours = (self.first_id..=self.last_id).contains(&timing.present_id);
                let newer = self.shown.is_none_or(|(id, _)| timing.present_id > id);
                if ours && newer && timing.actual_present_time != 0 {
                    self.shown = Some((timing.present_id, timing.actual_present_time));
                }
            }
        }
        let id = self.last_id.checked_add(1).unwrap_or_else(|| {
            self.restart();
            1
        });
        self.last_id = id;
        let period = u64::try_from(hold.period.as_nanos()).unwrap_or(u64::MAX);
        let desired = self
            .shown
            .and_then(|(shown_id, at)| {
                let pictures = id.checked_sub(shown_id)?;
                (pictures <= TIMING_REACH).then(|| {
                    at.saturating_add(u64::from(pictures * hold.refreshes).saturating_mul(period))
                        .saturating_sub(period / 2)
                })
            })
            .unwrap_or(0);
        vk::PresentTimeGOOGLE::default()
            .present_id(id)
            .desired_present_time(desired)
    }
}

fn abs_diff(a: Instant, b: Instant) -> Duration {
    if a >= b {
        a - b
    } else {
        b - a
    }
}

/// The first refresh after `after`, on the grid of refreshes `period` apart
/// through `anchor`.
fn next_refresh(anchor: Instant, period: Duration, after: Instant) -> Option<Instant> {
    let period = period.as_nanos();
    if period == 0 {
        return None;
    }
    let nanos =
        |count: u128| Duration::from_nanos(u64::try_from(count * period).unwrap_or(u64::MAX));
    if after >= anchor {
        let steps = (after - anchor).as_nanos() / period + 1;
        anchor.checked_add(nanos(steps))
    } else {
        let steps = ((anchor - after).as_nanos() - 1) / period;
        anchor.checked_sub(nanos(steps))
    }
}

/// Sleeps for the bulk of the time to `deadline`, then spins the rest.
fn sleep_until(deadline: Instant) {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        if left > SPIN {
            std::thread::sleep(left - SPIN);
        } else {
            core::hint::spin_loop();
        }
    }
}
