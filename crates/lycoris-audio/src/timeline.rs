//! One audio timeline: SE, BGM and dialogue voice on the same tick clock.
//!
//! [`AudioTimeline`] owns three schedules and three renderers and produces one
//! interleaved stereo block per engine tick. It is *preparation-side*: every
//! method here decodes, allocates on construction only, and blocks on nothing,
//! so the whole thing runs on a bounded worker and a device callback only ever
//! drains the finished PCM through [`crate::transport`]. Nothing in
//! this module opens a file or a device: BGM inputs arrive through
//! [`BgmLibrary`] and voice containers through [`VoiceLibrary`], both filled by
//! the caller before the run.
//!
//! **Three diagnostics stay separate:**
//! a *late event* is a request submitted for a tick already rendered; a
//! *starvation* is this timeline having no audio to place in a block it must
//! still fill; a *device underrun* is the transport's own missing-frame count
//! and is only ever copied in from [`crate::device::DeviceStats`]. None is
//! inferred from another and none is summed with another.
//!
//! **Checkpoints carry logical positions only.** [`AudioCheckpoint`] holds the
//! tick, the sample position, the BGM decoder's delivered-frame position and
//! the driver state needed to resume; it holds no device handle, no queue and
//! no generation. [`AudioPositions`] is the small `Copy` record a
//! `SessionCheckpoint` embeds.
use crate::bank::SeBankSet;
use crate::bgm_schedule::{
    BgmAction, BgmLibrary, BgmProducerCheckpoint, BgmSchedule, BgmStream, BgmStreamCheckpoint,
    LateBgm, NATIVE_BGM_EE_ADMISSION_RUNS, PLAYBACK_RAMP_TARGET, ScheduledBgm,
    native_sac_fresh_start_frames,
};
use crate::clock::{ClockError, SampleClock, tick_to_sample};
use crate::mixer::{DEFAULT_BLOCK_FRAMES, Mixer, RenderStats};
use crate::se_schedule::{
    AudioRequest, ENGINE_TICK_RATE, LateRequest, ScheduledRequest, SeSchedule,
};
use crate::sequencer::{Diagnostic, Synth, VOICE_COUNT, VoiceEvent};
use crate::transport::StereoFrame;
use crate::voice_schedule::{
    LateVoice, ScheduledVoice, VoiceLibrary, VoiceSchedule, VoiceStream, VoiceStreamSnapshot,
};
use lycoris_engine::world::audio::InGameAudioPause;
use std::{collections::BTreeMap, io};

pub const DEFAULT_SYNC_COUNT: f32 = 1.0;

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
    /// voices, which is exactly where this port's split voice pools could
    /// differ from the console's shared one.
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

