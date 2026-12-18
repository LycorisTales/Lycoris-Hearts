use crate::{
    config::AudioSettings,
    movie_service::{MovieAudioBlock, MovieAudioCodec},
};
use lycoris_audio::{
    device::{ListenerControl, ListenerSettings},
    playback_service::{BlockSink, SimulatedSink, SinkGap, SinkSubmit, SinkTotals},
    recovery::{DeviceSession, LossCause, RecoveryPolicy, SessionConfig, UNITY_VOLUME},
    sequencer::Diagnostic,
    transport::StereoFrame,
};
use std::{
    collections::VecDeque,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

/// Largest block either movie decoder publishes: two `0x400`-frame PCM
/// transfers. Event blocks remain 800 frames.
pub const MAX_MEDIA_BLOCK_FRAMES: usize = lycoris_audio::movie_pcm::MOVIE_PCM_TRANSFER_FRAMES;
/// Shared physical queue. It is the next power of two above the PCM
/// movie prime (20,480 decoded stereo frames), while the event service keeps
/// its existing smaller lead bound.
pub const MEDIA_QUEUE_FRAMES: usize = 32_768;
pub const MEDIA_TIMESTAMP_CAPACITY: usize = 65_536;

const SELECTOR_NONE: u64 = 0;
const SELECTOR_EVENT: u64 = 1;
const SELECTOR_MOVIE: u64 = 2;

const PCM_MOVIE_PRIME_FRAMES: u64 = 20_480;

fn selector_tag(kind: u64, token: u64) -> u64 {
    token.wrapping_mul(4) | kind
}

/// Device-independent endpoint settings. Conversion to the physical device
/// rate still belongs to `DeviceSession`; both producers supply stereo 48 kHz.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaOutputConfig {
    pub enabled: bool,
    pub keep_endpoint_open: bool,
    pub mute: bool,
    pub output_mode: crate::audio_lane::AudioOutputMode,
    pub requested_device_rate: Option<u32>,
    pub volume: u16,
    pub mix: lycoris_audio::device::MixGains,

    pub device_name: Option<Arc<str>>,
}

impl Default for MediaOutputConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            keep_endpoint_open: false,
            mute: false,
            output_mode: crate::audio_lane::AudioOutputMode::Stereo,
            requested_device_rate: None,
            volume: UNITY_VOLUME,
            mix: lycoris_audio::device::MixGains::default(),
            device_name: None,
        }
    }
}

impl MediaOutputConfig {
    #[must_use]
    pub fn from_settings(settings: &AudioSettings) -> Self {
        Self {
            enabled: settings.enabled,
            keep_endpoint_open: true,
            mute: settings.mute,
            output_mode: settings.output_mode,
            requested_device_rate: None,
            volume: crate::audio_lane::volume_scale(settings.volume),
            mix: crate::audio_lane::mix_gains(settings),
            device_name: settings.device.as_deref().map(Arc::from),
        }
    }

    fn listener_settings(&self) -> ListenerSettings {
        ListenerSettings {
            enabled: self.enabled,
            mute: self.mute,
            volume: self.volume,
            speaker_mode: self.output_mode.native_mode(),
        }
    }
}

/// Reversible listener preview. Endpoint identity remains a deferred preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioPreviewSnapshot {
    enabled: bool,
    mute: bool,
    volume: u16,
    mix: lycoris_audio::device::MixGains,
    output_mode: crate::audio_lane::AudioOutputMode,
}

impl From<&MediaOutputConfig> for AudioPreviewSnapshot {
    fn from(config: &MediaOutputConfig) -> Self {
        Self {
            enabled: config.enabled,
            mute: config.mute,
            volume: config.volume,
            mix: config.mix,
            output_mode: config.output_mode,
        }
    }
}

/// Stable facts about the endpoint selected for the current process.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaEndpoint {
    pub audible: bool,
    pub description: String,
    pub device_rate: u32,
    pub note: Option<String>,
}

/// Which producer currently owns the physical output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MediaSelector {
    #[default]
    None,
    Event {
        token: u64,
    },
    Movie {
        epoch: u64,
    },
}

impl MediaSelector {
    fn tag(self) -> u64 {
        match self {
            Self::None => SELECTOR_NONE,
            Self::Event { token } => selector_tag(SELECTOR_EVENT, token),
            Self::Movie { epoch } => selector_tag(SELECTOR_MOVIE, epoch),
        }
    }
}

/// Output-level counters. These sit beside the event service counters: they
/// describe routing decisions made after either decoder produced PCM.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaOutputCounters {
    pub selector: MediaSelector,
    pub event_frames_submitted: u64,
    /// Event-lane frames (BGM, SE and voice) summed into movie PCM while a
    /// movie owned the endpoint. Nothing on the event lane is suppressed.
    pub event_frames_mixed: u64,
    pub movie_frames_submitted: u64,
    pub movie_blocks_backpressured: u64,
    pub stale_movie_blocks: u64,
    pub paused_movie_blocks: u64,
    pub owner_switches: u64,
    pub device_recoveries: u64,
    pub device_failures: u64,
    pub device_missing_frames: u64,
    pub device_underrun_chunks: u64,
    pub movie_prime_failures: u64,
    /// SAC-movie frames output as silence because a music track was current
    /// when the decoder would have started the movie's stream.
    pub sac_movie_frames_held: u64,
}

impl MediaOutputCounters {
    /// Per-client/run view of the cumulative app-owned output counters.
    #[must_use]
    pub fn since(self, baseline: Self) -> Self {
        Self {
            selector: self.selector,
            event_frames_submitted: self
                .event_frames_submitted
                .saturating_sub(baseline.event_frames_submitted),
            event_frames_mixed: self
                .event_frames_mixed
                .saturating_sub(baseline.event_frames_mixed),
            movie_frames_submitted: self
                .movie_frames_submitted
                .saturating_sub(baseline.movie_frames_submitted),
            movie_blocks_backpressured: self
                .movie_blocks_backpressured
                .saturating_sub(baseline.movie_blocks_backpressured),
            stale_movie_blocks: self
                .stale_movie_blocks
                .saturating_sub(baseline.stale_movie_blocks),
            paused_movie_blocks: self
                .paused_movie_blocks
                .saturating_sub(baseline.paused_movie_blocks),
            owner_switches: self.owner_switches.saturating_sub(baseline.owner_switches),
            device_recoveries: self
                .device_recoveries
                .saturating_sub(baseline.device_recoveries),
            device_failures: self
                .device_failures
                .saturating_sub(baseline.device_failures),
            device_missing_frames: self
                .device_missing_frames
                .saturating_sub(baseline.device_missing_frames),
            sac_movie_frames_held: self
                .sac_movie_frames_held
                .saturating_sub(baseline.sac_movie_frames_held),
            device_underrun_chunks: self
                .device_underrun_chunks
                .saturating_sub(baseline.device_underrun_chunks),
            movie_prime_failures: self
                .movie_prime_failures
                .saturating_sub(baseline.movie_prime_failures),
        }
    }
}

/// Result of trying to submit one complete movie block. Backpressure never
/// consumes a prefix: the caller retains the same block and retries it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MovieSubmit {
    Accepted { frames: usize },
    Backpressure,
    StaleEpoch,
    Paused,
    Discontinuous { expected: u64, received: u64 },
}

// --- submitted-audio dump ----------------------------------------------------

/// Whether a dump records only the movie route or both producers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DumpRoute {
    Movie,
    Both,
}

impl DumpRoute {
    fn accepts(self, selector: MediaSelector) -> bool {
        matches!(
            (self, selector),
            (
                Self::Both,
                MediaSelector::Movie { .. } | MediaSelector::Event { .. }
            ) | (Self::Movie, MediaSelector::Movie { .. })
        )
    }
}

/// A bounded capture of exactly the frames handed to the device sink.
///
/// Audibility cannot be heard from a headless run, so a report needs the
/// samples themselves. This tap sits after [`Core::submit_scaled`] has applied
/// the settings' mute and volume and immediately before `BlockSink::submit`,
/// which is the last point the application owns them: what it writes is what
/// [`DeviceSession`] converts to the endpoint's rate. It is a diagnostic only —
/// it never alters, delays or drops a block, and with no `--movie-audio-dump`
/// on the command line it is one relaxed atomic load per block.
struct DumpState {
    path: PathBuf,
    route: DumpRoute,
    /// Frames dropped before the window opens. A movie that fades in from
    /// silence would otherwise be measured over its own fade.
    skip_frames: usize,
    skipped: usize,
    capacity_frames: usize,
    frames: Vec<StereoFrame>,
    written: bool,
    square_sum: u128,
    peak: u32,
}

impl DumpState {
    fn push(&mut self, block: &[StereoFrame]) {
        if self.written {
            return;
        }
        let mut block = block;
        if self.skipped < self.skip_frames {
            let drop = (self.skip_frames - self.skipped).min(block.len());
            self.skipped += drop;
            block = &block[drop..];
            if block.is_empty() {
                return;
            }
        }
        let room = self.capacity_frames.saturating_sub(self.frames.len());
        let taken = &block[..room.min(block.len())];
        for frame in taken {
            for sample in frame {
                let magnitude = u32::from(sample.unsigned_abs());
                self.peak = self.peak.max(magnitude);
                self.square_sum += u128::from(magnitude) * u128::from(magnitude);
            }
        }
        self.frames.extend_from_slice(taken);
        if self.frames.len() >= self.capacity_frames {
            self.write();
        }
    }

