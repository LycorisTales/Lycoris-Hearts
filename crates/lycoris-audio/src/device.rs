use crate::transport::{Consumer, Generation, GenerationObserver, StereoFrame};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Debug)]
pub struct DeviceMetadata {
    pub name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: cpal::SampleFormat,
}

/// Listener processing applied to PCM after it leaves the queue. It changes
/// neither source playback, drain deadlines nor the endpoint clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListenerSettings {
    pub enabled: bool,
    pub mute: bool,
    pub volume: u16,
    /// Original IOP mode: Stereo=0, Mono=1, Headphones=3. Headphones changes
    /// the SE synthesis pan law; streamed music/movie PCM remains stereo.
    pub speaker_mode: u8,
}

impl Default for ListenerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            mute: false,
            volume: crate::recovery::UNITY_VOLUME,
            speaker_mode: 0,
        }
    }
}

impl ListenerSettings {
    pub fn process(self, frame: StereoFrame) -> StereoFrame {
        if !self.enabled || self.mute {
            return [0; 2];
        }
        let mut values = [i32::from(frame[0]), i32::from(frame[1])];
        if self.speaker_mode == 1 {
            let mean = (values[0] + values[1]) / 2;
            values = [mean; 2];
        }
        let volume = i32::from(self.volume.min(crate::recovery::UNITY_VOLUME));
        if volume != i32::from(crate::recovery::UNITY_VOLUME) {
            for value in &mut values {
                *value = *value * volume / i32::from(crate::recovery::UNITY_VOLUME);
            }
        }
        [values[0] as i16, values[1] as i16]
    }
}

/// Listener gains for the three buses the event mix is summed from, on
/// [`crate::recovery::UNITY_VOLUME`]'s scale. The timeline applies them while
/// it sums the buses, ahead of the master volume; unity everywhere leaves the
/// mix untouched. They change what the listener hears, never source state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MixGains {
    pub music: u16,
    pub effects: u16,
    pub voices: u16,
}

impl Default for MixGains {
    fn default() -> Self {
        Self {
            music: crate::recovery::UNITY_VOLUME,
            effects: crate::recovery::UNITY_VOLUME,
            voices: crate::recovery::UNITY_VOLUME,
        }
    }
}

impl MixGains {
    #[must_use]
    pub fn is_unity(self) -> bool {
        self == Self::default()
    }

    fn encode(self) -> u64 {
        let unity = crate::recovery::UNITY_VOLUME;
        u64::from(self.music.min(unity))
            | (u64::from(self.effects.min(unity)) << 16)
            | (u64::from(self.voices.min(unity)) << 32)
    }

    fn decode(value: u64) -> Self {
        Self {
            music: (value & 0xffff) as u16,
            effects: ((value >> 16) & 0xffff) as u16,
            voices: ((value >> 32) & 0xffff) as u16,
        }
    }
}

/// One atomic setting snapshot per output callback; no lock or allocation is
/// needed to preview mute/volume against samples that are already queued.
#[derive(Clone, Debug)]
pub struct ListenerControl {
    settings: Arc<AtomicU64>,
    /// [`MixGains`], read by the timeline once per rendered block.
    mix: Arc<AtomicU64>,
    /// Endpoint-local stage. Event PCM already used the IOP SE/BGM mode;
    /// raw movie PCM needs Csd's streamed Mono fold at the endpoint.
    streamed_pcm: Arc<AtomicBool>,
}

impl Default for ListenerControl {
    fn default() -> Self {
        Self {
            settings: Arc::new(AtomicU64::new(Self::encode(ListenerSettings::default()))),
            mix: Arc::new(AtomicU64::new(MixGains::default().encode())),
            streamed_pcm: Arc::new(AtomicBool::new(true)),
        }
    }
}

impl ListenerControl {
    fn encode(settings: ListenerSettings) -> u64 {
        u64::from(settings.volume.min(crate::recovery::UNITY_VOLUME))
            | (u64::from(settings.enabled) << 16)
            | (u64::from(settings.mute) << 17)
            | (u64::from(settings.speaker_mode & 3) << 18)
    }

    pub fn settings(&self) -> ListenerSettings {
        let value = self.settings.load(Ordering::Acquire);
        ListenerSettings {
            volume: (value & 0xffff) as u16,
            enabled: value & (1 << 16) != 0,
            mute: value & (1 << 17) != 0,
            speaker_mode: ((value >> 18) & 3) as u8,
        }
    }

    pub fn set(&self, settings: ListenerSettings) {
        self.settings
            .store(Self::encode(settings), Ordering::Release);
    }