/// A reached native sound operation whose consumer is absent in this service.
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
            "audio accuracy stop [{}] tick {}: {}",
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
    voice_schedule: VoiceSchedule,
    voice_library: VoiceLibrary,
    voices: VoiceStream,
    /// The dual-language recording mode's **second** voice lane.
    ///
    /// It shares this timeline's clock, its SE driver and its BGM stream —
    /// there is exactly one of each, rendered once — and differs only in which
    /// container each voice request plays. That is what makes the two outputs
    /// sample-identical everywhere except the voice: they are literally the
    /// same `se_block` and `bgm_block` mixed twice.
    ///
    /// `None` is the mode being off, and then nothing below the voice lane
    /// changes at all: [`Self::render_tick`] takes the same path it always did.
    secondary: Option<SecondaryVoiceLane>,
    se_block: Vec<i16>,
    voice_block: Vec<i16>,
    bgm_block: Vec<StereoFrame>,
    accumulator: Vec<i32>,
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
    /// Requests this lane's library could not answer, i.e. lines the second
    /// release does not voice.
    unavailable: u64,
    /// Requests this lane started.
    started: u64,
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
            voice_schedule: VoiceSchedule::try_new(
                sample_rate,
                tick_rate_numerator,
                tick_rate_denominator,
            )?,
            voice_library: VoiceLibrary::new(),
            voices: VoiceStream::new(block_frames),
            secondary: None,
            se_block: vec![0; block_frames * 2],
            voice_block: vec![0; block_frames * 2],
            bgm_block: vec![[0; 2]; block_frames],
            accumulator: vec![0; block_frames * 2],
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

    /// Arm the second voice lane, and return its container library so the
    /// caller can fill it. Idempotent: a second call returns the same lane.
    ///
    /// Nothing else about the timeline changes. There is still one clock, one
    /// SE driver and one BGM stream; the lane adds a second [`VoiceStream`]
    /// fed from a second set of kind-3 containers.
    pub fn arm_secondary_voice_lane(&mut self) -> &mut VoiceLibrary {
        let block_frames = self.block_frames;
        let lane = self.secondary.get_or_insert_with(|| SecondaryVoiceLane {
            library: VoiceLibrary::new(),
            voices: VoiceStream::new(block_frames),
            block: vec![0; block_frames * 2],
            accumulator: vec![0; block_frames * 2],
            unavailable: 0,
            started: 0,
        });
        &mut lane.library
    }

    /// Whether the second voice lane is armed.
    #[must_use]
    pub fn secondary_voice_lane(&self) -> bool {
        self.secondary.is_some()
    }

    /// `(started, unavailable)` for the second lane, or `(0, 0)` when it is
    /// not armed.
    #[must_use]
    pub fn secondary_voice_counts(&self) -> (u64, u64) {
        self.secondary
            .as_ref()
            .map_or((0, 0), |lane| (lane.started, lane.unavailable))
    }

    /// The second lane's currently sounding alias, for a report.
    #[must_use]
    pub fn secondary_voice_alias(&self) -> Option<u32> {
        self.secondary
            .as_ref()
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
    pub fn se_synth(&self) -> &Synth {
        &self.se_synth
    }

    /// Listener speaker mode changes only the native IOP SE pan law. Source
    /// positions, EE requests and logical clocks are unchanged.
    pub fn set_speaker_mode(&mut self, mode: u8) {
        self.se_synth.speaker_mode = mode & 3;
        self.voices.set_speaker_mode(mode);
        if let Some(lane) = self.secondary.as_mut() {
            lane.voices.set_speaker_mode(mode);
        }
    }

    pub fn stop_bank_type_se(&mut self, slot: i32) {
        self.se_synth.stop_bank_type_se(slot, 0);
    }
    /// The events the last rendered tick produced, in module order.
    pub fn se_events(&self) -> &[VoiceEvent] {
        &self.se_events
    }
    /// Behaviours a source has and this port does not, drained by the caller.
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
    /// `gfSyncCount` per rendered tick, for a caller running a non-unit step.
    pub fn set_sync_count(&mut self, sync_count: f32) {
        self.sync_count = if sync_count.is_finite() && sync_count > 0.0 {
            sync_count
        } else {
            DEFAULT_SYNC_COUNT
        };
    }

    /// Native scene state for a published Run. Kept on its tick so lookahead
    /// cannot duck an earlier block; checkpoints and seek replay retain it.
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

    /// A new generation re-publishes controls at and after its seek boundary.
    pub fn discard_tick_states_from(&mut self, tick: u64) {
        self.tick_states.retain(|key, _| *key < tick);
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
        let late = self.se_schedule.submit(request);
        if late.is_some() {
            self.diagnostics.late_se += 1;
        }
        late
    }
    pub fn submit_bgm(&mut self, request: ScheduledBgm) -> Option<LateBgm> {
        let late = self.bgm_schedule.submit(request);
        if late.is_some() {
            self.diagnostics.late_bgm += 1;
        }
        late
    }
    pub fn submit_voice(&mut self, request: ScheduledVoice) -> Option<LateVoice> {
        let late = self.voice_schedule.submit(request);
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

    pub fn render_tick(&mut self, banks: &SeBankSet, out: &mut [i16]) -> io::Result<BlockReport> {
        self.render_tick_dual(banks, out, None)
    }

    /// [`Self::render_tick`], additionally writing the **second** lane's
    /// complete mix into `second` when one is armed.
    ///
    /// The two mixes share their SE and BGM blocks by construction — the same
    /// `se_block` and `bgm_block` are mixed twice — so track 2 stands alone as
    /// a complete second-language mix and its music and effects are
    /// sample-identical to track 1's. The second lane's driver is always
    /// stepped when it is armed, `second` or not, so a silent replay (a seek)
    /// leaves it exactly where an uninterrupted run would have.
    pub fn render_tick_dual(
        &mut self,
        banks: &SeBankSet,
        out: &mut [i16],
        second: Option<&mut [i16]>,
    ) -> io::Result<BlockReport> {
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

        self.apply_tick_state(tick);
        let strict_checkpoint = self.accuracy_strict.then(|| self.checkpoint());
        self.step_bgm(tick)?;
        let se = self.step_se(banks, samples);
        let voice = self.step_voice(samples)?;
        let fault = if self.accuracy_strict {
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

        if se.sounding + voice.sounding > VOICE_COUNT {
            self.diagnostics.voice_pool_over_capacity += 1;
        }

        let mix = self.mix(samples, out);
        self.mix_secondary(samples, second)?;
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
        second: Option<&mut [i16]>,
    ) -> io::Result<BlockReport> {
        let frames = self.frames_in_next_tick();
        let samples = frames * 2;
        if out.len() < samples {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "host hold audio block is too short",
            ));
        }
        let strict_checkpoint = self.accuracy_strict.then(|| self.checkpoint());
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
        if let Some(lane) = self.secondary.as_mut() {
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
        // held. Csd06's VBlank-woken control thread advances the Pop gain.
        if let Some(stream) = self.bgm.as_mut() {
            stream.run_pop_ramp_vblank()?;
        }
        let (bgm, starved) = self.step_bgm_pcm(frames)?;
        let mix = self.mix(samples, out);
        self.mix_secondary(samples, second)?;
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
        if let Some(stream) = self.bgm.as_mut() {
            stream.run_pop_ramp_vblank()?;
        }
        // USA SceneAfter branch 0x002C4C08 bypasses CRadiSound::Run.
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
                    // Native source mismatch clears restore intent, retaining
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
                        // Every request crosses the two traced EE admission
                        // Runs. A tracked inactive Csd player also resets and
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
        let due: Vec<ScheduledVoice> = self.voice_schedule.due(tick).to_vec();
        for entry in &due {
            match self.voice_library.container(entry.request.alias) {
                Some(container) => {
                    let container = container.to_vec();
                    self.voices.start(entry.request, container)?;
                }
                None => {
                    self.diagnostics.voice_alias_unavailable += 1;
                    self.report(
                        "audio.voice.alias_unavailable",
                        format!(
                            "tick {tick} page voice {} (alias {}) was not prepared",
                            entry.request.page_voice, entry.request.alias
                        ),
                    );
                }
            }
        }
        let levels = SourceLevels::from_stats(self.voices.render(&mut self.voice_block[..samples]));
        self.step_secondary_voice(tick, &due, samples)?;
        Ok(levels)
    }

    /// The second lane's own frame: the **same** due requests, resolved in the
    /// second library and played by the second driver.
    fn step_secondary_voice(
        &mut self,
        tick: u64,
        due: &[ScheduledVoice],
        samples: usize,
    ) -> io::Result<()> {
        let Some(lane) = self.secondary.as_mut() else {
            return Ok(());
        };
        let mut missing: Vec<(u32, u32)> = Vec::new();
        lane.voices.begin_frame();
        for entry in due {
            match lane.library.container(entry.request.alias) {
                Some(container) => {
                    let container = container.to_vec();
                    if lane.voices.start(entry.request, container)? {
                        lane.started += 1;
                    }
                }
                None => {
                    lane.unavailable += 1;
                    missing.push((entry.request.page_voice, entry.request.alias));
                }
            }
        }
        lane.voices.render(&mut lane.block[..samples]);
        // A line the second release does not voice: the lane sits in silence
        // and the page waits on the other one, which is the stated rule for a
        // one-language line. Reported so it is visible rather than inferred
        // from a quiet lane.
        for (page_voice, alias) in missing {
            self.report(
                "audio.voice.secondary_alias_unavailable",
                format!(
                    "tick {tick} page voice {page_voice} (alias {alias}) is not in the second                      voice source; lane 2 stays silent for this page"
                ),
            );
        }
        Ok(())
    }

    fn step_bgm_pcm(&mut self, frames: usize) -> io::Result<(SourceLevels, usize)> {
        let block = &mut self.bgm_block[..frames];
        let (decoded, starved) = match self.bgm.as_mut() {
            Some(stream) => {
                let before = stream.starved_frames();
                let decoded = stream.read_into(block)?;
                let starved = stream.starved_frames().saturating_sub(before) as usize;
                (decoded, starved)
            }
            None => {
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
            // Csd_ 0x2014: only streamed PCM uses the Mono arithmetic mean.
            // SE/dialogue already used Csm's native per-voice speaker factors.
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

    /// The second lane's mix: this tick's shared SE and BGM plus the second
    /// voice block. Nothing is re-rendered — the same two slices lane 1 used
    /// are added again — which is why the two outputs' music and effects are
    /// bit-identical.
    fn mix_secondary(&mut self, samples: usize, out: Option<&mut [i16]>) -> io::Result<()> {
        let Self {
            secondary,
            se_block,
            bgm_block,
            in_game_pause,
            ..
        } = self;
        let (Some(out), Some(lane)) = (out, secondary.as_mut()) else {
            return Ok(());
        };
        if out.len() < samples {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the second audio block is shorter than the tick it must hold",
            ));
        }
        let (accumulator, block) = (&mut lane.accumulator, &lane.block);
        mix_into_master(
            &mut accumulator[..samples],
            &se_block[..samples],
            &block[..samples],
            &bgm_block[..samples / 2],
            out,
            in_game_pause.master_volume,
        );
        Ok(())
    }

    fn mix(&mut self, samples: usize, out: &mut [i16]) -> SourceLevels {
        mix_into_master(
            &mut self.accumulator[..samples],
            &self.se_block[..samples],
            &self.voice_block[..samples],
            &self.bgm_block[..samples / 2],
            out,
            self.in_game_pause.master_volume,
        )
    }

    // --- checkpoints -------------------------------------------------------

    /// The logical positions alone, for a `SessionCheckpoint`.
    pub fn positions(&self) -> AudioPositions {
        AudioPositions {
            tick: self.clock.tick(),
            sample: self.clock.sample(),
            bgm_music: self.bgm.as_ref().map(BgmStream::music),
            bgm_sample: self.bgm.as_ref().map_or(0, BgmStream::position),
            bgm_gain: self.bgm.as_ref().map_or(0, BgmStream::gain),
            bgm_register: self.bgm_schedule.state().register(),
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
            voice_schedule: self.voice_schedule.clone(),
            voices: self.voices.snapshot(),
            secondary_voices: self
                .secondary
                .as_ref()
                .map(|lane| (lane.voices.snapshot(), lane.started, lane.unavailable)),
            diagnostics: self.diagnostics,
        }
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
        self.voice_schedule = checkpoint.voice_schedule.clone();
        self.voices.restore(&checkpoint.voices);
        if let (Some(lane), Some((snapshot, started, unavailable))) = (
            self.secondary.as_mut(),
            checkpoint.secondary_voices.as_ref(),
        ) {
            lane.voices.restore(snapshot);
            lane.started = *started;
            lane.unavailable = *unavailable;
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

/// The native core-1 master follows the saturated output sum. It changes
/// emitted PCM, never the gain/envelopes or positions of individual sources.
fn mix_into_master(
    accumulator: &mut [i32],
    se: &[i16],
    voice: &[i16],
    bgm: &[StereoFrame],
    out: &mut [i16],
    master_volume: u16,
) -> SourceLevels {
    let mut levels = mix_into(accumulator, se, voice, bgm, out);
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
    voice_schedule: VoiceSchedule,
    voices: VoiceStreamSnapshot,
    /// The second voice lane's driver state, when one is armed.
    secondary_voices: Option<(VoiceStreamSnapshot, u64, u64)>,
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
