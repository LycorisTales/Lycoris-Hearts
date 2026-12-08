use crate::audio_assets::AssetLoader;
pub use crate::audio_assets::{AssetFacts, ProbeOutcome};
use crate::media_output::{MediaOutput, MediaOutputClient, MediaOutputConfig, MediaOutputCounters};
use crate::playback::{AudioTimeline, PlayRequest};
use lycoris_audio::playback_service::{
    AssetDemandSender, AudioAssets, AudioClockHandle, AudioPlaybackService, BlockSink,
    PublicationLink, PublicationStats, ServiceConfig, ServiceDiagnostics, ServiceReport,
    ServiceState, SessionPublicationSender, SinkGap, SinkSubmit, SinkTotals, asset_channel,
    session_publication_channel,
};
use lycoris_audio::timeline::RECORDING_LANES;
use lycoris_audio::transport::StereoFrame;
use std::{io, path::PathBuf};

/// Timeline frames one submitted block holds: exactly one 60 Hz tick at 48 kHz.
pub const BLOCK_FRAMES: usize = 800;
/// Per-frame clock samples retained. 32,768 covers nine minutes at 60 Hz.
const MAX_SAMPLES: usize = 32_768;

/// Speaker mode: Mono, Stereo or the game's own SE headphone pan law.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioOutputMode {
    Mono,
    #[default]
    Stereo,
    Headphones,
    /// The cut fourth option ("Speaker Settings ... Dolby Surround", message
    /// 9 entries 22/23): `native_mode` 2, the Stereo pan law with positional
    /// sounds' phase-inverted rear channels kept for a surround decoder.
    Surround,
}

impl AudioOutputMode {
    pub const fn native_mode(self) -> u8 {
        match self {
            Self::Mono => 1,
            Self::Stereo => 0,
            Self::Surround => 2,
            Self::Headphones => 3,
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "mono" => Some(Self::Mono),
            "stereo" => Some(Self::Stereo),
            "headphones" => Some(Self::Headphones),
            "surround" | "dolby" | "dolby surround" => Some(Self::Surround),
            _ => None,
        }
    }

    pub const fn setting(self) -> &'static str {
        match self {
            Self::Mono => "mono",
            Self::Stereo => "stereo",
            Self::Headphones => "headphones",
            Self::Surround => "surround",
        }
    }

    pub const fn as_str(self) -> &'static str {
        self.setting()
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mono => "Mono",
            Self::Stereo => "Stereo",
            Self::Headphones => "Headphones",
            Self::Surround => "Dolby Surround",
        }
    }
}

/// What the operator asked the audio lane to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioOptions {
    /// `--play-audio on|off`. Off attaches nothing and the report says so.
    pub enabled: bool,
    /// Ordinary GUI playback retains a processing lane and silent endpoint
    /// when disabled so Enable can preview without replaying a session.
    pub live_controls: bool,
    pub output_mode: AudioOutputMode,
    /// Validated primary spoken source. Music/effects remain on game_path.
    pub primary_voice_source: Option<PathBuf>,
    /// Which speakers take `primary_voice_source`.
    pub primary_voice_plan: lycoris_formats::voice_cast::VoicePlan,
    pub primary_movie_policy: crate::audio_language::PrimaryMoviePolicy,
    /// Zero every converted block between the converter and the queue. The
    /// timeline, the converter and the device path still do their real work at
    /// their real pace; only the samples the endpoint receives are silent.
    pub mute: bool,
    /// Device rate to ask for. `None` takes the device's own default.
    pub rate: Option<u32>,
    /// Listener volume on [`lycoris_audio::recovery::UNITY_VOLUME`]'s scale,
    /// applied after conversion beside `mute`. Unity is the identity and is
    /// skipped, so a run that does not ask for one is untouched.
    pub volume: u16,
    /// Music/Effects/Voices gains the timeline applies while it mixes.
    pub mix: lycoris_audio::device::MixGains,

    pub device: Option<String>,
    /// The recording tracks' voices. `None` leaves the lane single-laned
    /// and every counter, digest and WAV below exactly as it was.
    pub recording: Option<crate::audio_language::RecordingVoices>,
    /// The device each recording track plays on.
    pub track_devices: [Option<String>; RECORDING_LANES],
}

impl Default for AudioOptions {
    fn default() -> Self {
        Self {
            enabled: false,
            live_controls: false,
            output_mode: AudioOutputMode::Stereo,
            primary_voice_source: None,
            primary_voice_plan: Default::default(),
            primary_movie_policy: crate::audio_language::PrimaryMoviePolicy::ActiveSource,
            mute: false,
            rate: None,
            volume: lycoris_audio::recovery::UNITY_VOLUME,
            mix: lycoris_audio::device::MixGains::default(),
            device: None,
            recording: None,
            track_devices: [None, None, None],
        }
    }
}

impl AudioOptions {
    /// The lane every run that did not ask for audio takes.
    #[must_use]
    pub fn off() -> Self {
        Self::default()
    }

    /// The lane an ordinary GUI Play takes, from the persisted settings.
    ///
    /// Both interactive and headless sessions use these choices.
    #[must_use]
    pub fn from_settings(settings: &crate::config::AudioSettings) -> Self {
        Self {
            enabled: settings.enabled,
            live_controls: true,
            output_mode: settings.output_mode,
            primary_voice_source: None,
            primary_voice_plan: Default::default(),
            primary_movie_policy: crate::audio_language::PrimaryMoviePolicy::ActiveSource,
            mute: settings.mute,
            rate: None,
            volume: volume_scale(settings.volume),
            mix: mix_gains(settings),
            device: settings.device.clone(),
            // The session sets these once the other language is validated.
            recording: None,
            track_devices: settings.track_devices.clone(),
        }
    }
}

/// One recording track's endpoint beside lane 1's sink. It is a follower: a
/// track endpoint that stalls, refuses or disappears costs that track frames
/// and lane 1 nothing. Those losses are counted, never hidden.
struct Follower<S: BlockSink> {
    session: S,
    /// The endpoint's own name, for the report.
    name: String,
    /// Frames the endpoint refused because its queue was full.
    dropped_frames: u64,
    frames: u64,
    started: bool,
    unavailable: bool,
    errors: u64,
    resets: u64,
    last_error: Option<String>,
}

impl<S: BlockSink> Follower<S> {
    fn new(session: S) -> Self {
        Self {
            name: session.describe(),
            session,
            dropped_frames: 0,
            frames: 0,
            started: false,
            unavailable: false,
            errors: 0,
            resets: 0,
            last_error: None,
        }
    }

    fn error(&mut self, operation: &str, error: &io::Error) {
        self.errors = self.errors.saturating_add(1);
        self.last_error = Some(format!("{operation}: {error}"));
    }

    fn pause(&mut self) {
        if let Err(error) = self.session.pause() {
            self.error("pause", &error);
        }
        // A new start must reach every endpoint stream again.
        self.started = false;
    }

    fn reprime_at(&mut self, timeline_sample: u64) {
        self.started = false;
        match self.session.reprime_at(timeline_sample) {
            Ok(_) => {
                self.unavailable = false;
                self.resets = self.resets.saturating_add(1);
                self.name = self.session.describe();
            }
            Err(error) => {
                // Never append new-time PCM behind a failed old generation:
                // drop and count this track's blocks until a later reset.
                self.unavailable = true;
                self.error("re-prime", &error);
            }
        }
    }

