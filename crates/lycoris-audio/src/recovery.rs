use crate::clock::RateRatio;
use crate::device::{DeviceLoss, DeviceRequest, DeviceStats, OutputDevice};
use crate::resample::{RateConverter, RateError};
use crate::sequencer::Diagnostic;
use crate::transport::{self, Consumer, Control, Generation, Producer, StereoFrame};
use std::{
    io,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

/// Frames the bounded queue holds. A power of two, as the transport requires.
pub const DEFAULT_QUEUE_FRAMES: usize = 8_192;
/// One 60 Hz engine tick at 48 kHz: the block the timeline renders.
pub const DEFAULT_BLOCK_FRAMES: usize = 800;

/// How hard to try to get a device back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryPolicy {
    pub max_attempts: u32,
    pub retry_delay: Duration,
}

impl Default for RecoveryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 10,
            retry_delay: Duration::from_millis(100),
        }
    }
}

/// Why a session left [`SessionState::Running`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LossCause {
    Reported(DeviceLoss),
    /// A started stream stopped consuming queued PCM without reporting loss.
    Stalled,
    /// `stream.play()` refused.
    StartFailed,
    /// The caller closed and reopened the stream deliberately, to exercise
    /// this path. Reported as such, never as a real device error.
    Simulated,
    /// The player chose another output device. The new device was opened
    /// before the old one closed.
    DeviceChanged,
}

impl LossCause {
    pub fn label(self) -> &'static str {
        match self {
            Self::Reported(DeviceLoss::Lost) => "device_not_available",
            Self::Reported(DeviceLoss::Retry) => "device_busy",
            Self::Reported(DeviceLoss::Glitch) => "stream_glitch",
            Self::Reported(DeviceLoss::Rerouted) => "stream_rerouted",
            Self::Reported(DeviceLoss::Fatal) => "stream_error",
            Self::Stalled => "stream_stalled",
            Self::StartFailed => "stream_start_failed",
            Self::Simulated => "simulated",
            Self::DeviceChanged => "device_changed",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionState {
    Running,
    /// Every reopen attempt failed; the session holds no device.
    Failed,
}

/// One outage, in full. Every field is a count or a position; none of it is a
/// physical measurement, and none of it is added silence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeviceGap {
    pub cause: LossCause,
    pub generation_before: u64,
    pub generation_after: u64,
    /// Timeline sample the lost device is known to have consumed through.
    pub timeline_sample_lost_from: u64,
    /// Timeline sample the new device was re-primed at — the session's audio
    /// checkpoint position, chosen by the caller.
    pub timeline_sample_resumed_at: u64,
    /// Timeline frames inside the span that no device ever played. Reported,
    /// never rendered as silence and never counted as starvation.
    pub timeline_frames_missed: u64,
    /// Device frames queued for the lost device that it never consumed.
    pub device_frames_discarded: u64,
    pub rate_before: u32,
    pub rate_after: u32,
    pub reopen_attempts: u32,
    pub outage_micros: u64,
}

impl DeviceGap {
    /// The `device.recovered` diagnostic, in the timeline's own report channel.
    pub fn diagnostic(&self) -> Diagnostic {
        Diagnostic {
            code: "device.recovered",
            detail: format!(
                "cause={} generation {}->{} rate {}->{} missed timeline samples {}..{} ({} frames) \
                 discarded {} queued device frames after {} us and {} reopen attempts; \
                 the span is reported, not filled with silence",
                self.cause.label(),
                self.generation_before,
                self.generation_after,
                self.rate_before,
                self.rate_after,
                self.timeline_sample_lost_from,
                self.timeline_sample_resumed_at,
                self.timeline_frames_missed,
                self.device_frames_discarded,
                self.outage_micros,
                self.reopen_attempts,
            ),
        }
    }
}

/// Counters summed across every device a session has used.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SessionTotals {
    pub callbacks: u64,
    pub output_frames: u64,
    pub rendered_frames: u64,
    pub missing_frames: u64,
    pub discarded_frames: u64,
    pub completion_silence_frames: u64,
    pub underrun_chunks: u64,
    pub errors: u64,
}

