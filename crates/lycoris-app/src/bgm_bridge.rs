//! Host admission for the engine-owned native BGM service.
//!
//! A held EE receives explicit 60 Hz IOP credits. The physical audio endpoint
//! does not determine this clock; every accepted credit remains in the engine
//! journal so cold replay can execute the same input without host time.

use crate::audio_lane::AudioSeek;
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
/// Short preparation scopes and transient Run barriers retain fractional time;
/// a real transport pause starts a fresh epoch without catch-up debt.
#[derive(Debug, Default)]
pub(crate) struct HeldClock {
    elapsed_nanos: u128,
    accepted: u64,
    source_credit: Option<(u64, u64)>,
}

impl HeldClock {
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
            }
        }
        self.source_credit = Some((attachment, credit));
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
}

/// The app driver observes the accepted engine boundary. It cannot thaw a
/// service barrier or derive native progress from a physical delivery receipt.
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
    /// False means a freeze, an in-flight lease, or a changed EE boundary won
    /// admission. It consumes no clock deadline and is not a source failure.
    fn held_credit(&self, ee_tick: u64) -> io::Result<bool>;
    /// Nonblocking physical bookkeeping. A delivery refusal is retained by the
    /// bridge, while the logical service remains eligible for its next credit.
    fn poll_delivery(&self);
}

#[derive(Default)]
struct DriverControl {
    held: bool,
    running: bool,
    publication_pending: bool,
    revision: u64,
    shutdown: bool,
    error: Option<io::Error>,
}

type SharedControl = Arc<(Mutex<DriverControl>, Condvar)>;

/// Preparation may admit fixed-EE work until Run returns. Closing this scope
/// joins any credit already admitted and fences driver iterations that sampled
/// the old scope before the ordinary Run publication became available.
pub(crate) struct BgmPreparationHold {
    control: SharedControl,
}

impl Drop for BgmPreparationHold {
    fn drop(&mut self) {
        set_held(&self.control, false);
    }
}

