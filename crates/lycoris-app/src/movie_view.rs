//! Movie catalog, bounded stream inspection, and shared-service playback.
//! Availability and metadata come from the source bytes; source identity is
//! informational and does not determine whether a movie can be decoded.

use crate::{
    catalog::SourceIdentity,
    config::{AppSettings, MovieDecoderSetting},
    movie_service::{
        BackendDiagnostics, ExternalMpeg2Backend, Histogram, MovieOwner, MoviePhase, MovieService,
        MovieStartRequest, MovieStatus, MovieVideoFrame, PathMovieSource,
    },
};
use egui::{Color32, Ui};

/// Two bounded files beside game settings keep remote audio evidence available
/// without a console. Diagnostic I/O never changes playback state.
fn movie_diagnostic(message: String) {
    use std::{fs, io::Write, sync::OnceLock};
    static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    eprintln!("{message}");
    let Ok(_guard) = LOG_LOCK.get_or_init(|| Mutex::new(())).lock() else {
        return;
    };
    let Some(dir) = crate::config::config_dir() else {
        return;
    };
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("movie-audio.log");
    const LIMIT: u64 = 1_048_576;
    let clean: String = message
        .chars()
        .take(4_096)
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect();
    if fs::metadata(&path).is_ok_and(|meta| meta.len() + clean.len() as u64 + 64 > LIMIT) {
        let previous = dir.join("movie-audio.previous.log");
        if previous.exists() && fs::remove_file(&previous).is_err() {
            return;
        }
        if fs::rename(&path, previous).is_err() {
            return;
        }
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_secs());
        let _ = writeln!(file, "unix={seconds} pid={} {clean}", std::process::id());
    }
}
use lycoris_formats::{
    revision::SourceRevision,
    source::{AssetSource, DEFAULT_READ_LIMIT, open_source},
};
use lycoris_movie::{
    AudioPacket, DemuxEvent, FrameRate, MOVIE_CIPHER_KEY, MovieDecryptor, MovieDescriptor,
    MovieSelection, PssDemuxer, resolve_movie,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const METADATA_CHUNK_BYTES: u64 = 64 * 1024;
/// The retail corpus exposes sequence and private-audio headers in the first
/// 2 MiB. This is a browser policy and is reported in an incomplete result;
/// it is not described as an engine limit.
const METADATA_SCAN_BYTES: u64 = 2 * 1024 * 1024;
const UPDATE_DEPTH: usize = 2;
const SCRIPT_MOVIE_DEPTH: usize = 64;

/// One decoded picture and the decoder position that produced it. Persisting
/// this bounded RGBA leaf makes a loaded paused movie pixel-exact while the
/// cold decoder restarts at the same 90 kHz timestamp.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MovieFrameMediaState {
    pub index: u64,
    pub pts_90khz: u64,
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}

