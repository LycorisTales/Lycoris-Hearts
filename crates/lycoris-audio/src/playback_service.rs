//! The audio playback service: one worker between the session and the device.
//!
//! [`AudioPlaybackService`] owns an [`AudioTimeline`], a resampler and a [`DeviceSession`] on its
//! own thread. It takes the sound service's committed PCM and the per-tick requests tagged with
//! their tick and session generation, renders whole ticks ahead of the device by at most
//! [`ServiceConfig::lead_blocks`] (default [`DEFAULT_LEAD_BLOCKS`], 133.3 ms at 48 kHz), starts
//! the device after [`ServiceConfig::prime_blocks`], and publishes the [`AudioClockReading`]
//! pictures are selected against. Nothing runs in the device callback, which only drains PCM
//! from [`crate::transport`]; a block the queue refuses is kept and offered again. Late
//! events, producer stalls, device underruns and recovery gaps stay four separate counters
//! ([`ServiceDiagnostics`]). A batch from a generation the service has left is refused and
//! counted; a snapshot restore ([`ServiceControl::restore_snapshot`]) starts a new generation
//! and renders nothing before it. Without a sound service the lane is silent.
pub use crate::bgm_output::{
    BgmConsumerCut, BgmConsumerInspection, BgmDeliveryDisposition, BgmDeliveryOverrun,
    BgmDeliveryOverrunReason, BgmDeliveryReceipt,
};
use crate::bgm_output::{MAX_BGM_DELIVERY_PCM_BYTES, MAX_BGM_DELIVERY_SPANS};
#[path = "se_output_probe.rs"]
mod se_output_probe;
use crate::clock::{ClockError, RateRatio, tick_to_sample};
use crate::recovery::{DeviceGap, DeviceSession, LossCause, Resume, SessionState};
use crate::se_schedule::{AudioRequest, ENGINE_TICK_RATE, ScheduledRequest};
use crate::sequencer::{Diagnostic, PlaySe};
use crate::timeline::{AudioPositions, AudioTimeline, BlockReport, LaneBlocks, RECORDING_LANES};
use crate::transport::StereoFrame;
use crate::voice_schedule::{ScheduledVoice, VoiceProducerStamp, VoiceRequest};
use lycoris_engine::bgm_control::BgmControlSnapshot;
use lycoris_engine::bgm_service::{BgmCommittedBatch, BgmDispatch};
use lycoris_engine::world::audio::{
    AudioPublication as EngineAudioPublication, AudioRequestKind as EngineAudioRequestKind,
    InGameAudioPause,
};
use std::{
    collections::HashMap,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender, TryRecvError, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Blocks the service may run ahead of the device's consumed position.
pub const DEFAULT_LEAD_BLOCKS: usize = 8;
/// Blocks queued before the device is started. This is the service's steady
/// state lead, and therefore the constant offset between the simulation and
/// what a listener hears — the same offset the picture worker inherits by
/// selecting against this clock.
pub const DEFAULT_PRIME_BLOCKS: usize = 4;
/// Per-tick rows the final report carries.
pub const DEFAULT_TICK_RECORD_LIMIT: usize = 16_384;
/// Ticks a device-loss recovery may render silently before it is refused.
const MAX_RECOVERY_TICKS: u64 = 1_000_000;

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

/// One decoded audio request, on whichever schedule owns it.
///
/// Opcode decoding is not here: the operand layouts live with the caller that
/// reads them, so this module never becomes a second, divergent command table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioRequestKind {
    Se(AudioRequest),
    Voice(VoiceRequest),
}

/// One request with the interpreter's own ordering inside its tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TickAudioRequest {
    /// The tick that ran the command (`RequestOrigin::tick`).
    pub tick: u64,
    /// Submission order inside the tick. Never reordered.
    pub order: usize,
    pub kind: AudioRequestKind,
}

/// Everything one Run produced, plus the generation it belongs to.
///
/// Receiving a batch for tick `T` is also the statement that **no further
/// request for tick `T` will arrive**: the service will not render `T` before
/// its batch has been taken, which is what keeps a request from being late for
/// a reason of the service's own making.
#[derive(Debug, Clone, PartialEq)]
pub struct TickAudioRequests {
    pub tick: u64,
    /// The session generation this Run belongs to.
    pub generation: u64,
    /// The sync count for this Run.
    pub sync_count: f32,
    /// Scene hold and final SPU2 master for this particular Run.
    pub pause: InGameAudioPause,
    pub bgm_dispatch: BgmDispatch,
    pub requests: Vec<TickAudioRequest>,
    /// Mod sound clips this Run requested (feature `kh2-combo`).
    pub kh2_sounds: Vec<lycoris_engine::world::audio::Kh2Sound>,
    /// Motion owners' voice slots this Run.
    pub kh2_voices: Vec<lycoris_engine::world::audio::Kh2Voices>,
}

impl TickAudioRequests {
    /// An empty Run at the engine's own rate.
    pub fn empty(tick: u64, generation: u64) -> Self {
        Self {
            tick,
            generation,
            sync_count: 1.0,
            pause: InGameAudioPause::default(),
            bgm_dispatch: BgmDispatch::LegacyRequests,
            requests: Vec::new(),
            kh2_sounds: Vec::new(),
            kh2_voices: Vec::new(),
        }
    }
}

/// The source of per-tick service requests. The application translates engine commands and their
/// origin into this crate's audio requests.
pub trait AudioRequestSource: Send {
    /// The next Run's requests, or `None` when the producer has not published
    /// one yet. Must never block: the service polls it.
    fn next_tick(&mut self) -> Option<TickAudioRequests>;
    /// Independent fixed-EE BGM work. Taking it does not publish a Run.
    fn next_bgm_service(&mut self) -> Option<BgmServiceDelivery> {
        None
    }
    /// True once no further Run will ever arrive.
    fn finished(&self) -> bool {
        false
    }
}

#[derive(Debug, Default)]
struct BgmDeliveryBudget {
    batches: usize,
    spans: usize,
    bytes: usize,
}

#[derive(Debug)]
struct BgmDeliveryLease {
    budget: Arc<Mutex<BgmDeliveryBudget>>,
    spans: usize,
    bytes: usize,
}
impl Drop for BgmDeliveryLease {
    fn drop(&mut self) {
        let mut budget = self
            .budget
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        budget.batches -= 1;
        budget.spans -= self.spans;
        budget.bytes -= self.bytes;
    }
}

fn reserve_bgm_delivery(
    budget: &Arc<Mutex<BgmDeliveryBudget>>,
    batch: &BgmCommittedBatch,
) -> io::Result<BgmDeliveryLease> {
    if let Some(sound) = &batch.sound_output {
        sound.validate()?;
    }
    let spans = batch.output.len() + usize::from(batch.sound_output.is_some());
    let bytes = batch.pcm_bytes();
    let mut counted = budget
        .lock()
        .map_err(|_| io::Error::other("music delivery budget lock poisoned"))?;
    if counted.batches >= MAX_BGM_DELIVERY_SPANS
        || counted
            .spans
            .checked_add(spans)
            .is_none_or(|count| count > MAX_BGM_DELIVERY_SPANS)
        || counted
            .bytes
            .checked_add(bytes)
            .is_none_or(|count| count > MAX_BGM_DELIVERY_PCM_BYTES)
    {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "music delivery budget full",
        ));
    }
    counted.batches += 1;
    counted.spans += spans;
    counted.bytes += bytes;
    Ok(BgmDeliveryLease {
        budget: Arc::clone(budget),
        spans,
        bytes,
    })
}

/// A single fixed-EE delivery, acknowledged once the consumer has accepted it whole.
/// Dropping it releases the service lane's own bounded reservation.
#[derive(Debug)]
pub struct BgmServiceDelivery {
    batch: BgmCommittedBatch,
    complete: Sender<io::Result<BgmDeliveryReceipt>>,
    _lease: BgmDeliveryLease,
}

/// The sending half of [`channel_source`].
#[derive(Debug, Clone)]
pub struct AudioRequestSender {
    sender: Sender<TickAudioRequests>,
    closed: Arc<AtomicBool>,
}

impl AudioRequestSender {
    /// Publish one Run's requests. Fails once the service has stopped.
    pub fn send(&self, batch: TickAudioRequests) -> io::Result<()> {
        self.sender
            .send(batch)
            .map_err(|_| io::Error::other("the audio playback service is no longer receiving"))
    }
    /// Declare that no further Run will arrive.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }
}

/// The receiving half of [`channel_source`].
#[derive(Debug)]
pub struct ChannelRequestSource {
    receiver: Receiver<TickAudioRequests>,
    closed: Arc<AtomicBool>,
    drained: bool,
}

impl AudioRequestSource for ChannelRequestSource {
    fn next_tick(&mut self) -> Option<TickAudioRequests> {
        match self.receiver.try_recv() {
            Ok(batch) => Some(batch),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.drained = true;
                None
            }
        }
    }
    fn finished(&self) -> bool {
        self.drained || self.closed.load(Ordering::Acquire)
    }
}

/// An unbounded-in-name-only channel adapter: the producer is the simulation
/// worker, which publishes one batch per Run at the engine's own rate, so the
/// queue's occupancy is the service's own lead and nothing more.
pub fn channel_source() -> (AudioRequestSender, ChannelRequestSource) {
    let (sender, receiver) = mpsc::channel();
    let closed = Arc::new(AtomicBool::new(false));
    (
        AudioRequestSender {
            sender,
            closed: Arc::clone(&closed),
        },
        ChannelRequestSource {
            receiver,
            closed,
            drained: false,
        },
    )
}

/// A source that replays a recorded request stream at the engine's real rate.
///
/// Tick `N` is released at `ceil(N * denominator * 1e9 / numerator)` nanoseconds
/// after [`RecordedRequestSource::start`], which is `session::TickRate`'s own
/// deadline rule. Used by any test that wants a real-time producer without a
/// simulation.
#[derive(Debug)]
pub struct RecordedRequestSource {
    batches: Vec<TickAudioRequests>,
    next: usize,
    started: Option<Instant>,
    tick_rate_numerator: u32,
    tick_rate_denominator: u32,

    free_running: bool,
}

impl RecordedRequestSource {
    /// `batches` must be ordered by tick.
    pub fn new(
        batches: Vec<TickAudioRequests>,
        tick_rate_numerator: u32,
        tick_rate_denominator: u32,
    ) -> Self {
        Self {
            batches,
            next: 0,
            started: None,
            tick_rate_numerator: tick_rate_numerator.max(1),
            tick_rate_denominator: tick_rate_denominator.max(1),
            free_running: false,
        }
    }

    pub fn free_running(mut self) -> Self {
        self.free_running = true;
        self
    }

    /// Begin the real-time clock. Called by the service before its first poll.
    pub fn start(&mut self) {
        self.started = Some(Instant::now());
    }

    fn due_nanos(&self, tick: u64) -> u128 {
        u128::from(tick)
            .saturating_mul(u128::from(self.tick_rate_denominator))
            .saturating_mul(1_000_000_000)
            .div_ceil(u128::from(self.tick_rate_numerator))
    }
}

impl AudioRequestSource for RecordedRequestSource {
    fn next_tick(&mut self) -> Option<TickAudioRequests> {
        let batch = self.batches.get(self.next)?;
        if !self.free_running {
            let started = match self.started {
                Some(started) => started,
                None => {
                    let now = Instant::now();
                    self.started = Some(now);
                    now
                }
            };
            if started.elapsed().as_nanos() < self.due_nanos(batch.tick) {
                return None;
            }
        }
        self.next += 1;
        self.batches.get(self.next - 1).cloned()
    }
    fn finished(&self) -> bool {
        self.next >= self.batches.len()
    }
}

// ---------------------------------------------------------------------------
// The session adapter
// ---------------------------------------------------------------------------

#[must_use]
pub fn session_batch(publication: &EngineAudioPublication) -> TickAudioRequests {
    let mut requests = Vec::new();
    for record in &publication.requests {
        let Some(kind) = session_request(&record.kind) else {
            continue;
        };
        requests.push(TickAudioRequest {
            tick: record.tick,
            order: record.order,
            kind,
        });
    }
    TickAudioRequests {
        tick: publication.tick,
        generation: publication.generation,
        sync_count: publication.sync,
        pause: publication.pause,
        bgm_dispatch: publication.bgm_dispatch.clone(),
        requests,
        kh2_sounds: publication.state.kh2_sounds.clone(),
        kh2_voices: publication.state.kh2_voices.clone(),
    }
}

/// One engine record on the schedule that owns it, or `None` for the music
/// and residency records, which only the sound service acts on.
#[must_use]
pub fn session_request(kind: &EngineAudioRequestKind) -> Option<AudioRequestKind> {
    use EngineAudioRequestKind as Engine;
    Some(match *kind {
        Engine::SePlay {
            bank,
            id,
            packed,
            positional,
            spatial,
            params,
            ..
        } => AudioRequestKind::Se(AudioRequest::PlaySe(PlaySe {
            bank,
            id,
            packed,
            positional,
            spatial,
            params: se_params(params),
        })),
        Engine::SeSpatial(volume) => AudioRequestKind::Se(AudioRequest::Spatial(volume)),
        Engine::SeStack { pushed, fade } => {
            AudioRequestKind::Se(AudioRequest::Stack { pushed, fade })
        }
        Engine::SeStop { key, mask, fade } => {
            AudioRequestKind::Se(AudioRequest::StopSe { key, mask, fade })
        }
        Engine::Voice {
            base_word,
            page_voice,
            alias,
            key,
            params,
            spatial: _,
        } => AudioRequestKind::Voice(VoiceRequest {
            base: base_word,
            page_voice,
            alias,
            key,
            params: crate::sequencer::SeParams {
                p5: params.p5,
                p6: params.p6,
                p7: params.p7,
                p8: params.p8,
            },
        }),
        Engine::BgmSet { .. }
        | Engine::BgmPlay { .. }
        | Engine::BgmStop { .. }
        | Engine::BgmPause { .. }
        | Engine::BgmVolume { .. }
        | Engine::LoadBank { .. }
        | Engine::VoiceBase { .. }
        | Engine::Room { .. } => return None,
    })
}

fn se_params(params: lycoris_engine::world::audio::SeParams) -> crate::sequencer::SeParams {
    crate::sequencer::SeParams {
        p5: params.p5,
        p6: params.p6,
        p7: params.p7,
        p8: params.p8,
    }
}

/// An [`AudioRequestSource`] over a session's own publications.
///
/// The simulation and the service run on different threads, so the live path
/// is [`SessionRequestSender`] over [`channel_source`]: the session hands each
/// Run's publication straight over and the conversion happens on the producer
/// side, where the engine types already are. This type is the *recorded* form
/// — a captured publication stream replayed at the engine's own rate, which is
/// what a test and an offline report use.
#[derive(Debug)]
pub struct SessionRequestSource {
    inner: RecordedRequestSource,
}

impl SessionRequestSource {
    /// `publications` must be ordered by tick.
    #[must_use]
    pub fn new(
        publications: &[EngineAudioPublication],
        tick_rate_numerator: u32,
        tick_rate_denominator: u32,
    ) -> Self {
        Self {
            inner: RecordedRequestSource::new(
                publications.iter().map(session_batch).collect(),
                tick_rate_numerator,
                tick_rate_denominator,
            ),
        }
    }

    #[must_use]
    pub fn free_running(mut self) -> Self {
        self.inner = self.inner.free_running();
        self
    }
}

impl AudioRequestSource for SessionRequestSource {
    fn next_tick(&mut self) -> Option<TickAudioRequests> {
        self.inner.next_tick()
    }
    fn finished(&self) -> bool {
        self.inner.finished()
    }
}

/// The live half: a [`channel_source`] sender that takes engine publications.
#[derive(Debug, Clone)]
pub struct SessionRequestSender {
    sender: AudioRequestSender,
}

impl SessionRequestSender {
    #[must_use]
    pub fn new(sender: AudioRequestSender) -> Self {
        Self { sender }
    }
    /// Publish one Run. Fails once the service has stopped.
    pub fn send(&self, publication: &EngineAudioPublication) -> io::Result<()> {
        self.sender.send(session_batch(publication))
    }
    /// Declare that no further Run will arrive.
    pub fn close(&self) {
        self.sender.close();
    }
}

// ---------------------------------------------------------------------------
// The live publication adapter
// ---------------------------------------------------------------------------

/// A newest-released tick of `NO_TICK` means "no batch has been released yet".
const NO_TICK: u64 = u64::MAX;

/// What the publication adapter did, for a report.
///
/// Every field is a count of something the adapter itself decided; none is
/// derived from another and none of them is a service counter. The service's
/// own `stale_batches_refused` counts what reached *it*; these count what never
/// did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PublicationStats {
    /// Publications the session handed the sender.
    pub published: u64,
    pub requests_published: u64,
    /// Batches released to the service, in tick order.
    pub consumed: u64,
    pub requests_consumed: u64,
    /// Batches discarded because a snapshot restore invalidated their
    /// generation.
    pub flushed_stale: u64,
    pub requests_flushed: u64,
    /// Batches carrying a generation *newer* than the one the caller declared,
    /// which the adapter adopts and counts: the producer moved on without the
    /// transport saying so.
    pub generations_adopted: u64,
    /// Batches whose tick was at or before the newest released tick inside one
    /// generation. Released ticks never move back, so this is an out-of-order or
    /// repeated publication and it is dropped, not replayed.
    pub out_of_order: u64,
    /// The generation the adapter is releasing.
    pub generation: u64,
    /// The newest tick released, or [`NO_TICK`] when none has been.
    pub last_tick: u64,
    /// The producer has said no further Run will arrive.
    pub closed: bool,
}

/// Sound-manager state at a committed producer tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublishedBgmState {
    pub generation: u64,
    pub tick: u64,
    pub bank: i32,
    pub music: Option<u32>,
}
#[derive(Debug)]
struct PublishedBgmManager {
    generation: u64,
    tick: Option<u64>,
    native: Option<(u64, BgmControlSnapshot)>,
    native_attachment: Option<u64>,
}
impl PublishedBgmManager {
    fn new(generation: u64) -> Self {
        Self {
            generation,
            tick: None,
            native: None,
            native_attachment: None,
        }
    }
    fn apply(&mut self, batch: &TickAudioRequests) -> bool {
        if batch.generation < self.generation
            || (batch.generation == self.generation
                && self.tick.is_some_and(|tick| batch.tick <= tick))
        {
            return false;
        }
        if batch.generation != self.generation {
            *self = Self::new(batch.generation);
        }
        if let BgmDispatch::NativeCommitted(committed) = &batch.bgm_dispatch {
            if !self.apply_native(committed) {
                return false;
            }
            self.tick = Some(batch.tick);
            return true;
        }
        if self.native.is_some() {
            return false;
        }
        self.tick = Some(batch.tick);
        true
    }
    /// `None` until the sound service has committed a music state.
    fn snapshot(&self) -> Option<PublishedBgmState> {
        let (_, control) = self.native.as_ref()?;
        Some(PublishedBgmState {
            generation: self.generation,
            tick: self.tick?,
            bank: control.active_bank,
            music: usize::try_from(control.active_bank)
                .ok()
                .and_then(|bank| control.banks.get(bank))
                .map(|bank| bank.music)
                .filter(|music| *music != 0),
        })
    }

