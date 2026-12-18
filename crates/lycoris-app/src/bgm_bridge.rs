//! Host-side clock and delivery for the engine's native BGM service.
//!
//! A held EE receives explicit 60 Hz IOP credits. The physical audio endpoint
//! does not determine this clock. A loaded state restores the owner at its
//! saved cut with no journal before it, and the consumer is re-primed there
//! (see `BgmBridge::begin_reconstruction`).

use crate::audio_lane::AudioControl;
use lycoris_audio::playback_service::{
    BgmConsumerCut, BgmDeliveryDisposition, BgmDeliveryReceipt, SessionPublicationSender,
};
use lycoris_engine::bgm_service::{
    BgmBarrierKind, BgmBatchAck, BgmBatchDisposition, BgmCommittedBatch, BgmDeliveryRebind,
    BgmServicePort,
};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::{
    io,
    sync::{Arc, Condvar, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant},
};

const IOP_HZ: u128 = 60;
const NANOS_PER_SECOND: u128 = 1_000_000_000;

/// Rational IOP deadlines during active playback. Ordinary BeforeRun credits
/// pay these same deadlines, so a held scope never grants a duplicate credit.
/// Short preparation holds and brief stops around a Run keep fractional time;
/// a real transport pause starts a fresh epoch without catch-up debt.
#[derive(Debug, Default)]
pub(crate) struct HeldClock {
    elapsed_nanos: u128,
    accepted: u64,
    source_credit: Option<(u64, u64)>,
    reserved: bool,
    previous: DriverActivity,
}

impl HeldClock {
    /// Account for source work first. The endpoint can defer a due credit
    /// while presentation is blocked, but can never create one.
    fn poll(
        &mut self,
        elapsed: Duration,
        poll: DriverPoll,
        status: HeldServiceStatus,
        buffered: impl FnOnce() -> bool,
    ) -> bool {
        let activity = if status.clock_paused {
            DriverActivity::Stopped
        } else {
            poll.activity
        };
        if poll.reset_clock
            || activity == DriverActivity::Stopped
            || self.previous == DriverActivity::Stopped
        {
            self.reanchor();
        } else {
            if activity.running() != self.previous.running() {
                self.hand_over();
            }
            self.advance(elapsed);
        }
        self.observe_source(status.attachment, status.accepted_credit);
        self.previous = activity;
        self.exclude_delivery_wait(poll.delivery_wait);
        if status.frozen || !activity.permits_credit(poll.publication_pending) {
            return false;
        }
        let explicit_hold = activity == DriverActivity::RunningHeld && !poll.publication_pending;
        // A reserved deadline is already due. Report no admission so the
        // worker polls normally instead of spinning on a zero deadline.
        !self.due()
            || !self.reserve_for_run(
                activity == DriverActivity::WaitingForPicture,
                activity.running() && !explicit_hold && buffered(),
            )
    }

    /// A full ordered picture queue can be waiting on *our own* buffered
    /// audio. A new held block then postpones the next picture by another
    /// tick. Reserve the due deadline for the next Run, even across the
    /// brief interval between freeing a slot and committing that Run.
    fn reserve_for_run(&mut self, pressure: bool, buffered: bool) -> bool {
        self.reserved = (pressure || self.reserved) && buffered && self.due();
        if self.reserved {
            // Keep one deadline available immediately if the reserve runs
            // low. Never replay the presentation wait as a burst of credits.
            self.hand_over();
        }
        self.reserved
    }

    pub(crate) fn advance(&mut self, elapsed: Duration) {
        self.elapsed_nanos = self.elapsed_nanos.saturating_add(elapsed.as_nanos());
    }

    pub(crate) fn due(&self) -> bool {
        self.elapsed_nanos.saturating_mul(IOP_HZ) / NANOS_PER_SECOND > u128::from(self.accepted)
    }

    pub(crate) fn accepted(&mut self) {
        self.accepted = self.accepted.saturating_add(1);
        if let Some((_, credit)) = &mut self.source_credit {
            *credit = credit.saturating_add(1);
        }
    }

    fn observe_source(&mut self, attachment: u64, credit: u64) {
        if let Some((previous_attachment, previous_credit)) = self.source_credit {
            if previous_attachment != attachment || credit < previous_credit {
                self.reanchor();
            } else {
                self.accepted = self.accepted.saturating_add(credit - previous_credit);
                if credit != previous_credit {
                    self.reserved = false;
                }
            }
        }
        self.source_credit = Some((attachment, credit));
    }

    /// Waiting for an older delivery after a Run has committed is not
    /// additional source work. Replaying that wait as new credits can keep
    /// the next Run blocked forever. Only remove unpaid time: short waits
    /// must never accumulate a surplus of paid credits that starves a hold.
    fn exclude_delivery_wait(&mut self, waited: Duration) {
        let paid = (u128::from(self.accepted) * NANOS_PER_SECOND).div_ceil(IOP_HZ);
        let unpaid = self.elapsed_nanos.saturating_sub(paid);
        self.elapsed_nanos -= unpaid.min(waited.as_nanos());
    }

    pub(crate) fn until_next(&self) -> Duration {
        let ordinal = u128::from(self.accepted).saturating_add(1);
        let deadline = ordinal.saturating_mul(NANOS_PER_SECOND).div_ceil(IOP_HZ);
        let nanos = deadline.saturating_sub(self.elapsed_nanos);
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }

    pub(crate) fn reanchor(&mut self) {
        *self = Self::default();
    }

    /// A running <-> held flip while the clock stays active (Pause into the
    /// Camp Config music hold, Play out of it). The IOP did not stop, so the
    /// elapsed part of the current period is kept rather than restarting a
    /// full period, which would starve the queued lead by up to 16.7 ms of music.
    /// At most the one credit already due is kept, so no catch-up burst.
    pub(crate) fn hand_over(&mut self) {
        let next = u128::from(self.accepted)
            .saturating_add(1)
            .saturating_mul(NANOS_PER_SECOND)
            .div_ceil(IOP_HZ);
        self.elapsed_nanos = self.elapsed_nanos.min(next);
    }
}