    pub fn mix(&self) -> MixGains {
        MixGains::decode(self.mix.load(Ordering::Acquire))
    }

    pub fn set_mix(&self, gains: MixGains) {
        self.mix.store(gains.encode(), Ordering::Release);
    }

    /// Share listener preferences while keeping each queue's own PCM kind
    /// (a paused movie and a menu SE lane can coexist).
    pub fn fork_pcm_stage(&self, streamed_pcm: bool) -> Self {
        Self {
            settings: Arc::clone(&self.settings),
            mix: Arc::clone(&self.mix),
            streamed_pcm: Arc::new(AtomicBool::new(streamed_pcm)),
        }
    }

    pub fn set_streamed_pcm(&self, streamed_pcm: bool) {
        self.streamed_pcm.store(streamed_pcm, Ordering::Release);
    }

    pub fn callback_settings(&self) -> ListenerSettings {
        let mut settings = self.settings();
        if !self.streamed_pcm.load(Ordering::Acquire) && settings.speaker_mode == 1 {
            settings.speaker_mode = 0;
        }
        settings
    }
}

/// Independently sampled counters; concurrent reads are not a coherent snapshot.
#[derive(Default)]
pub struct DeviceStats {
    pub listener: ListenerControl,
    pub callbacks: AtomicU64,
    pub rendered_frames: AtomicU64,
    pub missing_frames: AtomicU64,
    pub discarded_frames: AtomicU64,
    pub errors: AtomicU64,
    /// Latest render chunk's completion state (0 or 1), not physical drain.
    pub completed: AtomicU64,
    /// Generation whose EOF was observed by the latest render chunk; zero otherwise.
    pub completion_generation: AtomicU64,
    /// Last generation whose predicted drain was confirmed by wait_for_drain.
    pub drained_generation: AtomicU64,
    pub completion_silence_frames: AtomicU64,
    /// Frames rendered for one transport generation: its low 16 bits in the
    /// top 16, the count in the low 48. Written by the callback alone.
    generation_frames: AtomicU64,
    callback_sequence: AtomicU64,
    callback_start: AtomicU64,
    pub timestamp_observations: AtomicU64,
    pub playback_delay_micros: AtomicU64,
    pub invalid_timestamps: AtomicU64,

    pub output_frames: AtomicU64,
    /// Render chunks filled with silence while playback was running. Device underruns remain
    /// separate from timeline starvation and late events.
    pub underrun_chunks: AtomicU64,
    /// Latest [`DeviceLoss`] class the error callback saw, as `u64`. Zero until
    /// an error arrives. Read with [`DeviceStats::loss`].
    pub error_class: AtomicU64,
    timestamps: TimestampLog,
    drain_fence: DrainFence,
}

const GENERATION_FRAMES_MASK: u64 = (1 << 48) - 1;