    fn apply_native(&mut self, batch: &BgmCommittedBatch) -> bool {
        if self
            .native_attachment
            .is_some_and(|attachment| batch.session_generation < attachment)
        {
            return false;
        }
        if self.native_attachment != Some(batch.session_generation) {
            self.native = None;
        }
        if self.native.as_ref().is_some_and(|(serial, control)| {
            batch.service_serial < *serial
                || (batch.service_serial == *serial && batch.control != *control)
        }) {
            return false;
        }
        self.native = Some((batch.service_serial, batch.control.clone()));
        self.native_attachment = Some(batch.session_generation);
        self.tick = Some(batch.ee_tick);
        true
    }
}

/// The shared state of one publication adapter.
#[derive(Debug)]
struct PublicationCell {
    bgm_manager: Mutex<PublishedBgmManager>,
    last_submitted_tick: AtomicU64,
    generation: AtomicU64,
    last_tick: AtomicU64,
    published: AtomicU64,
    requests_published: AtomicU64,
    consumed: AtomicU64,
    requests_consumed: AtomicU64,
    flushed_stale: AtomicU64,
    requests_flushed: AtomicU64,
    generations_adopted: AtomicU64,
    out_of_order: AtomicU64,
    closed: AtomicBool,
}

impl PublicationCell {
    fn new(generation: u64) -> Self {
        Self {
            generation: AtomicU64::new(generation),
            last_tick: AtomicU64::new(NO_TICK),
            last_submitted_tick: AtomicU64::new(NO_TICK),
            bgm_manager: Mutex::new(PublishedBgmManager::new(generation)),
            published: AtomicU64::new(0),
            requests_published: AtomicU64::new(0),
            consumed: AtomicU64::new(0),
            requests_consumed: AtomicU64::new(0),
            flushed_stale: AtomicU64::new(0),
            requests_flushed: AtomicU64::new(0),
            generations_adopted: AtomicU64::new(0),
            out_of_order: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        }
    }

    fn stats(&self) -> PublicationStats {
        let load = |value: &AtomicU64| value.load(Ordering::Relaxed);
        PublicationStats {
            published: load(&self.published),
            requests_published: load(&self.requests_published),
            consumed: load(&self.consumed),
            requests_consumed: load(&self.requests_consumed),
            flushed_stale: load(&self.flushed_stale),
            requests_flushed: load(&self.requests_flushed),
            generations_adopted: load(&self.generations_adopted),
            out_of_order: load(&self.out_of_order),
            generation: self.generation.load(Ordering::Acquire),
            last_tick: self.last_tick.load(Ordering::Acquire),
            closed: self.closed.load(Ordering::Acquire),
        }
    }
}

/// A cheap handle on one adapter: its counters, and the snapshot restore that
/// flushes it.
///
/// Held by the application beside the service, so the thread that restores a
/// snapshot is the thread that invalidates the queue.
#[derive(Clone, Debug)]
pub struct PublicationLink {
    cell: Arc<PublicationCell>,
}

impl PublicationLink {
    /// The sound service's music state at the last published tick,
    /// independent of queued PCM/device latency.
    pub fn published_bgm_state(&self) -> io::Result<Option<PublishedBgmState>> {
        self.cell
            .bgm_manager
            .lock()
            .map(|manager| manager.snapshot())
            .map_err(|_| io::Error::other("published music manager lock poisoned"))
    }
    /// The newest tick the producer submitted, independent of the consumer's queued-audio lag.
    pub fn last_submitted_tick(&self) -> Option<u64> {
        let tick = self.cell.last_submitted_tick.load(Ordering::Acquire);
        (tick != NO_TICK).then_some(tick)
    }
    #[must_use]
    pub fn stats(&self) -> PublicationStats {
        self.cell.stats()
    }

    /// The generation the adapter releases.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.cell.generation.load(Ordering::Acquire)
    }

    /// The generation the **next** snapshot restore must carry: strictly newer
    /// than the one in force. The session's own generation is not that token;
    /// the application's is, and it is this counter.
    #[must_use]
    pub fn next_generation(&self) -> u64 {
        self.generation().saturating_add(1)
    }

    /// Discard queued batches from older generations and forget the newest
    /// released and submitted ticks.
    fn begin_generation(&self, generation: u64) -> bool {
        if generation <= self.cell.generation.load(Ordering::Acquire) {
            return false;
        }
        self.cell.generation.store(generation, Ordering::Release);
        self.cell.last_tick.store(NO_TICK, Ordering::Release);
        self.cell
            .last_submitted_tick
            .store(NO_TICK, Ordering::Release);
        true
    }

    /// Declare a snapshot restore at `tick` (service coordinates): queued
    /// batches from older generations are discarded, and the newest submitted
    /// tick becomes `tick` itself — the restored session already ran it, and its next
    /// publication is `tick + 1`. The sound-manager mirror starts empty. The
    /// service must then be told with [`ServiceControl::restore_snapshot`]
    /// under the same generation.
    pub fn begin_snapshot_generation(&self, generation: u64, tick: u64) -> bool {
        if !self.begin_generation(generation) {
            return false;
        }
        *self
            .cell
            .bgm_manager
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = PublishedBgmManager::new(generation);
        self.cell.last_submitted_tick.store(tick, Ordering::Release);
        true
    }
}

/// Checked clock translation for a producer transition; request order and state survive.
fn translate_publication(
    publication: &EngineAudioPublication,
    origin: u64,
) -> io::Result<EngineAudioPublication> {
    let mut translated = publication.clone();
    translated.tick = translated
        .tick
        .checked_add(origin)
        .ok_or_else(|| io::Error::other("audio tick overflow"))?;
    for request in &mut translated.requests {
        request.tick = request
            .tick
            .checked_add(origin)
            .ok_or_else(|| io::Error::other("audio request tick overflow"))?;
    }
    if let BgmDispatch::NativeCommitted(batch) = &translated.bgm_dispatch {
        translated.bgm_dispatch = BgmDispatch::NativeCommitted(translate_bgm_batch_for_delivery(
            batch,
            origin,
            batch.session_generation,
        )?);
    }
    Ok(translated)
}

/// Map a new producer's EE coordinate into the kept audio timeline exactly
/// once. Logical source/slot/reset and service/output serials remain intact.
pub fn translate_bgm_batch_for_delivery(
    batch: &BgmCommittedBatch,
    origin: u64,
    attachment: u64,
) -> io::Result<BgmCommittedBatch> {
    let tick = |value: u64| {
        value
            .checked_add(origin)
            .ok_or_else(|| io::Error::other("music EE tick overflow"))
    };
    let mut translated = batch.clone();
    translated.session_generation = attachment;
    translated.ee_tick = tick(batch.ee_tick)?;
    let mut output = batch.output.to_vec();
    for span in &mut output {
        span.ee_tick = tick(span.ee_tick)?;
    }
    translated.output = output.into();
    if let Some(body) = &mut translated.sound_output {
        body.ee_tick = tick(body.ee_tick)?;
    }
    let mut effects = batch.effects.to_vec();
    for effect in &mut effects {
        effect.boundary.ee_tick = tick(effect.boundary.ee_tick)?;
    }
    translated.effects = effects.into();
    Ok(translated)
}

#[cfg(test)]
#[path = "../tests/unit/playback_service/clock_translation_tests.rs"]
mod clock_translation_tests;

/// The sending half of [`session_publication_channel`].
///
/// The conversion runs here, on the producer's thread, because that is where
/// the engine's own types already are — the service never sees an engine type.
#[derive(Clone, Debug)]
pub struct SessionPublicationSender {
    tick_origin: u64,
    sender: Sender<TickAudioRequests>,
    cell: Arc<PublicationCell>,
    bgm_sender: SyncSender<BgmServiceDelivery>,
    bgm_budget: Arc<Mutex<BgmDeliveryBudget>>,
}

impl SessionPublicationSender {
    pub fn translate_bgm_consumer_cut(
        &self,
        mut cut: BgmConsumerCut,
    ) -> io::Result<BgmConsumerCut> {
        cut.ee_tick = cut
            .ee_tick
            .checked_add(self.tick_origin)
            .ok_or_else(|| io::Error::other("music consumer tick overflow"))?;
        Ok(cut)
    }
    /// Continue a kept sound service from a new producer's local tick zero.
    /// This translates publications only; it does not seek or reset decoder state.
    pub fn with_tick_origin(mut self, origin: u64) -> Self {
        self.tick_origin = origin;
        self
    }

    /// Retained title Runs come from the sound port. Reconnecting that port
    /// changes only the native batch attachment, not the playback timeline.
    pub fn publish_retained_title(
        &self,
        publication: &mut EngineAudioPublication,
    ) -> io::Result<()> {
        publication.generation = self.cell.generation.load(Ordering::Acquire);
        for request in &mut publication.requests {
            request.generation = publication.generation;
        }
        self.publish(publication)
    }

    pub fn publish(&self, publication: &EngineAudioPublication) -> io::Result<()> {
        let translated;
        let publication = if self.tick_origin == 0 {
            publication
        } else {
            translated = translate_publication(publication, self.tick_origin)?;
            &translated
        };
        let mut batch = session_batch(publication);
        batch.generation = batch
            .generation
            .max(self.cell.generation.load(Ordering::Acquire));
        self.send_batch(batch)
    }

    /// Publish one kept fixed-EE BGM batch. Its acknowledgement only says the
    /// consumer accepted it; no ordinary Run or SE/voice request is replayed.
    pub fn publish_bgm_service(
        &self,
        batch: &BgmCommittedBatch,
    ) -> io::Result<Receiver<io::Result<BgmDeliveryReceipt>>> {
        let batch =
            translate_bgm_batch_for_delivery(batch, self.tick_origin, batch.session_generation)?;
        let lease = reserve_bgm_delivery(&self.bgm_budget, &batch)?;
        let (complete, receiver) = mpsc::channel();
        let observer = batch.clone();
        let delivery = BgmServiceDelivery {
            batch,
            complete,
            _lease: lease,
        };
        match self.bgm_sender.try_send(delivery) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "music delivery channel full",
                ));
            }
            Err(TrySendError::Disconnected(_)) => {
                return Err(io::Error::other("music delivery receiver closed"));
            }
        }
        self.cell
            .bgm_manager
            .lock()
            .map_err(|_| io::Error::other("published music manager lock poisoned"))?
            .apply_native(&observer);
        Ok(receiver)
    }

    /// Publish an already-converted batch. Used by tests and by a caller that
    /// composed one itself.
    pub fn send_batch(&self, batch: TickAudioRequests) -> io::Result<()> {
        self.cell.published.fetch_add(1, Ordering::Relaxed);
        self.cell
            .requests_published
            .fetch_add(batch.requests.len() as u64, Ordering::Relaxed);
        let tick = batch.tick;
        let mut manager = self
            .cell
            .bgm_manager
            .lock()
            .map_err(|_| io::Error::other("published music manager lock poisoned"))?;
        let observer_batch = batch.clone();
        self.sender
            .send(batch)
            .map_err(|_| io::Error::other("the audio playback service is no longer receiving"))?;
        let observed = manager.apply(&observer_batch);
        if observed
            || (matches!(observer_batch.bgm_dispatch, BgmDispatch::NativeCommitted(_))
                && observer_batch.generation >= manager.generation)
        {
            let previous = self.cell.last_submitted_tick.load(Ordering::Acquire);
            if previous == NO_TICK || tick > previous {
                self.cell.last_submitted_tick.store(tick, Ordering::Release);
            }
        }
        Ok(())
    }

    /// Declare that no further Run will arrive.
    pub fn close(&self) {
        self.cell.closed.store(true, Ordering::Release);
    }

    #[must_use]
    pub fn link(&self) -> PublicationLink {
        PublicationLink {
            cell: Arc::clone(&self.cell),
        }
    }
}

/// An [`AudioRequestSource`] over the session's published snapshot stream. It
/// never blocks: the service polls it.
///
/// * **Tick order.** A batch for tick *T* says no further request for *T*
///   will arrive, so a batch at or before the newest released tick inside one
///   generation is dropped and counted, never replayed.
/// * **Generations.** A snapshot restore starts a new generation
///   ([`PublicationLink::begin_snapshot_generation`]) and flushes what is
///   still queued for the old one. A batch carrying a *newer* generation is
///   adopted and counted, because refusing it would drop live audio.
#[derive(Debug)]
pub struct SessionPublicationSource {
    receiver: Receiver<TickAudioRequests>,
    bgm_receiver: Receiver<BgmServiceDelivery>,
    cell: Arc<PublicationCell>,
    drained: bool,
}

impl AudioRequestSource for SessionPublicationSource {
    fn next_bgm_service(&mut self) -> Option<BgmServiceDelivery> {
        self.bgm_receiver.try_recv().ok()
    }
    fn next_tick(&mut self) -> Option<TickAudioRequests> {
        loop {
            let batch = match self.receiver.try_recv() {
                Ok(batch) => batch,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.drained = true;
                    return None;
                }
            };
            let generation = self.cell.generation.load(Ordering::Acquire);
            if batch.generation < generation {
                self.cell.flushed_stale.fetch_add(1, Ordering::Relaxed);
                self.cell
                    .requests_flushed
                    .fetch_add(batch.requests.len() as u64, Ordering::Relaxed);
                continue;
            }
            if batch.generation > generation {
                self.cell
                    .generation
                    .store(batch.generation, Ordering::Release);
                self.cell.last_tick.store(NO_TICK, Ordering::Release);
                self.cell
                    .generations_adopted
                    .fetch_add(1, Ordering::Relaxed);
            }
            let last = self.cell.last_tick.load(Ordering::Acquire);
            if last != NO_TICK && batch.tick <= last {
                self.cell.out_of_order.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            self.cell.last_tick.store(batch.tick, Ordering::Release);
            self.cell.consumed.fetch_add(1, Ordering::Relaxed);
            self.cell
                .requests_consumed
                .fetch_add(batch.requests.len() as u64, Ordering::Relaxed);
            return Some(batch);
        }
    }

    fn finished(&self) -> bool {
        self.drained || self.cell.closed.load(Ordering::Acquire)
    }
}

/// The live adapter the application's playback pipeline publishes into.
///
/// `generation` is the session generation in force when the run starts, which
/// must be the one [`ServiceConfig::generation`] carries: the two halves of the
/// contract are the same token.
#[must_use]
pub fn session_publication_channel(
    generation: u64,
) -> (
    SessionPublicationSender,
    SessionPublicationSource,
    PublicationLink,
) {
    let (sender, receiver) = mpsc::channel();
    let (bgm_sender, bgm_receiver) = mpsc::sync_channel(MAX_BGM_DELIVERY_SPANS);
    let bgm_budget = Arc::new(Mutex::new(BgmDeliveryBudget::default()));
    let cell = Arc::new(PublicationCell::new(generation));
    (
        SessionPublicationSender {
            tick_origin: 0,
            sender,
            cell: Arc::clone(&cell),
            bgm_sender,
            bgm_budget,
        },
        SessionPublicationSource {
            receiver,
            bgm_receiver,
            cell: Arc::clone(&cell),
            drained: false,
        },
        PublicationLink { cell },
    )
}

// ---------------------------------------------------------------------------
// The sink
// ---------------------------------------------------------------------------

/// What one submission did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SinkSubmit {
    pub timeline_frames: usize,
    pub device_frames: usize,
    pub clipped: usize,
}

impl SinkSubmit {
    pub fn accepted(self) -> bool {
        self.timeline_frames != 0
    }
}

/// One re-prime, whatever caused it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SinkGap {
    pub generation_before: u64,
    pub generation_after: u64,
    /// Timeline sample the outgoing device is known to have consumed through.
    pub timeline_sample_left: u64,
    /// Timeline sample the new one was primed at.
    pub timeline_sample_resumed_at: u64,
    /// Device frames queued for the outgoing device that it never took.
    pub device_frames_discarded: u64,
    pub rate_before: u32,
    pub rate_after: u32,
    pub reopen_attempts: u32,
    pub outage_micros: u64,
}

impl From<DeviceGap> for SinkGap {
    fn from(gap: DeviceGap) -> Self {
        Self {
            generation_before: gap.generation_before,
            generation_after: gap.generation_after,
            timeline_sample_left: gap.timeline_sample_lost_from,
            timeline_sample_resumed_at: gap.timeline_sample_resumed_at,
            device_frames_discarded: gap.device_frames_discarded,
            rate_before: gap.rate_before,
            rate_after: gap.rate_after,
            reopen_attempts: gap.reopen_attempts,
            outage_micros: gap.outage_micros,
        }
    }
}

/// Counters summed over every device a sink has used.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SinkTotals {
    pub callbacks: u64,
    pub output_frames: u64,
    pub rendered_frames: u64,
    pub missing_frames: u64,
    pub discarded_frames: u64,
    pub underrun_chunks: u64,
    pub completion_silence_frames: u64,
    pub errors: u64,
}

