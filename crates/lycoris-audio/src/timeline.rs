//! One audio timeline: the sound service's music and sound on the tick clock.
//!
//! [`AudioTimeline`] takes the PCM a session's sound service has produced and
//! mixes one interleaved stereo block per engine tick. It runs on a bounded
//! worker and blocks on nothing; a device callback only drains the finished
//! PCM through [`crate::transport`]. A lane with no sound service renders
//! silence.
//!
//! A late event (a request for a tick already rendered) and a device underrun
//! are separate counts. [`AudioCheckpoint`] carries logical positions only;
//! [`AudioPositions`] is the small `Copy` record a `SessionCheckpoint` embeds.
use crate::bgm_output::{
    BgmConsumerCut, BgmConsumerInspection, BgmDeliveryReceipt, NativeBgmConsumer,
};
use crate::clock::{ClockError, SampleClock, tick_to_sample};
use crate::device::MixGains;
use crate::mixer::DEFAULT_BLOCK_FRAMES;
use crate::se_schedule::{
    AudioRequest, ENGINE_TICK_RATE, LateRequest, ScheduledRequest, SeSchedule,
};
use crate::sequencer::Diagnostic;
use crate::transport::StereoFrame;
use crate::voice_schedule::{
    LateVoice, ScheduledVoice, ScheduledVoiceOperation, VoiceOperation, VoiceProducerStamp,
    VoiceSchedule,
};
use lycoris_engine::bgm_service::BgmCommittedBatch;
use lycoris_engine::world::audio::InGameAudioPause;
use std::{collections::BTreeMap, io};

pub use lycoris_engine::native_sound::RECORDING_LANES;

/// One optional output block per recording lane.
pub type LaneBlocks<'b> = [Option<&'b mut [i16]>; RECORDING_LANES];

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
}

/// Counters that must never be conflated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioDiagnostics {
    /// Requests submitted for a tick this timeline had already rendered.
    pub late_se: u64,
    pub late_voice: u64,
    /// Device missing frames, copied in from [`crate::device::DeviceStats`].
    /// This timeline never computes it.
    pub device_underrun_frames: u64,
}

/// The logical positions a `SessionCheckpoint` embeds. No device state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioPositions {
    /// The next tick to render.
    pub tick: u64,
    /// Rendered stereo frames since tick 0.
    pub sample: u64,
    pub bgm_music: Option<u32>,
    /// Music source frames the mix has taken.
    pub bgm_sample: u64,

    pub bgm_register: i32,
}

/// The sound service's music and sound on one clock.
pub struct AudioTimeline {
    clock: AudioClock,
    block_frames: usize,
    in_game_pause: InGameAudioPause,
    tick_states: BTreeMap<u64, InGameAudioPause>,
    /// Requests as the session published them: counted and dropped at their
    /// tick, never played here.
    se_schedule: SeSchedule,
    voice_schedule: VoiceSchedule,
    native_bgm: Option<NativeBgmConsumer>,
    /// The recording mode's extra lanes, one per recording track. Each mixes
    /// its own sound bus over the one shared music block; `None` is that lane
    /// being off.
    secondary: [Option<RecordingLane>; RECORDING_LANES],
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
    /// The listener's speaker mode; 1 is Mono.
    speaker_mode: u8,
    diagnostics: AudioDiagnostics,
    reports: Vec<Diagnostic>,
    /// Mod sound clips (feature `kh2-combo`), outside checkpoints.
    kh2_sounds: crate::kh2_sounds::Player,
}

#[derive(Debug)]
struct RecordingLane {
    block: Vec<i16>,
    accumulator: Vec<i32>,
    /// The source sound came without this lane's bus, so the lane went
    /// silent; reported once.
    bus_missing_reported: bool,
}