impl DeviceStats {
    // A single callback writer publishes the first frame and its delay
    // together. The rendered counter continues to track the end for capacity
    // and drain accounting, including callbacks split across scratch chunks.
    fn publish_callback(&self, before: u64, delay: u64) {
        self.callback_sequence.fetch_add(1, Ordering::SeqCst);
        self.callback_start.store(before, Ordering::SeqCst);
        self.playback_delay_micros.store(delay, Ordering::SeqCst);
        self.callback_sequence.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn callback_anchor(&self, generation: Generation) -> (u64, u64) {
        loop {
            let seq = self.callback_sequence.load(Ordering::SeqCst);
            let before = self.callback_start.load(Ordering::SeqCst);
            let delay = self.playback_delay_micros.load(Ordering::SeqCst);
            if seq & 1 == 0 && seq == self.callback_sequence.load(Ordering::SeqCst) {
                return if before >> 48 == generation.value() & 0xFFFF {
                    (before & GENERATION_FRAMES_MASK, delay)
                } else {
                    (0, 0)
                };
            }
            std::hint::spin_loop();
        }
    }

    /// Stats with room for `capacity` per-callback timestamp observations. The
    /// log is allocated here, off the callback, and never grows.
    pub fn with_timestamp_capacity(capacity: usize) -> Self {
        Self {
            timestamps: TimestampLog::with_capacity(capacity),
            ..Self::default()
        }
    }

    /// The recorded observations, oldest first.
    pub fn timestamp_samples(&self) -> Vec<TimestampSample> {
        self.timestamps.snapshot()
    }

    /// Frames the callback has rendered for `generation`; zero before its
    /// first render. A queue invalidated in place keeps one device, so the
    /// session counts its position from these, not from every generation.
    pub fn generation_rendered(&self, generation: Generation) -> u64 {
        let packed = self.generation_frames.load(Ordering::Acquire);
        if packed >> 48 == generation.value() & 0xFFFF {
            packed & GENERATION_FRAMES_MASK
        } else {
            0
        }
    }

    /// What the error callback last reported, if anything.
    pub fn loss(&self) -> Option<DeviceLoss> {
        DeviceLoss::from_code(self.error_class.load(Ordering::Acquire))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceLoss {
    /// The endpoint is gone or the stream is invalid: reopen the default device.
    Lost,
    /// Busy or out of resources: the same device may work after a short delay.
    Retry,
    /// A glitch on a still-valid stream (an xrun, a refused real-time
    /// promotion). Counted, never recovered from — recovering would add the
    /// very gap the glitch did not have.
    Glitch,
    /// The backend rerouted a default-device stream itself; the stream lives.
    Rerouted,
    /// Unusable and not worth reopening.
    Fatal,
}

impl DeviceLoss {
    /// Whether the session must close this stream and open a new one.
    pub fn needs_reopen(self) -> bool {
        matches!(self, Self::Lost | Self::Retry)
    }

    pub fn code(self) -> u64 {
        match self {
            Self::Lost => 1,
            Self::Retry => 2,
            Self::Glitch => 3,
            Self::Rerouted => 4,
            Self::Fatal => 5,
        }
    }

    fn from_code(code: u64) -> Option<Self> {
        match code {
            1 => Some(Self::Lost),
            2 => Some(Self::Retry),
            3 => Some(Self::Glitch),
            4 => Some(Self::Rerouted),
            5 => Some(Self::Fatal),
            _ => None,
        }
    }
}

pub fn classify(error: &cpal::Error) -> DeviceLoss {
    match error.kind() {
        cpal::ErrorKind::DeviceNotAvailable
        | cpal::ErrorKind::StreamInvalidated
        | cpal::ErrorKind::HostUnavailable => DeviceLoss::Lost,
        cpal::ErrorKind::DeviceBusy | cpal::ErrorKind::ResourceExhausted => DeviceLoss::Retry,
        cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied => DeviceLoss::Glitch,
        cpal::ErrorKind::DeviceChanged => DeviceLoss::Rerouted,
        _ => DeviceLoss::Fatal,
    }
}

/// One callback's timestamps beside the frame count the stream had already
/// taken. Written by the callback, read off it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TimestampSample {
    /// `OutputStreamTimestamp::callback`, in stream-clock nanoseconds.
    pub callback_nanos: u64,

    pub playback_nanos: u64,
    /// Device frames written into the stream before this callback filled it.
    pub frames_before: u64,
}

/// A fixed-capacity, append-only log of [`TimestampSample`]s.
///
/// Allocated when the device opens. The callback stores three relaxed atomics
/// and publishes with one release increment: no allocation, no lock, no log.
/// When it is full it stops recording rather than wrapping, so the analysis
/// always sees a contiguous run from the start of the stream.
#[derive(Default)]
struct TimestampLog {
    callback_nanos: Box<[AtomicU64]>,
    playback_nanos: Box<[AtomicU64]>,
    frames_before: Box<[AtomicU64]>,
    len: AtomicUsize,
}

impl TimestampLog {
    fn with_capacity(capacity: usize) -> Self {
        let build = || (0..capacity).map(|_| AtomicU64::new(0)).collect();
        Self {
            callback_nanos: build(),
            playback_nanos: build(),
            frames_before: build(),
            len: AtomicUsize::new(0),
        }
    }

    fn record(&self, sample: TimestampSample) {
        let index = self.len.load(Ordering::Relaxed);
        if index >= self.callback_nanos.len() {
            return;
        }
        self.callback_nanos[index].store(sample.callback_nanos, Ordering::Relaxed);
        self.playback_nanos[index].store(sample.playback_nanos, Ordering::Relaxed);
        self.frames_before[index].store(sample.frames_before, Ordering::Relaxed);
        self.len.store(index + 1, Ordering::Release);
    }

    fn snapshot(&self) -> Vec<TimestampSample> {
        let len = self.len.load(Ordering::Acquire);
        (0..len)
            .map(|index| TimestampSample {
                callback_nanos: self.callback_nanos[index].load(Ordering::Relaxed),
                playback_nanos: self.playback_nanos[index].load(Ordering::Relaxed),
                frames_before: self.frames_before[index].load(Ordering::Relaxed),
            })
            .collect()
    }
}

/// What a run of callback timestamps did and did not measure.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TimestampSummary {
    pub observations: usize,
    /// Samples whose playback instant is not after the callback instant.
    pub invalid: usize,

    pub callback_regressions: usize,
    pub playback_regressions: usize,
    pub delay_min_micros: u64,
    pub delay_median_micros: u64,
    pub delay_max_micros: u64,
    /// Wall span of the observations, on the stream clock.
    pub span_micros: u64,
    /// Frames the stream took per second of callback-clock time. If the
    /// callback instant tracks the device's own position, this equals the
    /// configured rate to within the run's jitter.
    pub implied_rate_hz: f64,
    /// [`Self::implied_rate_hz`] against the configured rate, in ppm.
    pub rate_deviation_ppm: f64,
    /// The same, over the second half of the run only. The first callbacks
    /// fill the endpoint buffer, which makes the whole-run figure read fast;
    /// this one is the steady state, and it is the one that says whether the
    /// callback clock tracks the device or drifts against it.
    pub steady_rate_hz: f64,
    pub steady_deviation_ppm: f64,
    /// `frames_before - elapsed * rate`, in frames: how far the writes ran
    /// ahead of the callback clock. Its spread is the buffer's own breathing;
    /// a trend in it would be a clock that does not track the device.
    pub lead_min_frames: f64,
    pub lead_max_frames: f64,
}

/// Reduce a run of observations. Pure: no device, no clock, no I/O.
pub fn summarise_timestamps(samples: &[TimestampSample], rate: u32) -> TimestampSummary {
    let mut summary = TimestampSummary {
        observations: samples.len(),
        ..TimestampSummary::default()
    };
    let mut delays = Vec::with_capacity(samples.len());
    let mut previous: Option<TimestampSample> = None;
    for sample in samples {
        if sample.playback_nanos <= sample.callback_nanos {
            summary.invalid += 1;
        } else {
            delays.push((sample.playback_nanos - sample.callback_nanos) / 1_000);
        }
        if let Some(last) = previous {
            if sample.callback_nanos < last.callback_nanos {
                summary.callback_regressions += 1;
            }
            if sample.playback_nanos < last.playback_nanos {
                summary.playback_regressions += 1;
            }
        }
        previous = Some(*sample);
    }
    if !delays.is_empty() {
        delays.sort_unstable();
        summary.delay_min_micros = delays[0];
        summary.delay_median_micros = delays[delays.len() / 2];
        summary.delay_max_micros = delays[delays.len() - 1];
    }
    let (Some(first), Some(last)) = (samples.first(), samples.last()) else {
        return summary;
    };
    let span_nanos = last.callback_nanos.saturating_sub(first.callback_nanos);
    summary.span_micros = span_nanos / 1_000;
    if span_nanos == 0 || rate == 0 {
        return summary;
    }
    let seconds = span_nanos as f64 / 1e9;
    let frames = last.frames_before.saturating_sub(first.frames_before) as f64;
    summary.implied_rate_hz = frames / seconds;
    summary.rate_deviation_ppm =
        (summary.implied_rate_hz - f64::from(rate)) / f64::from(rate) * 1e6;
    if let Some(middle) = samples.get(samples.len() / 2) {
        let steady_nanos = last.callback_nanos.saturating_sub(middle.callback_nanos);
        if steady_nanos != 0 {
            let steady_frames = last.frames_before.saturating_sub(middle.frames_before) as f64;
            summary.steady_rate_hz = steady_frames / (steady_nanos as f64 / 1e9);
            summary.steady_deviation_ppm =
                (summary.steady_rate_hz - f64::from(rate)) / f64::from(rate) * 1e6;
        }
    }
    let mut lead_min = f64::MAX;
    let mut lead_max = f64::MIN;
    for sample in samples {
        let elapsed = sample.callback_nanos.saturating_sub(first.callback_nanos) as f64 / 1e9;
        let taken = sample.frames_before.saturating_sub(first.frames_before) as f64;
        let lead = taken - elapsed * f64::from(rate);
        lead_min = lead_min.min(lead);
        lead_max = lead_max.max(lead);
    }
    summary.lead_min_frames = lead_min;
    summary.lead_max_frames = lead_max;
    summary
}

/// A single callback writer publishes a coherent generation/timestamp pair.
/// SeqCst publication also bounds a reader to one attempt without spinning.
#[derive(Default)]
struct DrainFence {
    sequence: AtomicU64,
    generation: AtomicU64,
    nanos: AtomicU64,
    valid: AtomicBool,
}

impl DrainFence {
    fn publish(&self, generation: u64, nanos: Option<u64>) {
        self.sequence.fetch_add(1, Ordering::SeqCst);
        self.generation.store(generation, Ordering::SeqCst);
        self.nanos
            .store(nanos.unwrap_or_default(), Ordering::SeqCst);
        self.valid.store(nanos.is_some(), Ordering::SeqCst);
        self.sequence.fetch_add(1, Ordering::SeqCst);
    }