/// Where finished blocks go.
///
/// [`DeviceSession`] is the shipping implementation; [`SimulatedSink`] is the
/// device-free one the tests and a headless run use. The trait exists so the
/// service can be exercised — including its underrun path — on a machine with
/// no audio endpoint, not so that a second real backend can be slipped in.
pub trait BlockSink: Send {
    /// Physical output listener control. Model sinks process listener settings
    /// before submission instead, so their submitted PCM remains inspectable.
    fn listener_control(&self) -> Option<crate::device::ListenerControl> {
        None
    }
    /// Bring the sink's own bookkeeping up to now.
    ///
    /// Called once per pass of the service's loop, before anything is read off
    /// it. A real device's counters advance in its callback and need nothing
    /// here; a modelled one has to be told that time has passed, and this is
    /// where it is told — not inside a getter that would then have to lie about
    /// taking `&self`.
    fn advance(&mut self) {}
    /// The generation a block must be rendered for.
    fn generation(&self) -> u64;
    /// Next timeline sample the sink expects.
    fn cursor(&self) -> u64;
    /// Timeline sample the device has taken out of the queue.
    fn consumed_timeline_sample(&self) -> u64;
    fn submit(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<SinkSubmit>;
    /// Recording lane `lane`'s block for the same tick, for the recording
    /// mode.
    ///
    /// It is a *follower*: it never applies backpressure, never advances the
    /// clock and never gates the worker. The main lane alone decides the tick,
    /// so a recording endpoint that cannot keep up costs that lane frames and
    /// the main lane nothing — which is the right trade, because the main lane
    /// is the mix the simulation is synchronised to and each recording lane is
    /// a parallel recording of the same tick. A sink with no endpoint for the
    /// lane keeps this default and discards the block, which is what every
    /// existing sink does.
    fn submit_secondary(
        &mut self,
        lane: usize,
        generation: u64,
        block: &[StereoFrame],
    ) -> io::Result<()> {
        let _ = (lane, generation, block);
        Ok(())
    }
    /// Whether this sink has an endpoint for recording lane `lane` at all, so
    /// the worker can skip rendering a mix nothing would consume.
    fn has_secondary(&self, lane: usize) -> bool {
        let _ = lane;
        false
    }
    fn start(&mut self) -> io::Result<()>;
    fn pause(&mut self) -> io::Result<()>;
    /// Publish ordered completion after the final PCM block. `false` means
    /// backpressure: keep the completion and retry on the next worker pass.
    fn finish(&mut self) -> io::Result<bool> {
        Ok(true)
    }
    /// Check, without waiting, whether the final sample has been played. The default is
    /// for sinks with no endpoint delay; a real device checks its own playback position.
    fn drained(&self) -> io::Result<bool> {
        Ok(self.consumed_timeline_sample() >= self.cursor())
    }
    /// A loss the device reported and that needs a new device.
    fn poll_loss(&mut self) -> Option<LossCause>;
    /// Recover from a loss, resuming where the wall clock reached.
    fn recover(&mut self, cause: LossCause) -> io::Result<SinkGap>;
    /// Move to another output device (`None` is the system default),
    /// resuming where the wall clock reached, as [`Self::recover`] does. A
    /// device that cannot be opened is an error and leaves the sink as it was.
    fn switch_device(&mut self, device: Option<std::sync::Arc<str>>) -> io::Result<SinkGap> {
        let _ = device;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this audio sink has no output device to change",
        ))
    }
    /// Re-prime at an explicit timeline sample, discarding what is queued for
    /// the outgoing generation and bumping the session generation.
    fn reprime_at(&mut self, timeline_sample: u64) -> io::Result<SinkGap>;
    /// Whether [`Self::rebase`] can renumber this sink's timeline.
    fn can_rebase(&self) -> bool {
        false
    }
    /// Renumber the timeline so the next submitted sample is `timeline_sample`,
    /// keeping everything queued and the generation unchanged: one stream
    /// handed to an owner that counts in other units, without a gap.
    fn rebase(&mut self, timeline_sample: u64) -> io::Result<()> {
        let _ = timeline_sample;
        Err(io::Error::other(
            "this audio sink cannot renumber its timeline",
        ))
    }
    fn totals(&self) -> SinkTotals;
    fn device_rate(&self) -> u32;
    /// The device's last predicted callback-to-playback delay, in microseconds.
    /// Zero when the backend produced none. A device-clock prediction: it
    /// measures the endpoint buffer's fill in time and nothing downstream.
    fn playback_delay_micros(&self) -> u64;
    /// Timeline position and the output delay measured for that position.
    fn playback_anchor(&self) -> (u64, u64) {
        (
            self.consumed_timeline_sample(),
            self.playback_delay_micros(),
        )
    }
    /// Device frames per callback, averaged. Bounds clock uncertainty and the
    /// reserve needed while the host has not committed its next tick.
    fn frames_per_callback(&self) -> u64 {
        let totals = self.totals();
        totals
            .output_frames
            .checked_div(totals.callbacks.max(1))
            .unwrap_or(0)
    }
    fn describe(&self) -> String;
    /// Drain whatever diagnostics the sink accumulated.
    fn take_reports(&mut self) -> Vec<Diagnostic> {
        Vec::new()
    }
}

impl BlockSink for DeviceSession {
    fn listener_control(&self) -> Option<crate::device::ListenerControl> {
        Some(DeviceSession::listener_control(self))
    }
    fn generation(&self) -> u64 {
        self.session_generation()
    }
    fn cursor(&self) -> u64 {
        DeviceSession::cursor(self)
    }
    fn consumed_timeline_sample(&self) -> u64 {
        DeviceSession::consumed_timeline_sample(self)
    }
    fn submit(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<SinkSubmit> {
        let report = DeviceSession::submit(self, generation, block)?;
        Ok(SinkSubmit {
            timeline_frames: report.timeline_frames,
            device_frames: report.device_frames,
            clipped: report.clipped,
        })
    }
    fn start(&mut self) -> io::Result<()> {
        DeviceSession::start(self)
    }
    fn pause(&mut self) -> io::Result<()> {
        DeviceSession::pause(self)
    }
    fn finish(&mut self) -> io::Result<bool> {
        match DeviceSession::finish(self) {
            Ok(()) => Ok(true),
            Err(crate::transport::Error::Full { .. }) => Ok(false),
            Err(error) => Err(io::Error::other(format!(
                "audio completion refused: {error:?}"
            ))),
        }
    }
    fn drained(&self) -> io::Result<bool> {
        match self.wait_for_drain(Duration::ZERO) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => Ok(false),
            Err(error) => Err(error),
        }
    }
    fn poll_loss(&mut self) -> Option<LossCause> {
        self.poll()
    }
    fn recover(&mut self, cause: LossCause) -> io::Result<SinkGap> {
        Ok(DeviceSession::recover(self, cause, Resume::RealTime)?.into())
    }
    fn switch_device(&mut self, device: Option<std::sync::Arc<str>>) -> io::Result<SinkGap> {
        Ok(DeviceSession::switch_device(self, device, Resume::RealTime)?.into())
    }
    fn reprime_at(&mut self, timeline_sample: u64) -> io::Result<SinkGap> {
        // A restore or owner switch is not a device loss: invalidate the queue's
        // generation in place instead of closing and reopening the stream,
        // which would cut what the endpoint already holds and add an outage.
        Ok(DeviceSession::reprime_in_place(self, timeline_sample)?.into())
    }
    fn can_rebase(&self) -> bool {
        true
    }
    fn rebase(&mut self, timeline_sample: u64) -> io::Result<()> {
        DeviceSession::rebase(self, timeline_sample)
    }
    fn totals(&self) -> SinkTotals {
        let totals = DeviceSession::totals(self);
        SinkTotals {
            callbacks: totals.callbacks,
            output_frames: totals.output_frames,
            rendered_frames: totals.rendered_frames,
            missing_frames: totals.missing_frames,
            discarded_frames: totals.discarded_frames,
            underrun_chunks: totals.underrun_chunks,
            completion_silence_frames: totals.completion_silence_frames,
            errors: totals.errors,
        }
    }
    fn device_rate(&self) -> u32 {
        DeviceSession::device_rate(self)
    }
    fn playback_delay_micros(&self) -> u64 {
        self.stats().map_or(0, |stats| {
            stats.playback_delay_micros.load(Ordering::Relaxed)
        })
    }
    fn playback_anchor(&self) -> (u64, u64) {
        self.callback_anchor()
    }
    fn describe(&self) -> String {
        format!(
            "{} at {} Hz {}{}",
            self.device_name().unwrap_or("no device"),
            DeviceSession::device_rate(self),
            self.device_layout(),
            match self.state() {
                SessionState::Running => "",
                SessionState::Failed => " (failed)",
            }
        )
    }
    fn take_reports(&mut self) -> Vec<Diagnostic> {
        DeviceSession::take_reports(self)
    }
}

/// A device-free sink that consumes at its rate off the wall clock.
///
/// It is a **model**, not a measurement: it reproduces the two behaviours the
/// service has to answer for — a bounded queue that refuses a block when it is
/// full, and a consumer that keeps asking for frames whether or not the
/// producer supplied them, so a stalled producer becomes a counted underrun
/// rather than a stretched timeline. Nothing it reports is a claim about any
/// real endpoint.
pub struct SimulatedSink {
    timeline_rate: u32,
    device_rate: u32,
    ratio: RateRatio,
    queue_device_frames: u64,
    generation: u64,
    origin: u64,
    cursor: u64,
    submitted_device_frames: u64,
    started: Option<Instant>,
    /// Device frames the consumer has asked for since the stream started.
    demanded: u64,
    consumed: u64,
    missing_frames: u64,
    finished: bool,
    completion_silence_frames: u64,
    underrun_chunks: u64,
    callbacks: u64,
    /// Device frames one modelled callback takes.
    callback_frames: u64,
    paused_at: Option<Instant>,
    /// Frames the sink refuses to accept, so a test can force backpressure.
    pub clamp_queue_to: Option<u64>,
    /// Wall-clock speed-up of the modelled consumer, for tests that must not
    /// take a real minute. It makes the model *faster*, never more real.
    consume_speed: u32,
}

impl SimulatedSink {
    pub fn try_new(
        timeline_rate: u32,
        device_rate: u32,
        queue_device_frames: u64,
    ) -> io::Result<Self> {
        let ratio = RateRatio::try_new(timeline_rate.max(1), device_rate.max(1))
            .map_err(|error| io::Error::other(error.to_string()))?;
        Ok(Self {
            timeline_rate: timeline_rate.max(1),
            device_rate: device_rate.max(1),
            ratio,
            queue_device_frames: queue_device_frames.max(1),
            generation: 1,
            origin: 0,
            cursor: 0,
            submitted_device_frames: 0,
            started: None,
            demanded: 0,
            consumed: 0,
            missing_frames: 0,
            finished: false,
            completion_silence_frames: 0,
            underrun_chunks: 0,
            callbacks: 0,
            callback_frames: (u64::from(device_rate.max(1)) / 100).max(1),
            paused_at: None,
            clamp_queue_to: None,
            consume_speed: 1,
        })
    }

    /// Run the modelled consumer `speed` times faster than real time.
    pub fn with_consume_speed(mut self, speed: u32) -> Self {
        self.consume_speed = speed.max(1);
        self
    }

    /// Advance the modelled consumer to now.
    fn drain(&mut self) {
        let Some(started) = self.started else {
            return;
        };
        if self.paused_at.is_some() {
            return;
        }
        let elapsed = started.elapsed();
        let wanted = elapsed
            .as_nanos()
            .saturating_mul(u128::from(self.device_rate))
            .saturating_mul(u128::from(self.consume_speed))
            / 1_000_000_000u128;
        let wanted = u64::try_from(wanted).unwrap_or(u64::MAX);
        // Whole modelled callbacks only, so an underrun is a chunk and not a
        // fractional frame the model invented.
        let callbacks = wanted / self.callback_frames;
        let wanted = callbacks * self.callback_frames;
        if wanted <= self.demanded {
            return;
        }
        let new_callbacks = callbacks.saturating_sub(self.callbacks);
        self.callbacks = callbacks;
        let asked = wanted - self.demanded;
        self.demanded = wanted;
        let available = self.submitted_device_frames.saturating_sub(self.consumed);
        let taken = asked.min(available);
        self.consumed += taken;
        let short = asked - taken;
        if self.finished {
            self.completion_silence_frames += short;
        } else if short != 0 {
            self.missing_frames += short;
            self.underrun_chunks += new_callbacks.max(1);
        }
    }

    fn queue_capacity(&self) -> u64 {
        self.clamp_queue_to
            .map_or(self.queue_device_frames, |limit| {
                limit.min(self.queue_device_frames)
            })
    }
}

impl BlockSink for SimulatedSink {
    fn advance(&mut self) {
        self.drain();
    }
    fn generation(&self) -> u64 {
        self.generation
    }
    fn cursor(&self) -> u64 {
        self.cursor
    }
    fn consumed_timeline_sample(&self) -> u64 {
        let source = self.ratio.source_at(self.consumed).unwrap_or(0);
        self.origin + source
    }
    fn can_rebase(&self) -> bool {
        true
    }
    fn rebase(&mut self, timeline_sample: u64) -> io::Result<()> {
        self.origin = (i128::from(self.origin) + i128::from(timeline_sample)
            - i128::from(self.cursor))
        .try_into()
        .map_err(|_| io::Error::other("timeline rebase would precede sample zero"))?;
        self.cursor = timeline_sample;
        Ok(())
    }
    fn submit(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<SinkSubmit> {
        if generation != self.generation {
            return Err(io::Error::other(format!(
                "audio block belongs to session generation {generation}, not {}",
                self.generation
            )));
        }
        if self.finished {
            return Err(io::Error::other("audio generation is already finished"));
        }
        self.drain();
        let device_frames = self
            .ratio
            .target_frames(block.len() as u64)
            .map_err(|error| io::Error::other(error.to_string()))?;
        let queued = self.submitted_device_frames.saturating_sub(self.consumed);
        if queued + device_frames > self.queue_capacity() {
            return Ok(SinkSubmit::default());
        }
        self.submitted_device_frames += device_frames;
        self.cursor += block.len() as u64;
        Ok(SinkSubmit {
            timeline_frames: block.len(),
            device_frames: usize::try_from(device_frames).unwrap_or(usize::MAX),
            clipped: 0,
        })
    }
    fn start(&mut self) -> io::Result<()> {
        match self.paused_at.take() {
            // Resuming shifts the modelled clock's origin by the pause, so a
            // pause is not silently charged to the consumer as an underrun.
            Some(paused) => {
                let held = paused.elapsed();
                self.started = self.started.map(|started| started + held);
            }
            None => {
                if self.started.is_none() {
                    self.started = Some(Instant::now());
                }
            }
        }
        Ok(())
    }
    fn pause(&mut self) -> io::Result<()> {
        self.drain();
        if self.started.is_some() && self.paused_at.is_none() {
            self.paused_at = Some(Instant::now());
        }
        Ok(())
    }
    fn finish(&mut self) -> io::Result<bool> {
        // Charge time before EOF to the old state: an underrun that already
        // happened must never become completion silence retroactively.
        self.drain();
        self.finished = true;
        Ok(true)
    }
    fn poll_loss(&mut self) -> Option<LossCause> {
        None
    }
    fn recover(&mut self, _cause: LossCause) -> io::Result<SinkGap> {
        let resume = crate::recovery::resume_position(
            self.consumed_timeline_sample(),
            0,
            self.timeline_rate,
            800,
        );
        self.reprime_at(resume)
    }
    fn reprime_at(&mut self, timeline_sample: u64) -> io::Result<SinkGap> {
        self.drain();
        let left = self.consumed_timeline_sample();
        let discarded = self.submitted_device_frames.saturating_sub(self.consumed);
        let before = self.generation;
        self.generation += 1;
        self.origin = timeline_sample;
        self.cursor = timeline_sample;
        self.submitted_device_frames = 0;
        self.consumed = 0;
        self.demanded = 0;
        self.callbacks = 0;
        self.finished = false;
        self.started = None;
        self.paused_at = None;
        Ok(SinkGap {
            generation_before: before,
            generation_after: self.generation,
            timeline_sample_left: left,
            timeline_sample_resumed_at: timeline_sample,
            device_frames_discarded: discarded,
            rate_before: self.device_rate,
            rate_after: self.device_rate,
            reopen_attempts: 1,
            outage_micros: 0,
        })
    }
    fn totals(&self) -> SinkTotals {
        SinkTotals {
            callbacks: self.callbacks,
            output_frames: self.demanded,
            rendered_frames: self.consumed,
            missing_frames: self.missing_frames,
            discarded_frames: 0,
            underrun_chunks: self.underrun_chunks,
            completion_silence_frames: self.completion_silence_frames,
            errors: 0,
        }
    }
    fn device_rate(&self) -> u32 {
        self.device_rate
    }
    fn playback_delay_micros(&self) -> u64 {
        // The model holds no endpoint buffer, so it predicts no delay and says
        // zero rather than inventing one.
        0
    }
    fn frames_per_callback(&self) -> u64 {
        self.callback_frames
    }
    fn describe(&self) -> String {
        format!(
            "simulated sink at {} Hz (a model of a bounded queue and a real-time consumer, \
             not a device)",
            self.device_rate
        )
    }
}

// ---------------------------------------------------------------------------
// The clock
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioClockReading {
    pub generation: u64,
    /// Timeline sample the device has taken from the queue.
    pub consumed_sample: u64,
    /// Timeline sample predicted audible now.
    pub playback_sample: u64,
    /// The engine tick `playback_sample` falls in.
    pub tick: u64,
    /// How far into that tick, in `0.0..1.0`.
    pub tick_fraction: f32,
    pub uncertainty_frames: u64,
    /// Timeline frames submitted but not yet consumed: the render lead.
    pub lead_frames: u64,
    /// The delay used, as the device predicted it.
    pub playback_delay_micros: u64,
    pub sample_rate: u32,
    /// False before the device starts, while paused, and after it stops.
    pub playing: bool,
}

/// A lock-free published [`AudioClockReading`].
///
/// The writer is the audio worker; readers are the picture worker and the GUI.
/// Publication is a sequence-lock over plain atomics — no `unsafe`, no lock a
/// reader can be blocked on, and a reader that races a write simply retries.
#[derive(Debug, Default)]
struct ClockCell {
    sequence: AtomicU64,
    generation: AtomicU64,
    consumed: AtomicU64,
    playback: AtomicU64,
    tick: AtomicU64,
    fraction_bits: AtomicU64,
    uncertainty: AtomicU64,
    lead: AtomicU64,
    delay: AtomicU64,
    sample_rate: AtomicU64,
    playing: AtomicBool,
    /// When the reading was published, in nanoseconds since [`clock_epoch`].
    published_nanos: AtomicU64,
    /// The furthest position [`AudioClockHandle::position_frames`] has handed
    /// out, tagged with its generation's low 16 bits above 48 bits of frames,
    /// so its extrapolation never goes backwards within a generation.
    handed_out: AtomicU64,
}

/// The process-wide origin of [`ClockCell::published_nanos`].
fn clock_epoch() -> std::time::Instant {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(std::time::Instant::now)
}

fn nanos_since_epoch() -> u64 {
    u64::try_from(clock_epoch().elapsed().as_nanos()).unwrap_or(u64::MAX)
}

impl ClockCell {
    fn publish(&self, reading: AudioClockReading) {
        let sequence = self.sequence.load(Ordering::Relaxed);
        self.sequence.store(sequence + 1, Ordering::Release);
        self.published_nanos
            .store(nanos_since_epoch(), Ordering::Relaxed);
        self.generation.store(reading.generation, Ordering::Relaxed);
        self.consumed
            .store(reading.consumed_sample, Ordering::Relaxed);
        self.playback
            .store(reading.playback_sample, Ordering::Relaxed);
        self.tick.store(reading.tick, Ordering::Relaxed);
        self.fraction_bits.store(
            u64::from(reading.tick_fraction.to_bits()),
            Ordering::Relaxed,
        );
        self.uncertainty
            .store(reading.uncertainty_frames, Ordering::Relaxed);
        self.lead.store(reading.lead_frames, Ordering::Relaxed);
        self.delay
            .store(reading.playback_delay_micros, Ordering::Relaxed);
        self.sample_rate
            .store(u64::from(reading.sample_rate), Ordering::Relaxed);
        self.playing.store(reading.playing, Ordering::Relaxed);
        self.sequence.store(sequence + 2, Ordering::Release);
    }

    /// The sole writer retires its last accepted clock on every error exit.
    /// Keep the position and generation intact; a stopped device cannot remain
    /// the picture selector's master clock.
    fn stop(&self) {
        let mut reading = self.read();
        reading.playing = false;
        self.publish(reading);
    }

    fn read(&self) -> AudioClockReading {
        self.read_timed().0
    }