/// The engine state the app driver reads. The driver cannot thaw a frozen
/// service, and native progress never comes from what the audio device delivered.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeldServiceStatus {
    pub(crate) ee_tick: u64,
    pub(crate) attachment: u64,
    pub(crate) accepted_credit: u64,
    pub(crate) frozen: bool,
    pub(crate) clock_paused: bool,
}

pub(crate) trait HeldService: Send + Sync + 'static {
    fn status(&self) -> io::Result<HeldServiceStatus>;
    /// False means the service is frozen, a batch is still in flight, or the EE
    /// tick changed first. It consumes no clock deadline and is not a source failure.
    fn held_credit(&self, ee_tick: u64) -> io::Result<bool>;
    /// Nonblocking delivery bookkeeping. A refused delivery is kept by the
    /// bridge, and the service can still take its next credit.
    fn poll_delivery(&self);
    fn has_presentation_reserve(&self) -> bool {
        false
    }
}

/// Unlike preparation and menu holds, a full ordered mailbox may itself
/// be waiting for the logical audio clock to advance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DriverActivity {
    #[default]
    Stopped,
    Running,
    Held,
    RunningHeld,
    WaitingForPicture,
}

impl DriverActivity {
    pub(crate) fn new(running: bool, held: bool) -> Self {
        match (running, held) {
            (false, false) => Self::Stopped,
            (true, false) => Self::Running,
            (false, true) => Self::Held,
            (true, true) => Self::RunningHeld,
        }
    }

    fn running(self) -> bool {
        matches!(
            self,
            Self::Running | Self::RunningHeld | Self::WaitingForPicture
        )
    }

    fn permits_credit(self, publication_pending: bool) -> bool {
        match self {
            Self::Stopped => false,
            Self::Running | Self::WaitingForPicture => !publication_pending,
            Self::Held | Self::RunningHeld => true,
        }
    }
}

#[derive(Default)]
struct DriverControl {
    activity: DriverActivity,
    reset_clock: bool,
    publication_pending: bool,
    delivery_wait: Duration,
    revision: u64,
    shutdown: bool,
    error: Option<io::Error>,
}

type SharedControl = Arc<(Mutex<DriverControl>, Condvar)>;

#[derive(Clone, Copy, Default)]
struct DriverPoll {
    activity: DriverActivity,
    revision: u64,
    publication_pending: bool,
    delivery_wait: Duration,
    reset_clock: bool,
}

impl DriverControl {
    fn sample(&mut self) -> DriverPoll {
        DriverPoll {
            activity: self.activity,
            revision: self.revision,
            publication_pending: self.publication_pending,
            delivery_wait: std::mem::take(&mut self.delivery_wait),
            reset_clock: std::mem::take(&mut self.reset_clock),
        }
    }

    fn change_activity(&mut self, activity: DriverActivity) -> bool {
        if self.activity == activity {
            return false;
        }
        self.activity = activity;
        // The driver can be descheduled across both Pause and Play. Fence
        // sampled work and remember the stop even if it never polls inactive.
        if activity == DriverActivity::Stopped {
            self.reset_clock = true;
            self.delivery_wait = Duration::ZERO;
        }
        match self.revision.checked_add(1) {
            Some(revision) => self.revision = revision,
            None => {
                self.error = Some(io::Error::other("music control revision counter overflow"));
                self.shutdown = true;
            }
        }
        true
    }
}

/// Covers only a blocked predecessor receipt, never loading or a slow Run.
/// Drop before the ordinary publisher releases its publication fence.
struct PublicationWait<'a> {
    driver: &'a BgmHostDriver,
    _waiting: lycoris_audio::playback_service::PredecessorWait<'a>,
    started: Instant,
}

impl Drop for PublicationWait<'_> {
    fn drop(&mut self) {
        let mut control = self
            .driver
            .control
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        control.delivery_wait = control.delivery_wait.saturating_add(self.started.elapsed());
    }
}

/// While preparation holds the EE, the driver may grant IOP credits until Run
/// returns. Closing this hold waits for a credit already being granted, and
/// driver passes that read the old hold grant nothing more before the ordinary
/// Run publication is available.
pub(crate) struct BgmPreparationHold {
    control: SharedControl,
}

impl Drop for BgmPreparationHold {
    fn drop(&mut self) {
        set_held(&self.control, false);
    }
}

/// Advances only the native BGM service while the EE is held. Normal
/// BeforeRun credits, strict commit/rollback, and service thaw remain session
/// operations. This driver exists even when the physical audio lane is absent.
pub(crate) struct BgmHostDriver {
    control: SharedControl,
    thread: Option<JoinHandle<()>>,
}

impl BgmHostDriver {
    pub(crate) fn spawn(service: Arc<dyn HeldService>) -> io::Result<Self> {
        let control = Arc::new((Mutex::new(DriverControl::default()), Condvar::new()));
        let worker_control = Arc::clone(&control);
        let thread = std::thread::Builder::new()
            .name("native-bgm-host".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || run_driver(service.as_ref(), &worker_control))?;
        Ok(Self {
            control,
            thread: Some(thread),
        })
    }

    /// Opening a hold lets the driver grant credits; it grants no IOP credit itself.
    pub(crate) fn set_held(&self, held: bool) {
        set_held(&self.control, held);
    }

    fn set_activity(&self, activity: DriverActivity) {
        let (mutex, changed) = self.control.as_ref();
        let mut control = mutex.lock().unwrap_or_else(|error| error.into_inner());
        if control.change_activity(activity) {
            changed.notify_one();
        }
    }