    fn read(&self, generation: u64) -> Option<Result<u64, ()>> {
        let before = self.sequence.load(Ordering::SeqCst);
        if before & 1 != 0 {
            return None;
        }
        let observed = self.generation.load(Ordering::SeqCst);
        let nanos = self.nanos.load(Ordering::SeqCst);
        let valid = self.valid.load(Ordering::SeqCst);
        if self.sequence.load(Ordering::SeqCst) != before || observed != generation {
            return None;
        }
        Some(if valid { Ok(nanos) } else { Err(()) })
    }
}

fn completion_deadline(playback_nanos: u128, frame_offset: usize, sample_rate: u32) -> Option<u64> {
    if sample_rate == 0 {
        return None;
    }
    let duration = (frame_offset as u128)
        .checked_mul(1_000_000_000)?
        .div_ceil(u128::from(sample_rate));
    u64::try_from(playback_nanos.checked_add(duration)?).ok()
}

#[derive(Default)]
struct CompletionRecorder {
    generation: u64,
}
impl CompletionRecorder {
    fn observe(&mut self, fence: &DrainFence, generation: Generation, deadline: Option<u64>) {
        if self.generation != generation.value() {
            fence.publish(generation.value(), deadline);
            self.generation = generation.value();
        }
    }
}

/// What [`OutputDevice::open_converted`] should ask the endpoint for.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DeviceRequest {
    /// Rate to open at. `None` takes the device's own default configuration.
    pub requested_rate: Option<u32>,
    /// Per-callback timestamp observations to retain, allocated at open. Zero
    /// records none.
    pub timestamp_capacity: usize,