/// Runs only the independent native work owner while the EE is held. Normal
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

    /// Opening a scope changes admission eligibility; it grants no IOP credit.
    pub(crate) fn set_held(&self, held: bool) {
        set_held(&self.control, held);
    }

    pub(crate) fn set_running(&self, running: bool) {
        let (mutex, changed) = self.control.as_ref();
        let mut control = mutex.lock().unwrap_or_else(|error| error.into_inner());
        if control.running != running {
            control.running = running;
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
    if control.held != held {
        control.held = held;
        match control.revision.checked_add(1) {
            Some(revision) => control.revision = revision,
            None => {
                control.error = Some(io::Error::other("native BGM host scope serial exhausted"));
                control.shutdown = true;
            }
        }
        changed.notify_one();
    }
}

/// Return None when the sampled scope has closed or changed. The control lock
/// covers this finite, prepared-source job so closing a hold also joins a credit
/// already admitted; it never waits for provider preparation or PCM delivery.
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
        || !(control.held || (control.running && !control.publication_pending))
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
    let mut clock_running = false;
    let mut previous_running = false;
    let mut previous_revision = 0;
    let (mutex, changed) = shared.as_ref();
    loop {
        let (held, running, publication_pending, current_revision, shutdown) = {
            let control = mutex
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                control.held,
                control.running,
                control.publication_pending,
                control.revision,
                control.shutdown,
            )
        };
        if shutdown {
            break;
        }
        // Poll before logical work, without waiting for retention or endpoint
        // delivery. The bounded engine outbox retains unacknowledged batches.
        service.poll_delivery();
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(previous);
        previous = now;
        let mut can_admit = false;
        let result = (|| -> io::Result<()> {
            let status = service.status()?;
            let active = (running || held) && !status.clock_paused;
            if !active
                || !clock_running
                || running != previous_running
                || (!running && current_revision != previous_revision)
            {
                clock.reanchor();
            } else {
                clock.advance(elapsed);
            }
            clock_running = active;
            previous_running = running;
            previous_revision = current_revision;
            clock.observe_source(status.attachment, status.accepted_credit);
            can_admit = active && (held || !publication_pending) && !status.frozen;
            if can_admit
                && clock.due()
                && admit_held_credit(service, shared, current_revision, status.ee_tick)?
                    == Some(true)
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
            control.held = false;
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
        if control.revision == current_revision {
            drop(changed.wait_timeout(control, wait));
        }
    }
}

const DELIVERY_ADMISSION_TIMEOUT: Duration = Duration::from_millis(250);
const RECONSTRUCTION_ADMISSION_TIMEOUT: Duration = Duration::from_secs(10);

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

/// Retention can legitimately wait across a frozen source or paused endpoint.
/// Keep the elapsed active budget instead of resetting it on Resume. A poll
/// straddling a pause boundary counts no time because its eligible fraction is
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

/// Shared by the host driver and the simulation's ordinary publication fence.
/// This owns only delivery receipts; the port remains the native work authority.
pub(crate) struct BgmBridge {
    port: Arc<dyn BgmServicePort>,
    sender: Option<SessionPublicationSender>,
    audio: Option<AudioSeek>,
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
        audio: Option<AudioSeek>,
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

    pub(crate) fn set_running(&self, running: bool) {
        self.driver.set_running(running);
    }

    pub(crate) fn preparation_hold(&self, enabled: bool) -> BgmPreparationHold {
        self.driver.preparation_hold(enabled)
    }

    pub(crate) fn finish_publication(&self) {
        self.driver.finish_publication();
    }

    pub(crate) fn take_error(&self) -> Option<io::Error> {
        self.driver.take_error()
    }
}

impl BgmBridge {
    pub(crate) fn begin_reconstruction(&self) {
        let mut delivery = self
            .delivery
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        // A new canonical attachment replaces old physical retries. The engine
        // itself discards the old outbox while restoring the logical owner.
        *delivery = DeliveryState {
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

    pub(crate) fn detach_reconstruction(
        &self,
        attachment: u64,
        cut: BgmConsumerCut,
    ) -> io::Result<()> {
        let mut delivery = self
            .delivery
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        delivery.reconstructing = true;
        delivery.detached = Some("canonical BGM seek did not complete".into());
        if let Some(audio) = &self.audio {
            delivery.detach_completion = Some(audio.detach_bgm_delivery(attachment, cut)?);
        }
        Ok(())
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

    pub(crate) fn reconstruction_sink(
        self: &Arc<Self>,
    ) -> Arc<dyn Fn(&BgmCommittedBatch) -> io::Result<()> + Send + Sync> {
        let bridge = Arc::clone(self);
        Arc::new(move |batch| bridge.deliver_reconstruction(batch))
    }

    fn deliver_reconstruction(&self, batch: &BgmCommittedBatch) -> io::Result<()> {
        let Some(sender) = &self.sender else {
            return Ok(());
        };
        let receipt = sender
            .publish_bgm_service(batch)?
            .recv_timeout(RECONSTRUCTION_ADMISSION_TIMEOUT)
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("native BGM prefix admission did not finish: {error}"),
                )
            })??;
        if receipt.session_generation != batch.session_generation
            || receipt.service_serial != batch.service_serial
            || !matches!(
                receipt.disposition,
                BgmDeliveryDisposition::Accepted | BgmDeliveryDisposition::Duplicate
            )
        {
            return Err(io::Error::other(format!(
                "native BGM prefix service {} was not retained: {:?}",
                batch.service_serial, receipt.disposition,
            )));
        }
        Ok(())
    }

    /// Drain older held batches before the next ordinary batch is sent. This
    /// waits only for atomic retention and never for physical sample delivery.
    pub(crate) fn flush_prior(&self, normal_serial: u64) -> io::Result<()> {
        let started = Instant::now();
        let mut waited = DeliveryWait::new(started, false);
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
            let consumer_paused = self
                .audio
                .as_ref()
                .is_some_and(AudioSeek::bgm_delivery_paused);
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
                    // paused. Keep its prior receipt/attachment for Resume;
                    // the caller can still enqueue its bounded normal batch.
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "native BGM predecessor retention is paused; delivery remains attached",
                    ));
                }
                let mut delivery = self
                    .delivery
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                self.detach(&mut delivery, "native BGM predecessor retention timed out")?;
                drop(delivery);
                self.pump_delivery()?;
                // Keep the asynchronous detach receipt for reconciliation.
                // The caller can report the physical fence refusal while
                // source credits and subsequent EE publications continue.
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "native BGM predecessor/detach retention did not finish within its bounded fence",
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
        eprintln!("native BGM physical delivery detached: {reason}; logical IOP work continues");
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
                        eprintln!("native BGM physical detach was not acknowledged: {result:?}");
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
                        eprintln!("native BGM physical delivery reattached after: {reason}");
                    }
                }
                result => {
                    delivery.rebind_completion = None;
                    delivery.rebind_after = Some(Instant::now() + REBIND_RETRY);
                    eprintln!("native BGM physical rebind was refused: {result:?}");
                }
            }
        }
        if delivery.reconstructing {
            return Ok(());
        }
        let status = self.port.status()?;
        if status.delivery_overrun.is_some()
            || self
                .audio
                .as_ref()
                .is_some_and(|audio| audio.bgm_delivery_overrun().is_some())
        {
            self.detach(
                &mut delivery,
                "bounded native BGM delivery capacity was exceeded",
            )?;
        }
        let receipt_paused = status.frozen
            || status.in_flight
            || status.staged_run
            || self
                .audio
                .as_ref()
                .is_some_and(AudioSeek::bgm_delivery_paused);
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
                        self.detach(
                            &mut delivery,
                            "native BGM consumer refused physical retention",
                        )?;
                    } else {
                        let pending = delivery.pending.take().unwrap();
                        self.ack(&pending.batch, disposition)?;
                    }
                }
                Err(TryRecvError::Empty) if !pending.wait.expired() => {
                    return Ok(());
                }
                result => self.detach(
                    &mut delivery,
                    &format!("native BGM retention receipt failed: {result:?}"),
                )?,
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
                    &format!("native BGM delivery lane refused admission: {error}"),
                )?,
            }
        }
        Ok(())
    }
}