    fn rms(&self) -> f64 {
        let samples = self.frames.len().saturating_mul(2);
        if samples == 0 {
            return 0.0;
        }
        ((self.square_sum as f64) / (samples as f64)).sqrt()
    }

    fn write(&mut self) {
        if self.written || self.frames.is_empty() {
            return;
        }
        self.written = true;
        let report = match write_wav(&self.path, &self.frames) {
            Ok(()) => format!(
                "movie audio dump: {} frames ({:.2} s at 48000 Hz, after {:.2} s skipped) peak {} rms {:.1} -> {}",
                self.frames.len(),
                self.frames.len() as f64 / 48_000.0,
                self.skipped as f64 / 48_000.0,
                self.peak,
                self.rms(),
                self.path.display()
            ),
            Err(error) => format!("movie audio dump: {} failed: {error}", self.path.display()),
        };
        eprintln!("{report}");
        if let Ok(mut slot) = DUMP_REPORT.lock() {
            *slot = Some(report);
        }
    }
}

static DUMP: Mutex<Option<DumpState>> = Mutex::new(None);
static DUMP_REPORT: Mutex<Option<String>> = Mutex::new(None);
/// Set once when a dump is armed so the hot path stays a relaxed load.
static DUMP_ARMED: AtomicU64 = AtomicU64::new(0);

/// Arm the submitted-audio dump. One dump per process; a second call replaces
/// nothing and is refused, so a flag cannot silently discard an earlier run.
pub fn arm_audio_dump(
    path: PathBuf,
    seconds: f64,
    skip_seconds: f64,
    route: DumpRoute,
) -> io::Result<()> {
    if !(0.0..=600.0).contains(&seconds) || seconds <= 0.0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "audio dump length must be above zero and at most 600 seconds",
        ));
    }
    if !(0.0..=3600.0).contains(&skip_seconds) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "audio dump skip must be 0..=3600 seconds",
        ));
    }
    let mut slot = DUMP
        .lock()
        .map_err(|_| io::Error::other("audio dump state is poisoned"))?;
    if slot.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "an audio dump is already armed for this process",
        ));
    }
    let capacity_frames = (seconds * 48_000.0) as usize;
    let mut frames = Vec::new();
    frames
        .try_reserve_exact(capacity_frames)
        .map_err(|_| io::Error::other("audio dump buffer allocation failed"))?;
    *slot = Some(DumpState {
        path,
        route,
        skip_frames: (skip_seconds * 48_000.0) as usize,
        skipped: 0,
        capacity_frames,
        frames,
        written: false,
        square_sum: 0,
        peak: 0,
    });
    DUMP_ARMED.store(1, Ordering::Release);
    Ok(())
}

/// Write whatever the dump holds, even if it never filled. Safe to call twice.
pub fn flush_audio_dump() -> Option<String> {
    if DUMP_ARMED.load(Ordering::Acquire) == 0 {
        return None;
    }
    if let Ok(mut slot) = DUMP.lock()
        && let Some(state) = slot.as_mut()
    {
        state.write();
    }
    DUMP_REPORT.lock().ok().and_then(|report| report.clone())
}

fn capture_submitted(selector: MediaSelector, block: &[StereoFrame]) {
    if DUMP_ARMED.load(Ordering::Relaxed) == 0 {
        return;
    }
    if let Ok(mut slot) = DUMP.lock()
        && let Some(state) = slot.as_mut()
        && state.route.accepts(selector)
    {
        state.push(block);
    }
}

/// 16-bit stereo 48 kHz RIFF, the shared output's own timeline format.
fn write_wav(path: &Path, frames: &[StereoFrame]) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let data_bytes = u32::try_from(frames.len().saturating_mul(4))
        .map_err(|_| io::Error::other("audio dump exceeds the RIFF size limit"))?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(44 + data_bytes as usize)
        .map_err(|_| io::Error::other("audio dump serialisation allocation failed"))?;
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&48_000u32.to_le_bytes());
    bytes.extend_from_slice(&192_000u32.to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_bytes.to_le_bytes());
    for frame in frames {
        bytes.extend_from_slice(&frame[0].to_le_bytes());
        bytes.extend_from_slice(&frame[1].to_le_bytes());
    }
    std::fs::write(path, &bytes)
}

#[derive(Clone, Copy, Debug)]
struct EventRoute {
    token: u64,
    generation: u64,
    cursor: u64,
    started: bool,
    paused: bool,
    finished: bool,
    restore_needs_pcm: bool,
}

#[derive(Clone, Copy, Debug)]
struct MovieRoute {
    epoch: u64,
    cursor: Option<u64>,
    started: bool,
    paused: bool,
    finished: bool,
    primed_frames: u64,
    codec: Option<crate::movie_service::MovieAudioCodec>,
    source_primed: bool,
    /// Sink sample after the movie's final one, when it finished without an
    /// endpoint completion marker: the event audio running under it keeps
    /// the endpoint fed past its end, and the movie hands the same stream back.
    end: Option<u64>,
    /// A SAC movie's stream has started. Until then the decoder retries every
    /// call and starts it only when the sound manager has no current music.
    sac_admitted: bool,
}

struct Core {
    sink: Option<Box<dyn BlockSink>>,
    listener: ListenerControl,
    /// Host fade on the Music bus (`UNITY_VOLUME` = none), over the
    /// player's own Music volume: Speaker Settings fades the BGM out.
    music_duck: u16,
    /// The host's fade over every bus, for an Event Skip's cover.
    output_fade: u16,
    config: Option<MediaOutputConfig>,
    endpoint: MediaEndpoint,
    effective_device_name: Option<String>,
    physical_device_name: Option<String>,
    selected: MediaSelector,
    event: Option<EventRoute>,
    movie: Option<MovieRoute>,
    counters: MediaOutputCounters,
    attribution_baseline: SinkTotals,
    event_totals: SinkTotals,
    movie_totals: SinkTotals,
    scratch: Vec<StereoFrame>,
    // Keep the event lead until the endpoint consumes it. A movie borrows the
    // same endpoint and mixes against this timeline; it must not discard SE/BGM.
    // The sound update runs ahead of the movie update, and a PCM movie plays on
    // the WAV channel beside the music's SAC channel, so BGM, SE and voice keep
    // sounding under the movie.
    event_pcm: VecDeque<StereoFrame>,
    event_pcm_start: u64,
    movie_pcm: VecDeque<StereoFrame>,
    movie_mix_sample: u64,
    movie_event_base: u64,
    movie_sample_base: u64,
    sink_pristine: bool,
    /// The event lane has a current music track, as the last completed update
    /// left it.
    music_current: bool,
    /// An output device the player chose while a producer owns the stream
    /// (`Some(None)` is the system default). The owner's audio thread makes
    /// the switch through its loss handshake, so it re-renders from the gap.
    pending_device: Option<Option<Arc<str>>>,
}

impl Default for Core {
    fn default() -> Self {
        Self {
            sink: None,
            listener: ListenerControl::default(),
            music_duck: UNITY_VOLUME,
            output_fade: UNITY_VOLUME,
            config: None,
            endpoint: MediaEndpoint::default(),
            effective_device_name: None,
            physical_device_name: None,
            selected: MediaSelector::None,
            event: None,
            movie: None,
            counters: MediaOutputCounters::default(),
            attribution_baseline: SinkTotals::default(),
            event_totals: SinkTotals::default(),
            movie_totals: SinkTotals::default(),
            scratch: Vec::with_capacity(MAX_MEDIA_BLOCK_FRAMES),
            event_pcm: VecDeque::with_capacity(MEDIA_QUEUE_FRAMES),
            event_pcm_start: 0,
            movie_pcm: VecDeque::with_capacity(MEDIA_QUEUE_FRAMES),
            movie_mix_sample: 0,
            movie_event_base: 0,
            movie_sample_base: 0,
            sink_pristine: true,
            music_current: false,
            pending_device: None,
        }
    }
}

struct Shared {
    core: Mutex<Core>,
    selector: AtomicU64,
    next_event_token: AtomicU64,
    /// The host menu's own output, kept across Settings sessions. Opening
    /// a fresh physical stream per visit stalls the caller's live stream on
    /// some endpoints (virtual cables) until its fixed-EE delivery overflows.
    menu: Mutex<Option<Arc<Shared>>>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            core: Mutex::new(Core::default()),
            selector: AtomicU64::new(SELECTOR_NONE),
            next_event_token: AtomicU64::new(1),
            menu: Mutex::new(None),
        }
    }
}

/// The app-owned lifetime anchor for the sole endpoint.
pub struct MediaOutput {
    shared: Arc<Shared>,
}

impl Default for MediaOutput {
    fn default() -> Self {
        Self {
            shared: Arc::new(Shared::default()),
        }
    }
}

impl MediaOutput {
    #[must_use]
    pub fn client(&self) -> MediaOutputClient {
        MediaOutputClient {
            shared: Some(Arc::clone(&self.shared)),
        }
    }
}