    pub device_name: Option<Arc<str>>,
}

pub fn output_device_names() -> io::Result<Vec<String>> {
    let host = cpal::default_host();
    let mut names = Vec::new();
    for device in host.output_devices().map_err(device_error)? {
        let Ok(description) = device.description() else {
            // An endpoint whose description cannot be read cannot be selected
            // by name either; it is skipped rather than listed unnamed.
            continue;
        };
        names.push(description.name().to_owned());
    }
    Ok(names)
}

/// The host's default output endpoint's name, for a settings line that wants to
/// say what "system default" resolves to today.
#[must_use]
pub fn default_output_device_name() -> Option<String> {
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    let description = device.description().ok()?;
    Some(description.name().to_owned())
}

fn select_device(requested: Option<&str>) -> io::Result<(cpal::Device, String)> {
    let host = cpal::default_host();
    let Some(wanted) = requested.map(str::trim).filter(|name| !name.is_empty()) else {
        let device = host
            .default_output_device()
            .ok_or_else(|| io::Error::other("no default audio output device"))?;
        let name = device
            .description()
            .map_err(device_error)?
            .name()
            .to_owned();
        return Ok((device, name));
    };
    let folded = wanted.to_lowercase();
    let mut exact = None;
    let mut partial = Vec::new();
    for device in host.output_devices().map_err(device_error)? {
        let Ok(description) = device.description() else {
            continue;
        };
        let name = description.name().to_owned();
        let candidate = name.to_lowercase();
        if candidate == folded {
            exact = Some((device, name));
            break;
        }
        if candidate.contains(&folded) {
            partial.push((device, name));
        }
    }
    if let Some(found) = exact {
        return Ok(found);
    }
    match partial.len() {
        1 => partial
            .pop()
            .ok_or_else(|| io::Error::other("audio output device selection lost its single match")),
        0 => Err(io::Error::other(format!(
            "no audio output device matches {wanted:?}; available: {}",
            available_line()
        ))),
        _ => {
            let matched: Vec<&str> = partial.iter().map(|(_, name)| name.as_str()).collect();
            Err(io::Error::other(format!(
                "{wanted:?} matches {} audio output devices ({}); give the full name",
                matched.len(),
                matched.join(", ")
            )))
        }
    }
}

fn available_line() -> String {
    match output_device_names() {
        Ok(names) if !names.is_empty() => names.join(", "),
        Ok(_) => "no output endpoint is enumerable".to_owned(),
        Err(error) => format!("the endpoint list could not be read ({error})"),
    }
}

pub struct OutputDevice {
    stream: cpal::Stream,
    generation: GenerationObserver,
    pub metadata: DeviceMetadata,
    pub stats: Arc<DeviceStats>,
}