    pub(crate) fn preparation_hold(&self, enabled: bool) -> BgmPreparationHold {
        self.control
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .publication_pending = true;
        self.set_held(enabled);
        BgmPreparationHold {
            control: Arc::clone(&self.control),
        }
    }

    pub(crate) fn finish_publication(&self) {
        let (mutex, changed) = self.control.as_ref();
        mutex
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .publication_pending = false;
        changed.notify_one();
    }

    pub(crate) fn take_error(&self) -> Option<io::Error> {
        self.control
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .error
            .take()
    }
}

impl Drop for BgmHostDriver {
    fn drop(&mut self) {
        let (mutex, changed) = self.control.as_ref();
        {
            let mut control = mutex
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            control.shutdown = true;
            changed.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn set_held(shared: &SharedControl, held: bool) {
    let (mutex, changed) = shared.as_ref();
    let mut control = mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let running = control.activity.running();
    if control.change_activity(DriverActivity::new(running, held)) {
        changed.notify_one();
    }
}

/// Return None when the sampled scope has closed or changed. The control lock
/// covers this finite, prepared-source job so closing a hold also waits for a
/// credit already being granted; it never waits for provider preparation or PCM delivery.
fn admit_held_credit(
    service: &dyn HeldService,
    shared: &SharedControl,
    revision: u64,
    ee_tick: u64,
) -> io::Result<Option<bool>> {
    let control = shared
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if control.shutdown
        || !control.activity.permits_credit(control.publication_pending)
        || control.revision != revision
    {
        return Ok(None);
    }
    let result = service.held_credit(ee_tick).map(Some);
    drop(control);
    result
}

fn run_driver(service: &dyn HeldService, shared: &SharedControl) {
    let mut clock = HeldClock::default();
    let mut previous = Instant::now();
    let (mutex, changed) = shared.as_ref();
    loop {
        let poll = {
            let mut control = mutex
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if control.shutdown {
                break;
            }
            control.sample()
        };
        // Poll before logical work, without waiting for retention or endpoint
        // delivery. The bounded engine outbox retains unacknowledged batches.
        service.poll_delivery();
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(previous);
        previous = now;
        let mut can_admit = false;
        let result = (|| -> io::Result<()> {
            let status = service.status()?;
            can_admit = clock.poll(elapsed, poll, status, || service.has_presentation_reserve());
            if can_admit
                && clock.due()
                && admit_held_credit(service, shared, poll.revision, status.ee_tick)? == Some(true)
            {
                clock.accepted();
            }
            Ok(())
        })();
        if let Err(error) = result {
            let mut control = mutex
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            control.error = Some(error);
            control.activity = DriverActivity::Stopped;
            control.shutdown = true;
            break;
        }
        let wait = if can_admit {
            clock.until_next().min(Duration::from_millis(4))
        } else {
            Duration::from_millis(4)
        };
        let control = mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if control.shutdown {
            break;
        }
        if control.revision == poll.revision {
            drop(changed.wait_timeout(control, wait));
        }
    }
}

const DELIVERY_ADMISSION_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PredecessorDeadline {
    RetainPaused,
    Detach,
}

fn predecessor_deadline(
    elapsed: Duration,
    source_frozen: bool,
    consumer_paused: bool,
) -> Option<PredecessorDeadline> {
    if elapsed < DELIVERY_ADMISSION_TIMEOUT {
        None
    } else if source_frozen || consumer_paused {
        Some(PredecessorDeadline::RetainPaused)
    } else {
        Some(PredecessorDeadline::Detach)
    }
}

/// A delivery may wait across a frozen source or paused endpoint.
/// Keep the elapsed active budget instead of resetting it on Resume. A poll
/// straddling a pause counts no time because its unpaused share is
/// unknown; the driver observes the next interval normally.
struct DeliveryWait {
    checked_at: Instant,
    active_wait: Duration,
    paused: bool,
}

impl DeliveryWait {
    fn new(now: Instant, paused: bool) -> Self {
        Self {
            checked_at: now,
            active_wait: Duration::ZERO,
            paused,
        }
    }

    fn observe(&mut self, now: Instant, paused: bool) {
        if !self.paused && !paused {
            self.active_wait = self
                .active_wait
                .saturating_add(now.saturating_duration_since(self.checked_at));
        }
        self.checked_at = now;
        self.paused = paused;
    }

    fn expired(&self) -> bool {
        self.active_wait >= DELIVERY_ADMISSION_TIMEOUT
    }
}

struct PendingDelivery {
    batch: BgmCommittedBatch,
    completion: Receiver<io::Result<BgmDeliveryReceipt>>,
    wait: DeliveryWait,
}

#[derive(Default)]
struct DeliveryState {
    /// The title driver owns the port even after the visual session ends.
    retained_title: bool,
    pending: Option<PendingDelivery>,
    detached: Option<String>,
    detach_completion: Option<Receiver<io::Result<()>>>,
    /// The consumer's answer to a newer delivery epoch; until it arrives the
    /// new epoch's batches stay in the engine outbox.
    rebind_completion: Option<Receiver<io::Result<()>>>,
    /// A refused rebind is retried after this instant.
    rebind_after: Option<Instant>,
    reconstructing: bool,
}

/// Back-off after the consumer refused a rebind (for example a stopped worker).
const REBIND_RETRY: Duration = Duration::from_secs(1);

/// Shared by the host driver and the simulation's ordinary publication step.
/// This tracks only delivery replies; the service port does the native work.
pub(crate) struct BgmBridge {
    port: Arc<dyn BgmServicePort>,
    sender: Option<SessionPublicationSender>,
    audio: Option<AudioControl>,
    delivery: Mutex<DeliveryState>,
}

pub(crate) struct NativeBgm {
    pub(crate) bridge: Arc<BgmBridge>,
    driver: BgmHostDriver,
}

impl NativeBgm {
    pub(crate) fn attach(
        port: Arc<dyn BgmServicePort>,
        sender: Option<SessionPublicationSender>,
        audio: Option<AudioControl>,
    ) -> io::Result<Self> {
        let bridge = Arc::new(BgmBridge {
            port,
            sender,
            audio,
            delivery: Mutex::new(DeliveryState::default()),
        });
        let service: Arc<dyn HeldService> = bridge.clone();
        let driver = BgmHostDriver::spawn(service)?;
        Ok(Self { bridge, driver })
    }

    pub(crate) fn set_held(&self, held: bool) {
        self.driver.set_held(held);
    }

    pub(crate) fn set_activity(&self, activity: DriverActivity) {
        self.driver.set_activity(activity);
    }

    pub(crate) fn preparation_hold(&self, enabled: bool) -> BgmPreparationHold {
        self.driver.preparation_hold(enabled)
    }

    pub(crate) fn finish_publication(&self) {
        self.driver.finish_publication();
    }

    pub(crate) fn flush_prior(&self, normal_serial: u64) -> io::Result<()> {
        self.bridge.flush_prior(normal_serial, &self.driver)
    }

    pub(crate) fn take_error(&self) -> Option<io::Error> {
        self.driver.take_error()
    }
}

impl BgmBridge {
    /// Hold physical delivery while the consumer is moved to a loaded state's
    /// restored cut.
    /// [`Self::finish_reconstruction`] releases it once the consumer is there.
    pub(crate) fn begin_reconstruction(&self) {
        let mut delivery = self
            .delivery
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        // A new canonical attachment replaces old physical retries. The engine
        // itself discards the old outbox while restoring the logical owner.
        *delivery = DeliveryState {
            retained_title: delivery.retained_title,
            reconstructing: true,
            ..Default::default()
        };
    }

    pub(crate) fn finish_reconstruction(&self) {
        self.delivery
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .reconstructing = false;
    }

    pub(crate) fn is_reconstructing(&self) -> bool {
        self.delivery
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .reconstructing
    }

    /// The contract's explicit rebind after a physical delivery overrun. Once
    /// the detach is acknowledged, `epoch` moves the engine's music owner to
    /// its next delivery epoch (`PlaybackSession::rebind_bgm_delivery`) and the
    /// consumer resumes at that cut. The delivery lock is held across the
    /// switch, so no batch of the new epoch can be discarded as detached.
    /// Returns whether a rebind was sent.
    pub(crate) fn rebind_with(
        &self,
        epoch: impl FnOnce() -> io::Result<Option<(u64, BgmDeliveryRebind)>>,
    ) -> io::Result<bool> {
        let mut delivery = self
            .delivery
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        self.rebind_locked(&mut delivery, epoch)
    }

    fn rebind_locked(
        &self,
        delivery: &mut DeliveryState,
        epoch: impl FnOnce() -> io::Result<Option<(u64, BgmDeliveryRebind)>>,
    ) -> io::Result<bool> {
        let (Some(audio), Some(_)) = (&self.audio, &self.sender) else {
            return Ok(false);
        };
        if delivery.detached.is_none()
            || delivery.detach_completion.is_some()
            || delivery.rebind_completion.is_some()
            || delivery.reconstructing
            || delivery
                .rebind_after
                .is_some_and(|after| Instant::now() < after)
        {
            return Ok(false);
        }
        let Some((attachment, cut)) = epoch()? else {
            return Ok(false);
        };
        delivery.pending = None;
        delivery.rebind_completion = Some(audio.rebind_bgm_delivery(attachment, cut)?);
        Ok(true)
    }

    pub(crate) fn consumer_cut(&self) -> io::Result<BgmConsumerCut> {
        let status = self.port.status()?;
        Ok(BgmConsumerCut {
            ee_tick: status.cut.ee_tick,
            service_serial: status.cut.service_serial,
            span_serial: status.last_output_span_serial,
        })
    }

    /// Drain older held batches before the next ordinary batch is sent. This
    /// waits only for atomic retention and never for physical sample delivery.
    fn flush_prior(&self, normal_serial: u64, driver: &BgmHostDriver) -> io::Result<()> {
        let started = Instant::now();
        let mut waited = DeliveryWait::new(started, false);
        let mut blocked = None;
        loop {
            self.pump_delivery()?;
            let status = self.port.status()?;
            let delivery = self
                .delivery
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let pending_before = delivery
                .pending
                .as_ref()
                .is_some_and(|pending| pending.batch.service_serial < normal_serial);
            let queued_before = status
                .first_queued_service_serial
                .is_some_and(|serial| serial < normal_serial);
            let detaching = delivery.detach_completion.is_some();
            if !pending_before && !queued_before && !detaching {
                return Ok(());
            }
            drop(delivery);
            if (pending_before || queued_before)
                && let Some(audio) = &self.audio
            {
                blocked.get_or_insert_with(|| PublicationWait {
                    driver,
                    _waiting: audio.waiting_for_predecessor(),
                    started: Instant::now(),
                });
            }
            let consumer_paused = self
                .audio
                .as_ref()
                .is_some_and(AudioControl::bgm_delivery_paused);
            let paused = status.frozen || consumer_paused;
            waited.observe(Instant::now(), paused);
            if let Some(deadline) = predecessor_deadline(
                if paused {
                    started.elapsed()
                } else {
                    waited.active_wait
                },
                status.frozen,
                consumer_paused,
            ) {
                if deadline == PredecessorDeadline::RetainPaused {
                    // A debug Step may publish while the physical consumer is
                    // paused. Keep its prior reply/attachment for Resume;
                    // the caller can still enqueue its bounded normal batch.
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "earlier music held: audio paused",
                    ));
                }
                let mut delivery = self
                    .delivery
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                self.detach(&mut delivery, "earlier music delivery timed out")?;
                drop(delivery);
                self.pump_delivery()?;
                // Keep the asynchronous detach reply for reconciliation.
                // The caller can report the refused delivery while
                // source credits and subsequent EE publications continue.
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "music delivery did not catch up",
                ));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn detach(&self, delivery: &mut DeliveryState, reason: &str) -> io::Result<()> {
        if delivery.detached.is_some() {
            return Ok(());
        }
        delivery.detached = Some(reason.to_owned());
        let pending = delivery.pending.take();
        let attachment = self.port.status()?.session_generation;
        if let Some(audio) = &self.audio {
            delivery.detach_completion = audio
                .detach_bgm_delivery(attachment, self.consumer_cut()?)
                .ok();
        }
        if let Some(pending) = pending {
            self.ack(&pending.batch, BgmBatchDisposition::DeliveryOverrun)?;
        }
        eprintln!("music output detached: {reason}");
        Ok(())
    }

    fn ack(&self, batch: &BgmCommittedBatch, disposition: BgmBatchDisposition) -> io::Result<()> {
        self.port.ack_batch(BgmBatchAck {
            session_generation: batch.session_generation,
            service_serial: batch.service_serial,
            disposition,
        })
    }

    fn pump_delivery(&self) -> io::Result<()> {
        let mut delivery = self
            .delivery
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(completion) = &delivery.detach_completion {
            match completion.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    if !matches!(result, Ok(Ok(()))) {
                        eprintln!("music detach unconfirmed: {result:?}");
                    }
                    delivery.detach_completion = None;
                }
            }
        }
        if let Some(completion) = &delivery.rebind_completion {
            match completion.try_recv() {
                // The new epoch's batches wait in the engine outbox.
                Err(TryRecvError::Empty) => return Ok(()),
                Ok(Ok(())) => {
                    delivery.rebind_completion = None;
                    delivery.rebind_after = None;
                    if let Some(reason) = delivery.detached.take() {
                        eprintln!("music output reattached after: {reason}");
                    }
                }
                result => {
                    delivery.rebind_completion = None;
                    delivery.rebind_after = Some(Instant::now() + REBIND_RETRY);
                    eprintln!("music reattach refused: {result:?}");
                }
            }
        }
        if delivery.reconstructing {
            return Ok(());
        }
        // The simulation worker only rebinds its own session. A retained
        // title/menu may have no simulation worker, or no more Runs at all.
        // Poll on the driver and let the port defer across a frozen Run.
        if delivery.retained_title
            && delivery.detached.is_some()
            && self.rebind_locked(&mut delivery, || {
                let attachment = self
                    .port
                    .status()?
                    .session_generation
                    .checked_add(1)
                    .ok_or_else(|| io::Error::other("title music connection counter overflow"))?;
                Ok(self
                    .port
                    .rebind_delivery(attachment)?
                    .map(|cut| (attachment, cut)))
            })?
        {
            return Ok(());
        }
        let status = self.port.status()?;
        let consumer = self
            .audio
            .as_ref()
            .and_then(AudioControl::bgm_delivery_overrun);
        if delivery.detached.is_none() && (status.delivery_overrun.is_some() || consumer.is_some())
        {
            let reason = format!(
                "music delivery overrun: engine={:?} consumer={consumer:?} queued_batches={} queued_spans={} queued_pcm_bytes={}",
                status.delivery_overrun,
                status.queued_batches,
                status.queued_spans,
                status.queued_pcm_bytes,
            );
            self.detach(&mut delivery, &reason)?;
        }
        let receipt_paused = status.frozen
            || status.in_flight
            || status.staged_run
            || self
                .audio
                .as_ref()
                .is_some_and(AudioControl::bgm_delivery_paused);
        if let Some(pending) = &mut delivery.pending {
            pending.wait.observe(Instant::now(), receipt_paused);
            let result = pending.completion.try_recv();
            match result {
                Ok(Ok(receipt))
                    if receipt.session_generation == pending.batch.session_generation
                        && receipt.service_serial == pending.batch.service_serial =>
                {
                    let disposition = match receipt.disposition {
                        BgmDeliveryDisposition::Accepted => BgmBatchDisposition::Accepted,
                        BgmDeliveryDisposition::Duplicate => BgmBatchDisposition::Duplicate,
                        BgmDeliveryDisposition::Discarded => BgmBatchDisposition::Discarded,
                        BgmDeliveryDisposition::DeliveryOverrun => {
                            BgmBatchDisposition::DeliveryOverrun
                        }
                    };
                    if disposition == BgmBatchDisposition::DeliveryOverrun {
                        self.detach(&mut delivery, "audio output refused music")?;
                    } else {
                        let pending = delivery.pending.take().unwrap();
                        self.ack(&pending.batch, disposition)?;
                    }
                }
                Err(TryRecvError::Empty) if !pending.wait.expired() => {
                    return Ok(());
                }
                result => {
                    self.detach(&mut delivery, &format!("music receipt failed: {result:?}"))?
                }
            }
        }
        // The engine queue is bounded to eight batches, including empty ones.
        for _ in 0..8 {
            let Some(batch) = self.port.peek_batch()? else {
                break;
            };
            if delivery.detached.is_some() || self.sender.is_none() {
                self.ack(&batch, BgmBatchDisposition::Discarded)?;
                continue;
            }
            match self.sender.as_ref().unwrap().publish_bgm_service(&batch) {
                Ok(completion) => {
                    delivery.pending = Some(PendingDelivery {
                        batch,
                        completion,
                        wait: DeliveryWait::new(Instant::now(), receipt_paused),
                    });
                    break;
                }
                Err(error) => self.detach(
                    &mut delivery,
                    &format!("audio output refused music: {error}"),
                )?,
            }
        }
        Ok(())
    }
}