    /// The reading and when it was published.
    fn read_timed(&self) -> (AudioClockReading, u64) {
        for _ in 0..64 {
            let first = self.sequence.load(Ordering::Acquire);
            if !first.is_multiple_of(2) {
                continue;
            }
            let published = self.published_nanos.load(Ordering::Relaxed);
            let reading = AudioClockReading {
                generation: self.generation.load(Ordering::Relaxed),
                consumed_sample: self.consumed.load(Ordering::Relaxed),
                playback_sample: self.playback.load(Ordering::Relaxed),
                tick: self.tick.load(Ordering::Relaxed),
                tick_fraction: f32::from_bits(
                    (self.fraction_bits.load(Ordering::Relaxed) & 0xffff_ffff) as u32,
                ),
                uncertainty_frames: self.uncertainty.load(Ordering::Relaxed),
                lead_frames: self.lead.load(Ordering::Relaxed),
                playback_delay_micros: self.delay.load(Ordering::Relaxed),
                sample_rate: (self.sample_rate.load(Ordering::Relaxed) & 0xffff_ffff) as u32,
                playing: self.playing.load(Ordering::Relaxed),
            };
            if self.sequence.load(Ordering::Acquire) == first {
                return (reading, published);
            }
        }
        (AudioClockReading::default(), 0)
    }
}

/// The picture worker's handle on the audio clock. Cheap to clone, safe to read
/// from any thread, and it never advances anything by being read.
#[derive(Clone, Debug)]
pub struct AudioClockHandle {
    cell: Arc<ClockCell>,
    sample_rate: u32,
}

impl AudioClockHandle {
    /// The full reading, uncertainty included.
    pub fn reading(&self) -> AudioClockReading {
        self.cell.read()
    }
    /// The logical media frame the output is at, or `None` when nothing is
    /// playing. This is the shape the application's picture selection takes.
    ///
    /// The worker publishes when it services the device, which leaves gaps of
    /// about 8 ms on a typical WASAPI device. Between them the
    /// position advances at the timeline rate from the published reading, by
    /// at most its stated uncertainty (one device callback and one block), and
    /// never falls below a position already handed out in this generation.
    /// A picture due inside a gap is then due on time rather than at the next
    /// publication.
    pub fn position_frames(&self) -> Option<u64> {
        let (reading, published) = self.cell.read_timed();
        if !reading.playing {
            return None;
        }
        let elapsed = u128::from(nanos_since_epoch().saturating_sub(published));
        let ahead = elapsed * u128::from(reading.sample_rate) / 1_000_000_000;
        let ahead = u64::try_from(ahead)
            .unwrap_or(u64::MAX)
            .min(reading.uncertainty_frames);
        const FRAMES: u64 = (1 << 48) - 1;
        let position = reading.playback_sample.saturating_add(ahead).min(FRAMES);
        let tag = (reading.generation & 0xffff) << 48;
        let mut held = self.cell.handed_out.load(Ordering::Relaxed);
        loop {
            if held & !FRAMES == tag && held & FRAMES >= position {
                return Some(held & FRAMES);
            }
            // Another generation's mark is replaced, not compared.
            match self.cell.handed_out.compare_exchange_weak(
                held,
                tag | position,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(position),
                Err(current) => held = current,
            }
        }
    }
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// Sticky physical worker failure, independent of an engine accuracy refusal.
/// The original error is also returned by join; live inspectors need not join
/// the owner to observe why its published clock stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceFailure {
    pub kind: io::ErrorKind,
    pub message: String,
}

/// The service's counters. Four independent groups, as finding 3 requires.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ServiceDiagnostics {
    // --- late events: a request for a tick already rendered ---
    pub late_se: u64,
    pub late_voice: u64,
    // --- producer stalls: the producer was late enough to cost audio ---
    /// Waits for an unpublished tick, begun with **less than one block**
    /// queued, during which the device actually ran short: the producer was
    /// late enough to cost audio.
    ///
    /// Counted once per tick, when the wait ends. A wait that ended with every
    /// callback served is not counted: after a host hold the queue sits at
    /// about one callback plus one block, so it dips under one block between
    /// on-time 60 Hz publications as a matter of course. The frames lost are
    /// the device's underrun count; this counts the producer waits behind them.
    pub producer_stalls: u64,
    // --- device underruns: the device's own missing-frame count ---
    pub device_underrun_frames: u64,
    pub device_underrun_chunks: u64,
    // --- gaps: spans no device played, reported and never padded ---
    pub device_gaps: u64,
    pub device_gap_frames: u64,
    /// Snapshot restores, and the timeline frames between what the outgoing
    /// device had played and where each restore re-primed it.
    pub snapshot_restores: u64,
    pub restore_gap_frames: u64,
    // --- everything else ---
    pub blocks_rendered: u64,
    pub blocks_submitted: u64,
    pub blocks_replayed_silently: u64,
    pub timeline_frames_submitted: u64,
    pub backpressure_retries: u64,
    /// Batches whose generation the service had left behind.
    pub stale_batches_refused: u64,
    pub stale_requests_refused: u64,
    /// Snapshot restores refused because they did not carry a new generation.
    pub restores_refused: u64,
    pub converter_clipped_samples: u64,
    pub mix_clipped_samples: u64,
    pub injected_faults: u64,
}

#[derive(Debug, Default)]
struct Counters {
    late_se: AtomicU64,
    late_voice: AtomicU64,
    producer_stalls: AtomicU64,
    device_underrun_frames: AtomicU64,
    device_underrun_chunks: AtomicU64,
    device_gaps: AtomicU64,
    device_gap_frames: AtomicU64,
    snapshot_restores: AtomicU64,
    restore_gap_frames: AtomicU64,
    blocks_rendered: AtomicU64,
    blocks_submitted: AtomicU64,
    blocks_replayed_silently: AtomicU64,
    timeline_frames_submitted: AtomicU64,
    backpressure_retries: AtomicU64,
    stale_batches_refused: AtomicU64,
    stale_requests_refused: AtomicU64,
    restores_refused: AtomicU64,
    converter_clipped_samples: AtomicU64,
    mix_clipped_samples: AtomicU64,
    injected_faults: AtomicU64,
    state: AtomicU64,
}

impl Counters {
    fn snapshot(&self) -> ServiceDiagnostics {
        let load = |value: &AtomicU64| value.load(Ordering::Relaxed);
        ServiceDiagnostics {
            late_se: load(&self.late_se),
            late_voice: load(&self.late_voice),
            producer_stalls: load(&self.producer_stalls),
            device_underrun_frames: load(&self.device_underrun_frames),
            device_underrun_chunks: load(&self.device_underrun_chunks),
            device_gaps: load(&self.device_gaps),
            device_gap_frames: load(&self.device_gap_frames),
            snapshot_restores: load(&self.snapshot_restores),
            restore_gap_frames: load(&self.restore_gap_frames),
            blocks_rendered: load(&self.blocks_rendered),
            blocks_submitted: load(&self.blocks_submitted),
            blocks_replayed_silently: load(&self.blocks_replayed_silently),
            timeline_frames_submitted: load(&self.timeline_frames_submitted),
            backpressure_retries: load(&self.backpressure_retries),
            stale_batches_refused: load(&self.stale_batches_refused),
            stale_requests_refused: load(&self.stale_requests_refused),
            restores_refused: load(&self.restores_refused),
            converter_clipped_samples: load(&self.converter_clipped_samples),
            mix_clipped_samples: load(&self.mix_clipped_samples),
            injected_faults: load(&self.injected_faults),
        }
    }
}

/// Lifecycle, as the GUI and the report see it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServiceState {
    /// Queueing the priming blocks; the device is not started.
    Priming,
    Running,
    Paused,
    /// Reopening a device after a loss.
    Recovering,
    Stopped,
    Failed,
}

impl ServiceState {
    fn code(self) -> u64 {
        match self {
            Self::Priming => 0,
            Self::Running => 1,
            Self::Paused => 2,
            Self::Recovering => 4,
            Self::Stopped => 5,
            Self::Failed => 6,
        }
    }
    fn from_code(code: u64) -> Self {
        match code {
            0 => Self::Priming,
            1 => Self::Running,
            2 => Self::Paused,
            4 => Self::Recovering,
            6 => Self::Failed,
            _ => Self::Stopped,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Priming => "priming",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Recovering => "recovering",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }
}

// ---------------------------------------------------------------------------
// Reports
// ---------------------------------------------------------------------------

/// One rendered block, with the clock reading taken when it was submitted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TickRecord {
    pub tick: u64,
    pub generation: u64,
    pub start_sample: u64,
    pub frames: usize,
    pub se_rms: u32,
    pub voice_rms: u32,
    pub bgm_rms: u32,
    pub mix_rms: u32,
    pub mix_peak: i32,
    pub clipped: usize,
    /// True for a block rendered silently while recovering from a device loss:
    /// produced to reach the resumed state, never submitted, never audible.
    pub silent_replay: bool,
    pub clock: AudioClockReading,
}

/// What one recovered device loss did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryRecord {
    pub cause: &'static str,
    pub gap: SinkGap,
    /// Ticks the timeline had to skip forward, rendered silently so its state
    /// matches an uninterrupted run.
    pub skipped_ticks: u64,
}

/// Everything the run produced, returned by [`AudioPlaybackService::join`].
#[derive(Clone, Debug)]
pub struct ServiceReport {
    pub state: ServiceState,
    pub diagnostics: ServiceDiagnostics,
    pub totals: SinkTotals,
    pub device: String,
    pub device_rate: u32,
    pub timeline_rate: u32,
    pub block_frames: usize,
    pub lead_blocks: usize,
    pub prime_blocks: usize,
    /// Timeline frames the service handed the sink, summed over generations.
    pub queued_timeline_frames: u64,
    pub final_generation: u64,
    pub final_positions: AudioPositions,
    pub final_bgm_consumer: Option<BgmConsumerInspection>,
    pub ticks: Vec<TickRecord>,
    pub recoveries: Vec<RecoveryRecord>,
    pub notes: Vec<Diagnostic>,
    pub final_clock: AudioClockReading,
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// Deliberate faults, for the tests that must show the three counters apart.
///
/// Every field describes something done to **the block producer**, never to the
/// counters: the diagnostics that follow are the ones the real path would
/// produce.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FaultInjection {
    /// Stop rendering once this tick has been rendered, for
    /// `stall_blocks` blocks' worth of wall time. The device keeps consuming
    /// the queue and then runs dry: an **underrun**, not starvation.
    pub stall_after_tick: Option<u64>,
    pub stall_blocks: u64,
    /// Clamp the sink's queue to this many device frames, forcing the kept
    /// block path. Backpressure, not loss.
    pub clamp_queue_device_frames: Option<u64>,
}

/// How the service runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ServiceConfig {
    pub timeline_rate: u32,
    pub tick_rate_numerator: u32,
    pub tick_rate_denominator: u32,
    pub block_frames: usize,
    /// The stated bound: blocks the service may run ahead of the device.
    pub lead_blocks: usize,
    /// Blocks queued before the device is started.
    pub prime_blocks: usize,
    pub tick_record_limit: usize,
    /// The starting session generation. Requests must match it.
    pub generation: u64,
    /// How long the worker idles when there is nothing to do.
    pub poll_interval: Duration,
    /// Stop once the source is finished and the timeline has caught up.
    pub stop_when_source_finishes: bool,
    /// Arm recording lane `i`, so its sound bus is mixed and submitted. A
    /// sink endpoint alone never arms a lane.
    pub voice_lanes: [bool; RECORDING_LANES],
    /// How long a lane fed by the sound service waits, silent, for the host's rebind
    /// after a physical BGM delivery overrun before the worker stops with it.
    pub bgm_rebind_wait: Duration,
    pub faults: FaultInjection,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            timeline_rate: 48_000,
            tick_rate_numerator: ENGINE_TICK_RATE,
            tick_rate_denominator: 1,
            block_frames: crate::mixer::DEFAULT_BLOCK_FRAMES,
            lead_blocks: DEFAULT_LEAD_BLOCKS,
            prime_blocks: DEFAULT_PRIME_BLOCKS,
            tick_record_limit: DEFAULT_TICK_RECORD_LIMIT,
            generation: 1,
            poll_interval: Duration::from_millis(1),
            stop_when_source_finishes: true,
            voice_lanes: [false; RECORDING_LANES],
            bgm_rebind_wait: BGM_REBIND_WAIT,
            faults: FaultInjection::default(),
        }
    }
}

/// How long a lane fed by the sound service waits, silent, for the host to rebind
/// physical BGM delivery after an overrun before the worker stops with it.
pub const BGM_REBIND_WAIT: Duration = Duration::from_secs(10);
/// Tick states and scheduled requests the timeline may hold ahead of its
/// render before music delivery is detached instead.
const REQUEST_LOOKAHEAD_LIMIT: usize = 4_096;

// ---------------------------------------------------------------------------
// The service handle
// ---------------------------------------------------------------------------

/// Real PCM rendered while an EE boundary was held; music counts exclude silence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostAudioProgress {
    pub frames: u64,
    pub music_frames: u64,
    pub music_energy: u64,
}

#[derive(Debug, Default)]
struct HostAudioState {
    // One atomic keeps release from momentarily restoring the long reserve.
    // 0: no hold, 1: explicit preparation, 2: live Run/presentation work.
    mode: AtomicU8,
    retained_realtime: AtomicU64,
    waiting_publishers: AtomicU64,
    frames: AtomicU64,
    music_frames: AtomicU64,
    music_energy: AtomicU64,
    // Physical output ranges; logical picture time is constant within each.
    output: Mutex<HostOutput>,
}

/// Physical output ranges rendered under a host hold, in cursor order.
///
/// Spans the consumed position has long passed are folded into one count:
/// every reading after them subtracts all of their frames anyway, so the
/// translation stays exact while the list stays short over a long session.
#[derive(Debug, Default)]
struct HostOutput {
    // The device counts submitted frames from zero. The first ordinary
    // publication can start one tick after the entry picture. Startup holds
    // before this physical cursor must still report the entry position.
    first_block: Option<(u64, u64)>,
    folded_frames: u64,
    spans: Vec<(u64, u64)>,
}

/// Held spans this far behind the audible position are folded. Readings come
/// from the consumed sample less the device delay (well under a second even
/// on Bluetooth), so a ten-second margin never folds a span a reading needs.
const HOST_OUTPUT_FOLD_SECONDS: u64 = 10;

impl HostAudioState {
    const PREPARATION: u8 = 1;
    const REALTIME: u8 = 2;

    fn effective_mode(&self) -> u8 {
        let mode = self.mode.load(Ordering::Acquire);
        if mode == 0 && self.retained_realtime.load(Ordering::Acquire) != 0 {
            Self::REALTIME
        } else {
            mode
        }
    }

    fn logical_sample(&self, physical: u64) -> u64 {
        let output = self
            .output
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let origin = output.first_block.map_or(
            0,
            |(start, offset)| {
                if physical >= start { offset } else { 0 }
            },
        );
        physical
            .saturating_sub(
                output.folded_frames
                    + output
                        .spans
                        .iter()
                        .map(|(start, frames)| physical.saturating_sub(*start).min(*frames))
                        .sum::<u64>(),
            )
            .saturating_add(origin)
    }

    /// Fold every held span that ends at or before `physical`.
    fn fold_output_before(&self, physical: u64) {
        let mut output = self
            .output
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let ended = output
            .spans
            .iter()
            .take_while(|(start, frames)| start.saturating_add(*frames) <= physical)
            .count();
        if ended == 0 {
            return;
        }
        let HostOutput {
            folded_frames,
            spans,
            ..
        } = &mut *output;
        for (_, frames) in spans.drain(..ended) {
            *folded_frames = folded_frames.saturating_add(frames);
        }
    }

    fn record(&self, start: u64, frames: u64, music: crate::timeline::SourceLevels) {
        self.frames.fetch_add(frames, Ordering::Relaxed);
        if music.energy > 0 {
            self.music_frames
                .fetch_add(music.frames as u64, Ordering::Relaxed);
            self.music_energy.fetch_add(music.energy, Ordering::Relaxed);
        }
        let mut output = self
            .output
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(last) = output
            .spans
            .last_mut()
            .filter(|last| last.0 + last.1 == start)
        {
            last.1 += frames;
        } else {
            output.spans.push((start, frames));
        }
    }
    fn clear_output(&self) {
        *self
            .output
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = HostOutput::default();
    }
}

#[derive(Debug)]
enum ServiceCommand {
    Pause,
    EffectsCompleteAfter {
        tick: u64,
        complete: Sender<()>,
    },
    Resume,
    CommitBgm(BgmServiceDelivery),
    DetachBgmDelivery {
        attachment: u64,
        cut: BgmConsumerCut,
        complete: Sender<io::Result<()>>,
    },
    RebindBgmDelivery {
        attachment: u64,
        cut: BgmConsumerCut,
        iop_frame: u64,
        complete: Sender<io::Result<()>>,
    },
    RestoreSnapshot {
        tick: u64,
        generation: u64,
        native_bgm: Option<(u64, BgmConsumerCut)>,
        complete: Sender<io::Result<()>>,
    },
    Stop,
}

/// A hold that keeps already credited PCM playing while the next EE Run is held.
/// Temporary Run/preparation scopes cannot release it; dropping it does.
/// The hold grants no source credits and never resumes a paused endpoint.
#[must_use]
#[derive(Debug)]
pub struct RetainedHostWork {
    host: Arc<HostAudioState>,
}

impl Drop for RetainedHostWork {
    fn drop(&mut self) {
        let previous = self.host.retained_realtime.fetch_sub(1, Ordering::AcqRel);
        debug_assert!(previous > 0);
    }
}

/// An already committed Run cannot be sent until the preceding fixed
/// deliveries are acknowledged. This neither grants a credit nor resumes audio.
#[must_use]
pub struct PredecessorWait<'a>(&'a AtomicU64);

impl Drop for PredecessorWait<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// A cloneable handle on the worker's control channel.
///
/// The thread that restores a snapshot is not always the thread that owns the
/// service — in the application the simulation worker owns the session — so
/// the control verbs are available separately from the handle that joins the
/// worker.
#[derive(Clone, Debug)]
pub struct ServiceControl {
    control: Sender<ServiceCommand>,
    counters: Arc<Counters>,
    host: Arc<HostAudioState>,
    bgm_budget: Arc<Mutex<BgmDeliveryBudget>>,
    bgm_overrun: Arc<Mutex<Option<BgmDeliveryOverrun>>>,
}