/// Cloneable producer/control handle. `Default` is intentionally detached so
/// tests and workspaces that have no app shell cannot open a surprise device.
#[derive(Clone, Default)]
pub struct MediaOutputClient {
    shared: Option<Arc<Shared>>,
}

impl std::fmt::Debug for MediaOutputClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaOutputClient")
            .field("attached", &self.shared.is_some())
            .finish()
    }
}

impl MediaOutputClient {
    /// Whether the event lane has a current music track this Run; a SAC
    /// movie's audio waits for it to clear before it starts.
    pub fn set_music_current(&self, current: bool) -> io::Result<()> {
        lock_core(self.shared()?)?.music_current = current;
        Ok(())
    }

    /// Shared with the explicit recording endpoint. It remains the same
    /// handle across loss/recovery and producer ownership changes.
    pub fn listener_control(&self) -> io::Result<ListenerControl> {
        Ok(lock_core(self.shared()?)?.listener.clone())
    }

    /// Preview only reversible listener controls, without flushing PCM or
    /// changing event/movie pause ownership. Restoring uses the exact snapshot.
    /// Fade the Music bus to `scale` (0.0..=1.0) of the player's own Music
    /// volume; the music keeps playing underneath. 1.0 lifts the fade.
    pub fn set_music_duck(&self, scale: f32) -> io::Result<()> {
        let mut core = lock_core(self.shared()?)?;
        core.music_duck = crate::audio_lane::volume_scale(scale);
        let mix = core
            .config
            .as_ref()
            .map(|config| config.mix)
            .unwrap_or_default();
        core.set_mix(mix);
        Ok(())
    }

    /// Fade every bus to `scale` (0.0..=1.0) of the player's own volumes;
    /// the sound keeps playing underneath. 1.0 lifts the fade.
    pub fn set_output_fade(&self, scale: f32) -> io::Result<()> {
        let mut core = lock_core(self.shared()?)?;
        core.output_fade = crate::audio_lane::volume_scale(scale);
        let mix = core
            .config
            .as_ref()
            .map(|config| config.mix)
            .unwrap_or_default();
        core.set_mix(mix);
        Ok(())
    }

    pub fn preview_settings(&self, settings: &AudioSettings) -> io::Result<AudioPreviewSnapshot> {
        let mut core = lock_core(self.shared()?)?;
        let previous = core.config.clone().unwrap_or_default();
        let snapshot = AudioPreviewSnapshot::from(&previous);
        core.apply_listener(AudioPreviewSnapshot::from(
            &MediaOutputConfig::from_settings(settings),
        ))?;
        Ok(snapshot)
    }

    pub fn restore_preview(&self, snapshot: AudioPreviewSnapshot) -> io::Result<()> {
        lock_core(self.shared()?)?.apply_listener(snapshot)
    }

    pub fn set_live_settings(&self, settings: &AudioSettings) -> io::Result<()> {
        let _ = self.preview_settings(settings)?;
        Ok(())
    }

    /// Move the output to another device now (`None` is the system default),
    /// with the Settings menu's own stream. An idle output switches at once;
    /// a playing one switches on its audio thread's next pass, which resumes
    /// the sound where the wall clock reached. A device that cannot be opened
    /// leaves the sound on the device that is playing, with a note.
    pub fn switch_device(&self, device: Option<&str>) -> io::Result<()> {
        let shared = self.shared()?;
        let device: Option<Arc<str>> = device.map(Arc::from);
        lock_core(shared)?.request_device(device.clone())?;
        let menu = shared
            .menu
            .lock()
            .map_err(|_| io::Error::other("menu media output state poisoned"))?
            .clone();
        if let Some(menu) = menu {
            lock_core(&menu)?.request_device(device)?;
        }
        Ok(())
    }

    /// Snapshot of effective endpoint and listener choices. Device selection
    /// may differ from the configured next-boot preference.
    pub fn effective_config(&self) -> io::Result<MediaOutputConfig> {
        Ok(lock_core(self.shared()?)?
            .config
            .clone()
            .unwrap_or_default())
    }

    pub fn endpoint(&self) -> io::Result<MediaEndpoint> {
        Ok(lock_core(self.shared()?)?.endpoint.clone())
    }

    /// Effective logical selection: None is the system-default choice,
    /// including fallback. The physical device is named in endpoint().
    pub fn effective_device_name(&self) -> io::Result<Option<String>> {
        Ok(lock_core(self.shared()?)?.effective_device_name.clone())
    }

    /// Menu sounds use a child stream on the effective endpoint. The paused
    /// caller keeps its producer token and queued samples; no movie re-prime,
    /// selector change or pending device preference is applied here.
    pub fn menu_event_sink(
        &self,
        fallback: MediaOutputConfig,
        generation: u64,
    ) -> io::Result<(MediaEventSink, MediaEndpoint)> {
        let (child, config) = self.menu_child(fallback)?;
        child.event_sink(config, generation)
    }

    fn menu_child(&self, fallback: MediaOutputConfig) -> io::Result<(Self, MediaOutputConfig)> {
        let shared = self.shared()?;
        let core = lock_core(shared)?;
        let mut config = core.config.clone().unwrap_or(fallback);
        config.device_name = core.physical_device_name.as_deref().map(Arc::from);
        let mut menu = shared
            .menu
            .lock()
            .map_err(|_| io::Error::other("menu media output state poisoned"))?;
        let child = if let Some(child) = menu.as_ref() {
            Arc::clone(child)
        } else {
            let listener = core.listener.fork_pcm_stage(false);
            let child = Arc::new(Shared {
                core: Mutex::new(Core {
                    listener,
                    ..Core::default()
                }),
                ..Shared::default()
            });
            *menu = Some(Arc::clone(&child));
            child
        };
        drop(menu);
        drop(core);
        Ok((
            MediaOutputClient {
                shared: Some(child),
            },
            config,
        ))
    }
    /// Portable snapshot of the actual shared route and applied settings.
    pub fn diagnostic_line(&self) -> String {
        let Ok(shared) = self.shared() else {
            return "media output detached".to_owned();
        };
        let Ok(core) = lock_core(shared) else {
            return "media output state unavailable".to_owned();
        };
        format!(
            "route={:?} config={:?} endpoint={:?} event={:?} movie={:?} sink_cursor={:?} sink_consumed={:?}",
            core.selected,
            core.config,
            core.endpoint,
            core.event,
            core.movie,
            core.sink.as_ref().map(|sink| sink.cursor()),
            core.sink
                .as_ref()
                .map(|sink| sink.consumed_timeline_sample()),
        )
    }

    #[must_use]
    pub fn detached() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn attached(&self) -> bool {
        self.shared.is_some()
    }

    /// Create one event-service sink. An active movie keeps the physical
    /// timeline; this event's PCM is mixed into it until movie release.
    pub fn event_sink(
        &self,
        config: MediaOutputConfig,
        generation: u64,
    ) -> io::Result<(MediaEventSink, MediaEndpoint)> {
        let shared = self.shared()?;
        let token = shared.next_event_token.fetch_add(1, Ordering::AcqRel);
        let mut core = lock_core(shared)?;
        if let Some(old) = core.event
            && core.selected == (MediaSelector::Event { token: old.token })
        {
            core.select(shared, MediaSelector::None, 0)?;
        }
        // A new event claim is the session boundary. Retire the old token
        // before opening the configured endpoint, even if its worker has not
        // yet dropped its stale handle. Movies still inherit a live endpoint.
        core.configure(config)?;
        core.event = Some(EventRoute {
            token,
            generation,
            cursor: 0,
            started: false,
            paused: false,
            finished: false,
            restore_needs_pcm: false,
        });
        core.event_pcm.clear();
        core.event_pcm_start = 0;
        if matches!(core.selected, MediaSelector::Movie { .. }) {
            core.movie_event_base = 0;
            core.movie_sample_base = core.movie_mix_sample;
        }
        if !matches!(core.selected, MediaSelector::Movie { .. }) {
            core.select(shared, MediaSelector::Event { token }, 0)?;
        }
        let endpoint = core.endpoint.clone();
        drop(core);
        Ok((
            MediaEventSink {
                shared: Arc::clone(shared),
                token,
            },
            endpoint,
        ))
    }

    /// Register a movie-service epoch on the shared output.
    pub fn claim_movie(&self, epoch: u64, settings: &AudioSettings) -> io::Result<MediaEndpoint> {
        self.claim_movie_with_config(epoch, MediaOutputConfig::from_settings(settings))
    }

    fn claim_movie_with_config(
        &self,
        epoch: u64,
        config: MediaOutputConfig,
    ) -> io::Result<MediaEndpoint> {
        let shared = self.shared()?;
        let mut core = lock_core(shared)?;
        core.configure(config)?;
        if core.movie.is_some_and(|route| route.epoch == epoch) {
            return Ok(core.endpoint.clone());
        }
        core.movie = Some(MovieRoute {
            epoch,
            cursor: None,
            started: false,
            paused: false,
            primed_frames: 0,
            codec: None,
            source_primed: false,
            finished: false,
            end: None,
            sac_admitted: false,
        });
        core.movie_pcm.clear();
        core.movie_mix_sample = 0;
        // Source/decode preparation may take time. Leave the event endpoint
        // running until the first movie PCM actually arrives.
        if core.event.is_none() {
            core.select(shared, MediaSelector::Movie { epoch }, 0)?;
        }
        Ok(core.endpoint.clone())
    }

