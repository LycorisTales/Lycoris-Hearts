//! Backend-neutral, bounded movie decoding for the Movies and Cutscenes workspaces.
//!
//! The service owns no GPU or audio-device objects. It streams encrypted disc
//! bytes through `lycoris-movie`, sends only MPEG-2 elementary video to an
//! isolated decoder process, and publishes timestamped YUV/PCM into bounded
//! queues. The shell and event adapter remain the owners of presentation and
//! engine feedback.

use lycoris_audio::{
    movie_pcm::{Finish as MoviePcmFinish, MOVIE_PCM_TRANSFER_FRAMES, MoviePcmDecoder},
    transport::StereoFrame,
};
use lycoris_core::DiskIndex;
use lycoris_formats::{
    sac::{Frame, ProbabilityModel, arithmetic::Portable, decoder, pcm_window},
    source::{AssetSource, DEFAULT_READ_LIMIT, open_source},
};
use lycoris_movie::{
    AudioPacket, DemuxEvent, FrameRate, MOVIE_CIPHER_KEY, MovieDecryptor, MovieDescriptor,
    MovieSelection, PssDemuxer, Timestamp90Khz, resolve_movie,
};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fmt,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub const MOVIE_SOURCE_CHUNK_BYTES: u64 = 0x90000;

pub const VIDEO_FRAME_QUEUE_DEPTH: usize = 8;
/// Host-side compressed PES lead. This is separate from the decoded-picture
/// slots: retail PSS interleaves audio after runs of video PES, so three
/// packets made the source worker stall behind presentation and left the shared
/// audio endpoint empty between bursts. Sixty-four packets — about a third of a
/// second — were then too few for the opposite case: while the source worker
/// waits for audio room it produces no video at all, and the compressed lead is
/// the only thing the decoder can live on until it resumes. Two thousand
/// length-bounded packets hold the whole read-ahead the audio queue permits
/// (about 8 s, ~8 MiB at this game's ~4 KiB packets).
pub const VIDEO_PACKET_QUEUE_DEPTH: usize = 2048;

pub const AUDIO_BLOCK_QUEUE_DEPTH: usize = 384;

pub const MOVIE_PCM_PRIME_BYTES: u64 = 0x14000;

pub const MOVIE_SAC_PRIME_BYTES: u64 = 0x4800;

pub const MOVIE_SAC_STREAM_CONTROL: i32 = 32_767;
const STDERR_CAPTURE_BYTES: usize = 64 * 1024;
/// Bound for the copy of the decoder's diagnostics carried in `MovieStatus`.
/// The capture thread keeps at most [`STDERR_CAPTURE_BYTES`]; the reported
/// status keeps a short prefix so a failing decoder cannot grow the UI string
/// without bound.
const STDERR_REPORT_BYTES: usize = 2048;
const WORKER_POLL: Duration = Duration::from_millis(2);
const SAC_PENDING_LIMIT: usize = lycoris_formats::sac::INPUT_CHUNK_BYTES + 128 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScriptOwnerToken {
    pub session_generation: u64,
    pub request_serial: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MovieOwner {
    Manual,
    Script(ScriptOwnerToken),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoviePhase {
    Idle,
    Starting,
    Playing,
    Paused,
    Draining,
    Completed,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MovieFailureStage {
    Configuration,
    Source,
    Decrypt,
    Demux,
    VideoBackend,
    VideoOutput,
    Audio,
    Worker,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieFailure {
    pub stage: MovieFailureStage,
    pub message: String,
}

impl fmt::Display for MovieFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?}: {}", self.stage, self.message)
    }
}

impl std::error::Error for MovieFailure {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    Requested,
    Seek,
    SourceReplacement,
    ServiceDrop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeekReadiness {
    /// Seeking restarts the bounded decrypt/demux pipeline and discards output
    /// before the requested 90 kHz timestamp. No whole-file index is retained.
    RestartFromBeginning,
    Busy,
    Unavailable,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueStatus {
    pub queued: usize,
    pub high_water: usize,
    pub capacity: usize,
}

/// Buckets for [`Histogram`]. Bucket `n` holds `2^(n-1) .. 2^n` microseconds,
/// so bucket 23 is everything at or beyond 4.2 s. Twenty-four `u64` counters
/// cost less than a cache line pair and never allocate while a movie plays.
pub const HISTOGRAM_BUCKETS: usize = 24;

/// Bounded microsecond histogram. Every timing figure a movie report quotes is
/// read out of one of these: they are written from worker threads and from the
/// UI pass, and read by the report, so the counters are atomic and the reader
/// never blocks a producer.
#[derive(Debug, Default)]
pub struct Histogram {
    buckets: [AtomicU64; HISTOGRAM_BUCKETS],
    count: AtomicU64,
    total: AtomicU64,
    max: AtomicU64,
}

impl Histogram {
    pub fn record_micros(&self, micros: u64) {
        let index = usize::try_from(u64::BITS - micros.leading_zeros())
            .unwrap_or(0)
            .min(HISTOGRAM_BUCKETS - 1);
        self.buckets[index].fetch_add(1, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
        self.total.fetch_add(micros, Ordering::Relaxed);
        self.max.fetch_max(micros, Ordering::Relaxed);
    }

    pub fn record(&self, span: Duration) {
        self.record_micros(u64::try_from(span.as_micros()).unwrap_or(u64::MAX));
    }

    /// Record the span since `since` and return the instant this reading was
    /// taken, so a caller measuring an interval can chain readings.
    pub fn record_since(&self, since: Instant) -> Instant {
        let now = Instant::now();
        self.record(now.saturating_duration_since(since));
        now
    }

    #[must_use]
    pub fn snapshot(&self) -> TimingSummary {
        let mut counts = [0_u64; HISTOGRAM_BUCKETS];
        for (slot, bucket) in counts.iter_mut().zip(self.buckets.iter()) {
            *slot = bucket.load(Ordering::Relaxed);
        }
        let count = self.count.load(Ordering::Relaxed);
        TimingSummary {
            count,
            total_micros: self.total.load(Ordering::Relaxed),
            max_micros: self.max.load(Ordering::Relaxed),
            p50_micros: bucket_ceiling(&counts, count, 50),
            p95_micros: bucket_ceiling(&counts, count, 95),
        }
    }
}

/// The upper edge of the bucket the `percent`th sample falls in. A histogram
/// answers with a bound, never with an invented interpolated value.
fn bucket_ceiling(counts: &[u64; HISTOGRAM_BUCKETS], count: u64, percent: u64) -> u64 {
    if count == 0 {
        return 0;
    }
    let target = count.saturating_mul(percent).div_ceil(100).max(1);
    let mut seen = 0_u64;
    for (index, bucket) in counts.iter().enumerate() {
        seen = seen.saturating_add(*bucket);
        if seen >= target {
            return if index == 0 { 1 } else { 1_u64 << index };
        }
    }
    0
}

/// One histogram, read out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimingSummary {
    pub count: u64,
    pub total_micros: u64,
    pub max_micros: u64,
    /// Upper edge of the bucket the median falls in.
    pub p50_micros: u64,
    /// Upper edge of the bucket the 95th percentile falls in.
    pub p95_micros: u64,
}

impl fmt::Display for TimingSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "n={} p50<={:.1}ms p95<={:.1}ms max={:.1}ms mean={:.1}ms",
            self.count,
            self.p50_micros as f64 / 1000.0,
            self.p95_micros as f64 / 1000.0,
            self.max_micros as f64 / 1000.0,
            if self.count == 0 {
                0.0
            } else {
                self.total_micros as f64 / self.count as f64 / 1000.0
            }
        )
    }
}

/// Where a movie's wall time goes. Each field is one [`Histogram`] read out;
/// together they say whether the decoder, the pipes, the bounded queues or the
/// presenter is what paced the movie.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MovieTiming {
    /// Interval between successive pictures leaving the external decoder.
    pub decode_interval: TimingSummary,
    /// Colour conversion of one picture, wherever it runs.
    pub convert: TimingSummary,
    /// Time the decoder's stdout worker waited for a free ready-picture slot.
    /// A large figure here means presentation, not decoding, set the pace.
    pub picture_backpressure: TimingSummary,
    /// Time the single source worker waited for room in the compressed-video
    /// packet queue. While it waits it demuxes no audio.
    pub source_video_backpressure: TimingSummary,
    /// Time the same worker waited for room in the decoded audio-block queue.
    pub source_audio_backpressure: TimingSummary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieStatus {
    pub epoch: u64,
    pub owner: Option<MovieOwner>,
    pub movie_id: Option<u16>,
    pub disk_index: Option<DiskIndex>,
    pub phase: MoviePhase,
    pub failure: Option<MovieFailure>,
    pub stop_reason: Option<StopReason>,
    pub seek_target: Option<Timestamp90Khz>,
    pub sequence: Option<MovieSequence>,
    pub bytes_read: u64,
    pub video_packets: u64,
    pub audio_packets: u64,
    pub decoded_frames: u64,
    pub presented_frames: u64,
    pub decoded_audio_frames: u64,
    pub consumed_audio_frames: u64,
    /// What the audio decoder actually produced, so a perfect set of queue and
    /// device counters can no longer hide a silent stream. See
    /// [`MovieAudioLevel`].
    pub audio_level: MovieAudioLevel,
    /// The active codec has received its console-defined minimum compressed
    /// input. This is never inferred from decoded frame counts.
    pub audio_primed: bool,
    pub video_packets_queue: QueueStatus,
    pub video_frames_queue: QueueStatus,
    pub audio_blocks_queue: QueueStatus,
    pub seek: SeekReadiness,
    /// What the external picture decoder was asked to do and what it reported.
    /// Present from the moment the child is spawned so a report can quote the
    /// exact command line, its exit status and its bounded diagnostics even
    /// when another worker observes the broken pipe first.
    pub backend: Option<BackendDiagnostics>,
    /// Where this movie's wall time went.
    pub timing: MovieTiming,
}

/// Level of the blocks the movie audio decoder published.
///
/// Frames decoded, frames submitted and zero underruns cannot distinguish
/// music from digital silence, so the decoder
/// output's own amplitude is recorded here: the block count, how many of those
/// blocks were entirely zero, the peak absolute sample and the RMS over every
/// sample of both channels. Nothing here changes what is played.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MovieAudioLevel {
    /// Blocks the decoder published to the bounded audio queue.
    pub blocks: u64,
    /// Of those, the blocks in which every sample of both channels was zero.
    pub silent_blocks: u64,
    /// Largest absolute sample value seen, 0..=32768.
    pub peak: u32,
    /// Samples (not frames) the two figures above were taken over.
    pub samples: u64,
    /// Sum of squares of every sample, for [`MovieAudioLevel::rms`].
    pub square_sum: u128,
}

impl MovieAudioLevel {
    /// Root-mean-square over every published sample, in i16 units.
    #[must_use]
    pub fn rms(&self) -> f64 {
        if self.samples == 0 {
            return 0.0;
        }
        ((self.square_sum as f64) / (self.samples as f64)).sqrt()
    }