    fn submit(&mut self, block: &[StereoFrame]) {
        if self.unavailable {
            self.dropped_frames = self.dropped_frames.saturating_add(block.len() as u64);
            return;
        }
        // The endpoint runs its own transport generation.
        let generation = self.session.generation();
        match self.session.submit(generation, block) {
            Ok(report) => {
                self.frames = self.frames.saturating_add(report.timeline_frames as u64);
                if report.timeline_frames == 0 {
                    self.dropped_frames = self.dropped_frames.saturating_add(block.len() as u64);
                }
            }
            Err(error) => {
                self.dropped_frames = self.dropped_frames.saturating_add(block.len() as u64);
                self.error("submit", &error);
            }
        }
    }

    fn start(&mut self) {
        if self.started || self.unavailable {
            return;
        }
        match self.session.start() {
            Ok(()) => self.started = true,
            Err(error) => {
                self.unavailable = true;
                self.error("start", &error);
            }
        }
    }

    fn describe(&self) -> String {
        format!(
            "{} ({} frame(s) sent, {} dropped, {} reset(s), {} error(s){})",
            self.name,
            self.frames,
            self.dropped_frames,
            self.resets,
            self.errors,
            self.last_error
                .as_deref()
                .map_or_else(String::new, |error| format!(", last {error}")),
        )
    }
}

/// Lane 1's real sink plus each recording track's own endpoint.
///
/// A track endpoint is a plain [`DeviceSession`] opened directly rather than
/// a route on the shared [`MediaOutput`]: the shared output exists so the
/// event lane and a movie can take turns on one endpoint, and a track shares
/// its endpoint with nothing.
///
/// [`DeviceSession`]: lycoris_audio::recovery::DeviceSession
struct TrackSink<K: BlockSink, S: BlockSink = lycoris_audio::recovery::DeviceSession> {
    primary: K,
    followers: [Option<Follower<S>>; RECORDING_LANES],
}

impl<K: BlockSink, S: BlockSink> TrackSink<K, S> {
    fn new(primary: K, followers: [Option<S>; RECORDING_LANES]) -> Self {
        Self {
            primary,
            followers: followers.map(|session| session.map(Follower::new)),
        }
    }

    fn pause_followers(&mut self) {
        for follower in self.followers.iter_mut().flatten() {
            follower.pause();
        }
    }

    fn reprime_followers_at(&mut self, timeline_sample: u64) {
        for follower in self.followers.iter_mut().flatten() {
            follower.reprime_at(timeline_sample);
        }
    }
}

impl<K: BlockSink, S: BlockSink> BlockSink for TrackSink<K, S> {
    fn listener_control(&self) -> Option<lycoris_audio::device::ListenerControl> {
        self.primary.listener_control()
    }

    fn advance(&mut self) {
        self.primary.advance();
        for follower in self.followers.iter_mut().flatten() {
            follower.session.advance();
        }
    }
    fn generation(&self) -> u64 {
        self.primary.generation()
    }
    fn cursor(&self) -> u64 {
        self.primary.cursor()
    }
    fn consumed_timeline_sample(&self) -> u64 {
        self.primary.consumed_timeline_sample()
    }
    fn submit(&mut self, generation: u64, block: &[StereoFrame]) -> io::Result<SinkSubmit> {
        self.primary.submit(generation, block)
    }
    // A follower never fails the run: lane 1's token means nothing to it.
    fn submit_secondary(
        &mut self,
        lane: usize,
        _generation: u64,
        block: &[StereoFrame],
    ) -> io::Result<()> {
        if let Some(follower) = self.followers.get_mut(lane).and_then(Option::as_mut) {
            follower.submit(block);
        }
        Ok(())
    }
    fn has_secondary(&self, lane: usize) -> bool {
        self.followers.get(lane).is_some_and(Option::is_some)
    }
    fn start(&mut self) -> io::Result<()> {
        for follower in self.followers.iter_mut().flatten() {
            follower.start();
        }
        if let Err(error) = self.primary.start() {
            self.pause_followers();
            return Err(error);
        }
        Ok(())
    }
    fn pause(&mut self) -> io::Result<()> {
        self.pause_followers();
        self.primary.pause()
    }
    fn finish(&mut self) -> io::Result<bool> {
        for follower in self.followers.iter_mut().flatten() {
            let _ = follower.session.finish();
        }
        self.primary.finish()
    }
    fn drained(&self) -> io::Result<bool> {
        self.primary.drained()
    }
    fn poll_loss(&mut self) -> Option<lycoris_audio::recovery::LossCause> {
        self.primary.poll_loss()
    }
    fn recover(&mut self, cause: lycoris_audio::recovery::LossCause) -> io::Result<SinkGap> {
        self.pause_followers();
        let gap = self.primary.recover(cause)?;
        self.reprime_followers_at(gap.timeline_sample_resumed_at);
        Ok(gap)
    }
    fn reprime_at(&mut self, timeline_sample: u64) -> io::Result<SinkGap> {
        self.pause_followers();
        let gap = self.primary.reprime_at(timeline_sample)?;
        self.reprime_followers_at(gap.timeline_sample_resumed_at);
        Ok(gap)
    }
    fn totals(&self) -> SinkTotals {
        self.primary.totals()
    }
    fn device_rate(&self) -> u32 {
        self.primary.device_rate()
    }
    fn playback_delay_micros(&self) -> u64 {
        self.primary.playback_delay_micros()
    }
    fn describe(&self) -> String {
        let mut text = self.primary.describe();
        for (track, follower) in (2..).zip(&self.followers) {
            if let Some(follower) = follower {
                text.push_str(&format!(" | track {track}: {}", follower.describe()));
            }
        }
        text
    }
    fn take_reports(&mut self) -> Vec<lycoris_audio::sequencer::Diagnostic> {
        self.primary.take_reports()
    }
}

/// Open each recording track's endpoint, or say in one sentence why one
/// stays closed.
fn open_track_devices(
    options: &AudioOptions,
    listener: &lycoris_audio::device::ListenerControl,
    notes: &mut Vec<String>,
) -> [Option<lycoris_audio::recovery::DeviceSession>; RECORDING_LANES] {
    std::array::from_fn(|lane| {
        let track = lane + 2;
        let name = options.track_devices[lane].as_deref()?;
        // Without the track's voices it would carry music alone, and a
        // recorder that captures the whole game hears that music twice.
        if !options
            .recording
            .as_ref()
            .is_some_and(|recording| recording.plans[lane].is_some())
        {
            notes.push(format!(
                "recording track {track} closed: device {name:?} set but its voices are unavailable"
            ));
            return None;
        }
        let config = lycoris_audio::recovery::SessionConfig {
            timeline_rate: 48_000,
            requested_device_rate: options.rate,
            queue_frames: 8_192,
            block_frames: BLOCK_FRAMES,
            timestamp_capacity: 4_096,
            allow_rate_fallback: true,
            mute: false,
            volume: lycoris_audio::recovery::UNITY_VOLUME,
            device_name: Some(std::sync::Arc::from(name)),
            policy: lycoris_audio::recovery::RecoveryPolicy::default(),
        };
        match lycoris_audio::recovery::DeviceSession::open_with_listener(
            config,
            listener.fork_pcm_stage(false),
        ) {
            Ok(session) => {
                notes.push(format!(
                    "recording track {track} opened {name:?}: paired timeline blocks with shared \
                     BGM/SE and its own dialogue; physical endpoint and capture timing are \
                     independent"
                ));
                Some(session)
            }
            Err(error) => {
                notes.push(format!(
                    "recording track {track} could not open {name:?}: {error}"
                ));
                None
            }
        }
    })
}

/// The settings' bus volumes as timeline gains.
#[must_use]
pub fn mix_gains(settings: &crate::config::AudioSettings) -> lycoris_audio::device::MixGains {
    lycoris_audio::device::MixGains {
        music: volume_scale(settings.music_volume),
        effects: volume_scale(settings.effects_volume),
        voices: volume_scale(settings.voice_volume),
    }
}