    /// Submit one epoch-tagged stereo 48 kHz block. The accepted unit is the
    /// whole block; this preserves the movie service's PTS/sample boundary.
    pub fn submit_movie(&self, block: &MovieAudioBlock) -> io::Result<MovieSubmit> {
        let shared = self.shared()?;
        if block.frames.len() > MAX_MEDIA_BLOCK_FRAMES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "movie audio block has {} frames; shared output limit is {MAX_MEDIA_BLOCK_FRAMES}",
                    block.frames.len()
                ),
            ));
        }
        let mut core = lock_core(shared)?;
        let Some(route) = core.movie else {
            core.counters.stale_movie_blocks = core.counters.stale_movie_blocks.saturating_add(1);
            return Ok(MovieSubmit::StaleEpoch);
        };
        if route.epoch != block.epoch {
            core.counters.stale_movie_blocks = core.counters.stale_movie_blocks.saturating_add(1);
            return Ok(MovieSubmit::StaleEpoch);
        }
        if route.paused {
            core.counters.paused_movie_blocks = core.counters.paused_movie_blocks.saturating_add(1);
            return Ok(MovieSubmit::Paused);
        }
        if route.finished {
            core.counters.stale_movie_blocks = core.counters.stale_movie_blocks.saturating_add(1);
            return Ok(MovieSubmit::StaleEpoch);
        }
        if route.codec.is_some_and(|codec| codec != block.codec) {
            return Err(io::Error::other(
                "movie audio codec changed inside one shared-output epoch",
            ));
        }
        if let Some(expected) = route.cursor
            && expected != block.start_sample
        {
            if block.start_sample < expected {
                core.counters.stale_movie_blocks =
                    core.counters.stale_movie_blocks.saturating_add(1);
                return Ok(MovieSubmit::StaleEpoch);
            }
            return Ok(MovieSubmit::Discontinuous {
                expected,
                received: block.start_sample,
            });
        }
        if core.selected != (MediaSelector::Movie { epoch: block.epoch }) {
            core.prune_event_pcm();
            core.movie_event_base = core.event_pcm_start;
            core.movie_sample_base = block.start_sample;
            core.movie_mix_sample = block.start_sample;
            core.select(
                shared,
                MediaSelector::Movie { epoch: block.epoch },
                block.start_sample,
            )?;
        } else if route.cursor.is_none() && block.start_sample != 0 {
            core.movie_mix_sample = block.start_sample;
            core.reprime_selected(block.start_sample)?;
        }
        if let Some(movie) = core.movie.as_mut() {
            movie.codec.get_or_insert(block.codec);
        }
        core.recover_if_needed()?;
        core.flush_movie_mix()?;
        let report = if core.event.is_some() {
            if core.movie_pcm.len() + block.frames.len() > MEDIA_QUEUE_FRAMES {
                SinkSubmit {
                    timeline_frames: 0,
                    device_frames: 0,
                    clipped: 0,
                }
            } else {
                core.movie_pcm.extend(block.frames.iter().copied());
                core.flush_movie_mix()?;
                SinkSubmit {
                    timeline_frames: block.frames.len(),
                    device_frames: 0,
                    clipped: 0,
                }
            }
        } else if core.sac_movie_held() {
            let silent = vec![[0; 2]; block.frames.len()];
            let report = core.submit_scaled(&silent)?;
            core.counters.sac_movie_frames_held = core
                .counters
                .sac_movie_frames_held
                .saturating_add(report.timeline_frames as u64);
            report
        } else {
            core.submit_scaled(&block.frames)?
        };
        if !report.accepted() {
            core.counters.movie_blocks_backpressured =
                core.counters.movie_blocks_backpressured.saturating_add(1);
            if core.event.is_none() && core.movie.is_some_and(|movie| !movie.started) {
                core.counters.movie_prime_failures =
                    core.counters.movie_prime_failures.saturating_add(1);
                return Err(io::Error::other(
                    "shared audio queue full before movie audio prime",
                ));
            }
            return Ok(MovieSubmit::Backpressure);
        }
        let next = block
            .start_sample
            .saturating_add(report.timeline_frames as u64);
        if let Some(movie) = core.movie.as_mut() {
            movie.cursor = Some(next);
            movie.codec.get_or_insert(block.codec);

            movie.source_primed |= block.source_primed;
            movie.primed_frames = movie
                .primed_frames
                .saturating_add(report.timeline_frames as u64);
        }
        core.counters.movie_frames_submitted = core
            .counters
            .movie_frames_submitted
            .saturating_add(report.timeline_frames as u64);
        core.start_primed_movie()?;
        Ok(MovieSubmit::Accepted {
            frames: report.timeline_frames,
        })
    }

    pub fn pause_movie(&self, epoch: u64) -> io::Result<bool> {
        let shared = self.shared()?;
        let mut core = lock_core(shared)?;
        let active = core.movie.is_some_and(|movie| movie.epoch == epoch);
        if !active {
            return Ok(false);
        }
        if core.movie.is_some_and(|movie| movie.paused) {
            return Ok(true);
        }
        if core.selected == (MediaSelector::Movie { epoch }) {
            core.sink_mut()?.pause()?;
        }
        if let Some(movie) = core.movie.as_mut() {
            movie.paused = true;
        }
        Ok(true)
    }

    pub fn resume_movie(&self, epoch: u64) -> io::Result<bool> {
        let shared = self.shared()?;
        let mut core = lock_core(shared)?;
        if core
            .movie
            .is_some_and(|movie| movie.epoch == epoch && movie.paused)
            && core.selected == (MediaSelector::Movie { epoch })
        {
            core.recover_if_needed()?;
        }
        let Some(movie) = core.movie else {
            return Ok(false);
        };
        if movie.epoch != epoch {
            return Ok(false);
        }
        if !movie.paused {
            return Ok(true);
        }
        if movie.started && core.selected == (MediaSelector::Movie { epoch }) {
            core.sink_mut()?.start()?;
        }
        if let Some(movie) = core.movie.as_mut() {
            movie.paused = false;
        }
        Ok(true)
    }

    /// Mark the movie's end after the decoder's last block. With running event
    /// audio on a sink that can renumber its timeline, that audio follows the
    /// final movie sample in the same stream and the drain is a playback
    /// position; otherwise this publishes the ordered endpoint completion
    /// marker. `false` is endpoint backpressure and must be retried; it never
    /// turns the final callback gap into an ordinary underrun.
    pub fn finish_movie(&self, epoch: u64) -> io::Result<bool> {
        let shared = self.shared()?;
        let mut core = lock_core(shared)?;
        core.flush_movie_mix()?;
        if !core.movie_pcm.is_empty() {
            return Ok(false);
        }
        let Some(movie) = core.movie else {
            return Ok(false);
        };
        if movie.epoch != epoch || core.selected != (MediaSelector::Movie { epoch }) {
            return Ok(false);
        }
        if movie.finished {
            return Ok(true);
        }
        let event_running = core
            .event
            .is_some_and(|event| event.started && !event.paused && !event.finished);
        if movie.started && event_running && core.sink_ref()?.can_rebase() {
            // BGM, SE and voice keep sounding under the movie and past it, as
            // the movie's own channels do: no completion marker ends the stream. The
            // event audio after the final movie sample follows it in the same
            // stream, and the drain is that sample's playback position.
            let end = core.movie_mix_sample;
            if let Some(movie) = core.movie.as_mut() {
                movie.finished = true;
                movie.end = Some(end);
            }
            core.flush_movie_mix()?;
            return Ok(true);
        }
        if movie.started {
            if !core.sink_mut()?.finish()? {
                return Ok(false);
            }
            if let Some(movie) = core.movie.as_mut() {
                movie.finished = true;
            }
        } else {
            // A stream shorter than the prime must queue its ordered EOF before
            // starting. Otherwise its first callback can drain the short block
            // before the endpoint knows later silence is completion silence.
            if !core.sink_mut()?.finish()? {
                core.sink_mut()?.start()?;
                if let Some(movie) = core.movie.as_mut() {
                    movie.started = true;
                }
                return Ok(false);
            }
            core.sink_mut()?.start()?;
            if let Some(movie) = core.movie.as_mut() {
                movie.started = true;
                movie.finished = true;
            }
        }
        Ok(true)
    }

    /// True only after the ordered completion marker reached the endpoint and
    /// its predicted final sample has played.
    pub fn movie_drained(&self, epoch: u64) -> io::Result<bool> {
        let shared = self.shared()?;
        let mut core = lock_core(shared)?;
        let Some(movie) = core.movie else {
            return Ok(false);
        };
        if movie.epoch != epoch
            || !movie.finished
            || core.selected != (MediaSelector::Movie { epoch })
        {
            return Ok(false);
        }
        core.advance();
        if let Some(end) = movie.end {
            // The final sample has played once the endpoint took it and its
            // predicted callback-to-playback delay has passed.
            let sink = core.sink_ref()?;
            let (anchor, delay) = sink.playback_anchor();
            let delay = delay.saturating_mul(48_000) / 1_000_000;
            return Ok(anchor >= end.saturating_add(delay));
        }
        core.sink_ref()?.drained()
    }

    /// Stop/cancel/source replacement. Removing the route makes every block
    /// still tagged with this epoch stale before the event route is restored.
    pub fn release_movie(&self, epoch: u64) -> io::Result<bool> {
        let shared = self.shared()?;
        let mut core = lock_core(shared)?;
        if !core.movie.is_some_and(|movie| movie.epoch == epoch) {
            return Ok(false);
        }
        if core.selected != (MediaSelector::Movie { epoch }) {
            core.movie = None;
            core.movie_pcm.clear();
            return Ok(true);
        }
        core.prune_event_pcm();
        if core.hand_back_movie_stream(shared)? {
            return Ok(true);
        }
        core.movie = None;
        core.movie_pcm.clear();
        let next = core
            .event
            .filter(|event| !event.finished)
            .map_or(MediaSelector::None, |event| MediaSelector::Event {
                token: event.token,
            });
        let position = core.event_pcm_start;
        core.select(shared, next, position)?;
        let retained = std::mem::take(&mut core.event_pcm);
        let mut submitted = 0;
        while submitted < retained.len() && next != MediaSelector::None {
            let count = (retained.len() - submitted).min(MAX_MEDIA_BLOCK_FRAMES);
            let block: Vec<_> = retained
                .iter()
                .skip(submitted)
                .take(count)
                .copied()
                .collect();
            if !core.submit_scaled(&block)?.accepted() {
                core.event_pcm = retained;
                return Err(io::Error::other(
                    "event audio lead could not be restored after movie",
                ));
            }
            submitted += count;
        }
        // Restore the mirror, including the frames just queued to the device.
        // The physical consumer, not submission, retires them.
        core.event_pcm = retained;
        if let Some(event) = core.event.as_mut()
            && next == (MediaSelector::Event { token: event.token })
        {
            event.restore_needs_pcm = submitted == 0;
            if submitted != 0 && event.started && !event.paused {
                core.sink_mut()?.start()?;
            }
        }
        Ok(true)
    }

    #[must_use]
    pub fn selector(&self) -> MediaSelector {
        let Some(shared) = self.shared.as_ref() else {
            return MediaSelector::None;
        };
        shared
            .core
            .lock()
            .map_or(MediaSelector::None, |core| core.selected)
    }

    #[must_use]
    pub fn counters(&self) -> MediaOutputCounters {
        let Some(shared) = self.shared.as_ref() else {
            return MediaOutputCounters::default();
        };
        shared.core.lock().map_or_else(
            |_| MediaOutputCounters::default(),
            |core| {
                let mut counters = core.counters;
                counters.selector = core.selected;
                if let Some(sink) = core.sink.as_ref() {
                    let totals = sink.totals();
                    counters.device_missing_frames = totals.missing_frames;
                    counters.device_underrun_chunks = totals.underrun_chunks;
                }
                counters
            },
        )
    }

    /// Current movie output position, used as the media clock for frame
    /// selection. `None` means this epoch no longer owns the endpoint.
    #[must_use]
    pub fn movie_clock(&self, epoch: u64) -> Option<MediaClock> {
        let shared = self.shared.as_ref()?;
        let mut core = shared.core.lock().ok()?;
        if core.selected != (MediaSelector::Movie { epoch }) {
            return None;
        }
        core.advance();
        let movie = core.movie?;
        let sink = core.sink.as_ref()?;
        Some(MediaClock {
            epoch,
            submitted_sample: movie.cursor.unwrap_or(0),
            consumed_sample: sink.consumed_timeline_sample(),
            sample_rate: 48_000,
            playing: movie.started && !movie.paused,
            audible: core.endpoint.audible,
        })
    }

    fn shared(&self) -> io::Result<&Arc<Shared>> {
        self.shared
            .as_ref()
            .ok_or_else(|| io::Error::other("shared media output is detached"))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaClock {
    pub epoch: u64,
    pub submitted_sample: u64,
    pub consumed_sample: u64,
    pub sample_rate: u32,
    pub playing: bool,
    pub audible: bool,
}

/// The event audio service's view of the shared endpoint.
pub struct MediaEventSink {
    shared: Arc<Shared>,
    token: u64,
}

impl MediaEventSink {
    #[must_use]
    pub fn endpoint(&self) -> MediaEndpoint {
        self.shared
            .core
            .lock()
            .map_or_else(|_| MediaEndpoint::default(), |core| core.endpoint.clone())
    }

    fn with_core<T>(&self, operation: impl FnOnce(&mut Core) -> T) -> Option<T> {
        self.shared
            .core
            .lock()
            .ok()
            .map(|mut core| operation(&mut core))
    }

    fn route(core: &Core, token: u64) -> Option<EventRoute> {
        core.event.filter(|event| event.token == token)
    }
}

impl BlockSink for MediaEventSink {
    fn playback_anchor(&self) -> (u64, u64) {
        self.with_core(|core| {
            let Some(route) = Self::route(core, self.token) else {
                return (0, 0);
            };
            if core.selected == (MediaSelector::Event { token: self.token }) {
                core.sink
                    .as_ref()
                    .map_or((route.cursor, 0), |sink| sink.playback_anchor())
            } else if matches!(core.selected, MediaSelector::Movie { .. }) {
                let (sample, delay) = core
                    .sink
                    .as_ref()
                    .map_or((core.movie_sample_base, 0), |sink| sink.playback_anchor());
                (core.movie_event_sample(sample), delay)
            } else {
                (route.cursor, 0)
            }
        })
        .unwrap_or((0, 0))
    }

    fn listener_control(&self) -> Option<ListenerControl> {
        self.shared
            .core
            .lock()
            .ok()
            .map(|core| core.listener.clone())
    }

    fn advance(&mut self) {
        let _ = self.with_core(Core::advance);
    }

    fn generation(&self) -> u64 {
        self.with_core(|core| Self::route(core, self.token).map_or(0, |route| route.generation))
            .unwrap_or(0)
    }

    fn cursor(&self) -> u64 {
        self.with_core(|core| Self::route(core, self.token).map_or(0, |route| route.cursor))
            .unwrap_or(0)
    }

    fn consumed_timeline_sample(&self) -> u64 {
        self.with_core(|core| {
            let Some(route) = Self::route(core, self.token) else {
                return 0;
            };
            if core.selected == (MediaSelector::Event { token: self.token }) {
                core.sink
                    .as_ref()
                    .map_or(route.cursor, |sink| sink.consumed_timeline_sample())
            } else if matches!(core.selected, MediaSelector::Movie { .. }) {
                core.movie_event_sample(core.sink.as_ref().map_or(core.movie_sample_base, |sink| {
                    sink.consumed_timeline_sample()
                }))
            } else {
                route.cursor
            }
        })
        .unwrap_or(0)
    }

    fn submit(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<SinkSubmit> {
        if block.len() > MAX_MEDIA_BLOCK_FRAMES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "event block exceeds shared media-output block bound",
            ));
        }
        let mut core = lock_core(&self.shared)?;
        let Some(route) = Self::route(&core, self.token) else {
            return Err(io::Error::other("event media route is stale"));
        };
        if generation != route.generation {
            return Err(io::Error::other(format!(
                "event block generation {generation} is stale; route expects {}",
                route.generation
            )));
        }
        if core.selected != (MediaSelector::Event { token: self.token }) {
            if matches!(core.selected, MediaSelector::Movie { .. }) {
                core.prune_event_pcm();
                if core.event_pcm.len() + block.len() > MEDIA_QUEUE_FRAMES {
                    return Ok(SinkSubmit {
                        timeline_frames: 0,
                        device_frames: 0,
                        clipped: 0,
                    });
                }
                if core.event_pcm.is_empty() {
                    core.event_pcm_start = route.cursor;
                }
                core.event_pcm.extend(block.iter().copied());
                if let Some(event) = core.event.as_mut() {
                    event.cursor = event.cursor.saturating_add(block.len() as u64);
                }
                core.counters.event_frames_submitted = core
                    .counters
                    .event_frames_submitted
                    .saturating_add(block.len() as u64);
                core.flush_movie_mix()?;
                return Ok(SinkSubmit {
                    timeline_frames: block.len(),
                    device_frames: 0,
                    clipped: 0,
                });
            }
            return Err(io::Error::other("event media route no longer owns output"));
        }
        let report = core.submit_scaled(block)?;
        if report.accepted() {
            core.prune_event_pcm();
            if core.event_pcm.is_empty() {
                core.event_pcm_start = route.cursor;
            }
            core.event_pcm.extend(block.iter().copied());
            let mut restart = false;
            if let Some(event) = core.event.as_mut() {
                event.cursor = event.cursor.saturating_add(report.timeline_frames as u64);
                if report.timeline_frames > 0 && event.restore_needs_pcm {
                    event.restore_needs_pcm = false;
                    restart = event.started && !event.paused;
                }
            }
            if restart {
                core.sink_mut()?.start()?;
            }
            core.counters.event_frames_submitted = core
                .counters
                .event_frames_submitted
                .saturating_add(report.timeline_frames as u64);
        }
        Ok(report)
    }

    fn start(&mut self) -> io::Result<()> {
        let mut core = lock_core(&self.shared)?;
        let Some(event) = core
            .event
            .as_mut()
            .filter(|event| event.token == self.token)
        else {
            return Err(io::Error::other("event media route is stale"));
        };
        event.started = true;
        event.paused = false;
        let ready = !event.restore_needs_pcm;
        if ready && core.selected == (MediaSelector::Event { token: self.token }) {
            core.sink_mut()?.start()?;
        }
        Ok(())
    }

    fn pause(&mut self) -> io::Result<()> {
        let mut core = lock_core(&self.shared)?;
        let Some(event) = core
            .event
            .as_mut()
            .filter(|event| event.token == self.token)
        else {
            return Err(io::Error::other("event media route is stale"));
        };
        event.paused = true;
        if core.selected == (MediaSelector::Event { token: self.token }) {
            core.sink_mut()?.pause()?;
        }
        Ok(())
    }

    fn finish(&mut self) -> io::Result<bool> {
        let mut core = lock_core(&self.shared)?;
        let Some(event) = core
            .event
            .as_mut()
            .filter(|event| event.token == self.token)
        else {
            return Ok(true);
        };
        event.finished = true;
        let restore_empty = event.restore_needs_pcm;
        let restart = event.started && !event.paused;
        if core.selected == (MediaSelector::Event { token: self.token }) {
            let accepted = core.sink_mut()?.finish()?;
            if accepted && restore_empty {
                if let Some(event) = core.event.as_mut() {
                    event.restore_needs_pcm = false;
                }
                if restart {
                    core.sink_mut()?.start()?;
                }
            }
            Ok(accepted)
        } else {
            Ok(true)
        }
    }

    fn drained(&self) -> io::Result<bool> {
        let core = lock_core(&self.shared)?;
        if Self::route(&core, self.token).is_none()
            || core.selected != (MediaSelector::Event { token: self.token })
        {
            return Ok(true);
        }
        core.sink_ref()?.drained()
    }

    fn poll_loss(&mut self) -> Option<LossCause> {
        self.with_core(|core| {
            if core.selected == (MediaSelector::Event { token: self.token }) {
                if core.pending_device.is_some() && core.sink.is_some() {
                    return Some(LossCause::DeviceChanged);
                }
                core.sink.as_mut().and_then(|sink| sink.poll_loss())
            } else {
                None
            }
        })
        .flatten()
    }

    fn recover(&mut self, cause: LossCause) -> io::Result<SinkGap> {
        let mut core = lock_core(&self.shared)?;
        let Some(route) = Self::route(&core, self.token) else {
            return Err(io::Error::other("event media route is stale"));
        };
        if core.selected != (MediaSelector::Event { token: self.token }) {
            return virtual_gap(&core, route.generation, route.cursor);
        }
        let gap = if cause == LossCause::DeviceChanged {
            core.switch_pending_device()?
        } else {
            core.sink_mut()?.recover(cause)?
        };
        core.event_pcm.clear();
        core.event_pcm_start = gap.timeline_sample_resumed_at;
        core.counters.device_recoveries = core.counters.device_recoveries.saturating_add(1);
        let next_generation = route.generation.saturating_add(1);
        if let Some(event) = core.event.as_mut() {
            event.generation = next_generation;
            event.cursor = gap.timeline_sample_resumed_at;
        }
        Ok(SinkGap {
            generation_before: route.generation,
            generation_after: next_generation,
            ..gap
        })
    }

    fn reprime_at(&mut self, timeline_sample: u64) -> io::Result<SinkGap> {
        let mut core = lock_core(&self.shared)?;
        let Some(route) = Self::route(&core, self.token) else {
            return Err(io::Error::other("event media route is stale"));
        };
        let next_generation = route.generation.saturating_add(1);
        eprintln!(
            "event audio re-prime: route={:?} token={} generation={}->{} sample={} retained_frames={}",
            core.selected,
            self.token,
            route.generation,
            next_generation,
            timeline_sample,
            core.event_pcm.len()
        );
        let gap = if core.selected == (MediaSelector::Event { token: self.token }) {
            core.sink_mut()?.reprime_at(timeline_sample)?
        } else {
            virtual_gap(&core, route.generation, timeline_sample)?
        };
        core.event_pcm.clear();
        core.event_pcm_start = timeline_sample;
        if matches!(core.selected, MediaSelector::Movie { .. }) {
            core.movie_event_base = timeline_sample;
            core.movie_sample_base = core.movie_mix_sample;
        }
        if let Some(event) = core.event.as_mut() {
            event.generation = next_generation;
            event.cursor = timeline_sample;
            event.finished = false;
        }
        Ok(SinkGap {
            generation_before: route.generation,
            generation_after: next_generation,
            ..gap
        })
    }

    fn totals(&self) -> SinkTotals {
        self.with_core(|core| core.attributed_totals(MediaSelector::Event { token: self.token }))
            .unwrap_or_default()
    }

    fn device_rate(&self) -> u32 {
        self.with_core(|core| core.endpoint.device_rate)
            .unwrap_or(0)
    }

    fn playback_delay_micros(&self) -> u64 {
        self.with_core(|core| {
            if core.selected == (MediaSelector::Event { token: self.token }) {
                core.sink
                    .as_ref()
                    .map_or(0, |sink| sink.playback_delay_micros())
            } else {
                0
            }
        })
        .unwrap_or(0)
    }

    fn frames_per_callback(&self) -> u64 {
        self.with_core(|core| {
            core.sink
                .as_ref()
                .map_or(0, |sink| sink.frames_per_callback())
        })
        .unwrap_or(0)
    }

    fn describe(&self) -> String {
        self.endpoint().description
    }

    fn take_reports(&mut self) -> Vec<Diagnostic> {
        self.with_core(|core| {
            if core.selected == (MediaSelector::Event { token: self.token }) {
                core.sink
                    .as_mut()
                    .map_or_else(Vec::new, |sink| sink.take_reports())
            } else {
                Vec::new()
            }
        })
        .unwrap_or_default()
    }
}

