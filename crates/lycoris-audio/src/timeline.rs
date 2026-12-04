//! One audio timeline: SE, BGM and dialogue voice on the same tick clock.
//!
//! [`AudioTimeline`] owns three schedules and three renderers and produces one
//! interleaved stereo block per engine tick. It runs on a bounded worker and
//! blocks on nothing; a device callback only drains the finished PCM through
//! [`crate::transport`]. BGM inputs arrive through [`BgmLibrary`] and voice
//! containers through [`VoiceLibrary`], both filled by the caller.
//!
//! A late event (a request for a tick already rendered), a starvation (no audio
//! for a block that must be filled) and a device underrun are separate counts.
//! [`AudioCheckpoint`] carries logical positions only; [`AudioPositions`] is
//! the small `Copy` record a `SessionCheckpoint` embeds.
use crate::bank::SeBankSet;
use crate::bgm_output::{
    BgmConsumerCut, BgmConsumerInspection, BgmDeliveryReceipt, NativeBgmConsumer,
};
use crate::bgm_schedule::{
    BgmAction, BgmLibrary, BgmProducerCheckpoint, BgmSchedule, BgmStream, BgmStreamCheckpoint,
    LateBgm, NATIVE_BGM_EE_ADMISSION_RUNS, PLAYBACK_RAMP_TARGET, ScheduledBgm,
    native_sac_fresh_start_frames,
};
use crate::clock::{ClockError, SampleClock, tick_to_sample};
use crate::device::MixGains;
use crate::mixer::{DEFAULT_BLOCK_FRAMES, Mixer, RenderStats};
use crate::se_schedule::{
    AudioRequest, ENGINE_TICK_RATE, LateRequest, ScheduledRequest, SeSchedule,
};
use crate::sequencer::{Diagnostic, Synth, VOICE_COUNT, VoiceEvent};
use crate::transport::StereoFrame;
use crate::voice::{fold_u64, fold_usize};
use crate::voice_schedule::{
    LateVoice, ScheduledVoice, ScheduledVoiceOperation, VoiceLibrary, VoiceLibrarySnapshot,
    VoiceOperation, VoiceProducerStamp, VoiceSchedule, VoiceStream, VoiceStreamInspection,
    VoiceStreamSnapshot,
};
use lycoris_core::digest::Digest;
use lycoris_engine::bgm_service::{BgmCommittedBatch, BgmDispatch};
use lycoris_engine::world::audio::InGameAudioPause;
use std::{collections::BTreeMap, io};

pub use lycoris_engine::native_sound::RECORDING_LANES;

pub const DEFAULT_SYNC_COUNT: f32 = 1.0;

/// One optional output block per recording lane.
pub type LaneBlocks<'b> = [Option<&'b mut [i16]>; RECORDING_LANES];

/// Physical dialogue future at a worker boundary. The digest covers ordered
/// operations, prepared source identities, driver ramps and every lane's mixer.
/// SE, BGM, host devices and transport queues are outside this scoped
/// fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceFutureInspection {
    pub next_tick: u64,
    pub sample: u64,
    pub digest: [u8; 32],
    pub pending: Vec<ScheduledVoiceOperation>,
    pub primary: VoiceStreamInspection,
    /// Each armed recording lane's voice driver.
    pub secondary: [Option<VoiceStreamInspection>; RECORDING_LANES],
}

/// The engine tick a timeline runs at, and the media rate it renders to.
///
/// `tick_rate_numerator / tick_rate_denominator` is ticks per second: 60/1 for
/// the engine's own rate, 60000/1001 for exact NTSC field timing. Every
/// conversion is the integer rational [`tick_to_sample`], so a long run
/// accumulates no floating-point drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioClock {
    sample: SampleClock,
    tick_rate_numerator: u32,
    tick_rate_denominator: u32,
    tick: u64,
}

impl AudioClock {
    pub fn try_new(
        sample_rate: u32,
        tick_rate_numerator: u32,
        tick_rate_denominator: u32,
    ) -> Result<Self, ClockError> {
        tick_to_sample(1, sample_rate, tick_rate_numerator, tick_rate_denominator)?;
        Ok(Self {
            sample: SampleClock::try_new(sample_rate)?,
            tick_rate_numerator,
            tick_rate_denominator,
            tick: 0,
        })
    }
    pub fn sample_rate(&self) -> u32 {
        self.sample.sample_rate()
    }
    /// The next tick this clock will render.
    pub fn tick(&self) -> u64 {
        self.tick
    }
    /// Rendered stereo frames since tick 0.
    pub fn sample(&self) -> u64 {
        self.sample.position()
    }
    pub fn sample_of_tick(&self, tick: u64) -> Result<u64, ClockError> {
        tick_to_sample(
            tick,
            self.sample.sample_rate(),
            self.tick_rate_numerator,
            self.tick_rate_denominator,
        )
    }
    /// Frames one tick occupies. At 48 kHz and 60/1 this is exactly 800; at
    /// 60000/1001 it alternates so that 1000 ticks are exactly 800,800 frames.
    pub fn frames_in_tick(&self, tick: u64) -> Result<u64, ClockError> {
        Ok(self.sample_of_tick(tick + 1)? - self.sample_of_tick(tick)?)
    }
    /// Consume the current tick and move the sample cursor by its frames.
    pub fn advance(&mut self) -> Result<u64, ClockError> {
        let frames = self.frames_in_tick(self.tick)?;
        self.sample.advance(frames)?;
        self.tick += 1;
        Ok(frames)
    }
    /// Jump to the first sample of `tick`, discarding no source state.
    pub fn seek_tick(&mut self, tick: u64) -> Result<(), ClockError> {
        let sample = self.sample_of_tick(tick)?;
        self.sample.seek(sample);
        self.tick = tick;
        Ok(())
    }
}

/// What one source contributed to one block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SourceLevels {
    pub frames: usize,
    /// Voices or streams that produced at least one sample.
    pub sounding: usize,
    pub peak: i32,
    /// Sum of squares of both channels, so a report can carry an RMS without
    /// the PCM.
    pub energy: u64,
    /// Samples this source's own clamp had to move. The mix has its own count.
    pub clipped: usize,
}

impl SourceLevels {
    fn from_stats(stats: RenderStats) -> Self {
        Self {
            frames: stats.frames,
            sounding: stats.sounding,
            peak: stats.peak,
            energy: stats.energy,
            clipped: stats.clipped,
        }
    }
    pub fn rms(&self) -> u32 {
        let samples = (self.frames * 2).max(1) as u64;
        (self.energy / samples).isqrt() as u32
    }
}

/// One rendered engine tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BlockReport {
    pub tick: u64,
    /// The first sample of this block, on the timeline's own clock.
    pub start_sample: u64,
    pub frames: usize,
    pub se: SourceLevels,
    pub voice: SourceLevels,
    pub bgm: SourceLevels,
    /// The saturated sum. `clipped` here is the only clip the listener hears.
    pub mix: SourceLevels,
    /// BGM frames this block wanted but the stream could not supply.
    pub bgm_starved_frames: usize,
}

/// Counters that must never be conflated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioDiagnostics {
    /// Requests submitted for a tick this timeline had already rendered.
    pub late_se: u64,
    pub late_bgm: u64,
    pub late_voice: u64,
    /// Frames a block had to fill with silence because the BGM stream reached
    /// its logical end (or was never opened while a track was playing).
    pub starvation_frames_bgm: u64,
    /// Device missing frames, copied in from [`crate::device::DeviceStats`].
    /// This timeline never computes it.
    pub device_underrun_frames: u64,
    /// Ticks where SE and voice together wanted more than one SPU2's 48
    /// voices, which is where the split voice pools could differ from a
    /// single shared pool.
    pub voice_pool_over_capacity: u64,
    /// BGM requests naming a music id the library does not hold.
    pub bgm_music_unavailable: u64,
    /// Voice requests naming an alias the library does not hold.
    pub voice_alias_unavailable: u64,
}