impl AudioTimeline {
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
            in_game_pause: InGameAudioPause::default(),
            tick_states: BTreeMap::new(),
            se_schedule: SeSchedule::try_new(
                sample_rate,
                tick_rate_numerator,
                tick_rate_denominator,
            )?,
            voice_schedule: VoiceSchedule::try_new(
                sample_rate,
                tick_rate_numerator,
                tick_rate_denominator,
            )?,
            native_bgm: None,
            secondary: Default::default(),
            se_block: vec![0; block_frames * 2],
            voice_block: vec![0; block_frames * 2],
            speech_block: vec![0; block_frames * 2],
            felt_block: vec![0; block_frames * 2],
            felt_samples: 0,
            bgm_block: vec![[0; 2]; block_frames],
            accumulator: vec![0; block_frames * 2],
            mix_gains: MixGains::default(),
            speaker_mode: 0,
            diagnostics: AudioDiagnostics::default(),
            reports: Vec::new(),
            kh2_sounds: crate::kh2_sounds::Player::default(),
        })
    }

    /// The engine's own rate at the sound service's media rate.
    pub fn engine_default() -> Result<Self, ClockError> {
        Self::try_new(48_000, ENGINE_TICK_RATE, 1, DEFAULT_BLOCK_FRAMES)
    }

    pub fn clock(&self) -> AudioClock {
        self.clock
    }

    /// A snapshot or entry picture already owns the current tick. The first
    /// ordinary sound block can belong to its successor. Move the time label
    /// without rendering a silent block or consuming a second sound credit.
    pub(crate) fn start_native_tick(&mut self, tick: u64) -> io::Result<u64> {
        let before = self.clock.sample();
        if self.clock.tick().checked_add(1) == Some(tick) {
            self.clock
                .seek_tick(tick)
                .map_err(|e| io::Error::other(e.to_string()))?;
        }
        Ok(self.clock.sample() - before)
    }
    pub fn block_frames(&self) -> usize {
        self.block_frames
    }
    pub fn diagnostics(&self) -> AudioDiagnostics {
        self.diagnostics
    }

    /// Arm recording lane `lane` (below [`RECORDING_LANES`]). Idempotent.
    /// Nothing else about the timeline changes.
    pub fn arm_secondary_voice_lane(&mut self, lane: usize) {
        let block_frames = self.block_frames;
        self.secondary[lane].get_or_insert_with(|| RecordingLane {
            block: vec![0; block_frames * 2],
            accumulator: vec![0; block_frames * 2],
            bus_missing_reported: false,
        });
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

    pub(crate) fn voice_admission_floor(&self, producer: VoiceProducerStamp) -> u64 {
        self.voice_schedule.admission_floor(producer)
    }

    /// Listener speaker mode. Mono folds the music block here; the sound
    /// service applies the mode to its own voices.
    pub fn set_speaker_mode(&mut self, mode: u8) {
        self.speaker_mode = mode & 3;
    }

    /// Listener bus gains for the next mixed block. Like the speaker mode they
    /// change emitted PCM only, never a source, schedule or clock.
    pub fn set_mix_gains(&mut self, gains: MixGains) {
        self.mix_gains = gains;
    }

    /// Notes for a report, drained by the caller.
    pub fn take_reports(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.reports)
    }
    /// Copy the transport's own missing-frame count in. The timeline never
    /// derives an underrun itself.
    pub fn observe_device_underruns(&mut self, frames: u64) {
        self.diagnostics.device_underrun_frames = frames;
    }

    /// Game scene state for a published Run. Kept on its tick so lookahead
    /// cannot duck an earlier block; checkpoints retain it.
    /// Returns false if that Run has already rendered; a late publication
    /// cannot change the master of a different Run.
    pub fn submit_tick_state(&mut self, tick: u64, pause: InGameAudioPause) -> bool {
        if tick < self.clock.tick() {
            return false;
        }
        self.tick_states.insert(tick, pause);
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
            let Some((_, pause)) = self.tick_states.pop_first() else {
                break;
            };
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

    pub fn commit_bgm(
        &mut self,
        batch: &BgmCommittedBatch,
        attachment: u64,
    ) -> io::Result<BgmDeliveryReceipt> {
        if batch.session_generation != attachment {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "music batch from another connection",
            ));
        }
        if self.native_bgm.is_none() {
            self.native_bgm = Some(NativeBgmConsumer::new(
                attachment,
                self.clock.sample_rate(),
            )?);
        }
        self.native_bgm
            .as_mut()
            .expect("native consumer was installed")
            .apply(batch)
    }

    pub fn bgm_consumer_inspection(&self) -> Option<BgmConsumerInspection> {
        self.native_bgm.as_ref().map(NativeBgmConsumer::inspection)
    }

    /// Scalar delivery counts without building the full inspection.
    pub fn bgm_consumer_probe(&self) -> Option<crate::bgm_output::BgmConsumerProbe> {
        self.native_bgm.as_ref().map(NativeBgmConsumer::probe)
    }

    pub fn native_bgm_delivery(&self) -> bool {
        self.native_bgm.is_some()
    }

    /// An active driver DMA stream must have a complete committed PCM block
    /// before physical rendering advances SE/dialogue or fills an endpoint.
    /// Initial/stopped driver silence remains renderable.
    pub fn native_bgm_ready_for_render(&self) -> bool {
        self.native_bgm
            .as_ref()
            .is_none_or(|consumer| consumer.render_ready(self.frames_in_next_tick()))
    }

    /// Kept ordinary controls whose EE tick has not rendered. Driver PCM
    /// may need another publication before that tick renders; counting the
    /// actual queues bounds those extra publications independently of PCM.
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
                    "music reattach: no music output",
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
            self.report(
                "audio.voice.operation_capacity",
                format!(
                    "voice operation at tick {} order {} refused: pending queue full",
                    operation.producer.tick, operation.producer.order
                ),
            );
        }
        if late.is_some() {
            self.diagnostics.late_voice += 1;
        }
        late
    }

    /// Mod sound clips the Run of `tick` requested.
    pub fn submit_kh2_sounds(
        &mut self,
        tick: u64,
        sounds: &[lycoris_engine::world::audio::Kh2Sound],
        voices: &[lycoris_engine::world::audio::Kh2Voices],
    ) {
        self.kh2_sounds.submit(tick, sounds, voices);
    }

    /// Adds the sounding mod clips to this block's effects bus, and to a
    /// recording lane whose block stands in for the effects.
    fn mix_kh2_sounds(&mut self, tick: Option<u64>, samples: usize, source_sound: bool) {
        if self.kh2_sounds.is_idle() {
            return;
        }
        let rate = self.clock.sample_rate();
        let Self {
            kh2_sounds,
            se_block,
            secondary,
            ..
        } = self;
        let mut effects: Vec<&mut [i16]> = vec![&mut se_block[..samples]];
        if source_sound {
            effects.extend(
                secondary
                    .iter_mut()
                    .flatten()
                    .map(|lane| &mut lane.block[..samples]),
            );
        }
        kh2_sounds.render(tick, rate, &mut effects);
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

    pub fn render_tick(&mut self, out: &mut [i16]) -> io::Result<BlockReport> {
        self.render_tick_dual(out, Default::default())
    }

    /// [`Self::render_tick`], additionally writing each armed recording
    /// lane's complete mix into its block in `seconds`. Every lane mixes the
    /// same music block, so each track stands alone as a complete mix.
    pub fn render_tick_dual(
        &mut self,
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
                "audio block shorter than one tick",
            ));
        }

        if self.native_sound_delivery() && !self.native_bgm_ready_for_render() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "sound not ready for whole audio block",
            ));
        }

        self.apply_tick_state(tick);
        let (se, voice) = self.step_sound(samples, true)?;
        let bgm = self.step_bgm_pcm(frames);
        let source_sound = self.native_sound_delivery();
        self.mix_kh2_sounds(Some(tick), samples, source_sound);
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
        })
    }

    /// Continue the IOP-owned sources while host preparation holds the EE Run.
    /// No scheduled request and no logical clock tick is advanced.
    pub fn render_host_hold_dual(
        &mut self,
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
                "sound not ready for whole audio block",
            ));
        }
        let (se, voice) = self.step_sound(samples, false)?;
        let bgm = self.step_bgm_pcm(frames);
        let source_sound = self.native_sound_delivery();
        self.mix_kh2_sounds(None, samples, source_sound);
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
        })
    }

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

    /// One block of the sound service's PCM; silence without the service.
    /// The request schedules only record what was asked for: their due rows
    /// are dropped here and start nothing.
    fn step_sound(
        &mut self,
        samples: usize,
        drain_requests: bool,
    ) -> io::Result<(SourceLevels, SourceLevels)> {
        if drain_requests {
            self.se_schedule.due(self.clock.tick());
            self.voice_schedule.due(self.clock.tick());
        }
        self.voice_block[..samples].fill(0);
        let Some(consumer) = self
            .native_bgm
            .as_mut()
            .filter(|consumer| consumer.has_native_sound())
        else {
            self.se_block[..samples].fill(0);
            for lane in self.secondary.iter_mut().flatten() {
                lane.block[..samples].fill(0);
            }
            let silent = SourceLevels {
                frames: samples / 2,
                ..SourceLevels::default()
            };
            return Ok((silent, silent));
        };
        let alternates: LaneBlocks<'_> = self
            .secondary
            .each_mut()
            .map(|lane| lane.as_mut().map(|lane| &mut lane.block[..samples]));
        let (sounding, frames) = consumer.read_sound(
            &mut self.se_block[..samples],
            alternates,
            Some(&mut self.speech_block[..samples]),
            Some(&mut self.felt_block[..samples]),
        )?;
        if frames != samples / 2 {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "sound not ready for whole audio block",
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

    fn step_bgm_pcm(&mut self, frames: usize) -> SourceLevels {
        let block = &mut self.bgm_block[..frames];
        let read = match self.native_bgm.as_mut() {
            Some(consumer) => consumer.read_into(self.clock.tick(), block),
            None => {
                block.fill([0; 2]);
                0
            }
        };
        let mut levels = SourceLevels {
            frames,
            sounding: usize::from(read > 0),
            ..SourceLevels::default()
        };
        for frame in block.iter_mut() {
            // Only streamed PCM uses the Mono arithmetic mean; SE/dialogue
            // already used the per-voice speaker factors.
            if self.speaker_mode == 1 {
                let mean = ((i32::from(frame[0]) + i32::from(frame[1])) / 2) as i16;
                *frame = [mean; 2];
            }
            for sample in frame {
                let value = i32::from(*sample);
                levels.peak = levels.peak.max(value.abs());
                levels.energy += (i64::from(value) * i64::from(value)) as u64;
            }
        }
        levels
    }

    /// Each recording lane's mix: that lane's own sound bus over this tick's
    /// shared music block.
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
                        "tick {}: no sound bus for recording lane {lane}; lane silent",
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
                    "recording lane audio block shorter than one tick",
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
        let control = native.and_then(NativeBgmConsumer::control);
        AudioPositions {
            tick: self.clock.tick(),
            sample: self.clock.sample(),
            bgm_music: control.and_then(|control| {
                usize::try_from(control.active_bank)
                    .ok()
                    .and_then(|bank| control.banks.get(bank))
                    .map(|bank| bank.music)
                    .filter(|music| *music != 0)
            }),
            bgm_sample: native.map_or(0, NativeBgmConsumer::consumed_source_frames),
            bgm_register: control.map_or(0, |control| control.register),
        }
    }

    /// A complete resume point: the positions above plus the schedules and
    /// delivered PCM needed to reproduce the following blocks.
    pub fn checkpoint(&self) -> AudioCheckpoint {
        AudioCheckpoint {
            positions: self.positions(),
            clock: self.clock,
            in_game_pause: self.in_game_pause,
            tick_states: self.tick_states.clone(),
            se_schedule: self.se_schedule.clone(),
            voice_schedule: self.voice_schedule.clone(),
            native_bgm: self.native_bgm.clone(),
            lanes: self.secondary.each_ref().map(Option::is_some),
            speaker_mode: self.speaker_mode,
            diagnostics: self.diagnostics,
        }
    }

    /// Continue at `tick` with no history: restore `pristine` (a checkpoint
    /// taken before this timeline rendered or scheduled anything), move the
    /// clock to `tick`'s first sample without rendering the ticks before it,
    /// and, for a sound service restored at its cut (`native_bgm`), install a
    /// consumer that resumes after that cut. Cumulative diagnostics are kept;
    /// schedules start empty.
    pub(crate) fn restart_from_snapshot(
        &mut self,
        pristine: &AudioCheckpoint,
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
        self.restore(pristine);
        self.clock = clock;
        self.native_bgm = consumer;
        self.diagnostics = diagnostics;
        Ok(())
    }

    /// Restore a checkpoint taken from this timeline.
    pub fn restore(&mut self, checkpoint: &AudioCheckpoint) {
        self.clock = checkpoint.clock;
        self.in_game_pause = checkpoint.in_game_pause;
        self.tick_states = checkpoint.tick_states.clone();
        self.se_schedule = checkpoint.se_schedule.clone();
        self.voice_schedule = checkpoint.voice_schedule.clone();
        self.native_bgm = checkpoint.native_bgm.clone();
        for (index, armed) in checkpoint.lanes.into_iter().enumerate() {
            if armed {
                self.arm_secondary_voice_lane(index);
            } else {
                self.secondary[index] = None;
            }
        }
        self.speaker_mode = checkpoint.speaker_mode;
        self.diagnostics = checkpoint.diagnostics;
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

/// A timeline resume point. Logical only: no device, stream or queue state.
pub struct AudioCheckpoint {
    positions: AudioPositions,
    clock: AudioClock,
    in_game_pause: InGameAudioPause,
    tick_states: BTreeMap<u64, InGameAudioPause>,
    se_schedule: SeSchedule,
    voice_schedule: VoiceSchedule,
    native_bgm: Option<NativeBgmConsumer>,
    /// Which recording lanes are armed.
    lanes: [bool; RECORDING_LANES],
    speaker_mode: u8,
    diagnostics: AudioDiagnostics,
}

impl AudioCheckpoint {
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