impl HeldService for BgmBridge {
    fn has_presentation_reserve(&self) -> bool {
        self.audio
            .as_ref()
            .is_some_and(AudioControl::has_presentation_reserve)
    }

    fn status(&self) -> io::Result<HeldServiceStatus> {
        let status = self.port.status()?;
        if let Some(failure) = status.failure {
            return Err(io::Error::new(io::ErrorKind::Unsupported, failure));
        }
        Ok(HeldServiceStatus {
            ee_tick: status.cut.ee_tick,
            attachment: status.session_generation,
            accepted_credit: status.cut.accepted_credit,
            frozen: status.frozen || status.in_flight || status.staged_run,
            clock_paused: self
                .audio
                .as_ref()
                .is_some_and(AudioControl::bgm_delivery_paused)
                || (status.frozen
                    && !matches!(
                        status.barrier,
                        Some(BgmBarrierKind::Run | BgmBarrierKind::Checkpoint)
                    )),
        })
    }

    fn held_credit(&self, ee_tick: u64) -> io::Result<bool> {
        self.port.held_credit(ee_tick).map(|cut| cut.is_some())
    }

    fn poll_delivery(&self) {
        if let Err(error) = self.pump_delivery() {
            eprintln!("music delivery failed: {error}");
        }
    }
}

