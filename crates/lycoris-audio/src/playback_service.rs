//! The audio playback service: one worker between the session and the device.
//!
//! [`AudioPlaybackService`] owns an [`AudioTimeline`], a resampler and a
//! [`DeviceSession`] on a worker thread of its own. It takes per-tick audio
//! requests tagged with the tick that ran them and the session generation they
//! belong to, schedules them, renders whole engine ticks **ahead of the device
//! inside a stated bound**, submits each block through the converter into the
//! bounded queue, and publishes an [`AudioClockReading`] the picture worker
//! selects against to present the newest eligible picture.
//!
//! **Nothing here runs in the device callback.** Rendering, conversion,
//! checkpointing and every allocation happen on this worker; the callback only
//! drains finished PCM out of [`crate::transport`].
//!
//! **The bounded lead.** The service never renders more than
//! [`ServiceConfig::lead_blocks`] blocks (default [`DEFAULT_LEAD_BLOCKS`] = 8,
//! which is 6,400 timeline frames — 133.3 ms at 48 kHz) beyond the timeline
//! sample the device has consumed, and it starts the device only after
//! [`ServiceConfig::prime_blocks`] blocks are queued. A block the queue refuses
//! is **retained**, not dropped: the converter did not advance either, so the
//! same block is offered again on the next pass. The transport's own capacity
//! is a second, independent bound.
//!
//! **Four counters, never merged.** Late events, starvation silence, device
//! underruns and recovery gaps stay separate. [`ServiceDiagnostics`] keeps
//! them as four groups and derives none from another: lateness comes from the
//! schedules, starvation from [`crate::timeline::BlockReport::bgm_starved_frames`],
//! underruns from the device's own missing-frame count, and gaps from
//! [`crate::recovery::DeviceGap`].
//!
//! **Generations.** Every batch of requests carries the session generation it
//! was produced for. A batch from a generation the service has left behind is
//! refused and counted, never played late. A seek must arrive with a *new*
//! generation; that is what invalidates the work still queued for the old one.
//!
//! **Seeks re-prime at the destination.** A seek restores the newest audio
//! checkpoint at or before the destination tick, re-submits the requests logged
//! after that checkpoint, renders the intervening ticks **silently** (rendered,
//! never submitted, so the decoder, envelope and schedule state is the state an
//! uninterrupted run would have had), then re-primes the device at the
//! destination sample and reports the gap. The block sequence after a seek is
//! the block sequence of a fresh run from that tick.
use crate::bank::{SeBank, SeBankSet};
pub use crate::bgm_output::{
    BgmConsumerCut, BgmConsumerInspection, BgmDeliveryDisposition, BgmDeliveryOverrun,
    BgmDeliveryOverrunReason, BgmDeliveryReceipt,
};
use crate::bgm_output::{MAX_BGM_DELIVERY_PCM_BYTES, MAX_BGM_DELIVERY_SPANS};
#[path = "se_output_probe.rs"]
mod se_output_probe;
use crate::bgm_schedule::{BgmRequest, BgmSource, ScheduledBgm};
use crate::clock::{ClockError, RateRatio, tick_to_sample};
use crate::recovery::{DeviceGap, DeviceSession, LossCause, Resume, SessionState};
use crate::sac_playback::PreparedSac;
use crate::se_schedule::{AudioRequest, ENGINE_TICK_RATE, ScheduledRequest};
use crate::sequencer::{Diagnostic, PlaySe};
use crate::timeline::{
    AudioCheckpoint, AudioPositions, AudioTimeline, BlockReport, VoiceFutureInspection,
};
use crate::transport::StereoFrame;
use crate::voice_schedule::{
    PreparedVoice, ScheduledVoice, VoiceLibrary, VoiceProducerStamp, VoiceRequest,
};
use lycoris_core::digest::Digest;
use lycoris_engine::bgm_control::BgmControlSnapshot;
use lycoris_engine::bgm_service::{BgmCommittedBatch, BgmDispatch};
use lycoris_engine::world::audio::{
    AudioPublication as EngineAudioPublication, AudioRequestKind as EngineAudioRequestKind,
    InGameAudioPause,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    io,
    sync::{
        Arc, Mutex, OnceLock,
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
/// Ticks between audio checkpoints, matching `checkpoint::CheckpointLimits`.
pub const DEFAULT_CHECKPOINT_EVERY: u64 = 120;
/// Checkpoints retained. The initial one is always kept, so eviction costs seek
/// *time*, not correctness (plan §3), for every destination at or after the
/// replay floor; the floor's own checkpoint is kept too once it has moved.
pub const DEFAULT_MAX_CHECKPOINTS: usize = 8;
/// Requests the seek log retains before the replay histories fold at a newer
/// floor. 757/2 emits eighteen in three hundred ticks; this is four orders of
/// magnitude of headroom. Twice it is the hard bound, reached only while no
/// newer checkpoint exists to fold at, past which the newest are refused.
pub const DEFAULT_REQUEST_LOG_LIMIT: usize = 100_000;
/// Per-tick rows the final report carries.
pub const DEFAULT_TICK_RECORD_LIMIT: usize = 16_384;
/// Ticks one seek may replay before the service refuses it.
pub const MAX_REPLAY_TICKS: u64 = 1_000_000;

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

/// One decoded audio request, on whichever of the three schedules owns it.
///
/// Opcode decoding is deliberately **not** here. `BgmRequest::decode` already
/// owns `0x70`-`0x73`, and the transcribed `0x75`/`0x76` operand layouts live
/// with the caller that reads them (`lycoris-cli/src/se_commands.rs`), so this
/// module never becomes a second, divergent command table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioRequestKind {
    Se(AudioRequest),
    Bgm(BgmRequest),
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
/// a reason of this port's own making.
#[derive(Debug, Clone, PartialEq)]
pub struct TickAudioRequests {
    pub tick: u64,
    /// The session generation this Run belongs to.
    pub generation: u64,
    /// `gfSyncCount` for this Run.
    pub sync_count: f32,
    /// Native scene hold and final SPU2 master for this particular Run.
    pub pause: InGameAudioPause,
    pub bgm_dispatch: BgmDispatch,
    /// Canonical replay already admitted this credit through the fixed lane.
    /// It carries no PCM and cannot manufacture an accepted service cut.
    pub bgm_precommitted: bool,
    pub requests: Vec<TickAudioRequest>,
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
            bgm_precommitted: false,
            requests: Vec::new(),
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
        .map_err(|_| io::Error::other("native BGM delivery budget poisoned"))?;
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
            "bounded native BGM service lane is full",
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

/// A single fixed-EE delivery, acknowledged after atomic consumer admission.
/// Dropping it releases the service lane's independent bounded reservation.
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
/// deadline rule. Used by `lycoris audio-service-run`, and by any test that
/// wants a real-time producer without a simulation.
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
        if matches!(publication.bgm_dispatch, BgmDispatch::NativeCommitted(_))
            && matches!(
                record.kind,
                EngineAudioRequestKind::BgmSet { .. }
                    | EngineAudioRequestKind::BgmPlay { .. }
                    | EngineAudioRequestKind::BgmStop { .. }
                    | EngineAudioRequestKind::BgmPause { .. }
                    | EngineAudioRequestKind::BgmVolume { .. }
            )
        {
            continue;
        }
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
        bgm_precommitted: false,
        requests,
    }
}

/// One engine record on the schedule that owns it, or `None` for the two
/// residency records.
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
        Engine::BgmSet {
            bank,
            music,
            volume,
            field_08,
            field_0c,
            flags,
        } => AudioRequestKind::Bgm(BgmRequest::Set(crate::bgm_schedule::BgmInfo {
            bank,
            music,
            volume,
            field_08,
            field_0c,
            flags,
        })),
        Engine::BgmPlay { bank } => AudioRequestKind::Bgm(BgmRequest::Play { bank }),
        Engine::BgmStop { bank, fade } => AudioRequestKind::Bgm(BgmRequest::Stop { bank, fade }),
        Engine::BgmPause { bank, fade } => AudioRequestKind::Bgm(BgmRequest::Pause { bank, fade }),
        Engine::BgmVolume { bank, volume, time } => {
            AudioRequestKind::Bgm(BgmRequest::Volume { bank, volume, time })
        }
        // The legacy voice stream has no 3D send; only source sound pans
        // a Surround page voice.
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
        Engine::LoadBank { .. } | Engine::VoiceBase { .. } | Engine::Room { .. } => return None,
    })
}

#[must_use]
pub fn session_residency(publication: &EngineAudioPublication) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for record in &publication.requests {
        match record.kind {
            EngineAudioRequestKind::LoadBank { alias, .. } => out.push((5, alias)),
            EngineAudioRequestKind::Voice { alias, .. } => out.push((3, alias)),
            _ => {}
        }
    }
    out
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

/// A tick watermark of `NO_TICK` means "no batch has been released yet".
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
    /// Batches discarded because a seek invalidated their generation.
    pub flushed_on_seek: u64,
    pub requests_flushed: u64,
    /// Batches carrying a generation *newer* than the one the caller declared,
    /// which the adapter adopts and counts: the producer moved on without the
    /// transport saying so.
    pub generations_adopted: u64,
    /// Batches whose tick was at or before the watermark inside one generation.
    /// A batch is a watermark and a watermark never moves back, so this is an
    /// out-of-order or repeated publication and it is dropped, not replayed.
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
    state: crate::bgm_schedule::BgmState,
    native: Option<(u64, BgmControlSnapshot)>,
    native_attachment: Option<u64>,
}
impl PublishedBgmManager {
    fn new(generation: u64) -> Self {
        Self {
            generation,
            tick: None,
            state: crate::bgm_schedule::BgmState::new(),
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
        for request in &batch.requests {
            if let AudioRequestKind::Bgm(request) = request.kind {
                match request {
                    BgmRequest::Set(info) => self.state.set_bgm(info),
                    BgmRequest::Play { bank } => self.state.play_bgm(bank),
                    BgmRequest::Stop { bank, fade } => self.state.stop_bgm(bank, fade),
                    BgmRequest::Pause { bank, fade } => self.state.pause_bgm(bank, fade),
                    BgmRequest::Volume { bank, volume, time } => {
                        self.state.set_bgm_volume(bank, volume, time)
                    }
                }
            }
        }
        if !batch.pause.scene_held {
            self.state.run(batch.sync_count);
        }
        self.tick = Some(batch.tick);
        true
    }
    fn snapshot(&self) -> Option<PublishedBgmState> {
        if let Some((_, control)) = &self.native {
            return Some(PublishedBgmState {
                generation: self.generation,
                tick: self.tick?,
                bank: control.active_bank,
                music: usize::try_from(control.active_bank)
                    .ok()
                    .and_then(|bank| control.banks.get(bank))
                    .map(|bank| bank.music)
                    .filter(|music| *music != 0),
            });
        }
        Some(PublishedBgmState {
            generation: self.generation,
            tick: self.tick?,
            bank: self.state.playing(),
            music: self.state.bank(self.state.playing()).map(|bank| bank.music),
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
    flushed_on_seek: AtomicU64,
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
            flushed_on_seek: AtomicU64::new(0),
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
            flushed_on_seek: load(&self.flushed_on_seek),
            requests_flushed: load(&self.requests_flushed),
            generations_adopted: load(&self.generations_adopted),
            out_of_order: load(&self.out_of_order),
            generation: self.generation.load(Ordering::Acquire),
            last_tick: self.last_tick.load(Ordering::Acquire),
            closed: self.closed.load(Ordering::Acquire),
        }
    }
}

/// A cheap handle on one adapter: its counters, and the seek that flushes it.
///
/// Held by the application beside the service, so the thread that performs the
/// seek is the thread that invalidates the queue.
#[derive(Clone, Debug)]
pub struct PublicationLink {
    cell: Arc<PublicationCell>,
}

impl PublicationLink {
    /// EE sound-manager state at the last published native tick, independent of
    /// queued PCM/device latency. Uses the same BgmState as the playback schedule.
    pub fn published_bgm_state(&self) -> io::Result<Option<PublishedBgmState>> {
        self.cell
            .bgm_manager
            .lock()
            .map(|manager| manager.snapshot())
            .map_err(|_| io::Error::other("published BGM manager lock poisoned"))
    }
    /// Producer watermark, independent of the consumer's queued-audio lag.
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

    /// The generation the **next** seek must carry: strictly newer than the one
    /// in force.
    ///
    /// The session's own `SessionGeneration` is not that token.
    /// `PlaybackSession::seek` reports the generation it was already running
    /// under — only `invalidate` moves it — so a seek that carried it would be
    /// refused by both halves of this contract, which is exactly what the first
    /// attached run measured. The invalidation token for a seek is therefore
    /// the application's, and it is this counter.
    #[must_use]
    pub fn next_generation(&self) -> u64 {
        self.generation().saturating_add(1)
    }

    /// Declare a seek: discard queued batches from older generations and restart the tick
    /// watermark. AudioPlaybackService::seek must use the same newer generation when it re-primes
    /// the device.
    pub fn begin_generation(&self, generation: u64) -> bool {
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
        .ok_or_else(|| io::Error::other("retained audio tick overflow"))?;
    for request in &mut translated.requests {
        request.tick = request
            .tick
            .checked_add(origin)
            .ok_or_else(|| io::Error::other("retained audio request tick overflow"))?;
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

/// Map a new producer's EE coordinate into its retained audio timeline exactly
/// once. Logical source/slot/reset and service/output serials remain intact.
pub fn translate_bgm_batch_for_delivery(
    batch: &BgmCommittedBatch,
    origin: u64,
    attachment: u64,
) -> io::Result<BgmCommittedBatch> {
    let tick = |value: u64| {
        value
            .checked_add(origin)
            .ok_or_else(|| io::Error::other("retained native BGM EE tick overflow"))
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
    demand: Option<AssetDemandSender>,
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
            .ok_or_else(|| io::Error::other("retained native BGM consumer cut overflow"))?;
        Ok(cut)
    }
    /// Continue a retained sound owner from a new producer's local tick zero.
    /// This translates publications only; it does not seek or reset decoder state.
    pub fn with_tick_origin(mut self, origin: u64) -> Self {
        self.tick_origin = origin;
        self
    }

    /// Declare this run's residency lazily, the way the console does.
    ///
    /// With a demand sender attached, every publication's `LoadBank`,
    /// `BgmSet` and `Voice` records are declared **before** the batch carrying
    /// them is sent, so the hold the service must apply to those requests is
    /// always in force by the time the batch reaches it.
    #[must_use]
    pub fn with_demand(mut self, demand: AssetDemandSender) -> Self {
        self.demand = Some(demand);
        self
    }

    /// Make the next page naming any dialogue voice a fresh declaration. See
    /// [`AssetDemandSender::forget_voices`]; every clone shares the record.
    /// Without a demand sender attached there is nothing to forget.
    pub fn forget_voice_declarations(&self) {
        if let Some(demand) = self.demand.as_ref() {
            demand.forget_voices();
        }
    }

    pub fn publish(&self, publication: &EngineAudioPublication) -> io::Result<()> {
        self.publish_inner(publication, None, false)
    }

    /// Publish audio and residency from the same snapshot. Map ids are catalog
    /// identities, not event-SE aliases. None retires the previous map bank.
    pub fn publish_with_map(
        &self,
        publication: &EngineAudioPublication,
        displayed_map: Option<u32>,
    ) -> io::Result<()> {
        self.publish_inner(publication, Some(displayed_map), false)
    }

    fn publish_inner(
        &self,
        publication: &EngineAudioPublication,
        displayed_map: Option<Option<u32>>,
        bgm_precommitted: bool,
    ) -> io::Result<()> {
        let translated;
        let publication = if self.tick_origin == 0 {
            publication
        } else {
            translated = translate_publication(publication, self.tick_origin)?;
            &translated
        };
        let generation = publication
            .generation
            .max(self.cell.generation.load(Ordering::Acquire));
        let source_sound = matches!(&publication.bgm_dispatch,
            BgmDispatch::NativeCommitted(batch) if batch.control.sound.is_some());
        if let Some(demand) = self.demand.as_ref().filter(|_| !source_sound) {
            if let Some(map) = displayed_map {
                demand.declare_scene(publication.tick, generation, map);
            }
            demand.declare_generation(publication, generation);
        }
        let mut batch = session_batch(publication);
        batch.generation = batch
            .generation
            .max(self.cell.generation.load(Ordering::Acquire));
        if let BgmDispatch::NativeCommitted(committed) = &mut batch.bgm_dispatch {
            if bgm_precommitted {
                committed.output = Arc::from([]);
                committed.effects = Arc::from([]);
            }
        }
        batch.bgm_precommitted = bgm_precommitted;
        self.send_batch(batch)
    }

    /// Publish one retained fixed-EE BGM batch. Its acknowledgement describes
    /// consumer admission only; no ordinary Run or SE/voice request is replayed.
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
                    "bounded native BGM fixed-EE lane is full",
                ));
            }
            Err(TrySendError::Disconnected(_)) => {
                return Err(io::Error::other(
                    "native BGM delivery service is no longer receiving",
                ));
            }
        }
        self.cell
            .bgm_manager
            .lock()
            .map_err(|_| io::Error::other("published BGM manager lock poisoned"))?
            .apply_native(&observer);
        Ok(receiver)
    }

    /// Publish historical Runs with bounded backpressure. Use one replay
    /// producer, after `ServiceControl::reconstruct_until` has been armed.
    /// Asset declarations are bounded too: they occur only after space exists.
    pub fn publish_reconstruction_with_map(
        &self,
        publication: &EngineAudioPublication,
        displayed_map: Option<u32>,
    ) -> io::Result<()> {
        self.publish_reconstruction_inner(publication, displayed_map, false)
    }

    pub fn publish_reconstruction_after_bgm(
        &self,
        publication: &EngineAudioPublication,
        displayed_map: Option<u32>,
    ) -> io::Result<()> {
        self.publish_reconstruction_inner(publication, displayed_map, true)
    }