impl Drop for MediaEventSink {
    fn drop(&mut self) {
        let Ok(mut core) = self.shared.core.lock() else {
            return;
        };
        if !core.event.is_some_and(|event| event.token == self.token) {
            return;
        }
        if core.selected == (MediaSelector::Event { token: self.token }) {
            core.settle_attribution();
            core.selected = MediaSelector::None;
            core.counters.selector = MediaSelector::None;
            self.shared.selector.store(SELECTOR_NONE, Ordering::Release);
            if let Some(sink) = core.sink.as_mut() {
                let _ = sink.pause();
            }
        }
        core.event = None;
    }
}

impl Core {
    /// The player's bus gains with the host's music fade over them.
    fn set_mix(&self, mut mix: lycoris_audio::device::MixGains) {
        mix.music =
            (u32::from(mix.music) * u32::from(self.music_duck) / u32::from(UNITY_VOLUME)) as u16;
        let fade = |gain: u16| {
            (u32::from(gain) * u32::from(self.output_fade) / u32::from(UNITY_VOLUME)) as u16
        };
        mix.music = fade(mix.music);
        mix.effects = fade(mix.effects);
        mix.voices = fade(mix.voices);
        self.listener.set_mix(mix);
    }
    fn apply_listener(&mut self, snapshot: AudioPreviewSnapshot) -> io::Result<()> {
        let config = self.config.get_or_insert_with(MediaOutputConfig::default);
        config.enabled = snapshot.enabled;
        config.mute = snapshot.mute;
        config.volume = snapshot.volume.min(UNITY_VOLUME);
        config.mix = snapshot.mix;
        config.output_mode = snapshot.output_mode;
        self.listener.set(config.listener_settings());
        let mix = config.mix;
        self.set_mix(mix);
        Ok(())
    }