/// A `0.0..=1.0` slider on [`lycoris_audio::recovery::UNITY_VOLUME`]'s scale.
#[must_use]
pub fn volume_scale(volume: f32) -> u16 {
    if !volume.is_finite() {
        return lycoris_audio::recovery::UNITY_VOLUME;
    }
    let unity = f32::from(lycoris_audio::recovery::UNITY_VOLUME);
    (volume.clamp(0.0, 1.0) * unity).round().clamp(0.0, unity) as u16
}

// ---------------------------------------------------------------------------
// The timeline hook
// ---------------------------------------------------------------------------

/// [`AudioClockHandle`] serves as the picture worker's [`AudioTimeline`]: it
/// publishes `playback_sample`, the consumed sample less the device's predicted
/// output delay. Callback blocks can be shorter than a tick, so the selector
/// reads a position interpolated by [`crate::playback::DevicePositionFilter`]
/// within one callback period of the device's report. The drift figure still
/// reads the raw clock, and nothing audible changes.
///
/// The output latency picture selection follows (three ticks). Wired and
/// built-in outputs report less, so they are unaffected.
const MAX_PICTURE_DELAY_MICROS: u64 = 50_000;

/// The audible sample pictures are selected against: `playback_sample`, the
/// consumed sample less the device's whole output delay, moved forward by
/// the delay past [`MAX_PICTURE_DELAY_MICROS`] and never past `consumed`.
///
/// A Bluetooth route reports 150-250 ms. The picture mailbox lets the
/// simulation run only about eight ticks ahead of the shown picture, so
/// waiting for all of that latency left the audio without host work, and the
/// picture stopped for eight ticks at a time. Past the cap the sound trails
/// the picture instead.
fn selectable_sample(playback: u64, consumed: u64, delay_micros: u64, sample_rate: u32) -> u64 {
    let excess = delay_micros.saturating_sub(MAX_PICTURE_DELAY_MICROS);
    let excess =
        u64::try_from(u128::from(excess) * u128::from(sample_rate) / 1_000_000).unwrap_or(u64::MAX);
    playback.saturating_add(excess).min(consumed.max(playback))
}

#[derive(Clone, Debug)]
pub struct ServiceTimeline {
    origin_frames: u64,
    clock: AudioClockHandle,
    description: String,
    /// The interpolation itself, with its rule and its tests, lives in
    /// `playback.rs` beside the selector that consumes it.
    filter: crate::playback::DevicePositionFilter,
    /// Host grants of a one-resume picture lead, see
    /// [`AudioLane::grant_picture_lead`], and the last one acted on.
    lead_requests: std::sync::Arc<std::sync::atomic::AtomicU64>,
    lead_seen: std::cell::Cell<u64>,
}

/// The largest picture lead a grant opens: 100 ms of output.
const MAX_PICTURE_LEAD_MICROS: u64 = 100_000;

impl ServiceTimeline {
    #[must_use]
    pub fn new(clock: AudioClockHandle, description: String) -> Self {
        Self {
            clock,
            description,
            origin_frames: 0,
            filter: crate::playback::DevicePositionFilter::default(),
            lead_requests: std::sync::Arc::default(),
            lead_seen: std::cell::Cell::new(0),
        }
    }
}

impl AudioTimeline for ServiceTimeline {
    fn position_frames(&self) -> Option<u64> {
        let reading = self.clock.reading();
        if !reading.playing {
            // Not playing is not a position. Selection falls back to the wall
            // clock and says so, and the next play starts a fresh anchor.
            self.filter.reset();
            return None;
        }
        // One callback in timeline frames. `uncertainty_frames` is exactly that
        // plus one block (`playback_service.rs`'s `publish_clock`), so the tread
        // is the device's own figure and not a constant invented here. A sink
        // that reports no callback period brackets to zero width, which is the
        // behaviour before the filter existed.
        let callback = reading
            .uncertainty_frames
            .saturating_sub(BLOCK_FRAMES as u64);
        let audible = selectable_sample(
            reading.playback_sample,
            reading.consumed_sample,
            reading.playback_delay_micros,
            reading.sample_rate,
        );
        let now = std::time::Instant::now();
        let requested = self
            .lead_requests
            .load(std::sync::atomic::Ordering::Acquire);
        if requested != self.lead_seen.get() {
            self.lead_seen.set(requested);
            // What the audible clock must play out before it moves again:
            // the queued output plus the device's own (capped) delay.
            let frames = |micros: u64| {
                u64::try_from(u128::from(micros) * u128::from(reading.sample_rate) / 1_000_000)
                    .unwrap_or(u64::MAX)
            };
            let tail = reading
                .lead_frames
                .saturating_add(frames(
                    reading.playback_delay_micros.min(MAX_PICTURE_DELAY_MICROS),
                ))
                .min(frames(MAX_PICTURE_LEAD_MICROS));
            self.filter.begin_lead(tail, now);
        }
        Some(
            self.filter
                .position(audible, callback, reading.sample_rate, now)
                .saturating_sub(self.origin_frames),
        )
    }
    fn sample_rate(&self) -> u32 {
        self.clock.sample_rate()
    }
    fn describe(&self) -> String {
        self.description.clone()
    }
}

// ---------------------------------------------------------------------------
// The lane
// ---------------------------------------------------------------------------

/// One reading of the audio clock against the simulation's own tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioSample {
    /// The tick the simulation has executed through.
    pub simulation_tick: u64,
    /// The tick the audio clock says is audible now.
    pub audio_tick: u64,
    /// `audio_tick + fraction - simulation_tick`. Negative is the normal case:
    /// the listener is behind the simulation by the service's priming lead.
    pub drift_ticks: f64,
    pub lead_frames: u64,
    pub uncertainty_frames: u64,
    pub playing: bool,
}

/// One post-present reading of the picture against the endpoint clock.
#[derive(Clone, Copy, Debug)]
pub struct PictureAudioSample {
    pub picture_tick: u64,
    /// Picture tick minus the raw endpoint playback-clock tick, sampled after
    /// the window present call. This is not simulation debt or speaker latency.
    pub phase_ticks: f64,
    pub uncertainty_ticks: f64,
}

/// Everything a report says about the audio lane.
#[derive(Clone, Debug, Default)]
pub struct AudioLaneStatus {
    pub attached: bool,
    /// The audio clock is what picture selection reads.
    pub master: bool,
    pub device: String,
    pub device_rate: u32,
    pub state: String,
    pub muted: bool,
    pub diagnostics: ServiceDiagnostics,
    pub totals: SinkTotals,
    pub publication: PublicationStats,
    pub samples: Vec<AudioSample>,
    pub picture_samples: Vec<PictureAudioSample>,
    pub probe: ProbeOutcome,
    pub assets: AssetFacts,
    pub voices: Vec<VoiceComparison>,
    pub notes: Vec<String>,
}

/// The live audio counters an inspector shows, without the sample history.
#[derive(Clone, Debug, Default)]
pub struct AudioCounters {
    pub attached: bool,
    pub master: bool,
    pub muted: bool,
    pub device: String,
    pub device_rate: u32,
    pub state: String,
    pub diagnostics: ServiceDiagnostics,
    /// Routing decisions after the event mixer, separate from service and
    /// endpoint counters.
    pub media: MediaOutputCounters,
    /// The newest reading of the audio clock against the executed tick.
    pub drift_ticks: Option<f64>,
}