impl HeldService for BgmBridge {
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
            clock_paused: status.frozen
                && !matches!(
                    status.barrier,
                    Some(BgmBarrierKind::Run | BgmBarrierKind::Checkpoint)
                ),
        })
    }

    fn held_credit(&self, ee_tick: u64) -> io::Result<bool> {
        self.port.held_credit(ee_tick).map(|cut| cut.is_some())
    }

    fn poll_delivery(&self) {
        if let Err(error) = self.pump_delivery() {
            eprintln!("native BGM delivery bookkeeping failed: {error}");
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
    driver_running: bool,
    driver_held: bool,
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
            .map(AudioSeek::retain_host_work)
            .transpose()?;
        native.set_held(false);
        let cut = native.bridge.port.cut()?;
        native.bridge.port.resume(cut)?;
        native.set_running(true);
        if let Some(audio) = &native.bridge.audio {
            audio.resume();
        }
        Ok(Self(Arc::new(Mutex::new(RetainedTitleSoundState {
            native: Some(native),
            host_work,
            selected_clock_word,
            paused: false,
            driver_running: true,
            driver_held: false,
            failure: None,
        }))))
    }

    pub(crate) fn port(&self) -> io::Result<Arc<dyn BgmServicePort>> {
        let state = self
            .0
            .lock()
            .map_err(|_| io::Error::other("retained sound lock poisoned"))?;
        Ok(Arc::clone(
            &state
                .native
                .as_ref()
                .ok_or_else(|| io::Error::other("retained sound has stopped"))?
                .bridge
                .port,
        ))
    }

    pub(crate) fn publish(
        &self,
        publication: &lycoris_engine::world::audio::AudioPublication,
        map: Option<u32>,
        prepared: Vec<lycoris_engine::bgm_source::BgmPreparedAdmission>,
        selected_clock_word: Option<u32>,
    ) -> io::Result<()> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| io::Error::other("retained sound lock poisoned"))?;
        if let Some(error) = &state.failure {
            return Err(io::Error::other(error.clone()));
        }
        if state.paused {
            return Err(io::Error::other(
                "retained title Sound Run submitted during transport pause",
            ));
        }
        if let Some(word) = selected_clock_word {
            state.selected_clock_word = word;
        }
        let result = (|| {
            let native = state
                .native
                .as_ref()
                .ok_or_else(|| io::Error::other("retained sound has stopped"))?;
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
                state.selected_clock_word,
            );
            drop(preparation);
            let committed = committed?;
            if let Some(sender) = &native.bridge.sender {
                if let Err(error) = native.bridge.flush_prior(committed.batch.service_serial) {
                    if error.kind() != io::ErrorKind::WouldBlock {
                        return Err(error);
                    }
                    // Match the ordinary worker: a paused predecessor keeps
                    // its receipt while this bounded normal batch is queued.
                    eprintln!("retained title native BGM predecessor fence: {error}");
                }
                sender.publish_with_map(&audio, map)?;
            }
            native.bridge.port.resume(committed.frozen.cut)?;
            native.finish_publication();
            Ok(())
        })();
        if let Err(error) = &result {
            if let Some(native) = &state.native {
                native.set_running(false);
                native.set_held(false);
            }
            state.failure = Some(error.to_string());
        }
        result
    }

    /// Continuous/Held clock eligibility is separate from the source barrier.
    /// In particular, thawing for one debug Step must not start a running clock.
    pub(crate) fn set_driver_activity(&self, running: bool, held: bool) -> io::Result<()> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| io::Error::other("retained sound lock poisoned"))?;
        state.driver_running = running;
        state.driver_held = held;
        if let Some(error) = &state.failure {
            // The first fault already stopped native admission. A paused
            // worker may keep applying its disabled eligibility each pass.
            return if running || held {
                Err(io::Error::other(error.clone()))
            } else {
                Ok(())
            };
        }
        let Some(native) = state.native.as_ref() else {
            return if running || held {
                Err(io::Error::other("retained sound has stopped"))
            } else {
                Ok(())
            };
        };
        if let Some(error) = native.take_error() {
            native.set_running(false);
            native.set_held(false);
            state.failure = Some(error.to_string());
            return Err(error);
        }
        native.set_running(running && !state.paused);
        native.set_held(held && !state.paused);
        Ok(())
    }

    pub(crate) fn set_paused(&self, paused: bool) -> io::Result<()> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| io::Error::other("retained sound lock poisoned"))?;
        if let Some(error) = &state.failure {
            return Err(io::Error::other(error.clone()));
        }
        if state.paused == paused {
            return Ok(());
        }
        let native = state
            .native
            .as_ref()
            .ok_or_else(|| io::Error::other("retained sound has stopped"))?;
        if paused {
            native.set_running(false);
            native.set_held(false);
            native.bridge.port.freeze(BgmBarrierKind::Hold)?;
        } else {
            let cut = native.bridge.port.cut()?;
            native.bridge.port.resume(cut)?;
            native.set_running(state.driver_running);
            native.set_held(state.driver_held);
        }
        state.paused = paused;
        Ok(())
    }

    /// Join the native producer before the physical lane is closed or stopped.
    pub(crate) fn stop(&self) -> io::Result<()> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| io::Error::other("retained sound lock poisoned"))?;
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
    fn a_refused_credit_is_not_consumed_and_a_new_boundary_has_no_debt() {
        let mut clock = HeldClock::default();
        clock.advance(Duration::from_millis(50));
        assert!(clock.due());
        assert_eq!(clock.until_next(), Duration::ZERO);
        // No accepted() call: a transient admission refusal retains this debt.
        assert!(clock.due());
        clock.accepted();
        assert!(clock.due());
        clock.reanchor();
        assert!(!clock.due());
        assert_eq!(clock.until_next(), Duration::from_nanos(16_666_667));
    }

    #[test]
    fn ordinary_credits_pay_continuous_deadlines_across_short_preparation_scopes() {
        let mut clock = HeldClock::default();
        let mut source_credit = 700;
        clock.observe_source(4, source_credit);
        for _ in 0..100 {
            // One ordinary Run plus a short preparation interval: each scope
            // is too short to earn a fresh whole 60 Hz deadline by itself.
            clock.advance(Duration::from_millis(20));
            source_credit += 1;
            clock.observe_source(4, source_credit);
            while clock.due() {
                clock.accepted();
                source_credit += 1;
            }
            // Reading back the held credit must not charge it twice.
            clock.observe_source(4, source_credit);
        }
        assert_eq!(source_credit, 820);
        assert_eq!(clock.accepted, 120);
        assert!(!clock.due());
    }

    #[test]
    fn transaction_delay_keeps_deadlines_but_pause_and_attachment_change_do_not() {
        let mut clock = HeldClock::default();
        clock.observe_source(4, 700);
        // A Run transaction temporarily forbids admission. Its committed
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
    fn running_iop_deadlines_wait_for_normal_publication_and_stop_with_transport() {
        let driver = test_driver();
        let service = RecordingService::default();
        driver.set_running(true);
        let preparation = driver.preparation_hold(true);
        drop(preparation);
        let revision = driver.control.0.lock().unwrap().revision;
        assert_eq!(
            admit_held_credit(&service, &driver.control, revision, 42).unwrap(),
            None
        );
        driver.finish_publication();
        assert_eq!(
            admit_held_credit(&service, &driver.control, revision, 42).unwrap(),
            Some(true)
        );
        driver.set_running(false);
        assert_eq!(
            admit_held_credit(&service, &driver.control, revision, 42).unwrap(),
            None
        );
        assert_eq!(*service.credits.lock().unwrap(), vec![42]);
    }

    #[test]
    fn completed_preparation_fences_a_sampled_credit_before_normal_publication() {
        let driver = test_driver();
        let service = RecordingService::default();
        let preparation = driver.preparation_hold(true);
        let preparation_revision = driver.control.0.lock().unwrap().revision;

        // The driver sampled an eligible preparation scope, then Run returned.
        // Its normal publication has not reached the audio lane yet.
        drop(preparation);
        assert_eq!(
            admit_held_credit(&service, &driver.control, preparation_revision, 42).unwrap(),
            None,
        );
        assert!(service.credits.lock().unwrap().is_empty());

        // After ordinary publication, a real transition paint hold may reopen.
        // The old iteration cannot borrow that new scope's eligibility.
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
    fn preparation_error_closes_the_scope_and_keeps_accepted_source_work() {
        let driver = test_driver();
        let service = RecordingService::default();
        let result = (|| -> io::Result<()> {
            let _preparation = driver.preparation_hold(true);
            let revision = driver.control.0.lock().unwrap().revision;
            assert_eq!(
                admit_held_credit(&service, &driver.control, revision, 42)?,
                Some(true),
            );
            Err(io::Error::other("provider preparation failed"))
        })();
        assert!(result.is_err());
        let control = driver.control.0.lock().unwrap();
        assert!(!control.held);
        let revision = control.revision;
        drop(control);
        assert_eq!(
            admit_held_credit(&service, &driver.control, revision, 42).unwrap(),
            None,
        );
        assert_eq!(*service.credits.lock().unwrap(), vec![42]);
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
            // The caller can publish only after the accepted job has joined.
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
    fn delivery_receipt_excludes_a_frozen_capture_pause() {
        let start = Instant::now();
        let mut wait = DeliveryWait::new(start, false);
        wait.observe(start + Duration::from_millis(100), false);
        wait.observe(start + Duration::from_millis(101), true);
        wait.observe(start + Duration::from_secs(60), true);
        assert!(!wait.expired());
        assert_eq!(wait.active_wait, Duration::from_millis(100));

        wait.observe(start + Duration::from_secs(61), false);
        wait.observe(
            start + Duration::from_secs(61) + Duration::from_millis(149),
            false,
        );
        assert!(!wait.expired());
        wait.observe(
            start + Duration::from_secs(61) + Duration::from_millis(150),
            false,
        );
        assert!(wait.expired());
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

    #[test]
    fn predecessor_fence_retains_a_paused_step_and_enforces_the_active_deadline() {
        assert_eq!(
            predecessor_deadline(Duration::from_millis(249), false, false),
            None,
        );
        let elapsed = Duration::from_millis(300);
        assert_eq!(
            predecessor_deadline(elapsed, false, true),
            Some(PredecessorDeadline::RetainPaused),
            "debug Step cannot detach a receipt which needs Resume to drain",
        );
        assert_eq!(
            predecessor_deadline(elapsed, true, false),
            Some(PredecessorDeadline::RetainPaused),
            "a frozen source cut owns its existing pending delivery",
        );
        assert_eq!(
            predecessor_deadline(elapsed, false, false),
            Some(PredecessorDeadline::Detach),
            "an active timeout still requires its original delivery disposition",
        );
    }
}

#[cfg(test)]
#[path = "../tests/unit/bgm_bridge/retained_title_sound.rs"]
mod retained_title_sound_tests;