/// The logical positions a `SessionCheckpoint` embeds. No device state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioPositions {
    /// The next tick to render.
    pub tick: u64,
    /// Rendered stereo frames since tick 0.
    pub sample: u64,
    pub bgm_music: Option<u32>,
    /// Frames the BGM decoder has delivered, loop repeats included.
    pub bgm_sample: u64,
    /// The SAC frame-header gain currently latched.
    pub bgm_gain: i16,

    pub bgm_register: i32,
    pub se_sequences: usize,
    pub voice_alias: Option<u32>,
}

/// A reached sound-driver operation whose consumer is absent in this service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedAudioEffect {
    pub finding: &'static str,
    pub tick: u64,
    pub detail: String,
}

impl std::fmt::Display for UnsupportedAudioEffect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "audio stop [{}] tick {}: {}",
            self.finding, self.tick, self.detail
        )
    }
}

impl std::error::Error for UnsupportedAudioEffect {}

/// SE, BGM and dialogue voice on one clock.
///
/// `'a` is the lifetime of the prepared SAC inputs and tables the caller owns.
/// Holding the decoder over borrowed inputs is what keeps this type free of
/// self-references, and therefore free of `unsafe`.
pub struct AudioTimeline<'a> {
    clock: AudioClock,
    block_frames: usize,
    sync_count: f32,
    in_game_pause: InGameAudioPause,
    tick_states: BTreeMap<u64, (f32, InGameAudioPause)>,
    se_schedule: SeSchedule,
    se_synth: Synth,
    se_mixer: Mixer,
    se_events: Vec<VoiceEvent>,
    bgm_schedule: BgmSchedule,
    bgm_library: BgmLibrary<'a>,
    bgm: Option<BgmStream<'a>>,
    bgm_stopping: bool,
    bgm_pushed: Option<BgmProducerCheckpoint<'a>>,
    bgm_tail: Option<BgmStream<'a>>,
    native_bgm: Option<NativeBgmConsumer>,
    voice_schedule: VoiceSchedule,
    voice_library: VoiceLibrary,
    voices: VoiceStream,
    /// The recording mode's extra voice lanes, one per recording track.
    ///
    /// Each shares this timeline's clock, its SE driver and its BGM stream —
    /// there is exactly one of each, rendered once — and differs only in which
    /// container each voice request plays. That is what makes every output
    /// sample-identical everywhere except the voice: they are literally the
    /// same `se_block` and `bgm_block` mixed once per lane.
    ///
    /// `None` is that lane being off; with every lane off nothing below the
    /// voice lane changes at all: [`Self::render_tick`] takes the same path
    /// it always did.
    secondary: [Option<SecondaryVoiceLane>; RECORDING_LANES],
    se_block: Vec<i16>,
    voice_block: Vec<i16>,
    /// The speech share already inside a source-sound `se_block`. Each mix
    /// consumes it, so a block without source sound mixes none.
    speech_block: Vec<i16>,
    /// The dry world-sound share of the last rendered tick, for HD haptics;
    /// `felt_samples` long, empty when that tick had no source sound.
    felt_block: Vec<i16>,
    felt_samples: usize,
    bgm_block: Vec<StereoFrame>,
    accumulator: Vec<i32>,
    /// The listener's Music/Effects/Voices gains for lane 1's mix.
    mix_gains: MixGains,
    diagnostics: AudioDiagnostics,
    reports: Vec<Diagnostic>,
    accuracy_strict: bool,
}

#[derive(Debug)]
struct SecondaryVoiceLane {
    library: VoiceLibrary,
    voices: VoiceStream,
    block: Vec<i16>,
    accumulator: Vec<i32>,
    /// Requests this lane's library could not answer, i.e. lines this lane's
    /// release does not voice.
    unavailable: u64,
    /// Requests this lane started.
    started: u64,
    /// The source sound came without this lane's bus, so the lane went
    /// silent; reported once.
    bus_missing_reported: bool,
}

impl<'a> AudioTimeline<'a> {
    /// Every buffer this timeline will ever use is taken here.
    pub fn try_new(
        sample_rate: u32,
        tick_rate_numerator: u32,
        tick_rate_denominator: u32,
        block_frames: usize,
    ) -> Result<Self, ClockError> {
        let block_frames = block_frames.max(1);
        Ok(Self {
            clock: AudioClock::try_new(sample_rate, tick_rate_numerator, tick_rate_denominator)?,
            block_frames,
            sync_count: DEFAULT_SYNC_COUNT,
            in_game_pause: InGameAudioPause::default(),
            tick_states: BTreeMap::new(),
            se_schedule: SeSchedule::try_new(
                sample_rate,
                tick_rate_numerator,
                tick_rate_denominator,
            )?,
            se_synth: Synth::new(),
            se_mixer: Mixer::new(VOICE_COUNT, block_frames),
            se_events: Vec::new(),
            bgm_schedule: BgmSchedule::try_new(
                sample_rate,
                tick_rate_numerator,
                tick_rate_denominator,
            )?,
            bgm_library: BgmLibrary::new(),
            bgm: None,
            bgm_stopping: false,
            bgm_pushed: None,
            bgm_tail: None,
            native_bgm: None,
            voice_schedule: VoiceSchedule::try_new(
                sample_rate,
                tick_rate_numerator,
                tick_rate_denominator,
            )?,
            voice_library: VoiceLibrary::new(),
            voices: VoiceStream::new(block_frames),
            secondary: Default::default(),
            se_block: vec![0; block_frames * 2],
            voice_block: vec![0; block_frames * 2],
            speech_block: vec![0; block_frames * 2],
            felt_block: vec![0; block_frames * 2],
            felt_samples: 0,
            bgm_block: vec![[0; 2]; block_frames],
            accumulator: vec![0; block_frames * 2],
            mix_gains: MixGains::default(),
            diagnostics: AudioDiagnostics::default(),
            reports: Vec::new(),
            accuracy_strict: false,
        })
    }

    /// The engine's own rate at the media rate the SAC path decodes to.
    pub fn engine_default() -> Result<Self, ClockError> {
        Self::try_new(48_000, ENGINE_TICK_RATE, 1, DEFAULT_BLOCK_FRAMES)
    }

    /// Stop before submitting PCM when a reached sound consumer is known incomplete.
    pub fn set_accuracy_strict(&mut self, strict: bool) {
        self.accuracy_strict = strict;
    }