    fn publish_reconstruction_inner(
        &self,
        publication: &EngineAudioPublication,
        displayed_map: Option<u32>,
        bgm_precommitted: bool,
    ) -> io::Result<()> {
        let started = Instant::now();
        loop {
            let stats = self.cell.stats();
            let released = stats
                .consumed
                .saturating_add(stats.flushed_on_seek)
                .saturating_add(stats.out_of_order);
            if stats.published.saturating_sub(released) < 64 {
                return self.publish_inner(publication, Some(displayed_map), bgm_precommitted);
            }
            if started.elapsed() > Duration::from_secs(60) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "audio reconstruction publication queue did not advance",
                ));
            }
            thread::sleep(Duration::from_millis(1));
        }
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
            .map_err(|_| io::Error::other("published BGM manager lock poisoned"))?;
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

/// An [`AudioRequestSource`] over the session's published snapshot stream.
///
/// It enforces two things the service should not have to infer:
///
/// * **Tick order.** A batch is a watermark — receiving one for tick *T* is the
///   statement that no further request for *T* will arrive — so a batch at or
///   before the watermark inside one generation is an out-of-order or repeated
///   publication and is dropped and counted, never replayed into a schedule
///   that has moved past it.
/// * **Generations.** A seek starts a new generation
///   ([`PublicationLink::begin_generation`]); everything still queued for the
///   old one is flushed as it drains, so nothing belonging to a run that no
///   longer exists reaches the timeline. A batch carrying a *newer* generation
///   than the adapter holds is adopted and counted, because the producer has
///   already moved on and refusing it would drop live audio.
///
/// It never blocks: the service polls it.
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
                self.cell.flushed_on_seek.fetch_add(1, Ordering::Relaxed);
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
            demand: None,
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
    /// The **second** lane's block for the same tick, for the dual-language
    /// recording mode.
    ///
    /// It is a *follower*: it never applies backpressure, never advances the
    /// clock and never gates the worker. Lane 1 alone decides the tick, so a
    /// second endpoint that cannot keep up costs lane 2 frames and lane 1
    /// nothing — which is the right trade, because lane 1 is the mix the
    /// simulation is synchronised to and lane 2 is a parallel recording of the
    /// same tick. A sink with no second endpoint keeps this default and
    /// discards the block, which is what every existing sink does.
    fn submit_secondary(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<()> {
        let _ = (generation, block);
        Ok(())
    }
    /// Whether this sink has a second endpoint at all, so the worker can skip
    /// rendering a mix nothing would consume.
    fn has_secondary(&self) -> bool {
        false
    }
    fn start(&mut self) -> io::Result<()>;
    fn pause(&mut self) -> io::Result<()>;
    /// Publish ordered completion after the final PCM block. `false` means
    /// backpressure: retain completion and retry on the next worker pass.
    fn finish(&mut self) -> io::Result<bool> {
        Ok(true)
    }
    /// Poll the final sample's playback fence without waiting. The default is
    /// for sinks with no endpoint delay; a real device checks its own fence.
    fn drained(&self) -> io::Result<bool> {
        Ok(self.consumed_timeline_sample() >= self.cursor())
    }
    /// A loss the device reported and that needs a new device.
    fn poll_loss(&mut self) -> Option<LossCause>;
    /// Recover from a loss, resuming where the wall clock reached.
    fn recover(&mut self, cause: LossCause) -> io::Result<SinkGap>;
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
    fn reprime_at(&mut self, timeline_sample: u64) -> io::Result<SinkGap> {
        // A seek or owner switch is not a device loss: invalidate the queue's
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
    fn describe(&self) -> String {
        format!(
            "{} at {} Hz stereo{}",
            self.device_name().unwrap_or("no device"),
            DeviceSession::device_rate(self),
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
    /// about 8 ms on the GTX 970 machine's WASAPI device. Between them the
    /// position advances at the timeline rate from the published reading, by
    /// at most its stated uncertainty (one device callback and one block), and
    /// never falls below a position already handed out in this generation.
    /// A picture due inside a gap is then due on time rather than at the next
    /// publication (2026-11-04, fix log §135).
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
    pub late_bgm: u64,
    pub late_voice: u64,
    // --- starvation: silence a source could not fill ---
    pub starvation_frames_bgm: u64,
    /// Ticks whose requests had still not arrived while the device's queue held
    /// **less than one block** — the producer running late enough to matter.
    ///
    /// Counted once per tick, and never when the lead is healthy: the service
    /// waiting for a world that publishes at 60 Hz is the normal case, not a
    /// fault. This is not silence either. Only a queue that actually ran dry is
    /// an underrun, and that is counted by the device.
    pub producer_stalls: u64,
    // --- device underruns: the device's own missing-frame count ---
    pub device_underrun_frames: u64,
    pub device_underrun_chunks: u64,
    // --- gaps: spans no device played, reported and never padded ---
    pub device_gaps: u64,
    pub device_gap_frames: u64,
    pub seeks: u64,
    pub seek_gap_frames: u64,
    // --- everything else ---
    pub blocks_rendered: u64,
    pub blocks_submitted: u64,
    pub blocks_replayed_silently: u64,
    pub timeline_frames_submitted: u64,
    pub backpressure_retries: u64,
    /// Batches whose generation the service had left behind.
    pub stale_batches_refused: u64,
    pub stale_requests_refused: u64,
    /// Seeks refused because they did not carry a new generation.
    pub seeks_refused: u64,
    pub converter_clipped_samples: u64,
    pub mix_clipped_samples: u64,
    /// Requests the bounded seek log could not retain: only once it reached
    /// twice its limit with no newer checkpoint to fold at.
    pub request_log_dropped: u64,
    pub injected_faults: u64,
    // --- replay history: seek inputs, folded at the replay floor ---
    /// The oldest tick a seek restores exactly (the initial tick until a
    /// history budget is first exceeded).
    pub history_floor_tick: u64,
    /// Times the replay histories were folded at a newer floor.
    pub history_trims: u64,
    /// Backward seeks that had to restore the initial state from before the
    /// floor, and so reached an approximate destination.
    pub seeks_before_history_floor: u64,
    /// Current sizes: seek-log entries, dialogue completion receipts and
    /// unfolded SE-bank changes.
    pub request_log_retained: u64,
    pub voice_receipts_retained: u64,
    pub bank_changes_retained: u64,
    // --- lazy residency: an asset read while the run is running ---
    /// Assets a loader thread delivered and the libraries took.
    pub assets_loaded: u64,
    /// Assets a loader thread said would never arrive.
    pub assets_unavailable: u64,
    /// Requests released **after** the tick that asked for them, because the
    /// asset was not resident by then. This is `audio.asset-late`: a late
    /// start, counted, and never silence.
    pub assets_late: u64,
    /// Runs those late requests were displaced by, summed.
    pub assets_late_ticks: u64,
    /// Requests the hold queue could not retain, and streams past the arena's
    /// stated slot count. Submitted or dropped by name, never silently.
    pub assets_refused: u64,
}

#[derive(Debug, Default)]
struct Counters {
    late_se: AtomicU64,
    late_bgm: AtomicU64,
    late_voice: AtomicU64,
    starvation_frames_bgm: AtomicU64,
    producer_stalls: AtomicU64,
    device_underrun_frames: AtomicU64,
    device_underrun_chunks: AtomicU64,
    device_gaps: AtomicU64,
    device_gap_frames: AtomicU64,
    seeks: AtomicU64,
    seek_gap_frames: AtomicU64,
    blocks_rendered: AtomicU64,
    blocks_submitted: AtomicU64,
    blocks_replayed_silently: AtomicU64,
    timeline_frames_submitted: AtomicU64,
    backpressure_retries: AtomicU64,
    stale_batches_refused: AtomicU64,
    stale_requests_refused: AtomicU64,
    seeks_refused: AtomicU64,
    converter_clipped_samples: AtomicU64,
    mix_clipped_samples: AtomicU64,
    request_log_dropped: AtomicU64,
    injected_faults: AtomicU64,
    history_floor_tick: AtomicU64,
    history_trims: AtomicU64,
    seeks_before_history_floor: AtomicU64,
    request_log_retained: AtomicU64,
    voice_receipts_retained: AtomicU64,
    bank_changes_retained: AtomicU64,
    assets_loaded: AtomicU64,
    assets_unavailable: AtomicU64,
    assets_late: AtomicU64,
    assets_late_ticks: AtomicU64,
    assets_refused: AtomicU64,
    state: AtomicU64,
}

impl Counters {
    fn snapshot(&self) -> ServiceDiagnostics {
        let load = |value: &AtomicU64| value.load(Ordering::Relaxed);
        ServiceDiagnostics {
            late_se: load(&self.late_se),
            late_bgm: load(&self.late_bgm),
            late_voice: load(&self.late_voice),
            starvation_frames_bgm: load(&self.starvation_frames_bgm),
            producer_stalls: load(&self.producer_stalls),
            device_underrun_frames: load(&self.device_underrun_frames),
            device_underrun_chunks: load(&self.device_underrun_chunks),
            device_gaps: load(&self.device_gaps),
            device_gap_frames: load(&self.device_gap_frames),
            seeks: load(&self.seeks),
            seek_gap_frames: load(&self.seek_gap_frames),
            blocks_rendered: load(&self.blocks_rendered),
            blocks_submitted: load(&self.blocks_submitted),
            blocks_replayed_silently: load(&self.blocks_replayed_silently),
            timeline_frames_submitted: load(&self.timeline_frames_submitted),
            backpressure_retries: load(&self.backpressure_retries),
            stale_batches_refused: load(&self.stale_batches_refused),
            stale_requests_refused: load(&self.stale_requests_refused),
            seeks_refused: load(&self.seeks_refused),
            converter_clipped_samples: load(&self.converter_clipped_samples),
            mix_clipped_samples: load(&self.mix_clipped_samples),
            request_log_dropped: load(&self.request_log_dropped),
            injected_faults: load(&self.injected_faults),
            history_floor_tick: load(&self.history_floor_tick),
            history_trims: load(&self.history_trims),
            seeks_before_history_floor: load(&self.seeks_before_history_floor),
            request_log_retained: load(&self.request_log_retained),
            voice_receipts_retained: load(&self.voice_receipts_retained),
            bank_changes_retained: load(&self.bank_changes_retained),
            assets_loaded: load(&self.assets_loaded),
            assets_unavailable: load(&self.assets_unavailable),
            assets_late: load(&self.assets_late),
            assets_late_ticks: load(&self.assets_late_ticks),
            assets_refused: load(&self.assets_refused),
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
    /// Restoring a checkpoint and replaying to a destination tick.
    Seeking,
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
            Self::Seeking => 3,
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
            3 => Self::Seeking,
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
            Self::Seeking => "seeking",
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
    pub bgm_starved_frames: usize,
    /// True for a block rendered during a seek replay: produced to reach the
    /// destination state, never submitted, never audible.
    pub silent_replay: bool,
    pub clock: AudioClockReading,
    /// Scoped native dialogue future AFTER this rendered block, in both lanes.
    pub voice_future: [u8; 32],
}

/// What one seek did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SeekRecord {
    pub target_tick: u64,
    /// The checkpoint the replay started from.
    pub from_tick: u64,
    pub replayed_ticks: u64,
    /// Requests re-submitted from the seek log.
    pub replayed_requests: usize,
    pub generation_before: u64,
    pub generation_after: u64,
    pub gap: SinkGap,
    /// `|resumed_at - left|` in timeline frames: the span between what the
    /// outgoing device had played and where the new one was primed. Reported,
    /// never filled with silence.
    pub gap_frames: u64,
    /// True when the destination is behind what had already been played.
    pub backwards: bool,
    pub micros: u64,
}

/// What one recovered device loss did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryRecord {
    pub cause: &'static str,
    pub gap: SinkGap,
    /// Ticks the timeline had to skip forward, rendered silently so the decoder
    /// state matches an uninterrupted run.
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
    pub final_voice_future: VoiceFutureInspection,
    /// Includes the timeline plus worker-held voice operations and relevant
    /// recorded future source completions, with no device/transport state.
    pub final_voice_service_future: [u8; 32],
    pub final_voice_holds: Vec<VoiceHeldInspection>,
    pub voice_completion_receipts: Vec<VoiceCompletionInspection>,
    pub ticks: Vec<TickRecord>,
    pub seeks: Vec<SeekRecord>,
    pub recoveries: Vec<RecoveryRecord>,
    pub checkpoint_ticks: Vec<u64>,
    pub notes: Vec<Diagnostic>,
    pub final_clock: AudioClockReading,
}

#[derive(Clone, Debug)]
pub struct VoiceHeldInspection {
    pub request: TickAudioRequest,
    pub producer: VoiceProducerStamp,
    pub primary_key: Option<AssetKey>,
    pub secondary_key: Option<AssetKey>,
    pub admission_floor: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoicePreparationState {
    Pending,
    Ready { identity: [u8; 32] },
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceCompletionInspection {
    pub observed_tick: u64,
    pub key: AssetKey,
    pub state: VoicePreparationState,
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
    /// Clamp the sink's queue to this many device frames, forcing the retained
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
    pub checkpoint_every: u64,
    pub max_checkpoints: usize,
    pub request_log_limit: usize,
    pub tick_record_limit: usize,
    /// The starting session generation. Requests must match it.
    pub generation: u64,
    /// Wall-time wait limit for a declared asset, expressed in engine ticks.
    /// Rendering stays at the request's committed tick during that wait.
    pub asset_hold_ticks: u64,
    /// How long the worker idles when there is nothing to do.
    pub poll_interval: Duration,
    /// Stop once the source is finished and the timeline has caught up.
    pub stop_when_source_finishes: bool,
    /// Arm the second voice lane even before any second-lane container has
    /// arrived, so the first voiced page is not missed while the loader reads.
    /// `AudioAssets::voices_secondary` and a sink with a second endpoint arm
    /// it too; this is the explicit switch for a lazy loader.
    pub dual_voice_lane: bool,
    /// Reject reached native sound effects whose consumer is absent.
    pub accuracy_strict: bool,
    /// How long a qualified sound owner waits, silent, for the host's rebind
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
            checkpoint_every: DEFAULT_CHECKPOINT_EVERY,
            max_checkpoints: DEFAULT_MAX_CHECKPOINTS,
            request_log_limit: DEFAULT_REQUEST_LOG_LIMIT,
            tick_record_limit: DEFAULT_TICK_RECORD_LIMIT,
            generation: 1,
            asset_hold_ticks: DEFAULT_ASSET_HOLD_TICKS,
            poll_interval: Duration::from_millis(1),
            stop_when_source_finishes: true,
            dual_voice_lane: false,
            accuracy_strict: false,
            bgm_rebind_wait: BGM_REBIND_WAIT,
            faults: FaultInjection::default(),
        }
    }
}

/// Assets available without disc access. A loader may prepare them before playback or deliver them
/// through AssetInbox while playback runs; the timeline never opens files.
#[derive(Default)]
pub struct AudioAssets {
    /// `(music id, prepared SAC input and tables)`.
    pub bgm: Vec<(u32, PreparedSac)>,
    /// `(voice alias, container bytes)`.
    pub voices: Vec<(u32, Vec<u8>)>,
    /// `(voice alias, container bytes)` for the **second** voice lane, the
    /// dual-language recording mode's other release. A non-empty list — or
    /// `ServiceConfig::dual_voice_lane` — arms the lane; empty leaves the
    /// timeline single-laned and every existing run byte-identical.
    pub voices_secondary: Vec<(u32, Vec<u8>)>,
    pub banks: SeBankSet,
}

// ---------------------------------------------------------------------------
// Lazy residency
// ---------------------------------------------------------------------------

pub const BGM_CATALOG_SLOTS: usize = crate::bgm_schedule::MUSIC_COUNT as usize;
/// Wall duration in engine Runs a committed tick may wait for an asset before
/// the service reports a named timeout.
pub const DEFAULT_ASSET_HOLD_TICKS: u64 = 900;
/// Requests the hold queue retains. Overflow is explicitly refused; a blocked
/// stop must never bypass a previously held play.
pub const ASSET_HOLD_LIMIT: usize = 4_096;
/// How long a qualified sound owner waits, silent, for the host to rebind
/// physical BGM delivery after an overrun before the worker stops with it.
pub const BGM_REBIND_WAIT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AssetKey {
    Bank(i32),

    FileSe {
        bank: i32,
        alias: u32,
    },
    Voice(u32),
    /// The same kind-3 alias, read from the **second** voice source. A
    /// separate key so one alias can be resident on one lane and missing on
    /// the other, which is what a line voiced in one language only is.
    VoiceSecondary(u32),
    Bgm(u32),
}

impl AssetKey {
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::Bank(slot) => format!("SE bank slot {slot}"),
            Self::FileSe { bank, alias } => format!("file SE bank {bank} alias {alias}"),
            Self::Voice(alias) => format!("page voice alias {alias}"),
            Self::VoiceSecondary(alias) => format!("second-lane page voice alias {alias}"),
            Self::Bgm(music) => format!("music {music}"),
        }
    }
}

/// A residency the console would satisfy with a disc read, as one Run asked
/// for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssetDemand {
    /// The Run whose script asked. This is the deadline: an asset that is not
    /// resident when this tick renders is late, and counted.
    pub tick: u64,
    pub key: AssetKey,

    pub alias: u32,
    /// A voice's body length in Runs, as the session decided it. Zero for
    /// everything else.
    pub hold_ticks: u64,
    /// False when the same `(key, alias)` was already declared, so the loader
    /// records the request but reads nothing and delivers nothing.
    pub fresh: bool,
    /// Typed bank origin and activation fence; absent for voice/BGM and old
    /// callers that supply an already prepared bank directly.
    pub bank: Option<BankLoad>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BankSource {
    Keep,
    Map(u32),
    Event(u32),
    /// Native LoadBattleVoiceFile: selectors1..6 use kind0; selector7 kind4.
    Battle {
        kind: u32,
        alias: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BankStamp {
    pub tick: u64,
    pub generation: u64,
    pub revision: u64,
    pub slot: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BankLoad {
    pub stamp: BankStamp,
    pub source: BankSource,
}

/// What a loader thread hands the running service.
pub enum AssetEvent {
    Pending(AssetKey),
    Bank(SeBank),
    FileSe {
        bank: i32,
        alias: u32,
        container: Vec<u8>,
    },
    BankPending(BankStamp),
    /// None explicitly retires a bank, including an absent map slot. A failed
    /// read is separately named by reason; it never preserves a stale bank.
    BankReady {
        stamp: BankStamp,
        bank: Option<SeBank>,
        reason: Option<String>,
    },
    Voice {
        alias: u32,
        container: Vec<u8>,
    },
    /// The same alias's container from the second voice source.
    VoiceSecondary {
        alias: u32,
        container: Vec<u8>,
    },
    Bgm {
        music: u32,
        prepared: PreparedSac,
    },
    /// The asset will never arrive. Held requests are released at once and the
    /// timeline names the miss itself (`bgm_music_unavailable` and friends).
    Unavailable {
        key: AssetKey,
        reason: String,
    },
}

impl std::fmt::Debug for AssetEvent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pending(key) => write!(formatter, "Pending({key:?})"),
            Self::Bank(bank) => write!(formatter, "Bank(slot {})", bank.slot()),
            Self::FileSe {
                bank,
                alias,
                container,
            } => write!(
                formatter,
                "FileSe({bank}/{alias}, {} bytes)",
                container.len()
            ),
            Self::BankPending(stamp) => write!(formatter, "BankPending({stamp:?})"),
            Self::BankReady {
                stamp,
                bank,
                reason,
            } => write!(
                formatter,
                "BankReady({stamp:?}, loaded={}, {reason:?})",
                bank.is_some()
            ),
            Self::Voice { alias, container } => {
                write!(formatter, "Voice({alias}, {} bytes)", container.len())
            }
            Self::VoiceSecondary { alias, container } => {
                write!(
                    formatter,
                    "VoiceSecondary({alias}, {} bytes)",
                    container.len()
                )
            }
            Self::Bgm { music, .. } => write!(formatter, "Bgm({music})"),
            Self::Unavailable { key, reason } => {
                write!(formatter, "Unavailable({key:?}: {reason})")
            }
        }
    }
}

/// The loader's half of [`asset_channel`]. Cloneable: the producer thread uses
/// one to declare a hold, the loader thread another to deliver.
#[derive(Clone, Debug)]
pub struct AssetDelivery {
    sender: Sender<AssetEvent>,
}

impl AssetDelivery {
    pub fn send(&self, event: AssetEvent) -> io::Result<()> {
        self.sender
            .send(event)
            .map_err(|_| io::Error::other("the audio playback service is no longer receiving"))
    }
    /// Arm the hold for one key before any request that needs it can arrive.
    pub fn pending(&self, key: AssetKey) -> io::Result<()> {
        self.send(AssetEvent::Pending(key))
    }
}

/// The service's half: drained on the worker, never blocked on.
#[derive(Debug)]
pub struct AssetInbox {
    receiver: Receiver<AssetEvent>,
}

/// A channel for assets prepared while the service runs.
#[must_use]
pub fn asset_channel() -> (AssetDelivery, AssetInbox) {
    let (sender, receiver) = mpsc::channel();
    (AssetDelivery { sender }, AssetInbox { receiver })
}

/// The producer's half of lazy residency: it declares what a Run asked for.
///
/// Held beside [`SessionPublicationSender`] and used from the same thread, so
/// the hold for a batch's own requests is armed **before** the batch is sent.
#[derive(Clone, Debug)]
pub struct AssetDemandSender {
    demand: Sender<AssetDemand>,
    delivery: AssetDelivery,
    declared: Arc<Mutex<HashSet<(AssetKey, u32)>>>,
    bank_identities: Arc<Mutex<BankIdentities>>,
    bank_revision: Arc<AtomicU64>,
}

type BankIdentities = HashMap<i32, (u64, Option<BankSource>)>;

impl AssetDemandSender {
    #[must_use]
    pub fn new(demand: Sender<AssetDemand>, delivery: AssetDelivery) -> Self {
        Self {
            demand,
            delivery,
            declared: Arc::new(Mutex::new(HashSet::new())),
            bank_identities: Arc::new(Mutex::new(HashMap::new())),
            bank_revision: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Declare every asset one publication's records need.
    ///
    /// `LoadBank` and `VoiceBase` are the residency records `session_request`
    /// drops by name; this is where they are read instead of thrown away. A
    /// `BgmSet` names the stream `0x71` will commit, and a `Voice` names its
    /// own container.
    pub fn declare(&self, publication: &EngineAudioPublication) {
        self.declare_generation(publication, publication.generation);
    }

    fn declare_generation(&self, publication: &EngineAudioPublication, generation: u64) {
        for record in &publication.requests {
            let (key, alias, hold_ticks) = match record.kind {
                EngineAudioRequestKind::LoadBank { slot, alias } => {
                    let source = match slot {
                        1..=6 => BankSource::Battle { kind: 0, alias },
                        7 => BankSource::Battle { kind: 4, alias },
                        _ => BankSource::Event(alias),
                    };
                    self.declare_bank(record.tick, generation, slot, Some(source));
                    continue;
                }
                EngineAudioRequestKind::SePlay { bank, id, .. } if matches!(bank, -2 | -3) => {
                    (AssetKey::FileSe { bank, alias: id }, id, 0)
                }
                EngineAudioRequestKind::Voice { alias, .. } => (
                    AssetKey::Voice(alias),
                    alias,
                    if publication.state.voice.alias == Some(alias) {
                        publication.state.voice.ticks
                    } else {
                        0
                    },
                ),
                EngineAudioRequestKind::BgmSet { music, .. }
                    if music != 0
                        && matches!(publication.bgm_dispatch, BgmDispatch::LegacyRequests) =>
                {
                    (AssetKey::Bgm(music), music, 0)
                }
                _ => continue,
            };
            self.declare_one(record.tick, key, alias, hold_ticks);
        }
    }

    /// Declare one asset. The hold reaches the service first, the read second.
    pub fn declare_one(&self, tick: u64, key: AssetKey, alias: u32, hold_ticks: u64) {
        let fresh = match self.declared.lock() {
            Ok(mut declared) => declared.insert((key, alias)),
            // A poisoned set costs a duplicate read, never a missed one.
            Err(_) => true,
        };
        if fresh {
            let _ = self.delivery.pending(key);
        }
        let _ = self.demand.send(AssetDemand {
            tick,
            key,
            alias,
            hold_ticks,
            fresh,
            bank: None,
        });
    }

    /// Forget every dialogue voice declared so far, for a live change of the
    /// primary speech source. The loader must have been switched first.
    ///
    /// The worker needs no command of its own for this. The next page naming
    /// a forgotten alias is declared fresh, and its `Pending` reaches the
    /// inbox ahead of the batch, as every first declaration's does: the newer
    /// receipt is selected over the old body, which takes that body out of the
    /// voice library and holds the page until the loader delivers the new one.
    /// A voice already started keeps its own copy and plays out. File SEs and
    /// SE banks stay declared: their residency is not replaced in place.
    pub fn forget_voices(&self) {
        // A poisoned set already declares every asset fresh.
        if let Ok(mut declared) = self.declared.lock() {
            declared.retain(|(key, _)| !matches!(key, AssetKey::Voice(_)));
        }
    }

    fn declare_scene(&self, tick: u64, generation: u64, map: Option<u32>) {
        self.declare_bank(0, generation, 0, Some(BankSource::Keep));
        self.declare_bank(tick, generation, 8, map.map(BankSource::Map));
    }

    fn declare_bank(&self, tick: u64, generation: u64, slot: i32, source: Option<BankSource>) {
        if let Ok(mut identities) = self.bank_identities.lock() {
            if identities.get(&slot) == Some(&(generation, source)) {
                return;
            }
            identities.insert(slot, (generation, source));
        }
        let stamp = BankStamp {
            tick,
            generation,
            slot,
            revision: self.bank_revision.fetch_add(1, Ordering::Relaxed),
        };
        let _ = self.delivery.send(AssetEvent::BankPending(stamp));
        let Some(source) = source else {
            let _ = self.delivery.send(AssetEvent::BankReady {
                stamp,
                bank: None,
                reason: None,
            });
            return;
        };
        let alias = match source {
            BankSource::Keep => lycoris_formats::seqw::KEEP_SE_DISK,
            BankSource::Map(map) => map,
            BankSource::Event(alias) => alias,
            BankSource::Battle { alias, .. } => alias,
        };
        let _ = self.demand.send(AssetDemand {
            tick,
            key: AssetKey::Bank(slot),
            alias,
            hold_ticks: 0,
            fresh: true,
            bank: Some(BankLoad { stamp, source }),
        });
    }
}

// ---------------------------------------------------------------------------
// The service handle
// ---------------------------------------------------------------------------

/// PCM produced while the host held the next EE tick for loading/presentation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostAudioHold {
    pub tick: u64,
    pub frames: u64,
}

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
    frames: AtomicU64,
    music_frames: AtomicU64,
    music_energy: AtomicU64,
    journal: Mutex<Vec<HostAudioHold>>,
    // Physical output ranges; logical picture time is constant within each.
    output: Mutex<Vec<(u64, u64)>>,
}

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
        let spans = self
            .output
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        physical.saturating_sub(
            spans
                .iter()
                .map(|(start, frames)| physical.saturating_sub(*start).min(*frames))
                .sum::<u64>(),
        )
    }
    fn record(&self, tick: u64, start: u64, frames: u64, music: crate::timeline::SourceLevels) {
        self.frames.fetch_add(frames, Ordering::Relaxed);
        if music.energy > 0 {
            self.music_frames
                .fetch_add(music.frames as u64, Ordering::Relaxed);
            self.music_energy.fetch_add(music.energy, Ordering::Relaxed);
        }
        let mut journal = self
            .journal
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(last) = journal.last_mut().filter(|last| last.tick == tick) {
            last.frames += frames;
        } else {
            journal.push(HostAudioHold { tick, frames });
        }
        let mut output = self
            .output
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(last) = output.last_mut().filter(|last| last.0 + last.1 == start) {
            last.1 += frames;
        } else {
            output.push((start, frames));
        }
    }
    fn clear_output(&self) {
        self.output
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
    }
}