/// How a channel count is described to the player.
pub fn layout_name(channels: u16) -> &'static str {
    match channels {
        1 => "mono",
        2 => "stereo",
        _ => "stereo on the first two channels",
    }
}

/// A stereo layout is best, a wider one keeps both sides, and one channel
/// takes the mean of the two.
fn layout_rank(channels: u16) -> u8 {
    match channels {
        0 => 0,
        1 => 1,
        2 => 3,
        _ => 2,
    }
}

/// Pick a configuration at `requested`, preferring a stereo layout, then F32,
/// then I16, then U16. Every refusal names the device and the rate.
fn choose_config(
    device: &cpal::Device,
    name: &str,
    requested: Option<u32>,
) -> io::Result<cpal::SupportedStreamConfig> {
    let default = device.default_output_config().map_err(device_error)?;
    let Some(rate) = requested else {
        return Ok(default);
    };
    if default.sample_rate() == rate && default.channels() == 2 {
        return Ok(default);
    }
    let ranges = device.supported_output_configs().map_err(device_error)?;
    let mut best: Option<cpal::SupportedStreamConfig> = None;
    for range in ranges {
        let Some(config) = range.try_with_sample_rate(rate) else {
            continue;
        };
        let format = format_rank(config.sample_format());
        let layout = layout_rank(config.channels());
        if format == 0 || layout == 0 {
            continue;
        }
        if best.as_ref().is_none_or(|current| {
            (
                layout_rank(current.channels()),
                format_rank(current.sample_format()),
            ) < (layout, format)
        }) {
            best = Some(config);
        }
    }
    best.ok_or_else(|| {
        io::Error::other(format!(
            "device {name} refuses {rate} Hz output in a format this port writes"
        ))
    })
}

fn format_rank(format: cpal::SampleFormat) -> u8 {
    match format {
        cpal::SampleFormat::F32 => 3,
        cpal::SampleFormat::I16 => 2,
        cpal::SampleFormat::U16 => 1,
        _ => 0,
    }
}

fn open_stream(
    device: &cpal::Device,
    supported: &cpal::SupportedStreamConfig,
    metadata: DeviceMetadata,
    consumer: Consumer,
    stats: Arc<DeviceStats>,
) -> io::Result<OutputDevice> {
    let generation = consumer.generation_observer();
    let config = supported.config();
    let stream = match metadata.sample_format {
        cpal::SampleFormat::I16 => build::<i16>(device, config, consumer, &stats),
        cpal::SampleFormat::U16 => build::<u16>(device, config, consumer, &stats),
        cpal::SampleFormat::F32 => build::<f32>(device, config, consumer, &stats),
        _ => return Err(io::Error::other("unsupported prepared audio device format")),
    }?;
    Ok(OutputDevice {
        stream,
        generation,
        metadata,
        stats,
    })
}