impl SessionTotals {
    fn absorb(&mut self, stats: &DeviceStats) {
        self.callbacks += stats.callbacks.load(Ordering::Relaxed);
        self.output_frames += stats.output_frames.load(Ordering::Relaxed);
        self.rendered_frames += stats.rendered_frames.load(Ordering::Relaxed);
        self.missing_frames += stats.missing_frames.load(Ordering::Relaxed);
        self.discarded_frames += stats.discarded_frames.load(Ordering::Relaxed);
        self.completion_silence_frames += stats.completion_silence_frames.load(Ordering::Relaxed);
        self.underrun_chunks += stats.underrun_chunks.load(Ordering::Relaxed);
        self.errors += stats.errors.load(Ordering::Relaxed);
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionConfig {
    /// The timeline's own rate, 48000.
    pub timeline_rate: u32,
    /// Device rate to ask for; `None` takes the device default.
    pub requested_device_rate: Option<u32>,
    pub queue_frames: usize,
    /// Largest timeline block a single [`DeviceSession::submit`] may take.
    pub block_frames: usize,
    pub timestamp_capacity: usize,
    /// Whether a reopen may settle for the device's default rate when the
    /// requested one is gone. The converter is rebuilt for whatever it gets.
    pub allow_rate_fallback: bool,
    /// Zero every converted block between the converter and the queue.
    ///
    /// A dry run must never be audible, and muting *after* conversion means the
    /// converter, the position bookkeeping and the device path all do their
    /// real work at their real pace; only the samples the device receives are
    /// silent. The clamp count in [`SubmitReport`] still describes the
    /// unmuted conversion.
    pub mute: bool,
    /// Listener volume applied after conversion, immediately before the queue, on the UNITY_VOLUME
    /// scale. Unity is an exact identity; larger values clamp to unity. Decoder gain and conversion
    /// clamp counts remain unchanged.
    pub volume: u16,

    pub device_name: Option<std::sync::Arc<str>>,
    pub policy: RecoveryPolicy,
}

/// [`SessionConfig::volume`] for an unattenuated endpoint. 128 is the GS's own
/// 1.0, the same scale `overlay::ColourScale::Modulate128` is on.
pub const UNITY_VOLUME: u16 = 128;

impl SessionConfig {
    /// The attenuation actually applied, or `None` for the identity path.
    #[must_use]
    pub fn listener_gain(&self) -> Option<u16> {
        (self.volume < UNITY_VOLUME).then_some(self.volume)
    }
}

/// Where a recovered session resumes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resume {
    /// An explicit audio checkpoint position.
    At(u64),
    /// The first block boundary at or after the position the wall clock reached
    /// during the outage. See [`DeviceSession::realtime_resume_position`].
    RealTime,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            timeline_rate: 48_000,
            requested_device_rate: None,
            queue_frames: DEFAULT_QUEUE_FRAMES,
            block_frames: DEFAULT_BLOCK_FRAMES,
            timestamp_capacity: 0,
            allow_rate_fallback: true,
            mute: false,
            volume: UNITY_VOLUME,
            device_name: None,
            policy: RecoveryPolicy::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionError {
    /// The block was rendered for a generation this session has left behind.
    StaleGeneration { submitted: u64, current: u64 },
    /// The block is larger than [`SessionConfig::block_frames`].
    BlockTooLarge { frames: usize, limit: usize },
    /// Every reopen attempt failed; there is no device to submit to.
    NoDevice,
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::StaleGeneration { submitted, current } => write!(
                f,
                "audio block belongs to session generation {submitted}, not {current}"
            ),
            Self::BlockTooLarge { frames, limit } => {
                write!(
                    f,
                    "audio block of {frames} frames exceeds the {limit} limit"
                )
            }
            Self::NoDevice => f.write_str("audio session holds no device"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<SessionError> for io::Error {
    fn from(error: SessionError) -> Self {
        io::Error::other(error.to_string())
    }
}

/// What one [`DeviceSession::submit`] did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SubmitReport {
    /// Timeline frames taken. Zero means the queue is full and the caller
    /// retains the block — the converter did not advance either.
    pub timeline_frames: usize,
    pub device_frames: usize,
    /// Samples the converter's clamp had to move.
    pub clipped: usize,
}

impl SubmitReport {
    pub fn accepted(self) -> bool {
        self.timeline_frames != 0
    }
}

// Allow several large Bluetooth callbacks to pass before abandoning a stream.
const STALL_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Default)]
struct OutputWatch {
    started: bool,
    waiting: Option<(u64, Instant)>,
}

impl OutputWatch {
    fn stalled(&mut self, now: Instant, consumed: u64, submitted: u64) -> bool {
        if !self.started || consumed >= submitted {
            self.waiting = None;
            return false;
        }
        if let Some((previous, since)) = self.waiting
            && previous == consumed
        {
            return now.duration_since(since) >= STALL_TIMEOUT;
        }
        self.waiting = Some((consumed, now));
        false
    }
}

/// The device and the queue that dies with it.
struct Live {
    watch: OutputWatch,
    device: OutputDevice,
    producer: Producer,
    control: Control,
    generation: Generation,
}

/// One logical audio session over however many devices it takes.
pub struct DeviceSession {
    config: SessionConfig,
    listener: crate::device::ListenerControl,
    live: Option<Live>,
    converter: RateConverter,
    ratio: RateRatio,
    device_rate: u32,
    /// The session generation. Starts at 1; one recovery, one increment.
    generation: u64,
    /// Timeline sample this generation was primed at.
    origin: u64,
    /// Next timeline sample the caller should submit.
    cursor: u64,
    /// Device frames handed to the current device's queue.
    device_frames_submitted: u64,
    scratch: Vec<StereoFrame>,
    totals: SessionTotals,
    gaps: Vec<DeviceGap>,
    reports: Vec<Diagnostic>,
    state: SessionState,
}

impl DeviceSession {
    /// Open the first device and build the converter for its rate.
    pub fn open(config: SessionConfig) -> io::Result<Self> {
        Self::open_with_listener(config, crate::device::ListenerControl::default())
    }