    fn configure(&mut self, config: MediaOutputConfig) -> io::Result<()> {
        if self.config.as_ref() == Some(&config) && self.sink.is_some() {
            self.listener.set(config.listener_settings());
            self.set_mix(config.mix);
            return Ok(());
        }
        if self.selected != MediaSelector::None && self.sink.is_some() {
            // A script-owned movie begins while the event route still exists.
            // It must inherit that already-open endpoint; applying a settings
            // edit here would require overlapping or replacing a live stream.
            // Settings are applied on the next idle claim, matching the
            // existing Settings panel's next-Play contract.
            return self.apply_listener(AudioPreviewSnapshot::from(&config));
        }
        if let Some(sink) = self.sink.as_mut() {
            let _ = sink.pause();
        }
        self.sink = None;
        let session_config = SessionConfig {
            timeline_rate: 48_000,
            requested_device_rate: config.requested_device_rate,
            device_name: config.device_name.clone(),
            queue_frames: MEDIA_QUEUE_FRAMES,
            block_frames: MAX_MEDIA_BLOCK_FRAMES,
            timestamp_capacity: MEDIA_TIMESTAMP_CAPACITY,
            allow_rate_fallback: config.requested_device_rate.is_none(),
            // One post-decoder stage below applies both settings before either
            // producer reaches the endpoint. Keeping DeviceSession at identity
            // also makes fake-sink tests exercise the shipping boundary.
            mute: false,
            volume: UNITY_VOLUME,
            policy: RecoveryPolicy::default(),
        };
        self.listener.set(config.listener_settings());
        self.set_mix(config.mix);
        let mut opened = (config.enabled || config.keep_endpoint_open).then(|| {
            DeviceSession::open_with_listener(session_config.clone(), self.listener.clone())
        });
        let mut fallback_note = None;
        if config.keep_endpoint_open
            && config.device_name.is_some()
            && let Some(Err(error)) = &opened
        {
            fallback_note = Some(format!(
                "Configured output {} is unavailable ({error}); using the system default for this session. The device preference is retained.",
                config.device_name.as_deref().unwrap_or("unknown")
            ));
            let mut fallback_config = session_config;
            fallback_config.device_name = None;
            opened = Some(DeviceSession::open_with_listener(
                fallback_config,
                self.listener.clone(),
            ));
        }
        self.effective_device_name = None;
        self.physical_device_name = None;
        let (sink, endpoint): (Box<dyn BlockSink>, MediaEndpoint) = match opened {
            Some(Ok(session)) => {
                self.physical_device_name = session.device_name().map(str::to_owned);
                if fallback_note.is_none() {
                    self.effective_device_name = config.device_name.as_deref().map(str::to_owned);
                }
                let endpoint = MediaEndpoint {
                    audible: true,
                    description: format!(
                        "{} at {} Hz {}{}",
                        session.device_name().unwrap_or("unknown device"),
                        session.device_rate(),
                        session.device_layout(),
                        if config.mute {
                            ", muted after conversion"
                        } else {
                            ""
                        }
                    ),
                    device_rate: session.device_rate(),
                    note: fallback_note,
                };
                (Box::new(session), endpoint)
            }
            attempted => {
                let sink = SimulatedSink::try_new(48_000, 48_000, MEDIA_QUEUE_FRAMES as u64)?;
                let note = match attempted {
                    Some(Err(error)) => format!(
                        "no audio endpoint was opened ({error}); media decode continues against the modelled sink but is inaudible"
                    ),
                    None => "audio is disabled; media decode continues against the modelled sink but is inaudible".to_owned(),
                    Some(Ok(_)) => return Err(io::Error::other("unreachable media endpoint state")),
                };
                let endpoint = MediaEndpoint {
                    audible: false,
                    description: sink.describe(),
                    device_rate: sink.device_rate(),
                    note: Some(note),
                };
                (Box::new(sink), endpoint)
            }
        };
        self.attribution_baseline = sink.totals();
        self.sink = Some(sink);
        self.endpoint = endpoint;
        self.config = Some(config);
        self.scratch.clear();
        self.sink_pristine = true;
        Ok(())
    }