impl ServiceControl {
    pub fn waiting_for_predecessor(&self) -> PredecessorWait<'_> {
        self.host.waiting_publishers.fetch_add(1, Ordering::AcqRel);
        PredecessorWait(&self.host.waiting_publishers)
    }

    /// Actual worker acknowledgment, independent of a queued Pause command.
    /// A producer uses this only to suspend physical delivery reply timeouts.
    pub fn is_paused(&self) -> bool {
        ServiceState::from_code(self.counters.state.load(Ordering::Acquire)) == ServiceState::Paused
    }
    /// A physical BGM delivery fault. It never denotes the game's wait/readiness.
    pub fn bgm_delivery_overrun(&self) -> Option<BgmDeliveryOverrun> {
        self.bgm_overrun.lock().ok().and_then(|overrun| *overrun)
    }
    /// Commit an actual fixed-EE source batch without publishing a Run.
    pub fn commit_bgm(
        &self,
        batch: BgmCommittedBatch,
    ) -> io::Result<Receiver<io::Result<BgmDeliveryReceipt>>> {
        let lease = reserve_bgm_delivery(&self.bgm_budget, &batch)?;
        let (complete, receiver) = mpsc::channel();
        self.send(ServiceCommand::CommitBgm(BgmServiceDelivery {
            batch,
            complete,
            _lease: lease,
        }))?;
        Ok(receiver)
    }

    /// Record an explicitly discarded source delivery prefix and mute only
    /// this BGM attachment. Ordinary SE/voice execution continues.
    pub fn detach_bgm_delivery(
        &self,
        attachment: u64,
        cut: BgmConsumerCut,
    ) -> io::Result<Receiver<io::Result<()>>> {
        let (complete, receiver) = mpsc::channel();
        self.send(ServiceCommand::DetachBgmDelivery {
            attachment,
            cut,
            complete,
        })?;
        Ok(receiver)
    }

    /// Resume physical BGM (and the source sound it carries) under a newer
    /// attachment after a delivery overrun, at the producer's `cut`. Batches
    /// of that attachment must follow only after this completes.
    pub fn rebind_bgm_delivery(
        &self,
        attachment: u64,
        cut: BgmConsumerCut,
        iop_frame: u64,
    ) -> io::Result<Receiver<io::Result<()>>> {
        let (complete, receiver) = mpsc::channel();
        self.send(ServiceCommand::RebindBgmDelivery {
            attachment,
            cut,
            iop_frame,
            complete,
        })?;
        Ok(receiver)
    }
    pub fn set_host_hold(&self, active: bool) {
        self.host.mode.store(u8::from(active), Ordering::Release);
    }
    /// Live Runs and presentation waits need only the callback reserve.
    /// Queuing a full startup reserve of fixed-EE PCM makes the audible clock
    /// pause long after that work finished, delaying the following pictures.
    pub fn set_realtime_host_hold(&self) {
        self.host
            .mode
            .store(HostAudioState::REALTIME, Ordering::Release);
    }
    /// Keep fixed-EE consumption going across a producer handoff or host menu.
    /// Each returned hold releases only itself when dropped; ordinary host
    /// mode changes keep their existing preparation and presentation scope.
    pub fn retain_realtime_host_work(&self) -> io::Result<RetainedHostWork> {
        self.host
            .retained_realtime
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                count.checked_add(1)
            })
            .map_err(|_| io::Error::other("audio host-work hold counter overflow"))?;
        Ok(RetainedHostWork {
            host: Arc::clone(&self.host),
        })
    }

    pub fn host_audio_progress(&self) -> HostAudioProgress {
        HostAudioProgress {
            frames: self.host.frames.load(Ordering::Relaxed),
            music_frames: self.host.music_frames.load(Ordering::Relaxed),
            music_energy: self.host.music_energy.load(Ordering::Relaxed),
        }
    }
    fn send(&self, command: ServiceCommand) -> io::Result<()> {
        self.control
            .send(command)
            .map_err(|_| io::Error::other("the audio playback worker has stopped"))
    }
    pub fn pause(&self) -> io::Result<()> {
        self.send(ServiceCommand::Pause)
    }
    pub fn resume(&self) -> io::Result<()> {
        self.send(ServiceCommand::Resume)
    }
    /// Observe every block through `tick` rendered and handed to the endpoint.
    /// The producer must keep supplying its own audio ticks until this
    /// completes. This advances no caller timeline and does not finish or
    /// pause the endpoint. A dropped receiver means the service stopped
    /// before acknowledging completion.
    pub fn effects_complete_after(&self, tick: u64) -> io::Result<Receiver<()>> {
        let (complete, receiver) = mpsc::channel();
        self.send(ServiceCommand::EffectsCompleteAfter { tick, complete })?;
        Ok(receiver)
    }
    /// Re-prime at `tick` with **no history**, under a **new** `generation`:
    /// nothing before `tick` is rendered or replayed, and the endpoint is
    /// re-primed at `tick`'s first sample and left paused (`resume` starts
    /// it). The restored session's first publication afterwards is `tick + 1`.
    ///
    /// `native_bgm` is the restored sound service's attachment and consumer cut:
    /// its next batch (serial `cut.service_serial + 1`) continues the music at
    /// its saved position. `None` is a lane with no sound service. Call
    /// [`PublicationLink::begin_snapshot_generation`] with the same generation
    /// first; the receiver completes once the worker has adopted the restore,
    /// and nothing should be published for the new generation before that.
    pub fn restore_snapshot(
        &self,
        tick: u64,
        generation: u64,
        native_bgm: Option<(u64, BgmConsumerCut)>,
    ) -> io::Result<Receiver<io::Result<()>>> {
        let (complete, receiver) = mpsc::channel();
        self.send(ServiceCommand::RestoreSnapshot {
            tick,
            generation,
            native_bgm,
            complete,
        })?;
        Ok(receiver)
    }

    pub fn stop(&self) -> io::Result<()> {
        self.send(ServiceCommand::Stop)
    }
}

/// The audio half of a playback session.
pub struct AudioPlaybackService {
    control: Sender<ServiceCommand>,
    host: Arc<HostAudioState>,
    clock: AudioClockHandle,
    counters: Arc<Counters>,
    bgm_budget: Arc<Mutex<BgmDeliveryBudget>>,
    bgm_overrun: Arc<Mutex<Option<BgmDeliveryOverrun>>>,
    failure: Arc<Mutex<Option<ServiceFailure>>>,
    worker: Option<JoinHandle<io::Result<ServiceReport>>>,
}

impl AudioPlaybackService {
    /// Start the worker. The timeline, the converter and the device all live on
    /// it; this call returns as soon as the thread exists.
    pub fn start<S, K>(config: ServiceConfig, source: S, sink: K) -> io::Result<Self>
    where
        S: AudioRequestSource + 'static,
        K: BlockSink + 'static,
    {
        let sample_rate = config.timeline_rate.max(1);
        let cell = Arc::new(ClockCell::default());
        let counters = Arc::new(Counters::default());
        let bgm_overrun = Arc::new(Mutex::new(None));
        let failure = Arc::new(Mutex::new(None));
        let (control, commands) = mpsc::channel();
        let host = Arc::new(HostAudioState::default());
        let shared = Shared {
            host: Arc::clone(&host),
            haptic_owner: crate::haptic_tap::HapticTap::shared().owner(),
            cell: Arc::clone(&cell),
            counters: Arc::clone(&counters),
            bgm_overrun: Arc::clone(&bgm_overrun),
            failure: Arc::clone(&failure),
        };
        let worker = thread::Builder::new()
            .name("lycoris-audio-playback".to_owned())
            .spawn(move || {
                let result = run_worker(config, source, sink, &shared, &commands);
                if let Err(error) = &result {
                    let failure = ServiceFailure {
                        kind: error.kind(),
                        message: error.to_string(),
                    };
                    *shared.failure.lock().unwrap_or_else(|error| error.into_inner()) =
                        Some(failure);
                    shared.cell.stop();
                    shared
                        .counters
                        .state
                        .store(ServiceState::Failed.code(), Ordering::Release);
                    let last = shared.cell.read();
                    eprintln!(
                        "audio playback worker failed: {error}; generation={} playback_sample={} playing=false",
                        last.generation, last.playback_sample,
                    );
                }
                result
            })?;
        Ok(Self {
            control,
            host,
            clock: AudioClockHandle { cell, sample_rate },
            counters,
            bgm_budget: Arc::new(Mutex::new(BgmDeliveryBudget::default())),
            bgm_overrun,
            failure,
            worker: Some(worker),
        })
    }

    /// The handle the picture worker selects against.
    pub fn clock(&self) -> AudioClockHandle {
        self.clock.clone()
    }
    /// A cloneable control handle for a thread that does not own the service.
    pub fn control(&self) -> ServiceControl {
        ServiceControl {
            control: self.control.clone(),
            counters: Arc::clone(&self.counters),
            host: Arc::clone(&self.host),
            bgm_budget: Arc::clone(&self.bgm_budget),
            bgm_overrun: Arc::clone(&self.bgm_overrun),
        }
    }
    pub fn diagnostics(&self) -> ServiceDiagnostics {
        self.counters.snapshot()
    }
    pub fn state(&self) -> ServiceState {
        ServiceState::from_code(self.counters.state.load(Ordering::Acquire))
    }
    pub fn failure(&self) -> Option<ServiceFailure> {
        self.failure
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn send(&self, command: ServiceCommand) -> io::Result<()> {
        self.control
            .send(command)
            .map_err(|_| io::Error::other("the audio playback worker has stopped"))
    }

    pub fn pause(&self) -> io::Result<()> {
        self.send(ServiceCommand::Pause)
    }
    pub fn resume(&self) -> io::Result<()> {
        self.send(ServiceCommand::Resume)
    }

    /// Ask the worker to finish. [`Self::join`] then returns its report.
    pub fn stop(&self) -> io::Result<()> {
        self.send(ServiceCommand::Stop)
    }

    /// Wait for the worker to finish and collect its report.
    ///
    /// This does **not** stop the worker: it waits for the run to end on its
    /// own, which is what [`ServiceConfig::stop_when_source_finishes`] arranges
    /// once the source is exhausted. Call [`Self::stop`] first for a run that
    /// would otherwise never end.
    pub fn join(mut self) -> io::Result<ServiceReport> {
        match self.worker.take() {
            Some(worker) => worker
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("the audio playback worker panicked"))),
            None => Err(io::Error::other(
                "the audio playback worker was already joined",
            )),
        }
    }
}