    pub fn open_with_listener(
        config: SessionConfig,
        listener: crate::device::ListenerControl,
    ) -> io::Result<Self> {
        let (live, device_rate) = open_live(&config, config.requested_device_rate, &listener)?;
        let converter = RateConverter::try_new(config.timeline_rate, device_rate)?;
        let ratio = converter.ratio();
        let scratch_frames = usize::try_from(
            ratio
                .target_frames(config.block_frames as u64 + 1)
                .map_err(RateError::from)?,
        )
        .map_err(|_| io::Error::other("audio block converts to an unrepresentable frame count"))?;
        Ok(Self {
            config,
            listener,
            live: Some(live),
            converter,
            ratio,
            device_rate,
            generation: 1,
            origin: 0,
            cursor: 0,
            device_frames_submitted: 0,
            scratch: vec![[0i16; 2]; scratch_frames + 1],
            totals: SessionTotals::default(),
            gaps: Vec::new(),
            reports: Vec::new(),
            state: SessionState::Running,
        })
    }

    pub fn device_rate(&self) -> u32 {
        self.device_rate
    }

    pub fn listener_control(&self) -> crate::device::ListenerControl {
        self.listener.clone()
    }
    pub fn device_name(&self) -> Option<&str> {
        self.live
            .as_ref()
            .map(|live| live.device.metadata.name.as_str())
    }
    /// How the open device's channels are used; stereo when none is open.
    pub fn device_layout(&self) -> &'static str {
        crate::device::layout_name(
            self.live
                .as_ref()
                .map_or(2, |live| live.device.metadata.channels),
        )
    }
    pub fn sample_format(&self) -> Option<cpal::SampleFormat> {
        self.live
            .as_ref()
            .map(|live| live.device.metadata.sample_format)
    }
    pub fn session_generation(&self) -> u64 {
        self.generation
    }
    pub fn state(&self) -> SessionState {
        self.state
    }
    pub fn ratio(&self) -> RateRatio {
        self.ratio
    }
    pub fn converter(&self) -> &RateConverter {
        &self.converter
    }
    /// Next timeline sample to submit.
    pub fn cursor(&self) -> u64 {
        self.cursor
    }
    /// Timeline sample this generation was primed at.
    pub fn origin(&self) -> u64 {
        self.origin
    }
    pub fn gaps(&self) -> &[DeviceGap] {
        &self.gaps
    }
    pub fn take_reports(&mut self) -> Vec<Diagnostic> {
        core::mem::take(&mut self.reports)
    }
    pub fn stats(&self) -> Option<Arc<DeviceStats>> {
        self.live
            .as_ref()
            .map(|live| Arc::clone(&live.device.stats))
    }
    /// Counters for every device this session has used, current one included.
    pub fn totals(&self) -> SessionTotals {
        let mut totals = self.totals;
        if let Some(live) = self.live.as_ref() {
            totals.absorb(&live.device.stats);
        }
        totals
    }