impl OutputDevice {
    /// Inspect and use the default output configuration. A different rate or
    /// channel count requires preparation-side conversion before opening.
    pub fn open_default(prepared_sample_rate: u32, consumer: Consumer) -> io::Result<Self> {
        if prepared_sample_rate == 0 {
            return Err(io::Error::other("prepared sample rate must be nonzero"));
        }
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| io::Error::other("no default audio output device"))?;
        let supported = device.default_output_config().map_err(device_error)?;
        validate_config(
            supported.channels(),
            supported.sample_rate(),
            supported.sample_format(),
            prepared_sample_rate,
        )?;
        let metadata = DeviceMetadata {
            name: device
                .description()
                .map_err(device_error)?
                .name()
                .to_owned(),
            sample_rate: supported.sample_rate(),
            channels: supported.channels(),
            sample_format: supported.sample_format(),
        };
        let stats = Arc::new(DeviceStats::default());
        open_stream(&device, &supported, metadata, consumer, stats)
    }

    pub fn open_converted(request: &DeviceRequest, consumer: Consumer) -> io::Result<Self> {
        Self::open_converted_with_listener(request, consumer, ListenerControl::default())
    }

    pub fn open_converted_with_listener(
        request: &DeviceRequest,
        consumer: Consumer,
        listener: ListenerControl,
    ) -> io::Result<Self> {
        let (device, name) = select_device(request.device_name.as_deref())?;
        let supported = choose_config(&device, &name, request.requested_rate)?;
        validate_config(
            supported.channels(),
            supported.sample_rate(),
            supported.sample_format(),
            supported.sample_rate(),
        )?;
        let metadata = DeviceMetadata {
            name,
            sample_rate: supported.sample_rate(),
            channels: supported.channels(),
            sample_format: supported.sample_format(),
        };
        let stats = Arc::new(DeviceStats {
            listener,
            ..DeviceStats::with_timestamp_capacity(request.timestamp_capacity)
        });
        open_stream(&device, &supported, metadata, consumer, stats)
    }

    pub fn start(&self) -> io::Result<()> {
        self.stream.play().map_err(device_error)
    }

    pub fn pause(&self) -> io::Result<()> {
        self.stream.pause().map_err(device_error)
    }

    /// Wait off callback until stream.now reaches the first EOF sample's
    /// predicted playback time. This does not measure physical speaker output.
    /// The stream must remain running; pause/drop only after success. Invalidation
    /// interrupts the wait, including before a callback observes the new session.
    /// An EOF marker exactly beyond a full callback can be observed in the next
    /// callback; its deadline conservatively includes that callback boundary.
    pub fn wait_for_drain(&self, generation: Generation, timeout: Duration) -> io::Result<()> {
        let started = Instant::now();
        loop {
            if self.generation.current() != generation {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "audio generation changed during drain",
                ));
            }
            if self.stats.errors.load(Ordering::Relaxed) != 0 {
                return Err(io::Error::other("audio device error during drain"));
            }
            match self.stats.drain_fence.read(generation.value()) {
                Some(Ok(deadline)) if self.stream.now().as_nanos() >= u128::from(deadline) => {
                    // Deadline reads and transport invalidation can race. Recheck
                    // before the success linearization point.
                    if self.generation.current() == generation {
                        self.stats
                            .drained_generation
                            .store(generation.value(), Ordering::Release);
                        return Ok(());
                    }
                }
                Some(Err(())) => {
                    return Err(io::Error::other(
                        "completion playback timestamp is unrepresentable",
                    ));
                }
                _ => {}
            }
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "audio predicted drain timed out",
                ));
            }
            std::thread::sleep((timeout - elapsed).min(Duration::from_millis(1)));
        }
    }
}

fn device_error(error: cpal::Error) -> io::Error {
    io::Error::other(error.to_string())
}

fn validate_config(
    channels: u16,
    device_rate: u32,
    format: cpal::SampleFormat,
    prepared_rate: u32,
) -> io::Result<()> {
    // The mix is stereo; the callback folds it to one channel or leaves the
    // channels past the second silent.
    if channels == 0 {
        return Err(io::Error::other("device has no output channels"));
    }
    if prepared_rate == 0 || device_rate != prepared_rate {
        return Err(io::Error::other(format!(
            "prepared rate {prepared_rate} differs from device rate {device_rate}"
        )));
    }
    if !matches!(
        format,
        cpal::SampleFormat::I16 | cpal::SampleFormat::U16 | cpal::SampleFormat::F32
    ) {
        return Err(io::Error::other(format!(
            "unsupported output format {format:?}"
        )));
    }
    Ok(())
}

trait DeviceSample: cpal::SizedSample {
    fn from_pcm(sample: i16) -> Self;
}
impl DeviceSample for i16 {
    fn from_pcm(sample: i16) -> Self {
        sample
    }
}
impl DeviceSample for u16 {
    fn from_pcm(sample: i16) -> Self {
        (i32::from(sample) + 32768) as u16
    }
}
impl DeviceSample for f32 {
    fn from_pcm(sample: i16) -> Self {
        f32::from(sample) / 32768.0
    }
}