    /// A decoder that published blocks and never left zero is the silent case
    /// the endpoint counters cannot see.
    #[must_use]
    pub fn silent(&self) -> bool {
        self.blocks != 0 && self.peak == 0
    }
}

impl fmt::Display for MovieAudioLevel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "blocks={} silent_blocks={} peak={} rms={:.1}",
            self.blocks,
            self.silent_blocks,
            self.peak,
            self.rms()
        )
    }
}

/// Bounded record of the external picture-decoder process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackendDiagnostics {
    /// The resolved executable and every argument, space separated.
    pub command: String,
    /// `None` while the child is still running.
    pub exit_status: Option<String>,
    /// The child's stderr, truncated to [`STDERR_REPORT_BYTES`].
    pub stderr: String,
}

impl fmt::Display for BackendDiagnostics {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "decoder command: {}", self.command)?;
        match &self.exit_status {
            Some(status) => write!(formatter, "; {status}")?,
            None => write!(formatter, "; running")?,
        }
        if !self.stderr.is_empty() {
            write!(formatter, "; stderr: {}", self.stderr)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieSequence {
    pub width: u16,
    pub height: u16,
    pub frame_rate: FrameRate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieVideoFrame {
    pub epoch: u64,
    pub index: u64,
    pub pts: Timestamp90Khz,
    pub width: u16,
    pub height: u16,
    /// Console-IPU converted, opaque pixels, ready for the presentation
    /// texture. The colour conversion runs on the decoder's own stdout worker:
    /// it is the picture's own cost, and paying it on the UI thread made the
    /// presenter the slowest stage of a movie and stalled the decoder behind
    /// the two ready-picture slots.
    pub pixels: Box<[egui::Color32]>,
}

pub fn yuv420_bt601_limited(
    yuv420p: &[u8],
    width: u16,
    height: u16,
) -> Result<Vec<egui::Color32>, String> {
    let width = usize::from(width);
    let height = usize::from(height);
    if width == 0 || height == 0 || width % 2 != 0 || height % 2 != 0 {
        return Err("movie YUV420 frame has invalid dimensions".to_owned());
    }
    let y_bytes = width
        .checked_mul(height)
        .ok_or("movie frame size overflow")?;
    let chroma = y_bytes / 4;
    if yuv420p.len() != y_bytes + chroma * 2 {
        return Err("movie decoder returned a malformed YUV420 frame".to_owned());
    }
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(y_bytes)
        .map_err(|_| "movie picture allocation failed")?;
    // The same three integer expressions, evaluated once per possible byte
    // instead of once per pixel, and the planes walked a row at a time so the
    // inner loop indexes nothing that can be out of range. This is arithmetic
    // identity, not an approximation: every table entry is the expression the
    // per-pixel form computed, including the arithmetic shift of a negative
    // product. Measured on the decoder thread at 640x448: 2.85 ms per picture
    // before, 2.41 ms after. The rest is the memory this stage moves — 430 KiB
    // of planes read and 1.1 MiB of pixels written per picture — which no
    // arithmetic change can remove.
    let luma: [i32; 256] = std::array::from_fn(|value| {
        let y = (value as i32 - 16).max(0);
        (0x95 * y) >> 6
    });
    let red_v: [i32; 256] = std::array::from_fn(|value| (0xCC * (value as i32 - 128)) >> 6);
    let green_v: [i32; 256] = std::array::from_fn(|value| (-0x68 * (value as i32 - 128)) >> 6);
    let green_u: [i32; 256] = std::array::from_fn(|value| (-0x32 * (value as i32 - 128)) >> 6);
    let blue_u: [i32; 256] = std::array::from_fn(|value| (0x102 * (value as i32 - 128)) >> 6);
    let (luma_plane, chroma_planes) = yuv420p.split_at(y_bytes);
    let (u_plane, v_plane) = chroma_planes.split_at(chroma);
    let half_width = width / 2;
    for (row, luma_row) in luma_plane.chunks_exact(width).enumerate() {
        let chroma_row = (row / 2) * half_width;
        let Some(u_row) = u_plane.get(chroma_row..chroma_row + half_width) else {
            return Err("movie decoder returned a malformed YUV420 frame".to_owned());
        };
        let Some(v_row) = v_plane.get(chroma_row..chroma_row + half_width) else {
            return Err("movie decoder returned a malformed YUV420 frame".to_owned());
        };
        for (pair, luma_pair) in luma_row.as_chunks::<2>().0.iter().enumerate() {
            let u = usize::from(u_row[pair]);
            let v = usize::from(v_row[pair]);
            let (red, green, blue) = (red_v[v], green_v[v] + green_u[u], blue_u[u]);
            for &sample in luma_pair {
                let lum = luma[usize::from(sample)];
                pixels.push(egui::Color32::from_rgb(
                    ((lum + red + 1) >> 1).clamp(0, 255) as u8,
                    ((lum + green + 1) >> 1).clamp(0, 255) as u8,
                    ((lum + blue + 1) >> 1).clamp(0, 255) as u8,
                ));
            }
        }
    }
    Ok(pixels)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MovieAudioCodec {
    Pcm,
    Sac,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieAudioBlock {
    pub epoch: u64,
    pub codec: MovieAudioCodec,
    pub start_sample: u64,
    pub pts: Option<Timestamp90Khz>,
    /// The compressed-input threshold had been reached before this block's
    /// source packet was decoded. Consumers preserve order and start on the
    /// first marked block.
    pub source_primed: bool,
    pub frames: Box<[StereoFrame]>,
}

/// A factory is `Send`, while the returned `AssetSource` deliberately is not.
/// Opening it inside the source worker keeps all source access on one thread.
pub trait MovieSourceFactory: Send + Sync {
    fn open(&self) -> io::Result<Box<dyn AssetSource>>;
    fn label(&self) -> String;
    /// Loaded lazily when a SAC track is selected; PCM needs no SAC tables.
    fn sac_tables(&self) -> io::Result<Arc<decoder::Tables>> {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "this movie source does not provide SAC decoder tables",
        ))
    }
}

#[derive(Debug, Clone)]
pub struct PathMovieSource {
    path: PathBuf,
    read_limit: u64,
    table_paths: Option<[PathBuf; 3]>,
}

impl PathMovieSource {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            read_limit: DEFAULT_READ_LIMIT,
            table_paths: None,
        }
    }

    /// Part of the source factory's surface; the shipping callers all take
    /// [`DEFAULT_READ_LIMIT`].
    #[allow(dead_code)]
    pub fn with_read_limit(path: PathBuf, read_limit: u64) -> Self {
        Self {
            path,
            read_limit,
            table_paths: None,
        }
    }

    pub fn with_sac_table_files(mut self, paths: Option<[PathBuf; 3]>) -> Self {
        self.table_paths = paths;
        self
    }

    #[allow(dead_code)]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl MovieSourceFactory for PathMovieSource {
    fn open(&self) -> io::Result<Box<dyn AssetSource>> {
        open_source(&self.path, self.read_limit)
    }

    fn label(&self) -> String {
        self.path.display().to_string()
    }

    fn sac_tables(&self) -> io::Result<Arc<decoder::Tables>> {
        lycoris_audio::sac_tables::resolve(self.table_paths.as_ref(), Some(&self.path))
            .map(|resolved| resolved.tables)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendLocator {
    Explicit(PathBuf),
    /// Resolve this executable name with the child process's `PATH`. The
    /// service does not guess a platform-specific bundled location.
    SearchPath(OsString),
}

#[derive(Debug, Clone)]
enum BackendArguments {
    Ffmpeg,
    #[cfg(test)]
    Helper(Vec<OsString>),
}

#[derive(Debug, Clone)]
pub struct ExternalMpeg2Backend {
    locator: BackendLocator,
    arguments: BackendArguments,
}

impl ExternalMpeg2Backend {
    pub fn explicit(path: PathBuf) -> Result<Self, MovieFailure> {
        if path.as_os_str().is_empty() {
            return Err(MovieFailure {
                stage: MovieFailureStage::Configuration,
                message: "movie decoder path is empty".to_owned(),
            });
        }
        Ok(Self {
            locator: BackendLocator::Explicit(path),
            arguments: BackendArguments::Ffmpeg,
        })
    }

    pub fn search_path(program: OsString) -> Result<Self, MovieFailure> {
        if program.is_empty() {
            return Err(MovieFailure {
                stage: MovieFailureStage::Configuration,
                message: "movie decoder PATH name is empty".to_owned(),
            });
        }
        Ok(Self {
            locator: BackendLocator::SearchPath(program),
            arguments: BackendArguments::Ffmpeg,
        })
    }

    /// Which locator the user's setting resolved to. `BackendDiagnostics`
    /// carries the resolved command line, so nothing reads this today.
    #[allow(dead_code)]
    pub fn locator(&self) -> &BackendLocator {
        &self.locator
    }

    fn executable(&self) -> &OsStr {
        match &self.locator {
            BackendLocator::Explicit(path) => path.as_os_str(),
            BackendLocator::SearchPath(program) => program,
        }
    }

    /// The argument list, resolved against this executable's option set. The
    /// caller both spawns this and records it, so the report and the child
    /// can never disagree about what was run.
    fn argument_list(&self) -> Vec<OsString> {
        match &self.arguments {
            BackendArguments::Ffmpeg => {
                // MPEG-2 elementary video is the only child input. Raw planar
                // output gives the app a fixed `width * height * 3 / 2` frame;
                // audio never enters the external process.
                let mut arguments: Vec<OsString> = [
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nostdin",
                    // The input format is known, so keep the demuxer's probe
                    // window small to avoid delaying video behind audio.
                    // These options preserve decoder frame ordering; buffering
                    // and low-delay flags can discard or reorder B-pictures.
                    "-probesize",
                    "32768",
                    "-analyzeduration",
                    "0",
                    "-f",
                    "mpegvideo",
                    "-i",
                    "pipe:0",
                    "-map",
                    "0:v:0",
                    "-an",
                    "-sn",
                    "-dn",
                ]
                .iter()
                .map(OsString::from)
                .collect();
                for option in FrameSyncOption::resolve(self.executable()).arguments() {
                    arguments.push(OsString::from(option));
                }
                for option in ["-pix_fmt", "yuv420p", "-f", "rawvideo", "pipe:1"] {
                    arguments.push(OsString::from(option));
                }
                arguments
            }
            #[cfg(test)]
            BackendArguments::Helper(arguments) => arguments.clone(),
        }
    }

    fn command(&self, arguments: &[OsString]) -> Command {
        let mut command = Command::new(self.executable());
        command.args(arguments);
        hide_child_window(&mut command);
        command
    }
}

#[cfg(windows)]
fn hide_child_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn hide_child_window(_command: &mut Command) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameSyncOption {
    FpsModePassthrough,
    VsyncZero,
}

impl FrameSyncOption {
    fn arguments(self) -> [&'static str; 2] {
        match self {
            Self::FpsModePassthrough => ["-fps_mode", "passthrough"],
            Self::VsyncZero => ["-vsync", "0"],
        }
    }

    /// Ask the executable itself. An FFmpeg invocation with no output file
    /// rejects the argument list before it opens anything, so this costs one
    /// short-lived child and never touches the movie source. The answer is
    /// cached per executable for the life of the process.
    fn resolve(executable: &OsStr) -> Self {
        static CACHE: OnceLock<Mutex<HashMap<OsString, FrameSyncOption>>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Some(cached) = lock(cache).get(executable) {
            return *cached;
        }
        let resolved = Self::probe(executable);
        lock(cache).insert(executable.to_os_string(), resolved);
        resolved
    }

    fn probe(executable: &OsStr) -> Self {
        let mut command = Command::new(executable);
        command
            .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            .args(Self::FpsModePassthrough.arguments())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hide_child_window(&mut command);
        match command.output() {
            Ok(output) => Self::classify(&output.stderr),
            // A missing or unusable executable is reported by the real spawn,
            // with the configured locator in the message.
            Err(_) => Self::FpsModePassthrough,
        }
    }

    /// FFmpeg reports an unknown option before it reports the missing output
    /// file, so an accepted `-fps_mode` leaves nothing about that option on
    /// stderr. Anything else means the option parsed.
    fn classify(stderr: &[u8]) -> Self {
        if String::from_utf8_lossy(stderr).contains("Unrecognized option") {
            Self::VsyncZero
        } else {
            Self::FpsModePassthrough
        }
    }
}

fn describe_command(executable: &OsStr, arguments: &[OsString]) -> String {
    let mut described = executable.to_string_lossy().into_owned();
    for argument in arguments {
        described.push(' ');
        described.push_str(&argument.to_string_lossy());
    }
    described
}

#[derive(Clone)]
pub struct MovieStartRequest {
    pub owner: MovieOwner,
    pub movie_id: u16,
    pub source: Arc<dyn MovieSourceFactory>,
    pub backend: ExternalMpeg2Backend,
    pub seek_target: Option<Timestamp90Khz>,
}

impl MovieStartRequest {
    pub fn new(
        owner: MovieOwner,
        movie_id: u16,
        source: Arc<dyn MovieSourceFactory>,
        backend: ExternalMpeg2Backend,
    ) -> Self {
        Self {
            owner,
            movie_id,
            source,
            backend,
            seek_target: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    AlreadyActive { owner: MovieOwner, movie_id: u16 },
    InvalidMovie(String),
    Worker(String),
}

impl fmt::Display for StartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyActive { owner, movie_id } => {
                write!(
                    formatter,
                    "movie {movie_id} is already active for {owner:?}"
                )
            }
            Self::InvalidMovie(message) | Self::Worker(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for StartError {}

#[derive(Debug, Default)]
struct QueueNumbers {
    queued: usize,
    high_water: usize,
}

#[derive(Debug)]
struct TrackedSender<T> {
    sender: SyncSender<T>,
    numbers: Arc<Mutex<QueueNumbers>>,
    capacity: usize,
}

struct TrackedReceiver<T> {
    receiver: Receiver<T>,
    numbers: Arc<Mutex<QueueNumbers>>,
    capacity: usize,
}

impl<T> Clone for TrackedSender<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            numbers: Arc::clone(&self.numbers),
            capacity: self.capacity,
        }
    }
}

fn tracked_channel<T>(capacity: usize) -> (TrackedSender<T>, TrackedReceiver<T>) {
    let (sender, receiver) = mpsc::sync_channel(capacity);
    let numbers = Arc::new(Mutex::new(QueueNumbers::default()));
    (
        TrackedSender {
            sender,
            numbers: Arc::clone(&numbers),
            capacity,
        },
        TrackedReceiver {
            receiver,
            numbers,
            capacity,
        },
    )
}

impl<T> TrackedSender<T> {
    fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        let mut numbers = lock(&self.numbers);
        match self.sender.try_send(value) {
            Ok(()) => {
                numbers.queued += 1;
                numbers.high_water = numbers.high_water.max(numbers.queued);
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn send_until_open(
        &self,
        mut value: T,
        cancel: &AtomicBool,
        paused: Option<&AtomicBool>,
    ) -> Result<(), SendAbort> {
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(SendAbort::Cancelled);
            }
            if paused.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                thread::sleep(WORKER_POLL);
                continue;
            }
            match self.try_send(value) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Full(returned)) => {
                    value = returned;
                    thread::sleep(WORKER_POLL);
                }
                Err(TrySendError::Disconnected(_)) => return Err(SendAbort::Disconnected),
            }
        }
    }

    /// The receiver half reports every queue a status names; this exists so
    /// both halves of a tracked channel answer the same question.
    #[allow(dead_code)]
    fn status(&self) -> QueueStatus {
        let numbers = lock(&self.numbers);
        QueueStatus {
            queued: numbers.queued,
            high_water: numbers.high_water,
            capacity: self.capacity,
        }
    }
}