    /// Take a device choice. With no producer on the stream it switches here;
    /// otherwise the owner's audio thread switches on its next pass.
    fn request_device(&mut self, device: Option<Arc<str>>) -> io::Result<()> {
        if self.sink.is_none() {
            // Nothing is open yet: the next claim opens the chosen device.
            if let Some(config) = self.config.as_mut() {
                config.device_name = device;
            }
            self.pending_device = None;
            return Ok(());
        }
        self.pending_device = Some(device);
        if self.selected == MediaSelector::None {
            self.switch_pending_device()?;
        }
        Ok(())
    }

    /// Make the pending device switch on the open sink. A device that cannot
    /// be opened keeps the sound where it is: the queue is re-primed in place
    /// at what the device has played, so the owner resumes without a gap.
    fn switch_pending_device(&mut self) -> io::Result<SinkGap> {
        let Some(device) = self.pending_device.take() else {
            let at = self.sink_ref()?.consumed_timeline_sample();
            return self.sink_mut()?.reprime_at(at);
        };
        match self.sink_mut()?.switch_device(device.clone()) {
            Ok(gap) => {
                if let Some(config) = self.config.as_mut() {
                    config.device_name = device.clone();
                }
                self.effective_device_name = device.as_deref().map(str::to_owned);
                self.physical_device_name = device.as_deref().map(str::to_owned);
                let sink = self.sink_ref()?;
                self.endpoint = MediaEndpoint {
                    audible: true,
                    description: sink.describe(),
                    device_rate: sink.device_rate(),
                    note: None,
                };
                Ok(gap)
            }
            Err(error) => {
                self.endpoint.note = Some(format!(
                    "Could not switch to {} ({error}); the sound stays on the current output.",
                    device.as_deref().unwrap_or("the system default")
                ));
                let at = self.sink_ref()?.consumed_timeline_sample();
                self.sink_mut()?.reprime_at(at)
            }
        }
    }

    fn sink_ref(&self) -> io::Result<&dyn BlockSink> {
        self.sink
            .as_deref()
            .ok_or_else(|| io::Error::other("shared media output has no sink"))
    }

    fn sink_mut(&mut self) -> io::Result<&mut (dyn BlockSink + '_)> {
        match self.sink.as_deref_mut() {
            Some(sink) => Ok(sink),
            None => Err(io::Error::other("shared media output has no sink")),
        }
    }

    fn advance(&mut self) {
        if let Some(sink) = self.sink.as_mut() {
            sink.advance();
        }
        let _ = self.flush_movie_mix();
    }

    fn prune_event_pcm(&mut self) {
        let consumed = self
            .sink
            .as_ref()
            .map_or(self.event_pcm_start, |sink| sink.consumed_timeline_sample());
        let consumed = if matches!(self.selected, MediaSelector::Movie { .. }) {
            self.movie_event_sample(consumed)
        } else {
            consumed
        };
        let count = consumed
            .saturating_sub(self.event_pcm_start)
            .min(self.event_pcm.len() as u64) as usize;
        self.event_pcm.drain(..count);
        self.event_pcm_start = self.event_pcm_start.saturating_add(count as u64);
    }

    fn movie_event_sample(&self, sample: u64) -> u64 {
        self.movie_event_base
            .saturating_add(sample.saturating_sub(self.movie_sample_base))
    }

    fn flush_movie_mix(&mut self) -> io::Result<()> {
        // After a movie's end without a completion marker, the event audio
        // alone keeps the same stream fed until the route is handed back.
        let past_end = self.movie.is_some_and(|movie| movie.end.is_some());
        if !matches!(self.selected, MediaSelector::Movie { .. })
            || (self.movie_pcm.is_empty() && !past_end)
        {
            return Ok(());
        }
        self.prune_event_pcm();
        while !self.movie_pcm.is_empty() || past_end {
            let event_sample = self.movie_event_sample(self.movie_mix_sample);
            let offset = event_sample.saturating_sub(self.event_pcm_start) as usize;
            let event_running = self
                .event
                .is_some_and(|event| !event.paused && !event.finished);
            let available = self.event_pcm.len().saturating_sub(offset);
            let movie_frames = self.movie_pcm.len().min(MAX_MEDIA_BLOCK_FRAMES);
            // The video and the event lane go on under a held SAC stream.
            let held = self.sac_movie_held();
            let count = if movie_frames != 0 {
                movie_frames.min(if event_running { available } else { usize::MAX })
            } else if event_running {
                available.min(MAX_MEDIA_BLOCK_FRAMES)
            } else {
                0
            };
            if count == 0 {
                break;
            }
            let block: Vec<_> = (0..count)
                .map(|index| {
                    let movie = if held {
                        [0; 2]
                    } else {
                        self.movie_pcm.get(index).copied().unwrap_or([0; 2])
                    };
                    let event = self
                        .event_pcm
                        .get(offset + index)
                        .copied()
                        .unwrap_or([0; 2]);
                    [
                        movie[0].saturating_add(event[0]),
                        movie[1].saturating_add(event[1]),
                    ]
                })
                .collect();
            if !self.submit_scaled(&block)?.accepted() {
                break;
            }
            let movie_frames = count.min(self.movie_pcm.len());
            if held {
                self.counters.sac_movie_frames_held = self
                    .counters
                    .sac_movie_frames_held
                    .saturating_add(movie_frames as u64);
            }
            self.movie_pcm.drain(..movie_frames);
            self.movie_mix_sample = self.movie_mix_sample.saturating_add(count as u64);
            self.counters.event_frames_mixed = self
                .counters
                .event_frames_mixed
                .saturating_add(movie_frames.min(available) as u64);
        }
        self.start_primed_movie()
    }

    /// A SAC movie (6..9) plays on the SAC channel on-memory music uses:
    /// the decoder starts its stream only once no music is current, and from
    /// then on it stays started.
    fn sac_movie_held(&mut self) -> bool {
        match self.movie.as_mut() {
            Some(movie)
                if movie.codec == Some(crate::movie_service::MovieAudioCodec::Sac)
                    && !movie.sac_admitted =>
            {
                movie.sac_admitted = !self.music_current;
                self.music_current
            }
            _ => false,
        }
    }

    fn start_primed_movie(&mut self) -> io::Result<()> {
        let ready = self.movie.is_some_and(|movie| {
            self.selected == (MediaSelector::Movie { epoch: movie.epoch })
                && !movie.started
                && !movie.paused
                && match movie.codec {
                    Some(MovieAudioCodec::Pcm) => movie.primed_frames >= PCM_MOVIE_PRIME_FRAMES,
                    Some(MovieAudioCodec::Sac) => movie.source_primed && movie.primed_frames != 0,
                    None => false,
                }
        });
        if ready && self.sink_ref()?.cursor() > self.sink_ref()?.consumed_timeline_sample() {
            self.sink_mut()?.start()?;
            self.movie.as_mut().unwrap().started = true;
        }
        Ok(())
    }