impl AudioCounters {
    /// The one line the Cutscenes/Audio inspector shows for the four separate
    /// counters.
    #[must_use]
    pub fn summary(&self) -> String {
        if !self.attached {
            return "audio: not attached to this run".to_owned();
        }
        format!(
            "late se/bgm/voice {}/{}/{} · starvation {} BGM frame(s) and {} producer stall(s) ·              device underruns {} frame(s) in {} chunk(s) · gaps {} ({} frames) · assets {} loaded,              {} late, {} unavailable, {} refused · shared {:?}, event output/mixed under movie {}/{} frames",
            self.diagnostics.late_se,
            self.diagnostics.late_bgm,
            self.diagnostics.late_voice,
            self.diagnostics.starvation_frames_bgm,
            self.diagnostics.producer_stalls,
            self.diagnostics.device_underrun_frames,
            self.diagnostics.device_underrun_chunks,
            self.diagnostics.device_gaps,
            self.diagnostics.device_gap_frames,
            self.diagnostics.assets_loaded,
            self.diagnostics.assets_late,
            self.diagnostics.assets_unavailable,
            self.diagnostics.assets_refused,
            self.media.selector,
            self.media.event_frames_submitted,
            self.media.event_frames_mixed,
        )
    }
}

/// The session's hold against the service's played span, for one voiced page.
///
/// The session holds the page for the body's own length in Runs; the service
/// plays that same body on its own voice channel. The two are
/// measured independently — one from `EventAssets::voice_length`, the other
/// from the ticks whose rendered block carried voice energy — so agreement is a
/// result and disagreement is a reportable defect, never a rounding note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceComparison {
    pub tick: u64,
    pub alias: u32,
    /// `VoiceLength::ticks()`: the body's length in Runs, rounded **up**,
    /// which is what the session holds the page for.
    pub session_hold_ticks: u64,
    /// First and last tick whose submitted block carried voice energy.
    pub service_first_tick: u64,
    pub service_last_tick: u64,
    /// `last - first + 1`: the span the voice occupied, gaps included.
    pub service_span_ticks: u64,
    /// Ticks inside that span that actually carried energy. A span longer than
    /// this is a **gap**, which is a different fault from a short tail, so the
    /// two are counted separately rather than merged into one number.
    pub service_voiced_ticks: u64,
    /// True when the service rendered no voice at all for this request.
    pub silent: bool,
}

impl VoiceComparison {
    /// The two agree when the played span is the held span with no gap in it.
    /// A body one Run longer or shorter is still a disagreement and is
    /// reported as one.
    #[must_use]
    pub fn agrees(&self) -> bool {
        !self.silent
            && self.session_hold_ticks == self.service_span_ticks
            && self.service_voiced_ticks == self.service_span_ticks
    }
}

fn transition_tick_origin(last: Option<u64>, first_local: u64) -> io::Result<u64> {
    match last {
        None => Ok(0),
        Some(tick) => tick
            .checked_add(1)
            .and_then(|next| next.checked_sub(first_local))
            .ok_or_else(|| io::Error::other("audio clock origin overflow")),
    }
}