#[derive(Debug)]
enum ServiceCommand {
    Pause,
    EffectsCompleteAfter {
        tick: u64,
        complete: Sender<()>,
    },
    HostHolds(Sender<Vec<HostAudioHold>>),
    Resume,
    CommitBgm(BgmServiceDelivery),
    BeginBgmReconstruction {
        attachment: u64,
        target_tick: u64,
        complete: Sender<io::Result<()>>,
    },
    FinishBgmReconstruction {
        attachment: u64,
        cut: BgmConsumerCut,
        complete: Sender<io::Result<()>>,
    },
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
    Seek {
        tick: u64,
        generation: u64,
    },
    Reconstruct {
        tick: u64,
        holds: Vec<HostAudioHold>,
        ready: Sender<io::Result<()>>,
        complete: Sender<io::Result<()>>,
    },
    Stop,
}

/// An independent owner of already credited PCM while the next EE Run is held.
/// Temporary Run/preparation scopes cannot release this owner's permission.
/// This lease grants no source credits and never resumes a paused endpoint.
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

/// A cloneable handle on the worker's control channel.
///
/// The thread that performs a seek is not always the thread that owns the
/// service — in the application the simulation worker owns the session, and the
/// session's generation is what a seek invalidates — so the four control verbs
/// are available separately from the handle that joins the worker.
#[derive(Clone, Debug)]
pub struct ServiceControl {
    control: Sender<ServiceCommand>,
    counters: Arc<Counters>,
    host: Arc<HostAudioState>,
    unsupported: Arc<Mutex<Option<crate::timeline::UnsupportedAudioEffect>>>,
    bgm_budget: Arc<Mutex<BgmDeliveryBudget>>,
    bgm_overrun: Arc<Mutex<Option<BgmDeliveryOverrun>>>,
}

impl ServiceControl {
    /// Actual worker acknowledgment, independent of a queued Pause command.
    /// A producer uses this only to suspend physical delivery receipt timeouts.
    pub fn is_paused(&self) -> bool {
        ServiceState::from_code(self.counters.state.load(Ordering::Acquire)) == ServiceState::Paused
    }
    /// A physical BGM delivery fault. It never denotes native wait/readiness.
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

    /// Pause physical delivery and begin a bounded canonical source prefix.
    /// This changes no ordinary EE request generation or watermark.
    pub fn begin_bgm_reconstruction(
        &self,
        new_attachment: u64,
        target_tick: u64,
    ) -> io::Result<Receiver<io::Result<()>>> {
        let (complete, receiver) = mpsc::channel();
        self.send(ServiceCommand::BeginBgmReconstruction {
            attachment: new_attachment,
            target_tick,
            complete,
        })?;
        Ok(receiver)
    }

    pub fn finish_bgm_reconstruction(
        &self,
        attachment: u64,
        cut: BgmConsumerCut,
    ) -> io::Result<Receiver<io::Result<()>>> {
        let (complete, receiver) = mpsc::channel();
        self.send(ServiceCommand::FinishBgmReconstruction {
            attachment,
            cut,
            complete,
        })?;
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
    /// Sticky reached sound gap, published only after output has paused.
    pub fn unsupported(&self) -> Option<crate::timeline::UnsupportedAudioEffect> {
        self.unsupported.lock().ok()?.clone()
    }
    pub fn set_host_hold(&self, active: bool) {
        self.host.mode.store(u8::from(active), Ordering::Release);
    }
    /// Live Runs and presentation fences need only the callback reserve.
    /// Queuing a full startup reserve of fixed-EE PCM makes the audible clock
    /// pause long after that work finished, delaying the following pictures.
    pub fn set_realtime_host_hold(&self) {
        self.host
            .mode
            .store(HostAudioState::REALTIME, Ordering::Release);
    }
    /// Retain fixed-EE consumption across a producer handoff or host menu.
    /// Each returned lease releases only its own permission; ordinary host
    /// mode changes keep their existing preparation and presentation scope.
    pub fn retain_realtime_host_work(&self) -> io::Result<RetainedHostWork> {
        self.host
            .retained_realtime
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                count.checked_add(1)
            })
            .map_err(|_| io::Error::other("retained audio host-work lease count overflow"))?;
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
    pub fn host_holds(&self) -> io::Result<Vec<HostAudioHold>> {
        let (reply, receive) = mpsc::channel();
        self.send(ServiceCommand::HostHolds(reply))?;
        receive
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| io::Error::other(format!("audio hold capture failed: {error}")))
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
    /// Observe completion of every SE already published through `tick`,
    /// including released SPU voices. The producer must keep supplying its
    /// own audio ticks until this completes. This advances no caller timeline
    /// and does not finish or pause the endpoint. A dropped receiver means
    /// the service stopped before acknowledging completion.
    pub fn effects_complete_after(&self, tick: u64) -> io::Result<Receiver<()>> {
        let (complete, receiver) = mpsc::channel();
        self.send(ServiceCommand::EffectsCompleteAfter { tick, complete })?;
        Ok(receiver)
    }
    /// Seek to `tick` under a **new** session generation. See
    /// [`AudioPlaybackService::seek`]; a generation that is not newer is
    /// refused and counted by the worker.
    pub fn seek(&self, tick: u64, generation: u64) -> io::Result<()> {
        self.send(ServiceCommand::Seek { tick, generation })
    }
    /// Arm a cold service to consume historical publications without sending PCM.
    /// The returned receiver completes only once ticks before `tick` have been
    /// rendered, the endpoint has been re-primed there, and playback is paused.
    /// Publish history only after this call returns, then await completion before
    /// resuming. A dropped completion channel means reconstruction failed.
    pub fn reconstruct_until(&self, tick: u64) -> io::Result<Receiver<io::Result<()>>> {
        self.reconstruct_with_holds(tick, Vec::new())
    }
    pub fn reconstruct_with_holds(
        &self,
        tick: u64,
        holds: Vec<HostAudioHold>,
    ) -> io::Result<Receiver<io::Result<()>>> {
        if holds.windows(2).any(|pair| pair[0].tick >= pair[1].tick)
            || holds
                .iter()
                .any(|hold| hold.tick > tick || hold.frames == 0)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid audio host-hold journal",
            ));
        }
        let (ready, accepted) = std::sync::mpsc::channel();
        let (complete, finished) = std::sync::mpsc::channel();
        self.send(ServiceCommand::Reconstruct {
            tick,
            holds,
            ready,
            complete,
        })?;
        accepted
            .recv_timeout(Duration::from_secs(60))
            .map_err(|error| {
                io::Error::other(format!("audio reconstruction did not start: {error}"))
            })??;
        Ok(finished)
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
    unsupported: Arc<Mutex<Option<crate::timeline::UnsupportedAudioEffect>>>,
    bgm_budget: Arc<Mutex<BgmDeliveryBudget>>,
    bgm_overrun: Arc<Mutex<Option<BgmDeliveryOverrun>>>,
    failure: Arc<Mutex<Option<ServiceFailure>>>,
    worker: Option<JoinHandle<io::Result<ServiceReport>>>,
}

impl AudioPlaybackService {
    /// Start the worker. The timeline, the converter and the device all live on
    /// it; this call returns as soon as the thread exists.
    pub fn start<S, K>(
        config: ServiceConfig,
        assets: AudioAssets,
        source: S,
        sink: K,
    ) -> io::Result<Self>
    where
        S: AudioRequestSource + 'static,
        K: BlockSink + 'static,
    {
        Self::start_with_inbox(config, assets, None, source, sink)
    }