impl MovieFrameMediaState {
    fn validate(&self) -> Result<(), String> {
        let expected = usize::from(self.width)
            .checked_mul(usize::from(self.height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| "movie persistence frame size overflow".to_owned())?;
        if self.width == 0 || self.height == 0 || self.rgba.len() != expected {
            return Err(format!(
                "movie persistence frame is {}x{} with {} bytes; expected {expected}",
                self.width,
                self.height,
                self.rgba.len()
            ));
        }
        Ok(())
    }

    fn colour_image(&self) -> Result<egui::ColorImage, String> {
        self.validate()?;
        let pixels = self
            .rgba
            .chunks_exact(4)
            .map(|rgba| egui::Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3]))
            .collect();
        Ok(egui::ColorImage::new(
            [usize::from(self.width), usize::from(self.height)],
            pixels,
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum MovieMediaOwner {
    Manual,
    Script {
        session_generation: u64,
        request_serial: u64,
    },
}

impl From<MovieOwner> for MovieMediaOwner {
    fn from(owner: MovieOwner) -> Self {
        match owner {
            MovieOwner::Manual => Self::Manual,
            MovieOwner::Script(token) => Self::Script {
                session_generation: token.session_generation,
                request_serial: token.request_serial,
            },
        }
    }
}

impl From<MovieMediaOwner> for MovieOwner {
    fn from(owner: MovieMediaOwner) -> Self {
        match owner {
            MovieMediaOwner::Manual => Self::Manual,
            MovieMediaOwner::Script {
                session_generation,
                request_serial,
            } => Self::Script(crate::movie_service::ScriptOwnerToken {
                session_generation,
                request_serial,
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum MovieMediaPhase {
    Starting,
    Playing,
    Paused,
    Draining,
    Completed,
}

impl MovieMediaPhase {
    fn from_runtime(phase: MoviePhase) -> Option<Self> {
        match phase {
            MoviePhase::Starting => Some(Self::Starting),
            MoviePhase::Playing => Some(Self::Playing),
            MoviePhase::Paused => Some(Self::Paused),
            MoviePhase::Draining => Some(Self::Draining),
            MoviePhase::Completed => Some(Self::Completed),
            MoviePhase::Idle | MoviePhase::Failed | MoviePhase::Stopped => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MovieFrameLawState {
    centre_x_bits: u32,
    centre_y_bits: u32,
    scale_x_bits: u32,
    scale_y_bits: u32,
    widescreen: bool,
}

impl From<MovieFrameLaw> for MovieFrameLawState {
    fn from(law: MovieFrameLaw) -> Self {
        Self {
            centre_x_bits: law.centre_x.to_bits(),
            centre_y_bits: law.centre_y.to_bits(),
            scale_x_bits: law.scale_x.to_bits(),
            scale_y_bits: law.scale_y.to_bits(),
            widescreen: law.widescreen,
        }
    }
}

impl From<MovieFrameLawState> for MovieFrameLaw {
    fn from(law: MovieFrameLawState) -> Self {
        Self {
            centre_x: f32::from_bits(law.centre_x_bits),
            centre_y: f32::from_bits(law.centre_y_bits),
            scale_x: f32::from_bits(law.scale_x_bits),
            scale_y: f32::from_bits(law.scale_y_bits),
            widescreen: law.widescreen,
        }
    }
}

/// Bounded movie state stored in a lycostate. Decoder queues and worker graphs
/// are intentionally absent; load starts a fresh decoder at frame.pts_90khz.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MovieMediaState {
    pub schema: u32,
    pub movie_id: u16,
    pub owner: MovieMediaOwner,
    pub phase: MovieMediaPhase,
    pub frame_law: MovieFrameLawState,
    pub fullscreen: bool,
    pub script_presented: u32,
    pub frame: MovieFrameMediaState,
}

impl MovieMediaState {
    const SCHEMA: u32 = 1;

    fn validate(&self) -> Result<(), String> {
        if self.schema != Self::SCHEMA {
            return Err(format!(
                "unsupported movie media schema {}; expected {}",
                self.schema,
                Self::SCHEMA
            ));
        }
        if self.movie_id == 0 {
            return Err("movie media cannot restore no-op movie zero".to_owned());
        }
        self.frame.validate()
    }
}

const MOVIE_TARGET: [f32; 2] = [576.0, 416.0];
const GS_CENTRE: f32 = 2048.0;
const WIDE_SCALE_X: f32 = f32::from_bits(0x3f64_12af);
const WIDE_SCALE_Y: f32 = f32::from_bits(0x3f92_b6af);
const WIDE_Y_BIAS: f32 = 8.0;

const MOVIE_STRIP_CORRECTION_HALF: [f32; 20] = [
    f32::from_bits(0x3fae_147b),
    f32::from_bits(0x3fa8_51ec),
    f32::from_bits(0x3fa2_8f5c),
    f32::from_bits(0x3f9d_70a4),
    f32::from_bits(0x3f99_999a),
    f32::from_bits(0x3f95_c28f),
    f32::from_bits(0x3f91_eb85),
    f32::from_bits(0x3f8f_5c29),
    f32::from_bits(0x3f8c_cccd),
    f32::from_bits(0x3f8a_3d71),
    f32::from_bits(0x3f87_ae14),
    f32::from_bits(0x3f85_1eb8),
    f32::from_bits(0x3f83_d70a),
    f32::from_bits(0x3f82_8f5c),
    f32::from_bits(0x3f81_47ae),
    f32::from_bits(0x3f81_47ae),
    1.0,
    1.0,
    1.0,
    1.0,
];

#[derive(Debug, Clone, Copy, PartialEq)]
struct MovieFrameLaw {
    centre_x: f32,
    centre_y: f32,
    scale_x: f32,
    scale_y: f32,
    widescreen: bool,
}

impl MovieFrameLaw {
    fn from_play(play: lycoris_engine::movie::MoviePlayRequest) -> Self {
        Self {
            centre_x: play.x as f32,
            centre_y: play.y as f32,
            scale_x: play.metadata.scale_x,
            scale_y: play.metadata.scale_y,
            widescreen: play.widescreen,
        }
    }

    fn manual(display: lycoris_render::view::DisplayMode) -> Self {
        let metadata = lycoris_engine::movie::MovieMetadata::default();
        Self {
            centre_x: GS_CENTRE,
            centre_y: GS_CENTRE,
            scale_x: metadata.scale_x,
            scale_y: metadata.scale_y,
            widescreen: display == lycoris_render::view::DisplayMode::SixteenNine,
        }
    }

    fn for_display(mut self, display: lycoris_render::view::DisplayMode) -> Self {
        self.widescreen = display == lycoris_render::view::DisplayMode::SixteenNine;
        self
    }
}

impl Default for MovieFrameLaw {
    fn default() -> Self {
        Self::manual(lycoris_render::view::DisplayMode::FourThree)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct MovieStrip {
    /// Normalised rectangle in the console's 576x416 movie target.
    destination: egui::Rect,
    /// Normalised rectangle in the decoded movie texture.
    uv: egui::Rect,
}

fn strip_correction(index: usize) -> f32 {
    if index < MOVIE_STRIP_CORRECTION_HALF.len() {
        MOVIE_STRIP_CORRECTION_HALF[index]
    } else {
        MOVIE_STRIP_CORRECTION_HALF[39_usize.saturating_sub(index)]
    }
}

fn movie_strips(frame: [u32; 2], law: MovieFrameLaw) -> Vec<MovieStrip> {
    let width = frame[0] as f32;
    let height = frame[1] as f32;
    if frame[0] == 0
        || frame[1] == 0
        || !law.scale_x.is_finite()
        || !law.scale_y.is_finite()
        || law.scale_x <= 0.0
        || law.scale_y <= 0.0
    {
        return Vec::new();
    }

    let scale_x = law.scale_x * if law.widescreen { WIDE_SCALE_X } else { 1.0 };
    let scale_y = law.scale_y * if law.widescreen { WIDE_SCALE_Y } else { 1.0 };
    let bias_y = if law.widescreen { WIDE_Y_BIAS } else { 0.0 };
    let target_left = GS_CENTRE - MOVIE_TARGET[0] * 0.5;
    let target_top = GS_CENTRE - MOVIE_TARGET[1] * 0.5;
    let target_right = target_left + MOVIE_TARGET[0];
    let target_bottom = target_top + MOVIE_TARGET[1];
    let picture_left = law.centre_x - width * scale_x * 0.5;
    let picture_top = law.centre_y - height * scale_y * 0.5 + bias_y;
    let picture_bottom = picture_top + height * scale_y;

    // Apply the forty-column correction across the decoded raster. A 640-wide
    // source retains its native sixteen-pixel columns.
    let strip_width = width / 40.0;
    let correction_sum = (0..40_usize).fold(0.0_f32, |sum, index| sum + strip_correction(index));
    let wide_shift = (correction_sum - 40.0) * (strip_width * 0.5);
    let mut correction = if law.widescreen {
        0.5 + wide_shift
    } else {
        0.0
    };
    let mut strip_left = picture_left - correction;
    let clipped_top = picture_top.max(target_top);
    let clipped_bottom = picture_bottom.min(target_bottom);
    if clipped_top >= clipped_bottom {
        return Vec::new();
    }
    let uv_top = (clipped_top - picture_top) / (height * scale_y);
    let uv_bottom = (clipped_bottom - picture_top) / (height * scale_y);
    let mut strips = Vec::with_capacity(40);
    for index in 0..40_usize {
        if law.widescreen {
            correction -= strip_width * (strip_correction(index) - 1.0);
        }
        let strip_right = picture_left + (index + 1) as f32 * strip_width * scale_x - correction;
        let clipped_left = strip_left.max(target_left);
        let clipped_right = strip_right.min(target_right);
        if clipped_left < clipped_right {
            let source_left = index as f32 / 40.0;
            let source_right = (index + 1) as f32 / 40.0;
            let span = strip_right - strip_left;
            let uv_left =
                source_left + (source_right - source_left) * (clipped_left - strip_left) / span;
            let uv_right =
                source_left + (source_right - source_left) * (clipped_right - strip_left) / span;
            strips.push(MovieStrip {
                destination: egui::Rect::from_min_max(
                    egui::pos2(
                        (clipped_left - target_left) / MOVIE_TARGET[0],
                        (clipped_top - target_top) / MOVIE_TARGET[1],
                    ),
                    egui::pos2(
                        (clipped_right - target_left) / MOVIE_TARGET[0],
                        (clipped_bottom - target_top) / MOVIE_TARGET[1],
                    ),
                ),
                uv: egui::Rect::from_min_max(
                    egui::pos2(uv_left, uv_top),
                    egui::pos2(uv_right, uv_bottom),
                ),
            });
        }
        strip_left = strip_right;
    }
    strips
}

/// How the movie picture is being shown.
///
/// The movie has two hosts — its own workspace and an event's fullscreen
/// viewing — and the two used to disagree about both questions below, which is
/// how a script movie ended up uncentred with a diagnostic line printed inside
/// the picture. There is now one answer, decided by the host and passed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieViewMode {
    /// The aspect setting that owns the picture: the Movies workspace's own
    /// 4:3/16:9 selector, or, while an event script owns the service, the
    /// Cutscenes presenter's — the movie and the 3-D picture the event cuts
    /// between must not change shape at the cut.
    pub display: lycoris_render::view::DisplayMode,
    /// Fullscreen viewing: the picture alone, over black, with nothing else
    /// in the panel. Nothing may be drawn but the picture.
    pub picture_only: bool,
}

impl Default for MovieViewMode {
    fn default() -> Self {
        Self {
            display: lycoris_render::view::DisplayMode::FourThree,
            picture_only: false,
        }
    }
}

struct AccuracyMoviePause {
    decoder: Arc<AtomicBool>,
    media: crate::media_output::MediaOutputClient,
    epoch: u64,
}

struct MovieBridgeInner {
    accuracy_halted: AtomicBool,
    accuracy_movie: Mutex<Option<AccuracyMoviePause>>,
    requests_tx: SyncSender<lycoris_engine::movie::MovieRequestRecord>,
    requests_rx: Mutex<Receiver<lycoris_engine::movie::MovieRequestRecord>>,
    pending_requests: AtomicUsize,
    primary_movie_policy: Mutex<crate::audio_language::PrimaryMoviePolicy>,
    feedback_tx: SyncSender<lycoris_engine::movie::MovieFeedback>,
    feedback_rx: Mutex<Receiver<lycoris_engine::movie::MovieFeedback>>,
}

#[derive(Clone)]
pub struct MovieBridge(Arc<MovieBridgeInner>);

impl Default for MovieBridge {
    fn default() -> Self {
        let (requests_tx, requests_rx) = sync_channel(SCRIPT_MOVIE_DEPTH);
        let (feedback_tx, feedback_rx) = sync_channel(SCRIPT_MOVIE_DEPTH);
        Self(Arc::new(MovieBridgeInner {
            accuracy_halted: AtomicBool::new(false),
            accuracy_movie: Mutex::new(None),
            requests_tx,
            requests_rx: Mutex::new(requests_rx),
            pending_requests: AtomicUsize::new(0),
            primary_movie_policy: Mutex::new(Default::default()),
            feedback_tx,
            feedback_rx: Mutex::new(feedback_rx),
        }))
    }
}

impl MovieBridge {
    pub(crate) fn set_primary_movie_policy(
        &self,
        policy: crate::audio_language::PrimaryMoviePolicy,
    ) {
        if let Ok(mut current) = self.0.primary_movie_policy.lock() {
            *current = policy;
        }
    }

    fn primary_movie_policy(&self) -> crate::audio_language::PrimaryMoviePolicy {
        self.0
            .primary_movie_policy
            .lock()
            .map(|policy| *policy)
            .unwrap_or_default()
    }

    /// Called by the simulation worker before publishing an unsupported phase.
    /// The decoder latch and physical movie endpoint are paused in this call.
    pub fn halt_for_accuracy(&self) -> Result<(), String> {
        let guard = self
            .0
            .accuracy_movie
            .lock()
            .map_err(|error| error.to_string())?;
        self.0.accuracy_halted.store(true, Ordering::Release);
        if let Some(movie) = guard.as_ref() {
            movie.decoder.store(true, Ordering::Release);
            movie
                .media
                .pause_movie(movie.epoch)
                .map_err(|error| format!("pause movie audio for accuracy stop: {error}"))?;
        }
        Ok(())
    }

    pub fn accuracy_halted(&self) -> bool {
        self.0.accuracy_halted.load(Ordering::Acquire)
    }

    /// Serializes the last visible frame mutation with the worker's accuracy
    /// stop. Once halt_for_accuracy returns, no later commit can run.
    fn commit_frame_if_running(&self, commit: impl FnOnce()) -> bool {
        let Ok(_guard) = self.0.accuracy_movie.lock() else {
            return false;
        };
        if self.accuracy_halted() {
            return false;
        }
        commit();
        true
    }

    pub fn reset_accuracy_stop(&self) {
        while self.take_request().is_some() {}
        self.0.accuracy_halted.store(false, Ordering::Release);
    }

    fn register_accuracy_movie(
        &self,
        decoder: Arc<AtomicBool>,
        media: crate::media_output::MediaOutputClient,
        epoch: u64,
    ) -> Result<(), String> {
        let mut guard = self
            .0
            .accuracy_movie
            .lock()
            .map_err(|error| error.to_string())?;
        if self.accuracy_halted() {
            decoder.store(true, Ordering::Release);
            media
                .pause_movie(epoch)
                .map_err(|error| format!("pause movie audio for accuracy stop: {error}"))?;
        }
        *guard = Some(AccuracyMoviePause {
            decoder,
            media,
            epoch,
        });
        Ok(())
    }

    fn clear_accuracy_movie(&self) {
        if let Ok(mut guard) = self.0.accuracy_movie.lock() {
            *guard = None;
        }
    }

    pub fn publish(
        &self,
        request: lycoris_engine::movie::MovieRequestRecord,
    ) -> Result<(), String> {
        // Announce before publishing so surface admission cannot miss a
        // queued movie takeover while the host has not yet polled its UI.
        self.0.pending_requests.fetch_add(1, Ordering::Release);
        self.0.requests_tx.try_send(request).map_err(|error| {
            self.0.pending_requests.fetch_sub(1, Ordering::Release);
            match error {
                TrySendError::Full(_) => "script movie request queue is full".to_owned(),
                TrySendError::Disconnected(_) => "script movie host is gone".to_owned(),
            }
        })
    }

    pub fn take_feedback(&self) -> Option<lycoris_engine::movie::MovieFeedback> {
        self.0.feedback_rx.lock().ok()?.try_recv().ok()
    }

    fn take_request(&self) -> Option<lycoris_engine::movie::MovieRequestRecord> {
        let request = self.0.requests_rx.lock().ok()?.try_recv().ok()?;
        self.0.pending_requests.fetch_sub(1, Ordering::Release);
        Some(request)
    }

    fn has_pending_request(&self) -> bool {
        self.0.pending_requests.load(Ordering::Acquire) != 0
    }

    fn feedback(&self, feedback: lycoris_engine::movie::MovieFeedback) -> Result<(), String> {
        self.0
            .feedback_tx
            .try_send(feedback)
            .map_err(|error| match error {
                TrySendError::Full(_) => "script movie feedback queue is full".to_owned(),
                TrySendError::Disconnected(_) => "script movie simulation is gone".to_owned(),
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MovieAvailability {
    Checking,
    Available { bytes: u64 },
    Missing,
    Failed(String),
}

impl MovieAvailability {
    fn label(&self) -> String {
        match self {
            Self::Checking => "checking…".to_owned(),
            Self::Available { bytes: 0 } | Self::Missing => "unavailable".to_owned(),
            Self::Available { bytes } => format!("{} · available", format_bytes(*bytes)),
            Self::Failed(message) => format!("source error: {message}"),
        }
    }

    fn bytes(&self) -> Option<u64> {
        match self {
            Self::Available { bytes } if *bytes != 0 => Some(*bytes),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MovieAudioKind {
    Pcm,
    Sac,
}

impl MovieAudioKind {
    fn label(self) -> &'static str {
        match self {
            Self::Pcm => "PCM",
            Self::Sac => "SAC",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieMetadata {
    pub width: u16,
    pub height: u16,
    pub aspect_ratio_code: u8,
    pub frame_rate: FrameRate,
    pub audio: MovieAudioKind,
    pub scanned_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MovieMetadataState {
    NotRequested,
    WaitingForCatalog,
    Loading,
    Ready(MovieMetadata),
    Failed(String),
}

impl MovieMetadataState {
    fn summary(&self) -> String {
        match self {
            Self::NotRequested => "select to inspect metadata".to_owned(),
            Self::WaitingForCatalog => "waiting for source catalog…".to_owned(),
            Self::Loading => "reading bounded decrypted metadata…".to_owned(),
            Self::Ready(metadata) => format!(
                "{}×{} · {} · {}",
                metadata.width,
                metadata.height,
                frame_rate_label(metadata.frame_rate),
                metadata.audio.label()
            ),
            Self::Failed(message) => format!("metadata error: {message}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MovieRow {
    pub descriptor: MovieDescriptor,
    pub availability: MovieAvailability,
    pub metadata: MovieMetadataState,
}

impl MovieRow {
    fn search_text(&self) -> String {
        format!(
            "movie {} toc {} disk {} {} {}",
            self.descriptor.movie_id,
            self.descriptor.disk_index.0,
            self.descriptor.disk_index.0,
            self.availability.label(),
            self.metadata.summary(),
        )
        .to_ascii_lowercase()
    }
}

#[derive(Debug)]
struct CatalogResult {
    revision: SourceRevision,
    identity: Result<SourceIdentity, String>,
    rows: Vec<(u16, MovieAvailability)>,
}

#[derive(Debug)]
enum LoaderUpdate {
    Catalog(Result<CatalogResult, String>),
    Metadata {
        movie_id: u16,
        result: Result<MovieMetadata, String>,
    },
}

struct LoaderTask {
    cancel: Arc<AtomicBool>,
    updates: Receiver<LoaderUpdate>,
    thread: Option<JoinHandle<()>>,
    label: &'static str,
}

impl LoaderTask {
    fn cancel_and_join(&mut self) {
        self.cancel.store(true, Ordering::Release);
        // A worker publishes at most one result into a two-entry channel, so
        // joining cannot wait behind UI consumption. A read is at most
        // METADATA_CHUNK_BYTES before the worker observes cancellation again.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for LoaderTask {
    fn drop(&mut self) {
        self.cancel_and_join();
    }
}

/// Typed state for the Movies browser, centre, inspector and pending
/// transport. It owns no decoder, audio endpoint or GPU resource.
/// What the UI pass did with a playing movie.
///
/// Presentation counters distinguish a slow decoder from a slow presenter:
/// how often the UI pass ran, how often a picture reached the texture, and
/// the time each presentation stage took.
#[derive(Debug, Default)]
pub struct PresentStats {
    /// Interval between UI passes while a movie was active. This is the rate
    /// at which the movie can be presented at all.
    pub pass_interval: Histogram,
    /// Interval between pictures that reached the texture.
    pub present_interval: Histogram,
    /// Colour conversion on the UI thread.
    pub convert: Histogram,
    /// `TextureHandle::set` for one converted picture.
    pub upload: Histogram,
    /// The whole movie part of one UI pass.
    pub poll: Histogram,
    pub passes: u64,
    /// Ready pictures discarded because a newer one was already due. Non-zero
    /// only when the UI pass rate fell below the movie's own rate.
    pub dropped: u64,
    /// UI passes that found the ready-picture queue empty.
    pub picture_starved_passes: u64,
    /// UI passes that found the decoded audio-block queue empty.
    pub audio_starved_passes: u64,
    pub audio_blocks_submitted: u64,
    pub audio_backpressure: u64,
}

impl PresentStats {
    fn reset(&mut self) {
        *self = Self::default();
    }
}

pub struct MovieWorkspace {
    source: Option<PathBuf>,
    rows: Vec<MovieRow>,
    selected: Option<u16>,
    revision: Option<SourceRevision>,
    identity: Option<Result<SourceIdentity, String>>,
    loader: Option<LoaderTask>,
    notice: Option<String>,
    service: MovieService,
    texture: Option<egui::TextureHandle>,
    last_frame: Option<u64>,
    last_picture: Option<MovieFrameMediaState>,
    pending_media_restore: Option<MovieMediaState>,
    restore_picture_pending: bool,
    media_restore_error: Option<String>,
    restored_presented_base: u32,
    /// The shared audio endpoint restarts its sample counter at the saved PTS,
    /// while decoded picture indices remain absolute from movie start.
    restored_frame_index_base: u64,
    last_presented: Option<Instant>,
    decoder_picker: Option<crate::source_picker::SourcePicker>,
    pub fullscreen: bool,
    seek_seconds: f64,
    display: lycoris_render::view::DisplayMode,
    pause_after_frame: bool,
    bridge: MovieBridge,
    script_token: Option<crate::movie_service::ScriptOwnerToken>,
    script_terminal_sent: bool,
    script_natural_end: bool,
    script_output_baseline: Option<crate::media_output::MediaOutputCounters>,
    script_audio_diagnostic_sent: bool,
    painted_picture: std::cell::Cell<Option<(u64, egui::TextureId)>>,
    external_picture_paint_ack: bool,
    script_failure: Option<String>,
    script_presented: u32,
    media: crate::media_output::MediaOutputClient,
    pending_audio: Option<crate::movie_service::MovieAudioBlock>,
    claimed_epoch: Option<u64>,
    finish_sent: bool,
    auto_play: Option<u16>,
    stats: PresentStats,
    last_pass: Option<Instant>,
    /// The endpoint the movie's audio was actually routed to. A movie that
    /// claims the shared output while the event route already holds it
    /// inherits that endpoint, and an endpoint that could not be opened is a
    /// silent modelled sink. Nothing said so before: the claim's answer was
    /// discarded, so "no audio" looked identical to working audio in every
    /// counter the report printed.
    audio_endpoint: Option<crate::media_output::MediaEndpoint>,
    /// The movie clock this pass's picture eligibility is read from. See
    /// [`MovieClockFilter`].
    clock_filter: MovieClockFilter,
    /// The manager row, signed placement and latched widescreen bit for the
    /// current movie. The decode service needs only an ID, but presentation
    /// needs the rest of the already-decoded `MoviePlayRequest`.
    frame_law: MovieFrameLaw,
}

impl Default for MovieWorkspace {
    fn default() -> Self {
        Self {
            source: None,
            rows: installed_rows(),
            selected: None,
            revision: None,
            identity: None,
            loader: None,
            notice: None,
            service: MovieService::new(),
            texture: None,
            last_frame: None,
            last_picture: None,
            pending_media_restore: None,
            restore_picture_pending: false,
            media_restore_error: None,
            restored_presented_base: 0,
            restored_frame_index_base: 0,
            last_presented: None,
            decoder_picker: None,
            fullscreen: false,
            seek_seconds: 0.0,
            display: lycoris_render::view::DisplayMode::FourThree,
            pause_after_frame: false,
            bridge: MovieBridge::default(),
            script_token: None,
            script_terminal_sent: false,
            script_natural_end: false,
            script_output_baseline: None,
            script_audio_diagnostic_sent: false,
            painted_picture: std::cell::Cell::new(None),
            external_picture_paint_ack: false,
            script_failure: None,
            script_presented: 0,
            media: crate::media_output::MediaOutputClient::detached(),
            pending_audio: None,
            claimed_epoch: None,
            finish_sent: false,
            auto_play: None,
            stats: PresentStats::default(),
            last_pass: None,
            audio_endpoint: None,
            clock_filter: MovieClockFilter::default(),
            frame_law: MovieFrameLaw::default(),
        }
    }
}

impl MovieWorkspace {
    pub fn bridge(&self) -> MovieBridge {
        self.bridge.clone()
    }

    pub fn set_media_output(&mut self, media: crate::media_output::MediaOutputClient) {
        self.media = media;
    }

    /// Pause movie decode and audio at the same save boundary, then return the
    /// exact picture currently displayed and the decoder target that owns it.
    /// An active movie without a presented picture returns an error so the
    /// lycostate coordinator can wait instead of saving a fabricated frame.
    pub(crate) fn capture_media_state(&mut self) -> Result<Option<MovieMediaState>, String> {
        if self.script_token.is_some() && self.script_terminal_sent {
            return Ok(None);
        }
        let status = self.service.status();
        let Some(phase) = MovieMediaPhase::from_runtime(status.phase) else {
            return Ok(None);
        };
        let Some(movie_id) = status.movie_id else {
            return Ok(None);
        };
        let owner = status
            .owner
            .ok_or_else(|| "active movie has no playback owner".to_owned())?;
        let frame = self
            .last_picture
            .clone()
            .ok_or_else(|| format!("movie {movie_id} has no presented picture to save yet"))?;
        frame.validate()?;
        self.service.pause();
        if let Some(epoch) = self.claimed_epoch {
            self.media
                .pause_movie(epoch)
                .map_err(|error| format!("pause movie audio for lycostate: {error}"))?;
        }
        Ok(Some(MovieMediaState {
            schema: MovieMediaState::SCHEMA,
            movie_id,
            owner: owner.into(),
            phase,
            frame_law: self.frame_law.into(),
            fullscreen: self.fullscreen,
            script_presented: self.script_presented,
            frame,
        }))
    }

    /// Stage media before restoring a cold simulation. The movie is not
    /// started here because the caller may still need to attach its source.
    pub(crate) fn stage_media_restore(
        &mut self,
        state: Option<MovieMediaState>,
    ) -> Result<(), String> {
        if let Some(state) = state.as_ref() {
            state.validate()?;
        }
        self.pending_media_restore = state;
        self.restore_picture_pending = false;
        self.media_restore_error = None;
        Ok(())
    }

    pub(crate) fn begin_staged_media_restore(
        &mut self,
        settings: &AppSettings,
    ) -> Result<bool, String> {
        let Some(state) = self.pending_media_restore.clone() else {
            return Ok(false);
        };
        state.validate()?;
        let source = self
            .source
            .clone()
            .ok_or_else(|| "movie source is not attached".to_owned())?;
        let backend = configured_backend(&settings.movie_decoder)?;
        if self.movie_active() {
            self.stop_movie();
        }
        let mut request = MovieStartRequest::new(
            state.owner.into(),
            state.movie_id,
            Arc::new(
                PathMovieSource::new(source).with_sac_table_files(settings.audio.tables.clone()),
            ),
            backend,
        );
        request.seek_target = Some(lycoris_movie::Timestamp90Khz(state.frame.pts_90khz));
        let epoch = self
            .service
            .start(request)
            .map_err(|error| format!("restore movie {}: {error}", state.movie_id))?;
        let endpoint = match self.media.claim_movie(epoch, &settings.audio) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                self.service.stop();
                return Err(format!("restore movie audio: {error}"));
            }
        };
        self.note_audio_endpoint(endpoint);
        self.service.pause();
        if let Err(error) = self.media.pause_movie(epoch) {
            self.service.stop();
            let _ = self.media.release_movie(epoch);
            return Err(format!("pause restored movie audio: {error}"));
        }
        self.claimed_epoch = Some(epoch);
        self.finish_sent = false;
        self.pending_audio = None;
        self.frame_law = state.frame_law.into();
        self.display = if self.frame_law.widescreen {
            lycoris_render::view::DisplayMode::SixteenNine
        } else {
            lycoris_render::view::DisplayMode::FourThree
        };
        self.fullscreen = state.fullscreen;
        self.last_frame = Some(state.frame.index);
        self.last_picture = Some(state.frame.clone());
        self.last_presented = None;
        self.texture = None;
        self.painted_picture.set(None);
        self.restore_picture_pending = true;
        self.restored_presented_base = state.script_presented;
        self.restored_frame_index_base = state.frame.index;
        self.script_presented = state.script_presented;
        self.script_token = match state.owner {
            MovieMediaOwner::Manual => None,
            MovieMediaOwner::Script {
                session_generation,
                request_serial,
            } => Some(crate::movie_service::ScriptOwnerToken {
                session_generation,
                request_serial,
            }),
        };
        self.script_terminal_sent = false;
        self.script_natural_end = false;
        self.script_failure = None;
        self.pending_media_restore = None;
        self.stats.reset();
        self.last_pass = None;
        Ok(true)
    }

    /// The load coordinator holds the replayed session until this becomes
    /// false. A staged decoder alone is insufficient: the saved pixels must
    /// also have reached the egui texture used by the movie paint.
    pub(crate) fn media_restore_pending(&self) -> bool {
        self.pending_media_restore.is_some() || self.restore_picture_pending
    }

    pub(crate) fn take_media_restore_error(&mut self) -> Option<String> {
        self.media_restore_error.take()
    }

    pub fn request_auto_play(&mut self, movie_id: u16) {
        self.auto_play = Some(movie_id);
    }

    pub fn poll_auto_play(&mut self, settings: &AppSettings) {
        let Some(movie_id) = self.auto_play else {
            return;
        };
        if self.loader.is_some() {
            return;
        }
        self.select(movie_id);
        self.auto_play = None;
        self.start_manual(settings);
    }
    pub fn attach_source(&mut self, path: PathBuf) {
        self.stop_movie();
        self.script_token = None;
        self.cancel();
        self.source = Some(path.clone());
        self.rows = installed_rows();
        self.selected = None;
        self.revision = None;
        self.identity = None;
        self.notice = None;
        self.loader = spawn_catalog(path)
            .map_err(|error| {
                self.notice = Some(error);
            })
            .ok();
    }

    pub fn busy(&self) -> bool {
        self.loader.is_some()
    }

    pub fn movie_active(&mut self) -> bool {
        matches!(
            self.service.status().phase,
            MoviePhase::Starting | MoviePhase::Playing | MoviePhase::Paused | MoviePhase::Draining
        )
    }

    pub fn script_movie_active(&mut self) -> bool {
        self.script_token.is_some() && self.movie_active()
    }

    pub fn texture(&self) -> Option<egui::TextureId> {
        self.texture.as_ref().map(egui::TextureHandle::id)
    }

    /// The presented frame's raster size, read from the texture so placement
    /// follows the decoded dimensions.
    pub fn texture_size(&self) -> Option<[u32; 2]> {
        let [width, height] = self.texture.as_ref()?.size();
        Some([width as u32, height as u32])
    }

    /// The Movies workspace's own aspect selector.
    pub fn display_mode(&self) -> lycoris_render::view::DisplayMode {
        self.display
    }

    /// The movie's one status line — the presented frame and the colour
    /// conversion that produced it.
    ///
    /// It used to be drawn by [`Self::central`], inside the picture area, in
    /// every build and in fullscreen viewing. It is a diagnostic, so it now
    /// goes where every other diagnostic goes: the side HUD in a release
    /// build, the Movies inspector in a debug one, and the run log through
    /// [`crate::hud::log_line`]. Nothing prints it over the picture.
    pub fn status_line(&self) -> Option<String> {
        let frame = self.last_frame?;
        self.texture.as_ref()?;
        Some(format!(
            "movie frame {frame} · console IPU BT.601 studio-range conversion"
        ))
    }

    pub fn picture_stamp(&self) -> Option<(u64, egui::TextureId)> {
        self.last_frame.zip(self.texture())
    }

    pub fn require_picture_paint_ack(&mut self) {
        self.external_picture_paint_ack = true;
    }

    /// Install the validated policy of the newly attached playback session.
    /// Saving a preference never replaces an active session's movie policy.
    pub fn set_primary_movie_policy(&mut self, policy: crate::audio_language::PrimaryMoviePolicy) {
        self.bridge.set_primary_movie_policy(policy);
    }

    pub fn acknowledge_picture_painted(&self, stamp: (u64, egui::TextureId)) {
        if self.picture_stamp() == Some(stamp) {
            self.painted_picture.set(Some(stamp));
        }
    }

    fn final_picture_painted(&self) -> bool {
        final_picture_painted(self.picture_stamp(), self.painted_picture.get())
    }

    pub fn has_script_owner(&self) -> bool {
        self.script_token.is_some()
    }

    pub fn script_picture_pending_or_owned(&self) -> bool {
        // The script token survives EOF for completion diagnostics. It must
        // not retain the picture after the final paint/audio-drain feedback.
        (self.has_script_owner() && !self.script_terminal_sent) || self.bridge.has_pending_request()
    }

    /// A movie was requested during this session. The service keeps the last
    /// status after a stop, so this stays true once a movie has started even
    /// though playback has ended.
    pub fn movie_was_requested(&mut self) -> bool {
        self.service.status().movie_id.is_some()
    }

    /// Record what the shared output actually gave this movie, and say so at
    /// once when it is not audible. A silent modelled sink produces perfect
    /// counters, so only the endpoint itself can distinguish it.
    fn note_audio_endpoint(&mut self, endpoint: crate::media_output::MediaEndpoint) {
        if !endpoint.audible {
            self.notice = Some(format!(
                "movie audio is NOT audible: {}{}",
                endpoint.description,
                endpoint
                    .note
                    .as_deref()
                    .map(|note| format!(" — {note}"))
                    .unwrap_or_default(),
            ));
        }
        self.audio_endpoint = Some(endpoint);
    }

    pub fn diagnostic_line(&mut self) -> String {
        let status = self.service.status();
        let media = self.media.counters();
        let endpoint = match &self.audio_endpoint {
            Some(endpoint) => format!(
                " audio_endpoint={:?} audible={}{}",
                endpoint.description,
                endpoint.audible,
                endpoint
                    .note
                    .as_deref()
                    .map(|note| format!(" note={note:?}"))
                    .unwrap_or_default(),
            ),
            None => " audio_endpoint=none".to_owned(),
        };
        format!(
            "movie id={:?} phase={:?} epoch={} bytes={} video_packets={} audio_packets={} audio_primed={} decoded_frames={} presented_frames={} decoded_audio_frames={} decoded_audio_{} service_audio_taken={} output_movie_frames={} output_backpressure={} output_stale={} output_paused={} output_prime_failures={} output_device_failures={} output_missing_frames={} output_underrun_chunks={} event_frames_mixed={} owner_switches={} queues=video:{}/{}/peak{},audio:{}/{}/peak{} failure={:?} backend={:?}{endpoint}",
            status.movie_id,
            status.phase,
            status.epoch,
            status.bytes_read,
            status.video_packets,
            status.audio_packets,
            status.audio_primed,
            status.decoded_frames,
            status.presented_frames,
            status.decoded_audio_frames,
            status.audio_level,
            status.consumed_audio_frames,
            media.movie_frames_submitted,
            media.movie_blocks_backpressured,
            media.stale_movie_blocks,
            media.paused_movie_blocks,
            media.movie_prime_failures,
            media.device_failures,
            media.device_missing_frames,
            media.device_underrun_chunks,
            media.event_frames_mixed,
            media.owner_switches,
            status.video_frames_queue.queued,
            status.video_frames_queue.capacity,
            status.video_frames_queue.high_water,
            status.audio_blocks_queue.queued,
            status.audio_blocks_queue.capacity,
            status.audio_blocks_queue.high_water,
            status.failure,
            status.backend.as_ref().map(BackendDiagnostics::to_string),
        )
    }

    /// The pacing report: where a movie's wall time went, on the presenter and
    /// inside the service. One line per stage so a before/after comparison can
    /// quote them without re-deriving anything.
    pub fn pacing_line(&mut self) -> String {
        let status = self.service.status();
        let stats = &self.stats;
        let audio_wall = if stats.pass_interval.snapshot().total_micros == 0 {
            0.0
        } else {
            stats.pass_interval.snapshot().total_micros as f64 / 1_000_000.0
        };
        format!(
            "movie pacing: ui_passes={} pass_interval[{}] present_interval[{}]              convert_ui[{}] upload[{}] poll[{}] presented={} dropped={}              picture_starved_passes={} audio_starved_passes={} audio_blocks_submitted={}              audio_backpressure={} | service decode_interval[{}] convert_worker[{}]              picture_backpressure[{}] source_video_backpressure[{}]              source_audio_backpressure[{}] | active_seconds={:.1}              presented_per_second={:.2} queue_peaks=video:{}/{},audio:{}/{}",
            stats.passes,
            stats.pass_interval.snapshot(),
            stats.present_interval.snapshot(),
            stats.convert.snapshot(),
            stats.upload.snapshot(),
            stats.poll.snapshot(),
            status.presented_frames,
            stats.dropped,
            stats.picture_starved_passes,
            stats.audio_starved_passes,
            stats.audio_blocks_submitted,
            stats.audio_backpressure,
            status.timing.decode_interval,
            status.timing.convert,
            status.timing.picture_backpressure,
            status.timing.source_video_backpressure,
            status.timing.source_audio_backpressure,
            audio_wall,
            if audio_wall <= 0.0 {
                0.0
            } else {
                status.presented_frames as f64 / audio_wall
            },
            status.video_frames_queue.high_water,
            status.video_frames_queue.capacity,
            status.audio_blocks_queue.high_water,
            status.audio_blocks_queue.capacity,
        )
    }

    /// Feed the shared endpoint from the service's decoded audio queue.
    ///
    /// Runs before any picture work in a UI pass: the endpoint is the movie's
    /// clock and the only stage with a hard real-time deadline. Returns the
    /// message of a fatal output error; backpressure and a detached output are
    /// ordinary outcomes and stop the pass's submissions without ending it.
    fn pump_audio(&mut self, decoded_pictures: u64, source_audio_primed: bool) -> Option<String> {
        if decoded_pictures == 0 || !source_audio_primed {
            return None;
        }
        for _ in 0..crate::movie_service::AUDIO_BLOCK_QUEUE_DEPTH {
            if self.pending_audio.is_none() {
                self.pending_audio = self.service.try_next_audio();
            }
            let block = self.pending_audio.as_mut()?;
            // The native compressed-input prime gates the start of playback,
            // rather than selecting a later PCM sample. The worker can decode
            // before that gate; once the source has reached it, start with the
            // buffered beginning, without filling an unstarted endpoint while
            // waiting for a marker on a later block.
            block.source_primed = true;
            match self.media.submit_movie(block) {
                Ok(crate::media_output::MovieSubmit::Accepted { .. })
                | Ok(crate::media_output::MovieSubmit::StaleEpoch) => {
                    self.stats.audio_blocks_submitted =
                        self.stats.audio_blocks_submitted.saturating_add(1);
                    self.pending_audio = None;
                }
                Ok(crate::media_output::MovieSubmit::Backpressure)
                | Ok(crate::media_output::MovieSubmit::Paused)
                | Ok(crate::media_output::MovieSubmit::Discontinuous { .. }) => {
                    self.stats.audio_backpressure = self.stats.audio_backpressure.saturating_add(1);
                    return None;
                }
                Err(error) if !self.media.attached() => {
                    self.notice = Some(format!("movie audio output is detached: {error}"));
                    self.pending_audio = None;
                    return None;
                }
                Err(error) => return Some(format!("movie audio output: {error}")),
            }
        }
        None
    }

    pub fn poll_playback(&mut self, ctx: &egui::Context) {
        if self.restore_picture_pending {
            let restored = self
                .last_picture
                .as_ref()
                .expect("validated staged movie restore has a picture");
            match restored.colour_image() {
                Ok(image) => {
                    self.texture = Some(ctx.load_texture(
                        "lycoris-movie-frame",
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                    self.last_frame = Some(restored.index);
                    self.painted_picture.set(None);
                    self.restore_picture_pending = false;
                }
                Err(error) => {
                    self.media_restore_error = Some(error);
                    self.restore_picture_pending = false;
                }
            }
        }
        if self.bridge.accuracy_halted()
            || (self.script_token.is_some() && self.service.status().phase == MoviePhase::Paused)
        {
            return;
        }
        if self.decoder_picker.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let entered = Instant::now();
        let status = self.service.status();
        // Only a movie that is actually running is measured. Counting the
        // Starting phase would charge the decoder's startup to the presenter,
        // and counting Paused would charge it the time a `--play` run spends
        // paused at its tick limit while the report is written.
        let measuring = matches!(status.phase, MoviePhase::Playing | MoviePhase::Draining);
        if !measuring {
            self.last_pass = None;
        }
        if measuring {
            self.stats.passes = self.stats.passes.saturating_add(1);
            if let Some(previous) = self.last_pass {
                self.stats.pass_interval.record_since(previous);
            }
            self.last_pass = Some(entered);
            if status.video_frames_queue.queued == 0 {
                self.stats.picture_starved_passes =
                    self.stats.picture_starved_passes.saturating_add(1);
            }
            if status.audio_blocks_queue.queued == 0 && self.pending_audio.is_none() {
                self.stats.audio_starved_passes = self.stats.audio_starved_passes.saturating_add(1);
            }
        }
        // Audio is submitted before the picture work. The endpoint is the
        // movie's clock and the only stage with a hard real-time deadline; a
        // costly conversion or upload must never delay feeding it inside the
        // same UI pass.
        if self.bridge.accuracy_halted() {
            return;
        }
        let audio_result = self.pump_audio(status.decoded_frames, status.audio_primed);
        if self.bridge.accuracy_halted() {
            return;
        }
        if self.script_output_baseline.is_some()
            && !self.script_audio_diagnostic_sent
            && status.audio_level.peak > 0
        {
            self.script_audio_diagnostic_sent = true;
            movie_diagnostic(format!(
                "movie audio decoded epoch={} primed={} decoded_frames={} decoded_audio_frames={} level=({}) sent_frames={} {}",
                status.epoch,
                status.audio_primed,
                status.decoded_frames,
                status.decoded_audio_frames,
                status.audio_level,
                self.media.counters().movie_frames_submitted,
                self.media.diagnostic_line(),
            ));
        }
        // Decoder EOF does not end the physical audio clock. Continue normal
        // clock selection while PCM drains; only pictures beyond the final
        // audio sample need the authored-rate EOF extension.
        // Which pictures the movie clock has already made eligible, decided
        // once for this pass. The console selects pictures against consumed
        // audio, never against the host's own frame rate.
        let sequence = status.sequence;
        let fps = sequence
            .map(|sequence| {
                f64::from(sequence.frame_rate.numerator)
                    / f64::from(sequence.frame_rate.denominator.max(1))
            })
            .unwrap_or(0.0);
        let clock = self
            .claimed_epoch
            .and_then(|epoch| self.media.movie_clock(epoch));
        let gate = PictureGate {
            drain_due: final_video_drain_due(
                status.phase,
                status.decoded_frames,
                status.presented_frames,
                self.finish_sent
                    && self
                        .claimed_epoch
                        .is_some_and(|epoch| self.media.movie_drained(epoch).unwrap_or(false)),
            ),
            has_sequence: sequence.is_some(),
            has_clock: clock.is_some(),
            // The consumed sample is read through [`MovieClockFilter`]: the
            // endpoint's counter advances one device callback at a time, and
            // comparing a stepped counter against a stepped sampler makes the
            // *detection* of "the next picture is due" jitter by a callback,
            // which reaches the eye as an irregular cadence even when nothing
            // is late. The rate the filter tracks is still the device's own.
            audio_target: match clock
                .filter(|clock| clock.playing && clock.sample_rate != 0 && fps > 0.0)
            {
                Some(clock) => {
                    let rate = f64::from(clock.sample_rate);
                    let smoothed = self.clock_filter.sample(
                        entered,
                        clock.consumed_sample as f64,
                        rate,
                        rate * MAX_PICTURE_LAG_FRAMES as f64 / fps,
                    );
                    let lead = self.clock_filter.presentation_lead_samples(rate);
                    Some(
                        self.restored_frame_index_base
                            .saturating_add(((smoothed + lead) * fps / rate).floor() as u64),
                    )
                }
                None => {
                    self.clock_filter.reset();
                    None
                }
            },
            wall_due: self
                .last_presented
                .is_none_or(|last| last.elapsed().as_secs_f64() >= 1.0 / fps.max(1.0)),
            cadence_due: self.last_presented.is_none_or(|last| {
                last.elapsed().as_secs_f64()
                    >= 1.0 / fps.max(1.0) - 0.5 * self.clock_filter.pass_period_seconds()
            }),
        };
        // Consuming exactly one ready picture per UI pass made presentation the
        // pipeline's throttle: a pass rate below the movie's rate filled every
        // ready slot, blocked the decoder's stdout, stopped it reading stdin,
        // filled the compressed queue and stopped the one source worker — which
        // is also the only producer of audio. What changed is that every
        // picture the clock has already passed is consumed in the same pass,
        // and only the newest of them is converted and uploaded.
        let mut taken = 0_usize;
        let mut newest: Option<MovieVideoFrame> = None;
        let mut candidate = self.last_frame;
        while taken < crate::movie_service::VIDEO_FRAME_QUEUE_DEPTH {
            if self.bridge.accuracy_halted() {
                return;
            }
            if !gate.eligible(candidate, taken) {
                break;
            }
            let Some(frame) = self.service.try_next_video() else {
                break;
            };
            if newest.is_some() {
                self.stats.dropped = self.stats.dropped.saturating_add(1);
            }
            candidate = Some(frame.index);
            newest = Some(frame);
            taken += 1;
        }
        let mut upload_micros = 0_u128;
        let mut present_micros: Option<u128> = None;
        if self.bridge.accuracy_halted() {
            return;
        }
        if let Some(frame) = newest {
            let bridge = self.bridge.clone();
            bridge.commit_frame_if_running(|| {
                let uploading = Instant::now();
                let index = frame.index;
                let size = [usize::from(frame.width), usize::from(frame.height)];
                self.last_picture = Some(MovieFrameMediaState {
                    index,
                    pts_90khz: frame.pts.0,
                    width: frame.width,
                    height: frame.height,
                    rgba: frame
                        .pixels
                        .iter()
                        .flat_map(|pixel| pixel.to_array())
                        .collect(),
                });
                let image = egui::ColorImage::new(size, frame.pixels.into_vec());
                if let Some(texture) = self.texture.as_mut() {
                    texture.set(image, egui::TextureOptions::LINEAR);
                } else {
                    self.texture = Some(ctx.load_texture(
                        "lycoris-movie-frame",
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                }
                let uploaded = Instant::now();
                let upload = uploaded.saturating_duration_since(uploading);
                upload_micros = upload.as_micros();
                self.stats.upload.record(upload);
                if let Some(previous) = self.last_presented {
                    let interval = uploaded.saturating_duration_since(previous);
                    present_micros = Some(interval.as_micros());
                    self.stats.present_interval.record(interval);
                }
                self.last_frame = Some(index);
                self.last_presented = Some(uploaded);
                if self.pause_after_frame {
                    self.service.pause();
                    if let Some(epoch) = self.claimed_epoch
                        && let Err(error) = self.media.pause_movie(epoch)
                    {
                        self.script_failure = Some(format!("pause movie audio: {error}"));
                    }
                    self.pause_after_frame = false;
                }
            });
        }
        if self.bridge.accuracy_halted() {
            return;
        }
        if measuring {
            trace_present_pass(
                self.last_frame,
                taken,
                &gate,
                &status,
                upload_micros,
                present_micros,
            );
        }
        if let Some(message) = audio_result {
            if self.script_token.is_some() {
                self.script_failure = Some(message.clone());
            }
            self.stop_movie();
            self.notice = Some(message);
            return;
        }
        if audio_finish_due(status.phase, self.pending_audio.is_some())
            && !self.finish_sent
            && let Some(epoch) = self.claimed_epoch
        {
            match self.media.finish_movie(epoch) {
                Ok(true) => self.finish_sent = true,
                Ok(false) => {}
                Err(error) => self.notice = Some(format!("finish movie audio: {error}")),
            }
        }
        let audio_drained = self
            .claimed_epoch
            .is_none_or(|epoch| self.media.movie_drained(epoch).unwrap_or(false));
        let terminal = matches!(status.phase, MoviePhase::Failed | MoviePhase::Stopped)
            || (status.phase == MoviePhase::Completed
                && self.finish_sent
                && audio_drained
                && self.final_picture_painted());
        if terminal
            && self.pending_audio.is_none()
            && let Some(epoch) = self.claimed_epoch.take()
        {
            if let Some(baseline) = self.script_output_baseline.take() {
                let totals = self.media.counters();
                let delta = totals.since(baseline);
                movie_diagnostic(format!(
                    "movie audio terminal epoch={epoch} level=({}) decoded_audio_frames={} {}",
                    status.audio_level,
                    status.decoded_audio_frames,
                    self.media.diagnostic_line(),
                ));
                movie_diagnostic(format!(
                    "movie output interval epoch={epoch} phase={:?} natural_end={} movie_frames={} event_frames_mixed={} missing_frames={} underrun_chunks={} prime_failures={} device_failures={} device_recoveries={} missing_frames_total={} underrun_chunks_total={}",
                    status.phase,
                    status.phase == MoviePhase::Completed,
                    delta.movie_frames_submitted,
                    delta.event_frames_mixed,
                    delta.device_missing_frames,
                    delta.device_underrun_chunks,
                    delta.movie_prime_failures,
                    delta.device_failures,
                    delta.device_recoveries,
                    totals.device_missing_frames,
                    totals.device_underrun_chunks,
                ));
            }
            let _ = self.media.release_movie(epoch);
        }
        if self.movie_active() || self.pending_audio.is_some() || self.claimed_epoch.is_some() {
            ctx.request_repaint_after(Duration::from_millis(4));
        }
        if measuring {
            self.stats.poll.record_since(entered);
        }
    }

    pub fn poll_script_requests(&mut self, settings: &AppSettings) {
        self.poll_script_requests_when(settings, || true);
    }

    /// Admit each queued request only after its preceding event picture has
    /// painted. Read pending ownership first: the producer publishes the
    /// corresponding event paint hold before announcing the movie request.
    pub fn poll_script_requests_when(
        &mut self,
        settings: &AppSettings,
        mut can_admit: impl FnMut() -> bool,
    ) {
        while self.bridge.has_pending_request() && can_admit() {
            let Some(record) = self.bridge.take_request() else {
                break;
            };
            if self.bridge.accuracy_halted() {
                continue;
            }
            match record.kind {
                lycoris_engine::movie::MovieRequestKind::Play(play)
                    if self.bridge.primary_movie_policy().omits_movie(play.id) =>
                {
                    self.stop_movie();
                    self.script_token = None;
                    self.script_failure = None;
                    self.script_natural_end = false;
                    self.script_terminal_sent = false;
                    self.script_output_baseline = None;
                    self.script_presented = 0;
                    movie_diagnostic(format!(
                        "movie request omitted generation={} serial={} tick={} movie_id={} reason=validated Japanese primary on USA source; optional USA-only title attract montage has no Japanese asset",
                        record.generation, record.serial, record.tick, play.id,
                    ));
                    let _ = self.bridge.feedback(lycoris_engine::movie::MovieFeedback {
                        generation: record.generation,
                        serial: record.serial,
                        kind: lycoris_engine::movie::MovieFeedbackKind::Omitted,
                    });
                }
                lycoris_engine::movie::MovieRequestKind::Play(play) => {
                    self.script_failure = None;
                    self.script_natural_end = false;
                    self.script_output_baseline = None;
                    self.script_audio_diagnostic_sent = false;
                    let token = crate::movie_service::ScriptOwnerToken {
                        session_generation: record.generation,
                        request_serial: record.serial,
                    };
                    let result = self
                        .source
                        .clone()
                        .ok_or_else(|| "movie source is not attached".to_owned())
                        .and_then(|source| {
                            configured_backend(&settings.movie_decoder)
                                .map(|backend| (source, backend))
                        })
                        .and_then(|(source, backend)| {
                            self.service
                                .start(MovieStartRequest::new(
                                    MovieOwner::Script(token),
                                    play.id,
                                    Arc::new(
                                        PathMovieSource::new(source)
                                            .with_sac_table_files(settings.audio.tables.clone()),
                                    ),
                                    backend,
                                ))
                                .map_err(|error| error.to_string())
                        });
                    let kind = match result {
                        Ok(epoch) => match self.media.claim_movie(epoch, &settings.audio) {
                            Ok(endpoint) => {
                                let baseline = self.media.counters();
                                self.script_output_baseline = Some(baseline);
                                movie_diagnostic(format!(
                                    "movie output claimed epoch={epoch} {}",
                                    self.media.diagnostic_line()
                                ));
                                movie_diagnostic(format!(
                                    "movie output claim epoch={epoch} missing_frames_total={} underrun_chunks_total={} prime_failures_total={} device_failures_total={}",
                                    baseline.device_missing_frames,
                                    baseline.device_underrun_chunks,
                                    baseline.movie_prime_failures,
                                    baseline.device_failures,
                                ));
                                self.note_audio_endpoint(endpoint);
                                self.frame_law = MovieFrameLaw::from_play(play);
                                self.stats.reset();
                                self.last_pass = None;
                                self.last_frame = None;
                                self.last_picture = None;
                                self.restored_presented_base = 0;
                                self.restored_frame_index_base = 0;
                                self.last_presented = None;
                                self.claimed_epoch = Some(epoch);
                                self.finish_sent = false;
                                self.script_token = Some(token);
                                let registration =
                                    self.service.pause_flag().map_or(Ok(()), |decoder| {
                                        self.bridge.register_accuracy_movie(
                                            decoder,
                                            self.media.clone(),
                                            epoch,
                                        )
                                    });
                                if let Err(error) = registration {
                                    self.script_failure = Some(error.clone());
                                    self.notice = Some(error);
                                    self.stop_movie();
                                    self.script_token = None;
                                    lycoris_engine::movie::MovieFeedbackKind::StartFailed
                                } else {
                                    self.script_terminal_sent = false;
                                    self.script_natural_end = false;
                                    self.script_presented = 0;
                                    self.texture = None;
                                    lycoris_engine::movie::MovieFeedbackKind::Started
                                }
                            }
                            Err(error) => {
                                self.service.stop();
                                self.script_failure = Some(format!("movie audio output: {error}"));
                                self.notice = Some(format!("movie audio output: {error}"));
                                lycoris_engine::movie::MovieFeedbackKind::StartFailed
                            }
                        },
                        Err(message) => {
                            self.script_failure = Some(message.clone());
                            self.notice = Some(message);
                            lycoris_engine::movie::MovieFeedbackKind::StartFailed
                        }
                    };
                    let _ = self.bridge.feedback(lycoris_engine::movie::MovieFeedback {
                        generation: record.generation,
                        serial: record.serial,
                        kind,
                    });
                }
                lycoris_engine::movie::MovieRequestKind::Stop { .. } => {
                    self.stop_movie();
                    self.script_token = None;
                }
            }
        }
        let Some(token) = self.script_token else {
            return;
        };
        let status = self.service.status();
        let frames = self
            .restored_presented_base
            .saturating_add(u32::try_from(status.presented_frames).unwrap_or(u32::MAX));
        if frames != self.script_presented {
            self.script_presented = frames;
            let _ = self.bridge.feedback(lycoris_engine::movie::MovieFeedback {
                generation: token.session_generation,
                serial: token.request_serial,
                kind: lycoris_engine::movie::MovieFeedbackKind::Presented { frames },
            });
        }
        let audio_drained = self
            .claimed_epoch
            .is_none_or(|epoch| self.media.movie_drained(epoch).unwrap_or(false));
        if !self.script_terminal_sent
            && self.pending_audio.is_none()
            && audio_drained
            && (status.phase == MoviePhase::Failed || self.final_picture_painted())
            && matches!(status.phase, MoviePhase::Completed | MoviePhase::Failed)
        {
            self.script_terminal_sent = true;
            self.script_natural_end = status.phase == MoviePhase::Completed;
            let kind = if status.phase == MoviePhase::Completed {
                lycoris_engine::movie::MovieFeedbackKind::NaturalEnd
            } else {
                lycoris_engine::movie::MovieFeedbackKind::StartFailed
            };
            let _ = self.bridge.feedback(lycoris_engine::movie::MovieFeedback {
                generation: token.session_generation,
                serial: token.request_serial,
                kind,
            });
        }
    }

    pub fn skip_script_movie(&mut self) {
        if self.script_token.is_some() {
            self.stop_movie();
        }
    }

    /// Natural completion survives the following session phase cleanup, so a
    /// game attract-loop check cannot mistake a requested stop for success.
    pub(crate) fn script_movie_completion(&mut self) -> Result<bool, String> {
        if let Some(error) = &self.script_failure {
            return Err(error.clone());
        }
        if self.script_natural_end {
            return Ok(true);
        }
        let status = self.service.status();
        if status.phase == MoviePhase::Failed && status.movie_id.is_some() {
            return Err(self.notice.clone().unwrap_or_else(|| {
                format!(
                    "script movie ended without natural completion: {:?}; failure={:?}",
                    status.phase, status.failure
                )
            }));
        }
        Ok(false)
    }

    pub fn sync_script_phase(&mut self, phase: Option<&crate::playback::PlaybackPhase>) {
        if self.script_token.is_none() {
            return;
        }
        match phase {
            Some(crate::playback::PlaybackPhase::Paused) => {
                self.service.pause();
                if let Some(epoch) = self.claimed_epoch
                    && let Err(error) = self.media.pause_movie(epoch)
                {
                    let message = format!("pause movie audio: {error}");
                    movie_diagnostic(message.clone());
                    self.script_failure = Some(message);
                }
            }
            Some(crate::playback::PlaybackPhase::Playing) => {
                self.service.resume();
                if let Some(epoch) = self.claimed_epoch
                    && let Err(error) = self.media.resume_movie(epoch)
                {
                    let message = format!("resume movie audio: {error}");
                    movie_diagnostic(message.clone());
                    self.script_failure = Some(message);
                }
            }
            None
            | Some(crate::playback::PlaybackPhase::Preparing)
            | Some(crate::playback::PlaybackPhase::Stopped)
            | Some(crate::playback::PlaybackPhase::Failed { .. })
            | Some(crate::playback::PlaybackPhase::Completed) => {
                self.stop_movie();
                self.script_token = None;
            }
            _ => {}
        }
    }

    fn start_manual(&mut self, settings: &AppSettings) {
        let Some(row) = self.selected_row() else {
            self.notice = Some("select a movie first".to_owned());
            return;
        };
        if row.availability.bytes().is_none() {
            self.notice = Some("the selected movie is unavailable in this source".to_owned());
            return;
        }
        let movie_id = row.descriptor.movie_id;
        let Some(source) = self.source.clone() else {
            return;
        };
        let backend = match configured_backend(&settings.movie_decoder) {
            Ok(backend) => backend,
            Err(message) => {
                self.notice = Some(message);
                return;
            }
        };
        let request = MovieStartRequest::new(
            MovieOwner::Manual,
            movie_id,
            Arc::new(
                PathMovieSource::new(source).with_sac_table_files(settings.audio.tables.clone()),
            ),
            backend,
        );
        match self.service.start(request) {
            Ok(epoch) => {
                match self.media.claim_movie(epoch, &settings.audio) {
                    Ok(endpoint) => self.note_audio_endpoint(endpoint),
                    Err(error) => {
                        self.service.stop();
                        self.notice = Some(format!("movie audio output: {error}"));
                        return;
                    }
                }
                self.frame_law = MovieFrameLaw::manual(self.display);
                self.stats.reset();
                self.last_pass = None;
                self.claimed_epoch = Some(epoch);
                self.finish_sent = false;
                self.texture = None;
                self.last_frame = None;
                self.last_picture = None;
                self.restored_presented_base = 0;
                self.restored_frame_index_base = 0;
                self.last_presented = None;
                self.notice = Some(
                    "movie started; console IPU BT.601 studio-range conversion, opaque output and bilinear sampling"
                        .to_owned(),
                );
            }
            Err(error) => self.notice = Some(error.to_string()),
        }
    }

    fn stop_movie(&mut self) {
        self.bridge.clear_accuracy_movie();
        if let Some(epoch) = self.claimed_epoch.take() {
            let _ = self.media.release_movie(epoch);
        }
        self.service.stop();
        self.texture = None;
        self.last_frame = None;
        self.last_picture = None;
        self.restore_picture_pending = false;
        self.restored_presented_base = 0;
        self.restored_frame_index_base = 0;
        self.pending_audio = None;
        self.finish_sent = false;
        self.last_presented = None;
        self.clock_filter.reset();
    }

    /// Identity found by the Movies worker, for a source first opened while
    /// this tab is active. This keeps the shared header and Cutscenes index
    /// from waiting for an unrelated Models/Maps scan.
    pub fn source_identity(&self) -> Option<&SourceIdentity> {
        self.identity
            .as_ref()
            .and_then(|identity| identity.as_ref().ok())
    }

    pub fn loading_label(&self) -> Option<&'static str> {
        self.loader.as_ref().map(|loader| loader.label)
    }

    pub fn cancel(&mut self) {
        if let Some(mut loader) = self.loader.take() {
            loader.cancel_and_join();
            self.notice = Some(format!("{} cancelled", loader.label));
        }
        for row in &mut self.rows {
            if matches!(row.metadata, MovieMetadataState::Loading) {
                row.metadata = MovieMetadataState::NotRequested;
            }
        }
    }

    pub fn poll(&mut self) {
        let update = match self.loader.as_ref().map(|loader| loader.updates.try_recv()) {
            Some(Ok(update)) => update,
            Some(Err(TryRecvError::Empty)) | None => return,
            Some(Err(TryRecvError::Disconnected)) => {
                if let Some(mut loader) = self.loader.take() {
                    let label = loader.label;
                    loader.cancel_and_join();
                    self.notice = Some(format!("{label} ended without a result"));
                }
                return;
            }
        };
        if let Some(mut loader) = self.loader.take() {
            loader.cancel_and_join();
        }
        match update {
            LoaderUpdate::Catalog(Ok(catalog)) => {
                self.revision = Some(catalog.revision);
                self.identity = Some(catalog.identity);
                for (movie_id, availability) in catalog.rows {
                    if let Some(row) = self.row_mut(movie_id) {
                        row.availability = availability;
                    }
                }
            }
            LoaderUpdate::Catalog(Err(message)) => {
                self.notice = Some(message.clone());
                for row in &mut self.rows {
                    row.availability = MovieAvailability::Failed(message.clone());
                }
            }
            LoaderUpdate::Metadata { movie_id, result } => {
                if let Some(row) = self.row_mut(movie_id) {
                    row.metadata = match result {
                        Ok(metadata) => MovieMetadataState::Ready(metadata),
                        Err(message) => MovieMetadataState::Failed(message),
                    };
                }
            }
        }
        self.ensure_selected_metadata();
    }

    pub fn browser(&mut self, ui: &mut Ui, search: &str) {
        if self.source.is_none() {
            ui.weak("Select a game folder or ISO in the header.");
            return;
        }
        if let Some(label) = self.loading_label() {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(label);
                if ui.button("Cancel").clicked() {
                    self.cancel();
                }
            });
            ui.separator();
        } else if self.revision.is_none()
            && ui.button("Rescan movie catalog").clicked()
            && let Some(path) = self.source.clone()
        {
            self.attach_source(path);
        }
        let needle = search.trim().to_ascii_lowercase();
        let filtered: Vec<u16> = self
            .rows
            .iter()
            .filter(|row| needle.is_empty() || row.search_text().contains(&needle))
            .map(|row| row.descriptor.movie_id)
            .collect();
        if filtered.is_empty() {
            ui.weak("No movie rows match this search.");
            return;
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for movie_id in filtered {
                    let Some(row) = self.row(movie_id) else {
                        continue;
                    };
                    let selected = self.selected == Some(movie_id);
                    let title = format!("Movie {movie_id}");
                    let disk = row.descriptor.disk_index.0;
                    let availability = row.availability.label();
                    let metadata = row.metadata.summary();
                    if ui.selectable_label(selected, title).clicked() {
                        self.select(movie_id);
                    }
                    ui.small(format!("TOC {disk} · {availability}"));
                    ui.small(metadata);
                    ui.add_space(5.0);
                }
            });
    }

    /// The movie viewing area.
    ///
    /// The outer canvas follows the host's display mode, as the 3-D presenter
    /// does. The picture inside it follows [`movie_strips`]: the console's
    /// scale, crop, signed placement and forty-column widescreen correction.
    /// This keeps the cut between 3-D and movie on one canvas without turning
    /// the decoded 640x448 raster into a stretched 16:9 quad.
    pub fn central(&self, ui: &mut Ui, view: MovieViewMode) {
        if let (Some(texture), Some(size)) = (self.texture(), self.texture_size()) {
            let aspect = lycoris_render::view::frame_aspect(
                view.display,
                lycoris_render::view::Presentation::Display,
                [size[0] as f32, size[1] as f32],
            );
            let available = ui.available_size();
            // Which area the picture is given is layout; how it sits inside
            // that area is `picture_placement` and is the same either way.
            // Fullscreen viewing gives it the whole panel, so the bars are
            // equal on all four sides. The windowed view gives it the full
            // width and its own height, so whatever the workspace draws below
            // the picture keeps its room.
            let area = if view.picture_only {
                available
            } else {
                egui::vec2(
                    available.x,
                    crate::picture_placement::fit(available, aspect).y,
                )
            };
            let area = egui::vec2(area.x.max(1.0), area.y.max(1.0));
            let (outer, _) = ui.allocate_exact_size(area, egui::Sense::hover());
            let canvas = egui::Rect::from_center_size(
                outer.center(),
                crate::picture_placement::fit(area, aspect),
            );
            ui.painter().rect_filled(canvas, 0.0, Color32::BLACK);
            let strips = movie_strips(size, self.frame_law.for_display(view.display));
            if !strips.is_empty() {
                let mut mesh = egui::Mesh::with_texture(texture);
                for strip in strips {
                    let destination = egui::Rect::from_min_max(
                        egui::pos2(
                            canvas.left() + strip.destination.left() * canvas.width(),
                            canvas.top() + strip.destination.top() * canvas.height(),
                        ),
                        egui::pos2(
                            canvas.left() + strip.destination.right() * canvas.width(),
                            canvas.top() + strip.destination.bottom() * canvas.height(),
                        ),
                    );
                    mesh.add_rect_with_uv(destination, strip.uv, Color32::WHITE);
                }
                ui.painter().add(egui::Shape::mesh(mesh));
                if !self.external_picture_paint_ack {
                    self.painted_picture.set(self.picture_stamp());
                }
            }
            return;
        }
        if view.picture_only {
            // Fullscreen viewing before the first picture: black, and nothing
            // written on it.
            return;
        }
        ui.add_space(36.0);
        ui.heading("Movies");
        match self.selected_row() {
            None => {
                ui.label("Select movie 1–10 to inspect its source metadata.");
            }
            Some(row) => {
                ui.strong(format!(
                    "Movie {} · TOC {}",
                    row.descriptor.movie_id, row.descriptor.disk_index.0
                ));
                ui.add_space(12.0);
                match (&row.availability, &row.metadata) {
                    (MovieAvailability::Missing, _) => {
                        ui.colored_label(Color32::LIGHT_RED, "This source has no such TOC file.");
                    }
                    (MovieAvailability::Failed(message), _) => {
                        ui.colored_label(Color32::LIGHT_RED, message);
                    }
                    (_, MovieMetadataState::Loading | MovieMetadataState::WaitingForCatalog) => {
                        ui.spinner();
                        ui.label(row.metadata.summary());
                    }
                    (_, MovieMetadataState::Ready(metadata)) => {
                        ui.label(format!(
                            "{}×{} MPEG-2 · {} · {} audio",
                            metadata.width,
                            metadata.height,
                            frame_rate_label(metadata.frame_rate),
                            metadata.audio.label()
                        ));
                        ui.add_space(12.0);
                        ui.weak("Movie playback requires ffmpeg on PATH or an executable selected below.");
                    }
                    (_, MovieMetadataState::Failed(message)) => {
                        ui.colored_label(Color32::LIGHT_RED, message);
                    }
                    _ => {
                        ui.label(row.availability.label());
                    }
                }
            }
        }
    }

    pub fn inspector(&mut self, ui: &mut Ui, settings: &mut AppSettings) {
        ui.weak("Movie names are not invented; the source and engine expose IDs.");
        let Some(row) = self.selected_row() else {
            ui.weak("No movie selected.");
            return;
        };
        ui.collapsing("Catalog", |ui| {
            ui.label(format!("movie id {}", row.descriptor.movie_id));
            ui.label(format!("TOC file {}", row.descriptor.disk_index.0));
            ui.label(row.availability.label());
            ui.label(format!(
                "engine row {}×{} · scale {:.1} × {:.1} · skippable {}",
                row.descriptor.width,
                row.descriptor.height,
                row.descriptor.scale_x,
                row.descriptor.scale_y,
                row.descriptor.skippable,
            ));
        });
        ui.collapsing("Decrypted metadata", |ui| match &row.metadata {
            MovieMetadataState::Ready(metadata) => {
                ui.label(format!("raster {}×{}", metadata.width, metadata.height));
                ui.label(format!("MPEG aspect code {}", metadata.aspect_ratio_code));
                ui.label(format!("rate {}", frame_rate_label(metadata.frame_rate)));
                ui.label(format!("private audio {}", metadata.audio.label()));
                ui.label(format!(
                    "{} scanned of {}",
                    format_bytes(metadata.scanned_bytes),
                    row.availability
                        .bytes()
                        .map_or("unknown size".to_owned(), format_bytes),
                ));
            }
            state => {
                ui.label(state.summary());
                ui.small(format!(
                    "Metadata reads are capped at {} in {} chunks.",
                    format_bytes(METADATA_SCAN_BYTES),
                    format_bytes(METADATA_CHUNK_BYTES),
                ));
            }
        });
        ui.collapsing("Source", |ui| {
            if let Some(path) = &self.source {
                ui.monospace(path.display().to_string());
            }
            match &self.identity {
                Some(Ok(identity)) => ui.label(format!("build {}", identity.build)),
                Some(Err(_)) => ui.weak("source identity unavailable"),
                None => ui.weak("build identification pending"),
            };
            ui.small(if self.revision.is_some() {
                "Source revision captured and checked after the bounded metadata read."
            } else {
                "Source revision pending."
            });
            if let Some(notice) = &self.notice {
                ui.small(notice);
            }
        });
        ui.collapsing("Decoder", |ui| {
            ui.label(decoder_setting_label(&settings.movie_decoder));
            ui.horizontal_wrapped(|ui| {
                if ui.button("Use PATH ffmpeg").clicked() {
                    settings.movie_decoder = MovieDecoderSetting::SearchPath("ffmpeg".to_owned());
                    settings.save();
                }
                if ui.button("Choose executable…").clicked() {
                    let initial = match &settings.movie_decoder {
                        MovieDecoderSetting::Explicit(path) => path.as_path(),
                        _ => Path::new("."),
                    };
                    match crate::source_picker::SourcePicker::open(
                        initial,
                        crate::source_picker::SourceKind::MovieDecoder,
                    ) {
                        Ok(picker) => self.decoder_picker = Some(picker),
                        Err(error) => self.notice = Some(error.to_string()),
                    }
                }
            });
        });
        let status = self.service.status();

        let status_line = self.status_line();
        ui.collapsing("Playback", |ui| {
            if let Some(line) = status_line {
                ui.label(line);
            }
            ui.label(format!("phase {:?} · epoch {}", status.phase, status.epoch));
            ui.label(format!(
                "bytes {} · video packets {} · audio packets {}",
                status.bytes_read, status.video_packets, status.audio_packets
            ));
            ui.label(format!(
                "decoded/presented {} / {} · audio decoded/consumed {} / {}",
                status.decoded_frames,
                status.presented_frames,
                status.decoded_audio_frames,
                status.consumed_audio_frames
            ));
            ui.label(format!(
                "engine audio prime reached: {}",
                status.audio_primed
            ));
            // Frames decoded and frames submitted are identical for music and
            // for digital silence, so the decoder's own level is shown beside
            // them and a wholly silent stream is called out.
            if status.audio_level.silent() {
                ui.colored_label(
                    Color32::LIGHT_RED,
                    format!(
                        "decoded audio is SILENT: every sample of {} block(s) is zero",
                        status.audio_level.blocks
                    ),
                );
            } else {
                ui.label(format!("decoded audio {}", status.audio_level));
            }
            ui.label(format!(
                "queues video {}/{} (peak {}), audio {}/{} (peak {})",
                status.video_frames_queue.queued,
                status.video_frames_queue.capacity,
                status.video_frames_queue.high_water,
                status.audio_blocks_queue.queued,
                status.audio_blocks_queue.capacity,
                status.audio_blocks_queue.high_water,
            ));
            if let Some(failure) = status.failure {
                ui.colored_label(Color32::LIGHT_RED, failure.to_string());
            }
            if let Some(backend) = &status.backend {
                ui.label(format!("decoder command: {}", backend.command));
                ui.label(format!(
                    "decoder exit: {}",
                    backend.exit_status.as_deref().unwrap_or("running")
                ));
                if !backend.stderr.is_empty() {
                    ui.colored_label(
                        Color32::LIGHT_RED,
                        format!("decoder stderr: {}", backend.stderr),
                    );
                }
            }
            let media = self.media.counters();
            ui.label(format!(
                "shared output {:?} · movie frames submitted {} · backpressure {} · stale {}",
                self.media.selector(),
                media.movie_frames_submitted,
                media.movie_blocks_backpressured,
                media.stale_movie_blocks,
            ));
            match &self.audio_endpoint {
                Some(endpoint) if endpoint.audible => {
                    ui.label(format!("movie audio endpoint: {}", endpoint.description));
                }
                Some(endpoint) => {
                    ui.colored_label(
                        Color32::LIGHT_RED,
                        format!(
                            "movie audio is NOT audible: {}{}",
                            endpoint.description,
                            endpoint
                                .note
                                .as_deref()
                                .map(|note| format!(" — {note}"))
                                .unwrap_or_default(),
                        ),
                    );
                }
                None => {
                    ui.weak("movie audio endpoint: no claim yet");
                }
            }
            ui.label(format!(
                "device missing frames {} in {} underrun chunk(s) · prime failures {} · device failures {}",
                media.device_missing_frames,
                media.device_underrun_chunks,
                media.movie_prime_failures,
                media.device_failures,
            ));
        });
        // Where the wall time went. A movie that looks or sounds wrong is
        // almost always one stage taking longer than the movie's own frame
        // interval; naming the stage is the whole point of this section.
        ui.collapsing("Pacing", |ui| {
            ui.label(format!("UI passes {}", self.stats.passes));
            ui.label(format!(
                "UI pass interval {}",
                self.stats.pass_interval.snapshot()
            ));
            ui.label(format!(
                "presented interval {}",
                self.stats.present_interval.snapshot()
            ));
            ui.label(format!("texture upload {}", self.stats.upload.snapshot()));
            ui.label(format!("movie work per pass {}", self.stats.poll.snapshot()));
            ui.label(format!(
                "pictures dropped to catch up {} · passes with no ready picture {} · passes with                  no ready audio {}",
                self.stats.dropped,
                self.stats.picture_starved_passes,
                self.stats.audio_starved_passes,
            ));
            ui.label(format!(
                "audio blocks submitted {} · endpoint backpressure {}",
                self.stats.audio_blocks_submitted, self.stats.audio_backpressure,
            ));
            ui.separator();
            ui.label(format!(
                "decoder picture interval {}",
                status.timing.decode_interval
            ));
            ui.label(format!("colour conversion {}", status.timing.convert));
            ui.label(format!(
                "decoder waited for a ready slot {}",
                status.timing.picture_backpressure
            ));
            ui.label(format!(
                "source worker waited for video room {}",
                status.timing.source_video_backpressure
            ));
            ui.label(format!(
                "source worker waited for audio room {}",
                status.timing.source_audio_backpressure
            ));
        });
    }

    pub fn transport(&mut self, ui: &mut Ui, settings: &AppSettings) {
        let status = self.service.status();
        let active = matches!(
            status.phase,
            MoviePhase::Starting | MoviePhase::Playing | MoviePhase::Paused | MoviePhase::Draining
        );
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!active, egui::Button::new("Play")).clicked() {
                self.start_manual(settings);
            }
            if ui
                .add_enabled(
                    active,
                    egui::Button::new(if status.phase == MoviePhase::Paused {
                        "Resume"
                    } else {
                        "Pause"
                    }),
                )
                .clicked()
            {
                if status.phase == MoviePhase::Paused {
                    self.service.resume();
                    if let Some(epoch) = self.claimed_epoch {
                        let _ = self.media.resume_movie(epoch);
                    }
                } else {
                    self.service.pause();
                    if let Some(epoch) = self.claimed_epoch {
                        let _ = self.media.pause_movie(epoch);
                    }
                }
            }
            if ui.add_enabled(active, egui::Button::new("Stop")).clicked() {
                self.stop_movie();
            }
            if ui
                .add_enabled(active, egui::Button::new("Restart"))
                .clicked()
            {
                self.stop_movie();
                self.start_manual(settings);
            }
            if ui
                .add_enabled(
                    status.phase == MoviePhase::Paused,
                    egui::Button::new("Frame step"),
                )
                .clicked()
            {
                self.service.resume();
                if let Some(epoch) = self.claimed_epoch {
                    let _ = self.media.resume_movie(epoch);
                }
                self.last_presented = None;
                self.pause_after_frame = true;
            }
            ui.add(
                egui::DragValue::new(&mut self.seek_seconds)
                    .range(0.0..=86_400.0)
                    .suffix(" s"),
            );
            if ui.add_enabled(active, egui::Button::new("Seek")).clicked() {
                let ticks = (self.seek_seconds.max(0.0) * 90_000.0).round() as u64;
                if let Some(epoch) = self.claimed_epoch.take() {
                    let _ = self.media.release_movie(epoch);
                }
                match self.service.seek(lycoris_movie::Timestamp90Khz(ticks)) {
                    Ok(epoch) => match self.media.claim_movie(epoch, &settings.audio) {
                        Ok(_) => {
                            self.claimed_epoch = Some(epoch);
                            self.finish_sent = false;
                        }
                        Err(error) => {
                            self.service.stop();
                            self.notice = Some(format!("movie audio output: {error}"));
                        }
                    },
                    Err(error) => self.notice = Some(error.to_string()),
                }
                self.texture = None;
                self.last_frame = None;
                self.last_picture = None;
                self.restored_presented_base = 0;
                self.restored_frame_index_base = 0;
                self.last_presented = None;
            }
            ui.separator();
            ui.selectable_value(
                &mut self.display,
                lycoris_render::view::DisplayMode::FourThree,
                "4:3",
            );
            ui.selectable_value(
                &mut self.display,
                lycoris_render::view::DisplayMode::SixteenNine,
                "16:9",
            );
            ui.toggle_value(&mut self.fullscreen, "Fullscreen");
        });
    }

    pub fn take_decoder_choice(&mut self) -> Option<Result<PathBuf, String>> {
        let result = self.decoder_picker.as_mut()?.poll()?;
        self.decoder_picker = None;
        Some(
            result
                .map_err(|error| error.to_string())
                .and_then(|path| path.ok_or_else(|| "decoder selection cancelled".to_owned())),
        )
    }

    fn select(&mut self, movie_id: u16) {
        self.selected = Some(movie_id);
        self.ensure_selected_metadata();
    }

    fn ensure_selected_metadata(&mut self) {
        if self.loader.is_some() {
            if let Some(row) = self.selected_row_mut()
                && matches!(row.metadata, MovieMetadataState::NotRequested)
            {
                row.metadata = MovieMetadataState::WaitingForCatalog;
            }
            return;
        }
        let Some(movie_id) = self.selected else {
            return;
        };
        let Some(row) = self.row(movie_id) else {
            return;
        };
        if !matches!(
            row.metadata,
            MovieMetadataState::NotRequested | MovieMetadataState::WaitingForCatalog
        ) {
            return;
        }
        let Some(bytes) = row.availability.bytes() else {
            return;
        };
        let (Some(path), Some(revision)) = (self.source.clone(), self.revision.clone()) else {
            return;
        };
        let descriptor = row.descriptor;
        let task = spawn_metadata(path, revision, descriptor, bytes);
        match task {
            Ok(task) => {
                if let Some(row) = self.row_mut(movie_id) {
                    row.metadata = MovieMetadataState::Loading;
                }
                self.loader = Some(task);
            }
            Err(message) => {
                if let Some(row) = self.row_mut(movie_id) {
                    row.metadata = MovieMetadataState::Failed(message);
                }
            }
        }
    }

    fn row(&self, movie_id: u16) -> Option<&MovieRow> {
        self.rows
            .iter()
            .find(|row| row.descriptor.movie_id == movie_id)
    }

    fn row_mut(&mut self, movie_id: u16) -> Option<&mut MovieRow> {
        self.rows
            .iter_mut()
            .find(|row| row.descriptor.movie_id == movie_id)
    }

    fn selected_row(&self) -> Option<&MovieRow> {
        self.selected.and_then(|movie_id| self.row(movie_id))
    }

    fn selected_row_mut(&mut self) -> Option<&mut MovieRow> {
        let selected = self.selected?;
        self.row_mut(selected)
    }
}

impl Drop for MovieWorkspace {
    fn drop(&mut self) {
        self.stop_movie();
    }
}

fn installed_rows() -> Vec<MovieRow> {
    (1..=10)
        .filter_map(|movie_id| match resolve_movie(movie_id) {
            Ok(MovieSelection::File(descriptor)) => Some(MovieRow {
                descriptor,
                availability: MovieAvailability::Checking,
                metadata: MovieMetadataState::NotRequested,
            }),
            Ok(MovieSelection::NoOp) | Err(_) => None,
        })
        .collect()
}

fn spawn_catalog(path: PathBuf) -> Result<LoaderTask, String> {
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let (sender, updates) = sync_channel(UPDATE_DEPTH);
    let thread = std::thread::Builder::new()
        .name("lycoris-movie-catalog".to_owned())
        .spawn(move || {
            let result = open_source(&path, DEFAULT_READ_LIMIT)
                .map_err(|_| "Invalid game source".to_owned())
                .and_then(|source| scan_catalog(source.as_ref(), &path, &worker_cancel));
            if !worker_cancel.load(Ordering::Acquire) {
                let _ = sender.send(LoaderUpdate::Catalog(result));
            }
        })
        .map_err(|error| format!("movie catalog worker could not start: {error}"))?;
    Ok(LoaderTask {
        cancel,
        updates,
        thread: Some(thread),
        label: "Scanning movie catalog…",
    })
}

fn scan_catalog(
    source: &dyn AssetSource,
    path: &Path,
    cancel: &AtomicBool,
) -> Result<CatalogResult, String> {
    let revision = source.revision().map_err(|error| error.to_string())?;
    let identity = crate::catalog::identify(source, &path.display().to_string())
        .map_err(|_| "Invalid game source".to_owned());
    let indices = source.indices();
    let mut rows = Vec::with_capacity(10);
    for row in installed_rows() {
        if cancel.load(Ordering::Acquire) {
            return Err("movie catalog cancelled".to_owned());
        }
        let movie_id = row.descriptor.movie_id;
        let disk = row.descriptor.disk_index;
        let availability = if !indices.contains(&disk) {
            MovieAvailability::Missing
        } else {
            match source.size(disk) {
                Ok(0) => MovieAvailability::Missing,
                Ok(bytes) => MovieAvailability::Available { bytes },
                Err(error) => MovieAvailability::Failed(error.to_string()),
            }
        };
        rows.push((movie_id, availability));
    }
    source
        .validate_revision(&revision)
        .map_err(|error| error.to_string())?;
    Ok(CatalogResult {
        revision,
        identity,
        rows,
    })
}

fn spawn_metadata(
    path: PathBuf,
    revision: SourceRevision,
    descriptor: MovieDescriptor,
    bytes: u64,
) -> Result<LoaderTask, String> {
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let (sender, updates) = sync_channel(UPDATE_DEPTH);
    let movie_id = descriptor.movie_id;
    let thread = std::thread::Builder::new()
        .name("lycoris-movie-metadata".to_owned())
        .spawn(move || {
            let result = open_source(&path, DEFAULT_READ_LIMIT)
                .map_err(|_| "Invalid game source".to_owned())
                .and_then(|source| {
                    source
                        .validate_revision(&revision)
                        .map_err(|error| error.to_string())?;
                    scan_metadata(
                        source.as_ref(),
                        &revision,
                        descriptor,
                        bytes,
                        &worker_cancel,
                    )
                });
            if !worker_cancel.load(Ordering::Acquire) {
                let _ = sender.send(LoaderUpdate::Metadata { movie_id, result });
            }
        })
        .map_err(|error| format!("movie metadata worker could not start: {error}"))?;
    Ok(LoaderTask {
        cancel,
        updates,
        thread: Some(thread),
        label: "Reading movie metadata…",
    })
}

fn scan_metadata(
    source: &dyn AssetSource,
    revision: &SourceRevision,
    descriptor: MovieDescriptor,
    bytes: u64,
    cancel: &AtomicBool,
) -> Result<MovieMetadata, String> {
    if bytes == 0 {
        return Err("the selected movie is unavailable in this source".to_owned());
    }
    let mut decryptor =
        MovieDecryptor::new(MOVIE_CIPHER_KEY, 0).map_err(|error| error.to_string())?;
    let mut demuxer = PssDemuxer::retail();
    let scan_limit = bytes.min(METADATA_SCAN_BYTES);
    let mut offset = 0_u64;
    let mut sequence = None;
    let mut audio = None;
    while offset < scan_limit && (sequence.is_none() || audio.is_none()) {
        if cancel.load(Ordering::Acquire) {
            return Err("movie metadata read cancelled".to_owned());
        }
        let length = metadata_read_length(scan_limit - offset);
        let encrypted = source
            .read_range(descriptor.disk_index, offset, length)
            .map_err(|error| error.to_string())?;
        if encrypted.len() != usize::try_from(length).map_err(|_| "movie read length overflow")? {
            return Err("movie source returned a short metadata read".to_owned());
        }
        let mut decrypted = Vec::with_capacity(encrypted.len());
        decryptor
            .push(&encrypted, &mut decrypted)
            .map_err(|error| error.to_string())?;
        for event in demuxer
            .push(&decrypted)
            .map_err(|error| error.to_string())?
        {
            match event {
                DemuxEvent::SequenceHeader(header) => sequence = Some(header),
                DemuxEvent::Audio(packet) => {
                    let kind = match packet {
                        AudioPacket::Pcm { .. } => MovieAudioKind::Pcm,
                        AudioPacket::Sac { .. } => MovieAudioKind::Sac,
                    };
                    if audio.is_some_and(|existing| existing != kind) {
                        return Err("movie prefix contains mixed PCM and SAC selectors".to_owned());
                    }
                    audio = Some(kind);
                }
                DemuxEvent::Video(_) | DemuxEvent::ProgramEnd { .. } => {}
            }
        }
        offset = offset
            .checked_add(length)
            .ok_or("movie metadata offset overflow")?;
    }
    source
        .validate_revision(revision)
        .map_err(|error| error.to_string())?;
    let sequence = sequence.ok_or_else(|| {
        format!(
            "no MPEG-2 sequence header in the first {}",
            format_bytes(scan_limit)
        )
    })?;
    let audio = audio.ok_or_else(|| {
        format!(
            "no private PCM/SAC selector in the first {}",
            format_bytes(scan_limit)
        )
    })?;
    Ok(MovieMetadata {
        width: sequence.width,
        height: sequence.height,
        aspect_ratio_code: sequence.aspect_ratio_code,
        frame_rate: sequence.frame_rate,
        audio,
        scanned_bytes: offset,
    })
}

fn frame_rate_label(rate: FrameRate) -> String {
    if rate.denominator == 1 {
        format!("{} fps", rate.numerator)
    } else {
        format!("{}/{} fps", rate.numerator, rate.denominator)
    }
}

/// One presenter timing row per UI pass for diagnosing movie playback latency.
///
/// Off unless `LYCORIS_CADENCE_PROBE` names a file; a diagnostic only, and
/// nothing reads it back into selection or pacing. Columns:
/// `mov,ms,frame,taken,audio_target,ready_queue,audio_queue,upload_us,
/// present_us,decoded,presented`.
fn trace_present_pass(
    frame: Option<u64>,
    taken: usize,
    gate: &PictureGate,
    status: &MovieStatus,
    upload_micros: u128,
    present_micros: Option<u128>,
) {
    if !crate::metrics::cadence_probe::enabled() {
        return;
    }
    crate::metrics::cadence_probe::record(
        "mov",
        &format!(
            "{},{taken},{},{},{},{upload_micros},{},{},{}",
            frame.map_or(-1_i64, |index| index as i64),
            gate.audio_target.map_or(-1_i64, |target| target as i64),
            status.video_frames_queue.queued,
            status.audio_blocks_queue.queued,
            present_micros.map_or_else(String::new, |value| value.to_string()),
            status.decoded_frames,
            status.presented_frames,
        ),
    );
}

/// Share of the observed error folded into the tracked position each pass.
///
/// At sixty passes a second this pulls a one-callback offset out in about a
/// third of a second and passes a permanent rate difference through unchanged,
/// so the filter's long-run rate is the endpoint's own and nothing drifts.
const CLOCK_CORRECTION: f64 = 0.05;

/// Share of a newly measured pass interval folded into the tracked one.
const PASS_PERIOD_WEIGHT: f64 = 0.1;

/// Longest gap still treated as an ordinary pass when tracking the pass
/// interval. Anything above it is a stall, not the display's period.
const MAX_PASS_PERIOD: f64 = 0.1;

#[derive(Debug, Clone, Copy, Default)]
struct MovieClockFilter {
    last: Option<Instant>,
    position: Option<f64>,
    /// Exponential mean of the interval between passes, in seconds.
    pass_period: f64,
}

impl MovieClockFilter {
    fn reset(&mut self) {
        self.last = None;
        self.position = None;
    }

    /// Track `observed` (the endpoint's consumed sample) at `now` and return
    /// the position picture eligibility is decided from.
    fn sample(&mut self, now: Instant, observed: f64, rate: f64, tolerance: f64) -> f64 {
        let elapsed = self
            .last
            .map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f64());
        self.last = Some(now);
        if elapsed > 0.0 && elapsed <= MAX_PASS_PERIOD {
            self.pass_period = if self.pass_period > 0.0 {
                self.pass_period + (elapsed - self.pass_period) * PASS_PERIOD_WEIGHT
            } else {
                elapsed
            };
        }
        let filtered = Self::step(self.position, elapsed, observed, rate, tolerance);
        self.position = Some(filtered);
        filtered
    }

    /// The tracked interval between UI passes, in seconds. Zero until two
    /// passes have been seen.
    fn pass_period_seconds(&self) -> f64 {
        self.pass_period.min(MAX_PASS_PERIOD)
    }

    /// Half a pass, in endpoint samples: the lead that makes a picture appear
    /// on the pass **nearest** its due time instead of the first pass after it.
    ///
    /// Without it the presenter is a coin toss on a display whose refresh
    /// divides the picture rate exactly, which is the ordinary case: a 30 fps
    /// movie is due every second pass of a 60 Hz display, so each due instant
    /// falls arbitrarily close to a pass, and a few milliseconds of jitter in
    /// when the pass samples the clock decides whether the picture waits
    /// another refresh. Measured on 500/1 after everything else was fixed, 37 %
    /// of pictures were still one refresh early or late for exactly this
    /// reason. Leading by half a pass moves the decision boundary to the middle
    /// of the gap between two passes, which is the furthest it can be from
    /// either. The lead is at most half a refresh of picture — 8 ms here, a
    /// quarter of one picture — and it is a *display* phase correction, not a
    /// change of clock: which picture is due is still the endpoint's answer.
    ///
    /// The lead alone is not sufficient, because it shifts the decision
    /// boundary by a constant and cannot know where that constant lands: on an
    /// idle machine the boundary settled *on* the pass grid instead of between
    /// two passes and every twentieth picture waited an extra refresh. What
    /// makes the cadence stable is [`PictureGate::cadence_due`], which measures
    /// the wait from the previous picture rather than from an absolute
    /// threshold; the lead then guarantees the clock has already named the next
    /// picture by the time that wait expires.
    fn presentation_lead_samples(&self, rate: f64) -> f64 {
        0.5 * self.pass_period_seconds() * rate
    }

    /// The rule as a pure value, so it can be tested without a device.
    fn step(previous: Option<f64>, elapsed: f64, observed: f64, rate: f64, tolerance: f64) -> f64 {
        let Some(previous) = previous else {
            return observed;
        };
        let predicted = previous + elapsed.max(0.0) * rate;
        let error = observed - predicted;
        if error.abs() > tolerance {
            return observed;
        }
        // Never backwards: a picture already shown is not unshown, and the
        // gate is monotone in the target it is given.
        (predicted + error * CLOCK_CORRECTION).max(previous)
    }
}

/// Pictures the presenter may fall behind the movie clock before it starts
/// skipping. Two pictures is 67 ms at the movie's own rate, inside the
/// lip-sync tolerance, and it is what keeps a host pass that found no ready
/// picture from costing the viewer the next one.
const MAX_PICTURE_LAG_FRAMES: u64 = 2;

#[derive(Debug, Clone, Copy, Default)]
struct PictureGate {
    /// Decoder EOF and drained audio permit an authored-rate picture tail.
    drain_due: bool,
    /// The MPEG sequence header has been seen.
    has_sequence: bool,
    /// A movie endpoint exists for this epoch.
    has_clock: bool,
    /// The newest picture index the consumed audio has already passed.
    audio_target: Option<u64>,
    /// The wall-clock fallback says one frame interval has elapsed.
    wall_due: bool,
    /// A picture period, less half a pass, has elapsed since the last picture
    /// reached the texture — so this pass is the one nearest the next
    /// picture's due time rather than the one before it.
    ///
    /// This is the phase lock. Deciding purely on "the clock has passed the
    /// next index" compares two stepped quantities — a device counter that
    /// advances one callback at a time and a sampler that runs on the
    /// display's grid — and on a display whose refresh divides the picture
    /// rate exactly (30 fps on 60 Hz: the ordinary case) the boundary between
    /// "this pass" and "the next" sits at a fixed offset from the grid that
    /// nothing chooses. Land near a pass and a few milliseconds of jitter
    /// decides each picture's refresh: measured, one picture in twenty waited
    /// an extra refresh on an idle machine and 37 % were early or late on a
    /// loaded one. Measuring the wait from the previous picture instead makes
    /// the rhythm self-locking — at 30 fps on 60 Hz the next picture becomes
    /// due 1.5 refreshes after the last, which is unambiguously the second
    /// refresh — while the clock still decides *which* picture and whether
    /// there is one at all. A backlog of more than one picture bypasses it, so
    /// nothing can stall behind it.
    cadence_due: bool,
}

impl PictureGate {
    /// `candidate` is the index of the newest picture taken so far in this
    /// pass (or the last presented one), `taken` how many this pass has taken.
    fn eligible(&self, candidate: Option<u64>, taken: usize) -> bool {
        if self.drain_due {
            // Physical audio EOF can precede the final picture PTS. Extend
            // presentation at the authored sequence rate, one picture at a
            // time, rather than treating decoder EOF as a VSync.
            return self.wall_due && taken == 0;
        }
        if !self.has_sequence {
            return taken == 0;
        }
        match self.audio_target {
            // Behind the movie clock: take the next picture, and a further one
            // only once the backlog is larger than [`MAX_PICTURE_LAG_FRAMES`].
            //
            // Only the newest picture a pass takes is uploaded, so every extra
            // take is a picture the viewer never sees. Taking every picture the
            // clock has passed therefore threw one away after each pass that
            // found nothing ready — which, at a host pass rate close to the
            // movie's own rate, is most of them. Tolerating a small, bounded
            // lag instead shows every picture, and a real stall is still
            // bounded because a larger backlog is skipped down to the
            // tolerance inside one pass.
            Some(target) if taken == 0 => candidate.is_none_or(|frame| {
                frame < target && (self.cadence_due || frame.saturating_add(1) < target)
            }),
            Some(target) => {
                candidate.is_none_or(|frame| frame.saturating_add(MAX_PICTURE_LAG_FRAMES) < target)
            }
            // An endpoint exists but has not started: exactly the first
            // picture, which is what the engine's audio prime makes visible.
            None if self.has_clock => candidate.is_none(),
            None => self.wall_due && taken == 0,
        }
    }
}

fn final_video_drain_due(
    phase: MoviePhase,
    decoded: u64,
    presented: u64,
    audio_drained: bool,
) -> bool {
    phase == MoviePhase::Draining && presented < decoded && audio_drained
}

fn final_picture_painted(
    current: Option<(u64, egui::TextureId)>,
    painted: Option<(u64, egui::TextureId)>,
) -> bool {
    current.is_none_or(|stamp| Some(stamp) == painted)
}

fn audio_finish_due(phase: MoviePhase, pending_audio: bool) -> bool {
    !pending_audio && matches!(phase, MoviePhase::Draining | MoviePhase::Completed)
}

fn metadata_read_length(remaining: u64) -> u64 {
    METADATA_CHUNK_BYTES.min(remaining)
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.2} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn decoder_setting_label(setting: &MovieDecoderSetting) -> String {
    match setting {
        MovieDecoderSetting::SearchPath(program) => format!("PATH program: {program}"),
        MovieDecoderSetting::Explicit(path) => format!("executable: {}", path.display()),
    }
}

fn configured_backend(setting: &MovieDecoderSetting) -> Result<ExternalMpeg2Backend, String> {
    match setting {
        MovieDecoderSetting::Explicit(path) => {
            if !path.is_file() {
                return Err(format!("movie decoder does not exist: {}", path.display()));
            }
            ExternalMpeg2Backend::explicit(path.clone()).map_err(|error| error.to_string())
        }
        MovieDecoderSetting::SearchPath(program) => {
            if !program_on_path(program) {
                return Err(format!("movie decoder {program:?} was not found on PATH"));
            }
            ExternalMpeg2Backend::search_path(program.into()).map_err(|error| error.to_string())
        }
    }
}

fn program_on_path(program: &str) -> bool {
    if program.is_empty() {
        return false;
    }
    let candidate = Path::new(program);
    if candidate.components().count() > 1 {
        return candidate.is_file();
    }
    let extensions: Vec<String> = std::env::var_os("PATHEXT")
        .map(|value| {
            value
                .to_string_lossy()
                .split(';')
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_else(|| vec![".EXE".to_owned()]);
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|directory| {
            directory.join(program).is_file()
                || extensions
                    .iter()
                    .any(|extension| directory.join(format!("{program}{extension}")).is_file())
        })
    })
}

#[cfg(test)]
#[path = "../tests/unit/movie_view/tests.rs"]
mod tests;