/// The native sound owner outlives the visual title session and its load menu.
/// The original bridge retains its sender origin, delivery queue and host clock.
#[derive(Clone)]
pub(crate) struct RetainedTitleSound(Arc<Mutex<RetainedTitleSoundState>>);

struct RetainedTitleSoundState {
    // Declaration order also joins the source before releasing consumption
    // when the last shared owner is dropped without an explicit stop.
    native: Option<NativeBgm>,
    host_work: Option<lycoris_audio::playback_service::RetainedHostWork>,
    selected_clock_word: u32,
    paused: bool,
    activity: DriverActivity,
    failure: Option<String>,
}

impl std::fmt::Debug for RetainedTitleSound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetainedTitleSound").finish_non_exhaustive()
    }
}

impl RetainedTitleSound {
    pub(crate) fn new(native: NativeBgm, selected_clock_word: u32) -> io::Result<Self> {
        // The IOP keeps sounding before the menu's first Run and between its
        // Runs. Retain physical consumption before enabling that source clock.
        let host_work = native
            .bridge
            .audio
            .as_ref()
            .map(AudioControl::retain_host_work)
            .transpose()?;
        native.set_held(false);
        native
            .bridge
            .delivery
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retained_title = true;
        let cut = native.bridge.port.cut()?;
        native.bridge.port.resume(cut)?;
        native.set_activity(DriverActivity::Running);
        if let Some(audio) = &native.bridge.audio {
            audio.resume();
        }
        Ok(Self(Arc::new(Mutex::new(RetainedTitleSoundState {
            native: Some(native),
            host_work,
            selected_clock_word,
            paused: false,
            activity: DriverActivity::Running,
            failure: None,
        }))))
    }