    /// Start a worker with assets delivered through inbox. A request waits until its declared asset
    /// arrives. Its tick remains unrendered while the queued lead plays; exhausting that queue
    /// counts as a device underrun.
    pub fn start_with_inbox<S, K>(
        config: ServiceConfig,
        assets: AudioAssets,
        inbox: Option<AssetInbox>,
        source: S,
        sink: K,
    ) -> io::Result<Self>
    where
        S: AudioRequestSource + 'static,
        K: BlockSink + 'static,
    {
        let sample_rate = config.timeline_rate.max(1);
        let cell = Arc::new(ClockCell::default());
        let counters = Arc::new(Counters::default());
        let unsupported = Arc::new(Mutex::new(None));
        let bgm_overrun = Arc::new(Mutex::new(None));
        let failure = Arc::new(Mutex::new(None));
        let (control, commands) = mpsc::channel();
        let host = Arc::new(HostAudioState::default());
        let shared = Shared {
            host: Arc::clone(&host),
            cell: Arc::clone(&cell),
            counters: Arc::clone(&counters),
            unsupported: Arc::clone(&unsupported),
            bgm_overrun: Arc::clone(&bgm_overrun),
            failure: Arc::clone(&failure),
        };
        let worker = thread::Builder::new()
            .name("lycoris-audio-playback".to_owned())
            .spawn(move || {
                let result = run_worker(config, assets, inbox, source, sink, &shared, &commands);
                if let Err(error) = &result
                    && error.kind() == io::ErrorKind::Unsupported
                    && let Some(fault) = error.get_ref().and_then(|cause| {
                        cause.downcast_ref::<crate::timeline::UnsupportedAudioEffect>()
                    })
                    && let Ok(mut status) = shared.unsupported.lock()
                {
                    *status = Some(fault.clone());
                }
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
            unsupported,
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
            unsupported: Arc::clone(&self.unsupported),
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

    /// Seek to `tick` under a **new** session generation.
    ///
    /// The generation must be greater than the one in force: it is what
    /// invalidates the requests and the queued PCM belonging to the old one.
    /// A seek that reuses a generation is refused and counted.
    pub fn seek(&self, tick: u64, generation: u64) -> io::Result<()> {
        self.send(ServiceCommand::Seek { tick, generation })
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
    cell: Arc<ClockCell>,
    counters: Arc<Counters>,
    unsupported: Arc<Mutex<Option<crate::timeline::UnsupportedAudioEffect>>>,
    bgm_overrun: Arc<Mutex<Option<BgmDeliveryOverrun>>>,
    failure: Arc<Mutex<Option<ServiceFailure>>>,
}

fn apply_committed_bgm(
    timeline: &mut AudioTimeline<'_>,
    batch: &BgmCommittedBatch,
    attachment: &mut Option<u64>,
    shared: &Shared,
    notes: &mut Vec<Diagnostic>,
) -> io::Result<BgmDeliveryReceipt> {
    let expected = attachment.unwrap_or(batch.session_generation);
    if batch.session_generation < expected {
        return Ok(BgmDeliveryReceipt {
            session_generation: batch.session_generation,
            service_serial: batch.service_serial,
            disposition: BgmDeliveryDisposition::Discarded,
            span_serial: batch.last_span_serial().unwrap_or(0),
            retained_spans: 0,
            retained_pcm_bytes: 0,
        });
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
                notes.push(Diagnostic { code: "audio.bgm.delivery_overrun",
                    detail: format!("native BGM delivery detached at service {}: bounded physical spans cannot be retained; logical BGM, SE and voice continue", batch.service_serial) });
            }
        }
    }
    Ok(receipt)
}

/// Extra native publications must not turn an EE asset hold into unbounded
/// SE/dialogue lookahead. A held stop can fan out into two scheduled operations;
/// reserve that worst case before changing any schedule or watermark.
fn native_ordinary_admission_fits(
    timeline: &AudioTimeline<'_>,
    held_requests: usize,
    batch: &TickAudioRequests,
    limit: usize,
) -> bool {
    held_requests
        .checked_mul(2)
        .and_then(|held| timeline.pending_ordinary_items().checked_add(held))
        .and_then(|items| {
            batch
                .requests
                .len()
                .checked_mul(2)
                .and_then(|extra| items.checked_add(extra))
        })
        .and_then(|items| items.checked_add(1))
        .is_some_and(|items| items <= limit)
}

// ---------------------------------------------------------------------------
// The worker
// ---------------------------------------------------------------------------

/// A retained checkpoint and the point in the request log it was taken at.
///
/// The point is a **serial**, not an index: a seek prunes the log, and an index
/// into a pruned log would silently name a different request.
struct Retained<'a> {
    tick: u64,
    log_serial: u64,
    checkpoint: AudioCheckpoint<'a>,
}

/// An executed request or changed per-tick sound state in the seek log.
struct LoggedRequest {
    serial: u64,
    event: LoggedAudioEvent,
}

enum LoggedAudioEvent {
    Request(TickAudioRequest, VoiceProducerStamp),
    TickState {
        tick: u64,
        sync_count: f32,
        pause: InGameAudioPause,
    },
}

impl LoggedAudioEvent {
    fn tick(&self) -> u64 {
        match self {
            Self::Request(request, _) => request.tick,
            Self::TickState { tick, .. } => *tick,
        }
    }
    fn fork_tick(&self) -> u64 {
        match self {
            Self::Request(request, producer) if request_domain(request).includes_voice() => {
                producer.tick
            }
            _ => self.tick(),
        }
    }
}

fn clock_error(error: ClockError) -> io::Error {
    io::Error::other(error.to_string())
}

#[allow(clippy::too_many_lines)]
/// Ordering domains for held requests. A stop capable of matching a dialogue
/// key joins the SE and voice domains, so it cannot overtake either play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoldDomain {
    Se,
    Bgm(i32),
    Voice,
    SeAndVoice,
}

impl HoldDomain {
    fn includes_voice(self) -> bool {
        matches!(self, Self::Voice | Self::SeAndVoice)
    }
    fn overlaps(self, other: Self) -> bool {
        self == other
            || matches!(
                (self, other),
                (Self::SeAndVoice, Self::Se | Self::Voice)
                    | (Self::Se | Self::Voice, Self::SeAndVoice)
            )
    }
}

/// One request waiting for the asset it named.
struct HeldRequest {
    request: TickAudioRequest,
    key: Option<AssetKey>,
    domain: HoldDomain,
    producer: VoiceProducerStamp,
    secondary_key: Option<AssetKey>,
    admission_floor: u64,
}

/// The asset a request cannot sound without, if it names one.
fn request_asset(request: &TickAudioRequest) -> Option<AssetKey> {
    match &request.kind {
        AudioRequestKind::Se(AudioRequest::PlaySe(play)) if matches!(play.bank, -2 | -3) => {
            Some(AssetKey::FileSe {
                bank: play.bank,
                alias: play.id,
            })
        }
        AudioRequestKind::Se(AudioRequest::PlaySe(play)) if play.bank >= 0 => {
            Some(AssetKey::Bank(play.bank))
        }
        AudioRequestKind::Bgm(BgmRequest::Set(info)) if info.music != 0 => {
            Some(AssetKey::Bgm(info.music))
        }
        AudioRequestKind::Voice(voice) => Some(AssetKey::Voice(voice.alias)),
        _ => None,
    }
}

fn request_domain(request: &TickAudioRequest) -> HoldDomain {
    match &request.kind {
        AudioRequestKind::Se(AudioRequest::StopSe { key, mask, .. })
            if key & !mask == 0 && (0xa000_0000 & mask & 0xf000_0000) == (key & 0xf000_0000) =>
        {
            HoldDomain::SeAndVoice
        }
        AudioRequestKind::Se(_) => HoldDomain::Se,
        AudioRequestKind::Bgm(command) => HoldDomain::Bgm(match command {
            BgmRequest::Set(info) => info.bank,
            BgmRequest::Play { bank }
            | BgmRequest::Stop { bank, .. }
            | BgmRequest::Pause { bank, .. }
            | BgmRequest::Volume { bank, .. } => *bank,
        }),
        AudioRequestKind::Voice(_) => HoldDomain::Voice,
    }
}

/// Submit one request to its schedule and log it for a seek's replay.
#[allow(clippy::too_many_arguments)]
fn submit_and_log(
    timeline: &mut AudioTimeline<'_>,
    shared: &Shared,
    log: &mut Vec<LoggedRequest>,
    next_serial: &mut u64,
    limit: usize,
    mut request: TickAudioRequest,
    producer: VoiceProducerStamp,
    probe: &mut se_output_probe::SeOutputProbe,
) {
    if request_domain(&request).includes_voice() {
        request.tick = request.tick.max(timeline.voice_admission_floor(producer));
    }
    probe.request("submit", &request, timeline.clock().tick());
    submit_request(timeline, shared, &request, producer);
    if log.len() < limit {
        log.push(LoggedRequest {
            serial: *next_serial,
            event: LoggedAudioEvent::Request(request, producer),
        });
        *next_serial += 1;
    } else {
        shared
            .counters
            .request_log_dropped
            .fetch_add(1, Ordering::Relaxed);
    }
}

#[allow(clippy::too_many_arguments)]
fn submit_tick_state_and_log(
    timeline: &mut AudioTimeline<'_>,
    shared: &Shared,
    log: &mut Vec<LoggedRequest>,
    next_serial: &mut u64,
    limit: usize,
    last: &mut Option<(u64, u32, InGameAudioPause)>,
    batch: &TickAudioRequests,
) {
    // Requests in an older batch can still take the existing late-request
    // path. Its watermark control must not rewind the newer published state.
    if last.is_some_and(|(tick, _, _)| batch.tick <= tick)
        || !timeline.submit_tick_state(batch.tick, batch.sync_count, batch.pause)
    {
        return;
    }
    let previous = last.map(|(_, sync, pause)| (sync, pause));
    let current = (batch.sync_count.to_bits(), batch.pause);
    *last = Some((batch.tick, current.0, current.1));
    if previous == Some(current) {
        return;
    }
    if log.len() < limit {
        log.push(LoggedRequest {
            serial: *next_serial,
            event: LoggedAudioEvent::TickState {
                tick: batch.tick,
                sync_count: batch.sync_count,
                pause: batch.pause,
            },
        });
        *next_serial += 1;
    } else {
        shared
            .counters
            .request_log_dropped
            .fetch_add(1, Ordering::Relaxed);
    }
}

/// The lazy arena: the inbox, the music slots it writes into, and the keys a
/// loader has declared but not yet delivered.
struct LazyAssets<'a> {
    inbox: Option<AssetInbox>,
    /// Sized before the timeline borrows it and never grown.
    slots: &'a [OnceLock<PreparedSac>],
    /// Declared and not yet delivered. A request naming one of these is held.
    pending: HashSet<AssetKey>,
    banks: BankHistory,
    voices: VoiceCompletionHistory,
}

/// Receipts kept before the history is folded at a newer replay floor
/// ([`advance_history_floor`]). This used to be a hard bound that stopped the
/// service. One receipt per key survives every fold, so the threshold follows
/// twice the distinct keys a long session has observed, which keeps folding
/// amortized. Each key also names a body resident in a voice library, so the
/// receipts are never the memory that binds.
const VOICE_COMPLETION_BUDGET: usize = 4096;

#[derive(Clone)]
enum VoiceCompletion {
    Pending,
    Ready(PreparedVoice),
    Unavailable,
}

struct VoiceCompletionReceipt {
    tick: u64,
    key: AssetKey,
    completion: VoiceCompletion,
}

/// Actual preparation observations, separate from checkpoint cache presence.
/// Payloads share the library's immutable bytes. The historical boundary is a
/// receipt, never a delay synthesized from device latency or cache warmth.
///
/// At tick `t` a key uses its last-arrived receipt observed at or before `t`.
/// A receipt that arrived before the one selected at the replay floor can
/// therefore never be selected at or after the floor again, which is what
/// [`Self::trim_before`] drops.
#[derive(Default)]
struct VoiceCompletionHistory {
    receipts: Vec<VoiceCompletionReceipt>,
    by_key: HashMap<AssetKey, Vec<usize>>,
    selected: HashMap<AssetKey, Option<usize>>,
    /// Distinct payload bytes the receipts name. Accounting only: the same
    /// bodies are resident in the voice libraries.
    bytes: usize,
    /// The tick `selected` describes for every key outside `dirty`; `None`
    /// makes the next [`Self::apply_at`] visit every key.
    applied_at: Option<u64>,
    /// Keys whose receipts changed since `applied_at`.
    dirty: HashSet<AssetKey>,
    /// Keys by receipt tick. A key's selection can change only when the
    /// applied tick crosses one of its receipts, so a pass visits those alone.
    by_tick: BTreeMap<u64, Vec<AssetKey>>,
}

impl VoiceCompletionHistory {
    fn completion_floor(&self, key: AssetKey, tick: u64) -> u64 {
        let Some(indexes) = self.by_key.get(&key) else {
            return 0;
        };
        let selected = indexes
            .iter()
            .rev()
            .copied()
            .find(|index| self.receipts[*index].tick <= tick);
        if selected.is_some_and(|index| {
            !matches!(self.receipts[index].completion, VoiceCompletion::Pending)
        }) {
            return 0;
        }
        indexes
            .iter()
            .copied()
            .filter(|index| selected.is_none_or(|selected| *index > selected))
            .filter_map(|index| {
                let receipt = &self.receipts[index];
                (receipt.tick > tick && !matches!(receipt.completion, VoiceCompletion::Pending))
                    .then_some(receipt.tick)
            })
            .min()
            .unwrap_or(0)
    }
    fn inspection(&self) -> Vec<VoiceCompletionInspection> {
        self.receipts
            .iter()
            .map(|receipt| VoiceCompletionInspection {
                observed_tick: receipt.tick,
                key: receipt.key,
                state: match &receipt.completion {
                    VoiceCompletion::Pending => VoicePreparationState::Pending,
                    VoiceCompletion::Ready(prepared) => VoicePreparationState::Ready {
                        identity: prepared.1,
                    },
                    VoiceCompletion::Unavailable => VoicePreparationState::Unavailable,
                },
            })
            .collect()
    }
    /// Record one observation. Never refused: a long session folds its oldest
    /// receipts at the replay floor instead of stopping the service.
    fn record(&mut self, tick: u64, key: AssetKey, mut completion: VoiceCompletion) {
        if !matches!(key, AssetKey::Voice(_) | AssetKey::VoiceSecondary(_)) {
            return;
        }
        let mut added_bytes = 0;
        if let VoiceCompletion::Ready(prepared) = &mut completion {
            if let Some(previous) = self
                .by_key
                .get(&key)
                .into_iter()
                .flatten()
                .find_map(|index| match &self.receipts[*index].completion {
                    VoiceCompletion::Ready(previous) if previous.1 == prepared.1 => Some(previous),
                    _ => None,
                })
            {
                *prepared = previous.clone();
            } else {
                added_bytes = prepared.0.len();
            }
        }
        let index = self.receipts.len();
        self.receipts.push(VoiceCompletionReceipt {
            tick,
            key,
            completion,
        });
        self.by_key.entry(key).or_default().push(index);
        self.by_tick.entry(tick).or_default().push(key);
        self.dirty.insert(key);
        self.bytes = self.bytes.saturating_add(added_bytes);
    }

    /// Whether folding at a newer floor is due.
    fn over_budget(&self) -> bool {
        self.receipts.len() >= VOICE_COMPLETION_BUDGET.max(self.by_key.len().saturating_mul(2))
    }

    /// Drop every receipt that no selection at or after `floor` can reach, and
    /// return how many were dropped.
    ///
    /// Per key, the receipt selected at `floor` survives, restamped to tick 0:
    /// at or after the floor it is selected exactly as before, and a
    /// best-effort restore before the floor sees the alias as it stood at the
    /// floor instead of waiting for a load that already happened. Receipts that
    /// arrived after it, including a backward seek's old future, are untouched.
    fn trim_before(&mut self, floor: u64) -> usize {
        let mut first = HashMap::with_capacity(self.by_key.len());
        for (key, indexes) in &self.by_key {
            if let Some(index) = indexes
                .iter()
                .rev()
                .copied()
                .find(|index| self.receipts[*index].tick <= floor)
            {
                first.insert(*key, index);
            }
        }
        let receipts = std::mem::take(&mut self.receipts);
        let before = receipts.len();
        let mut moved = vec![None; before];
        let mut payloads = HashSet::new();
        self.bytes = 0;
        for (index, mut receipt) in receipts.into_iter().enumerate() {
            let start = first.get(&receipt.key).copied();
            if start.is_some_and(|start| index < start) {
                continue;
            }
            if start == Some(index) {
                receipt.tick = 0;
            }
            if let VoiceCompletion::Ready(prepared) = &receipt.completion
                && payloads.insert((receipt.key, prepared.1))
            {
                self.bytes = self.bytes.saturating_add(prepared.0.len());
            }
            moved[index] = Some(self.receipts.len());
            self.receipts.push(receipt);
        }
        self.by_key.clear();
        self.by_tick.clear();
        for (index, receipt) in self.receipts.iter().enumerate() {
            self.by_key.entry(receipt.key).or_default().push(index);
            self.by_tick
                .entry(receipt.tick)
                .or_default()
                .push(receipt.key);
        }
        // The applied tick is at or after the floor, so every cached selection
        // survives. A lost one is only forgotten and visited again.
        let mut lost = Vec::new();
        self.selected.retain(|key, selected| match *selected {
            None => true,
            Some(index) => match moved[index] {
                Some(index) => {
                    *selected = Some(index);
                    true
                }
                None => {
                    lost.push(*key);
                    false
                }
            },
        });
        self.dirty.extend(lost);
        before - self.receipts.len()
    }

    fn restore_at(
        &mut self,
        tick: u64,
        timeline: &mut AudioTimeline<'_>,
        pending: &mut HashSet<AssetKey>,
    ) {
        self.selected.clear();
        self.applied_at = None;
        self.apply_at(tick, timeline, pending);
    }