    /// Set the logical position without touching the device. Only valid before
    /// anything has been submitted for this generation.
    pub fn seek(&mut self, timeline_sample: u64) {
        self.origin = timeline_sample;
        self.cursor = timeline_sample;
        self.converter.reset();
        self.device_frames_submitted = 0;
    }

    /// The timeline sample the device has consumed through, from the frames it
    /// actually took and the converter's own constant group delay.
    pub fn consumed_timeline_sample(&self) -> u64 {
        let Some(live) = self.live.as_ref() else {
            return self.origin;
        };
        let consumed = live.device.stats.generation_rendered(live.generation);
        self.timeline_position(consumed)
    }

    pub(crate) fn callback_anchor(&self) -> (u64, u64) {
        let Some(live) = self.live.as_ref() else {
            return (self.origin, 0);
        };
        let (start, delay) = live.device.stats.callback_anchor(live.generation);
        (self.timeline_position(start), delay)
    }

    fn timeline_position(&self, consumed: u64) -> u64 {
        let source = self.ratio.source_at(consumed).unwrap_or(0);
        self.origin + source.saturating_sub(self.converter.group_delay_frames())
    }

    /// Convert one timeline block and enqueue it.
    ///
    /// `generation` is the session generation the caller rendered the block
    /// for. A block from an earlier generation is refused, not played late.
    /// A full queue returns an empty report and leaves both the block and the
    /// converter's position with the caller.
    pub fn submit(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<SubmitReport> {
        if generation != self.generation {
            return Err(SessionError::StaleGeneration {
                submitted: generation,
                current: self.generation,
            }
            .into());
        }
        if block.len() > self.config.block_frames {
            return Err(SessionError::BlockTooLarge {
                frames: block.len(),
                limit: self.config.block_frames,
            }
            .into());
        }
        let live = self.live.as_mut().ok_or(SessionError::NoDevice)?;
        let needed = usize::try_from(self.converter.output_frames_for(block.len())?)
            .map_err(|_| io::Error::other("converted block is unrepresentable"))?;
        let available = live.producer.available();
        if needed > available {
            if self.device_frames_submitted == 0 {
                eprintln!(
                    "audio prime refused: session={} transport={} rate={} input={} needed={needed} available={available} capacity={}",
                    self.generation,
                    live.generation.value(),
                    self.device_rate,
                    block.len(),
                    self.config.queue_frames,
                );
            }
            // Backpressure. Nothing converted, nothing enqueued, no position
            // moved: the caller keeps its PCM exactly as the transport intends.
            return Ok(SubmitReport::default());
        }
        let report = self.converter.convert(block, &mut self.scratch[..needed]);
        debug_assert_eq!(report.input_frames, block.len());
        debug_assert_eq!(report.output_frames, needed);
        if self.config.mute {
            self.scratch[..report.output_frames].fill([0; 2]);
        } else if let Some(gain) = self.config.listener_gain() {
            // Attenuation only, in integers: the product of an `i16` and a
            // value below 128 divided by 128 can never leave `i16`, and the
            // division truncates toward zero, so the attenuation is symmetric.
            // Unity never reaches here, so an unattenuated run is untouched.
            let gain = i32::from(gain);
            for frame in &mut self.scratch[..report.output_frames] {
                for sample in frame.iter_mut() {
                    *sample = ((i32::from(*sample) * gain) / i32::from(UNITY_VOLUME)) as i16;
                }
            }
        }
        live.producer
            .try_push(live.generation, &self.scratch[..report.output_frames])
            .map_err(transport_error)?;
        self.cursor += report.input_frames as u64;
        self.device_frames_submitted += report.output_frames as u64;
        Ok(SubmitReport {
            timeline_frames: report.input_frames,
            device_frames: report.output_frames,
            clipped: report.clipped,
        })
    }

    pub fn start(&mut self) -> io::Result<()> {
        let live = self.live.as_mut().ok_or(SessionError::NoDevice)?;
        live.device.start()?;
        live.watch.started = true;
        Ok(())
    }

    pub fn pause(&mut self) -> io::Result<()> {
        let live = self.live.as_mut().ok_or(SessionError::NoDevice)?;
        live.watch = OutputWatch::default();
        live.device.pause()
    }

    /// Publish the ordered end marker for this generation.
    pub fn finish(&mut self) -> Result<(), transport::Error> {
        let Some(live) = self.live.as_mut() else {
            return Err(transport::Error::StaleGeneration);
        };
        live.producer.finish(live.generation)
    }

    /// Wait for the current generation's predicted queue drain. This does not measure physical
    /// speaker output.
    pub fn wait_for_drain(&self, timeout: Duration) -> io::Result<()> {
        let live = self.live.as_ref().ok_or(SessionError::NoDevice)?;
        live.device.wait_for_drain(live.generation, timeout)
    }

    /// iOS auto-routes new outputs. CPAL reports a disconnected output as
    /// DeviceChanged, but a new route can also go silent without an error.
    pub fn poll(&mut self) -> Option<LossCause> {
        let live = self.live.as_mut()?;
        let stats = &live.device.stats;
        if let Some(loss) = stats.loss()
            && (loss.needs_reopen() || (cfg!(target_os = "ios") && loss == DeviceLoss::Rerouted))
        {
            return Some(LossCause::Reported(loss));
        }
        if cfg!(target_os = "ios") {
            let consumed = stats.generation_rendered(live.generation);
            if live
                .watch
                .stalled(Instant::now(), consumed, self.device_frames_submitted)
            {
                eprintln!(
                    "audio stream stalled: callbacks={} consumed={consumed} queued={} rate={}",
                    stats.callbacks.load(Ordering::Relaxed),
                    self.device_frames_submitted.saturating_sub(consumed),
                    self.device_rate,
                );
                return Some(LossCause::Stalled);
            }
        }
        None
    }

    /// Where a real-time session should resume after an outage of
    /// `outage_micros`: the first block boundary at or after the position the
    /// wall clock reached while nothing was playing.
    ///
    /// The engine keeps ticking through an outage, so resuming where playback
    /// stopped would leave audio permanently behind picture. Skipping forward
    /// is the deliberate choice, and the skipped span is what [`DeviceGap`]
    /// reports.
    pub fn realtime_resume_position(&self, lost_from: u64, outage_micros: u64) -> u64 {
        resume_position(
            lost_from,
            outage_micros,
            self.config.timeline_rate,
            self.config.block_frames,
        )
    }

    /// The current queue's own generation, for a caller watching completion.
    pub fn transport_generation(&self) -> Option<u64> {
        self.live.as_ref().map(|live| live.generation.value())
    }

    /// Device frames handed to the current device's queue.
    pub fn device_frames_submitted(&self) -> u64 {
        self.device_frames_submitted
    }

    /// Renumber the timeline so the next submitted sample is `cursor`, keeping
    /// everything queued and playing. Refused when the consumed position would
    /// fall below zero, which only a re-prime can express.
    pub fn rebase(&mut self, cursor: u64) -> io::Result<()> {
        let origin = (i128::from(self.origin) + i128::from(cursor) - i128::from(self.cursor))
            .try_into()
            .map_err(|_| io::Error::other("timeline rebase would precede sample zero"))?;
        self.origin = origin;
        self.cursor = cursor;
        Ok(())
    }

    /// Re-prime at `timeline_sample` on the open device.
    ///
    /// A seek or an output-owner switch is not a device loss. Invalidating the
    /// queue's generation discards what it still holds while the stream stays
    /// open, so audio the endpoint already took still plays and no reopen
    /// outage is added. The stream is left paused, as a reopened one is, for
    /// the caller to prime and start. Without a device this is [`Self::recover`].
    pub fn reprime_in_place(&mut self, timeline_sample: u64) -> io::Result<DeviceGap> {
        if self.live.is_none() {
            return self.recover(LossCause::Simulated, Resume::At(timeline_sample));
        }
        let started = Instant::now();
        let generation_before = self.generation;
        let live = self.live.as_mut().expect("checked above");
        live.device.pause()?;
        live.watch = OutputWatch::default();
        // A paused callback cannot retire stale PCM. Reclaim it before we
        // require the first new block to fit, even on consecutive restores.
        let waiting = Instant::now();
        let next = loop {
            if let Some(next) = live
                .producer
                .try_reprime(&mut live.control)
                .map_err(transport_error)?
            {
                break next;
            }
            if waiting.elapsed() >= Duration::from_millis(100) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "audio callback still active during paused re-prime",
                ));
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        let consumed = live.device.stats.generation_rendered(live.generation);
        let device_frames_discarded = self.device_frames_submitted.saturating_sub(consumed);
        live.device
            .stats
            .discarded_frames
            .fetch_add(device_frames_discarded, Ordering::Relaxed);
        live.generation = next;
        let consumed_timeline = self.timeline_position(consumed);
        self.converter.reset();
        self.generation += 1;
        self.origin = timeline_sample;
        self.cursor = timeline_sample;
        self.device_frames_submitted = 0;
        Ok(DeviceGap {
            cause: LossCause::Simulated,
            generation_before,
            generation_after: self.generation,
            timeline_sample_lost_from: consumed_timeline,
            timeline_sample_resumed_at: timeline_sample,
            timeline_frames_missed: timeline_sample.saturating_sub(consumed_timeline),
            device_frames_discarded,
            rate_before: self.device_rate,
            rate_after: self.device_rate,
            reopen_attempts: 0,
            outage_micros: u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
        })
    }