impl<T> TrackedReceiver<T> {
    fn try_recv(&self) -> Result<T, TryRecvError> {
        let mut numbers = lock(&self.numbers);
        let value = self.receiver.try_recv()?;
        numbers.queued = numbers.queued.saturating_sub(1);
        Ok(value)
    }

    fn status(&self) -> QueueStatus {
        let numbers = lock(&self.numbers);
        QueueStatus {
            queued: numbers.queued,
            high_water: numbers.high_water,
            capacity: self.capacity,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SendAbort {
    Cancelled,
    Disconnected,
}

#[derive(Debug, Clone, Copy, Default)]
struct VideoClock {
    sequence: Option<MovieSequence>,
    first_pts: Option<Timestamp90Khz>,
}

/// Which failure a report should name when several workers observe the same
/// incident. A bounded queue whose peer thread has gone is a *consequence*: it
/// says nothing about why. The first root cause always replaces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FailureRank {
    Consequence,
    Root,
}

struct SharedProgress {
    failure: Mutex<Option<(FailureRank, MovieFailure)>>,
    backend: Mutex<Option<BackendDiagnostics>>,
    /// Set by `stop`, `seek` and drop before `cancel`. It separates an owner
    /// request from a cancellation another worker raised because it failed;
    /// only the former suppresses failure reporting.
    requested_stop: AtomicBool,
    video_clock: Mutex<VideoClock>,
    backend_started: AtomicBool,
    source_done: AtomicBool,
    video_done: AtomicBool,
    bytes_read: AtomicU64,
    video_packets: AtomicU64,
    audio_packets: AtomicU64,
    decoded_frames: AtomicU64,
    presented_frames: AtomicU64,
    decoded_audio_frames: AtomicU64,
    consumed_audio_frames: AtomicU64,
    /// [`MovieAudioLevel`], as four atomics the publishing worker updates once
    /// per block. `audio_square_sum` is a `u64`: a saturating add bounds it,
    /// and 2^63 covers 8.6e12 full-scale samples (over two years of stereo
    /// 48 kHz), so it cannot wrap inside a movie.
    audio_blocks: AtomicU64,
    audio_silent_blocks: AtomicU64,
    audio_peak: AtomicU64,
    audio_samples: AtomicU64,
    audio_square_sum: AtomicU64,
    compressed_audio_bytes: AtomicU64,
    audio_primed: AtomicBool,
    audio_codec: AtomicU8,
    decode_interval: Histogram,
    convert: Histogram,
    picture_backpressure: Histogram,
    source_video_backpressure: Histogram,
    source_audio_backpressure: Histogram,
}

impl SharedProgress {
    fn new() -> Self {
        Self {
            failure: Mutex::new(None),
            backend: Mutex::new(None),
            requested_stop: AtomicBool::new(false),
            video_clock: Mutex::new(VideoClock::default()),
            backend_started: AtomicBool::new(false),
            source_done: AtomicBool::new(false),
            video_done: AtomicBool::new(false),
            bytes_read: AtomicU64::new(0),
            video_packets: AtomicU64::new(0),
            audio_packets: AtomicU64::new(0),
            decoded_frames: AtomicU64::new(0),
            presented_frames: AtomicU64::new(0),
            decoded_audio_frames: AtomicU64::new(0),
            consumed_audio_frames: AtomicU64::new(0),
            audio_blocks: AtomicU64::new(0),
            audio_silent_blocks: AtomicU64::new(0),
            audio_peak: AtomicU64::new(0),
            audio_samples: AtomicU64::new(0),
            audio_square_sum: AtomicU64::new(0),
            compressed_audio_bytes: AtomicU64::new(0),
            audio_primed: AtomicBool::new(false),
            audio_codec: AtomicU8::new(0),
            decode_interval: Histogram::default(),
            convert: Histogram::default(),
            picture_backpressure: Histogram::default(),
            source_video_backpressure: Histogram::default(),
            source_audio_backpressure: Histogram::default(),
        }
    }

    /// Measure one published block. `i16::MIN.unsigned_abs()` is 32768, which
    /// is why the peak is carried as a `u32` rather than an `i16`.
    fn record_audio_level(&self, frames: &[StereoFrame]) {
        let mut peak = 0_u32;
        let mut square_sum = 0_u64;
        for frame in frames {
            for sample in frame {
                let magnitude = u32::from(sample.unsigned_abs());
                peak = peak.max(magnitude);
                square_sum = square_sum.saturating_add(u64::from(magnitude) * u64::from(magnitude));
            }
        }
        self.audio_blocks.fetch_add(1, Ordering::AcqRel);
        if peak == 0 {
            self.audio_silent_blocks.fetch_add(1, Ordering::AcqRel);
        }
        self.audio_peak.fetch_max(u64::from(peak), Ordering::AcqRel);
        self.audio_samples
            .fetch_add((frames.len() as u64).saturating_mul(2), Ordering::AcqRel);
        self.audio_square_sum
            .fetch_add(square_sum, Ordering::AcqRel);
    }

    fn audio_level(&self) -> MovieAudioLevel {
        MovieAudioLevel {
            blocks: self.audio_blocks.load(Ordering::Acquire),
            silent_blocks: self.audio_silent_blocks.load(Ordering::Acquire),
            peak: u32::try_from(self.audio_peak.load(Ordering::Acquire)).unwrap_or(u32::MAX),
            samples: self.audio_samples.load(Ordering::Acquire),
            square_sum: u128::from(self.audio_square_sum.load(Ordering::Acquire)),
        }
    }

    fn timing(&self) -> MovieTiming {
        MovieTiming {
            decode_interval: self.decode_interval.snapshot(),
            convert: self.convert.snapshot(),
            picture_backpressure: self.picture_backpressure.snapshot(),
            source_video_backpressure: self.source_video_backpressure.snapshot(),
            source_audio_backpressure: self.source_audio_backpressure.snapshot(),
        }
    }

    fn fail(&self, stage: MovieFailureStage, error: impl fmt::Display) {
        self.record_failure(FailureRank::Root, stage, error);
    }

    /// The first failure of the highest rank seen so far wins. A worker that
    /// only noticed a peer's queue going away therefore never hides the
    /// decoder error that made the peer exit.
    fn record_failure(
        &self,
        rank: FailureRank,
        stage: MovieFailureStage,
        error: impl fmt::Display,
    ) {
        let mut failure = lock(&self.failure);
        let replace = match &*failure {
            None => true,
            Some((existing, _)) => *existing < rank,
        };
        if replace {
            *failure = Some((
                rank,
                MovieFailure {
                    stage,
                    message: error.to_string(),
                },
            ));
        }
    }

    fn failure(&self) -> Option<MovieFailure> {
        lock(&self.failure)
            .as_ref()
            .map(|(_, failure)| failure.clone())
    }

    fn backend_diagnostics(&self) -> Option<BackendDiagnostics> {
        lock(&self.backend).clone()
    }

    fn record_backend_command(&self, command: String) {
        *lock(&self.backend) = Some(BackendDiagnostics {
            command,
            exit_status: None,
            stderr: String::new(),
        });
    }

    fn record_backend_outcome(&self, exit_status: Option<String>, stderr: String) {
        if let Some(backend) = lock(&self.backend).as_mut() {
            backend.exit_status = exit_status;
            backend.stderr = stderr;
        }
    }

    fn record_compressed_audio(
        &self,
        codec: MovieAudioCodec,
        payload_bytes: usize,
    ) -> Result<bool, MovieFailure> {
        let payload_bytes = u64::try_from(payload_bytes).map_err(|_| MovieFailure {
            stage: MovieFailureStage::Audio,
            message: "movie compressed-audio byte count exceeds u64".to_owned(),
        })?;
        let current = self.compressed_audio_bytes.load(Ordering::Acquire);
        let total = current
            .checked_add(payload_bytes)
            .ok_or_else(|| MovieFailure {
                stage: MovieFailureStage::Audio,
                message: "movie compressed-audio byte counter overflow".to_owned(),
            })?;
        self.compressed_audio_bytes.store(total, Ordering::Release);
        let threshold = match codec {
            MovieAudioCodec::Pcm => MOVIE_PCM_PRIME_BYTES,
            MovieAudioCodec::Sac => MOVIE_SAC_PRIME_BYTES,
        };
        if total >= threshold {
            self.audio_primed.store(true, Ordering::Release);
        }
        Ok(self.audio_primed.load(Ordering::Acquire))
    }
}

struct Runtime {
    request: MovieStartRequest,
    descriptor: MovieDescriptor,
    epoch: u64,
    cancel: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    shared: Arc<SharedProgress>,
    source_thread: Option<JoinHandle<()>>,
    video_thread: Option<JoinHandle<()>>,
    video_packet_status: Arc<Mutex<QueueNumbers>>,
    video_frames: TrackedReceiver<MovieVideoFrame>,
    audio_blocks: TrackedReceiver<MovieAudioBlock>,
}

pub struct MovieService {
    epoch: u64,
    runtime: Option<Runtime>,
    last: MovieStatus,
}

impl Default for MovieService {
    fn default() -> Self {
        Self::new()
    }
}

impl MovieService {
    pub fn new() -> Self {
        Self {
            epoch: 0,
            runtime: None,
            last: idle_status(0),
        }
    }

    pub fn start(&mut self, request: MovieStartRequest) -> Result<u64, StartError> {
        self.reap_finished();
        if let Some(runtime) = &self.runtime
            && runtime_is_active(runtime)
        {
            return Err(StartError::AlreadyActive {
                owner: runtime.request.owner,
                movie_id: runtime.request.movie_id,
            });
        }
        if self.runtime.is_some() {
            self.stop_internal(StopReason::SourceReplacement);
        }

        let selection = resolve_movie(request.movie_id)
            .map_err(|error| StartError::InvalidMovie(error.to_string()))?;
        self.epoch = self.epoch.wrapping_add(1);
        let epoch = self.epoch;
        let MovieSelection::File(descriptor) = selection else {
            self.last = MovieStatus {
                epoch,
                owner: Some(request.owner),
                movie_id: Some(0),
                phase: MoviePhase::Completed,
                ..idle_status(epoch)
            };
            return Ok(epoch);
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(SharedProgress::new());
        let (video_packets_tx, video_packets_rx) =
            tracked_channel::<Vec<u8>>(VIDEO_PACKET_QUEUE_DEPTH);
        let video_packet_status = Arc::clone(&video_packets_tx.numbers);
        let (video_frames_tx, video_frames_rx) =
            tracked_channel::<MovieVideoFrame>(VIDEO_FRAME_QUEUE_DEPTH);
        let (audio_blocks_tx, audio_blocks_rx) =
            tracked_channel::<MovieAudioBlock>(AUDIO_BLOCK_QUEUE_DEPTH);

        let decoder_backend = request.backend.clone();
        let decoder_cancel = Arc::clone(&cancel);
        let decoder_paused = Arc::clone(&paused);
        let decoder_shared = Arc::clone(&shared);
        let seek_target = request.seek_target;
        let video_thread = thread::Builder::new()
            .name(format!("movie-video-{epoch}"))
            .spawn(move || {
                let result = run_video_backend(
                    decoder_backend,
                    epoch,
                    seek_target,
                    video_packets_rx,
                    video_frames_tx,
                    &decoder_cancel,
                    &decoder_paused,
                    &decoder_shared,
                );
                if let Err(failure) = result
                    && !decoder_shared.requested_stop.load(Ordering::Acquire)
                {
                    decoder_shared.fail(failure.stage, failure.message);
                    decoder_cancel.store(true, Ordering::Release);
                }
                decoder_shared.video_done.store(true, Ordering::Release);
            })
            .map_err(|error| StartError::Worker(format!("start movie video worker: {error}")))?;

        let source_factory = Arc::clone(&request.source);
        let source_cancel = Arc::clone(&cancel);
        let source_paused = Arc::clone(&paused);
        let source_shared = Arc::clone(&shared);
        let source_thread = match thread::Builder::new()
            .name(format!("movie-source-{epoch}"))
            .spawn(move || {
                let result = run_source(
                    source_factory,
                    descriptor,
                    epoch,
                    seek_target,
                    video_packets_tx,
                    audio_blocks_tx,
                    &source_cancel,
                    &source_paused,
                    &source_shared,
                );
                if let Err(failure) = result
                    && !source_shared.requested_stop.load(Ordering::Acquire)
                {
                    source_shared.record_failure(
                        failure.rank,
                        failure.failure.stage,
                        failure.failure.message,
                    );
                    source_cancel.store(true, Ordering::Release);
                }
                source_shared.source_done.store(true, Ordering::Release);
            }) {
            Ok(thread) => thread,
            Err(error) => {
                cancel.store(true, Ordering::Release);
                let _ = video_thread.join();
                return Err(StartError::Worker(format!(
                    "start movie source worker: {error}"
                )));
            }
        };

        self.runtime = Some(Runtime {
            request,
            descriptor,
            epoch,
            cancel,
            paused,
            shared,
            source_thread: Some(source_thread),
            video_thread: Some(video_thread),
            video_packet_status,
            video_frames: video_frames_rx,
            audio_blocks: audio_blocks_rx,
        });
        Ok(epoch)
    }

    pub fn stop(&mut self) {
        self.stop_internal(StopReason::Requested);
    }

    pub fn pause(&mut self) -> bool {
        let Some(runtime) = &self.runtime else {
            return false;
        };
        if !runtime_is_active(runtime) {
            return false;
        }
        runtime.paused.store(true, Ordering::Release);
        true
    }

    /// Share the decoder pause latch with the simulation worker so a strict accuracy stop does not wait for the next window pass.
    pub fn pause_flag(&self) -> Option<Arc<AtomicBool>> {
        self.runtime
            .as_ref()
            .map(|runtime| Arc::clone(&runtime.paused))
    }

    pub fn resume(&mut self) -> bool {
        let Some(runtime) = &self.runtime else {
            return false;
        };
        runtime.paused.swap(false, Ordering::AcqRel)
    }

    /// What a seek would do right now. `MovieStatus::seek` reports the same
    /// value every UI pass, so no caller asks separately today.
    #[allow(dead_code)]
    pub fn seek_readiness(&mut self) -> SeekReadiness {
        self.reap_finished();
        let Some(runtime) = &self.runtime else {
            return SeekReadiness::Unavailable;
        };
        if runtime.shared.failure().is_some() {
            SeekReadiness::Unavailable
        } else if runtime.cancel.load(Ordering::Acquire) {
            SeekReadiness::Busy
        } else {
            SeekReadiness::RestartFromBeginning
        }
    }

    pub fn seek(&mut self, target: Timestamp90Khz) -> Result<u64, StartError> {
        self.reap_finished();
        let Some(runtime) = &self.runtime else {
            return Err(StartError::Worker(
                "no movie is available to seek".to_owned(),
            ));
        };
        let mut request = runtime.request.clone();
        request.seek_target = Some(target);
        self.stop_internal(StopReason::Seek);
        self.start(request)
    }

    pub fn try_next_video(&mut self) -> Option<MovieVideoFrame> {
        self.reap_finished();
        let runtime = self.runtime.as_ref()?;
        if runtime.paused.load(Ordering::Acquire) {
            return None;
        }
        loop {
            match runtime.video_frames.try_recv() {
                Ok(frame) if frame.epoch == self.epoch => {
                    runtime
                        .shared
                        .presented_frames
                        .fetch_add(1, Ordering::AcqRel);
                    return Some(frame);
                }
                Ok(_) => {}
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return None,
            }
        }
    }

    pub fn try_next_audio(&mut self) -> Option<MovieAudioBlock> {
        self.reap_finished();
        let runtime = self.runtime.as_ref()?;
        if runtime.paused.load(Ordering::Acquire) {
            return None;
        }
        loop {
            match runtime.audio_blocks.try_recv() {
                Ok(block) if block.epoch == self.epoch => {
                    runtime
                        .shared
                        .consumed_audio_frames
                        .fetch_add(block.frames.len() as u64, Ordering::AcqRel);
                    return Some(block);
                }
                Ok(_) => {}
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return None,
            }
        }
    }

    pub fn status(&mut self) -> MovieStatus {
        self.reap_finished();
        let Some(runtime) = &self.runtime else {
            return self.last.clone();
        };
        runtime_status(runtime)
    }

    fn reap_finished(&mut self) {
        let Some(runtime) = self.runtime.as_mut() else {
            return;
        };
        join_if_finished(&mut runtime.source_thread, &runtime.shared, "source worker");
        join_if_finished(&mut runtime.video_thread, &runtime.shared, "video worker");
    }

    fn stop_internal(&mut self, reason: StopReason) {
        let Some(mut runtime) = self.runtime.take() else {
            return;
        };
        self.epoch = self.epoch.wrapping_add(1);
        runtime.shared.requested_stop.store(true, Ordering::Release);
        runtime.cancel.store(true, Ordering::Release);
        runtime.paused.store(false, Ordering::Release);
        join_worker(&mut runtime.source_thread, &runtime.shared, "source worker");
        join_worker(&mut runtime.video_thread, &runtime.shared, "video worker");
        let mut status = runtime_status(&runtime);
        status.epoch = self.epoch;
        status.phase = MoviePhase::Stopped;
        status.stop_reason = Some(reason);
        status.seek = SeekReadiness::Unavailable;
        self.last = status;
    }
}

impl Drop for MovieService {
    fn drop(&mut self) {
        self.stop_internal(StopReason::ServiceDrop);
    }
}

fn idle_status(epoch: u64) -> MovieStatus {
    MovieStatus {
        epoch,
        owner: None,
        movie_id: None,
        disk_index: None,
        phase: MoviePhase::Idle,
        failure: None,
        stop_reason: None,
        seek_target: None,
        sequence: None,
        bytes_read: 0,
        video_packets: 0,
        audio_packets: 0,
        decoded_frames: 0,
        presented_frames: 0,
        decoded_audio_frames: 0,
        consumed_audio_frames: 0,
        audio_level: MovieAudioLevel::default(),
        audio_primed: false,
        video_packets_queue: QueueStatus::default(),
        video_frames_queue: QueueStatus::default(),
        audio_blocks_queue: QueueStatus::default(),
        seek: SeekReadiness::Unavailable,
        backend: None,
        timing: MovieTiming::default(),
    }
}

fn runtime_status(runtime: &Runtime) -> MovieStatus {
    let failure = runtime.shared.failure();
    let video_packets_queue =
        queue_status_from_numbers(&runtime.video_packet_status, VIDEO_PACKET_QUEUE_DEPTH);
    let video_frames_queue = runtime.video_frames.status();
    let audio_blocks_queue = runtime.audio_blocks.status();
    let workers_done = runtime.shared.source_done.load(Ordering::Acquire)
        && runtime.shared.video_done.load(Ordering::Acquire);
    let phase = if failure.is_some() {
        MoviePhase::Failed
    } else if runtime.cancel.load(Ordering::Acquire) {
        MoviePhase::Stopped
    } else if runtime.paused.load(Ordering::Acquire) {
        MoviePhase::Paused
    } else if workers_done && video_frames_queue.queued == 0 && audio_blocks_queue.queued == 0 {
        MoviePhase::Completed
    } else if workers_done {
        MoviePhase::Draining
    } else if !runtime.shared.backend_started.load(Ordering::Acquire)
        || lock(&runtime.shared.video_clock).sequence.is_none()
    {
        MoviePhase::Starting
    } else {
        MoviePhase::Playing
    };
    MovieStatus {
        epoch: runtime.epoch,
        owner: Some(runtime.request.owner),
        movie_id: Some(runtime.request.movie_id),
        disk_index: Some(runtime.descriptor.disk_index),
        phase,
        failure,
        stop_reason: None,
        seek_target: runtime.request.seek_target,
        sequence: lock(&runtime.shared.video_clock).sequence,
        bytes_read: runtime.shared.bytes_read.load(Ordering::Acquire),
        video_packets: runtime.shared.video_packets.load(Ordering::Acquire),
        audio_packets: runtime.shared.audio_packets.load(Ordering::Acquire),
        decoded_frames: runtime.shared.decoded_frames.load(Ordering::Acquire),
        presented_frames: runtime.shared.presented_frames.load(Ordering::Acquire),
        decoded_audio_frames: runtime.shared.decoded_audio_frames.load(Ordering::Acquire),
        consumed_audio_frames: runtime.shared.consumed_audio_frames.load(Ordering::Acquire),
        audio_level: runtime.shared.audio_level(),
        audio_primed: runtime.shared.audio_primed.load(Ordering::Acquire),
        video_packets_queue,
        video_frames_queue,
        audio_blocks_queue,
        seek: if phase == MoviePhase::Failed || phase == MoviePhase::Stopped {
            SeekReadiness::Unavailable
        } else if workers_done {
            SeekReadiness::Busy
        } else {
            SeekReadiness::RestartFromBeginning
        },
        backend: runtime.shared.backend_diagnostics(),
        timing: runtime.shared.timing(),
    }
}

fn runtime_is_active(runtime: &Runtime) -> bool {
    !runtime.cancel.load(Ordering::Acquire)
        && runtime.shared.failure().is_none()
        && !(runtime.shared.source_done.load(Ordering::Acquire)
            && runtime.shared.video_done.load(Ordering::Acquire))
}

fn queue_status_from_numbers(numbers: &Mutex<QueueNumbers>, capacity: usize) -> QueueStatus {
    let numbers = lock(numbers);
    QueueStatus {
        queued: numbers.queued,
        high_water: numbers.high_water,
        capacity,
    }
}

fn join_if_finished(
    worker: &mut Option<JoinHandle<()>>,
    shared: &SharedProgress,
    label: &'static str,
) {
    if worker.as_ref().is_some_and(JoinHandle::is_finished) {
        join_worker(worker, shared, label);
    }
}

fn join_worker(worker: &mut Option<JoinHandle<()>>, shared: &SharedProgress, label: &'static str) {
    if let Some(worker) = worker.take()
        && worker.join().is_err()
    {
        shared.fail(MovieFailureStage::Worker, format!("{label} panicked"));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_source(
    factory: Arc<dyn MovieSourceFactory>,
    descriptor: MovieDescriptor,
    epoch: u64,
    seek_target: Option<Timestamp90Khz>,
    video_sender: TrackedSender<Vec<u8>>,
    audio_sender: TrackedSender<MovieAudioBlock>,
    cancel: &AtomicBool,
    paused: &AtomicBool,
    shared: &SharedProgress,
) -> Result<(), RankedFailure> {
    let source = factory.open().map_err(|error| MovieFailure {
        stage: MovieFailureStage::Source,
        message: format!("open {}: {error}", factory.label()),
    })?;
    let size = source
        .size(descriptor.disk_index)
        .map_err(|error| MovieFailure {
            stage: MovieFailureStage::Source,
            message: format!(
                "read movie {} / TOC {} size: {error}",
                descriptor.movie_id, descriptor.disk_index.0
            ),
        })?;
    let mut decryptor = MovieDecryptor::new(MOVIE_CIPHER_KEY, 0).map_err(|error| MovieFailure {
        stage: MovieFailureStage::Decrypt,
        message: error.to_string(),
    })?;
    let mut demux = PssDemuxer::retail();
    let mut audio = MovieAudioDecoder::new(epoch, seek_target, audio_sender)?;
    let mut offset = 0_u64;
    while offset < size && !demux.has_program_end() {
        wait_until_running(cancel, paused)?;
        let length = MOVIE_SOURCE_CHUNK_BYTES.min(size - offset);
        let encrypted = source
            .read_range(descriptor.disk_index, offset, length)
            .map_err(|error| MovieFailure {
                stage: MovieFailureStage::Source,
                message: format!(
                    "read TOC {} at {offset:#x}: {error}",
                    descriptor.disk_index.0
                ),
            })?;
        let mut decrypted = Vec::with_capacity(encrypted.len());
        decryptor
            .push(&encrypted, &mut decrypted)
            .map_err(|error| MovieFailure {
                stage: MovieFailureStage::Decrypt,
                message: error.to_string(),
            })?;
        offset = offset.checked_add(length).ok_or_else(|| MovieFailure {
            stage: MovieFailureStage::Source,
            message: "movie source offset overflow".to_owned(),
        })?;
        shared.bytes_read.store(offset, Ordering::Release);
        let events = demux.push(&decrypted).map_err(|error| MovieFailure {
            stage: MovieFailureStage::Demux,
            message: error.to_string(),
        })?;
        for event in events {
            wait_until_running(cancel, paused)?;
            match event {
                DemuxEvent::SequenceHeader(header) => {
                    let mut clock = lock(&shared.video_clock);
                    let sequence = MovieSequence {
                        width: header.width,
                        height: header.height,
                        frame_rate: header.frame_rate,
                    };
                    if let Some(existing) = clock.sequence
                        && existing != sequence
                    {
                        return Err(MovieFailure {
                            stage: MovieFailureStage::Demux,
                            message: "movie changes MPEG sequence geometry or rate".to_owned(),
                        }
                        .into());
                    }
                    yuv420_frame_bytes(header.width, header.height).map_err(|error| {
                        MovieFailure {
                            stage: MovieFailureStage::Demux,
                            message: error.to_string(),
                        }
                    })?;
                    clock.sequence = Some(sequence);
                }
                DemuxEvent::Video(packet) => {
                    {
                        let mut clock = lock(&shared.video_clock);
                        if clock.first_pts.is_none() {
                            clock.first_pts = packet.timing.pts;
                        }
                    }
                    shared.video_packets.fetch_add(1, Ordering::AcqRel);
                    dump_video_elementary_stream(&packet.data);
                    // The single source worker demuxes video and audio in one
                    // pass. Every microsecond it spends here is a microsecond
                    // it is not producing audio, so the wait is measured.
                    let waited = Instant::now();
                    let sent = video_sender.send_until_open(packet.data, cancel, Some(paused));
                    shared.source_video_backpressure.record_since(waited);
                    sent.map_err(send_abort_failure)?;
                }
                DemuxEvent::Audio(packet) => {
                    shared.audio_packets.fetch_add(1, Ordering::AcqRel);
                    audio.push(packet, cancel, paused, shared, factory.as_ref())?;
                }
                DemuxEvent::ProgramEnd { .. } => {}
            }
        }
    }
    decryptor.finish().map_err(|error| MovieFailure {
        stage: MovieFailureStage::Decrypt,
        message: error.to_string(),
    })?;
    demux.finish().map_err(|error| MovieFailure {
        stage: MovieFailureStage::Demux,
        message: error.to_string(),
    })?;
    audio.finish().map_err(|error| MovieFailure {
        stage: MovieFailureStage::Audio,
        message: error.to_string(),
    })?;
    Ok(())
}

fn wait_until_running(cancel: &AtomicBool, paused: &AtomicBool) -> Result<(), MovieFailure> {
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(MovieFailure {
                stage: MovieFailureStage::Worker,
                message: "movie worker cancelled".to_owned(),
            });
        }
        if !paused.load(Ordering::Acquire) {
            return Ok(());
        }
        thread::sleep(WORKER_POLL);
    }
}

fn send_abort_failure(abort: SendAbort) -> RankedFailure {
    RankedFailure {
        rank: match abort {
            // The consumer is gone. Whatever removed it is the real failure and
            // reports itself; this must not become the reported cause.
            SendAbort::Disconnected => FailureRank::Consequence,
            SendAbort::Cancelled => FailureRank::Root,
        },
        failure: MovieFailure {
            stage: MovieFailureStage::Worker,
            message: match abort {
                SendAbort::Cancelled => "movie queue cancelled",
                SendAbort::Disconnected => "movie queue disconnected",
            }
            .to_owned(),
        },
    }
}

/// A failure plus how much it explains. Everything raised by ordinary source,
/// decrypt, demux or audio code is a root cause; only the bounded-queue
/// disconnect is a consequence of another worker's exit.
struct RankedFailure {
    rank: FailureRank,
    failure: MovieFailure,
}

impl From<MovieFailure> for RankedFailure {
    fn from(failure: MovieFailure) -> Self {
        Self {
            rank: FailureRank::Root,
            failure,
        }
    }
}

enum MovieAudioDecoder {
    Empty(AudioPublisher),
    Pcm {
        decoder: Box<MoviePcmDecoder>,
        publisher: AudioPublisher,
    },
    Sac {
        decoder: Box<StreamingMovieSac>,
        publisher: AudioPublisher,
    },
}

impl MovieAudioDecoder {
    fn new(
        epoch: u64,
        seek_target: Option<Timestamp90Khz>,
        sender: TrackedSender<MovieAudioBlock>,
    ) -> Result<Self, MovieFailure> {
        Ok(Self::Empty(AudioPublisher {
            epoch,
            seek_target,
            sender,
            origin: None,
            decoded_samples: 0,
        }))
    }

    fn push(
        &mut self,
        packet: AudioPacket,
        cancel: &AtomicBool,
        paused: &AtomicBool,
        shared: &SharedProgress,
        factory: &dyn MovieSourceFactory,
    ) -> Result<(), MovieFailure> {
        match packet {
            AudioPacket::Pcm { timing, data, .. } => {
                if matches!(self, Self::Sac { .. }) {
                    return Err(mixed_audio_failure());
                }
                if matches!(self, Self::Empty(_)) {
                    let Self::Empty(publisher) =
                        std::mem::replace(self, Self::Empty(AudioPublisher::placeholder()))
                    else {
                        return Err(internal_audio_failure());
                    };
                    shared.audio_codec.store(1, Ordering::Release);
                    *self = Self::Pcm {
                        decoder: Box::new(MoviePcmDecoder::new()),
                        publisher,
                    };
                }
                let Self::Pcm { decoder, publisher } = self else {
                    return Err(internal_audio_failure());
                };
                // Count the selector-free packet before any decoder callback.
                // If this packet crosses the engine threshold, every block it
                // produces carries the primed marker for ordered transition.
                let source_primed =
                    shared.record_compressed_audio(MovieAudioCodec::Pcm, data.len())?;
                publisher.observe_packet_pts(timing.pts);
                let mut input = data.as_slice();
                let mut output = [[0_i16; 2]; MOVIE_PCM_TRANSFER_FRAMES];
                while !input.is_empty() {
                    let report = decoder.push(input, &mut output);
                    if report.consumed_bytes == 0 && report.produced_frames == 0 {
                        return Err(MovieFailure {
                            stage: MovieFailureStage::Audio,
                            message: "movie PCM decoder made no progress".to_owned(),
                        });
                    }
                    input = &input[report.consumed_bytes..];
                    if report.produced_frames != 0 {
                        publisher.publish(
                            MovieAudioCodec::Pcm,
                            &output[..report.produced_frames],
                            cancel,
                            paused,
                            shared,
                            source_primed,
                        )?;
                    }
                }
            }
            AudioPacket::Sac { timing, data, .. } => {
                if matches!(self, Self::Pcm { .. }) {
                    return Err(mixed_audio_failure());
                }
                if matches!(self, Self::Empty(_)) {
                    let Self::Empty(publisher) =
                        std::mem::replace(self, Self::Empty(AudioPublisher::placeholder()))
                    else {
                        return Err(internal_audio_failure());
                    };
                    shared.audio_codec.store(2, Ordering::Release);
                    *self = Self::Sac {
                        decoder: Box::new(StreamingMovieSac::new(factory.sac_tables().map_err(
                            |error| MovieFailure {
                                stage: MovieFailureStage::Audio,
                                message: format!("load SAC tables from movie source: {error}"),
                            },
                        )?)),
                        publisher,
                    };
                }
                let Self::Sac { decoder, publisher } = self else {
                    return Err(internal_audio_failure());
                };
                let source_primed =
                    shared.record_compressed_audio(MovieAudioCodec::Sac, data.len())?;
                publisher.observe_packet_pts(timing.pts);
                decoder.push(&data, |frames| {
                    publisher.publish(
                        MovieAudioCodec::Sac,
                        frames,
                        cancel,
                        paused,
                        shared,
                        source_primed,
                    )
                })?;
            }
        }
        Ok(())
    }

    fn finish(self) -> io::Result<()> {
        match self {
            Self::Empty(_) => Ok(()),
            Self::Pcm { decoder, .. } => match decoder.finish().map_err(io::Error::other)? {
                MoviePcmFinish::Complete | MoviePcmFinish::HeldLayoutBlock { .. } => Ok(()),
            },
            Self::Sac { decoder, .. } => decoder.finish(),
        }
    }
}

fn mixed_audio_failure() -> MovieFailure {
    MovieFailure {
        stage: MovieFailureStage::Audio,
        message: "movie contains mixed PCM and SAC packets".to_owned(),
    }
}

fn internal_audio_failure() -> MovieFailure {
    MovieFailure {
        stage: MovieFailureStage::Audio,
        message: "movie audio decoder state transition failed".to_owned(),
    }
}

struct AudioPublisher {
    epoch: u64,
    seek_target: Option<Timestamp90Khz>,
    sender: TrackedSender<MovieAudioBlock>,
    origin: Option<Timestamp90Khz>,
    decoded_samples: u64,
}

impl AudioPublisher {
    fn placeholder() -> Self {
        let (sender, _receiver) = tracked_channel(1);
        Self {
            epoch: 0,
            seek_target: None,
            sender,
            origin: None,
            decoded_samples: 0,
        }
    }

    fn observe_packet_pts(&mut self, pts: Option<Timestamp90Khz>) {
        if self.origin.is_none() {
            self.origin = pts;
        }
    }

    fn publish(
        &mut self,
        codec: MovieAudioCodec,
        frames: &[StereoFrame],
        cancel: &AtomicBool,
        paused: &AtomicBool,
        shared: &SharedProgress,
        source_primed: bool,
    ) -> Result<(), MovieFailure> {
        let block_start = self.decoded_samples;
        self.decoded_samples = self
            .decoded_samples
            .checked_add(frames.len() as u64)
            .ok_or_else(|| MovieFailure {
                stage: MovieFailureStage::Audio,
                message: "movie audio sample counter overflow".to_owned(),
            })?;
        shared
            .decoded_audio_frames
            .store(self.decoded_samples, Ordering::Release);
        let block_pts = self
            .origin
            .and_then(|origin| sample_pts(origin, block_start).ok());
        let skip = match (self.seek_target, block_pts) {
            (Some(target), Some(start)) if target > start => {
                let delta = target.0 - start.0;
                let samples = div_ceil_u128(u128::from(delta) * 48_000, 90_000);
                usize::try_from(samples)
                    .unwrap_or(usize::MAX)
                    .min(frames.len())
            }
            _ => 0,
        };
        if skip == frames.len() {
            return Ok(());
        }
        let published_start = block_start + skip as u64;
        let pts = self
            .origin
            .and_then(|origin| sample_pts(origin, published_start).ok());
        let published = &frames[skip..];
        shared.record_audio_level(published);
        let block = MovieAudioBlock {
            epoch: self.epoch,
            codec,
            start_sample: published_start,
            pts,
            source_primed,
            frames: published.to_vec().into_boxed_slice(),
        };
        // The audio receiver lives in `Runtime` and is dropped only after
        // `stop_internal` has joined both workers, so an audio disconnect is
        // never the consequence-of-a-peer case the video queue has.
        let waited = Instant::now();
        let sent = self.sender.send_until_open(block, cancel, Some(paused));
        shared.source_audio_backpressure.record_since(waited);
        sent.map_err(|abort| send_abort_failure(abort).failure)
    }
}

fn sample_pts(origin: Timestamp90Khz, sample: u64) -> Result<Timestamp90Khz, MovieFailure> {
    let delta = (u128::from(sample) * 90_000) / 48_000;
    let delta = u64::try_from(delta).map_err(|_| MovieFailure {
        stage: MovieFailureStage::Audio,
        message: "movie audio timestamp overflow".to_owned(),
    })?;
    origin
        .0
        .checked_add(delta)
        .map(Timestamp90Khz)
        .ok_or_else(|| MovieFailure {
            stage: MovieFailureStage::Audio,
            message: "movie audio timestamp overflow".to_owned(),
        })
}

fn div_ceil_u128(numerator: u128, denominator: u128) -> u128 {
    numerator.div_ceil(denominator)
}

/// The frame-header gain the movie SAC decoder runs at.
///
/// `stream_header_gain(register, ramp)` is Csd `0x2c18`-`0x2c44`
/// (`register * ramp / 128`, truncated); `PLAYBACK_RAMP_TARGET` is the `0x4ae8`
/// target 127. See [`MOVIE_SAC_STREAM_CONTROL`].
fn movie_sac_gain() -> i16 {
    lycoris_audio::bgm_schedule::stream_header_gain(
        MOVIE_SAC_STREAM_CONTROL,
        lycoris_audio::bgm_schedule::PLAYBACK_RAMP_TARGET,
    )
}

struct SacHeader {
    model: ProbabilityModel,
    final_sequence: u16,
    final_samples: usize,
    joint_stereo: bool,
}

struct StreamingMovieSac {
    buffer: Vec<u8>,
    cursor: usize,
    absolute: usize,
    header: Option<SacHeader>,
    state: decoder::State,
    tables: Arc<decoder::Tables>,
    parameters: decoder::FrameParameters,
    arithmetic: Portable,
    finished: bool,
}

impl StreamingMovieSac {
    fn new(tables: Arc<decoder::Tables>) -> Self {
        Self {
            buffer: Vec::new(),
            cursor: 0,
            absolute: 0,
            header: None,
            state: decoder::State::default(),
            tables,
            // Pass3 stores `window * gain + bias` and the final FTOI0 turns the
            // bare +-0.5 bias into zero, so a zero gain is exact digital
            // silence for every frame. The engine's own initialised control is
            // `MOVIE_SAC_STREAM_CONTROL` with the ramp at its target.
            parameters: decoder::FrameParameters {
                gain: movie_sac_gain(),
                pass1_entry_vf1: [[0; 4]; 2],
                pass3_entry_vf2: [[0; 4]; 2],
            },
            arithmetic: Portable::default(),
            finished: false,
        }
    }

    fn push(
        &mut self,
        input: &[u8],
        mut publish: impl FnMut(&[StereoFrame]) -> Result<(), MovieFailure>,
    ) -> Result<(), MovieFailure> {
        if self.finished {
            return Ok(());
        }
        let pending = self.buffer.len().saturating_sub(self.cursor);
        let requested = pending
            .checked_add(input.len())
            .ok_or_else(sac_allocation_failure)?;
        if requested > SAC_PENDING_LIMIT {
            return Err(MovieFailure {
                stage: MovieFailureStage::Audio,
                message: format!("movie SAC pending bytes {requested} exceed {SAC_PENDING_LIMIT}"),
            });
        }
        self.compact();
        self.buffer
            .try_reserve(input.len())
            .map_err(|_| sac_allocation_failure())?;
        self.buffer.extend_from_slice(input);

        if self.header.is_none() && !self.try_parse_header()? {
            return Ok(());
        }
        loop {
            if self.finished || !self.skip_chunk_padding()? {
                break;
            }
            let available = &self.buffer[self.cursor..];
            if available.len() < 8 {
                break;
            }
            let flags = u16::from_le_bytes([available[2], available[3]]);
            let length = usize::from(flags & 0x7fff) + 8;
            let chunk_end = (self.absolute / lycoris_formats::sac::INPUT_CHUNK_BYTES + 1)
                .checked_mul(lycoris_formats::sac::INPUT_CHUNK_BYTES)
                .ok_or_else(sac_allocation_failure)?;
            if length > chunk_end - self.absolute {
                return Err(MovieFailure {
                    stage: MovieFailureStage::Audio,
                    message: "movie SAC frame crosses its physical input chunk".to_owned(),
                });
            }
            if available.len() < length {
                break;
            }
            let header = self.header.as_ref().ok_or_else(internal_audio_failure)?;
            let (frame, consumed) = Frame::parse(&available[..length]).map_err(sac_error)?;
            let decoded = self
                .state
                .decode_frame(
                    &header.model,
                    &frame,
                    &self.tables,
                    &self.parameters,
                    &mut self.arithmetic,
                )
                .map_err(sac_error)?;
            let final_frame = frame.sequence == header.final_sequence;
            let marker = if final_frame {
                pcm_window::OutputMarker::Final
            } else {
                pcm_window::OutputMarker::Ordinary
            };
            let mut output = [[0_i16; 2]; 1024];
            let count = pcm_window::render(
                &decoded,
                marker,
                header.final_samples,
                0,
                header.joint_stereo,
                &mut output,
            )
            .map_err(sac_error)?;
            publish(&output[..count])?;
            self.consume(consumed)?;
            self.finished = final_frame;
        }
        self.compact();
        Ok(())
    }

    fn try_parse_header(&mut self) -> Result<bool, MovieFailure> {
        let available = &self.buffer[self.cursor..];
        if available.len() < 25 {
            return Ok(false);
        }
        let model_offset =
            u32::from_le_bytes([available[0], available[1], available[2], available[3]]) as usize;
        if !(25..=SAC_PENDING_LIMIT).contains(&model_offset) {
            return Err(MovieFailure {
                stage: MovieFailureStage::Audio,
                message: "movie SAC model offset is invalid".to_owned(),
            });
        }
        let Some(model_input) = available.get(model_offset..) else {
            return Ok(false);
        };
        let (model, consumed) = match ProbabilityModel::parse(model_input) {
            Ok(parsed) => parsed,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(error) => return Err(sac_error(error)),
        };
        let final_sequence = u16::from_le_bytes([available[12], available[13]]);
        let final_index = u16::from_le_bytes([available[14], available[15]]);
        if final_index > 1023 {
            return Err(MovieFailure {
                stage: MovieFailureStage::Audio,
                message: "movie SAC final sample index exceeds 1023".to_owned(),
            });
        }
        let header_bytes = model_offset
            .checked_add(consumed)
            .ok_or_else(sac_allocation_failure)?;
        self.header = Some(SacHeader {
            model,
            final_sequence,
            final_samples: usize::from(final_index) + 1,
            joint_stereo: available[24] != 0,
        });
        self.consume(header_bytes)?;
        Ok(true)
    }

    fn skip_chunk_padding(&mut self) -> Result<bool, MovieFailure> {
        let available = &self.buffer[self.cursor..];
        if available.len() < 4 {
            return Ok(false);
        }
        if available[..4] != [0xff; 4] {
            return Ok(true);
        }
        let chunk_end = (self.absolute / lycoris_formats::sac::INPUT_CHUNK_BYTES + 1)
            .checked_mul(lycoris_formats::sac::INPUT_CHUNK_BYTES)
            .ok_or_else(sac_allocation_failure)?;
        let padding = chunk_end - self.absolute;
        if available.len() < padding {
            return Ok(false);
        }
        self.consume(padding)?;
        Ok(true)
    }

    fn consume(&mut self, bytes: usize) -> Result<(), MovieFailure> {
        self.cursor = self
            .cursor
            .checked_add(bytes)
            .filter(|end| *end <= self.buffer.len())
            .ok_or_else(sac_allocation_failure)?;
        self.absolute = self
            .absolute
            .checked_add(bytes)
            .ok_or_else(sac_allocation_failure)?;
        Ok(())
    }

    fn compact(&mut self) {
        if self.cursor != 0 {
            self.buffer.copy_within(self.cursor.., 0);
            self.buffer.truncate(self.buffer.len() - self.cursor);
            self.cursor = 0;
        }
    }

    fn finish(self) -> io::Result<()> {
        if self.finished {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "movie SAC ended before its final encoded frame",
            ))
        }
    }
}

fn sac_error(error: io::Error) -> MovieFailure {
    MovieFailure {
        stage: MovieFailureStage::Audio,
        message: format!("decode movie SAC: {error}"),
    }
}

fn sac_allocation_failure() -> MovieFailure {
    MovieFailure {
        stage: MovieFailureStage::Audio,
        message: "movie SAC buffer offset or allocation overflow".to_owned(),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_video_backend(
    backend: ExternalMpeg2Backend,
    epoch: u64,
    seek_target: Option<Timestamp90Khz>,
    input: TrackedReceiver<Vec<u8>>,
    output: TrackedSender<MovieVideoFrame>,
    cancel: &AtomicBool,
    paused: &AtomicBool,
    shared: &Arc<SharedProgress>,
) -> Result<(), MovieFailure> {
    let arguments = backend.argument_list();
    let described = describe_command(backend.executable(), &arguments);
    shared.record_backend_command(described);
    let mut command = backend.command(&arguments);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        shared.record_backend_outcome(Some(format!("not started: {error}")), String::new());
        MovieFailure {
            stage: MovieFailureStage::VideoBackend,
            message: format!(
                "start movie decoder {}: {error}; configure an explicit executable or PATH lookup",
                backend.executable().to_string_lossy()
            ),
        }
    })?;
    shared.backend_started.store(true, Ordering::Release);
    let stdin = child.stdin.take().ok_or_else(|| MovieFailure {
        stage: MovieFailureStage::VideoBackend,
        message: "movie decoder did not expose stdin".to_owned(),
    })?;
    let stdout = child.stdout.take().ok_or_else(|| MovieFailure {
        stage: MovieFailureStage::VideoBackend,
        message: "movie decoder did not expose stdout".to_owned(),
    })?;
    let stderr = child.stderr.take().ok_or_else(|| MovieFailure {
        stage: MovieFailureStage::VideoBackend,
        message: "movie decoder did not expose stderr".to_owned(),
    })?;

    let feeder_cancel = Arc::new(AtomicBool::new(false));
    let feeder_cancel_worker = Arc::clone(&feeder_cancel);
    let input_thread = thread::Builder::new()
        .name(format!("movie-video-input-{epoch}"))
        .spawn(move || feed_video_input(stdin, input, &feeder_cancel_worker))
        .map_err(|error| MovieFailure {
            stage: MovieFailureStage::Worker,
            message: format!("start movie video-input worker: {error}"),
        })?;

    let output_cancel = Arc::clone(&feeder_cancel);
    let output_shared = Arc::new(VideoReaderShared {
        cancel: output_cancel,
        paused: AtomicBool::new(paused.load(Ordering::Acquire)),
    });
    // The coordinator mirrors the service pause flag into this reader-local
    // atomic while it also retains ownership of `Child` for a prompt kill.
    let output_shared_worker = Arc::clone(&output_shared);
    let decoded = Arc::new(AtomicU64::new(0));
    let decoded_worker = Arc::clone(&decoded);
    let timing_worker = Arc::clone(shared);
    let output_thread = thread::Builder::new()
        .name(format!("movie-video-output-{epoch}"))
        .spawn(move || {
            read_video_output(
                stdout,
                epoch,
                seek_target,
                output,
                &output_shared_worker,
                &decoded_worker,
                &timing_worker,
            )
        })
        .map_err(|error| {
            feeder_cancel.store(true, Ordering::Release);
            MovieFailure {
                stage: MovieFailureStage::Worker,
                message: format!("start movie video-output worker: {error}"),
            }
        })?;

    let stderr_capture = Arc::new(Mutex::new(StderrCapture::default()));
    let stderr_capture_worker = Arc::clone(&stderr_capture);
    let stderr_thread = thread::Builder::new()
        .name(format!("movie-video-stderr-{epoch}"))
        .spawn(move || drain_stderr(stderr, &stderr_capture_worker))
        .map_err(|error| {
            feeder_cancel.store(true, Ordering::Release);
            MovieFailure {
                stage: MovieFailureStage::Worker,
                message: format!("start movie stderr worker: {error}"),
            }
        })?;

    let status = monitor_child(
        &mut child,
        cancel,
        paused,
        shared,
        &decoded,
        &output_shared,
        &feeder_cancel,
    );

    let input_result = join_io_thread(input_thread, "movie decoder stdin");
    let output_result = join_io_thread(output_thread, "movie decoder stdout");
    let stderr_result = join_io_thread(stderr_thread, "movie decoder stderr");
    shared
        .decoded_frames
        .store(decoded.load(Ordering::Acquire), Ordering::Release);
    let diagnostics = lock(&stderr_capture).report();
    // An owner stop kills the child, so its status is whatever the OS reports
    // for a terminated process. Say so, rather than leaving a report to read a
    // deliberate stop as a decoder error.
    let stopped = shared.requested_stop.load(Ordering::Acquire);
    shared.record_backend_outcome(
        match &status {
            Ok(exit) if stopped => Some(format!("stopped by request, then {exit}")),
            Ok(exit) => Some(format!("{exit}")),
            Err(failure) => Some(failure.message.clone()),
        },
        diagnostics.clone(),
    );

    let exit_status = status?;
    // Only an owner stop/seek/drop suppresses reporting. A cancellation raised
    // by the source or audio worker because *it* failed must not hide the
    // decoder's own exit status: the broken stdin pipe reaches that worker
    // first, so its bounded-queue complaint would otherwise be the only thing
    // the report ever showed.
    if shared.requested_stop.load(Ordering::Acquire) {
        return Ok(());
    }
    // The exit status is checked before the pipe results. A decoder that
    // rejects its argument list or fails to decode closes stdin as it dies, so
    // the feeder's broken-pipe error is downstream of the real cause.
    if !exit_status.success() {
        let stderr = lock(&stderr_capture).message();
        return Err(MovieFailure {
            stage: MovieFailureStage::VideoBackend,
            message: format!(
                "movie decoder exited with {exit_status}: {stderr}; command: {}",
                shared
                    .backend_diagnostics()
                    .map(|backend| backend.command)
                    .unwrap_or_default()
            ),
        });
    }
    input_result.map_err(|error| MovieFailure {
        stage: MovieFailureStage::VideoBackend,
        message: format!("write movie decoder input: {error}"),
    })?;
    output_result.map_err(|error| MovieFailure {
        stage: MovieFailureStage::VideoOutput,
        message: format!("read movie decoder output: {error}"),
    })?;
    stderr_result.map_err(|error| MovieFailure {
        stage: MovieFailureStage::VideoBackend,
        message: format!("read movie decoder diagnostics: {error}"),
    })?;
    Ok(())
}

struct VideoReaderShared {
    cancel: Arc<AtomicBool>,
    paused: AtomicBool,
}

#[allow(clippy::too_many_arguments)]
fn monitor_child(
    child: &mut Child,
    cancel: &AtomicBool,
    paused: &AtomicBool,
    shared: &SharedProgress,
    decoded: &AtomicU64,
    output_shared: &VideoReaderShared,
    feeder_cancel: &AtomicBool,
) -> Result<ExitStatus, MovieFailure> {
    loop {
        shared
            .decoded_frames
            .store(decoded.load(Ordering::Acquire), Ordering::Release);
        output_shared
            .paused
            .store(paused.load(Ordering::Acquire), Ordering::Release);
        if cancel.load(Ordering::Acquire) {
            feeder_cancel.store(true, Ordering::Release);
            let _ = child.kill();
            return child.wait().map_err(|error| MovieFailure {
                stage: MovieFailureStage::VideoBackend,
                message: format!("wait for cancelled movie decoder: {error}"),
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => thread::sleep(WORKER_POLL),
            Err(error) => {
                feeder_cancel.store(true, Ordering::Release);
                let _ = child.kill();
                let _ = child.wait();
                return Err(MovieFailure {
                    stage: MovieFailureStage::VideoBackend,
                    message: format!("query movie decoder status: {error}"),
                });
            }
        }
    }
}

fn feed_video_input(
    mut stdin: impl Write,
    input: TrackedReceiver<Vec<u8>>,
    cancel: &AtomicBool,
) -> io::Result<()> {
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        match input.try_recv() {
            Ok(bytes) => stdin.write_all(&bytes)?,
            Err(TryRecvError::Empty) => thread::sleep(WORKER_POLL),
            Err(TryRecvError::Disconnected) => {
                stdin.flush()?;
                return Ok(());
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn read_video_output(
    mut stdout: impl Read,
    epoch: u64,
    seek_target: Option<Timestamp90Khz>,
    output: TrackedSender<MovieVideoFrame>,
    control: &VideoReaderShared,
    decoded: &AtomicU64,
    shared: &SharedProgress,
) -> io::Result<()> {
    // Wait on decoder output, not the sequence header: an empty or cancelled
    // decoder must still reach EOF. The source publishes its sequence before
    // forwarding video bytes, so any output can use the authoritative clock.
    let mut first_byte = [0_u8; 1];
    if !read_exact_frame(&mut stdout, &mut first_byte)? {
        return Ok(());
    }
    let movie_sequence = lock(&shared.video_clock).sequence.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "movie decoder produced a frame before the MPEG sequence header",
        )
    })?;
    let frame_bytes = yuv420_frame_bytes(movie_sequence.width, movie_sequence.height)?;
    let mut stdout = io::Cursor::new(first_byte).chain(stdout);
    let mut index = 0_u64;
    // `None` until the first picture: the wait for it is the decoder's start,
    // not one of its frame intervals.
    let mut previous: Option<Instant> = None;
    // One reused plane buffer: a fresh 420 KiB zeroed allocation per picture
    // was 12 MiB/s of pointless memset at the movie's own rate.
    let mut bytes = vec![0_u8; frame_bytes];
    loop {
        if !read_exact_frame(&mut stdout, &mut bytes)? {
            return Ok(());
        }
        let arrived = Instant::now();
        if let Some(before) = previous.replace(arrived) {
            shared
                .decode_interval
                .record(arrived.saturating_duration_since(before));
        }
        let origin = lock(&shared.video_clock)
            .first_pts
            .unwrap_or(Timestamp90Khz(0));
        let pts = frame_pts(origin, movie_sequence.frame_rate, index)?;
        index = index
            .checked_add(1)
            .ok_or_else(|| io::Error::other("movie video frame counter overflow"))?;
        decoded.store(index, Ordering::Release);
        if seek_target.is_some_and(|target| pts < target) {
            continue;
        }
        let converting = Instant::now();
        let pixels = yuv420_bt601_limited(&bytes, movie_sequence.width, movie_sequence.height)
            .map_err(io::Error::other)?;
        let convert_span = converting.elapsed();
        shared.convert.record(convert_span);
        trace_decoded_picture(index - 1, convert_span, &pixels);
        let frame = MovieVideoFrame {
            epoch,
            index: index - 1,
            pts,
            width: movie_sequence.width,
            height: movie_sequence.height,
            pixels: pixels.into_boxed_slice(),
        };

        let waited = Instant::now();
        let sent = output.send_until_open(frame, &control.cancel, Some(&control.paused));
        let backpressure = waited.elapsed();
        shared.picture_backpressure.record(backpressure);
        trace_picture_backpressure(index - 1, backpressure);
        match sent {
            Ok(()) => {}
            Err(SendAbort::Cancelled | SendAbort::Disconnected) => return Ok(()),
        }
    }
}

/// One decoder-thread row per picture, for the per-frame lag investigation.
///
/// Off unless `LYCORIS_CADENCE_PROBE` names a file. It is a diagnostic, never
/// a gate figure, and nothing reads it back into the pipeline.
/// `LYCORIS_MOVIE_PIXEL_HASH` additionally names one picture index whose
/// converted pixels are summed, so a before/after pair can prove the console
/// IPU conversion produced the identical picture and only its timing moved.
fn trace_decoded_picture(index: u64, convert: Duration, pixels: &[egui::Color32]) {
    if !crate::metrics::cadence_probe::enabled() {
        return;
    }
    let checksum = pixel_hash_index()
        .filter(|wanted| *wanted == index)
        .map(|_| pixel_checksum(pixels));
    crate::metrics::cadence_probe::record(
        "mvd",
        &format!(
            "{index},{},{}",
            convert.as_micros(),
            checksum.map_or_else(String::new, |value| format!("{value:016x}")),
        ),
    );
}

fn trace_picture_backpressure(index: u64, waited: Duration) {
    if !crate::metrics::cadence_probe::enabled() {
        return;
    }
    crate::metrics::cadence_probe::record("mvb", &format!("{index},{}", waited.as_micros()));
}

/// Write the decrypted MPEG-2 elementary stream the decoder is fed to the file
/// `LYCORIS_MOVIE_DUMP_M2V` names, so a picture-type/size profile of the movie
/// can be taken with an external prober instead of guessed at. Diagnostic
/// only: it is off unless the variable is set, and it changes nothing the
/// decoder receives.
fn dump_video_elementary_stream(data: &[u8]) {
    static SINK: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();
    let sink = SINK.get_or_init(|| {
        let path = std::env::var_os("LYCORIS_MOVIE_DUMP_M2V")?;
        if path.is_empty() {
            return None;
        }
        std::fs::File::create(&path).ok().map(Mutex::new)
    });
    if let Some(sink) = sink
        && let Ok(mut file) = sink.lock()
    {
        let _ = file.write_all(data);
    }
}

fn pixel_hash_index() -> Option<u64> {
    static WANTED: OnceLock<Option<u64>> = OnceLock::new();
    *WANTED.get_or_init(|| {
        std::env::var("LYCORIS_MOVIE_PIXEL_HASH")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
    })
}

/// An order-sensitive 64-bit sum over the converted picture. Only ever
/// computed for the one index the diagnostic names.
fn pixel_checksum(pixels: &[egui::Color32]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for pixel in pixels {
        for byte in pixel.to_array() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

fn yuv420_frame_bytes(width: u16, height: u16) -> io::Result<usize> {
    if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "YUV420P movie dimensions must be nonzero and even",
        ));
    }
    usize::from(width)
        .checked_mul(usize::from(height))
        .and_then(|pixels| pixels.checked_mul(3))
        .map(|bytes| bytes / 2)
        .ok_or_else(|| io::Error::other("movie YUV frame size overflow"))
}

fn read_exact_frame(reader: &mut impl Read, output: &mut [u8]) -> io::Result<bool> {
    let mut read = 0;
    while read < output.len() {
        match reader.read(&mut output[read..]) {
            Ok(0) if read == 0 => return Ok(false),
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("movie YUV frame ended at {read}/{} bytes", output.len()),
                ));
            }
            Ok(count) => read += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

fn frame_pts(origin: Timestamp90Khz, rate: FrameRate, index: u64) -> io::Result<Timestamp90Khz> {
    if rate.numerator == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "movie frame rate numerator is zero",
        ));
    }
    let delta = u128::from(index)
        .checked_mul(90_000)
        .and_then(|value| value.checked_mul(u128::from(rate.denominator)))
        .map(|value| value / u128::from(rate.numerator))
        .ok_or_else(|| io::Error::other("movie video timestamp overflow"))?;
    let delta =
        u64::try_from(delta).map_err(|_| io::Error::other("movie video timestamp exceeds u64"))?;
    origin
        .0
        .checked_add(delta)
        .map(Timestamp90Khz)
        .ok_or_else(|| io::Error::other("movie video timestamp overflow"))
}