    /// Install each key's selection at `tick` into the libraries and the
    /// pending set. Only keys whose selection can have changed since the last
    /// pass are visited: those with a new receipt, and those with a receipt
    /// between the two ticks. Every other key would compare equal to its
    /// cached selection and be skipped anyway.
    fn apply_at(
        &mut self,
        tick: u64,
        timeline: &mut AudioTimeline<'_>,
        pending: &mut HashSet<AssetKey>,
    ) {
        let keys: Vec<AssetKey> = match self.applied_at {
            None => {
                self.dirty.clear();
                self.by_key.keys().copied().collect()
            }
            Some(previous) => {
                let mut keys = std::mem::take(&mut self.dirty);
                let (low, high) = (previous.min(tick), previous.max(tick));
                if low < high {
                    for (_, at) in self.by_tick.range(low + 1..=high) {
                        keys.extend(at.iter().copied());
                    }
                }
                keys.into_iter().collect()
            }
        };
        self.applied_at = Some(tick);
        for key in &keys {
            let Some(indexes) = self.by_key.get(key) else {
                continue;
            };
            // Later real completions after a seek may have a smaller EE tick;
            // receipt arrival order resolves that fork, not a numeric timer.
            let selected = indexes
                .iter()
                .rev()
                .copied()
                .find(|index| self.receipts[*index].tick <= tick);
            if self.selected.get(key) == Some(&selected) {
                continue;
            }
            let (alias, library) = match *key {
                AssetKey::Voice(alias) => (alias, timeline.voice_library_mut()),
                AssetKey::VoiceSecondary(alias) => (alias, timeline.arm_secondary_voice_lane()),
                _ => unreachable!("voice completion history owns only dialogue keys"),
            };
            match selected.map(|index| &self.receipts[index].completion) {
                Some(VoiceCompletion::Ready(prepared)) => {
                    library.insert_prepared(alias, prepared.clone());
                    pending.remove(key);
                }
                Some(VoiceCompletion::Unavailable) => {
                    library.remove(alias);
                    pending.remove(key);
                }
                Some(VoiceCompletion::Pending) | None => {
                    library.remove(alias);
                    pending.insert(*key);
                }
            }
            self.selected.insert(*key, selected);
        }
    }
}

fn refresh_voice_hold_floors(
    held: &mut [HeldRequest],
    history: &VoiceCompletionHistory,
    tick: u64,
) {
    for index in 0..held.len() {
        if !held[index].domain.includes_voice() {
            continue;
        }
        let source_floor = [held[index].key, held[index].secondary_key]
            .into_iter()
            .flatten()
            .map(|key| history.completion_floor(key, tick))
            .max()
            .unwrap_or(0);
        let predecessor = held[..index]
            .iter()
            .filter(|entry| entry.domain.overlaps(held[index].domain))
            .map(|entry| entry.admission_floor)
            .max()
            .unwrap_or(0);
        held[index].admission_floor = held[index]
            .admission_floor
            .max(source_floor)
            .max(predecessor);
    }
}

fn voice_service_future(
    timeline: &AudioTimeline<'_>,
    held: &[HeldRequest],
    history: &VoiceCompletionHistory,
    pending_assets: &HashSet<AssetKey>,
) -> [u8; 32] {
    use crate::voice::{fold_u64, fold_usize};
    use crate::voice_schedule::VoiceOperation;
    let mut hash = Digest::new();
    // v2: the receipt count and byte total are no longer folded. No completion
    // is ever refused for capacity, and a history folded at the replay floor
    // describes the same future as one that was not.
    hash.update(b"lycoris-dialogue-worker-future-v2");
    hash.update(&timeline.voice_future_digest());
    let mut word = |value: u32| hash.update(&value.to_le_bytes());
    // An earlier SE hold can delay a fanout stop. Include only its causal
    // dependency closure; this does not fingerprint unrelated SE synthesis.
    let mut relevant_holds = held
        .iter()
        .map(|entry| entry.domain.includes_voice())
        .collect::<Vec<_>>();
    for successor in (0..held.len()).rev() {
        if relevant_holds[successor] {
            for predecessor in 0..successor {
                if held[predecessor].domain.overlaps(held[successor].domain) {
                    relevant_holds[predecessor] = true;
                }
            }
        }
    }
    fold_usize(&mut word, held.len()); // Shared bounded admission capacity.
    fold_usize(
        &mut word,
        relevant_holds.iter().filter(|included| **included).count(),
    );
    let mut keys = std::collections::BTreeSet::new();
    for (entry, included) in held.iter().zip(relevant_holds) {
        if !included {
            continue;
        }
        fold_u64(&mut word, entry.request.tick);
        fold_u64(&mut word, entry.admission_floor);
        fold_u64(&mut word, entry.producer.tick);
        fold_usize(&mut word, entry.producer.order);
        for dependency in [entry.key, entry.secondary_key] {
            match dependency {
                None => word(0),
                Some(AssetKey::Voice(alias)) => {
                    word(1);
                    word(alias);
                    keys.insert((false, alias));
                }
                Some(AssetKey::VoiceSecondary(alias)) => {
                    word(2);
                    word(alias);
                    keys.insert((true, alias));
                }
                Some(AssetKey::Bank(slot)) => {
                    word(3);
                    word(slot as u32);
                }
                Some(AssetKey::FileSe { bank, alias }) => {
                    word(4);
                    word(bank as u32);
                    word(alias);
                }
                Some(AssetKey::Bgm(music)) => {
                    word(5);
                    word(music);
                }
            }
            if let Some(key) = dependency {
                word(u32::from(pending_assets.contains(&key)));
            }
        }
        match &entry.request.kind {
            AudioRequestKind::Voice(request) => {
                word(0);
                request.fold_future(&mut word);
                // Admission dependencies were captured when this hold began.
                // Playback still fans out to every lane armed at dispatch.
                keys.insert((false, request.alias));
                if timeline.secondary_voice_lane() {
                    keys.insert((true, request.alias));
                }
            }
            AudioRequestKind::Se(AudioRequest::StopSe { key, mask, fade }) => {
                word(1);
                word(*key);
                word(*mask);
                word(*fade);
            }
            AudioRequestKind::Se(request) => {
                word(2);
                word(u32::from(request.opcode()));
                match request {
                    AudioRequest::PlaySe(play) => {
                        word(0);
                        word(play.bank as u32);
                        word(play.id);
                        word(play.packed);
                        word(u32::from(play.positional));
                        word(u32::from(play.spatial.is_some()));
                        if let Some(spatial) = play.spatial {
                            fold_u64(&mut word, spatial.token);
                            word(spatial.left as u32);
                            word(spatial.right as u32);
                        }
                        word(play.params.p5 as u32);
                        word(u32::from(play.params.p6));
                        word(u32::from(play.params.p7));
                        word(play.params.p8 as u32);
                    }
                    AudioRequest::Spatial(spatial) => {
                        word(1);
                        fold_u64(&mut word, spatial.token);
                        word(spatial.left as u32);
                        word(spatial.right as u32);
                    }
                    AudioRequest::Stack { pushed, fade } => {
                        word(2);
                        word(u32::from(*pushed));
                        word(*fade);
                    }
                    AudioRequest::LoadBank { slot, alias } => {
                        word(3);
                        word(*slot as u32);
                        word(*alias);
                    }
                    AudioRequest::Bgm { operands, .. }
                    | AudioRequest::Positional { operands, .. }
                    | AudioRequest::Other { operands, .. } => {
                        word(4);
                        fold_usize(&mut word, operands.len());
                        for operand in operands {
                            fold_u64(&mut word, *operand as u64);
                        }
                    }
                    AudioRequest::StopSe { .. } => unreachable!("stops folded above"),
                }
            }
            _ => unreachable!("a dialogue hold can depend only on SE or voice requests"),
        }
    }
    for pending in timeline.voice_future_inspection().pending {
        if let VoiceOperation::Play(request) = pending.operation {
            keys.insert((false, request.alias));
            if timeline.secondary_voice_lane() {
                keys.insert((true, request.alias));
            }
        }
    }
    fold_usize(&mut word, keys.len());
    for (secondary, alias) in keys {
        word(u32::from(secondary));
        word(alias);
        let key = if secondary {
            AssetKey::VoiceSecondary(alias)
        } else {
            AssetKey::Voice(alias)
        };
        let indexes = history
            .by_key
            .get(&key)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let selected = indexes
            .iter()
            .rev()
            .copied()
            .find(|index| history.receipts[*index].tick <= timeline.clock().tick());
        let relevant = indexes
            .iter()
            .copied()
            .filter(|index| {
                Some(*index) == selected
                    || (selected.is_none_or(|selected| *index > selected)
                        && history.receipts[*index].tick > timeline.clock().tick())
            })
            .collect::<Vec<_>>();
        fold_usize(&mut word, relevant.len());
        for index in relevant {
            let receipt = &history.receipts[index];
            let future = receipt.tick > timeline.clock().tick();
            word(u32::from(future));
            if future {
                fold_u64(&mut word, receipt.tick);
            }
            match &receipt.completion {
                VoiceCompletion::Pending => word(0),
                VoiceCompletion::Unavailable => word(1),
                VoiceCompletion::Ready(prepared) => {
                    word(2);
                    for bytes in prepared.1.chunks_exact(4) {
                        word(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
                    }
                }
            }
        }
    }
    hash.finish()
}

struct BankChange {
    stamp: BankStamp,
    ready: Option<Option<SeBank>>,
}

/// Residency follows committed audio ticks, including silent seek replay.
/// Payloads stay here until their history is invalidated or the replay floor
/// passes them; a delivery never replaces a bank merely because simulation/IO
/// is ahead of the consumer.
///
/// `base` is the residency every restore starts from: the initial set plus
/// every change folded at the replay floor ([`Self::fold_before`]).
struct BankHistory {
    base: SeBankSet,
    changes: Vec<BankChange>,
    applied: HashSet<u64>,
}

/// Bank changes, and the container bytes they hold, retained before the
/// history is folded at a newer replay floor ([`advance_history_floor`]).
/// These used to be hard bounds that stopped the service.
const BANK_HISTORY_ENTRIES: usize = 512;
const BANK_HISTORY_BYTES: usize = 128 * 1024 * 1024;

impl BankHistory {
    fn new(base: SeBankSet) -> Self {
        Self {
            base,
            changes: Vec::new(),
            applied: HashSet::new(),
        }
    }

    /// Container bytes the unfolded changes hold.
    fn retained_bytes(&self) -> usize {
        self.changes
            .iter()
            .filter_map(|change| change.ready.as_ref()?.as_ref())
            .map(|bank| bank.bytes().len())
            .sum()
    }

    /// Whether folding at a newer floor is due.
    fn over_budget(&self) -> bool {
        self.changes.len() >= BANK_HISTORY_ENTRIES || self.retained_bytes() >= BANK_HISTORY_BYTES
    }

    /// Fold into `base` the changes every restore at or after `floor` applies
    /// first, and return how many were folded.
    ///
    /// A change of `generation` stamped before `floor` that was delivered and
    /// already applied to the live residency is applied to `base` exactly as
    /// [`Self::restore_before`] would apply it, then dropped. Folding stops at
    /// the first such change still pending or not yet applied, so the order in
    /// which a restore applies changes never changes. Other generations stay.
    fn fold_before(&mut self, generation: u64, floor: u64) -> usize {
        let mut blocked = false;
        let mut folded = 0;
        let mut kept = Vec::with_capacity(self.changes.len());
        for change in std::mem::take(&mut self.changes) {
            if blocked || change.stamp.generation != generation || change.stamp.tick >= floor {
                kept.push(change);
                continue;
            }
            let stamp = change.stamp;
            match change.ready {
                Some(bank) if self.applied.contains(&stamp.revision) => {
                    // The same reaffirmation rule `apply` uses.
                    let same = self.base.slot(stamp.slot).map(SeBank::label)
                        == bank.as_ref().map(SeBank::label);
                    if !same {
                        match bank {
                            Some(bank) => self.base.insert(bank),
                            None => self.base.retire(stamp.slot),
                        }
                    }
                    self.applied.remove(&stamp.revision);
                    folded += 1;
                }
                ready => {
                    blocked = true;
                    kept.push(BankChange { stamp, ready });
                }
            }
        }
        self.changes = kept;
        folded
    }

    fn waiting(&self, generation: u64, tick: u64) -> Option<i32> {
        self.changes
            .iter()
            .find(|change| {
                change.stamp.generation == generation
                    && change.stamp.tick <= tick
                    && change.ready.is_none()
            })
            .map(|change| change.stamp.slot)
    }

    fn apply(
        &mut self,
        generation: u64,
        tick: u64,
        banks: &mut SeBankSet,
        mut timeline: Option<&mut AudioTimeline<'_>>,
    ) -> io::Result<()> {
        if let Some(slot) = self.waiting(generation, tick) {
            return Err(io::Error::other(format!(
                "SE bank {slot} is still pending at replay tick {tick}"
            )));
        }
        for change in &self.changes {
            if change.stamp.generation != generation
                || change.stamp.tick > tick
                || !self.applied.insert(change.stamp.revision)
            {
                continue;
            }
            let Some(bank) = &change.ready else {
                continue;
            };
            let slot = change.stamp.slot;
            // A seek can re-declare the already resident map. Reaffirming that
            // identity must not stop the map's restored live sequences.
            let same = banks.slot(slot).map(SeBank::label) == bank.as_ref().map(SeBank::label);
            if same {
                continue;
            }
            if slot == 8
                && let Some(timeline) = timeline.as_mut()
            {
                timeline.stop_bank_type_se(slot);
            }
            match bank {
                Some(bank) => banks.insert(bank.clone()),
                None => banks.retire(slot),
            }
        }
        Ok(())
    }

    fn restore_before(
        &mut self,
        generation: u64,
        tick: u64,
        banks: &mut SeBankSet,
    ) -> io::Result<()> {
        *banks = self.base.clone();
        self.applied.clear();
        if tick > 0 {
            self.apply(generation, tick - 1, banks, None)?;
        }
        Ok(())
    }

    fn fork(&mut self, previous: u64, next: u64, tick: u64) {
        self.changes
            .retain(|change| change.stamp.generation != previous || change.stamp.tick < tick);
        for change in &mut self.changes {
            if change.stamp.generation == previous {
                change.stamp.generation = next;
            }
        }
    }
}

/// Take everything a loader thread has delivered and install it.
///
/// Runs between ticks, on the worker, never in a callback and never inside
/// `render_tick`. A `Pending` arms the hold for one key; a delivery clears it.
fn drain_assets<'a>(
    lazy: &mut LazyAssets<'a>,
    timeline: &mut AudioTimeline<'a>,
    banks: &mut SeBankSet,
    shared: &Shared,
    notes: &mut Vec<Diagnostic>,
    generation: u64,
) -> io::Result<()> {
    let slots = lazy.slots;
    let pending = &mut lazy.pending;
    let Some(inbox) = lazy.inbox.as_ref() else {
        return Ok(());
    };
    while let Ok(event) = inbox.receiver.try_recv() {
        match event {
            AssetEvent::Pending(key) => {
                lazy.voices
                    .record(timeline.clock().tick(), key, VoiceCompletion::Pending);
                pending.insert(key);
            }
            AssetEvent::FileSe {
                bank,
                alias,
                container,
            } => {
                let key = AssetKey::FileSe { bank, alias };
                pending.remove(&key);
                match SeBank::load(bank, format!("file:{bank}/{alias}"), container) {
                    Ok(asset) => {
                        banks.insert_file(bank, alias, asset);
                        shared
                            .counters
                            .assets_loaded
                            .fetch_add(1, Ordering::Relaxed);
                    }
                    Err(error) => {
                        shared
                            .counters
                            .assets_refused
                            .fetch_add(1, Ordering::Relaxed);
                        notes.push(Diagnostic {
                            code: "audio.asset-refused",
                            detail: format!("{}: {error}", key.label()),
                        });
                    }
                }
            }
            AssetEvent::Bank(bank) => {
                let key = AssetKey::Bank(bank.slot());
                lazy.banks.base.insert(bank.clone());
                banks.insert(bank);
                pending.remove(&key);
                shared
                    .counters
                    .assets_loaded
                    .fetch_add(1, Ordering::Relaxed);
            }
            AssetEvent::BankPending(stamp) => {
                if stamp.generation < generation {
                    continue;
                }
                lazy.banks.changes.push(BankChange { stamp, ready: None });
                lazy.banks
                    .changes
                    .sort_by_key(|change| (change.stamp.tick, change.stamp.revision));
            }
            AssetEvent::BankReady {
                stamp,
                bank,
                reason,
            } => {
                if stamp.generation < generation {
                    continue;
                }
                if let Some(change) = lazy
                    .banks
                    .changes
                    .iter_mut()
                    .find(|change| change.stamp == stamp)
                {
                    if bank.is_some() {
                        shared
                            .counters
                            .assets_loaded
                            .fetch_add(1, Ordering::Relaxed);
                    }
                    change.ready = Some(bank);
                    if let Some(reason) = reason {
                        shared
                            .counters
                            .assets_unavailable
                            .fetch_add(1, Ordering::Relaxed);
                        notes.push(Diagnostic {
                            code: "audio.asset-unavailable",
                            detail: format!(
                                "SE bank {} at tick {}: {reason}",
                                stamp.slot, stamp.tick
                            ),
                        });
                    }
                }
            }
            AssetEvent::Voice { alias, container } => {
                let prepared = VoiceLibrary::prepare(container);
                lazy.voices.record(
                    timeline.clock().tick(),
                    AssetKey::Voice(alias),
                    VoiceCompletion::Ready(prepared.clone()),
                );
                timeline
                    .voice_library_mut()
                    .insert_prepared(alias, prepared);
                pending.remove(&AssetKey::Voice(alias));
                shared
                    .counters
                    .assets_loaded
                    .fetch_add(1, Ordering::Relaxed);
            }
            AssetEvent::VoiceSecondary { alias, container } => {
                let prepared = VoiceLibrary::prepare(container);
                lazy.voices.record(
                    timeline.clock().tick(),
                    AssetKey::VoiceSecondary(alias),
                    VoiceCompletion::Ready(prepared.clone()),
                );
                timeline
                    .arm_secondary_voice_lane()
                    .insert_prepared(alias, prepared);
                pending.remove(&AssetKey::VoiceSecondary(alias));
                shared
                    .counters
                    .assets_loaded
                    .fetch_add(1, Ordering::Relaxed);
            }
            AssetEvent::Bgm { music, prepared } => {
                let slot = music
                    .checked_sub(1)
                    .and_then(|index| usize::try_from(index).ok())
                    .and_then(|index| slots.get(index));
                if let Some(slot) = slot {
                    // A track may be delivered again after a seek or loader
                    // retry. Its stable source ID must not consume another
                    // lifetime slot or invalidate an active decoder's borrow.
                    let held = slot.get_or_init(|| {
                        shared
                            .counters
                            .assets_loaded
                            .fetch_add(1, Ordering::Relaxed);
                        prepared
                    });
                    timeline.bgm_library_mut().insert(BgmSource {
                        music,
                        input: held.input(),
                        tables: held.tables(),
                    });
                } else {
                    shared
                        .counters
                        .assets_refused
                        .fetch_add(1, Ordering::Relaxed);
                    notes.push(Diagnostic {
                        code: "audio.asset-refused",
                        detail: format!(
                            "music {music} is outside the native catalog 1..={}",
                            crate::bgm_schedule::MUSIC_COUNT
                        ),
                    });
                }
                pending.remove(&AssetKey::Bgm(music));
            }
            AssetEvent::Unavailable { key, reason } => {
                lazy.voices
                    .record(timeline.clock().tick(), key, VoiceCompletion::Unavailable);
                pending.remove(&key);
                shared
                    .counters
                    .assets_unavailable
                    .fetch_add(1, Ordering::Relaxed);
                notes.push(Diagnostic {
                    code: "audio.asset-unavailable",
                    detail: format!("{}: {reason}", key.label()),
                });
            }
        }
    }
    Ok(())
}