    pub fn clock(&self) -> AudioClock {
        self.clock
    }
    pub fn block_frames(&self) -> usize {
        self.block_frames
    }
    pub fn diagnostics(&self) -> AudioDiagnostics {
        self.diagnostics
    }
    pub fn bgm_library_mut(&mut self) -> &mut BgmLibrary<'a> {
        &mut self.bgm_library
    }
    pub fn voice_library_mut(&mut self) -> &mut VoiceLibrary {
        &mut self.voice_library
    }

    /// Arm recording lane `lane` (below [`RECORDING_LANES`]), and return its
    /// container library so the caller can fill it. Idempotent: a second call
    /// returns the same lane.
    ///
    /// Nothing else about the timeline changes. There is still one clock, one
    /// SE driver and one BGM stream; the lane adds its own [`VoiceStream`]
    /// fed from its own set of kind-3 containers.
    pub fn arm_secondary_voice_lane(&mut self, lane: usize) -> &mut VoiceLibrary {
        let block_frames = self.block_frames;
        let lane = self.secondary[lane].get_or_insert_with(|| SecondaryVoiceLane {
            library: VoiceLibrary::new(),
            voices: VoiceStream::new(block_frames),
            block: vec![0; block_frames * 2],
            accumulator: vec![0; block_frames * 2],
            unavailable: 0,
            started: 0,
            bus_missing_reported: false,
        });
        &mut lane.library
    }

    /// Whether any recording lane is armed.
    #[must_use]
    pub fn secondary_voice_lane(&self) -> bool {
        self.secondary.iter().any(Option::is_some)
    }

    /// Whether recording lane `lane` is armed.
    #[must_use]
    pub fn secondary_voice_lane_armed(&self, lane: usize) -> bool {
        self.secondary.get(lane).is_some_and(Option::is_some)
    }

    /// `(started, unavailable)` for recording lane `lane`, or `(0, 0)` when it
    /// is not armed.
    #[must_use]
    pub fn secondary_voice_counts(&self, lane: usize) -> (u64, u64) {
        self.secondary
            .get(lane)
            .and_then(Option::as_ref)
            .map_or((0, 0), |lane| (lane.started, lane.unavailable))
    }

    /// Recording lane `lane`'s currently sounding alias, for a report.
    #[must_use]
    pub fn secondary_voice_alias(&self, lane: usize) -> Option<u32> {
        self.secondary
            .get(lane)
            .and_then(Option::as_ref)
            .and_then(|lane| lane.voices.current())
            .map(|voice| voice.alias)
    }
    pub fn bgm(&self) -> Option<&BgmStream<'a>> {
        self.bgm.as_ref()
    }
    pub fn bgm_state(&self) -> &crate::bgm_schedule::BgmState {
        self.bgm_schedule.state()
    }
    pub fn voices(&self) -> &VoiceStream {
        &self.voices
    }
    /// Semantic dialogue future; attachment epochs and numeric serial
    /// values are excluded after their ordering has been encoded in the queue.
    pub fn voice_future_digest(&self) -> [u8; 32] {
        let mut hash = Digest::new();
        hash.update(b"lycoris-dialogue-future-v1");
        let mut word = |value: u32| hash.update(&value.to_le_bytes());
        word(self.clock.sample_rate());
        word(self.clock.tick_rate_numerator);
        word(self.clock.tick_rate_denominator);
        fold_u64(&mut word, self.clock.tick());
        fold_u64(&mut word, self.clock.sample());
        fold_usize(&mut word, self.block_frames);
        word(self.sync_count.to_bits());
        word(u32::from(self.in_game_pause.scene_held));
        word(u32::from(self.in_game_pause.master_volume));
        fold_usize(&mut word, self.tick_states.len());
        for (tick, (sync, pause)) in &self.tick_states {
            fold_u64(&mut word, *tick);
            word(sync.to_bits());
            word(u32::from(pause.scene_held));
            word(u32::from(pause.master_volume));
        }
        self.voice_schedule.fold_future(&mut word);
        self.voice_library
            .fold_pending(&self.voice_schedule, &mut word);
        self.voices.fold_future(&mut word);
        // One bit per armed lane, then each lane in order.
        word(
            self.secondary
                .iter()
                .enumerate()
                .filter(|(_, lane)| lane.is_some())
                .fold(0u32, |mask, (lane, _)| mask | (1 << lane)),
        );
        for lane in self.secondary.iter().flatten() {
            lane.library.fold_pending(&self.voice_schedule, &mut word);
            lane.voices.fold_future(&mut word);
        }
        hash.finish()
    }
    pub fn voice_future_inspection(&self) -> VoiceFutureInspection {
        VoiceFutureInspection {
            next_tick: self.clock.tick(),
            sample: self.clock.sample(),
            digest: self.voice_future_digest(),
            pending: self.voice_schedule.pending().to_vec(),
            primary: self.voices.inspection(),
            secondary: self
                .secondary
                .each_ref()
                .map(|lane| lane.as_ref().map(|lane| lane.voices.inspection())),
        }
    }
    pub(crate) fn voice_admission_floor(&self, producer: VoiceProducerStamp) -> u64 {
        self.voice_schedule.admission_floor(producer)
    }
    pub fn se_synth(&self) -> &Synth {
        &self.se_synth
    }

    /// Listener speaker mode changes only the IOP SE pan law. Source
    /// positions, EE requests and logical clocks are unchanged.
    pub fn set_speaker_mode(&mut self, mode: u8) {
        self.se_synth.speaker_mode = mode & 3;
        self.voices.set_speaker_mode(mode);
        for lane in self.secondary.iter_mut().flatten() {
            lane.voices.set_speaker_mode(mode);
        }
    }

    /// Listener bus gains for the next mixed block. Like the speaker mode they
    /// change emitted PCM only, never a source, schedule or clock.
    pub fn set_mix_gains(&mut self, gains: MixGains) {
        self.mix_gains = gains;
    }

    pub fn stop_bank_type_se(&mut self, slot: i32) {
        self.se_synth.stop_bank_type_se(slot, 0);
    }
    /// The events the last rendered tick produced, in module order.
    pub fn se_events(&self) -> &[VoiceEvent] {
        &self.se_events
    }
    /// Behaviours a source has that this service lacks, drained by the caller.
    pub fn take_reports(&mut self) -> Vec<Diagnostic> {
        let mut reports = std::mem::take(&mut self.reports);
        reports.extend(self.se_synth.take_diagnostics());
        reports.extend(self.voices.take_diagnostics());
        reports
    }
    /// Copy the transport's own missing-frame count in. The timeline never
    /// derives an underrun from its own starvation.
    pub fn observe_device_underruns(&mut self, frames: u64) {
        self.diagnostics.device_underrun_frames = frames;
    }
    /// The game's sync count per rendered tick, for a caller running a non-unit step.
    pub fn set_sync_count(&mut self, sync_count: f32) {
        self.sync_count = if sync_count.is_finite() && sync_count > 0.0 {
            sync_count
        } else {
            DEFAULT_SYNC_COUNT
        };
    }

    /// Game scene state for a published Run. Kept on its tick so lookahead
    /// cannot duck an earlier block; checkpoints retain it.
    /// Returns false if that Run has already rendered; a late publication
    /// cannot change the master of a different Run.
    pub fn submit_tick_state(&mut self, tick: u64, sync: f32, pause: InGameAudioPause) -> bool {
        if tick < self.clock.tick() {
            return false;
        }
        self.tick_states.insert(tick, (sync, pause));
        true
    }

    pub fn in_game_pause(&self) -> InGameAudioPause {
        self.in_game_pause
    }

    fn apply_tick_state(&mut self, tick: u64) {
        while self
            .tick_states
            .first_key_value()
            .is_some_and(|(key, _)| *key <= tick)
        {
            let Some((_, (sync, pause))) = self.tick_states.pop_first() else {
                break;
            };
            self.set_sync_count(sync);
            self.in_game_pause = pause;
        }
    }

    fn report(&mut self, code: &'static str, detail: String) {
        if self.reports.len() < 4096 {
            self.reports.push(Diagnostic { code, detail });
        }
    }

    // --- submission --------------------------------------------------------

    pub fn submit_se(&mut self, request: ScheduledRequest) -> Option<LateRequest> {
        let producer = self
            .voice_schedule
            .producer_stamp(request.tick, request.order);
        self.submit_se_stamped(request, producer)
    }
    pub(crate) fn submit_se_stamped(
        &mut self,
        request: ScheduledRequest,
        producer: VoiceProducerStamp,
    ) -> Option<LateRequest> {
        if let AudioRequest::StopSe { key, mask, fade } = &request.request {
            self.submit_voice_operation(ScheduledVoiceOperation {
                tick: request.tick,
                producer,
                operation: VoiceOperation::Stop {
                    key: *key,
                    mask: *mask,
                    fade: *fade,
                },
            });
        }
        let late = self.se_schedule.submit(request);
        if late.is_some() {
            self.diagnostics.late_se += 1;
        }
        late
    }
    pub fn submit_bgm(&mut self, request: ScheduledBgm) -> Option<LateBgm> {
        if self.native_bgm.is_some() {
            self.report(
                "audio.bgm.legacy_request_in_native_mode",
                format!(
                    "raw BGM request at tick {} was transcript-only after native ownership",
                    request.tick
                ),
            );
            return None;
        }
        let late = self.bgm_schedule.submit(request);
        if late.is_some() {
            self.diagnostics.late_bgm += 1;
        }
        late
    }

    /// Consume a committed BGM dispatch without advancing a controller, SAC
    /// decoder, IOP credit or ordinary EE request watermark.
    pub fn submit_bgm_dispatch(
        &mut self,
        dispatch: &BgmDispatch,
        attachment: u64,
    ) -> io::Result<Option<BgmDeliveryReceipt>> {
        match dispatch {
            BgmDispatch::LegacyRequests if self.native_bgm.is_none() => Ok(None),
            BgmDispatch::LegacyRequests => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "a qualified native BGM lifecycle cannot downgrade to legacy requests",
            )),
            BgmDispatch::NativeCommitted(batch) => self.commit_bgm(batch, attachment).map(Some),
        }
    }

    pub fn commit_bgm(
        &mut self,
        batch: &BgmCommittedBatch,
        attachment: u64,
    ) -> io::Result<BgmDeliveryReceipt> {
        if batch.session_generation != attachment {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "native BGM batch carries a stale delivery attachment",
            ));
        }
        if self.native_bgm.is_none() {
            self.native_bgm = Some(NativeBgmConsumer::new(
                attachment,
                self.clock.sample_rate(),
            )?);
            self.bgm = None;
            self.bgm_tail = None;
            self.bgm_pushed = None;
            self.bgm_stopping = false;
        }
        self.native_bgm
            .as_mut()
            .expect("native consumer was installed")
            .apply(batch)
    }

    pub fn bgm_consumer_inspection(&self) -> Option<BgmConsumerInspection> {
        self.native_bgm.as_ref().map(NativeBgmConsumer::inspection)
    }

    /// Scalar delivery evidence without building the full semantic inspection.
    pub fn bgm_consumer_probe(&self) -> Option<crate::bgm_output::BgmConsumerProbe> {
        self.native_bgm.as_ref().map(NativeBgmConsumer::probe)
    }

    pub fn native_bgm_delivery(&self) -> bool {
        self.native_bgm.is_some()
    }

    /// An active driver DMA stream must have a complete committed PCM block
    /// before physical rendering advances SE/dialogue or fills an endpoint.
    /// Initial/stopped driver silence and legacy streams remain renderable.
    pub fn native_bgm_ready_for_render(&self) -> bool {
        self.native_bgm
            .as_ref()
            .is_none_or(|consumer| consumer.render_ready(self.frames_in_next_tick()))
    }

    /// Retained ordinary controls whose EE tick has not rendered. Driver PCM
    /// may need another publication while an asset holds that tick; counting
    /// the actual queues bounds that extra admission independently of PCM.
    pub(crate) fn pending_ordinary_items(&self) -> usize {
        self.tick_states
            .len()
            .saturating_add(self.se_schedule.pending().len())
            .saturating_add(self.voice_schedule.pending().len())
    }

    pub(crate) fn bgm_admission_waits_for_render(&self, batch: &BgmCommittedBatch) -> bool {
        self.native_bgm.as_ref().is_some_and(|consumer| {
            consumer.admission_waits_for_render(batch, self.frames_in_next_tick())
        })
    }
    /// Resume physical delivery under a newer epoch at the producer's cut,
    /// after a delivery overrun. Only an installed `native_bgm` consumer rebinds.
    pub fn rebind_bgm_delivery(
        &mut self,
        attachment: u64,
        cut: BgmConsumerCut,
        iop_frame: u64,
    ) -> io::Result<()> {
        self.native_bgm
            .as_mut()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "native BGM rebind has no physical consumer",
                )
            })?
            .rebind(attachment, cut, iop_frame)
    }

    pub fn detach_bgm_delivery(&mut self, attachment: u64, cut: BgmConsumerCut) -> io::Result<()> {
        if self.native_bgm.is_none() {
            self.native_bgm = Some(NativeBgmConsumer::new(
                attachment,
                self.clock.sample_rate(),
            )?);
            self.bgm = None;
            self.bgm_tail = None;
            self.bgm_pushed = None;
            self.bgm_stopping = false;
        }
        self.native_bgm
            .as_mut()
            .expect("native consumer was installed")
            .detach(attachment, cut)
    }

    pub fn submit_voice(&mut self, request: ScheduledVoice) -> Option<LateVoice> {
        let producer = self
            .voice_schedule
            .producer_stamp(request.tick, request.order);
        self.submit_voice_stamped(request, producer)
    }
    pub(crate) fn submit_voice_stamped(
        &mut self,
        request: ScheduledVoice,
        producer: VoiceProducerStamp,
    ) -> Option<LateVoice> {
        self.submit_voice_operation(ScheduledVoiceOperation {
            tick: request.tick,
            producer,
            operation: VoiceOperation::Play(request.request),
        })
    }
    fn submit_voice_operation(&mut self, operation: ScheduledVoiceOperation) -> Option<LateVoice> {
        let refused = self.voice_schedule.refused();
        let late = self.voice_schedule.submit_operation(operation);
        if refused != self.voice_schedule.refused() {
            self.report("audio.voice.operation_capacity", format!(
                "voice operation at producer tick {} order {} was refused: the bounded pending queue is full",
                operation.producer.tick, operation.producer.order));
        }
        if late.is_some() {
            self.diagnostics.late_voice += 1;
        }
        late
    }

    /// Frames the next tick occupies, capped at the configured block.
    pub fn frames_in_next_tick(&self) -> usize {
        let frames = self.clock.frames_in_tick(self.clock.tick()).unwrap_or(0);
        usize::try_from(frames)
            .unwrap_or(self.block_frames)
            .min(self.block_frames)
    }

    // --- rendering ---------------------------------------------------------

    /// The last rendered tick's dry world-sound share, interleaved stereo.
    pub fn felt_share(&self) -> &[i16] {
        &self.felt_block[..self.felt_samples]
    }

    pub fn render_tick(&mut self, banks: &SeBankSet, out: &mut [i16]) -> io::Result<BlockReport> {
        self.render_tick_dual(banks, out, Default::default())
    }

    /// [`Self::render_tick`], additionally writing each armed recording
    /// lane's complete mix into its block in `seconds`.
    ///
    /// Every mix shares its SE and BGM blocks by construction — the same
    /// `se_block` and `bgm_block` are mixed once per lane — so each recording
    /// track stands alone as a complete mix and its music and effects are
    /// sample-identical to track 1's. An armed lane's driver is always
    /// stepped, block or not, so a silent render (a device recovery) leaves
    /// it exactly where an uninterrupted run would have.
    pub fn render_tick_dual(
        &mut self,
        banks: &SeBankSet,
        out: &mut [i16],
        seconds: LaneBlocks<'_>,
    ) -> io::Result<BlockReport> {
        self.felt_samples = 0;
        let tick = self.clock.tick();
        let start_sample = self.clock.sample();
        let frames = self.frames_in_next_tick();
        let samples = frames * 2;
        if out.len() < samples {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "audio block is shorter than the tick it must hold",
            ));
        }

        if self.native_sound_delivery() && !self.native_bgm_ready_for_render() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "source sound credit is not available for the complete physical block",
            ));
        }

        self.apply_tick_state(tick);
        let strict_checkpoint = self.accuracy_strict.then(|| self.checkpoint());
        self.step_bgm(tick)?;
        let source_sound = self.native_sound_delivery();
        let (se, voice) = if source_sound {
            self.step_native_sound(samples, true)?
        } else {
            (self.step_se(banks, samples), self.step_voice(samples)?)
        };
        let fault = if self.accuracy_strict && !source_sound {
            self.se_synth
                .accuracy_gap()
                .map(|(finding, detail)| UnsupportedAudioEffect {
                    finding,
                    tick,
                    detail: detail.to_owned(),
                })
                .or_else(|| {
                    (se.sounding + voice.sounding > VOICE_COUNT).then(|| UnsupportedAudioEffect {
                        finding: "MA08",
                        tick,
                        detail: format!(
                            "{} SE plus {} dialogue voices exceed the shared 48-voice native pool",
                            se.sounding, voice.sounding
                        ),
                    })
                })
        } else {
            None
        };
        if let Some(fault) = fault {
            if let Some(checkpoint) = strict_checkpoint.as_ref() {
                self.restore(checkpoint)?;
            }
            return Err(io::Error::new(io::ErrorKind::Unsupported, fault));
        }
        let (bgm, starved) = self.step_bgm_pcm(frames)?;

        if !source_sound && se.sounding + voice.sounding > VOICE_COUNT {
            self.diagnostics.voice_pool_over_capacity += 1;
        }

        let mix = self.mix(samples, out);
        self.mix_secondary(samples, seconds)?;
        self.clock
            .advance()
            .map_err(|error| io::Error::other(error.to_string()))?;
        Ok(BlockReport {
            tick,
            start_sample,
            frames,
            se,
            voice,
            bgm,
            mix,
            bgm_starved_frames: starved,
        })
    }

    /// Continue the IOP-owned sources while host preparation holds the EE Run.
    /// No scheduled command, EE music fade, or logical clock tick is advanced.
    pub fn render_host_hold_dual(
        &mut self,
        banks: &SeBankSet,
        out: &mut [i16],
        seconds: LaneBlocks<'_>,
    ) -> io::Result<BlockReport> {
        self.felt_samples = 0;
        let frames = self.frames_in_next_tick();
        let samples = frames * 2;
        if out.len() < samples {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "host hold audio block is too short",
            ));
        }
        if self.native_sound_delivery() && !self.native_bgm_ready_for_render() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "source sound credit is not available for the complete physical block",
            ));
        }
        let strict_checkpoint = self.accuracy_strict.then(|| self.checkpoint());
        if self.native_sound_delivery() {
            let (se, voice) = self.step_native_sound(samples, false)?;
            let (bgm, starved) = self.step_bgm_pcm(frames)?;
            let mix = self.mix(samples, out);
            self.mix_secondary(samples, seconds)?;
            return Ok(BlockReport {
                tick: self.clock.tick(),
                start_sample: self.clock.sample(),
                frames,
                se,
                voice,
                bgm,
                mix,
                bgm_starved_frames: starved,
            });
        }
        self.se_synth.begin_frame();
        let events = self.se_synth.frame(banks).to_vec();
        self.se_mixer.apply(&events);
        self.se_events = events;
        let se = SourceLevels::from_stats(self.se_mixer.render(
            banks,
            &mut self.se_synth,
            &mut self.se_block[..samples],
        ));
        self.voices.begin_frame();
        let voice = SourceLevels::from_stats(self.voices.render(&mut self.voice_block[..samples]));
        for lane in self.secondary.iter_mut().flatten() {
            lane.voices.begin_frame();
            lane.voices.render(&mut lane.block[..samples]);
        }
        let fault = if self.accuracy_strict {
            self.se_synth.accuracy_gap().map(|(finding, detail)| UnsupportedAudioEffect {
                finding,
                tick: self.clock.tick(),
                detail: detail.to_owned(),
            }).or_else(|| (se.sounding + voice.sounding > VOICE_COUNT).then(|| UnsupportedAudioEffect {
                finding: "MA08",
                tick: self.clock.tick(),
                detail: format!("{} SE plus {} dialogue voices exceed the shared 48-voice native pool during a host hold", se.sounding, voice.sounding),
            }))
        } else {
            None
        };
        if let Some(fault) = fault {
            if let Some(checkpoint) = strict_checkpoint.as_ref() {
                self.restore(checkpoint)?;
            }
            return Err(io::Error::new(io::ErrorKind::Unsupported, fault));
        }
        // This block represents one media field even while the EE clock is
        // held. The driver's VBlank-woken control thread advances the Pop gain.
        if self.native_bgm.is_none()
            && let Some(stream) = self.bgm.as_mut()
        {
            stream.run_pop_ramp_vblank()?;
        }
        let (bgm, starved) = self.step_bgm_pcm(frames)?;
        let mix = self.mix(samples, out);
        self.mix_secondary(samples, seconds)?;
        Ok(BlockReport {
            tick: self.clock.tick(),
            start_sample: self.clock.sample(),
            frames,
            se,
            voice,
            bgm,
            mix,
            bgm_starved_frames: starved,
        })
    }

    fn step_bgm(&mut self, tick: u64) -> io::Result<()> {
        if self.native_bgm.is_some() {
            return Ok(());
        }
        if let Some(stream) = self.bgm.as_mut() {
            stream.run_pop_ramp_vblank()?;
        }
        // A held scene skips the sound manager's per-frame step.
        // Already-issued requests can still reach the IOP during that hold;
        // only the EE manager fade/admission step stops advancing.
        let step = if self.in_game_pause.scene_held {
            self.bgm_schedule.tick_held(tick)
        } else {
            self.bgm_schedule.tick(tick, self.sync_count)
        };
        if step.push
            && let Some(stream) = self.bgm.as_ref().filter(|stream| !stream.ended())
        {
            self.bgm_pushed = Some(stream.producer_checkpoint());
        }
        let action = match step.action {
            Some(BgmAction::Pop {
                bank,
                music,
                volume,
                flags,
            }) => {
                if self
                    .bgm_pushed
                    .as_ref()
                    .is_some_and(|saved| saved.music == music)
                {
                    let mut stream = self
                        .bgm
                        .take()
                        .or_else(|| self.bgm_tail.take())
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::Unsupported,
                                "BGM Pop requires retained live EE synthesis state",
                            )
                        })?;
                    if stream.music() != music {
                        return Err(io::Error::new(
                            io::ErrorKind::Unsupported,
                            "BGM Pop after a different source requires shared EE synthesis ownership",
                        ));
                    }
                    stream.restore_producer(
                        self.bgm_pushed.as_ref().unwrap(),
                        self.bgm_schedule.state().register(),
                    )?;
                    stream.begin_pop_ramp()?;
                    self.bgm_pushed = None;
                    self.bgm = Some(stream);
                    self.bgm_stopping = false;
                    None
                } else {
                    // A source mismatch clears restore intent, retaining
                    // the one saved checkpoint for a later matching source.
                    Some(BgmAction::Start {
                        bank,
                        music,
                        volume,
                        flags,
                    })
                }
            }
            action => action,
        };
        match action {
            Some(BgmAction::Start { music, .. }) => {
                let register = self.bgm_schedule.state().register();
                match self.bgm_library.source(music) {
                    Some(source) => {
                        // Every request crosses two EE admission Runs. An
                        // inactive stream player also resets and
                        // fills its 0x18000-byte output ring before source
                        // sample zero reaches AutoDMA. Replacement reaches
                        // this action only after the old stream's fade and
                        // release, so it follows the fresh-start path too.
                        let fresh = self.bgm.as_ref().is_none_or(BgmStream::ended);
                        let startup_frames = self.native_bgm_startup_frames(tick, fresh)?;
                        // The initial playback ramp duration is unknown. Open the stream at its
                        // settled value; a finite initial ramp would only make the first frames
                        // quieter.
                        self.bgm = Some(BgmStream::start_with_native_admission(
                            source,
                            register,
                            PLAYBACK_RAMP_TARGET,
                            startup_frames,
                        )?);
                        self.bgm_stopping = false;
                    }
                    None => {
                        self.bgm = None;
                        self.bgm_stopping = false;
                        self.diagnostics.bgm_music_unavailable += 1;
                        self.report(
                            "audio.bgm.music_unavailable",
                            format!("music {music} was requested at tick {tick} but not prepared"),
                        );
                    }
                }
            }
            Some(BgmAction::Stop { fade, .. }) => {
                if fade == 0 || self.bgm.is_none() {
                    if let Some(stream) = self.bgm.take() {
                        self.bgm_tail = Some(stream);
                    }
                    self.bgm_stopping = false;
                } else {
                    // Keep decoding while `Run`'s ramp walks the register down;
                    // the stream is released when the ramp retires.
                    self.bgm_stopping = true;
                }
            }
            Some(BgmAction::Pop { .. }) => unreachable!("Pop handled before start/stop"),
            None => {}
        }
        if let (Some(volume), Some(stream)) = (step.volume, self.bgm.as_mut()) {
            stream.set_register(volume)?;
        }
        if self.bgm_stopping && !self.bgm_schedule.state().ramp().running() {
            if let Some(stream) = self.bgm.take() {
                self.bgm_tail = Some(stream);
            }
            self.bgm_stopping = false;
        }
        Ok(())
    }

    fn native_bgm_startup_frames(&self, tick: u64, fresh: bool) -> io::Result<u64> {
        let ready_tick = tick
            .checked_add(NATIVE_BGM_EE_ADMISSION_RUNS)
            .ok_or_else(|| io::Error::other("native BGM admission tick overflowed"))?;
        let start = self
            .clock
            .sample_of_tick(tick)
            .map_err(|error| io::Error::other(error.to_string()))?;
        let ready = self
            .clock
            .sample_of_tick(ready_tick)
            .map_err(|error| io::Error::other(error.to_string()))?;
        let ee_frames = ready
            .checked_sub(start)
            .ok_or_else(|| io::Error::other("native BGM admission moved backward"))?;
        let ring_frames = if fresh {
            native_sac_fresh_start_frames(self.clock.sample_rate())
                .map_err(|error| io::Error::other(error.to_string()))?
        } else {
            0
        };
        ee_frames
            .checked_add(ring_frames)
            .ok_or_else(|| io::Error::other("native BGM admission frames overflowed"))
    }

    /// The SE driver's frame, exactly as `se_schedule`'s contract requires:
    /// clear the event buffer, apply the tick's requests (which push events of
    /// their own), then run the frame.
    pub fn native_sound_delivery(&self) -> bool {
        self.native_bgm
            .as_ref()
            .is_some_and(NativeBgmConsumer::has_native_sound)
    }

    pub(crate) fn native_sound_delivery_pending(&self) -> bool {
        self.native_bgm
            .as_ref()
            .is_some_and(NativeBgmConsumer::sound_delivery_pending)
    }

    /// Source sound already advanced its shared voices and DSP on the admitted
    /// IOP credit. These schedules retain request provenance only; consuming
    /// their due rows must not start another SE or dialogue decoder.
    fn step_native_sound(
        &mut self,
        samples: usize,
        drain_requests: bool,
    ) -> io::Result<(SourceLevels, SourceLevels)> {
        if drain_requests {
            self.se_schedule.due(self.clock.tick());
            self.voice_schedule.due(self.clock.tick());
        }
        self.voice_block[..samples].fill(0);
        let alternates: LaneBlocks<'_> = self
            .secondary
            .each_mut()
            .map(|lane| lane.as_mut().map(|lane| &mut lane.block[..samples]));
        let (sounding, frames) = self.native_bgm.as_mut().unwrap().read_sound(
            &mut self.se_block[..samples],
            alternates,
            Some(&mut self.speech_block[..samples]),
            Some(&mut self.felt_block[..samples]),
        )?;
        if frames != samples / 2 {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "source sound credit is not available for the complete physical block",
            ));
        }
        self.felt_samples = samples;
        // PCM contains the canonical combined sound bus, including wet return.
        // Count dialogue separately without attributing its energy twice.
        let block = &self.se_block[..samples];
        let se = SourceLevels {
            frames,
            sounding: usize::from(sounding[0]),
            peak: block
                .iter()
                .map(|sample| i32::from(*sample).abs())
                .max()
                .unwrap_or(0),
            energy: block
                .iter()
                .map(|sample| i64::from(*sample).pow(2) as u64)
                .sum(),
            clipped: 0,
        };
        let voice = SourceLevels {
            frames,
            sounding: usize::from(sounding[1]),
            ..Default::default()
        };
        Ok((se, voice))
    }

    fn step_se(&mut self, banks: &SeBankSet, samples: usize) -> SourceLevels {
        let tick = self.clock.tick();
        self.se_synth.begin_frame();
        let due: Vec<ScheduledRequest> = self.se_schedule.due(tick).to_vec();
        for entry in &due {
            match &entry.request {
                AudioRequest::Spatial(volume) => self.se_synth.update_spatial(*volume),
                AudioRequest::Stack { pushed, fade } => {
                    let matched = self.se_synth.stack_se(*pushed, *fade);
                    self.report("audio.se.stack",format!("tick {tick} pushed={pushed} ramp=0 fade={fade} matched={matched}; sequences continue"));
                }
                AudioRequest::PlaySe(request) => {
                    if let Err(error) = self.se_synth.play_se(banks, request) {
                        self.report(
                            "audio.se.play_failed",
                            format!("tick {tick} PlaySe id {}: {error}", request.id),
                        );
                    }
                }

                AudioRequest::StopSe { key, mask, fade } => {
                    let matched = self.se_synth.stop_se(*key, *mask, *fade);
                    self.report(
                        if matched == 0 {
                            "audio.se.stop_matched_nothing"
                        } else {
                            "audio.se.stopped"
                        },
                        format!(
                            "tick {tick} StopSe key {key:#010x} mask {mask:#010x} fade {fade} \
                             took {matched} sequence(s)"
                        ),
                    );
                }
                other => self.report(
                    "audio.se.reported_not_rendered",
                    format!(
                        "tick {tick} opcode {:#04x} is carried, not rendered",
                        other.opcode()
                    ),
                ),
            }
        }
        let events = self.se_synth.frame(banks).to_vec();
        self.se_mixer.apply(&events);
        self.se_events = events;
        let stats = self
            .se_mixer
            .render(banks, &mut self.se_synth, &mut self.se_block[..samples]);
        SourceLevels::from_stats(stats)
    }

    fn step_voice(&mut self, samples: usize) -> io::Result<SourceLevels> {
        let tick = self.clock.tick();
        self.voices.begin_frame();
        let due = self.voice_schedule.due(tick).to_vec();
        for entry in &due {
            let request = match entry.operation {
                VoiceOperation::Stop { key, mask, fade } => {
                    self.voices.stop(key, mask, fade);
                    continue;
                }
                VoiceOperation::Play(request) => request,
            };
            match self.voice_library.container(request.alias) {
                Some(container) => {
                    let container = container.to_vec();
                    let identity = self
                        .voice_library
                        .identity(request.alias)
                        .expect("prepared voice has its content identity");
                    self.voices.start_prepared(request, container, identity)?;
                }
                None => {
                    self.diagnostics.voice_alias_unavailable += 1;
                    self.report(
                        "audio.voice.alias_unavailable",
                        format!(
                            "tick {tick} page voice {} (alias {}) was not prepared",
                            request.page_voice, request.alias
                        ),
                    );
                }
            }
        }
        let levels = SourceLevels::from_stats(self.voices.render(&mut self.voice_block[..samples]));
        self.step_secondary_voice(tick, &due, samples)?;
        Ok(levels)
    }

    /// Each armed recording lane's own frame: the **same** due requests,
    /// resolved in that lane's library and played by that lane's driver.
    fn step_secondary_voice(
        &mut self,
        tick: u64,
        due: &[ScheduledVoiceOperation],
        samples: usize,
    ) -> io::Result<()> {
        let mut missing: Vec<(usize, u32, u32)> = Vec::new();
        for (index, lane) in self.secondary.iter_mut().enumerate() {
            let Some(lane) = lane else {
                continue;
            };
            lane.voices.begin_frame();
            for entry in due {
                let request = match entry.operation {
                    VoiceOperation::Stop { key, mask, fade } => {
                        lane.voices.stop(key, mask, fade);
                        continue;
                    }
                    VoiceOperation::Play(request) => request,
                };
                match lane.library.container(request.alias) {
                    Some(container) => {
                        let container = container.to_vec();
                        let identity = lane
                            .library
                            .identity(request.alias)
                            .expect("prepared secondary voice has its content identity");
                        if lane.voices.start_prepared(request, container, identity)? {
                            lane.started += 1;
                        }
                    }
                    None => {
                        lane.unavailable += 1;
                        missing.push((index, request.page_voice, request.alias));
                    }
                }
            }
            lane.voices.render(&mut lane.block[..samples]);
        }
        // A missing successor adds no source. An earlier driver fade continues
        // through its tail, including on the release without the new line.
        for (lane, page_voice, alias) in missing {
            self.report(
                "audio.voice.secondary_alias_unavailable",
                format!(
                    "tick {tick} page voice {page_voice} (alias {alias}) is not in recording lane {lane}'s voice source; no successor was admitted"
                ),
            );
        }
        Ok(())
    }

    fn step_bgm_pcm(&mut self, frames: usize) -> io::Result<(SourceLevels, usize)> {
        let block = &mut self.bgm_block[..frames];
        let (decoded, starved) = match (self.native_bgm.as_mut(), self.bgm.as_mut()) {
            (Some(consumer), _) => (consumer.read_into(self.clock.tick(), block), 0),
            (None, Some(stream)) => {
                let before = stream.starved_frames();
                let decoded = stream.read_into(block)?;
                let starved = stream.starved_frames().saturating_sub(before) as usize;
                (decoded, starved)
            }
            (None, None) => {
                block.fill([0; 2]);
                (0, 0)
            }
        };
        self.diagnostics.starvation_frames_bgm += starved as u64;
        let mut levels = SourceLevels {
            frames,
            sounding: usize::from(decoded > 0),
            ..SourceLevels::default()
        };
        for frame in block.iter_mut() {
            // Only streamed PCM uses the Mono arithmetic mean; SE/dialogue
            // already used the per-voice speaker factors.
            if self.se_synth.speaker_mode == 1 {
                let mean = ((i32::from(frame[0]) + i32::from(frame[1])) / 2) as i16;
                *frame = [mean; 2];
            }
            for sample in frame {
                let value = i32::from(*sample);
                levels.peak = levels.peak.max(value.abs());
                levels.energy += (i64::from(value) * i64::from(value)) as u64;
            }
        }
        Ok((levels, starved))
    }

    /// Each recording lane's mix: this tick's shared SE and BGM plus that
    /// lane's voice block. Nothing is re-rendered — the same two slices lane 1
    /// used are added again — which is why every output's music and effects
    /// are bit-identical.
    fn mix_secondary(&mut self, samples: usize, outs: LaneBlocks<'_>) -> io::Result<()> {
        let source_sound = self.native_sound_delivery();
        // Source sound without a lane's bus would leave that lane with the
        // music alone; it stays silent instead.
        let bus_missing: [bool; RECORDING_LANES] = std::array::from_fn(|lane| {
            source_sound
                && !self
                    .native_bgm
                    .as_ref()
                    .is_some_and(|consumer| consumer.sound_alternate_read(lane))
        });
        let mut newly_missing = [false; RECORDING_LANES];
        for ((lane, missing), report) in self
            .secondary
            .iter_mut()
            .zip(bus_missing)
            .zip(&mut newly_missing)
        {
            if missing
                && let Some(lane) = lane
                && !lane.bus_missing_reported
            {
                lane.bus_missing_reported = true;
                *report = true;
            }
        }
        for (lane, report) in newly_missing.into_iter().enumerate() {
            if report {
                self.report(
                    "audio.secondary.no_second_language_bus",
                    format!(
                        "tick {}: the source sound carries no bus for recording lane {lane}; that lane is silent",
                        self.clock.tick()
                    ),
                );
            }
        }
        let Self {
            secondary,
            se_block,
            bgm_block,
            in_game_pause,
            voice_block,
            ..
        } = self;
        for ((lane, out), missing) in secondary.iter_mut().zip(outs).zip(bus_missing) {
            let (Some(out), Some(lane)) = (out, lane.as_mut()) else {
                continue;
            };
            if out.len() < samples {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a recording lane's audio block is shorter than the tick it must hold",
                ));
            }
            if missing {
                out[..samples].fill(0);
                continue;
            }
            let (accumulator, block) = (&mut lane.accumulator, &lane.block);
            mix_into_master(
                &mut accumulator[..samples],
                if source_sound {
                    &voice_block[..samples]
                } else {
                    &se_block[..samples]
                },
                &block[..samples],
                &bgm_block[..samples / 2],
                out,
                in_game_pause.master_volume,
            );
        }
        Ok(())
    }

    fn mix(&mut self, samples: usize, out: &mut [i16]) -> SourceLevels {
        let levels = if self.mix_gains.is_unity() {
            mix_into_master(
                &mut self.accumulator[..samples],
                &self.se_block[..samples],
                &self.voice_block[..samples],
                &self.bgm_block[..samples / 2],
                out,
                self.in_game_pause.master_volume,
            )
        } else {
            let samples = samples.min(out.len());
            let accumulator = &mut self.accumulator[..samples];
            sum_gained(
                accumulator,
                &self.se_block[..samples],
                &self.voice_block[..samples],
                &self.speech_block[..samples],
                &self.bgm_block[..samples / 2],
                self.mix_gains,
            );
            let levels = saturate(accumulator, out);
            apply_master(out, levels, self.in_game_pause.master_volume)
        };
        self.speech_block.fill(0);
        levels
    }

    // --- checkpoints -------------------------------------------------------

    /// The logical positions alone, for a `SessionCheckpoint`.
    pub fn positions(&self) -> AudioPositions {
        let native = self.native_bgm.as_ref();
        let native_control = native.and_then(NativeBgmConsumer::control);
        AudioPositions {
            tick: self.clock.tick(),
            sample: self.clock.sample(),
            bgm_music: if let Some(control) = native_control {
                usize::try_from(control.active_bank)
                    .ok()
                    .and_then(|bank| control.banks.get(bank))
                    .map(|bank| bank.music)
                    .filter(|music| *music != 0)
            } else {
                self.bgm.as_ref().map(BgmStream::music)
            },
            bgm_sample: native.map_or_else(
                || self.bgm.as_ref().map_or(0, BgmStream::position),
                NativeBgmConsumer::consumed_source_frames,
            ),
            bgm_gain: self.bgm.as_ref().map_or(0, BgmStream::gain),
            bgm_register: native_control.map_or_else(
                || self.bgm_schedule.state().register(),
                |control| control.register,
            ),
            se_sequences: self.se_synth.playing(),
            voice_alias: self.voices.current().map(|voice| voice.alias),
        }
    }

    /// A complete resume point: the positions above plus the driver, mixer,
    /// schedule and codec state needed to reproduce the following blocks.
    pub fn checkpoint(&self) -> AudioCheckpoint<'a> {
        AudioCheckpoint {
            positions: self.positions(),
            clock: self.clock,
            sync_count: self.sync_count,
            in_game_pause: self.in_game_pause,
            tick_states: self.tick_states.clone(),
            se_schedule: self.se_schedule.clone(),
            se_synth: self.se_synth.clone(),
            se_mixer: self.se_mixer.clone(),
            bgm_schedule: self.bgm_schedule.clone(),
            bgm: self.bgm.as_ref().map(BgmStream::checkpoint),
            bgm_music: self.bgm.as_ref().map(BgmStream::music),
            bgm_stopping: self.bgm_stopping,
            bgm_pushed: self.bgm_pushed.clone(),
            bgm_tail: self.bgm_tail.clone(),
            native_bgm: self.native_bgm.clone(),
            voice_schedule: self.voice_schedule.clone(),
            voice_library: self.voice_library.snapshot_pending(&self.voice_schedule),
            voices: self.voices.snapshot(),
            secondary_voices: self.secondary.each_ref().map(|lane| {
                lane.as_ref().map(|lane| {
                    (
                        lane.voices.snapshot(),
                        lane.started,
                        lane.unavailable,
                        lane.library.snapshot_pending(&self.voice_schedule),
                    )
                })
            }),
            diagnostics: self.diagnostics,
        }
    }

    /// Continue at `tick` with no history: restore `pristine` (a checkpoint
    /// taken before this timeline rendered or scheduled anything), move the
    /// clock to `tick`'s first sample without rendering the ticks before it,
    /// and, for a `native_bgm` owner restored at its cut, install a
    /// consumer that resumes after that cut. Libraries and cumulative
    /// diagnostics are kept; schedules, drivers and streams start empty.
    pub(crate) fn restart_from_snapshot(
        &mut self,
        pristine: &AudioCheckpoint<'a>,
        tick: u64,
        native_bgm: Option<(u64, BgmConsumerCut)>,
    ) -> io::Result<()> {
        // Everything that can fail is checked before any state changes.
        let consumer = native_bgm
            .map(|(attachment, cut)| {
                let mut consumer =
                    NativeBgmConsumer::restored(attachment, self.clock.sample_rate(), cut)?;
                // Credits of the restored attachment that reached the cold
                // consumer first were staged waiting for credit 1 and already
                // acknowledged: they continue this cut. A refused one ends the
                // carry-over (the consumer is unchanged by it).
                let early = self
                    .native_bgm
                    .as_ref()
                    .map_or_else(Vec::new, |previous| previous.staged_batches(attachment));
                for batch in early
                    .iter()
                    .filter(|batch| batch.service_serial > cut.service_serial)
                {
                    if consumer.apply(batch).is_err() {
                        break;
                    }
                }
                Ok::<_, io::Error>(consumer)
            })
            .transpose()?;
        let mut clock = pristine.clock;
        clock
            .seek_tick(tick)
            .map_err(|error| io::Error::other(error.to_string()))?;
        let diagnostics = self.diagnostics;
        self.restore(pristine)?;
        self.clock = clock;
        self.native_bgm = consumer;
        self.diagnostics = diagnostics;
        Ok(())
    }

    /// Restore a checkpoint taken from this timeline's own libraries.
    pub fn restore(&mut self, checkpoint: &AudioCheckpoint<'a>) -> io::Result<()> {
        self.clock = checkpoint.clock;
        self.sync_count = checkpoint.sync_count;
        self.in_game_pause = checkpoint.in_game_pause;
        self.tick_states = checkpoint.tick_states.clone();
        self.se_schedule = checkpoint.se_schedule.clone();
        self.se_synth = checkpoint.se_synth.clone();
        self.se_mixer = checkpoint.se_mixer.clone();
        self.bgm_schedule = checkpoint.bgm_schedule.clone();
        self.native_bgm = checkpoint.native_bgm.clone();
        self.voice_schedule = checkpoint.voice_schedule.clone();
        self.voice_library
            .restore_pending(&checkpoint.voice_library);
        self.voices.restore(&checkpoint.voices);
        for (index, saved) in checkpoint.secondary_voices.iter().enumerate() {
            if let Some((snapshot, started, unavailable, library)) = saved {
                self.arm_secondary_voice_lane(index);
                let lane = self.secondary[index]
                    .as_mut()
                    .expect("secondary voice lane was armed");
                lane.voices.restore(snapshot);
                lane.started = *started;
                lane.unavailable = *unavailable;
                lane.library.restore_pending(library);
            } else {
                self.secondary[index] = None;
            }
        }
        self.bgm_stopping = checkpoint.bgm_stopping;
        self.bgm_pushed = checkpoint.bgm_pushed.clone();
        self.bgm_tail = checkpoint.bgm_tail.clone();
        self.diagnostics = checkpoint.diagnostics;
        self.se_events.clear();
        match (&checkpoint.bgm, checkpoint.bgm_music) {
            (Some(state), Some(music)) => {
                let reusable = self
                    .bgm
                    .as_ref()
                    .is_some_and(|stream| stream.music() == music);
                if !reusable {
                    let source = self.bgm_library.source(music).ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "audio checkpoint names a music id this timeline cannot open",
                        )
                    })?;
                    self.bgm = Some(BgmStream::start(
                        source,
                        state.register(),
                        PLAYBACK_RAMP_TARGET,
                    )?);
                }
                if let Some(stream) = self.bgm.as_mut() {
                    stream.restore(state)?;
                }
            }
            _ => self.bgm = None,
        }
        Ok(())
    }
}