#[derive(Default)]
struct StderrCapture {
    bytes: Vec<u8>,
    truncated: bool,
}

impl StderrCapture {
    /// The bounded copy carried in `MovieStatus`. Empty means the decoder said
    /// nothing, which a report distinguishes from a decoder that failed
    /// silently.
    fn report(&self) -> String {
        let mut message = String::from_utf8_lossy(&self.bytes).trim().to_owned();
        if message.len() > STDERR_REPORT_BYTES {
            message.truncate(
                (0..=STDERR_REPORT_BYTES)
                    .rev()
                    .find(|index| message.is_char_boundary(*index))
                    .unwrap_or(0),
            );
            message.push_str(" [truncated]");
        } else if self.truncated {
            message.push_str(" [truncated]");
        }
        message
    }

    fn message(&self) -> String {
        let mut message = String::from_utf8_lossy(&self.bytes).trim().to_owned();
        if self.truncated {
            message.push_str(" [truncated]");
        }
        if message.is_empty() {
            "no decoder diagnostics".to_owned()
        } else {
            message
        }
    }
}

fn drain_stderr(mut stderr: impl Read, capture: &Mutex<StderrCapture>) -> io::Result<()> {
    let mut chunk = [0_u8; 4096];
    loop {
        match stderr.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(count) => {
                let mut capture = lock(capture);
                let available = STDERR_CAPTURE_BYTES.saturating_sub(capture.bytes.len());
                let copied = available.min(count);
                capture.bytes.extend_from_slice(&chunk[..copied]);
                capture.truncated |= copied != count;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

fn join_io_thread(worker: JoinHandle<io::Result<()>>, label: &'static str) -> io::Result<()> {
    match worker.join() {
        Ok(result) => result,
        Err(_) => Err(io::Error::other(format!("{label} worker panicked"))),
    }
}

#[cfg(test)]
#[path = "../tests/unit/movie_service/tests.rs"]
mod tests;

#[cfg(test)]
include!("../tests/unit/movie_service/helpers.rs");