    /// Close this device and open another, re-priming at the resume position.
    ///
    /// The caller must render the timeline from [`DeviceGap::timeline_sample_resumed_at`]
    /// afterwards — that position is the session's audio checkpoint position,
    /// and this module deliberately does not own a timeline to seek.
    pub fn recover(&mut self, cause: LossCause, resume: Resume) -> io::Result<DeviceGap> {
        let started = Instant::now();
        let before = self.retire_live();
        let mut attempts = 0u32;
        let mut opened = None;
        let mut last_error: Option<io::Error> = None;
        while attempts < self.config.policy.max_attempts.max(1) {
            attempts += 1;
            match open_with_fallback(&self.config, &self.listener) {
                Ok(live) => {
                    opened = Some(live);
                    break;
                }
                Err(error) => last_error = Some(error),
            }
            std::thread::sleep(self.config.policy.retry_delay);
        }
        let Some(opened) = opened else {
            self.state = SessionState::Failed;
            return Err(last_error
                .unwrap_or_else(|| io::Error::other("audio device could not be reopened")));
        };
        self.install(cause, resume, started, attempts, before, opened)
    }

    /// Move the session to another output device (`None` is the system
    /// default), re-priming at the resume position as [`Self::recover`] does.
    /// The new device is opened first and the old one closes only after that
    /// succeeded: a device that cannot be opened returns the error and leaves
    /// the session playing where it was.
    pub fn switch_device(
        &mut self,
        device_name: Option<Arc<str>>,
        resume: Resume,
    ) -> io::Result<DeviceGap> {
        let started = Instant::now();
        let mut config = self.config.clone();
        config.device_name = device_name;
        let opened = open_with_fallback(&config, &self.listener)?;
        self.config = config;
        let before = self.retire_live();
        self.install(LossCause::DeviceChanged, resume, started, 1, before, opened)
    }