fn build<T: DeviceSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut consumer: Consumer,
    stats: &Arc<DeviceStats>,
) -> io::Result<cpal::Stream> {
    let callback_stats = Arc::clone(stats);
    let error_stats = Arc::clone(stats);
    let sample_rate = config.sample_rate;
    let channels = usize::from(config.channels);
    let mut completion = CompletionRecorder::default();
    device
        .build_output_stream(
            config,
            move |output: &mut [T], info: &cpal::OutputCallbackInfo| {
                callback_stats.callbacks.fetch_add(1, Ordering::Relaxed);
                let timestamp = info.timestamp();
                let before = callback_stats.generation_frames.load(Ordering::Relaxed);
                let delay = timestamp
                    .playback
                    .checked_duration_since(timestamp.callback)
                    .and_then(|value| u64::try_from(value.as_micros()).ok());
                if delay.is_some() {
                    callback_stats
                        .timestamp_observations
                        .fetch_add(1, Ordering::Relaxed);
                } else {
                    callback_stats
                        .invalid_timestamps
                        .fetch_add(1, Ordering::Relaxed);
                }
                // One fixed-capacity record: three relaxed stores and a release
                // publish. No allocation, no lock, no formatting.
                callback_stats.timestamps.record(TimestampSample {
                    callback_nanos: u64::try_from(timestamp.callback.as_nanos())
                        .unwrap_or(u64::MAX),
                    playback_nanos: u64::try_from(timestamp.playback.as_nanos())
                        .unwrap_or(u64::MAX),
                    frames_before: callback_stats.output_frames.load(Ordering::Relaxed),
                });
                fill_with_completion(
                    &mut consumer,
                    output,
                    channels,
                    &callback_stats,
                    |generation, offset| {
                        let deadline = timestamp
                            .playback
                            .checked_duration_since(timestamp.callback)
                            .and_then(|_| {
                                completion_deadline(
                                    timestamp.playback.as_nanos(),
                                    offset,
                                    sample_rate,
                                )
                            });
                        completion.observe(&callback_stats.drain_fence, generation, deadline);
                    },
                );
                let after = callback_stats.generation_frames.load(Ordering::Relaxed);
                let start = if before >> 48 == after >> 48 {
                    before
                } else {
                    after & !GENERATION_FRAMES_MASK
                };
                callback_stats.publish_callback(start, delay.unwrap_or(0));
            },
            move |error| {
                error_stats.errors.fetch_add(1, Ordering::Relaxed);
                // Classify without allocating or formatting: the recovery state
                // machine reads the class off the callback and decides there.
                error_stats
                    .error_class
                    .store(classify(&error).code(), Ordering::Release);
            },
            Some(Duration::from_secs(2)),
        )
        .map_err(device_error)
}

fn fill_with_completion<T: DeviceSample>(
    consumer: &mut Consumer,
    output: &mut [T],
    channels: usize,
    stats: &DeviceStats,
    mut completed: impl FnMut(Generation, usize),
) {
    let listener = stats.listener.callback_settings();
    // A malformed device buffer cannot consume part of a frame.
    if channels == 0 || !output.len().is_multiple_of(channels) {
        output.fill_with(|| T::from_pcm(0));
        stats.errors.fetch_add(1, Ordering::Relaxed);
        return;
    }
    // Never wait on the audio thread. A callback racing the paused reset
    // must not take any samples from the stream being primed.
    let Some(mut reader) = consumer.try_render() else {
        output.fill_with(|| T::from_pcm(0));
        return;
    };
    let mut scratch: [StereoFrame; 256] = [[0; 2]; 256];
    for (index, chunk) in output.chunks_mut(256 * channels).enumerate() {
        let frames = chunk.len() / channels;
        let report = reader.render(&mut scratch[..frames]);
        if report.completed {
            completed(report.generation, index * 256 + report.rendered_frames);
        }
        stats.completion_generation.store(
            if report.completed {
                report.generation.value()
            } else {
                0
            },
            Ordering::Release,
        );
        stats
            .completed
            .store(u64::from(report.completed), Ordering::Relaxed);
        stats
            .completion_silence_frames
            .fetch_add(report.completion_silence_frames as u64, Ordering::Relaxed);
        for (source, target) in scratch[..frames]
            .iter()
            .zip(chunk.chunks_exact_mut(channels))
        {
            let frame = listener.process(*source);
            if let [only] = target {
                // One channel takes the mean of the two sides.
                *only = T::from_pcm(((i32::from(frame[0]) + i32::from(frame[1])) / 2) as i16);
            } else {
                target[0] = T::from_pcm(frame[0]);
                target[1] = T::from_pcm(frame[1]);
                target[2..].fill_with(|| T::from_pcm(0));
            }
        }
        let tag = report.generation.value() & 0xFFFF;
        let packed = stats.generation_frames.load(Ordering::Relaxed);
        let before = if packed >> 48 == tag {
            packed & GENERATION_FRAMES_MASK
        } else {
            0
        };
        stats.generation_frames.store(
            (tag << 48) | (before + report.rendered_frames as u64),
            Ordering::Release,
        );
        stats
            .rendered_frames
            .fetch_add(report.rendered_frames as u64, Ordering::Relaxed);
        stats
            .missing_frames
            .fetch_add(report.missing_frames as u64, Ordering::Relaxed);
        stats
            .discarded_frames
            .fetch_add(report.discarded_frames as u64, Ordering::Relaxed);
        stats
            .output_frames
            .fetch_add(frames as u64, Ordering::Relaxed);
        if report.missing_frames != 0 {
            // A device underrun, counted per chunk. It stays its own number:
            // it is never added to timeline starvation or to late events, and
            // the silence it produced is never described as media.
            stats.underrun_chunks.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/device/tests.rs"]
mod tests;