pub fn mix_into(
    accumulator: &mut [i32],
    se: &[i16],
    voice: &[i16],
    bgm: &[StereoFrame],
    out: &mut [i16],
) -> SourceLevels {
    let samples = accumulator.len().min(out.len());
    let accumulator = &mut accumulator[..samples];
    accumulator.fill(0);
    for (target, value) in accumulator.iter_mut().zip(se.iter()) {
        *target += i32::from(*value);
    }
    for (target, value) in accumulator.iter_mut().zip(voice.iter()) {
        *target += i32::from(*value);
    }
    for (pair, frame) in accumulator
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(bgm.iter())
    {
        pair[0] += i32::from(frame[0]);
        pair[1] += i32::from(frame[1]);
    }
    saturate(accumulator, out)
}

/// [`mix_into`]'s sum with the listener's bus gains. Source sound carries
/// speech inside `se`; `speech` names that share so it moves from Effects to
/// Voices. Its reverb return stays with Effects.
fn sum_gained(
    accumulator: &mut [i32],
    se: &[i16],
    voice: &[i16],
    speech: &[i16],
    bgm: &[StereoFrame],
    gains: MixGains,
) {
    let unity = i32::from(crate::recovery::UNITY_VOLUME);
    let [music, effects, voices] =
        [gains.music, gains.effects, gains.voices].map(|gain| i32::from(gain).min(unity));
    for (index, target) in accumulator.iter_mut().enumerate() {
        let sample = |block: &[i16]| block.get(index).map_or(0, |value| i32::from(*value));
        let spoken = sample(speech);
        *target = (effects * (sample(se) - spoken) + voices * (sample(voice) + spoken)) / unity;
    }
    for (pair, frame) in accumulator
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(bgm.iter())
    {
        pair[0] += music * i32::from(frame[0]) / unity;
        pair[1] += music * i32::from(frame[1]) / unity;
    }
}