    /// Stop and drop the current device, keeping what it played in the totals.
    fn retire_live(&mut self) -> Retired {
        let retired = Retired {
            generation: self.generation,
            rate: self.device_rate,
            consumed_timeline: self.consumed_timeline_sample(),
            device_frames_discarded: 0,
        };
        let Some(mut live) = self.live.take() else {
            return retired;
        };
        let consumed = live.device.stats.generation_rendered(live.generation);
        self.totals.absorb(&live.device.stats);
        // Stop the callback consumer cleanly, then invalidate so nothing
        // that is still queued can be taken as this session's audio, then
        // drop the stream — which drops the queue's consumer with it.
        let _ = live.device.pause();
        let _ = live.control.invalidate();
        drop(live);
        Retired {
            device_frames_discarded: self.device_frames_submitted.saturating_sub(consumed),
            ..retired
        }
    }

    /// Run a freshly opened device as the session's next generation, primed
    /// at the resume position, and record the gap.
    fn install(
        &mut self,
        cause: LossCause,
        resume: Resume,
        started: Instant,
        attempts: u32,
        before: Retired,
        (live, device_rate): (Live, u32),
    ) -> io::Result<DeviceGap> {
        if device_rate != self.device_rate {
            // A new rate is a new filter bank. Building it here, during
            // recovery, keeps allocation off the steady-state path.
            self.converter = RateConverter::try_new(self.config.timeline_rate, device_rate)?;
            self.ratio = self.converter.ratio();
            self.device_rate = device_rate;
            let scratch_frames = usize::try_from(
                self.ratio
                    .target_frames(self.config.block_frames as u64 + 1)
                    .map_err(RateError::from)?,
            )
            .map_err(|_| io::Error::other("audio block converts to an unrepresentable count"))?;
            self.scratch = vec![[0i16; 2]; scratch_frames + 1];
        } else {
            self.converter.reset();
        }
        self.live = Some(live);
        self.state = SessionState::Running;
        self.generation += 1;
        let outage_micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        let resume_timeline_sample = match resume {
            Resume::At(sample) => sample,
            Resume::RealTime => {
                self.realtime_resume_position(before.consumed_timeline, outage_micros)
            }
        };
        self.origin = resume_timeline_sample;
        self.cursor = resume_timeline_sample;
        self.device_frames_submitted = 0;
        let gap = DeviceGap {
            cause,
            generation_before: before.generation,
            generation_after: self.generation,
            timeline_sample_lost_from: before.consumed_timeline,
            timeline_sample_resumed_at: resume_timeline_sample,
            timeline_frames_missed: resume_timeline_sample.saturating_sub(before.consumed_timeline),
            device_frames_discarded: before.device_frames_discarded,
            rate_before: before.rate,
            rate_after: self.device_rate,
            reopen_attempts: attempts,
            outage_micros,
        };
        self.gaps.push(gap);
        self.reports.push(gap.diagnostic());
        Ok(gap)
    }
}