/// The attached audio service, or a stated reason there is none.
pub struct AudioLane {
    retained_title_sound: Option<crate::bgm_bridge::RetainedTitleSound>,
    tick_origin: u64,
    service: Option<AudioPlaybackService>,
    sender: Option<SessionPublicationSender>,
    link: Option<PublicationLink>,
    clock: Option<AudioClockHandle>,
    device: String,
    device_rate: u32,
    master: bool,
    muted: bool,
    media_output: MediaOutputClient,
    media_baseline: MediaOutputCounters,
    probe: ProbeOutcome,
    assets: AssetFacts,
    /// The thread that reads an asset when the script asks for it.
    loader: Option<AssetLoader>,
    /// The primary speech source the loader reads: the one captured at
    /// attach, then each live [`Self::switch_primary_voice_source`].
    primary_voice_source: Option<PathBuf>,
    primary_voice_plan: lycoris_formats::voice_cast::VoicePlan,
    notes: Vec<String>,
    samples: Vec<AudioSample>,
    picture_samples: Vec<PictureAudioSample>,
    /// The finished service report, once the worker has been joined.
    report: Option<ServiceReport>,
    /// Shared with every [`ServiceTimeline`] this lane hands out.
    picture_lead: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl AudioLane {
    /// A lane that attached nothing, with the reason.
    #[must_use]
    pub fn detached(reason: String) -> Self {
        Self {
            retained_title_sound: None,
            tick_origin: 0,
            service: None,
            sender: None,
            link: None,
            clock: None,
            device: "none".to_owned(),
            device_rate: 0,
            master: false,
            muted: false,
            media_output: MediaOutputClient::detached(),
            media_baseline: MediaOutputCounters::default(),
            probe: ProbeOutcome::default(),
            assets: AssetFacts::default(),
            loader: None,
            primary_voice_source: None,
            primary_voice_plan: Default::default(),
            notes: vec![reason],
            samples: Vec::new(),
            picture_samples: Vec::new(),
            report: None,
            picture_lead: std::sync::Arc::default(),
        }
    }

    /// Start the loader, attach to the application-owned endpoint shared with
    /// movie playback, and start the service. Nothing is read here: no session
    /// is replayed and no stream is decoded, so the cost does not scale with
    /// the event's length; the loader answers each residency while the run runs.
    ///
    /// `generation` is the session generation the run starts under, which must
    /// be the token the first publications carry. A detached client creates a
    /// private lifetime anchor for headless tests and command-line runs.
    #[must_use]
    pub fn attach_to_output(
        request: &PlayRequest,
        options: &AudioOptions,
        generation: u64,
        output: MediaOutputClient,
    ) -> Self {
        // This captured source also supplies the game's page waits. A later host
        // preference must not make the listening lane use a different clip;
        // a live change reaches both through `switch_primary_voice_source`.
        let mut options = options.clone();
        options.primary_voice_source = request.primary_voice_source.clone();
        options.primary_voice_plan = request.primary_voice_plan.clone();
        Self::attach_source_to_output(&request.game_path, &options, generation, output)
    }

    /// Attach an application-owned audio producer without creating an engine session.
    pub fn attach_source_to_output(
        game_path: &std::path::Path,
        options: &AudioOptions,
        generation: u64,
        output: MediaOutputClient,
    ) -> Self {
        Self::attach_source_to_output_inner(game_path, options, generation, output, false)
    }

    /// Source-backed menu sounds while preserving a paused caller's complete
    /// event/movie output queue and route identity.
    pub fn attach_menu_source_to_output(
        game_path: &std::path::Path,
        options: &AudioOptions,
        generation: u64,
        output: MediaOutputClient,
    ) -> Self {
        Self::attach_source_to_output_inner(game_path, options, generation, output, true)
    }

    fn attach_source_to_output_inner(
        game_path: &std::path::Path,
        options: &AudioOptions,
        generation: u64,
        output: MediaOutputClient,
        menu: bool,
    ) -> Self {
        if !options.enabled && !options.live_controls {
            return Self::detached(
                "--play-audio off: no audio service was attached, picture selection uses the wall \
                 clock and every audio counter below is absent rather than zero"
                    .to_owned(),
            );
        }
        let mut notes = Vec::new();
        let (delivery, inbox) = asset_channel();
        let loader = match AssetLoader::spawn_with_voice_sources(
            game_path.to_path_buf(),
            options.primary_voice_source.clone(),
            options.primary_voice_plan.clone(),
            options.recording.clone(),
            delivery.clone(),
        ) {
            Ok(loader) => Some(loader),
            Err(error) => {
                notes.push(format!(
                    "audio asset loader thread could not start: {error}"
                ));
                None
            }
        };
        let assets = AudioAssets::default();
        let mut inbox = Some(inbox);
        let config = ServiceConfig {
            block_frames: BLOCK_FRAMES,
            generation,
            // Natural completion closes the source and drains the final PCM;
            // explicit Stop still interrupts immediately through `finish`.
            stop_when_source_finishes: true,
            // Arm the track lanes before any container has arrived, so the
            // first voiced page is not missed while the loader reads.
            voice_lanes: options
                .recording
                .as_ref()
                .map_or([false; RECORDING_LANES], |recording| recording.lanes()),
            // The default keeps playing past a sound this port cannot
            // produce, like the rest of the game.
            ..ServiceConfig::default()
        };
        let output_config = MediaOutputConfig {
            enabled: options.enabled,
            keep_endpoint_open: options.live_controls,
            mute: options.mute,
            output_mode: options.output_mode,
            requested_device_rate: options.rate,
            volume: options.volume,
            mix: options.mix,
            device_name: options.device.as_deref().map(std::sync::Arc::from),
        };
        if let Some(device) = options.device.as_deref() {
            notes.push(format!(
                "audio output device chosen: {device:?} (audio_device / --audio-device)"
            ));
        }
        if let Some(recording) = &options.recording {
            notes.push(format!(
                "recording tracks are on: their other-language dialogue comes from {}. BGM and SE \
                 are rendered once from the game path and shared by every generated mix before \
                 device conversion",
                recording.source.display()
            ));
        }
        let (sender, source, link) = session_publication_channel(generation);
        // The demand is declared on the producer's thread, before the batch
        // whose requests need it is sent, so the hold is in force first.
        let sender = match loader.as_ref() {
            Some(loader) => {
                sender.with_demand(AssetDemandSender::new(loader.demand_sender(), delivery))
            }
            None => sender,
        };
        let output = if output.attached() {
            output
        } else {
            MediaOutput::default().client()
        };
        let track_devices = match output.listener_control() {
            Ok(listener) => open_track_devices(options, &listener, &mut notes),
            Err(error) => {
                notes.push(format!(
                    "recording track listener controls unavailable: {error}"
                ));
                [None, None, None]
            }
        };
        let media_baseline = output.counters();
        let sink = if menu {
            output.menu_event_sink(output_config, generation)
        } else {
            output.event_sink(output_config, generation)
        };
        let (service, describe, rate, master) = match sink {
            Ok((sink, endpoint)) => {
                if let Some(note) = endpoint.note.as_ref() {
                    notes.push(note.clone());
                }
                let describe = endpoint.description;
                let rate = endpoint.device_rate;
                let master = endpoint.audible;
                let mut describe = describe;
                for (track, session) in (2..).zip(&track_devices) {
                    let Some(session) = session else {
                        continue;
                    };
                    notes.push(format!(
                        "track {track} output timing: primary {rate} Hz, track {} Hz; every mix \
                         uses one 48000 Hz timeline. Independent device starts, rate conversion \
                         and virtual-cable/capture buffers can add different delays. No \
                         playback-speed or fixed-offset correction is applied",
                        session.device_rate()
                    ));
                    describe.push_str(&format!(
                        " | track {track}: {} at {} Hz {}",
                        session.device_name().unwrap_or("unknown"),
                        session.device_rate(),
                        session.device_layout()
                    ));
                }
                let sink = TrackSink::new(sink, track_devices);
                match AudioPlaybackService::start_with_inbox(
                    config,
                    assets,
                    inbox.take(),
                    source,
                    sink,
                ) {
                    Ok(service) => (Some(service), describe, rate, master),
                    Err(error) => {
                        notes.push(format!(
                            "audio service could not start on shared output: {error}"
                        ));
                        (None, "none".to_owned(), 0, false)
                    }
                }
            }
            Err(error) => {
                notes.push(format!(
                    "shared media output could not create event route: {error}"
                ));
                (None, "none".to_owned(), 0, false)
            }
        };
        let clock = service.as_ref().map(AudioPlaybackService::clock);
        Self {
            retained_title_sound: None,
            tick_origin: 0,
            service,
            sender: Some(sender),
            link: Some(link),
            clock,
            device: describe,
            device_rate: rate,
            master,
            muted: options.mute,
            media_output: output,
            media_baseline,
            probe: ProbeOutcome::default(),
            assets: AssetFacts::default(),
            loader,
            primary_voice_source: options.primary_voice_source.clone(),
            primary_voice_plan: options.primary_voice_plan.clone(),
            notes,
            samples: Vec::new(),
            picture_samples: Vec::new(),
            report: None,
            picture_lead: std::sync::Arc::default(),
        }
    }

    #[must_use]
    /// True once a service was started, and still true after it has been
    /// joined: the run *had* audio, whatever the worker is doing now.
    pub fn attached(&self) -> bool {
        self.report.is_some() || self.service.is_some()
    }

    /// True when the audio clock is what picture selection reads.
    #[must_use]
    pub fn master(&self) -> bool {
        self.master && self.attached()
    }

    /// An attached endpoint can still be priming; startup needs actual playback.
    pub fn clock_running(&self) -> bool {
        self.clock
            .as_ref()
            .is_some_and(|clock| clock.reading().playing)
    }

    /// Let the picture clock lead the audible clock for one resume, easing
    /// back over a second (`DevicePositionFilter::begin_lead`). The host
    /// grants it when the Camp Config music hold returns to its caller.
    pub fn grant_picture_lead(&self) {
        self.picture_lead
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    /// The hook the picture worker takes, when this lane is the master.
    #[must_use]
    pub fn timeline(&self) -> Option<ServiceTimeline> {
        if !self.master() {
            return None;
        }
        self.clock.clone().map(|clock| {
            let mut timeline = ServiceTimeline::new(clock, self.device.clone());
            timeline.lead_requests = std::sync::Arc::clone(&self.picture_lead);
            timeline.lead_seen =
                std::cell::Cell::new(self.picture_lead.load(std::sync::atomic::Ordering::Acquire));
            timeline.origin_frames = self
                .tick_origin
                .saturating_mul(u64::from(timeline.clock.sample_rate()))
                / u64::from(lycoris_engine::world::audio::ENGINE_TICK_RATE);
            timeline
        })
    }

    /// Producer transition preserves the service, decoder and generation.
    pub fn continue_from_next_tick(&mut self) -> io::Result<()> {
        self.continue_from_local_tick(0)
    }
    pub fn continue_from_local_tick(&mut self, first_local_tick: u64) -> io::Result<()> {
        if let Some(link) = &self.link {
            let stats = link.stats();
            if stats.closed {
                return Err(io::Error::other("audio stream closed"));
            }
            self.tick_origin =
                transition_tick_origin(link.last_submitted_tick(), first_local_tick)?;
            eprintln!(
                "audio.owner transition generation={} next_tick={} consumed={} published={}",
                stats.generation, self.tick_origin, stats.consumed, stats.published
            );
        }
        Ok(())
    }
    pub fn published_bgm_bank(&self) -> io::Result<Option<i32>> {
        let snapshot = self
            .link
            .as_ref()
            .map(|link| link.published_bgm_state())
            .transpose()?
            .flatten();
        if let Some(state) = snapshot {
            eprintln!(
                "audio.owner manager generation={} tick={} bank={} music={:?}",
                state.generation, state.tick, state.bank, state.music
            );
            Ok((state.bank >= 0).then_some(state.bank))
        } else {
            Ok(None)
        }
    }
    pub(crate) fn retained_title_sound(&self) -> Option<crate::bgm_bridge::RetainedTitleSound> {
        self.retained_title_sound.clone()
    }

    pub(crate) fn retain_title_sound(
        &mut self,
        owner: Option<crate::bgm_bridge::RetainedTitleSound>,
    ) {
        self.retained_title_sound = owner;
    }

    /// Give a host menu's own lane the game sound service. False when the
    /// source has none.
    pub(crate) fn start_menu_sound(
        &mut self,
        assets: &mut dyn lycoris_engine::world::EventAssets,
    ) -> io::Result<bool> {
        let Some(port) = assets.bgm_service_port()? else {
            return Ok(false);
        };
        let native =
            crate::bgm_bridge::NativeBgm::attach(port, self.sender(), self.control_handle())?;
        self.retained_title_sound = Some(crate::bgm_bridge::RetainedTitleSound::new(native, 0)?);
        Ok(true)
    }

    /// Title/menu records use the retained title owner when this lane came from Reset.
    pub(crate) fn publish_title_sound(
        &self,
        publication: &lycoris_engine::world::audio::AudioPublication,
    ) -> io::Result<()> {
        if let Some(owner) = &self.retained_title_sound {
            owner.publish(publication, None, Vec::new(), Vec::new(), None)
        } else if let Some(sender) = self.sender() {
            sender.publish_with_map(publication, None)
        } else {
            Ok(())
        }
    }

    pub(crate) fn set_title_sound_paused(&self, paused: bool) -> io::Result<()> {
        if let Some(owner) = &self.retained_title_sound {
            owner.set_paused(paused)?;
        }
        if let Some(control) = self.control_handle() {
            if paused {
                control.pause();
            } else {
                control.resume();
            }
        }
        Ok(())
    }

    fn stop_retained_title_sound(&mut self) {
        if let Some(owner) = self.retained_title_sound.take()
            && let Err(error) = owner.stop()
        {
            self.notes.push(format!("title sound stop failed: {error}"));
        }
    }

    /// An actual application-owned title Run after script EOF still runs sound.
    pub fn publish_host_tick(&mut self) -> io::Result<()> {
        if let Some(owner) = &self.retained_title_sound {
            return owner.publish(
                &lycoris_engine::world::audio::AudioPublication {
                    sync: 1.0,
                    ..Default::default()
                },
                None,
                Vec::new(),
                Vec::new(),
                None,
            );
        }
        let (Some(sender), Some(link)) = (&self.sender, &self.link) else {
            return Ok(());
        };
        let tick = match link.last_submitted_tick() {
            Some(tick) => tick
                .checked_add(1)
                .ok_or_else(|| io::Error::other("host sound tick overflow"))?,
            None => 0,
        };
        sender.publish_with_map(
            &lycoris_engine::world::audio::AudioPublication {
                tick,
                generation: link.generation(),
                sync: 1.0,
                ..Default::default()
            },
            None,
        )
    }
    pub fn has_foreign_history(&self) -> bool {
        self.tick_origin != 0
    }

    /// The publishing half, handed to the simulation worker.
    #[must_use]
    pub fn sender(&self) -> Option<SessionPublicationSender> {
        self.sender
            .clone()
            .map(|sender| sender.with_tick_origin(self.tick_origin))
    }

    /// The control half, handed to the simulation worker beside the sender.
    #[must_use]
    pub fn control_handle(&self) -> Option<AudioControl> {
        Some(AudioControl {
            link: self.link.clone()?,
            control: self.service.as_ref().map(AudioPlaybackService::control)?,
            tick_origin: self.tick_origin,
        })
    }

    /// Speak every page declared from now on from `path` — `None` is the
    /// game's own source — without restarting the session.
    ///
    /// The loader is switched before the declarations are forgotten, so a page
    /// made fresh again can only reach a loader that has the new source, and
    /// the loader holds back a spoken body it read from the old one. The fresh
    /// declaration's `Pending` retires the old body at the service; a voice
    /// already started plays out. Music, effects and the second voice lane are
    /// untouched. A lane without a loader or sender only records the choice.
    pub fn switch_primary_voice_source(
        &mut self,
        path: Option<PathBuf>,
        plan: lycoris_formats::voice_cast::VoicePlan,
    ) {
        if self.primary_voice_source == path && self.primary_voice_plan == plan {
            return;
        }
        if let Some(loader) = self.loader.as_ref() {
            loader.switch_primary_voice_source(path.clone(), plan.clone());
        }
        if let Some(sender) = self.sender.as_ref() {
            sender.forget_voice_declarations();
        }
        self.primary_voice_source = path;
        self.primary_voice_plan = plan;
    }

    /// Sample the audio clock against the simulation's executed tick.
    ///
    /// Called once per presented frame by the runtime. Bounded, like every
    /// other diagnostic buffer here.
    pub fn sample(&mut self, simulation_tick: u64) {
        let Some(clock) = self.clock.as_ref() else {
            return;
        };
        if self.samples.len() >= MAX_SAMPLES {
            return;
        }
        let reading = clock.reading();
        let local_tick = reading.tick.saturating_sub(self.tick_origin);
        let audio = local_tick as f64 + f64::from(reading.tick_fraction);
        self.samples.push(AudioSample {
            simulation_tick,
            audio_tick: local_tick,
            drift_ticks: audio - simulation_tick as f64,
            lead_frames: reading.lead_frames,
            uncertainty_frames: reading.uncertainty_frames,
            playing: reading.playing,
        });
    }

    /// Record the picture actually submitted to the window. Redraws sample the
    /// held picture too; a stalled display cannot disappear from this metric.
    pub fn sample_picture(&mut self, picture_tick: u64) {
        if !self.master || self.picture_samples.len() >= MAX_SAMPLES {
            return;
        }
        let Some(reading) = self.clock.as_ref().map(AudioClockHandle::reading) else {
            return;
        };
        if !reading.playing || reading.sample_rate == 0 {
            return;
        }
        self.picture_samples.push(PictureAudioSample {
            picture_tick,
            phase_ticks: picture_tick as f64
                - reading.tick.saturating_sub(self.tick_origin) as f64
                - f64::from(reading.tick_fraction),
            uncertainty_ticks: reading.uncertainty_frames as f64 * 60.0
                / f64::from(reading.sample_rate),
        });
    }

    /// The most recent reading [`Self::sample`] took, for the cadence probe.
    #[must_use]
    pub fn last_sample(&self) -> Option<AudioSample> {
        self.samples.last().copied()
    }

    /// Close this run's publication stream without interrupting queued PCM.
    /// Idempotent; a replacement run owns a different sender and service.
    pub fn complete(&mut self) {
        self.stop_retained_title_sound();
        if let Some(sender) = self.sender.take() {
            sender.close();
        }
    }

    /// Observe the actual menu effects renderer without starting, seeking or
    /// resuming any stream. No attached/working output requires no wait.
    pub(crate) fn effects_complete_after(
        &self,
        tick: u64,
    ) -> io::Result<Option<std::sync::mpsc::Receiver<()>>> {
        let Some(service) = self.service.as_ref() else {
            return Ok(None);
        };
        if matches!(
            service.state(),
            ServiceState::Stopped | ServiceState::Failed
        ) {
            return Ok(None);
        }
        let service_tick = tick
            .checked_add(self.tick_origin)
            .ok_or_else(|| io::Error::other("settings effects tick overflow"))?;
        service
            .control()
            .effects_complete_after(service_tick)
            .map(Some)
    }

    #[cfg(test)]
    pub(crate) fn from_test_service(
        service: AudioPlaybackService,
        sender: SessionPublicationSender,
        link: PublicationLink,
    ) -> Self {
        let mut lane = Self::detached("isolated test output".to_owned());
        lane.clock = Some(service.clock());
        lane.service = Some(service);
        lane.sender = Some(sender);
        lane.link = Some(link);
        lane
    }

    #[cfg(test)]
    pub(crate) fn test_service_report(&self) -> Option<&ServiceReport> {
        self.report.as_ref()
    }

    /// Natural EOF has reached the endpoint's predicted final-sample fence,
    /// or the service failed (the final report retains the error).
    #[must_use]
    pub fn is_drained(&self) -> bool {
        self.service.as_ref().is_none_or(|service| {
            matches!(
                service.state(),
                ServiceState::Stopped | ServiceState::Failed
            )
        })
    }

    /// Stop immediately, stop the loader, and collect both reports. Natural
    /// completion calls this only after `is_drained` became true.
    pub fn finish(&mut self) {
        self.stop_retained_title_sound();
        if let Some(sender) = self.sender.take() {
            sender.close();
        }
        if let Some(service) = self.service.take() {
            if !matches!(
                service.state(),
                ServiceState::Stopped | ServiceState::Failed
            ) && let Err(error) = service.stop()
            {
                self.notes
                    .push(format!("the audio service refused a stop: {error}"));
            }
            match service.join() {
                Ok(report) => {
                    // Publish the final endpoint description as well: it
                    // contains lane-2 losses/reset failures and any recovered
                    // device rate, rather than only the startup description.
                    self.device.clone_from(&report.device);
                    self.device_rate = report.device_rate;
                    self.notes.extend(
                        report
                            .notes
                            .iter()
                            .map(|note| format!("{}: {}", note.code, note.detail)),
                    );
                    self.report = Some(report);
                }
                Err(error) => self
                    .notes
                    .push(format!("the audio service worker failed: {error}")),
            }
        }
        if let Some(mut loader) = self.loader.take() {
            let report = loader.finish();
            self.probe = report.outcome;
            self.assets = report.facts;
        }
        self.note_residency();
    }

    /// State what lazy residency cost, in one sentence a report carries.
    ///
    /// It is stated whatever the counters read: a zero here is a measurement,
    /// and the absence of the line would not be.
    fn note_residency(&mut self) {
        if !self.attached()
            || self
                .probe
                .notes
                .iter()
                .any(|note| note.starts_with("audio.asset"))
        {
            return;
        }
        let diagnostics = self.report.as_ref().map(|report| report.diagnostics);
        let (late, late_ticks, loaded, unavailable, refused) =
            diagnostics.map_or((0, 0, 0, 0, 0), |value| {
                (
                    value.assets_late,
                    value.assets_late_ticks,
                    value.assets_loaded,
                    value.assets_unavailable,
                    value.assets_refused,
                )
            });
        self.probe.notes.push(format!(
            "audio.asset-late {late} request(s) ran after the tick that asked for them ({late_ticks} \
             Run(s) of displacement in total); the loader delivered {loaded} asset(s), refused \
             {unavailable} by name and {refused} for want of a slot. There is no asset probe: \
             residency is read while the run runs, so startup does not scale with --ticks."
        ));
    }

    /// The counters an inspector shows every painted frame.
    ///
    /// [`Self::status`] clones every retained clock sample — up to 32,768 rows
    /// — because a report reads it once; a live panel must not, so this reads
    /// the service's own atomics and nothing else.
    #[must_use]
    pub fn counters(&self) -> AudioCounters {
        let (state, diagnostics) = match (self.report.as_ref(), self.service.as_ref()) {
            (Some(report), _) => (report.state.label().to_owned(), report.diagnostics),
            (None, Some(service)) => (service.state().label().to_owned(), service.diagnostics()),
            (None, None) => (
                ServiceState::Stopped.label().to_owned(),
                ServiceDiagnostics::default(),
            ),
        };
        AudioCounters {
            attached: self.attached(),
            master: self.master,
            muted: self.muted,
            device: self.device.clone(),
            device_rate: self.device_rate,
            state,
            diagnostics,
            media: self.media_output.counters().since(self.media_baseline),
            drift_ticks: self.samples.last().map(|sample| sample.drift_ticks),
        }
    }

    pub fn status(&self) -> AudioLaneStatus {
        // While the loader is still running its own report is the live one;
        // once it has been joined, `finish` has already stored the final one.
        let (probe, assets) = match self.loader.as_ref() {
            Some(loader) => {
                let report = loader.report();
                (report.outcome, report.facts)
            }
            None => (self.probe.clone(), self.assets.clone()),
        };
        let (state, diagnostics, totals) = match (self.report.as_ref(), self.service.as_ref()) {
            (Some(report), _) => (
                report.state.label().to_owned(),
                report.diagnostics,
                report.totals,
            ),
            (None, Some(service)) => (
                service.state().label().to_owned(),
                service.diagnostics(),
                SinkTotals::default(),
            ),
            (None, None) => (
                ServiceState::Stopped.label().to_owned(),
                ServiceDiagnostics::default(),
                SinkTotals::default(),
            ),
        };
        let mut notes = self.notes.clone();
        if let Some(failure) = self
            .service
            .as_ref()
            .and_then(AudioPlaybackService::failure)
        {
            notes.push(format!(
                "audio playback worker failed ({:?}): {}",
                failure.kind, failure.message,
            ));
        }
        if self.attached() {
            let media = self.media_output.counters().since(self.media_baseline);
            notes.push(format!(
                "shared media output {:?}: event PCM submitted {} frame(s), {} mixed under a movie that owned the endpoint; movie PCM submitted {} frame(s), with {} backpressure retry request(s) and {} stale block(s)",
                media.selector,
                media.event_frames_submitted,
                media.event_frames_mixed,
                media.movie_frames_submitted,
                media.movie_blocks_backpressured,
                media.stale_movie_blocks,
            ));
        }
        AudioLaneStatus {
            attached: self.attached(),
            master: self.master,
            device: self.device.clone(),
            device_rate: self.device_rate,
            state,
            muted: self.muted,
            diagnostics,
            totals,
            publication: self
                .link
                .as_ref()
                .map(PublicationLink::stats)
                .unwrap_or_default(),
            samples: self.samples.clone(),
            picture_samples: self.picture_samples.clone(),
            probe,
            assets,
            voices: self.voice_comparisons(),
            notes,
        }
    }

    /// Pair each probed voice request with the span the service rendered.
    ///
    /// The span is measured from the service's own per-tick records: the run of
    /// ticks carrying voice energy that begins at or after the request. Nothing
    /// is inferred from the body length on this side, which is the whole point
    /// — the two figures have to be able to disagree.
    fn voice_comparisons(&self) -> Vec<VoiceComparison> {
        let Some(report) = self.report.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (index, fact) in self.probe.voices.iter().enumerate() {
            let until = self
                .probe
                .voices
                .get(index + 1)
                .map_or(u64::MAX, |next| next.tick);
            let mut first = None;
            let mut last = 0u64;
            let mut voiced = 0u64;
            for record in &report.ticks {
                if record.silent_replay || record.tick < fact.tick || record.tick >= until {
                    continue;
                }
                if record.voice_rms != 0 {
                    first.get_or_insert(record.tick);
                    last = record.tick;
                    voiced = voiced.saturating_add(1);
                }
            }
            let first = first.unwrap_or(0);
            out.push(VoiceComparison {
                tick: fact.tick,
                alias: fact.alias,
                session_hold_ticks: fact.hold_ticks,
                service_first_tick: first,
                service_last_tick: last,
                service_span_ticks: if voiced == 0 {
                    0
                } else {
                    last.saturating_sub(first).saturating_add(1)
                },
                service_voiced_ticks: voiced,
                silent: voiced == 0,
            });
        }
        out
    }
}

impl Drop for AudioLane {
    fn drop(&mut self) {
        self.finish();
    }
}

/// The simulation worker's handle on the audio service: pause and resume it,
/// hold it for host work, and re-prime it at a restored snapshot's tick.
#[derive(Clone, Debug)]
pub struct AudioControl {
    link: PublicationLink,
    control: lycoris_audio::playback_service::ServiceControl,
    tick_origin: u64,
}

/// A synchronous host-work scope; its flag reaches audio before a blocking Run.
pub struct AudioHostWork {
    control: lycoris_audio::playback_service::ServiceControl,
    retained: bool,
}

/// Camp retains its global music decoder and output while the EE stays paused.
/// Releasing this scope leaves the IOP sounding; the caller's next Run returns
/// the service to EE pacing.
pub(crate) struct SettingsMusicHold {
    control: lycoris_audio::playback_service::ServiceControl,
    baseline: lycoris_audio::playback_service::HostAudioProgress,
}

impl SettingsMusicHold {
    pub(crate) fn progress(&self) -> lycoris_audio::playback_service::HostAudioProgress {
        let current = self.control.host_audio_progress();
        lycoris_audio::playback_service::HostAudioProgress {
            frames: current.frames.saturating_sub(self.baseline.frames),
            music_frames: current
                .music_frames
                .saturating_sub(self.baseline.music_frames),
            music_energy: current
                .music_energy
                .saturating_sub(self.baseline.music_energy),
        }
    }
    pub(crate) fn set_paused(&self, paused: bool) {
        let _ = if paused {
            self.control.pause()
        } else {
            self.control.resume()
        };
    }
}

impl Drop for SettingsMusicHold {
    fn drop(&mut self) {
        // The IOP keeps sounding until the caller's next Run: the held BGM
        // bridge is still producing until then. Pausing the device here left
        // that production undrained across the close/completion round trip
        // and overflowed bounded delivery. The next Run's host-work scope
        // returns the hold to EE pacing.
        let progress = self.progress();
        eprintln!(
            "settings.audio stage=caller-music-return held_frames={} music_frames={} music_energy={}",
            progress.frames, progress.music_frames, progress.music_energy,
        );
    }
}
impl AudioHostWork {
    pub fn retain_for_presentation(&mut self) {
        self.control.set_realtime_host_hold();
        self.retained = true;
    }
}
impl Drop for AudioHostWork {
    fn drop(&mut self) {
        if !self.retained {
            self.control.set_host_hold(false);
        }
    }
}

impl AudioControl {
    /// Re-prime the service at the restored session's `tick` with no history
    /// and return the new request generation the next publications carry.
    ///
    /// `tick` is `PlaybackSession::tick()` after the snapshot was installed.
    /// `native_bgm` is the sound driver's music attachment and consumer cut, if
    /// any; its next batch continues the music from the restored position. The
    /// service is left paused until `resume`. Call this before the restored
    /// session publishes or the music owner delivers a batch. Other sound
    /// playing at the save point is dropped; a legacy BGM restarts from its
    /// beginning (see `PublicationLink::begin_snapshot_generation`).
    pub(crate) fn restore_snapshot(
        &self,
        tick: u64,
        native_bgm: Option<(u64, lycoris_audio::playback_service::BgmConsumerCut)>,
    ) -> io::Result<u64> {
        let service_tick = tick
            .checked_add(self.tick_origin)
            .ok_or_else(|| io::Error::other("audio snapshot restore tick overflow"))?;
        let native_bgm = native_bgm
            .map(|(attachment, mut cut)| {
                cut.ee_tick = cut
                    .ee_tick
                    .checked_add(self.tick_origin)
                    .ok_or_else(|| io::Error::other("restored music tick overflow"))?;
                Ok::<_, io::Error>((attachment, cut))
            })
            .transpose()?;
        // Flush the adapter first and tell the service second, both on this
        // thread, so no batch of the new generation exists before the worker
        // has adopted it.
        let generation = self.link.next_generation();
        if !self
            .link
            .begin_snapshot_generation(generation, service_tick)
        {
            return Err(io::Error::other(
                "audio snapshot restore generation could not advance",
            ));
        }
        wait_service_control(
            self.control
                .restore_snapshot(service_tick, generation, native_bgm)?,
            "audio snapshot restore",
        )?;
        Ok(generation)
    }

    pub(crate) fn bgm_delivery_overrun(
        &self,
    ) -> Option<lycoris_audio::bgm_output::BgmDeliveryOverrun> {
        self.control.bgm_delivery_overrun()
    }

    pub(crate) fn bgm_delivery_paused(&self) -> bool {
        self.control.is_paused()
    }

    pub(crate) fn detach_bgm_delivery(
        &self,
        bgm_attachment: u64,
        mut cut: lycoris_audio::playback_service::BgmConsumerCut,
    ) -> io::Result<std::sync::mpsc::Receiver<io::Result<()>>> {
        cut.ee_tick = cut
            .ee_tick
            .checked_add(self.tick_origin)
            .ok_or_else(|| io::Error::other("music detach tick overflow"))?;
        self.control.detach_bgm_delivery(bgm_attachment, cut)
    }

    /// Reattach physical BGM under the engine's newer delivery epoch.
    pub(crate) fn rebind_bgm_delivery(
        &self,
        bgm_attachment: u64,
        rebind: lycoris_engine::bgm_service::BgmDeliveryRebind,
    ) -> io::Result<std::sync::mpsc::Receiver<io::Result<()>>> {
        let cut = lycoris_audio::playback_service::BgmConsumerCut {
            ee_tick: rebind
                .ee_tick
                .checked_add(self.tick_origin)
                .ok_or_else(|| io::Error::other("music reattach tick overflow"))?,
            service_serial: rebind.service_serial,
            span_serial: rebind.span_serial,
        };
        self.control
            .rebind_bgm_delivery(bgm_attachment, cut, rebind.iop_frame)
    }

    pub(crate) fn settings_music_hold(&self) -> io::Result<SettingsMusicHold> {
        let baseline = self.control.host_audio_progress();
        self.control.set_host_hold(true);
        if let Err(error) = self.control.resume() {
            self.control.set_host_hold(false);
            return Err(error);
        }
        Ok(SettingsMusicHold {
            control: self.control.clone(),
            baseline,
        })
    }
    /// A reached audio consumer gap reported before its PCM block was submitted.
    pub fn unsupported(&self) -> Option<lycoris_audio::timeline::UnsupportedAudioEffect> {
        self.control.unsupported()
    }
    pub(crate) fn retain_host_work(
        &self,
    ) -> io::Result<lycoris_audio::playback_service::RetainedHostWork> {
        self.control.retain_realtime_host_work()
    }

    pub fn host_work(&self) -> AudioHostWork {
        self.control.set_realtime_host_hold();
        AudioHostWork {
            control: self.control.clone(),
            retained: false,
        }
    }
    /// Camp's settings Pause: keep the IOP sounding into the music hold
    /// instead of pausing the device between the two (audible hitch).
    pub(crate) fn hold_for_host(&self) {
        self.control.set_host_hold(true);
    }
    pub fn finish_host_work(&self) {
        self.control.set_host_hold(false);
    }
    /// PCM rendered so far while the host held an EE boundary.
    pub fn host_audio_progress(&self) -> lycoris_audio::playback_service::HostAudioProgress {
        self.control.host_audio_progress()
    }
    pub fn pause(&self) {
        let _ = self.control.pause();
    }

    pub fn resume(&self) {
        let _ = self.control.resume();
    }
}

fn wait_service_control(
    completion: std::sync::mpsc::Receiver<io::Result<()>>,
    what: &str,
) -> io::Result<()> {
    completion
        .recv_timeout(std::time::Duration::from_secs(10))
        .map_err(|error| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{what} did not finish: {error}"),
            )
        })?
}

#[cfg(test)]
#[path = "../tests/unit/audio_lane/option_tests.rs"]
mod option_tests;

#[cfg(test)]
#[path = "../tests/unit/audio_lane/tests.rs"]
mod tests;