/// Clamp the summed block into `out` and measure it.
fn saturate(accumulator: &[i32], out: &mut [i16]) -> SourceLevels {
    let samples = accumulator.len().min(out.len());
    let mut levels = SourceLevels {
        frames: samples / 2,
        ..SourceLevels::default()
    };
    for (target, value) in out[..samples].iter_mut().zip(accumulator.iter()) {
        let clamped = (*value).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
        if clamped != *value {
            levels.clipped += 1;
        }
        levels.peak = levels.peak.max(clamped.abs());
        levels.energy += (i64::from(clamped) * i64::from(clamped)) as u64;
        *target = clamped as i16;
    }
    for target in out.iter_mut().skip(samples) {
        *target = 0;
    }
    levels.sounding = usize::from(levels.peak > 0);
    levels
}

/// The SPU2 core-1 master follows the saturated output sum. It changes
/// emitted PCM, never the gain/envelopes or positions of individual sources.
fn mix_into_master(
    accumulator: &mut [i32],
    se: &[i16],
    voice: &[i16],
    bgm: &[StereoFrame],
    out: &mut [i16],
    master_volume: u16,
) -> SourceLevels {
    let levels = mix_into(accumulator, se, voice, bgm, out);
    apply_master(out, levels, master_volume)
}

fn apply_master(out: &mut [i16], mut levels: SourceLevels, master_volume: u16) -> SourceLevels {
    let gain = i32::from(crate::voice::volume_register(master_volume as i16));
    levels.peak = 0;
    levels.energy = 0;
    for sample in &mut out[..levels.frames * 2] {
        let value = (i32::from(*sample) * gain) >> 15;
        *sample = value as i16;
        levels.peak = levels.peak.max(value.abs());
        levels.energy += (i64::from(value) * i64::from(value)) as u64;
    }
    levels.sounding = usize::from(levels.peak > 0);
    levels
}