impl Drop for AudioPlaybackService {
    fn drop(&mut self) {
        let _ = self.control.send(ServiceCommand::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Shared {
    host: Arc<HostAudioState>,
    /// This service's writes into the process's haptic tap.
    haptic_owner: u64,
    cell: Arc<ClockCell>,
    counters: Arc<Counters>,
    bgm_overrun: Arc<Mutex<Option<BgmDeliveryOverrun>>>,
    failure: Arc<Mutex<Option<ServiceFailure>>>,
}

fn apply_committed_bgm(
    timeline: &mut AudioTimeline,
    batch: &BgmCommittedBatch,
    attachment: &mut Option<u64>,
    shared: &Shared,
    notes: &mut Vec<Diagnostic>,
) -> io::Result<BgmDeliveryReceipt> {
    let expected = attachment.unwrap_or(batch.session_generation);
    if batch.session_generation < expected {
        return Ok(discarded_bgm_receipt(batch));
    }
    let receipt = if batch.session_generation > expected {
        timeline.detach_bgm_delivery(
            expected,
            BgmConsumerCut {
                ee_tick: batch.ee_tick,
                service_serial: batch.service_serial,
                span_serial: batch.last_span_serial().unwrap_or(0),
            },
        )?;
        BgmDeliveryReceipt {
            session_generation: batch.session_generation,
            service_serial: batch.service_serial,
            disposition: BgmDeliveryDisposition::DeliveryOverrun,
            span_serial: batch.last_span_serial().unwrap_or(0),
            retained_spans: 0,
            retained_pcm_bytes: 0,
        }
    } else {
        timeline.commit_bgm(batch, expected)?
    };
    *attachment = Some(expected);
    if receipt.disposition == BgmDeliveryDisposition::DeliveryOverrun {
        let overrun = timeline
            .bgm_consumer_inspection()
            .and_then(|consumer| consumer.overrun);
        let mut sticky = shared
            .bgm_overrun
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if sticky.is_none() {
            *sticky = overrun;
            if notes.len() < 4096 {
                notes.push(Diagnostic {
                    code: "audio.bgm.delivery_overrun",
                    detail: format!("music output detached at service {}", batch.service_serial),
                });
            }
        }
    }
    Ok(receipt)
}

/// A delivery that belongs to no attachment this consumer still serves.
fn discarded_bgm_receipt(batch: &BgmCommittedBatch) -> BgmDeliveryReceipt {
    BgmDeliveryReceipt {
        session_generation: batch.session_generation,
        service_serial: batch.service_serial,
        disposition: BgmDeliveryDisposition::Discarded,
        span_serial: batch.last_span_serial().unwrap_or(0),
        retained_spans: 0,
        retained_pcm_bytes: 0,
    }
}

/// Extra publications must not grow the request lookahead without bound. A
/// stop can fan out into two scheduled operations; reserve that worst case
/// before changing any schedule or the newest submitted tick.
fn native_ordinary_admission_fits(
    timeline: &AudioTimeline,
    batch: &TickAudioRequests,
    limit: usize,
) -> bool {
    batch
        .requests
        .len()
        .checked_mul(2)
        .and_then(|extra| timeline.pending_ordinary_items().checked_add(extra))
        .and_then(|items| items.checked_add(1))
        .is_some_and(|items| items <= limit)
}

// ---------------------------------------------------------------------------
// The worker
// ---------------------------------------------------------------------------

fn clock_error(error: ClockError) -> io::Error {
    io::Error::other(error.to_string())
}

/// Whether a request also enters the voice schedule: a voice, or a stop whose
/// key can match one.
fn reaches_voice(request: &TickAudioRequest) -> bool {
    match &request.kind {
        AudioRequestKind::Se(AudioRequest::StopSe { key, mask, .. }) => {
            key & !mask == 0 && (0xa000_0000 & mask & 0xf000_0000) == (key & 0xf000_0000)
        }
        AudioRequestKind::Se(_) => false,
        AudioRequestKind::Voice(_) => true,
    }
}

/// Submit one request to its schedule.
fn submit_admitted(
    timeline: &mut AudioTimeline,
    shared: &Shared,
    mut request: TickAudioRequest,
    producer: VoiceProducerStamp,
    probe: &mut se_output_probe::SeOutputProbe,
) {
    if reaches_voice(&request) {
        request.tick = request.tick.max(timeline.voice_admission_floor(producer));
    }
    probe.request("submit", &request, timeline.clock().tick());
    submit_request(timeline, shared, &request, producer);
}

/// Submit a batch's in-game pause, once per tick.
fn submit_batch_state(
    timeline: &mut AudioTimeline,
    last: &mut Option<u64>,
    batch: &TickAudioRequests,
) {
    // Requests in an older batch can still take the existing late-request
    // path, but their tick state must not rewind the newer published state.
    if last.is_some_and(|tick| batch.tick <= tick)
        || !timeline.submit_tick_state(batch.tick, batch.pause)
    {
        return;
    }
    *last = Some(batch.tick);
}

struct WorkerTiming {
    origin: Instant,
    boundary: Instant,
    maxima: [u64; 7],
    slow: Vec<(usize, u64, u64, u64, u64)>,
}

impl WorkerTiming {
    const CONTROL: usize = 0;
    const REQUESTS: usize = 1;
    const DEVICE_START: usize = 2;
    const RENDER: usize = 3;
    const SUBMIT: usize = 4;
    const CHECKPOINT: usize = 5;
    const IDLE: usize = 6;
    const LABELS: [&'static str; 7] = [
        "control",
        "requests",
        "device-start",
        "render",
        "submit",
        "checkpoint",
        "idle",
    ];

    fn new() -> Self {
        let origin = Instant::now();
        Self {
            origin,
            boundary: origin,
            maxima: [0; 7],
            slow: Vec::with_capacity(64),
        }
    }

    fn mark(&mut self, phase: usize, tick: u64, lead: u64) {
        let now = Instant::now();
        let micros = now.duration_since(self.boundary).as_micros() as u64;
        self.maxima[phase] = self.maxima[phase].max(micros);
        if micros >= 5_000 && self.slow.len() < 64 {
            self.slow.push((
                phase,
                tick,
                lead,
                micros,
                now.duration_since(self.origin).as_micros() as u64,
            ));
        }
        self.boundary = now;
    }

    fn finish(self, notes: &mut Vec<Diagnostic>) {
        for (phase, micros) in self.maxima.into_iter().enumerate() {
            notes.push(Diagnostic {
                code: "audio.worker.max-wall-span",
                detail: format!("phase={} micros={micros}", Self::LABELS[phase]),
            });
        }
        for (phase, tick, lead, micros, since_start) in self.slow {
            notes.push(Diagnostic {
                code: "audio.worker.slow-wall-span",
                detail: format!("phase={} tick={tick} lead_frames={lead} micros={micros} since_start_micros={since_start}", Self::LABELS[phase]),
            });
        }
    }
}

// ---------------------------------------------------------------------------
// The per-block worker probe
// ---------------------------------------------------------------------------

/// Rows one probe keeps before it starts counting drops instead. A 20,000-Run
/// event renders 20,001 blocks, so this is an order of magnitude of headroom
/// and it is still a bound: the probe allocates once and never grows past it.
const PROBE_ROW_LIMIT: usize = 262_144;
/// Ticks the arrival/want maps hold before they are cleared wholesale. Both are
/// drained by the row that consumes them; this bounds the residue of ticks that
/// were wanted or delivered and never rendered (a stop, a restore, a refusal).
const PROBE_TICK_LIMIT: usize = 8_192;

#[derive(Clone, Copy)]
struct ProbeRow {
    tick: u64,
    /// Since the worker's origin: the first pass on which the timeline's clock
    /// stood at this tick, whether or not anything let it render.
    wanted_micros: u64,
    /// Since the worker's origin: when this tick's batch was taken out of the
    /// request source. Zero means it had already arrived before the worker
    /// wanted the tick, which is the healthy case.
    batch_micros: u64,
    /// `submitted_micros - max(wanted, batch)`: **due to submitted**. The block
    /// is due once the worker's clock reaches its tick *and* the producer has
    /// committed that tick's requests; nothing before both is this worker's.
    due_to_submit_micros: u64,
    /// `batch - wanted`, or zero: how long the worker stood at this tick with
    /// nothing published for it. This is the simulation's, not the service's.
    producer_wait_micros: u64,
    /// `render_start - max(wanted, batch)`: the rest of the wait, which in a
    /// healthy run is the bounded lead doing exactly what it is for.
    lead_wait_micros: u64,
    render_start_micros: u64,
    submitted_micros: u64,
    /// `AudioTimeline::render_tick`, which is the mixer.
    render_micros: u64,
    /// `BlockSink::submit`, which is the converter plus the queue write.
    submit_micros: u64,
    /// `AudioRequestSource::next_tick` on the pass that produced this block —
    /// the publication mutex the simulation thread writes under.
    source_poll_micros: u64,
    lead_before: u64,
    lead_after: u64,
    missing_frames: u64,
    se_sounding: u32,
    voice_sounding: u32,
    bgm_sounding: u32,
    accepted: bool,
    native_bgm: Option<crate::bgm_output::BgmConsumerProbe>,
}

/// Per-pass costs a row takes when it is finally produced.
#[derive(Clone, Copy, Default)]
struct ProbePass {
    source_poll_micros: u64,
}

/// `LYCORIS_AUDIO_WORKER_PROBE=<file>`: the service worker's own per-block
/// trace, off unless the switch names a file.
///
/// It answers the questions a missing-frame count cannot: how long each block
/// waited between falling due and being submitted, when the producer's batch
/// for that tick actually arrived, what the mixer cost and over how many
/// sounding voices, and how long the publication mutex the simulation thread
/// writes under held this worker up.
///
/// Nothing here changes what is rendered or when. The file is written once,
/// after the worker's loop has ended.
struct WorkerProbe {
    path: Option<std::path::PathBuf>,
    origin: Instant,
    rows: Vec<ProbeRow>,
    dropped: u64,
    arrivals: HashMap<u64, u64>,
    wanted: HashMap<u64, u64>,
    forgotten: u64,
    pass: ProbePass,
}

impl WorkerProbe {
    const HEADER: &'static str = "tick,wanted_micros,batch_micros,due_to_submit_micros,\
producer_wait_micros,lead_wait_micros,render_start_micros,submitted_micros,render_micros,\
submit_micros,source_poll_micros,lead_before,lead_after,missing_frames,se_sounding,\
voice_sounding,bgm_sounding,accepted,native_bgm_present,native_bgm_attachment,\
native_bgm_service_serial,native_bgm_span_serial,native_bgm_source_frames,\
native_bgm_queued_frames,native_bgm_staged_batches,native_bgm_overrun";

    fn from_env(origin: Instant) -> Self {
        let path = std::env::var_os("LYCORIS_AUDIO_WORKER_PROBE")
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from);
        Self {
            rows: if path.is_some() {
                Vec::with_capacity(4_096)
            } else {
                Vec::new()
            },
            path,
            origin,
            dropped: 0,
            arrivals: HashMap::new(),
            wanted: HashMap::new(),
            forgotten: 0,
            pass: ProbePass::default(),
        }
    }

    fn on(&self) -> bool {
        self.path.is_some()
    }

    fn micros(&self) -> u64 {
        self.origin.elapsed().as_micros() as u64
    }

    /// A map that outgrew its bound is cleared rather than trimmed: the rows it
    /// would have stamped are then stamped zero and counted, which is visible,
    /// where an unbounded map would not be.
    fn remember(map: &mut HashMap<u64, u64>, forgotten: &mut u64, tick: u64, micros: u64) {
        if map.len() >= PROBE_TICK_LIMIT {
            *forgotten = forgotten.saturating_add(map.len() as u64);
            map.clear();
        }
        map.entry(tick).or_insert(micros);
    }

    /// The producer's batch for `tick` has just been taken out of the source.
    fn note_arrival(&mut self, tick: u64) {
        if !self.on() {
            return;
        }
        let micros = self.micros();
        Self::remember(&mut self.arrivals, &mut self.forgotten, tick, micros);
    }

    /// The worker's clock stands at `tick`; whether it may render is another
    /// question, and the answer is the wait this row reports.
    fn note_wanted(&mut self, tick: u64) {
        if !self.on() {
            return;
        }
        let micros = self.micros();
        Self::remember(&mut self.wanted, &mut self.forgotten, tick, micros);
    }

    fn add_source_poll(&mut self, micros: u64) {
        self.pass.source_poll_micros = self.pass.source_poll_micros.saturating_add(micros);
    }

    /// Start of a fresh loop pass: the per-pass costs belong to the blocks that
    /// pass produced, not to the next one.
    fn begin_pass(&mut self) {
        self.pass = ProbePass::default();
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        report: &BlockReport,
        render_start_micros: u64,
        render_micros: u64,
        submit_micros: u64,
        lead_before: u64,
        lead_after: u64,
        missing_frames: u64,
        accepted: bool,
        native_bgm: impl FnOnce() -> Option<crate::bgm_output::BgmConsumerProbe>,
    ) {
        if !self.on() {
            return;
        }
        let submitted_micros = self.micros();
        let tick = report.tick;
        let wanted_micros = self.wanted.remove(&tick).unwrap_or(render_start_micros);
        // A tick with no batch of its own was released by the first batch that
        // carried the released tick past it, and the remaining arrivals are all at
        // or after this tick because ticks are consumed in order. Reading the
        // earliest of them — without removing it, since it is still its own
        // tick's stamp — is what makes the first block of a run report the
        // producer's real first publication rather than the origin.
        let batch_micros = self.arrivals.remove(&tick).or_else(|| {
            self.arrivals
                .iter()
                .min_by_key(|(tick, _)| **tick)
                .map(|(_, micros)| *micros)
        });
        let batch_micros = batch_micros.unwrap_or(0);
        let due = wanted_micros.max(batch_micros);
        let row = ProbeRow {
            tick,
            wanted_micros,
            batch_micros,
            due_to_submit_micros: submitted_micros.saturating_sub(due),
            producer_wait_micros: batch_micros.saturating_sub(wanted_micros),
            lead_wait_micros: render_start_micros.saturating_sub(due),
            render_start_micros,
            submitted_micros,
            render_micros,
            submit_micros,
            source_poll_micros: self.pass.source_poll_micros,
            lead_before,
            lead_after,
            missing_frames,
            se_sounding: report.se.sounding as u32,
            voice_sounding: report.voice.sounding as u32,
            bgm_sounding: report.bgm.sounding as u32,
            accepted,
            // Avoid even the bounded scalar query when the probe is disabled
            // or its row capacity has already been exhausted.
            native_bgm: (self.rows.len() < PROBE_ROW_LIMIT)
                .then(native_bgm)
                .flatten(),
        };
        if self.rows.len() < PROBE_ROW_LIMIT {
            self.rows.push(row);
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    fn finish(self, notes: &mut Vec<Diagnostic>) {
        let Some(path) = self.path.as_ref() else {
            return;
        };
        for note in probe_summary(&self.rows, self.dropped, self.forgotten) {
            notes.push(note);
        }
        match self.write(path) {
            Ok(()) => notes.push(Diagnostic {
                code: "audio.worker.probe",
                detail: format!("{} row(s) written to {}", self.rows.len(), path.display()),
            }),
            Err(error) => notes.push(Diagnostic {
                code: "audio.worker.probe-refused",
                detail: format!("{}: {error}", path.display()),
            }),
        }
    }

    fn write(&self, path: &std::path::Path) -> io::Result<()> {
        use std::io::Write as _;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::File::create(path)?;
        let mut out = std::io::BufWriter::new(file);
        writeln!(out, "{}", Self::HEADER)?;
        for row in &self.rows {
            write!(
                out,
                "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                row.tick,
                row.wanted_micros,
                row.batch_micros,
                row.due_to_submit_micros,
                row.producer_wait_micros,
                row.lead_wait_micros,
                row.render_start_micros,
                row.submitted_micros,
                row.render_micros,
                row.submit_micros,
                row.source_poll_micros,
                row.lead_before,
                row.lead_after,
                row.missing_frames,
                row.se_sounding,
                row.voice_sounding,
                row.bgm_sounding,
                u8::from(row.accepted),
            )?;
            let native = row.native_bgm;
            let overrun =
                native
                    .and_then(|native| native.overrun)
                    .map_or(0, |overrun| match overrun.reason {
                        crate::bgm_output::BgmDeliveryOverrunReason::Capacity => 1,
                        crate::bgm_output::BgmDeliveryOverrunReason::SkippedServiceCredit => 2,
                        crate::bgm_output::BgmDeliveryOverrunReason::ProducerDetached => 3,
                    });
            writeln!(
                out,
                ",{},{},{},{},{},{},{},{}",
                u8::from(native.is_some()),
                native.map_or(0, |native| native.attachment),
                native.map_or(0, |native| native.cut.service_serial),
                native.map_or(0, |native| native.cut.span_serial),
                native.map_or(0, |native| native.consumed_source_frames),
                native.map_or(0, |native| native.queued_frames),
                native.map_or(0, |native| native.staged_batches),
                overrun
            )?;
        }
        out.flush()
    }
}

/// The order statistic at `fraction` of a sorted slice, by the same nearest-rank
/// rule the rest of this crate's reports use. An empty population has none.
fn probe_percentile(sorted: &[u64], fraction: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let last = sorted.len() - 1;
    let rank = (fraction * last as f64).round();
    let index = if rank <= 0.0 {
        0
    } else if rank >= last as f64 {
        last
    } else {
        rank as usize
    };
    sorted.get(index).copied().unwrap_or(0)
}

/// Summarise the probe's rows without reading the file back.
///
/// Kept separate from [`WorkerProbe`] so the distribution this reports can be
/// tested on a constructed population rather than on a live device run.
fn probe_summary(rows: &[ProbeRow], dropped: u64, forgotten: u64) -> Vec<Diagnostic> {
    if rows.is_empty() {
        return vec![Diagnostic {
            code: "audio.worker.probe-blocks",
            detail: "0 block(s) traced".to_owned(),
        }];
    }
    let mut due: Vec<u64> = rows.iter().map(|row| row.due_to_submit_micros).collect();
    due.sort_unstable();
    let mut render: Vec<u64> = rows.iter().map(|row| row.render_micros).collect();
    render.sort_unstable();
    let mut producer: Vec<u64> = rows.iter().map(|row| row.producer_wait_micros).collect();
    producer.sort_unstable();
    let worst = rows
        .iter()
        .max_by_key(|row| row.due_to_submit_micros)
        .copied();
    let voices = rows
        .iter()
        .map(|row| row.se_sounding + row.voice_sounding + row.bgm_sounding)
        .max()
        .unwrap_or(0);
    let mut notes = vec![
        Diagnostic {
            code: "audio.worker.probe-blocks",
            detail: format!(
                "{} block(s) traced, {dropped} dropped past the row bound, {forgotten} tick \
                 stamp(s) forgotten past the tick bound; at most {voices} sounding source(s) in \
                 one block",
                rows.len(),
            ),
        },
        Diagnostic {
            code: "audio.worker.probe-due-to-submit",
            detail: format!(
                "micros p50 {} p95 {} p99 {} max {}",
                probe_percentile(&due, 0.50),
                probe_percentile(&due, 0.95),
                probe_percentile(&due, 0.99),
                due.last().copied().unwrap_or(0),
            ),
        },
        Diagnostic {
            code: "audio.worker.probe-producer-wait",
            detail: format!(
                "micros p50 {} p95 {} p99 {} max {}",
                probe_percentile(&producer, 0.50),
                probe_percentile(&producer, 0.95),
                probe_percentile(&producer, 0.99),
                producer.last().copied().unwrap_or(0),
            ),
        },
        Diagnostic {
            code: "audio.worker.probe-render",
            detail: format!(
                "mixer micros p50 {} p95 {} max {}",
                probe_percentile(&render, 0.50),
                probe_percentile(&render, 0.95),
                render.last().copied().unwrap_or(0),
            ),
        },
    ];
    if let Some(row) = worst {
        notes.push(Diagnostic {
            code: "audio.worker.probe-worst-block",
            detail: format!(
                "tick={} due_to_submit_micros={} producer_wait_micros={} lead_wait_micros={} \
                 wanted_micros={} batch_micros={} \
                 render_micros={} submit_micros={} source_poll_micros={} lead_before={} \
                 missing_frames={}",
                row.tick,
                row.due_to_submit_micros,
                row.producer_wait_micros,
                row.lead_wait_micros,
                row.wanted_micros,
                row.batch_micros,
                row.render_micros,
                row.submit_micros,
                row.source_poll_micros,
                row.lead_before,
                row.missing_frames,
            ),
        });
    }
    notes
}

fn run_worker<S, K>(
    config: ServiceConfig,
    mut source: S,
    mut sink: K,
    shared: &Shared,
    commands: &Receiver<ServiceCommand>,
) -> io::Result<ServiceReport>
where
    S: AudioRequestSource,
    K: BlockSink,
{
    let block_frames = config.block_frames.max(1);
    let lead_frames = (config.lead_blocks.max(1) * block_frames) as u64;
    let prime_frames = (config.prime_blocks * block_frames) as u64;

    let mut timeline = AudioTimeline::try_new(
        config.timeline_rate,
        config.tick_rate_numerator,
        config.tick_rate_denominator,
        block_frames,
    )
    .map_err(clock_error)?;
    // A recording lane is armed by the config switch. An endpoint alone does
    // not arm it: without its sound bus the lane would carry the music alone.
    // No lane armed is the mode off, and then the timeline is exactly the
    // single-laned one.
    let dual_lanes = config.voice_lanes;
    for (lane, armed) in dual_lanes.into_iter().enumerate() {
        if armed {
            timeline.arm_secondary_voice_lane(lane);
        }
    }

    let mut scratch = vec![0i16; block_frames * 2];
    let mut block: Vec<StereoFrame> = vec![[0i16; 2]; block_frames];
    // The block's world-sound share, kept with it until it is accepted.
    let mut felt: Vec<i16> = Vec::with_capacity(block_frames * 2);
    // Each recording lane's scratch and block, allocated only when the lane
    // exists.
    let mut scratch_secondary: [Vec<i16>; RECORDING_LANES] = std::array::from_fn(|lane| {
        if dual_lanes[lane] {
            vec![0i16; block_frames * 2]
        } else {
            Vec::new()
        }
    });
    let mut block_secondary: [Vec<StereoFrame>; RECORDING_LANES] = std::array::from_fn(|lane| {
        if dual_lanes[lane] {
            vec![[0i16; 2]; block_frames]
        } else {
            Vec::new()
        }
    });
    let submit_secondary: [bool; RECORDING_LANES] =
        std::array::from_fn(|lane| dual_lanes[lane] && sink.has_secondary(lane));
    let mut pending: Option<usize> = None;
    let mut pending_bgm_delivery: Option<BgmServiceDelivery> = None;
    let mut pending_tick_batch: Option<TickAudioRequests> = None;
    // The same one-Run lookahead, after its tick controls have been scheduled.
    // Do not fetch another Run until its ordered PCM has been accepted.
    let mut deferred_pcm: Option<BgmCommittedBatch> = None;
    let mut next_producer_serial = 0u64;
    let mut last_tick_state = None;
    let mut ticks: Vec<TickRecord> = Vec::new();
    let mut recoveries: Vec<RecoveryRecord> = Vec::new();
    let mut notes: Vec<Diagnostic> = Vec::new();

    let mut generation = config.generation;
    let mut bgm_attachment = None;
    // When the sound service's physical BGM overrun began.
    let mut bgm_overrun_since: Option<Instant> = None;
    let mut published_through: Option<u64> = None;
    let mut state = ServiceState::Priming;
    let mut effects_completions: Vec<(u64, Sender<()>)> = Vec::new();
    let mut started_device = false;
    let mut end_marked = false;
    let mut drain_started: Option<Instant> = None;
    let mut monotonic_playback = 0u64;
    let mut queued_timeline_frames = 0u64;
    let mut stall_until: Option<Instant> = None;
    let mut stall_spent = false;
    let mut last_stalled_tick: Option<u64> = None;
    let mut source_wait: Option<(u64, Instant, u64)> = None;
    let mut source_wait_notes = 64usize;
    let mut source_finished = false;
    // Said once when requests arrive on a lane with no sound service.
    let mut silent_lane_noted = false;

    if let Some(limit) = config.faults.clamp_queue_device_frames {
        notes.push(Diagnostic {
            code: "audio.service.fault_injected",
            detail: format!("the sink queue was clamped to {limit} device frames"),
        });
    }

    shared.counters.state.store(state.code(), Ordering::Release);

    // Nothing rendered or scheduled yet: the state a snapshot restore starts
    // from at its own tick, whatever this service played before it.
    let pristine = timeline.checkpoint();
    let mut timing = WorkerTiming::new();
    let mut probe = WorkerProbe::from_env(timing.origin);
    let mut se_output_probe = se_output_probe::SeOutputProbe::from_env(generation);
    'outer: loop {
        sink.advance();
        probe.begin_pass();
        // --- control ------------------------------------------------------
        loop {
            match commands.try_recv() {
                Ok(ServiceCommand::Stop) => break 'outer,
                Ok(ServiceCommand::CommitBgm(delivery)) => {
                    let result = apply_committed_bgm(
                        &mut timeline,
                        &delivery.batch,
                        &mut bgm_attachment,
                        shared,
                        &mut notes,
                    );
                    let _ = delivery.complete.send(result);
                }
                Ok(ServiceCommand::DetachBgmDelivery {
                    attachment,
                    cut,
                    complete,
                }) => {
                    let result = timeline.detach_bgm_delivery(attachment, cut);
                    if result.is_ok() {
                        deferred_pcm = None;
                        bgm_attachment = Some(attachment);
                        *shared
                            .bgm_overrun
                            .lock()
                            .unwrap_or_else(|error| error.into_inner()) = timeline
                            .bgm_consumer_inspection()
                            .and_then(|consumer| consumer.overrun);
                    }
                    let _ = complete.send(result);
                }
                Ok(ServiceCommand::RebindBgmDelivery {
                    attachment,
                    cut,
                    iop_frame,
                    complete,
                }) => {
                    let result = if bgm_attachment.is_some_and(|previous| attachment <= previous) {
                        Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "music reattach: stale connection",
                        ))
                    } else {
                        timeline.rebind_bgm_delivery(attachment, cut, iop_frame)
                    };
                    if result.is_ok() {
                        deferred_pcm = None;
                        bgm_attachment = Some(attachment);
                        bgm_overrun_since = None;
                        *shared
                            .bgm_overrun
                            .lock()
                            .unwrap_or_else(|error| error.into_inner()) = None;
                        if notes.len() < 4096 {
                            notes.push(Diagnostic {
                                code: "audio.bgm.delivery_rebound",
                                detail: format!(
                                    "music output reattached as connection {attachment} at service {}",
                                    cut.service_serial
                                ),
                            });
                        }
                    }
                    let _ = complete.send(result);
                }
                Ok(ServiceCommand::EffectsCompleteAfter { tick, complete }) => {
                    effects_completions.push((tick, complete));
                }
                Ok(ServiceCommand::RestoreSnapshot {
                    tick,
                    generation: to,
                    native_bgm,
                    complete,
                }) => {
                    let started = Instant::now();
                    if to <= generation {
                        shared
                            .counters
                            .restores_refused
                            .fetch_add(1, Ordering::Relaxed);
                        let detail = format!(
                            "a snapshot restore at tick {tick} carried generation {to}, which is \
                             not newer than {generation}"
                        );
                        notes.push(Diagnostic {
                            code: "audio.service.restore_refused",
                            detail: detail.clone(),
                        });
                        let _ =
                            complete.send(Err(io::Error::new(io::ErrorKind::InvalidInput, detail)));
                        continue;
                    }
                    let left_tick = timeline.clock().tick();
                    // Everything that can refuse runs before anything changes,
                    // so a refused restore leaves the running service intact.
                    // No tick before `tick` is rendered or replayed: schedules
                    // start empty there, under the new generation.
                    let restarted = tick_to_sample(
                        tick,
                        config.timeline_rate,
                        config.tick_rate_numerator,
                        config.tick_rate_denominator,
                    )
                    .map_err(clock_error)
                    .and_then(|destination| {
                        timeline
                            .restart_from_snapshot(&pristine, tick, native_bgm)
                            .map(|()| destination)
                    });
                    let destination = match restarted {
                        Ok(destination) => destination,
                        Err(error) => {
                            let _ = complete.send(Err(error));
                            continue;
                        }
                    };
                    let gap = match sink
                        .reprime_at(destination)
                        .and_then(|gap| sink.pause().map(|()| gap))
                    {
                        Ok(gap) => gap,
                        Err(error) => {
                            let detail = error.to_string();
                            let _ = complete.send(Err(error));
                            return Err(io::Error::other(detail));
                        }
                    };
                    shared.host.clear_output();
                    shared.host.mode.store(0, Ordering::Release);
                    // The restored sound service's next batch continues its cut.
                    bgm_attachment = native_bgm.map(|(attachment, _)| attachment);
                    deferred_pcm = None;
                    bgm_overrun_since = None;
                    *shared
                        .bgm_overrun
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = None;
                    if let Some(delivery) = pending_bgm_delivery.take() {
                        let result = if bgm_attachment.is_some() {
                            apply_committed_bgm(
                                &mut timeline,
                                &delivery.batch,
                                &mut bgm_attachment,
                                shared,
                                &mut notes,
                            )
                        } else {
                            Ok(discarded_bgm_receipt(&delivery.batch))
                        };
                        let _ = delivery.complete.send(result);
                    }
                    if pending_tick_batch
                        .as_ref()
                        .is_some_and(|batch| batch.generation < to)
                    {
                        pending_tick_batch = None;
                    }
                    // The abandoned timeline's requests describe a history
                    // this generation never had.
                    last_tick_state = None;
                    generation = to;
                    published_through = None;
                    pending = None;
                    monotonic_playback = 0;
                    started_device = false;
                    end_marked = false;
                    drain_started = None;
                    source_wait = None;
                    last_stalled_tick = None;
                    state = ServiceState::Paused;
                    shared.counters.state.store(state.code(), Ordering::Release);
                    let gap_frames = gap
                        .timeline_sample_resumed_at
                        .abs_diff(gap.timeline_sample_left);
                    shared
                        .counters
                        .snapshot_restores
                        .fetch_add(1, Ordering::Relaxed);
                    shared
                        .counters
                        .restore_gap_frames
                        .fetch_add(gap_frames, Ordering::Relaxed);
                    let micros = started.elapsed().as_micros();
                    notes.push(Diagnostic {
                        code: "audio.service.snapshot_restored",
                        detail: format!(
                            "re-primed at tick {tick} (left at tick {left_tick}, {gap_frames} \
                             gap frames, {micros} us) under generation {to} with no history; \
                             music {}",
                            native_bgm.map_or_else(
                                || "absent".to_owned(),
                                |(attachment, cut)| format!(
                                    "connection {attachment} after service {} span {}",
                                    cut.service_serial, cut.span_serial
                                ),
                            ),
                        ),
                    });
                    publish_clock(
                        &config,
                        shared,
                        &sink,
                        generation,
                        state,
                        &mut monotonic_playback,
                    );
                    let _ = complete.send(Ok(()));
                }
                Ok(ServiceCommand::Pause) => {
                    if !matches!(state, ServiceState::Paused | ServiceState::Stopped) {
                        sink.pause()?;
                        state = ServiceState::Paused;
                        // A user pause is not a stalled endpoint. Resume
                        // starts a fresh bounded wait for the same final sample.
                        drain_started = None;
                    }
                }
                Ok(ServiceCommand::Resume) => {
                    if matches!(state, ServiceState::Paused) {
                        if started_device {
                            sink.start()?;
                        }
                        state = if started_device {
                            ServiceState::Running
                        } else {
                            ServiceState::Priming
                        };
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'outer,
            }
        }
        shared.counters.state.store(state.code(), Ordering::Release);

        // The last render may have made room. Preserve service order ahead
        // of both channels without submitting this Run's requests twice.
        if let Some(batch) = &deferred_pcm
            && !timeline.bgm_admission_waits_for_render(batch)
        {
            apply_committed_bgm(
                &mut timeline,
                batch,
                &mut bgm_attachment,
                shared,
                &mut notes,
            )?;
            deferred_pcm = None;
        }

        // Fixed-EE source batches use an independent bounded lane. Poll it
        // even while paused.
        // One fixed delivery per pass lets the ordinary batch it waits for
        // arrive before later deliveries fill the bounded reorder reservation.
        let mut draining_predecessor = false;
        if let Some(delivery) = pending_bgm_delivery
            .take()
            .or_else(|| source.next_bgm_service())
        {
            // Fixed credits are FIFO, but can overtake previously published
            // Runs on the other channel. Keep the first such credit in its
            // transport reservation. Otherwise later sound blocks can fill
            // all eight slots before the missing Run can make any renderable.
            let next_credit =
                if delivery.batch.sound_output.is_some() && timeline.native_sound_delivery() {
                    timeline
                        .bgm_consumer_probe()
                        .filter(|consumer| {
                            consumer.overrun.is_none()
                                && consumer.attachment == delivery.batch.session_generation
                        })
                        .and_then(|consumer| consumer.cut.service_serial.checked_add(1))
                } else {
                    None
                };
            let waiting_for_run = !source_finished
                && next_credit.is_some_and(|next| delivery.batch.service_serial > next);
            if waiting_for_run || timeline.bgm_admission_waits_for_render(&delivery.batch) {
                // Only free space for the next in-order credit. A fixed
                // delivery waiting on a missing Run must never drive a hold.
                draining_predecessor = next_credit == Some(delivery.batch.service_serial)
                    && shared.host.waiting_publishers.load(Ordering::Acquire) != 0;
                pending_bgm_delivery = Some(delivery);
            } else {
                let result = apply_committed_bgm(
                    &mut timeline,
                    &delivery.batch,
                    &mut bgm_attachment,
                    shared,
                    &mut notes,
                );
                let _ = delivery.complete.send(result);
            }
        }

        // A lane fed by the sound service cannot fall back to a silent BGM
        // bus after physical delivery was detached: its render waits for
        // the host's explicit rebind (RebindBgmDelivery). Stop the worker at
        // that fault only when no rebind follows in time.
        if timeline.native_sound_delivery()
            && let Some(overrun) = timeline
                .bgm_consumer_probe()
                .and_then(|value| value.overrun)
        {
            let since = *bgm_overrun_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= config.bgm_rebind_wait {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    format!(
                        "sound output stopped: {:?} at service {} ({} spans, {} PCM bytes), not reattached within {:.1} s",
                        overrun.reason,
                        overrun.service_serial,
                        overrun.attempted_spans,
                        overrun.attempted_pcm_bytes,
                        config.bgm_rebind_wait.as_secs_f32(),
                    ),
                ));
            }
        } else {
            bgm_overrun_since = None;
        }

        // --- device loss --------------------------------------------------
        if let Some(cause) = sink.poll_loss() {
            let paused = state == ServiceState::Paused;
            state = ServiceState::Recovering;
            shared.counters.state.store(state.code(), Ordering::Release);
            let gap = sink.recover(cause)?;
            // Native PCM is committed in order. A long reopen must not render
            // past the available credits, or replay blocks already consumed.
            // A paused session likewise advances no ticks during the outage.
            let resume_sample = if paused || timeline.native_bgm_delivery() {
                tick_to_sample(
                    timeline.clock().tick(),
                    config.timeline_rate,
                    config.tick_rate_numerator,
                    config.tick_rate_denominator,
                )
                .map_err(clock_error)?
            } else {
                shared.host.logical_sample(gap.timeline_sample_resumed_at)
            };
            let destination = sample_to_tick(&config, resume_sample);
            if resume_sample != gap.timeline_sample_resumed_at {
                sink.reprime_at(resume_sample)?;
            }
            shared.host.clear_output();
            let skipped = replay_silently(
                &config,
                shared,
                &mut timeline,
                &mut scratch,
                destination,
                &mut ticks,
                generation,
            )?;
            shared.counters.device_gaps.fetch_add(1, Ordering::Relaxed);
            shared.counters.device_gap_frames.fetch_add(
                gap.timeline_sample_resumed_at
                    .saturating_sub(gap.timeline_sample_left),
                Ordering::Relaxed,
            );
            recoveries.push(RecoveryRecord {
                cause: cause.label(),
                gap,
                skipped_ticks: skipped,
            });
            pending = None;
            started_device = false;
            end_marked = false;
            drain_started = None;
            source_wait = None;
            state = if paused {
                ServiceState::Paused
            } else {
                ServiceState::Priming
            };
            shared.counters.state.store(state.code(), Ordering::Release);
        }

        timing.mark(
            WorkerTiming::CONTROL,
            timeline.clock().tick(),
            sink.cursor()
                .saturating_sub(sink.consumed_timeline_sample()),
        );

        // --- requests ------------------------------------------------------
        if !source_finished && deferred_pcm.is_none() {
            let ceiling = timeline.clock().tick() + config.lead_blocks.max(1) as u64;
            let mut ran_out = false;
            let mut staged = Vec::new();
            let native_hungry = !matches!(state, ServiceState::Paused)
                && timeline.native_bgm_delivery()
                && !timeline.native_bgm_ready_for_render();
            while published_through.is_none_or(|through| through < ceiling) || native_hungry {
                let poll_started = probe.on().then(Instant::now);
                let taken = pending_tick_batch.take().or_else(|| source.next_tick());
                if let Some(started) = poll_started {
                    probe.add_source_poll(started.elapsed().as_micros() as u64);
                }
                let Some(batch) = taken else {
                    ran_out = true;
                    break;
                };
                probe.note_arrival(batch.tick);
                if batch.generation != generation {
                    shared
                        .counters
                        .stale_batches_refused
                        .fetch_add(1, Ordering::Relaxed);
                    shared
                        .counters
                        .stale_requests_refused
                        .fetch_add(batch.requests.len() as u64, Ordering::Relaxed);
                    continue;
                }
                if published_through.is_some_and(|through| through >= ceiling)
                    && !native_ordinary_admission_fits(&timeline, &batch, REQUEST_LOOKAHEAD_LIMIT)
                {
                    // Keep the entire ordinary envelope for its usual EE
                    // ceiling. Detach only physical BGM rather than grow the
                    // causal SE/voice queues or deadlock their eventual resume.
                    if let Some(consumer) = timeline.bgm_consumer_probe() {
                        timeline.detach_bgm_delivery(consumer.attachment, consumer.cut)?;
                        *shared
                            .bgm_overrun
                            .lock()
                            .unwrap_or_else(|error| error.into_inner()) = timeline
                            .bgm_consumer_probe()
                            .and_then(|consumer| consumer.overrun);
                        if notes.len() < 4096 {
                            notes.push(Diagnostic {
                                code: "audio.bgm.delivery_overrun",
                                detail: format!("music output detached before tick {}: {REQUEST_LOOKAHEAD_LIMIT}-item SE/voice hold queue full", batch.tick),
                            });
                        }
                    }
                    pending_tick_batch = Some(batch);
                    break;
                }
                let mut defer_pcm = false;
                if let BgmDispatch::NativeCommitted(committed) = &batch.bgm_dispatch
                    && timeline.bgm_admission_waits_for_render(committed)
                {
                    // A renderable older sound block can serve the due Run.
                    // Keeping its controls behind PCM capacity would force a
                    // hold, which freezes the clock that admits more pictures.
                    // Never advance for a missing credit or a future Run.
                    defer_pcm = timeline.native_sound_delivery()
                        && committed.sound_output.is_some()
                        && committed.ee_tick == batch.tick
                        && (batch.tick == timeline.clock().tick()
                            || (published_through.is_none()
                                && timeline.clock().tick().checked_add(1) == Some(batch.tick)))
                        && timeline.bgm_consumer_probe().is_some_and(|consumer| {
                            consumer.cut.service_serial.checked_add(1)
                                == Some(committed.service_serial)
                        });
                    if !defer_pcm {
                        pending_tick_batch = Some(batch);
                        break;
                    }
                }
                if published_through.is_none()
                    && let BgmDispatch::NativeCommitted(native) = &batch.bgm_dispatch
                    && native.sound_output.is_some()
                    && native.ee_tick == batch.tick
                {
                    let offset = timeline.start_native_tick(batch.tick)?;
                    if offset != 0 {
                        shared
                            .host
                            .output
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .first_block = Some((sink.cursor(), offset));
                    }
                }
                // The published tick never moves back: an out-of-order batch
                // is a late request, not a rewind.
                published_through =
                    Some(published_through.map_or(batch.tick, |through| through.max(batch.tick)));
                let native = matches!(&batch.bgm_dispatch, BgmDispatch::NativeCommitted(_));
                staged.push((batch, defer_pcm));
                if native {
                    // Sound-driver PCM has its own bounded ready queue. Render its
                    // kept frames between batches; ordinary lookahead
                    // must not fill that queue before its first render.
                    break;
                }
            }
            // "Finished" is a statement about arrivals, not about the queue a
            // producer already filled: the source is only done once it has
            // both said so *and* handed over everything it holds. Closing a
            // channel with a hundred Runs still in it must not lose them.
            if ran_out && source.finished() {
                source_finished = true;
            }
            for (batch, defer_pcm) in staged {
                match &batch.bgm_dispatch {
                    BgmDispatch::LegacyRequests if timeline.native_bgm_delivery() => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "legacy music requests while music service active",
                        ));
                    }
                    BgmDispatch::LegacyRequests => {}
                    BgmDispatch::NativeCommitted(_) if defer_pcm => {}
                    BgmDispatch::NativeCommitted(committed) => {
                        apply_committed_bgm(
                            &mut timeline,
                            committed,
                            &mut bgm_attachment,
                            shared,
                            &mut notes,
                        )?;
                    }
                }
                submit_batch_state(&mut timeline, &mut last_tick_state, &batch);
                timeline.submit_kh2_sounds(batch.tick, &batch.kh2_sounds, &batch.kh2_voices);
                if !silent_lane_noted
                    && !batch.requests.is_empty()
                    && !timeline.native_bgm_delivery()
                {
                    silent_lane_noted = true;
                    notes.push(Diagnostic {
                        code: "audio.sound.no_service",
                        detail: "sound requests dropped: no sound service".to_owned(),
                    });
                }
                // The sound service acts on these itself. The schedules only
                // record them, and render drops them at their tick.
                for request in batch.requests {
                    let producer = VoiceProducerStamp {
                        tick: request.tick,
                        order: request.order,
                        generation: batch.generation,
                        serial: next_producer_serial,
                    };
                    next_producer_serial = next_producer_serial.saturating_add(1);
                    se_output_probe.request("received", &request, timeline.clock().tick());
                    submit_admitted(
                        &mut timeline,
                        shared,
                        request,
                        producer,
                        &mut se_output_probe,
                    );
                }
                if defer_pcm && let BgmDispatch::NativeCommitted(committed) = batch.bgm_dispatch {
                    deferred_pcm = Some(committed);
                }
            }
        }

        // The ordinary publisher can close with fixed-EE deliveries still
        // queued. Keep one bounded lookahead instead of treating the lack of
        // ordinary batches as the end of the sound service's output.
        if source_finished && pending_bgm_delivery.is_none() {
            pending_bgm_delivery = source.next_bgm_service();
        }
        timing.mark(
            WorkerTiming::REQUESTS,
            timeline.clock().tick(),
            sink.cursor()
                .saturating_sub(sink.consumed_timeline_sample()),
        );
        // --- the kept block -------------------------------------------------
        if matches!(state, ServiceState::Paused) {
            publish_clock(
                &config,
                shared,
                &sink,
                generation,
                state,
                &mut monotonic_playback,
            );
            thread::sleep(config.poll_interval);
            timing.mark(
                WorkerTiming::IDLE,
                timeline.clock().tick(),
                sink.cursor()
                    .saturating_sub(sink.consumed_timeline_sample()),
            );
            continue;
        }

        if let Some(frames) = pending {
            let felt_start = sink.cursor();
            let submitted = sink.submit(sink.generation(), &block[..frames])?;
            if submitted.accepted() {
                write_felt(shared, sink.generation(), felt_start, &felt);
                for (lane, (pcm, submit)) in
                    block_secondary.iter().zip(submit_secondary).enumerate()
                {
                    if submit {
                        sink.submit_secondary(lane, sink.generation(), &pcm[..frames])?;
                    }
                }
                queued_timeline_frames += submitted.timeline_frames as u64;
                account_submit(shared, submitted);
                pending = None;
            } else {
                shared
                    .counters
                    .backpressure_retries
                    .fetch_add(1, Ordering::Relaxed);
                publish_clock(
                    &config,
                    shared,
                    &sink,
                    generation,
                    state,
                    &mut monotonic_playback,
                );
                thread::sleep(config.poll_interval);
                timing.mark(
                    WorkerTiming::IDLE,
                    timeline.clock().tick(),
                    sink.cursor()
                        .saturating_sub(sink.consumed_timeline_sample()),
                );
                continue;
            }
        }

        // --- render --------------------------------------------------------
        let mut progressed = false;
        let mut idle = false;
        loop {
            if let Some(until) = stall_until {
                if Instant::now() < until {
                    idle = true;
                    break;
                }
                stall_until = None;
                stall_spent = true;
            }
            let tick = timeline.clock().tick();
            if let Some(listener) = sink.listener_control() {
                timeline.set_speaker_mode(listener.settings().speaker_mode);
                timeline.set_mix_gains(listener.mix());
            }
            probe.note_wanted(tick);
            let host_hold_mode = shared.host.effective_mode();
            // Before the first ordinary publication, accepted source sound
            // is the startup hold. It must be allowed to prime and then drain
            // at the existing bounded device lead during host preparation.
            // Every block still requires complete credited PCM below; this
            // neither grants an IOP credit nor advances the published EE tick.
            // The first ordinary publication ends this automatic startup hold.
            let source_startup_hold =
                published_through.is_none() && timeline.native_sound_delivery();
            // A split music block can need more slots than one render freed.
            // Drain only until the due Run's PCM or its predecessor fits.
            // Waiting for another Run here can deadlock the publisher.
            let draining_for_run = (deferred_pcm.is_some() || draining_predecessor)
                && published_through.is_none_or(|through| through < tick);
            // At EOF, drain only the already credited final PCM without
            // creating another ordinary tick. A tick that was never published
            // is handled as incomplete sound output below.
            let source_terminal_hold = source_finished
                && timeline.native_sound_delivery()
                && published_through.is_none_or(|through| through < tick);
            let host_hold = source_startup_hold
                || source_terminal_hold
                || draining_for_run
                || ((started_device || timeline.native_sound_delivery())
                    && host_hold_mode != 0
                    && published_through.is_none_or(|through| through < tick));
            if published_through.is_none_or(|through| through < tick) && !host_hold {
                let lead = sink
                    .cursor()
                    .saturating_sub(sink.consumed_timeline_sample());
                // A lean queue at an unpublished tick opens a wait. It is not
                // yet a stall: the simulation is wall-paced at 60 Hz and the
                // device's queue depth is whatever the last host hold left
                // (the live-hold reserve is one callback plus one block), so
                // after a load or a field entry the queue routinely dips
                // under one block between two on-time publications. The wait
                // is judged when it ends (`producer_wait_stalled`).
                if !source_finished
                    && started_device
                    && lead < block_frames as u64
                    && last_stalled_tick != Some(tick)
                {
                    last_stalled_tick = Some(tick);
                    source_wait = Some((tick, Instant::now(), sink.totals().missing_frames));
                }
                idle = true;
                break;
            }
            if let Some((waited_tick, started, missing_before)) = source_wait.take() {
                let missing_now = sink.totals().missing_frames;
                if producer_wait_stalled(missing_before, missing_now) {
                    shared
                        .counters
                        .producer_stalls
                        .fetch_add(1, Ordering::Relaxed);
                }
                if source_wait_notes > 0 {
                    source_wait_notes -= 1;
                    notes.push(Diagnostic {
                        code: "audio.worker.source-wait",
                        detail: format!(
                            "tick={waited_tick} micros={} missing_frames={} since_start_micros={}",
                            started.elapsed().as_micros(),
                            missing_now.saturating_sub(missing_before),
                            timing.origin.elapsed().as_micros(),
                        ),
                    });
                }
            }
            let lead = sink
                .cursor()
                .saturating_sub(sink.consumed_timeline_sample());
            // Finishing admission belongs to the ordinary lead budget. Don't
            // wait for several callbacks to run the queue down to a live hold.
            let bound = if started_device && host_hold && !draining_for_run {
                // Held PCM advances sound while picture time is stopped.
                // Explicit preparation and automatic source startup keep the
                // prime reserve for bursty delivery. An explicit live
                // hold still uses the callback reserve, including at startup.
                // Live work cannot queue a startup-sized pause after the hold
                // ends.
                // Both paths consume only committed PCM within the lead bound.
                let callback_frames = u64::try_from(
                    (u128::from(sink.frames_per_callback()) * u128::from(config.timeline_rate))
                        .div_ceil(u128::from(sink.device_rate().max(1))),
                )
                .unwrap_or(u64::MAX);
                let reserve = callback_frames
                    .max(block_frames as u64)
                    .saturating_add(block_frames as u64);
                lead_frames.min(
                    if timeline.native_bgm_delivery()
                        && (host_hold_mode == HostAudioState::PREPARATION
                            || (source_startup_hold && host_hold_mode == 0))
                    {
                        reserve.max(prime_frames)
                    } else {
                        reserve
                    },
                )
            } else if started_device {
                lead_frames
            } else {
                // Even zero requested prime must queue real committed PCM
                // before starting a callback that can consume it.
                prime_frames.max(block_frames as u64)
            };
            if lead >= bound {
                idle = true;
                break;
            }
            if (!source_finished || timeline.native_sound_delivery())
                && !timeline.native_bgm_ready_for_render()
            {
                if source_finished
                    && timeline.native_sound_delivery()
                    && pending_bgm_delivery.is_none()
                    && pending_tick_batch.is_none()
                    && (timeline.native_sound_delivery_pending()
                        || published_through.is_some_and(|through| tick <= through))
                {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!(
                            "sound ended mid-block at EE tick {tick} (published through {published_through:?})",
                        ),
                    ));
                }
                // Wait for already-produced ordered PCM rather than insert a
                // zero BGM block while an active source's delivery is pending.
                // No EE/IOP work, voice frame or source sample advances here.
                idle = true;
                break;
            }
            // Once only: the stall is spent when its span elapses, and the
            // producer must then be allowed past the tick it stopped on.
            if config.faults.stall_after_tick == Some(tick) && !stall_spent {
                let micros = config.faults.stall_blocks.saturating_mul(
                    (block_frames as u64 * 1_000_000) / u64::from(config.timeline_rate.max(1)),
                );
                stall_until = Some(Instant::now() + Duration::from_micros(micros));
                shared
                    .counters
                    .injected_faults
                    .fetch_add(1, Ordering::Relaxed);
                idle = true;
                break;
            }
            let render_start_micros = if probe.on() { probe.micros() } else { 0 };
            let render_started = probe.on().then(Instant::now);
            // Only an armed lane has a scratch block.
            let second: LaneBlocks<'_> = scratch_secondary
                .each_mut()
                .map(|lane| (!lane.is_empty()).then_some(lane.as_mut_slice()));
            let rendered = if host_hold {
                let result = timeline.render_host_hold_dual(&mut scratch, second);
                if let Ok(report) = &result {
                    shared
                        .host
                        .record(sink.cursor(), report.frames as u64, report.bgm);
                }
                result
            } else {
                timeline.render_tick_dual(&mut scratch, second)
            };
            let report = match rendered {
                Ok(report) => report,
                Err(error) => {
                    // Preserve the bounded trace even when this render fails.
                    // This does not retry, pad, skip or weaken the source guard.
                    let error = if error.kind() == io::ErrorKind::WouldBlock {
                        io::Error::new(
                            error.kind(),
                            format!(
                                "{error}; audio_tick={tick} host_hold={host_hold} \
                             published_through={published_through:?} native_ready={} \
                             native_sound={} native_consumer={:?}",
                                timeline.native_bgm_ready_for_render(),
                                timeline.native_sound_delivery(),
                                timeline.bgm_consumer_probe(),
                            ),
                        )
                    } else {
                        error
                    };
                    probe.finish(&mut notes);
                    return Err(error);
                }
            };
            let render_micros = render_started
                .map(|started| started.elapsed().as_micros() as u64)
                .unwrap_or(0);
            timing.mark(
                WorkerTiming::RENDER,
                tick,
                sink.cursor()
                    .saturating_sub(sink.consumed_timeline_sample()),
            );
            shared
                .counters
                .blocks_rendered
                .fetch_add(1, Ordering::Relaxed);
            account_block(shared, &report);
            copy_block(&scratch, report.frames, &mut block);
            felt.clear();
            felt.extend_from_slice(timeline.felt_share());
            for ((lane_scratch, lane_block), submit) in scratch_secondary
                .iter()
                .zip(&mut block_secondary)
                .zip(submit_secondary)
            {
                if submit {
                    // Retain every mix before attempting submission: if lane 1
                    // refuses this tick, its retry must send this same
                    // recording-lane PCM.
                    copy_block(lane_scratch, report.frames, lane_block);
                }
            }
            let reading = publish_clock(
                &config,
                shared,
                &sink,
                generation,
                state,
                &mut monotonic_playback,
            );
            record_tick(&config, &mut ticks, &report, generation, false, reading);
            let lead_before = sink
                .cursor()
                .saturating_sub(sink.consumed_timeline_sample());
            let submit_started = probe.on().then(Instant::now);
            let felt_start = sink.cursor();
            let submitted = sink.submit(sink.generation(), &block[..report.frames])?;
            se_output_probe.output(
                &report,
                submitted.accepted(),
                sink.consumed_timeline_sample(),
            );
            let submit_micros = submit_started
                .map(|started| started.elapsed().as_micros() as u64)
                .unwrap_or(0);
            timing.mark(
                WorkerTiming::SUBMIT,
                tick,
                sink.cursor()
                    .saturating_sub(sink.consumed_timeline_sample()),
            );
            probe.record(
                &report,
                render_start_micros,
                render_micros,
                submit_micros,
                lead_before,
                sink.cursor()
                    .saturating_sub(sink.consumed_timeline_sample()),
                sink.totals().missing_frames,
                submitted.accepted(),
                || timeline.bgm_consumer_probe(),
            );
            if submitted.accepted() {
                write_felt(shared, sink.generation(), felt_start, &felt);
                for (lane, (pcm, submit)) in
                    block_secondary.iter().zip(submit_secondary).enumerate()
                {
                    if submit {
                        // A follower: its result never changes lane 1's flow.
                        sink.submit_secondary(lane, sink.generation(), &pcm[..report.frames])?;
                    }
                }
                queued_timeline_frames += submitted.timeline_frames as u64;
                account_submit(shared, submitted);
                progressed = true;
            } else {
                pending = Some(report.frames);
                shared
                    .counters
                    .backpressure_retries
                    .fetch_add(1, Ordering::Relaxed);
                break;
            }
            timing.mark(
                WorkerTiming::CHECKPOINT,
                tick,
                sink.cursor()
                    .saturating_sub(sink.consumed_timeline_sample()),
            );
            // Recheck both channels before spending another native block on
            // a hold. Progress skips the idle sleep at the end of this pass.
            if timeline.native_sound_delivery()
                && (deferred_pcm.is_some()
                    || draining_predecessor
                    || pending_tick_batch.is_some()
                    || published_through == Some(tick))
            {
                break;
            }
        }

        let source_rendered = source_finished
            && published_through.is_none_or(|through| timeline.clock().tick() > through)
            && pending_bgm_delivery.is_none()
            && !timeline.native_sound_delivery_pending();
        let lead = sink
            .cursor()
            .saturating_sub(sink.consumed_timeline_sample());
        // Start only after accepted PCM exists. Finishing a short source says
        // there are no more requests, not that any of them has been rendered
        // and queued.
        if !started_device
            && !matches!(state, ServiceState::Paused)
            && lead > 0
            && (lead >= prime_frames || pending.is_some() || source_rendered)
        {
            sink.start()?;
            started_device = true;
            state = ServiceState::Running;
            shared.counters.state.store(state.code(), Ordering::Release);
        }
        if !started_device && lead == 0 && pending.is_some() {
            return Err(io::Error::other(
                "audio queue cannot hold one timeline block",
            ));
        }
        timing.mark(WorkerTiming::DEVICE_START, timeline.clock().tick(), lead);

        timeline.observe_device_underruns(sink.totals().missing_frames);
        publish_clock(
            &config,
            shared,
            &sink,
            generation,
            state,
            &mut monotonic_playback,
        );
        notes.extend(timeline.take_reports());
        notes.extend(sink.take_reports());
        notes.truncate(4_096);

        // This confirms the tick has been rendered. Waiting for the device to
        // drain happens separately when the publication stream closes.
        if pending.is_none() {
            effects_completions.retain(|(tick, complete)| {
                if timeline.clock().tick() > *tick {
                    let _ = complete.send(());
                    false
                } else {
                    true
                }
            });
        }

        if config.stop_when_source_finishes
            && shared.host.effective_mode() == 0
            && !matches!(state, ServiceState::Paused)
            && source_rendered
            && pending.is_none()
        {
            if !started_device {
                // An empty source never opens a running stream.
                break;
            }
            let started = drain_started.get_or_insert_with(Instant::now);
            if !end_marked {
                end_marked = sink.finish()?;
            }
            if end_marked && sink.drained()? {
                break;
            }
            if started.elapsed() >= Duration::from_secs(5) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "audio final sample did not drain within five seconds",
                ));
            }
        }
        if idle || !progressed {
            thread::sleep(config.poll_interval);
        }
        timing.mark(
            WorkerTiming::IDLE,
            timeline.clock().tick(),
            sink.cursor()
                .saturating_sub(sink.consumed_timeline_sample()),
        );
    }

    timing.finish(&mut notes);
    probe.finish(&mut notes);

    let _ = sink.pause();
    let final_clock = publish_clock(
        &config,
        shared,
        &sink,
        generation,
        ServiceState::Stopped,
        &mut monotonic_playback,
    );
    shared
        .counters
        .state
        .store(ServiceState::Stopped.code(), Ordering::Release);
    let totals = sink.totals();
    shared
        .counters
        .device_underrun_frames
        .store(totals.missing_frames, Ordering::Relaxed);
    shared
        .counters
        .device_underrun_chunks
        .store(totals.underrun_chunks, Ordering::Relaxed);
    Ok(ServiceReport {
        state: ServiceState::Stopped,
        diagnostics: shared.counters.snapshot(),
        totals,
        device: sink.describe(),
        device_rate: sink.device_rate(),
        timeline_rate: config.timeline_rate,
        block_frames,
        lead_blocks: config.lead_blocks,
        prime_blocks: config.prime_blocks,
        queued_timeline_frames,
        final_generation: generation,
        final_positions: timeline.positions(),
        final_bgm_consumer: timeline.bgm_consumer_inspection(),
        ticks,
        recoveries,
        notes,
        final_clock,
    })
}