    fn recover_if_needed(&mut self) -> io::Result<()> {
        let switching = self.pending_device.is_some();
        let cause = if switching {
            LossCause::DeviceChanged
        } else if let Some(cause) = self.sink_mut()?.poll_loss() {
            cause
        } else {
            return Ok(());
        };
        let result = if switching {
            self.switch_pending_device()
        } else {
            self.sink_mut()?.recover(cause)
        };
        match result {
            Ok(_) => {
                self.counters.device_recoveries = self.counters.device_recoveries.saturating_add(1);
                if let Some(movie) = self.movie.as_mut()
                    && self.selected == (MediaSelector::Movie { epoch: movie.epoch })
                {
                    // Recovery replaced the stream and emptied its queue.
                    // Retain logical pause/source-prime state, but prime the
                    // new physical queue before starting it again.
                    movie.started = false;
                    movie.primed_frames = 0;
                    movie.finished = false;
                }
                Ok(())
            }
            Err(error) => {
                self.counters.device_failures = self.counters.device_failures.saturating_add(1);
                Err(error)
            }
        }
    }

    fn submit_scaled(&mut self, block: &[StereoFrame]) -> io::Result<SinkSubmit> {
        self.scratch.clear();
        self.scratch.extend_from_slice(block);
        let listener = self.listener.callback_settings();
        for frame in &mut self.scratch {
            *frame = listener.process(*frame);
        }
        let generation = self.sink_ref()?.generation();
        let scratch = std::mem::take(&mut self.scratch);
        let callback_controls = self.sink_ref()?.listener_control().is_some();
        let report = self
            .sink_mut()?
            .submit(generation, if callback_controls { block } else { &scratch });
        self.scratch = scratch;
        // The last point the application owns these samples: mute and volume
        // are applied above, and the sink converts them to the device rate.
        // Only the frames the sink took are captured — a block the queue
        // refused is retried whole by the caller, so capturing it here would
        // write every backpressured block into the file twice.
        if let Ok(taken) = &report
            && taken.accepted()
        {
            let frames = taken.timeline_frames.min(self.scratch.len());
            capture_submitted(self.selected, &self.scratch[..frames]);
        }
        report
    }

    fn reprime_selected(&mut self, timeline_sample: u64) -> io::Result<SinkGap> {
        self.settle_attribution();
        let gap = self.sink_mut()?.reprime_at(timeline_sample)?;
        self.attribution_baseline = self.sink_ref()?.totals();
        Ok(gap)
    }

    fn select(
        &mut self,
        shared: &Shared,
        next: MediaSelector,
        timeline_sample: u64,
    ) -> io::Result<()> {
        if self.selected == next {
            return Ok(());
        }
        self.settle_attribution();
        shared.selector.store(SELECTOR_NONE, Ordering::Release);
        if self.selected != MediaSelector::None || !self.sink_pristine {
            let _ = self.sink_mut()?.pause();
            let _ = self.sink_mut()?.reprime_at(timeline_sample)?;
        }
        self.hand_over(shared, next);
        Ok(())
    }

    /// The selection bookkeeping shared by [`Self::select`] and a handover
    /// that keeps the stream: the selector is cleared and attribution settled.
    fn hand_over(&mut self, shared: &Shared, next: MediaSelector) {
        if next != MediaSelector::None {
            self.sink_pristine = false;
        }
        self.selected = next;
        self.listener
            .set_streamed_pcm(matches!(next, MediaSelector::Movie { .. }));
        self.counters.selector = next;
        self.counters.owner_switches = self.counters.owner_switches.saturating_add(1);
        if let Some(sink) = self.sink.as_ref() {
            self.attribution_baseline = sink.totals();
        }
        shared.selector.store(next.tag(), Ordering::Release);
    }

    /// Give a finished movie's stream back to the event route that kept it fed
    /// past the movie's end: renumber it in event samples and queue the event
    /// audio not yet mixed, so nothing pauses, re-primes or restarts. False
    /// leaves everything as it was for the re-priming release.
    fn hand_back_movie_stream(&mut self, shared: &Shared) -> io::Result<bool> {
        let Some(event) = self.event else {
            return Ok(false);
        };
        let ready = self
            .movie
            .is_some_and(|movie| movie.end.is_some() && movie.started && !movie.paused)
            && event.started
            && !event.paused
            && !event.finished
            && self.sink_ref()?.can_rebase()
            && self.sink_ref()?.cursor() == self.movie_mix_sample;
        let next = self.movie_event_sample(self.movie_mix_sample);
        let Some(offset) = next
            .checked_sub(self.event_pcm_start)
            .and_then(|offset| usize::try_from(offset).ok())
            .filter(|&offset| offset <= self.event_pcm.len())
        else {
            return Ok(false);
        };
        let pending = self.event_pcm.len() - offset;
        if !ready || next + pending as u64 != event.cursor || self.sink_mut()?.rebase(next).is_err()
        {
            return Ok(false);
        }
        self.movie = None;
        self.movie_pcm.clear();
        self.settle_attribution();
        shared.selector.store(SELECTOR_NONE, Ordering::Release);
        self.hand_over(shared, MediaSelector::Event { token: event.token });
        let pending: Vec<_> = self.event_pcm.iter().skip(offset).copied().collect();
        for block in pending.chunks(MAX_MEDIA_BLOCK_FRAMES) {
            if !self.submit_scaled(block)?.accepted() {
                return Err(io::Error::other(
                    "event audio lead could not be restored after movie",
                ));
            }
        }
        Ok(true)
    }

    fn settle_attribution(&mut self) {
        let Some(sink) = self.sink.as_ref() else {
            return;
        };
        let delta = totals_delta(sink.totals(), self.attribution_baseline);
        match self.selected {
            MediaSelector::Event { .. } => totals_add(&mut self.event_totals, delta),
            MediaSelector::Movie { .. } => totals_add(&mut self.movie_totals, delta),
            MediaSelector::None => {}
        }
        self.attribution_baseline = sink.totals();
    }

    fn attributed_totals(&self, selector: MediaSelector) -> SinkTotals {
        let mut totals = match selector {
            MediaSelector::Event { .. } => self.event_totals,
            MediaSelector::Movie { .. } => self.movie_totals,
            MediaSelector::None => SinkTotals::default(),
        };
        if self.selected == selector
            && let Some(sink) = self.sink.as_ref()
        {
            totals_add(
                &mut totals,
                totals_delta(sink.totals(), self.attribution_baseline),
            );
        }
        totals
    }
}

fn lock_core(shared: &Shared) -> io::Result<std::sync::MutexGuard<'_, Core>> {
    shared
        .core
        .lock()
        .map_err(|_| io::Error::other("shared media output state is poisoned"))
}

fn virtual_gap(core: &Core, generation: u64, position: u64) -> io::Result<SinkGap> {
    Ok(SinkGap {
        generation_before: generation,
        generation_after: generation.saturating_add(1),
        timeline_sample_left: position,
        timeline_sample_resumed_at: position,
        device_frames_discarded: 0,
        rate_before: core.endpoint.device_rate,
        rate_after: core.endpoint.device_rate,
        reopen_attempts: 0,
        outage_micros: 0,
    })
}

fn totals_delta(after: SinkTotals, before: SinkTotals) -> SinkTotals {
    SinkTotals {
        callbacks: after.callbacks.saturating_sub(before.callbacks),
        output_frames: after.output_frames.saturating_sub(before.output_frames),
        rendered_frames: after.rendered_frames.saturating_sub(before.rendered_frames),
        missing_frames: after.missing_frames.saturating_sub(before.missing_frames),
        discarded_frames: after
            .discarded_frames
            .saturating_sub(before.discarded_frames),
        underrun_chunks: after.underrun_chunks.saturating_sub(before.underrun_chunks),
        completion_silence_frames: after
            .completion_silence_frames
            .saturating_sub(before.completion_silence_frames),
        errors: after.errors.saturating_sub(before.errors),
    }
}

fn totals_add(target: &mut SinkTotals, value: SinkTotals) {
    target.callbacks = target.callbacks.saturating_add(value.callbacks);
    target.output_frames = target.output_frames.saturating_add(value.output_frames);
    target.rendered_frames = target.rendered_frames.saturating_add(value.rendered_frames);
    target.missing_frames = target.missing_frames.saturating_add(value.missing_frames);
    target.discarded_frames = target
        .discarded_frames
        .saturating_add(value.discarded_frames);
    target.underrun_chunks = target.underrun_chunks.saturating_add(value.underrun_chunks);
    target.completion_silence_frames = target
        .completion_silence_frames
        .saturating_add(value.completion_silence_frames);
    target.errors = target.errors.saturating_add(value.errors);
}

#[cfg(test)]
#[path = "../tests/unit/media_output/tests.rs"]
mod tests;

#[cfg(test)]
include!("../tests/unit/media_output/helpers.rs");