/// One recording lane's driver, its `(started, unavailable)` counts and its
/// pending library.
type SecondaryVoiceCheckpoint = (VoiceStreamSnapshot, u64, u64, VoiceLibrarySnapshot);

/// A timeline resume point. Logical only: no device, stream or queue state.
pub struct AudioCheckpoint<'a> {
    positions: AudioPositions,
    clock: AudioClock,
    sync_count: f32,
    in_game_pause: InGameAudioPause,
    tick_states: BTreeMap<u64, (f32, InGameAudioPause)>,
    se_schedule: SeSchedule,
    se_synth: Synth,
    se_mixer: Mixer,
    bgm_schedule: BgmSchedule,
    bgm: Option<BgmStreamCheckpoint<'a>>,
    bgm_music: Option<u32>,
    bgm_stopping: bool,
    bgm_pushed: Option<BgmProducerCheckpoint<'a>>,
    bgm_tail: Option<BgmStream<'a>>,
    native_bgm: Option<NativeBgmConsumer>,
    voice_schedule: VoiceSchedule,
    voice_library: VoiceLibrarySnapshot,
    voices: VoiceStreamSnapshot,
    /// Each recording lane's voice driver state, when that lane is armed.
    secondary_voices: [Option<SecondaryVoiceCheckpoint>; RECORDING_LANES],
    diagnostics: AudioDiagnostics,
}

impl AudioCheckpoint<'_> {
    pub fn positions(&self) -> AudioPositions {
        self.positions
    }
    pub fn diagnostics(&self) -> AudioDiagnostics {
        self.diagnostics
    }
}

#[cfg(test)]
#[path = "../tests/unit/timeline/tests.rs"]
mod tests;