struct WorkerTiming {
    origin: Instant,
    boundary: Instant,
    maxima: [u64; 8],
    slow: Vec<(usize, u64, u64, u64, u64)>,
}

impl WorkerTiming {
    const LABELS: [&'static str; 8] = [
        "control",
        "assets",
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
            maxima: [0; 8],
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

/// Rows one probe retains before it starts counting drops instead. A 20,000-Run
/// event renders 20,001 blocks, so this is an order of magnitude of headroom
/// and it is still a bound: the probe allocates once and never grows past it.
const PROBE_ROW_LIMIT: usize = 262_144;
/// Ticks the arrival/want maps hold before they are cleared wholesale. Both are
/// drained by the row that consumes them; this bounds the residue of ticks that
/// were wanted or delivered and never rendered (a stop, a seek, a refusal).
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
    /// `drain_assets` on the same pass: what the lazy-residency loader thread
    /// delivered into the timeline, on this thread.
    assets_micros: u64,
    /// `BankHistory::apply`: map/keep/event bank activation and the map-change
    /// SE stops it performs.
    bank_apply_micros: u64,
    lead_before: u64,
    lead_after: u64,
    missing_frames: u64,
    se_sounding: u32,
    voice_sounding: u32,
    bgm_sounding: u32,
    bgm_starved: u32,
    held_requests: u32,
    pending_assets: u32,
    accepted: bool,
    native_bgm: Option<crate::bgm_output::BgmConsumerProbe>,
}

/// Per-pass costs a row takes when it is finally produced.
#[derive(Clone, Copy, Default)]
struct ProbePass {
    source_poll_micros: u64,
    assets_micros: u64,
    bank_apply_micros: u64,
}

/// `LYCORIS_AUDIO_WORKER_PROBE=<file>`: the service worker's own per-block
/// trace, off unless the switch names a file.
///
/// It answers the questions a missing-frame count cannot: how long each block
/// waited between falling due and being submitted, when the producer's batch
/// for that tick actually arrived, what the lazy-residency loader was doing on
/// this thread, what the mixer cost and over how many sounding voices, what
/// bank activation (and its map-change SE stops) cost, and how long the
/// publication mutex the simulation thread writes under held this worker up.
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
submit_micros,source_poll_micros,assets_micros,bank_apply_micros,lead_before,lead_after,\
missing_frames,se_sounding,voice_sounding,bgm_sounding,bgm_starved,held_requests,\
pending_assets,accepted,native_bgm_present,native_bgm_attachment,native_bgm_service_serial,\
native_bgm_span_serial,native_bgm_source_frames,native_bgm_queued_frames,\
native_bgm_staged_batches,native_bgm_overrun";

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

    fn add_assets(&mut self, micros: u64) {
        self.pass.assets_micros = self.pass.assets_micros.saturating_add(micros);
    }

    fn add_bank_apply(&mut self, micros: u64) {
        self.pass.bank_apply_micros = self.pass.bank_apply_micros.saturating_add(micros);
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
        held_requests: usize,
        pending_assets: usize,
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
        // carried the watermark past it, and the remaining arrivals are all at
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
            assets_micros: self.pass.assets_micros,
            bank_apply_micros: self.pass.bank_apply_micros,
            lead_before,
            lead_after,
            missing_frames,
            se_sounding: report.se.sounding as u32,
            voice_sounding: report.voice.sounding as u32,
            bgm_sounding: report.bgm.sounding as u32,
            bgm_starved: report.bgm_starved_frames as u32,
            held_requests: held_requests as u32,
            pending_assets: pending_assets as u32,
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
                "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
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
                row.assets_micros,
                row.bank_apply_micros,
                row.lead_before,
                row.lead_after,
                row.missing_frames,
                row.se_sounding,
                row.voice_sounding,
                row.bgm_sounding,
                row.bgm_starved,
                row.held_requests,
                row.pending_assets,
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
                 render_micros={} submit_micros={} source_poll_micros={} assets_micros={} \
                 bank_apply_micros={} lead_before={} missing_frames={}",
                row.tick,
                row.due_to_submit_micros,
                row.producer_wait_micros,
                row.lead_wait_micros,
                row.wanted_micros,
                row.batch_micros,
                row.render_micros,
                row.submit_micros,
                row.source_poll_micros,
                row.assets_micros,
                row.bank_apply_micros,
                row.lead_before,
                row.missing_frames,
            ),
        });
    }
    notes
}