    pub(crate) fn port(&self) -> io::Result<Arc<dyn BgmServicePort>> {
        let state = self
            .0
            .lock()
            .map_err(|_| io::Error::other("title sound lock poisoned"))?;
        Ok(Arc::clone(
            &state
                .native
                .as_ref()
                .ok_or_else(|| io::Error::other("title sound stopped"))?
                .bridge
                .port,
        ))
    }

    pub(crate) fn publish(
        &self,
        publication: &lycoris_engine::world::audio::AudioPublication,
        prepared: Vec<lycoris_engine::bgm_source::BgmPreparedAdmission>,
        sound_banks: Vec<lycoris_engine::native_sound::NativeSoundBankAdmission>,
        selected_clock_word: Option<u32>,
    ) -> io::Result<()> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| io::Error::other("title sound lock poisoned"))?;
        if let Some(error) = &state.failure {
            return Err(io::Error::other(error.clone()));
        }
        if state.paused {
            return Err(io::Error::other("title sound sent while paused"));
        }
        if let Some(word) = selected_clock_word {
            state.selected_clock_word = word;
        }
        let result = (|| {
            let native = state
                .native
                .as_ref()
                .ok_or_else(|| io::Error::other("title sound stopped"))?;
            if let Some(error) = native.take_error() {
                return Err(error);
            }
            // Pay the same clock's next deadline with the ordinary credit.
            // The driver can prepare held work, but cannot pass Publication.
            let preparation = native.preparation_hold(true);
            let mut audio = publication.clone();
            let committed = lycoris_engine::session::PlaybackSession::commit_retained_title_sound(
                native.bridge.port.as_ref(),
                &mut audio,
                prepared,
                sound_banks,
                state.selected_clock_word,
            );
            drop(preparation);
            let committed = committed?;
            if let Some(sender) = &native.bridge.sender {
                if let Err(error) = native.flush_prior(committed.batch.service_serial) {
                    if error.kind() != io::ErrorKind::WouldBlock {
                        return Err(error);
                    }
                    // Match the ordinary worker: a paused earlier batch keeps
                    // its reply while this bounded normal batch is queued.
                    eprintln!("title sound: {error}");
                }
                sender.publish_retained_title(&mut audio)?;
            }
            native.bridge.port.resume(committed.frozen.cut)?;
            native.finish_publication();
            Ok(())
        })();
        if let Err(error) = &result {
            if let Some(native) = &state.native {
                native.set_activity(DriverActivity::Stopped);
            }
            state.failure = Some(error.to_string());
        }
        result
    }

    /// Whether the Continuous/Held clock runs is separate from the source freeze.
    /// In particular, thawing for one debug Step must not start a running clock.
    pub(crate) fn set_driver_activity(&self, activity: DriverActivity) -> io::Result<()> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| io::Error::other("title sound lock poisoned"))?;
        state.activity = activity;
        if let Some(error) = &state.failure {
            // The first fault already stopped native credits. A paused
            // worker may keep switching the clock off each pass.
            return if activity != DriverActivity::Stopped {
                Err(io::Error::other(error.clone()))
            } else {
                Ok(())
            };
        }
        let Some(native) = state.native.as_ref() else {
            return if activity != DriverActivity::Stopped {
                Err(io::Error::other("title sound stopped"))
            } else {
                Ok(())
            };
        };
        if let Some(error) = native.take_error() {
            native.set_activity(DriverActivity::Stopped);
            state.failure = Some(error.to_string());
            return Err(error);
        }
        native.set_activity(if state.paused {
            DriverActivity::Stopped
        } else {
            activity
        });
        Ok(())
    }

    pub(crate) fn set_paused(&self, paused: bool) -> io::Result<()> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| io::Error::other("title sound lock poisoned"))?;
        if let Some(error) = &state.failure {
            return Err(io::Error::other(error.clone()));
        }
        if state.paused == paused {
            return Ok(());
        }
        let native = state
            .native
            .as_ref()
            .ok_or_else(|| io::Error::other("title sound stopped"))?;
        if paused {
            native.set_activity(DriverActivity::Stopped);
            native.bridge.port.freeze(BgmBarrierKind::Hold)?;
        } else {
            let cut = native.bridge.port.cut()?;
            native.bridge.port.resume(cut)?;
            native.set_activity(state.activity);
        }
        state.paused = paused;
        Ok(())
    }

    /// Join the native producer before the physical lane is closed or stopped.
    pub(crate) fn stop(&self) -> io::Result<()> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| io::Error::other("title sound lock poisoned"))?;
        drop(state.native.take());
        drop(state.host_work.take());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct RecordingService {
        credits: Mutex<Vec<u64>>,
    }

    impl HeldService for RecordingService {
        fn status(&self) -> io::Result<HeldServiceStatus> {
            Ok(HeldServiceStatus {
                ee_tick: 42,
                attachment: 1,
                accepted_credit: 0,
                frozen: false,
                clock_paused: false,
            })
        }

        fn held_credit(&self, ee_tick: u64) -> io::Result<bool> {
            self.credits.lock().unwrap().push(ee_tick);
            Ok(true)
        }

        fn poll_delivery(&self) {}
    }

    fn test_driver() -> BgmHostDriver {
        BgmHostDriver {
            control: Arc::new((Mutex::new(DriverControl::default()), Condvar::new())),
            thread: None,
        }
    }

    #[test]
    fn a_hold_has_no_immediate_credit_and_keeps_rational_deadlines() {
        let mut clock = HeldClock::default();
        assert!(!clock.due());
        assert_eq!(clock.until_next(), Duration::from_nanos(16_666_667));
        clock.advance(Duration::from_nanos(16_666_666));
        assert!(!clock.due());
        clock.advance(Duration::from_nanos(1));
        assert!(clock.due());
        clock.accepted();
        assert!(!clock.due());

        clock.advance(Duration::from_nanos(1_000_000_000 - 16_666_667));
        for _ in 1..60 {
            assert!(clock.due());
            clock.accepted();
        }
        assert!(!clock.due());
        assert_eq!(clock.until_next(), Duration::from_nanos(16_666_667));
    }

    #[test]
    fn a_running_to_held_hand_over_keeps_the_period_phase_without_a_burst() {
        let mut clock = HeldClock::default();
        // 10 ms into a period: a reanchor would wait a full 16.7 ms again.
        clock.advance(Duration::from_millis(10));
        clock.hand_over();
        assert_eq!(clock.until_next(), Duration::from_nanos(6_666_667));

        // A long gap before the flip still allows only the one due credit.
        let mut clock = HeldClock::default();
        clock.advance(Duration::from_millis(100));
        clock.hand_over();
        assert!(clock.due());
        clock.accepted();
        assert!(!clock.due(), "no catch-up burst across the hand-over");
    }

    #[test]
    fn transaction_delay_keeps_deadlines_but_pause_and_attachment_change_do_not() {
        let mut clock = HeldClock::default();
        clock.observe_source(4, 700);
        // A Run transaction temporarily forbids credits. Its committed
        // ordinary credit pays one deadline, not all of the elapsed time.
        clock.advance(Duration::from_millis(50));
        clock.observe_source(4, 701);
        assert!(clock.due());
        clock.accepted();
        assert!(clock.due());
        clock.accepted();
        assert!(!clock.due());

        clock.reanchor();
        clock.observe_source(4, 703);
        assert!(!clock.due(), "a real pause accrues no catch-up work");
        clock.advance(Duration::from_millis(10));
        clock.observe_source(5, 20);
        assert!(!clock.due(), "a restored attachment starts its own epoch");
        assert_eq!(clock.elapsed_nanos, 0);
        clock.advance(Duration::from_millis(20));
        clock.observe_source(5, 21);
        assert!(!clock.due(), "the new BeforeRun pays its own deadline");
    }

    #[test]
    fn predecessor_receipt_time_does_not_create_the_next_credit_burst() {
        let mut clock = HeldClock::default();
        clock.observe_source(3, 2459);
        // The mailbox held tick 2437 for three service deadlines.
        clock.advance(Duration::from_millis(50));
        for _ in 0..3 {
            assert!(clock.due());
            clock.accepted();
        }
        // Tick 2438 committed, then waited 73.4 ms for receipt 2462.
        // The driver polls during that wait but cannot issue a credit.
        clock.advance(Duration::from_micros(73_400));
        clock.observe_source(3, 2463);
        assert!(clock.due());
        clock.exclude_delivery_wait(Duration::from_micros(73_400));
        assert!(!clock.due());

        // Two seconds of normal Runs at 60 Hz. Short receipt waits cannot
        // build up credit surplus and starve the next genuine loading hold.
        for i in 1..=120 {
            clock.advance(Duration::from_nanos(16_666_667));
            clock.observe_source(3, 2463 + i);
            clock.exclude_delivery_wait(Duration::from_millis(1));
            assert!(!clock.due());
        }
        clock.advance(Duration::from_nanos(16_666_667));
        assert!(clock.due());
        clock.accepted();
        assert!(!clock.due());
    }

    #[test]
    fn delivery_wait_preserves_debt_from_the_run_itself() {
        let mut clock = HeldClock::default();
        clock.observe_source(4, 700);
        clock.advance(Duration::from_millis(50));
        clock.observe_source(4, 701);
        clock.advance(Duration::from_millis(87));
        clock.exclude_delivery_wait(Duration::from_millis(87));
        // Only the two deadlines from the 50 ms transaction remain.
        for _ in 0..2 {
            assert!(clock.due());
            clock.accepted();
        }
        assert!(!clock.due());
    }

    #[test]
    fn completed_preparation_fences_a_sampled_credit_before_normal_publication() {
        let driver = test_driver();
        let service = RecordingService::default();
        let preparation = driver.preparation_hold(true);
        let preparation_revision = driver.control.0.lock().unwrap().revision;

        // The driver read an open preparation hold, then Run returned.
        // Its normal publication has not reached the audio lane yet.
        drop(preparation);
        assert_eq!(
            admit_held_credit(&service, &driver.control, preparation_revision, 42).unwrap(),
            None,
        );
        assert!(service.credits.lock().unwrap().is_empty());

        // After ordinary publication, a real transition paint hold may reopen.
        // The old pass cannot grant a credit under that new hold.
        driver.set_held(true);
        let transition_revision = driver.control.0.lock().unwrap().revision;
        assert_ne!(preparation_revision, transition_revision);
        assert_eq!(
            admit_held_credit(&service, &driver.control, preparation_revision, 42).unwrap(),
            None,
        );
        assert_eq!(
            admit_held_credit(&service, &driver.control, transition_revision, 43).unwrap(),
            Some(true),
        );
        assert_eq!(*service.credits.lock().unwrap(), vec![43]);
    }

    #[test]
    fn closing_preparation_joins_an_admitted_credit_before_publication() {
        use std::sync::mpsc::{RecvTimeoutError, sync_channel};

        struct BlockedService {
            entered: std::sync::mpsc::SyncSender<()>,
            release: Mutex<Receiver<()>>,
            credits: Mutex<Vec<u64>>,
        }

        impl HeldService for BlockedService {
            fn status(&self) -> io::Result<HeldServiceStatus> {
                Ok(HeldServiceStatus {
                    ee_tick: 42,
                    attachment: 1,
                    accepted_credit: 0,
                    frozen: false,
                    clock_paused: false,
                })
            }

            fn held_credit(&self, ee_tick: u64) -> io::Result<bool> {
                self.entered.send(()).map_err(io::Error::other)?;
                self.release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2))
                    .map_err(io::Error::other)?;
                self.credits.lock().unwrap().push(ee_tick);
                Ok(true)
            }

            fn poll_delivery(&self) {}
        }

        let driver = test_driver();
        let preparation = driver.preparation_hold(true);
        let revision = driver.control.0.lock().unwrap().revision;
        let (entered, entered_rx) = sync_channel(1);
        let (release, release_rx) = sync_channel(1);
        let service = Arc::new(BlockedService {
            entered,
            release: Mutex::new(release_rx),
            credits: Mutex::new(Vec::new()),
        });
        let admitted_service = Arc::clone(&service);
        let admitted_control = Arc::clone(&driver.control);
        let admitted = std::thread::spawn(move || {
            admit_held_credit(admitted_service.as_ref(), &admitted_control, revision, 42)
        });
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let (closing, closing_rx) = sync_channel(1);
        let (published, published_rx) = sync_channel(1);
        let publication_service = Arc::clone(&service);
        let publication = std::thread::spawn(move || {
            closing.send(()).unwrap();
            drop(preparation);
            // The caller can publish only after the accepted job has finished.
            published
                .send(publication_service.credits.lock().unwrap().clone())
                .unwrap();
        });
        closing_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            published_rx.recv_timeout(Duration::ZERO),
            Err(RecvTimeoutError::Timeout),
        ));
        release.send(()).unwrap();
        assert_eq!(admitted.join().unwrap().unwrap(), Some(true));
        assert_eq!(
            published_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            vec![42],
        );
        publication.join().unwrap();
        assert_eq!(
            admit_held_credit(service.as_ref(), &driver.control, revision, 42).unwrap(),
            None,
        );
    }

    #[test]
    fn repeated_delivery_pauses_do_not_reset_the_active_timeout_budget() {
        let start = Instant::now();
        let mut wait = DeliveryWait::new(start, true);
        wait.observe(start + Duration::from_secs(10), true);
        wait.observe(start + Duration::from_secs(11), false);
        wait.observe(
            start + Duration::from_secs(11) + Duration::from_millis(200),
            false,
        );
        wait.observe(start + Duration::from_secs(12), true);
        wait.observe(start + Duration::from_secs(30), false);
        wait.observe(
            start + Duration::from_secs(30) + Duration::from_millis(49),
            false,
        );
        assert!(!wait.expired());
        wait.observe(
            start + Duration::from_secs(30) + Duration::from_millis(50),
            false,
        );
        assert!(wait.expired());
    }
}

#[cfg(test)]
#[path = "../tests/unit/bgm_bridge/retained_title_sound.rs"]
mod retained_title_sound_tests;

#[cfg(test)]
#[path = "../tests/unit/bgm_bridge/presentation_pressure.rs"]
mod presentation_pressure;