fn submit_request(
    timeline: &mut AudioTimeline,
    shared: &Shared,
    request: &TickAudioRequest,
    producer: VoiceProducerStamp,
) {
    match &request.kind {
        AudioRequestKind::Se(command) => {
            if timeline
                .submit_se_stamped(
                    ScheduledRequest {
                        tick: request.tick,
                        order: request.order,
                        request: command.clone(),
                    },
                    producer,
                )
                .is_some()
            {
                shared.counters.late_se.fetch_add(1, Ordering::Relaxed);
            }
        }
        AudioRequestKind::Voice(command) => {
            if timeline
                .submit_voice_stamped(
                    ScheduledVoice {
                        tick: request.tick,
                        order: request.order,
                        request: *command,
                    },
                    producer,
                )
                .is_some()
            {
                shared.counters.late_voice.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

fn account_block(shared: &Shared, report: &BlockReport) {
    shared
        .counters
        .mix_clipped_samples
        .fetch_add(report.mix.clipped as u64, Ordering::Relaxed);
}

fn account_submit(shared: &Shared, submitted: SinkSubmit) {
    shared
        .counters
        .blocks_submitted
        .fetch_add(1, Ordering::Relaxed);
    shared
        .counters
        .timeline_frames_submitted
        .fetch_add(submitted.timeline_frames as u64, Ordering::Relaxed);
    shared
        .counters
        .converter_clipped_samples
        .fetch_add(submitted.clipped as u64, Ordering::Relaxed);
}

fn copy_block(scratch: &[i16], frames: usize, block: &mut [StereoFrame]) {
    for (frame, pair) in block[..frames]
        .iter_mut()
        .zip(scratch[..frames * 2].as_chunks::<2>().0)
    {
        *frame = *pair;
    }
}

fn record_tick(
    config: &ServiceConfig,
    ticks: &mut Vec<TickRecord>,
    report: &BlockReport,
    generation: u64,
    silent_replay: bool,
    clock: AudioClockReading,
) {
    if ticks.len() >= config.tick_record_limit {
        return;
    }
    ticks.push(TickRecord {
        tick: report.tick,
        generation,
        start_sample: report.start_sample,
        frames: report.frames,
        se_rms: report.se.rms(),
        voice_rms: report.voice.rms(),
        bgm_rms: report.bgm.rms(),
        mix_rms: report.mix.rms(),
        mix_peak: report.mix.peak,
        clipped: report.mix.clipped,
        silent_replay,
        clock,
    });
}

/// Map a timeline sample onto the tick that holds it.
fn sample_to_tick(config: &ServiceConfig, sample: u64) -> u64 {
    let numerator = u128::from(sample) * u128::from(config.tick_rate_numerator.max(1));
    let denominator =
        u128::from(config.timeline_rate.max(1)) * u128::from(config.tick_rate_denominator.max(1));
    u64::try_from(numerator / denominator.max(1)).unwrap_or(u64::MAX)
}

/// Render ticks up to `destination` without submitting any of them.
///
/// This is how a device-loss recovery reaches the resumed state: the delivered
/// PCM and the schedules must be where an uninterrupted run would have left
/// them, and only rendering puts them there. Nothing produced here reaches a
/// device.
fn replay_silently(
    config: &ServiceConfig,
    shared: &Shared,
    timeline: &mut AudioTimeline,
    scratch: &mut [i16],
    destination: u64,
    ticks: &mut Vec<TickRecord>,
    generation: u64,
) -> io::Result<u64> {
    let mut replayed = 0u64;
    while timeline.clock().tick() < destination {
        if replayed >= MAX_RECOVERY_TICKS {
            return Err(io::Error::other("device-loss recovery exceeds tick limit"));
        }
        let report = timeline.render_tick(scratch)?;
        account_block(shared, &report);
        shared
            .counters
            .blocks_replayed_silently
            .fetch_add(1, Ordering::Relaxed);
        record_tick(
            config,
            ticks,
            &report,
            generation,
            true,
            AudioClockReading::default(),
        );
        replayed += 1;
    }
    Ok(replayed)
}

/// Whether a finished wait for an unpublished ordinary tick was a producer
/// stall: the device ran short (`missing_frames` rose) while the worker had
/// nothing it was allowed to render. A wait that ended with every callback
/// still served is the normal lean-queue case and is not counted.
fn producer_wait_stalled(missing_before: u64, missing_now: u64) -> bool {
    missing_now > missing_before
}

/// Hand an accepted block's world-sound share to the haptic tap.
fn write_felt(shared: &Shared, generation: u64, start: u64, felt: &[i16]) {
    if !felt.is_empty() {
        crate::haptic_tap::HapticTap::shared().write(shared.haptic_owner, generation, start, felt);
    }
}

fn publish_clock<K: BlockSink>(
    config: &ServiceConfig,
    shared: &Shared,
    sink: &K,
    generation: u64,
    state: ServiceState,
    monotonic: &mut u64,
) -> AudioClockReading {
    let (anchor, delay_micros) = sink.playback_anchor();
    let consumed = sink.consumed_timeline_sample();
    let delay_frames =
        u64::try_from(u128::from(delay_micros) * u128::from(config.timeline_rate) / 1_000_000u128)
            .unwrap_or(0);
    // Held spans long behind every reading collapse into one count, so the
    // translation below stays short however many holds a session has had.
    shared.host.fold_output_before(
        anchor
            .saturating_sub(delay_frames)
            .saturating_sub(u64::from(config.timeline_rate) * HOST_OUTPUT_FOLD_SECONDS),
    );
    // A jittering delay estimate must not make the published position go
    // backwards inside a generation: picture selection would show an older tick
    // than it already had. The reading is clamped, and the clamp is part of the
    // uncertainty stated below, not a correction hidden from it.
    let playback = shared
        .host
        .logical_sample(anchor.saturating_sub(delay_frames))
        .max(*monotonic);
    *monotonic = playback;
    crate::haptic_tap::HapticTap::shared().playhead(
        shared.haptic_owner,
        sink.generation(),
        anchor.saturating_sub(delay_frames),
        matches!(state, ServiceState::Running),
        config.timeline_rate,
    );
    let callback_device_frames = sink.frames_per_callback();
    let callback_timeline_frames = if sink.device_rate() == 0 {
        0
    } else {
        u64::try_from(
            u128::from(callback_device_frames) * u128::from(config.timeline_rate)
                / u128::from(sink.device_rate()),
        )
        .unwrap_or(0)
    };
    let tick = sample_to_tick(config, playback);
    let start = tick_to_sample(
        tick,
        config.timeline_rate,
        config.tick_rate_numerator,
        config.tick_rate_denominator,
    )
    .unwrap_or(playback);
    let next = tick_to_sample(
        tick + 1,
        config.timeline_rate,
        config.tick_rate_numerator,
        config.tick_rate_denominator,
    )
    .unwrap_or(start + 1);
    let span = next.saturating_sub(start).max(1);
    let reading = AudioClockReading {
        generation,
        consumed_sample: shared.host.logical_sample(consumed),
        playback_sample: playback,
        tick,
        tick_fraction: (playback.saturating_sub(start) as f32) / span as f32,
        uncertainty_frames: callback_timeline_frames + config.block_frames.max(1) as u64,
        lead_frames: sink.cursor().saturating_sub(consumed),
        playback_delay_micros: delay_micros,
        sample_rate: config.timeline_rate,
        playing: matches!(state, ServiceState::Running),
    };
    shared.cell.publish(reading);
    reading
}

#[cfg(test)]
#[path = "../tests/unit/playback_service/tests.rs"]
mod tests;