fn run_worker<S, K>(
    config: ServiceConfig,
    assets: AudioAssets,
    inbox: Option<AssetInbox>,
    mut source: S,
    mut sink: K,
    shared: &Shared,
    commands: &Receiver<ServiceCommand>,
) -> io::Result<ServiceReport>
where
    S: AudioRequestSource,
    K: BlockSink,
{
    let AudioAssets {
        bgm,
        voices,
        voices_secondary,
        mut banks,
    } = assets;
    // Sized here, before the timeline borrows it, and never grown: a stream
    // delivered mid-run is written into a slot whose address the library can
    // already hold. `OnceLock` is what makes that safe rather than clever.
    let bgm_slots: Vec<OnceLock<PreparedSac>> =
        (0..BGM_CATALOG_SLOTS).map(|_| OnceLock::new()).collect();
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
    timeline.set_accuracy_strict(config.accuracy_strict);
    let mut voice_history = VoiceCompletionHistory::default();
    for (music, prepared) in &bgm {
        timeline.bgm_library_mut().insert(BgmSource {
            music: *music,
            input: prepared.input(),
            tables: prepared.tables(),
        });
    }
    for (alias, bytes) in voices {
        timeline.voice_library_mut().insert(alias, bytes);
        voice_history.record(
            0,
            AssetKey::Voice(alias),
            VoiceCompletion::Ready(
                timeline
                    .voice_library_mut()
                    .prepared(alias)
                    .expect("initial voice was prepared"),
            ),
        );
    }
    // The second lane is armed by any of three things: prepared second-lane
    // containers, the explicit config switch (a lazy loader that has not read
    // one yet), or a sink that has a second endpoint. None of them true is the
    // mode off, and then the timeline is exactly the single-laned one.
    let dual_lane = config.dual_voice_lane || !voices_secondary.is_empty() || sink.has_secondary();
    if dual_lane {
        let library = timeline.arm_secondary_voice_lane();
        for (alias, bytes) in voices_secondary {
            library.insert(alias, bytes);
            voice_history.record(
                0,
                AssetKey::VoiceSecondary(alias),
                VoiceCompletion::Ready(
                    library
                        .prepared(alias)
                        .expect("initial secondary voice was prepared"),
                ),
            );
        }
    }

    let mut scratch = vec![0i16; block_frames * 2];
    let mut block: Vec<StereoFrame> = vec![[0i16; 2]; block_frames];
    // Lane 2's scratch and block, allocated only when the lane exists.
    let mut scratch_secondary = if dual_lane {
        vec![0i16; block_frames * 2]
    } else {
        Vec::new()
    };
    let mut block_secondary: Vec<StereoFrame> = if dual_lane {
        vec![[0i16; 2]; block_frames]
    } else {
        Vec::new()
    };
    let submit_secondary = dual_lane && sink.has_secondary();
    let mut pending: Option<usize> = None;
    let mut pending_bgm_delivery: Option<BgmServiceDelivery> = None;
    let mut pending_tick_batch: Option<TickAudioRequests> = None;
    let mut retained: Vec<Retained<'_>> = Vec::new();
    let mut log: Vec<LoggedRequest> = Vec::new();
    let mut next_serial = 0u64;
    let mut next_producer_serial = 0u64;
    let mut last_tick_state = None;
    let mut ticks: Vec<TickRecord> = Vec::new();
    let mut seeks: Vec<SeekRecord> = Vec::new();
    let mut recoveries: Vec<RecoveryRecord> = Vec::new();
    let mut notes: Vec<Diagnostic> = Vec::new();

    let mut generation = config.generation;
    let mut bgm_attachment = None;
    // When a qualified sound owner's physical BGM overrun began.
    let mut bgm_overrun_since: Option<Instant> = None;
    let mut published_through: Option<u64> = None;
    let mut state = ServiceState::Priming;
    let mut reconstruction: Option<(u64, Sender<io::Result<()>>)> = None;
    let mut effects_completions: Vec<(u64, Sender<()>)> = Vec::new();
    let mut reconstruction_holds: VecDeque<HostAudioHold> = VecDeque::new();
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
    let mut asset_wait: Option<(u64, Instant)> = None;
    let mut asset_wait_notes = 64usize;
    let asset_wait_limit = Duration::from_nanos(
        u64::try_from(
            u128::from(config.asset_hold_ticks.max(1))
                .saturating_mul(u128::from(config.tick_rate_denominator))
                .saturating_mul(1_000_000_000)
                / u128::from(config.tick_rate_numerator.max(1)),
        )
        .unwrap_or(u64::MAX),
    );
    let mut source_finished = false;
    let mut lazy = LazyAssets {
        inbox,
        slots: &bgm_slots,
        pending: HashSet::new(),
        banks: BankHistory::new(banks.clone()),
        voices: voice_history,
    };
    let mut held: Vec<HeldRequest> = Vec::new();
    let mut late_notes = 16usize;

    if let Some(limit) = config.faults.clamp_queue_device_frames {
        notes.push(Diagnostic {
            code: "audio.service.fault_injected",
            detail: format!("the sink queue was clamped to {limit} device frames"),
        });
    }

    shared.counters.state.store(state.code(), Ordering::Release);

    // The first checkpoint is the initial state, always retained: plan §3 makes
    // eviction cost seek time, never correctness — for every destination at or
    // after the replay floor (`advance_history_floor`). Until a history budget
    // is first exceeded, that floor is this initial tick.
    retained.push(Retained {
        tick: timeline.clock().tick(),
        log_serial: 0,
        checkpoint: timeline.checkpoint(),
    });
    let mut history_floor = timeline.clock().tick();
    // The seek log folds at its configured limit; this hard bound only applies
    // while no newer checkpoint exists to fold at, and then refuses the newest.
    let log_hard_limit = config.request_log_limit.saturating_mul(2);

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
                Ok(ServiceCommand::BeginBgmReconstruction {
                    attachment,
                    target_tick,
                    complete,
                }) => {
                    let result = if bgm_attachment.is_some_and(|previous| attachment < previous) {
                        Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "native BGM reconstruction carries a stale attachment",
                        ))
                    } else {
                        sink.pause()?;
                        pending = None;
                        timeline.begin_bgm_reconstruction(attachment, target_tick)
                    };
                    if result.is_ok() {
                        bgm_attachment = Some(attachment);
                        *shared
                            .bgm_overrun
                            .lock()
                            .unwrap_or_else(|error| error.into_inner()) = None;
                        if reconstruction.is_none() {
                            state = ServiceState::Paused;
                        }
                    }
                    let _ = complete.send(result);
                }
                Ok(ServiceCommand::FinishBgmReconstruction {
                    attachment,
                    cut,
                    complete,
                }) => {
                    let result = timeline.finish_bgm_reconstruction(attachment, cut);
                    if result.is_ok() && reconstruction.is_none() {
                        state = ServiceState::Paused;
                    }
                    let _ = complete.send(result);
                }
                Ok(ServiceCommand::DetachBgmDelivery {
                    attachment,
                    cut,
                    complete,
                }) => {
                    let result = timeline.detach_bgm_delivery(attachment, cut);
                    if result.is_ok() {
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
                            "native BGM rebind carries a stale attachment",
                        ))
                    } else {
                        timeline.rebind_bgm_delivery(attachment, cut, iop_frame)
                    };
                    if result.is_ok() {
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
                                    "native BGM delivery reattached as epoch {attachment} at service {}",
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
                Ok(ServiceCommand::Reconstruct {
                    tick,
                    holds,
                    ready,
                    complete,
                }) => {
                    if timeline.clock().tick() != 0
                        || started_device
                        || pending.is_some()
                        || reconstruction.is_some()
                    {
                        let _ = ready.send(Err(io::Error::other(
                            "audio reconstruction requires a fresh, unpublished service",
                        )));
                        continue;
                    }
                    sink.pause()?;
                    reconstruction_holds = holds.iter().copied().collect();
                    *shared
                        .host
                        .journal
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = holds;
                    reconstruction = Some((tick, complete));
                    state = ServiceState::Seeking;
                    let _ = ready.send(Ok(()));
                }
                Ok(ServiceCommand::HostHolds(reply)) => {
                    let _ = reply.send(
                        shared
                            .host
                            .journal
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .clone(),
                    );
                }
                Ok(ServiceCommand::Pause) => {
                    if let Some((_, complete)) = reconstruction.take() {
                        let _ = complete.send(Err(io::Error::other(
                            "audio reconstruction was paused before completion",
                        )));
                    }
                    if !matches!(state, ServiceState::Paused | ServiceState::Stopped) {
                        sink.pause()?;
                        state = ServiceState::Paused;
                        // A user pause is not a stalled endpoint. Resume
                        // starts a fresh bounded wait for the same EOF fence.
                        drain_started = None;
                        asset_wait = None;
                    }
                }
                Ok(ServiceCommand::Resume) => {
                    if reconstruction.is_some() {
                        continue;
                    }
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
                Ok(ServiceCommand::Seek {
                    tick,
                    generation: to,
                }) => {
                    if let Some((_, complete)) = reconstruction.take() {
                        let _ = complete.send(Err(io::Error::other(
                            "audio reconstruction was interrupted by a seek",
                        )));
                    }
                    if to <= generation {
                        shared
                            .counters
                            .seeks_refused
                            .fetch_add(1, Ordering::Relaxed);
                        notes.push(Diagnostic {
                            code: "audio.service.seek_refused",
                            detail: format!(
                                "a seek to tick {tick} carried generation {to}, which is not newer \
                                 than {generation}; a seek is what a new generation is for"
                            ),
                        });
                        continue;
                    }
                    state = ServiceState::Seeking;
                    shared.counters.state.store(state.code(), Ordering::Release);
                    let record = perform_seek(
                        SeekContext {
                            config: &config,
                            banks: &mut banks,
                            bank_history: &mut lazy.banks,
                            voice_history: &mut lazy.voices,
                            voice_pending: &mut lazy.pending,
                            shared,
                            tick,
                            generation: to,
                            previous_generation: generation,
                        },
                        &mut timeline,
                        &mut sink,
                        &retained,
                        &log,
                        &mut scratch,
                        &mut ticks,
                    )?;
                    if record.backwards && record.from_tick < history_floor {
                        // Only the initial state can predate the floor, and the
                        // replay inputs before the floor were folded away: the
                        // destination is approximate, never a failure. From here
                        // the run itself is the history again.
                        shared
                            .counters
                            .seeks_before_history_floor
                            .fetch_add(1, Ordering::Relaxed);
                        notes.push(Diagnostic {
                            code: "audio.service.seek_before_history_floor",
                            detail: format!(
                                "a seek to tick {tick} restored the initial state at tick {}; the \
                                 replay history before the floor at tick {history_floor} was \
                                 folded, so sound already playing at the destination may be \
                                 missing",
                                record.from_tick
                            ),
                        });
                    }
                    history_floor = history_floor.min(tick);
                    shared.host.mode.store(0, Ordering::Release);
                    shared
                        .host
                        .journal
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .retain(|hold| hold.tick <= tick);
                    lazy.banks.fork(generation, to, tick);
                    generation = to;
                    published_through = None;
                    pending = None;
                    monotonic_playback = 0;
                    // Session seek re-emits destination-forward publications.
                    // A pre-target producer still waiting for actual admission
                    // must survive independently of the transport epoch.
                    held.retain(|entry| {
                        entry.domain.includes_voice() && entry.producer.tick < tick
                    });
                    refresh_voice_hold_floors(&mut held, &lazy.voices, tick);
                    // Everything the log holds for a tick at or after the
                    // destination is the old generation's; the session replays
                    // and re-emits it. A checkpoint past the destination
                    // describes a future the new generation may not repeat.
                    log.retain(|entry| entry.event.fork_tick() < tick);
                    last_tick_state = None;
                    retained.retain(|entry| entry.tick <= tick);
                    if retained.is_empty() {
                        retained.push(Retained {
                            tick: timeline.clock().tick(),
                            log_serial: next_serial,
                            checkpoint: timeline.checkpoint(),
                        });
                    }
                    shared.counters.seeks.fetch_add(1, Ordering::Relaxed);
                    shared
                        .counters
                        .seek_gap_frames
                        .fetch_add(record.gap_frames, Ordering::Relaxed);
                    seeks.push(record);
                    // The device was re-primed: fill it again before it runs.
                    started_device = false;
                    end_marked = false;
                    drain_started = None;
                    source_wait = None;
                    asset_wait = None;
                    state = ServiceState::Priming;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'outer,
            }
        }
        shared.counters.state.store(state.code(), Ordering::Release);

        // Fixed-EE source batches use an independent bounded lane. Poll it
        // even while paused or ordinary publications are waiting for assets.
        // One fixed delivery per pass lets its missing ordinary predecessor
        // enter before successors occupy the bounded reorder reservation.
        if let Some(delivery) = pending_bgm_delivery
            .take()
            .or_else(|| source.next_bgm_service())
        {
            if timeline.bgm_admission_waits_for_render(&delivery.batch) {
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

        // A qualified sound owner cannot fall back to a silent native BGM
        // bus after physical delivery was detached: its render gate waits for
        // the host's explicit rebind (RebindBgmDelivery). Stop the physical
        // worker at that fault only when no rebind follows; canonical source
        // work keeps its own ledger either way.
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
                        "qualified source sound delivery stopped: {:?} at service {} ({} spans, {} PCM bytes), not rebound within {:.1} s",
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
            state = ServiceState::Recovering;
            shared.counters.state.store(state.code(), Ordering::Release);
            let gap = sink.recover(cause)?;
            let resume_sample = shared.host.logical_sample(gap.timeline_sample_resumed_at);
            let destination = sample_to_tick(&config, resume_sample);
            if resume_sample != gap.timeline_sample_resumed_at {
                sink.reprime_at(resume_sample)?;
            }
            shared.host.clear_output();
            let skipped = replay_silently(
                &config,
                &mut banks,
                &mut lazy.banks,
                &mut lazy.voices,
                &mut lazy.pending,
                shared,
                &mut timeline,
                &mut scratch,
                destination,
                &mut ticks,
                generation,
                generation,
                false,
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
            asset_wait = None;
            state = ServiceState::Priming;
            shared.counters.state.store(state.code(), Ordering::Release);
        }

        timing.mark(
            0,
            timeline.clock().tick(),
            sink.cursor()
                .saturating_sub(sink.consumed_timeline_sample()),
        );
        // --- assets a loader thread finished -------------------------------
        let assets_started = probe.on().then(Instant::now);
        drain_assets(
            &mut lazy,
            &mut timeline,
            &mut banks,
            shared,
            &mut notes,
            generation,
        )?;
        if let Some(started) = assets_started {
            probe.add_assets(started.elapsed().as_micros() as u64);
        }
        lazy.voices
            .apply_at(timeline.clock().tick(), &mut timeline, &mut lazy.pending);
        refresh_voice_hold_floors(&mut held, &lazy.voices, timeline.clock().tick());
        timing.mark(
            1,
            timeline.clock().tick(),
            sink.cursor()
                .saturating_sub(sink.consumed_timeline_sample()),
        );

        // --- requests held for an asset that has now landed ----------------
        {
            let now = timeline.clock().tick();
            let mut index = 0;
            while index < held.len() {
                let domain = held[index].domain;
                // Nothing in a domain overtakes what is still held in front of
                // it: the order the interpreter produced is the order the
                // schedules see.
                if held[..index]
                    .iter()
                    .any(|other| other.domain.overlaps(domain))
                {
                    index += 1;
                    continue;
                }
                let waiting = held[index]
                    .key
                    .is_some_and(|key| lazy.pending.contains(&key))
                    || held[index]
                        .secondary_key
                        .is_some_and(|key| lazy.pending.contains(&key));
                if waiting {
                    index += 1;
                    continue;
                }
                let mut entry = held.remove(index);
                let admitted_tick = now.max(entry.admission_floor).max(entry.request.tick);
                if entry.request.tick < admitted_tick {
                    let displaced = admitted_tick - entry.request.tick;
                    shared.counters.assets_late.fetch_add(1, Ordering::Relaxed);
                    shared
                        .counters
                        .assets_late_ticks
                        .fetch_add(displaced, Ordering::Relaxed);
                    if late_notes > 0 {
                        late_notes -= 1;
                        notes.push(Diagnostic {
                            code: "audio.asset-late",
                            detail: format!(
                                "the request tick {} made of {} was admitted for tick {admitted_tick}, {displaced} \
                                 Run(s) late: the request arrived after its own tick",
                                entry.request.tick,
                                entry
                                    .key
                                    .map_or_else(|| "its domain".to_owned(), AssetKey::label),
                            ),
                        });
                    }
                    // It runs now. Submitting it under its original tick would
                    // be a late *event* — a request for a tick already rendered
                    // — which is a different fault and is counted separately.
                }
                entry.request.tick = admitted_tick;
                submit_and_log(
                    &mut timeline,
                    shared,
                    &mut log,
                    &mut next_serial,
                    log_hard_limit,
                    entry.request,
                    entry.producer,
                    &mut se_output_probe,
                );
            }
        }

        // --- requests ------------------------------------------------------
        if !source_finished {
            let ceiling = timeline.clock().tick() + config.lead_blocks.max(1) as u64;
            let mut ran_out = false;
            let mut staged: Vec<TickAudioRequests> = Vec::new();
            let native_hungry = reconstruction.is_none()
                && !matches!(state, ServiceState::Paused)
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
                    && !native_ordinary_admission_fits(
                        &timeline,
                        held.len(),
                        &batch,
                        ASSET_HOLD_LIMIT,
                    )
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
                                detail: format!("native BGM delivery detached before ordinary tick {}: the {ASSET_HOLD_LIMIT}-item future SE/voice admission budget is full; its envelope and producer order remain retained", batch.tick),
                            });
                        }
                    }
                    pending_tick_batch = Some(batch);
                    break;
                }
                if let BgmDispatch::NativeCommitted(committed) = &batch.bgm_dispatch
                    && !batch.bgm_precommitted
                    && timeline.bgm_admission_waits_for_render(committed)
                {
                    pending_tick_batch = Some(batch);
                    break;
                }
                // A batch is a watermark, and a watermark never moves back: an
                // out-of-order batch is a late request, not a rewind.
                published_through =
                    Some(published_through.map_or(batch.tick, |through| through.max(batch.tick)));
                let native = matches!(&batch.bgm_dispatch, BgmDispatch::NativeCommitted(_));
                staged.push(batch);
                if native {
                    // Native PCM has its own bounded ready queue. Render its
                    // retained frames between admissions; ordinary lookahead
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
            if !staged.is_empty() {
                // The producer declares a hold **before** it sends the batch
                // whose requests need it, so a hold that exists is in this
                // inbox by the time its batch has been received. Draining once
                // more here is what makes that ordering hold at the start of a
                // run, where there is no lead to hide behind.
                let again = probe.on().then(Instant::now);
                drain_assets(
                    &mut lazy,
                    &mut timeline,
                    &mut banks,
                    shared,
                    &mut notes,
                    generation,
                )?;
                if let Some(started) = again {
                    probe.add_assets(started.elapsed().as_micros() as u64);
                }
                for batch in staged {
                    match &batch.bgm_dispatch {
                        BgmDispatch::LegacyRequests if timeline.native_bgm_delivery() => {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "ordinary publication downgraded an owned native BGM lifecycle",
                            ));
                        }
                        BgmDispatch::LegacyRequests => {}
                        BgmDispatch::NativeCommitted(committed) => {
                            if batch.bgm_precommitted {
                                timeline.verify_precommitted_bgm(committed)?;
                            } else {
                                apply_committed_bgm(
                                    &mut timeline,
                                    committed,
                                    &mut bgm_attachment,
                                    shared,
                                    &mut notes,
                                )?;
                            }
                        }
                    }
                    submit_tick_state_and_log(
                        &mut timeline,
                        shared,
                        &mut log,
                        &mut next_serial,
                        log_hard_limit,
                        &mut last_tick_state,
                        &batch,
                    );
                    for request in batch.requests {
                        let producer = VoiceProducerStamp {
                            tick: request.tick,
                            order: request.order,
                            generation: batch.generation,
                            serial: next_producer_serial,
                        };
                        next_producer_serial = next_producer_serial.saturating_add(1);
                        se_output_probe.request("received", &request, timeline.clock().tick());
                        if timeline.native_sound_delivery() {
                            // The joined source owner admitted its bank bodies,
                            // voices and wet DSP before producing this PCM.
                            // Keep raw requests in the provenance schedule/log;
                            // a second asset hold or decoder would duplicate it.
                            submit_and_log(
                                &mut timeline,
                                shared,
                                &mut log,
                                &mut next_serial,
                                log_hard_limit,
                                request,
                                producer,
                                &mut se_output_probe,
                            );
                            continue;
                        }
                        let key = request_asset(&request);
                        let domain = request_domain(&request);
                        let secondary_key = match &request.kind {
                            AudioRequestKind::Voice(voice) if timeline.secondary_voice_lane() => {
                                Some(AssetKey::VoiceSecondary(voice.alias))
                            }
                            _ => None,
                        };
                        let blocked = key.is_some_and(|key| lazy.pending.contains(&key))
                            || secondary_key.is_some_and(|key| lazy.pending.contains(&key))
                            || held.iter().any(|entry| entry.domain.overlaps(domain));
                        if blocked && held.len() < ASSET_HOLD_LIMIT {
                            let admission_floor = timeline
                                .clock()
                                .tick()
                                .max(request.tick)
                                .max(
                                    held.iter()
                                        .filter(|entry| entry.domain.overlaps(domain))
                                        .map(|entry| entry.admission_floor)
                                        .max()
                                        .unwrap_or(0),
                                )
                                .max(if domain.includes_voice() {
                                    timeline.voice_admission_floor(producer)
                                } else {
                                    0
                                });
                            held.push(HeldRequest {
                                request,
                                key,
                                domain,
                                producer,
                                secondary_key,
                                admission_floor,
                            });
                            continue;
                        }
                        if blocked {
                            shared
                                .counters
                                .assets_refused
                                .fetch_add(1, Ordering::Relaxed);
                            if notes.len() < 4096 {
                                notes.push(Diagnostic {
                                    code: "audio.asset-hold.capacity",
                                    detail: format!("request at producer tick {} order {} was refused: the bounded hold queue is full", producer.tick, producer.order),
                                });
                            }
                            continue;
                        }
                        submit_and_log(
                            &mut timeline,
                            shared,
                            &mut log,
                            &mut next_serial,
                            log_hard_limit,
                            request,
                            producer,
                            &mut se_output_probe,
                        );
                    }
                }
            }
        }

        // The ordinary publisher can close with fixed-EE deliveries still
        // queued. Retain one bounded lookahead instead of treating its absence
        // of ordinary watermarks as completion of the physical source prefix.
        if source_finished && pending_bgm_delivery.is_none() {
            pending_bgm_delivery = source.next_bgm_service();
        }
        // Replay histories fold at a newer floor instead of growing with the
        // session. Live residency and schedules are untouched.
        advance_history_floor(
            &config,
            &mut history_floor,
            &mut retained,
            &mut log,
            &mut lazy,
            generation,
            shared,
            &mut notes,
        );
        timing.mark(
            2,
            timeline.clock().tick(),
            sink.cursor()
                .saturating_sub(sink.consumed_timeline_sample()),
        );
        // --- the retained block --------------------------------------------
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
                7,
                timeline.clock().tick(),
                sink.cursor()
                    .saturating_sub(sink.consumed_timeline_sample()),
            );
            continue;
        }

        if let Some(frames) = pending {
            let submitted = sink.submit(sink.generation(), &block[..frames])?;
            if submitted.accepted() {
                if submit_secondary {
                    sink.submit_secondary(sink.generation(), &block_secondary[..frames])?;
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
                    7,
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
            lazy.voices.apply_at(tick, &mut timeline, &mut lazy.pending);
            refresh_voice_hold_floors(&mut held, &lazy.voices, tick);
            // A replayed completion can land within this render pass. Release
            // ready held operations on the outer dispatch pass without adding
            // an IOP hold block after that already observed readiness receipt.
            if held.iter().any(|entry| {
                entry.request.tick.max(entry.admission_floor) <= tick
                    && !entry.key.is_some_and(|key| lazy.pending.contains(&key))
                    && !entry
                        .secondary_key
                        .is_some_and(|key| lazy.pending.contains(&key))
            }) {
                break;
            }
            if let Some(listener) = sink.listener_control() {
                timeline.set_speaker_mode(listener.settings().speaker_mode);
                timeline.set_mix_gains(listener.mix());
            }
            if reconstruction.is_some() {
                if let Some(hold) = reconstruction_holds
                    .front()
                    .copied()
                    .filter(|hold| hold.tick == tick)
                {
                    let frames = timeline.frames_in_next_tick() as u64;
                    if !hold.frames.is_multiple_of(frames)
                        || hold.frames / frames > MAX_REPLAY_TICKS
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "host hold is not a whole audio block",
                        ));
                    }
                    for _ in 0..hold.frames / frames {
                        timeline.render_host_hold_dual(
                            &banks,
                            &mut scratch,
                            if dual_lane {
                                Some(scratch_secondary.as_mut_slice())
                            } else {
                                None
                            },
                        )?;
                    }
                    reconstruction_holds.pop_front();
                }
            }
            if reconstruction
                .as_ref()
                .is_some_and(|(target, _)| tick == *target)
            {
                let (_, complete) = reconstruction.take().expect("checked reconstruction");
                let destination = tick_to_sample(
                    tick,
                    config.timeline_rate,
                    config.tick_rate_numerator,
                    config.tick_rate_denominator,
                )
                .map_err(clock_error)?;
                let result = sink.reprime_at(destination).and_then(|_| sink.pause());
                shared.host.clear_output();
                match result {
                    Ok(()) => {
                        started_device = false;
                        state = ServiceState::Paused;
                        shared.counters.state.store(state.code(), Ordering::Release);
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
                    Err(error) => {
                        let detail = error.to_string();
                        let _ = complete.send(Err(error));
                        return Err(io::Error::other(detail));
                    }
                }
                break;
            }
            probe.note_wanted(tick);
            let host_hold_mode = shared.host.effective_mode();
            // Before the first ordinary publication, accepted source sound
            // is the startup hold. It must be allowed to prime and then drain
            // at the existing bounded device lead during host preparation.
            // Every block still requires complete credited PCM below; this
            // neither grants an IOP credit nor advances the EE watermark.
            // An ordinary watermark ends this automatic startup scope. Later
            // holds require the explicit host-work flag as before.
            let source_startup_hold =
                published_through.is_none() && timeline.native_sound_delivery();
            // At EOF, drain only the already credited terminal PCM without
            // creating another ordinary tick. A missing promised watermark
            // is handled as an explicit incomplete source prefix below.
            let source_terminal_hold = source_finished
                && timeline.native_sound_delivery()
                && published_through.is_none_or(|through| through < tick);
            let mut host_hold = reconstruction.is_none()
                && (source_startup_hold
                    || source_terminal_hold
                    || ((started_device || timeline.native_sound_delivery())
                        && host_hold_mode != 0
                        && published_through.is_none_or(|through| through < tick)));
            if published_through.is_none_or(|through| through < tick) && !host_hold {
                let lead = sink
                    .cursor()
                    .saturating_sub(sink.consumed_timeline_sample());
                if !source_finished
                    && started_device
                    && lead < block_frames as u64
                    && last_stalled_tick != Some(tick)
                {
                    last_stalled_tick = Some(tick);
                    shared
                        .counters
                        .producer_stalls
                        .fetch_add(1, Ordering::Relaxed);
                    source_wait = Some((tick, Instant::now(), sink.totals().missing_frames));
                }
                idle = true;
                break;
            }
            if let Some((waited_tick, started, missing_before)) = source_wait.take()
                && source_wait_notes > 0
            {
                source_wait_notes -= 1;
                notes.push(Diagnostic {
                    code: "audio.worker.source-wait",
                    detail: format!(
                        "tick={waited_tick} micros={} missing_frames={} since_start_micros={}",
                        started.elapsed().as_micros(),
                        sink.totals().missing_frames.saturating_sub(missing_before),
                        timing.origin.elapsed().as_micros(),
                    ),
                });
            }
            // A publication commits the requests, not the availability of a
            // loader's result. Keep this tick unrendered until all of its
            // declared assets arrive or are refused by name. Already queued
            // PCM buys time; if it runs dry the device counts the real loss.
            let waiting = lazy
                .banks
                .waiting(generation, tick)
                .map(|slot| format!("SE bank {slot}"))
                .or_else(|| {
                    held.iter()
                        .find(|entry| entry.request.tick.max(entry.admission_floor) <= tick)
                        .map(|request| {
                            request
                                .key
                                .map_or_else(|| "in its request domain".to_owned(), AssetKey::label)
                        })
                });
            if let Some(waiting) = waiting {
                let (_, since) = asset_wait.get_or_insert_with(|| (tick, Instant::now()));
                if since.elapsed() >= asset_wait_limit {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!(
                            "audio asset {} was still pending at committed tick {tick} after {} ms",
                            waiting,
                            asset_wait_limit.as_millis(),
                        ),
                    ));
                }
                if reconstruction.is_none() && started_device {
                    host_hold = true;
                } else {
                    idle = true;
                    break;
                }
            }
            if !host_hold
                && let Some((waited_tick, since)) = asset_wait.take()
                && asset_wait_notes > 0
            {
                asset_wait_notes -= 1;
                notes.push(Diagnostic {
                    code: "audio.worker.asset-wait",
                    detail: format!(
                        "tick={waited_tick} micros={} original request tick retained",
                        since.elapsed().as_micros()
                    ),
                });
            }
            let lead = sink
                .cursor()
                .saturating_sub(sink.consumed_timeline_sample());
            let bound = if started_device && host_hold {
                // Held PCM advances sound while picture time is stopped.
                // Explicit preparation and automatic source startup keep the
                // native prime reserve for bursty delivery. An explicit live
                // hold still uses the callback reserve, including at startup.
                // Live work and pending live assets cannot queue a startup-sized
                // pause after the fence ends.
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
            if reconstruction.is_none() && lead >= bound {
                idle = true;
                break;
            }
            if reconstruction.is_none()
                && (!source_finished || timeline.native_sound_delivery())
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
                            "source sound history ended before a complete credited block at EE tick {tick} (ordinary watermark {published_through:?})",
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
            let bank_started = probe.on().then(Instant::now);
            if !host_hold {
                lazy.banks
                    .apply(generation, tick, &mut banks, Some(&mut timeline))?;
            }
            if let Some(started) = bank_started {
                probe.add_bank_apply(started.elapsed().as_micros() as u64);
            }
            let render_start_micros = if probe.on() { probe.micros() } else { 0 };
            let render_started = probe.on().then(Instant::now);
            let second = if dual_lane {
                Some(scratch_secondary.as_mut_slice())
            } else {
                None
            };
            let rendered = if host_hold {
                let result = timeline.render_host_hold_dual(&banks, &mut scratch, second);
                if let Ok(report) = &result {
                    shared
                        .host
                        .record(tick, sink.cursor(), report.frames as u64, report.bgm);
                }
                result
            } else {
                timeline.render_tick_dual(&banks, &mut scratch, second)
            };
            let report = match rendered {
                Ok(report) => report,
                Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                    // No block for this tick reaches the endpoint. Stop its
                    // existing queue before the simulation transport observes
                    // the typed failure on its next boundary.
                    let pause_result = sink.pause();
                    if let Some(fault) = error.get_ref().and_then(|cause| {
                        cause.downcast_ref::<crate::timeline::UnsupportedAudioEffect>()
                    }) && let Ok(mut status) = shared.unsupported.lock()
                    {
                        *status = Some(fault.clone());
                    }
                    pause_result?;
                    return Err(error);
                }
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
                4,
                tick,
                sink.cursor()
                    .saturating_sub(sink.consumed_timeline_sample()),
            );
            shared
                .counters
                .blocks_rendered
                .fetch_add(1, Ordering::Relaxed);
            account_block(shared, &report);
            if reconstruction.is_some() {
                shared
                    .counters
                    .blocks_replayed_silently
                    .fetch_add(1, Ordering::Relaxed);
                record_tick(
                    &config,
                    &mut ticks,
                    &report,
                    generation,
                    true,
                    AudioClockReading::default(),
                    || timeline.voice_future_digest(),
                );
                capture_checkpoint(
                    &config,
                    &timeline,
                    &mut retained,
                    next_serial,
                    history_floor,
                );
                progressed = true;
                continue;
            }
            copy_block(&scratch, report.frames, &mut block);
            if submit_secondary {
                // Retain both mixes before attempting submission: if lane 1
                // refuses this tick, its retry must send this same lane-2 PCM.
                copy_block(&scratch_secondary, report.frames, &mut block_secondary);
            }
            let reading = publish_clock(
                &config,
                shared,
                &sink,
                generation,
                state,
                &mut monotonic_playback,
            );
            record_tick(
                &config,
                &mut ticks,
                &report,
                generation,
                false,
                reading,
                || timeline.voice_future_digest(),
            );
            let lead_before = sink
                .cursor()
                .saturating_sub(sink.consumed_timeline_sample());
            let submit_started = probe.on().then(Instant::now);
            let submitted = sink.submit(sink.generation(), &block[..report.frames])?;
            se_output_probe.output(
                &report,
                timeline.se_events(),
                submitted.accepted(),
                sink.consumed_timeline_sample(),
            );
            let submit_micros = submit_started
                .map(|started| started.elapsed().as_micros() as u64)
                .unwrap_or(0);
            timing.mark(
                5,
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
                held.len(),
                lazy.pending.len(),
                submitted.accepted(),
                || timeline.bgm_consumer_probe(),
            );
            if submitted.accepted() {
                if submit_secondary {
                    // A follower: its result never changes lane 1's flow.
                    sink.submit_secondary(sink.generation(), &block_secondary[..report.frames])?;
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
            if !host_hold {
                capture_checkpoint(
                    &config,
                    &timeline,
                    &mut retained,
                    next_serial,
                    history_floor,
                );
            }
            timing.mark(
                6,
                tick,
                sink.cursor()
                    .saturating_sub(sink.consumed_timeline_sample()),
            );
        }

        let source_rendered = source_finished
            && published_through.is_none_or(|through| timeline.clock().tick() > through)
            && pending_bgm_delivery.is_none()
            && !timeline.native_sound_delivery_pending();
        if source_rendered && reconstruction.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "audio reconstruction history ended before its destination",
            ));
        }
        let lead = sink
            .cursor()
            .saturating_sub(sink.consumed_timeline_sample());
        // Start only after accepted PCM exists. Finishing a short source says
        // there are no more requests; it did not previously prove that even
        // one of those requests had been rendered and queued.
        if !started_device
            && reconstruction.is_none()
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
        timing.mark(3, timeline.clock().tick(), lead);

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

        // This is a render fence, followed by the ordinary endpoint drain
        // fence when the owner closes its publication stream. A sequence may
        // finish before its final released SPU voice, so both must be idle.
        if pending.is_none()
            && timeline.se_synth().playing() == 0
            && timeline.se_synth().busy_voices() == 0
            && !held
                .iter()
                .any(|request| request.domain.overlaps(HoldDomain::Se))
        {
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
            && reconstruction.is_none()
            && !matches!(state, ServiceState::Paused)
            && source_rendered
            && pending.is_none()
            && held.is_empty()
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
            7,
            timeline.clock().tick(),
            sink.cursor()
                .saturating_sub(sink.consumed_timeline_sample()),
        );
    }

    timing.finish(&mut notes);
    probe.finish(&mut notes);

    if !held.is_empty() {
        shared
            .counters
            .assets_refused
            .fetch_add(held.len() as u64, Ordering::Relaxed);
        notes.push(Diagnostic {
            code: "audio.asset-late",
            detail: format!(
                "{} request(s) were still waiting for an asset when the run ended and never ran",
                held.len()
            ),
        });
    }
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
    let checkpoint_ticks = retained.iter().map(|entry| entry.tick).collect();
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
        final_voice_future: timeline.voice_future_inspection(),
        final_voice_service_future: voice_service_future(
            &timeline,
            &held,
            &lazy.voices,
            &lazy.pending,
        ),
        final_voice_holds: held
            .iter()
            .filter(|entry| entry.domain.includes_voice())
            .map(|entry| VoiceHeldInspection {
                request: entry.request.clone(),
                producer: entry.producer,
                primary_key: entry.key,
                secondary_key: entry.secondary_key,
                admission_floor: entry.admission_floor,
            })
            .collect(),
        voice_completion_receipts: lazy.voices.inspection(),
        ticks,
        seeks,
        recoveries,
        checkpoint_ticks,
        notes,
        final_clock,
    })
}