fn transport_error(error: transport::Error) -> io::Error {
    io::Error::other(format!("audio transport: {error:?}"))
}

/// The first block boundary at or after the position an outage reached.
///
/// Pure, so the resume rule can be checked without a device.
pub fn resume_position(
    lost_from: u64,
    outage_micros: u64,
    timeline_rate: u32,
    block_frames: usize,
) -> u64 {
    let elapsed = u128::from(outage_micros) * u128::from(timeline_rate) / 1_000_000;
    let target = u128::from(lost_from) + elapsed;
    let block = block_frames.max(1) as u128;
    let aligned = target.div_ceil(block) * block;
    u64::try_from(aligned).unwrap_or(u64::MAX)
}

/// What the outgoing device left behind, for the gap report.
struct Retired {
    generation: u64,
    rate: u32,
    consumed_timeline: u64,
    device_frames_discarded: u64,
}

/// Open at the requested rate, then at the device's own rate when allowed.
fn open_with_fallback(
    config: &SessionConfig,
    listener: &crate::device::ListenerControl,
) -> io::Result<(Live, u32)> {
    match open_live(config, config.requested_device_rate, listener) {
        Ok(opened) => Ok(opened),
        Err(error) => {
            if config.allow_rate_fallback && config.requested_device_rate.is_some() {
                open_live(config, None, listener)
            } else {
                Err(error)
            }
        }
    }
}

fn open_live(
    config: &SessionConfig,
    rate: Option<u32>,
    listener: &crate::device::ListenerControl,
) -> io::Result<(Live, u32)> {
    let (producer, consumer, control) =
        transport::channel(config.queue_frames).map_err(transport_error)?;
    let generation = control.generation();
    let device = open_device(config, rate, consumer, listener.clone())?;
    let device_rate = device.metadata.sample_rate;
    Ok((
        Live {
            watch: OutputWatch::default(),
            device,
            producer,
            control,
            generation,
        },
        device_rate,
    ))
}

fn open_device(
    config: &SessionConfig,
    rate: Option<u32>,
    consumer: Consumer,
    listener: crate::device::ListenerControl,
) -> io::Result<OutputDevice> {
    OutputDevice::open_converted_with_listener(
        &DeviceRequest {
            requested_rate: rate,
            timestamp_capacity: config.timestamp_capacity,
            device_name: config.device_name.clone(),
        },
        consumer,
        listener,
    )
}

#[cfg(test)]
#[path = "../tests/unit/recovery/tests.rs"]
mod tests;