fn submit_request(
    timeline: &mut AudioTimeline<'_>,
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
        AudioRequestKind::Bgm(command) => {
            if timeline
                .submit_bgm(ScheduledBgm {
                    tick: request.tick,
                    order: request.order,
                    request: *command,
                })
                .is_some()
            {
                shared.counters.late_bgm.fetch_add(1, Ordering::Relaxed);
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
        .starvation_frames_bgm
        .fetch_add(report.bgm_starved_frames as u64, Ordering::Relaxed);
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
    voice_future: impl FnOnce() -> [u8; 32],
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
        bgm_starved_frames: report.bgm_starved_frames,
        silent_replay,
        clock,
        voice_future: voice_future(),
    });
}

fn capture_checkpoint<'a>(
    config: &ServiceConfig,
    timeline: &AudioTimeline<'a>,
    retained: &mut Vec<Retained<'a>>,
    log_serial: u64,
    floor: u64,
) {
    let tick = timeline.clock().tick();
    let every = config.checkpoint_every.max(1);
    if !tick.is_multiple_of(every) || retained.iter().any(|entry| entry.tick == tick) {
        return;
    }
    retained.push(Retained {
        tick,
        log_serial,
        checkpoint: timeline.checkpoint(),
    });
    // The initial state is never evicted. Once the replay floor has moved past
    // it, neither is the floor's own checkpoint: every seek at or after the
    // floor then restores a checkpoint whose replay inputs are all retained.
    let pinned = retained.len() > 2 && retained[0].tick < floor && retained[1].tick == floor;
    let keep = if pinned { 2 } else { 1 };
    while retained.len() > config.max_checkpoints.max(keep + 1) {
        retained.remove(keep);
    }
}

/// Fold the replay histories at a newer floor once one exceeds its budget.
///
/// The seek log, the dialogue completion receipts and the SE-bank residency
/// history exist only so that a backward seek can restore a checkpoint and
/// replay to its destination; the console keeps none of them. A restore needs
/// them from the checkpoint it uses onward. The floor is the oldest tick for
/// which that holds: the initial tick until a budget is first exceeded, then
/// the oldest rolling checkpoint at that moment, which stays pinned
/// (`capture_checkpoint`). Everything older is folded: log entries before that
/// checkpoint's serial are dropped, each dialogue key keeps only the receipt it
/// selects at the floor, and applied bank changes join the restore base.
///
/// Every seek to a tick at or after the floor stays exact. Only the initial
/// state, kept as an anchor, predates it; a seek that has to restore it is
/// counted and approximate instead of refused. Rendering, residency and the
/// schedules are untouched, so nothing audible changes, and no budget stops
/// the service any more.
#[allow(clippy::too_many_arguments)]
fn advance_history_floor<'a>(
    config: &ServiceConfig,
    floor: &mut u64,
    retained: &mut Vec<Retained<'a>>,
    log: &mut Vec<LoggedRequest>,
    lazy: &mut LazyAssets<'a>,
    generation: u64,
    shared: &Shared,
    notes: &mut Vec<Diagnostic>,
) {
    let log_full = config.request_log_limit > 0 && log.len() >= config.request_log_limit;
    if (log_full || lazy.voices.over_budget() || lazy.banks.over_budget())
        && let Some(index) = retained
            .iter()
            .skip(1)
            .position(|entry| entry.tick > *floor)
            .map(|index| index + 1)
    {
        let (tick, serial) = (retained[index].tick, retained[index].log_serial);
        let entries = log.len();
        log.retain(|entry| entry.serial >= serial);
        let entries = entries - log.len();
        let receipts = lazy.voices.trim_before(tick);
        let changes = lazy.banks.fold_before(generation, tick);
        let mut position = 0usize;
        retained.retain(|entry| {
            position += 1;
            position == 1 || entry.tick >= tick
        });
        *floor = tick;
        shared
            .counters
            .history_trims
            .fetch_add(1, Ordering::Relaxed);
        if notes.len() < 4096 {
            notes.push(Diagnostic {
                code: "audio.service.history_floor",
                detail: format!(
                    "replay history folded at tick {tick}: {entries} log entries, {receipts} \
                     voice receipts and {changes} bank changes"
                ),
            });
        }
    }
    let counters = &shared.counters;
    counters.history_floor_tick.store(*floor, Ordering::Relaxed);
    counters
        .request_log_retained
        .store(log.len() as u64, Ordering::Relaxed);
    counters
        .voice_receipts_retained
        .store(lazy.voices.receipts.len() as u64, Ordering::Relaxed);
    counters
        .bank_changes_retained
        .store(lazy.banks.changes.len() as u64, Ordering::Relaxed);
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
/// This is how a seek and a recovery both reach the destination state: the
/// decoder, the envelopes and the schedules must be where an uninterrupted run
/// would have left them, and only rendering puts them there. Nothing produced
/// here reaches a device.
#[allow(clippy::too_many_arguments)]
fn replay_silently(
    config: &ServiceConfig,
    banks: &mut SeBankSet,
    bank_history: &mut BankHistory,
    voice_history: &mut VoiceCompletionHistory,
    voice_pending: &mut HashSet<AssetKey>,
    shared: &Shared,
    timeline: &mut AudioTimeline<'_>,
    scratch: &mut [i16],
    destination: u64,
    ticks: &mut Vec<TickRecord>,
    generation: u64,
    bank_generation: u64,
    replay_holds: bool,
) -> io::Result<u64> {
    let mut replayed = 0u64;
    let holds = if replay_holds {
        shared
            .host
            .journal
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    } else {
        Vec::new()
    };
    loop {
        let tick = timeline.clock().tick();
        voice_history.apply_at(tick, timeline, voice_pending);
        if let Some(hold) = holds.iter().find(|hold| hold.tick == tick) {
            let frames = timeline.frames_in_next_tick() as u64;
            for _ in 0..hold.frames / frames {
                timeline.render_host_hold_dual(banks, scratch, None)?;
            }
        }
        if tick >= destination {
            break;
        }
        if replayed >= MAX_REPLAY_TICKS {
            return Err(io::Error::other(
                "an audio seek would replay more ticks than the service permits",
            ));
        }
        bank_history.apply(
            bank_generation,
            timeline.clock().tick(),
            banks,
            Some(timeline),
        )?;
        let report = timeline.render_tick(banks, scratch)?;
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
            || timeline.voice_future_digest(),
        );
        replayed += 1;
    }
    Ok(replayed)
}

struct SeekContext<'ctx> {
    config: &'ctx ServiceConfig,
    banks: &'ctx mut SeBankSet,
    bank_history: &'ctx mut BankHistory,
    voice_history: &'ctx mut VoiceCompletionHistory,
    voice_pending: &'ctx mut HashSet<AssetKey>,
    shared: &'ctx Shared,
    tick: u64,
    generation: u64,
    previous_generation: u64,
}

#[allow(clippy::too_many_arguments)]
fn perform_seek<'a, K: BlockSink>(
    context: SeekContext<'_>,
    timeline: &mut AudioTimeline<'a>,
    sink: &mut K,
    retained: &[Retained<'a>],
    log: &[LoggedRequest],
    scratch: &mut [i16],
    ticks: &mut Vec<TickRecord>,
) -> io::Result<SeekRecord> {
    let started = Instant::now();
    let target = context.tick;
    let current = timeline.clock().tick();
    let backwards = target < current;
    let mut replayed_requests = 0usize;
    let mut from = current;
    let bgm_reconstruction = timeline.bgm_reconstruction_checkpoint();
    if timeline.native_bgm_delivery() && bgm_reconstruction.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "native BGM seek requires an explicit canonical reconstruction stream",
        ));
    }

    if backwards {
        // The newest checkpoint at or before the destination, then everything
        // the log recorded after it: the schedules a checkpoint carries hold
        // only what had been submitted when it was taken.
        let Some(entry) = retained
            .iter()
            .filter(|entry| entry.tick <= target)
            .max_by_key(|entry| entry.tick)
        else {
            return Err(io::Error::other(
                "an audio seek found no checkpoint at or before its destination",
            ));
        };
        timeline.restore(&entry.checkpoint)?;
        if let Some(consumer) = bgm_reconstruction.clone() {
            timeline.restore_bgm_reconstruction(consumer);
        }
        context
            .voice_history
            .restore_at(entry.tick, timeline, context.voice_pending);
        context.bank_history.restore_before(
            context.previous_generation,
            entry.tick,
            context.banks,
        )?;
        from = entry.tick;
        // A checkpoint's schedules hold only what had been submitted when it
        // was taken. Requests that arrived after it, for ticks before the
        // destination, have to be handed to the timeline again — and only
        // those: the session re-emits everything from the destination onwards.
        for logged in log {
            if logged.serial < entry.log_serial || logged.event.fork_tick() >= target {
                continue;
            }
            match &logged.event {
                LoggedAudioEvent::Request(request, producer) => {
                    submit_request(timeline, context.shared, request, *producer);
                    replayed_requests += 1;
                }
                LoggedAudioEvent::TickState {
                    tick,
                    sync_count,
                    pause,
                } => {
                    timeline.submit_tick_state(*tick, *sync_count, *pause);
                }
            }
        }
    }

    replay_silently(
        context.config,
        context.banks,
        context.bank_history,
        context.voice_history,
        context.voice_pending,
        context.shared,
        timeline,
        scratch,
        target,
        ticks,
        context.generation,
        context.previous_generation,
        backwards,
    )?;

    timeline.discard_tick_states_from(target);
    timeline.discard_voice_operations_from(target);
    context
        .voice_history
        .apply_at(target, timeline, context.voice_pending);

    let destination = tick_to_sample(
        target,
        context.config.timeline_rate,
        context.config.tick_rate_numerator,
        context.config.tick_rate_denominator,
    )
    .map_err(clock_error)?;
    let gap = sink.reprime_at(destination)?;
    context.shared.host.clear_output();
    let gap_frames = gap
        .timeline_sample_resumed_at
        .abs_diff(gap.timeline_sample_left);
    Ok(SeekRecord {
        target_tick: target,
        from_tick: from,
        replayed_ticks: target.saturating_sub(from),
        replayed_requests,
        generation_before: context.previous_generation,
        generation_after: context.generation,
        gap,
        gap_frames,
        backwards,
        micros: u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
    })
}

fn publish_clock<K: BlockSink>(
    config: &ServiceConfig,
    shared: &Shared,
    sink: &K,
    generation: u64,
    state: ServiceState,
    monotonic: &mut u64,
) -> AudioClockReading {
    let consumed = sink.consumed_timeline_sample();
    let delay_micros = sink.playback_delay_micros();
    let delay_frames =
        u64::try_from(u128::from(delay_micros) * u128::from(config.timeline_rate) / 1_000_000u128)
            .unwrap_or(0);
    // A jittering delay estimate must not make the published position go
    // backwards inside a generation: picture selection would show an older tick
    // than it already had. The reading is clamped, and the clamp is part of the
    // uncertainty stated below, not a correction hidden from it.
    let playback = shared
        .host
        .logical_sample(consumed.saturating_sub(delay_frames))
        .max(*monotonic);
    *monotonic = playback;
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
