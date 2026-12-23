//! Offscreen target ownership and the capture path around [`crate::scene_pass`].
//!
//! This is the *target* half of rendering: MSAA colour, depth/stencil,
//! resolve, readback, PNG export and the shadow-volume plumbing. The scene
//! itself is built and submitted by [`crate::scene_pass::ScenePass`] in engine
//! paint order.
use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu;
use std::io;
#[path = "gpu_timing.rs"]
pub(crate) mod gpu_timing;

/// Sample count every pipeline on this offscreen path declares, including the
/// shadow prime and resolve passes. A different count is refused, never
/// substituted: a picture is never reached by reducing the sample count.
pub const SAMPLE_COUNT: u32 = 4;
/// The live game picture's size and sample count: the gate's 1280x720 at
/// [`SAMPLE_COUNT`] unless the player picks another Resolution or
/// Anti-Aliasing. Captures, checks and the viewer keep
/// [`CaptureTarget::default`].
static PICTURE_SIZE: [std::sync::atomic::AtomicU32; 2] = [
    std::sync::atomic::AtomicU32::new(ASPECT.0),
    std::sync::atomic::AtomicU32::new(ASPECT.1),
];
static PICTURE_SAMPLES: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(SAMPLE_COUNT);

/// Set once at game start, before the first picture is prepared. A size or
/// count [`CaptureTarget::validate`] would refuse leaves the previous value.
/// Fit to window: the picture target takes
/// the window's shape and the 3-D camera draws a wider canvas around the
/// composed frame, 4:3 or 16:9, whichever the window suits ([`fit_base`]).
static FIT_WINDOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Fit to window's base: the engine's wide-display bit and the composed
/// frame's aspect. Chosen from the window at start and on every settled
/// resize, mid-event and mid-battle included ([`fit_base_for`]).
static FIT_BASE_WIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_fit_window(on: bool) {
    FIT_WINDOW.store(on, std::sync::atomic::Ordering::Relaxed);
}

#[must_use]
pub fn fit_window() -> bool {
    FIT_WINDOW.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_fit_base(base: lycoris_render::view::DisplayMode) {
    FIT_BASE_WIDE.store(
        base == lycoris_render::view::DisplayMode::SixteenNine,
        std::sync::atomic::Ordering::Relaxed,
    );
}

#[must_use]
pub fn fit_base() -> lycoris_render::view::DisplayMode {
    if FIT_BASE_WIDE.load(std::sync::atomic::Ordering::Relaxed) {
        lycoris_render::view::DisplayMode::SixteenNine
    } else {
        lycoris_render::view::DisplayMode::FourThree
    }
}

/// The base a window of `aspect` (width / height) suits: 4:3 below the two
/// aspects' geometric mean (about 1.54:1), 16:9 above it, so the canvas
/// extends as little as it can. Within 1.3% of the line `current` is kept,
/// so a window dragged across it does not flip back and forth.
#[must_use]
pub fn fit_base_for(
    aspect: f32,
    current: Option<lycoris_render::view::DisplayMode>,
) -> lycoris_render::view::DisplayMode {
    use lycoris_render::view::DisplayMode;
    let line = (DisplayMode::FourThree.display_aspect()
        * DisplayMode::SixteenNine.display_aspect())
    .sqrt();
    const BAND: f32 = 0.013;
    if !aspect.is_finite() || aspect <= 0.0 {
        return current.unwrap_or(DisplayMode::SixteenNine);
    }
    match current {
        Some(base) if (aspect / line - 1.0).abs() <= BAND => base,
        _ if aspect < line => DisplayMode::FourThree,
        _ => DisplayMode::SixteenNine,
    }
}

/// The canvas a picture drawn at `display` gets in a `target`-sized render
/// target: none unless Fit to window is on; then the target's own shape
/// around the composed `display` frame, which the host sized to the window
/// and capped at [`lycoris_render::view::FIT_EXTENSION_MAX`].
#[must_use]
pub fn picture_canvas(
    display: lycoris_render::view::DisplayMode,
    target: [u32; 2],
) -> lycoris_render::view::CanvasExtent {
    use lycoris_render::view::{CanvasExtent, FIT_EXTENSION_MAX};
    if !fit_window() || target[0] == 0 || target[1] == 0 {
        return CanvasExtent::NONE;
    }
    CanvasExtent::for_aspect(
        target[0] as f32 / target[1] as f32,
        display.display_aspect(),
        FIT_EXTENSION_MAX,
    )
}

/// The Fit to window picture size for a drawable area of `aspect` around a
/// composed `base` frame: the Resolution's height, the width following the
/// (capped) shape.
#[must_use]
pub fn fit_picture_size(
    height: u32,
    aspect: f32,
    base: lycoris_render::view::DisplayMode,
) -> [u32; 2] {
    use lycoris_render::view::{CanvasExtent, FIT_EXTENSION_MAX};
    let composed = base.display_aspect();
    let shown =
        CanvasExtent::for_aspect(aspect, composed, FIT_EXTENSION_MAX).display_aspect(composed);
    let height = height.clamp(1, 16384);
    let width = (f64::from(height) * f64::from(shown))
        .round()
        .clamp(1.0, 16384.0) as u32;
    [width, height]
}

pub fn set_picture_target(size: [u32; 2], samples: u32) {
    let candidate = CaptureTarget {
        width: size[0],
        height: size[1],
        sample_count: samples,
    };
    if candidate.validate().is_ok() && !candidate.is_console_draw_target() {
        use std::sync::atomic::Ordering::Relaxed;
        PICTURE_SIZE[0].store(size[0], Relaxed);
        PICTURE_SIZE[1].store(size[1], Relaxed);
        PICTURE_SAMPLES.store(samples, Relaxed);
    }
}
/// The inspection projection's fixed aspect, as `inspection_camera` builds it.
const ASPECT: (u32, u32) = (1280, 720);

pub const CONSOLE_DRAW_TARGET: (u32, u32) = (576, 416);
/// Sample count the native draw target is rendered at.
///
/// **One, and it is not a reduction of the gate configuration.** The GS has no
/// multisampling at all: it rasterises one sample per pixel and the game's own
/// anti-aliasing, such as it is, happens in the copy to the display buffer.
/// Rendering this target at 4x and resolving would put edge coverage in the
/// picture that the GS cannot produce, so a comparison against a reference
/// frame is run at 1x. A capture taken this way is deliberately not
/// accepted by `capture-gate` (it requires 1280x720 at 4x), and comparison
/// reports say so.
pub const CONSOLE_SAMPLE_COUNT: u32 = 1;

/// The viewer's own backdrop for a scene shown under the inspection orbit. Not
/// an engine clear colour, and every earlier capture was taken against it.
pub const INSPECTION_BACKGROUND: wgpu::Color = wgpu::Color {
    r: 0.035,
    g: 0.04,
    b: 0.05,
    a: 1.0,
};

/// One colour pass, fully stated: the world-to-clip transform, the world-to-view
/// transform the paint order and near-plane stage read, the presentation
/// viewport and the clear colour.
pub struct FrameRequest<'a> {
    pub projected: &'a [crate::shadow_pass::ProjectedShadowDraw],
    pub clip: lycoris_assets::skin::MatrixRows,
    pub view: lycoris_assets::skin::MatrixRows,
    /// `[x, y, width, height]` inside the render target, or `None` for the
    /// whole of it. Letterboxing restricts this; it never scales `clip`.
    pub viewport: Option<[u32; 4]>,
    pub background: wgpu::Color,
    pub shadows: &'a [crate::shadow_pass::SceneBatch<'a>],
    /// The game camera `clip`/`view` came from, when the frame is drawn through
    /// the engine's projection. It selects `ScenePass::prepare`'s near-plane
    /// policy and depth-key eye; `None` keeps the inspection path.
    pub camera: Option<&'a lycoris_render::view::GameCamera>,

    pub focus: Option<lycoris_engine::depth_of_field::FocusDepthState>,
    /// The transform `shadows` were uploaded with, when it is not `clip`.
    ///
    /// Only [`GeometryView::render_scene_shadows_frame`] sets it: the counter
    /// pass has no viewport of its own, so a letterboxed frame folds the
    /// viewport transform into the volumes' clip rows
    /// (`scene_pass::letterbox_clip`). `None` requires the volumes to match
    /// `clip` exactly.
    pub shadow_clip: Option<lycoris_assets::skin::MatrixRows>,
}

/// Explicit offscreen capture configuration. The default is the capture gate's
/// configuration; any other request must still be one this path can honour
/// exactly, so it is validated rather than clamped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureTarget {
    pub width: u32,
    pub height: u32,
    pub sample_count: u32,
}
impl Default for CaptureTarget {
    fn default() -> Self {
        Self {
            width: ASPECT.0,
            height: ASPECT.1,
            sample_count: SAMPLE_COUNT,
        }
    }
}
impl CaptureTarget {
    /// The live game picture at the player's Resolution and Anti-Aliasing.
    /// Only the default 1280x720 at [`SAMPLE_COUNT`] passes the capture gate.
    #[must_use]
    pub fn picture() -> Self {
        use std::sync::atomic::Ordering::Relaxed;
        Self {
            width: PICTURE_SIZE[0].load(Relaxed),
            height: PICTURE_SIZE[1].load(Relaxed),
            sample_count: PICTURE_SAMPLES.load(Relaxed),
        }
    }

    #[must_use]
    pub fn console_draw_target() -> Self {
        Self {
            width: CONSOLE_DRAW_TARGET.0,
            height: CONSOLE_DRAW_TARGET.1,
            sample_count: CONSOLE_SAMPLE_COUNT,
        }
    }

    /// True when this is the native draw-target configuration rather than the
    /// capture gate's. A capture report that says so does not pass the gate.
    #[must_use]
    pub fn is_console_draw_target(&self) -> bool {
        (self.width, self.height) == CONSOLE_DRAW_TARGET
            && self.sample_count == CONSOLE_SAMPLE_COUNT
    }

    /// Refuse by name anything this path cannot render or read back exactly.
    ///
    /// Accepted: the capture gate's 1280:720 at 4x MSAA; the player's picture
    /// at any size up to 16384 on a side and 1, 2, 4 or 8 samples (passing the gate
    /// only at the gate's own configuration); and the native draw target at
    /// 1x. Fit to window gives the picture the window's own shape, so the
    /// aspect is free; [`GeometryView::read_pixels`] pads readback rows to the
    /// copy alignment and strips the padding. Every other size or sample
    /// count is a named failure rather than something quietly clamped.
    pub fn validate(&self) -> io::Result<()> {
        if self.is_console_draw_target() {
            return Ok(());
        }
        if (self.width, self.height) == CONSOLE_DRAW_TARGET {
            return Err(io::Error::other(format!(
                "capture_console_sample_count: the native draw target travels at {CONSOLE_SAMPLE_COUNT}x only, not {}x",
                self.sample_count
            )));
        }
        if !matches!(self.sample_count, 1 | 2 | 4 | 8) {
            return Err(io::Error::other(format!(
                "capture_sample_count_unsupported: this offscreen path renders at 1, 2, 4 or 8 samples, not {}x",
                self.sample_count
            )));
        }
        if self.width == 0 || self.height == 0 || self.width > 16384 || self.height > 16384 {
            return Err(io::Error::other(format!(
                "capture_size_out_of_range: {}x{}",
                self.width, self.height
            )));
        }
        Ok(())
    }

    /// Bytes per readback row: four per pixel, padded up to wgpu's copy
    /// alignment so a width that is not a multiple of 64 still copies.
    #[must_use]
    pub fn readback_row_pitch(&self) -> u32 {
        let unpadded = self.width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        unpadded.div_ceil(align) * align
    }
}

#[cfg(test)]
#[path = "../tests/unit/geometry_view/target_tests.rs"]
mod target_tests;

/// What `LYCORIS_SHADOW_TIMING` selects.
///
/// The default `egui_wgpu::WgpuConfiguration` requests no device features,
/// so `wgpu::Features::TIMESTAMP_QUERY` is not enabled and a timestamp write is
/// a validation error rather than a measurement. GPU cost is therefore taken by
/// **ablation**: `Gpu` waits for the device after the frame's one submission, so
/// the wait is the frame's GPU wall time, and `shadow_pass::Probe` removes one
/// component at a time so the difference names it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShadowTimingMode {
    #[default]
    Off,

    Cpu,
    /// The same, plus a device wait after submission for the frame's GPU time.
    Gpu,
}

impl ShadowTimingMode {
    /// `LYCORIS_SHADOW_TIMING`, read once.
    #[must_use]
    pub fn selected() -> Self {
        static MODE: std::sync::OnceLock<ShadowTimingMode> = std::sync::OnceLock::new();
        *MODE.get_or_init(|| match std::env::var("LYCORIS_SHADOW_TIMING") {
            Ok(value) if value.eq_ignore_ascii_case("gpu") => Self::Gpu,
            Ok(value) if value.eq_ignore_ascii_case("on") || value.eq_ignore_ascii_case("cpu") => {
                Self::Cpu
            }
            _ => Self::Off,
        })
    }
}

/// One prepared volume as the encoded frame saw it.
///
/// `rect` is the counter pass's own scissor in pixels — `None` is a volume with
/// no representable projected extent, which keeps the whole target — and a
/// zero-area rectangle is a volume the counter pass skips entirely, which is
/// how a wholly clipped volume states itself. `batch` is the index
/// `shadow_pass::group_volumes` placed it in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShadowBatchRow {
    pub rect: Option<[u32; 4]>,
    pub rgb: [u8; 3],
    pub alpha: u8,
    pub batch: usize,
}

impl std::fmt::Display for ShadowBatchRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.batch {
            usize::MAX => write!(f, "no batch")?,
            batch => write!(f, "batch {batch}")?,
        }
        match self.rect {
            None => write!(f, " scissor whole-target")?,
            Some([x, y, _, _]) if self.rect.is_some_and(crate::shadow_pass::empty_rect) => write!(
                f,
                " scissor empty at [{x}, {y}] — the counter pass draws nothing for this volume"
            )?,
            Some([x, y, w, h]) => write!(f, " scissor [{x}, {y}, {w}, {h}]")?,
        }
        write!(f, ", rgb {:?}, alpha {}", self.rgb, self.alpha)
    }
}

/// One shadow frame's costs, in milliseconds.
#[derive(Clone, Copy, Debug, Default)]
struct ShadowFrameCost {
    retain: f64,
    group: f64,
    encode: f64,
    submit: f64,
    gpu: f64,
    batches: f64,
    volumes: f64,
    /// Volumes whose projected extent is not a rectangle, so their counter draw
    /// keeps the whole target and every batch they join resolves over it.
    unbounded: f64,
    changed: f64,
    vertex_writes: f64,
    vertex_initializations: f64,
    uploaded_bytes: f64,
    raster_draws: f64,
    empty_scissors: f64,
    pipeline_sets: f64,
    transform_sets: f64,
    vertex_sets: f64,
    scissor_sets: f64,
}

/// Per-component shadow-pass samples, summarised to stderr as the run proceeds.
#[derive(Default)]
struct ShadowTimingLog {
    pending: ShadowFrameCost,
    samples: Vec<ShadowFrameCost>,
    frames: u64,
}

/// Preparation calls need not coincide with rendered frames (a held picture may
/// reuse its plan), so this is a separate bounded window rather than a frame lane.
struct ShadowPreparationTiming {
    samples: [f64; 120],
    count: usize,
    failures: usize,
    windows: u64,
}

impl ShadowPreparationTiming {
    const fn new() -> Self {
        Self {
            samples: [0.0; 120],
            count: 0,
            failures: 0,
            windows: 0,
        }
    }

    fn record(&mut self, milliseconds: f64, failed: bool) -> Option<(f64, f64, f64, usize)> {
        self.samples[self.count] = milliseconds;
        self.count += 1;
        self.failures += usize::from(failed);
        if self.count < self.samples.len() {
            return None;
        }
        let p50 = ShadowTimingLog::percentile(&mut self.samples, 0.5);
        let p95 = ShadowTimingLog::percentile(&mut self.samples, 0.95);
        let maximum = self.samples[self.samples.len() - 1];
        let failures = self.failures;
        self.count = 0;
        self.failures = 0;
        self.windows = self.windows.saturating_add(1);
        Some((p50, p95, maximum, failures))
    }
}

pub(crate) fn record_shadow_preparation(milliseconds: f64, failed: bool) {
    thread_local! {
        static LOG: std::cell::RefCell<ShadowPreparationTiming> =
            const { std::cell::RefCell::new(ShadowPreparationTiming::new()) };
    }
    LOG.with_borrow_mut(|log| {
        if let Some((p50, p95, maximum, failures)) = log.record(milliseconds, failed) {
            eprintln!(
                "SHADOWTIMING prepare-shadows window {} n 120 failures {failures} | total p50 {p50:.3} p95 {p95:.3} max {maximum:.3} ms",
                log.windows,
            );
        }
    });
}

#[derive(Clone, Copy, Debug, Default)]
struct SceneFrameCost {
    prepare: f64,
    record: f64,
    finish: f64,
    submit: f64,
    preparation: crate::scene_pass::ScenePreparationCost,
    draws: crate::scene_pass::SceneDrawStats,
    bundles: crate::scene_pass::BundleStats,
}

#[derive(Default)]
struct SceneTimingLog {
    samples: Vec<SceneFrameCost>,
    windows: u64,
}

fn scene_timing_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("LYCORIS_SCENE_TIMING").is_some())
}

impl SceneTimingLog {
    #[expect(
        clippy::cast_precision_loss,
        reason = "scene item/index counts are bounded far below 2^53"
    )]
    fn record(&mut self, cost: SceneFrameCost) {
        if self.samples.try_reserve(1).is_err() {
            return;
        }
        self.samples.push(cost);
        // `LYCORIS_SCENE_TIMING_WINDOW=1` reports every picture, for a spike
        // shorter than the default two-second window.
        static WINDOW: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let window = *WINDOW.get_or_init(|| {
            std::env::var("LYCORIS_SCENE_TIMING_WINDOW")
                .ok()
                .and_then(|value| value.parse().ok())
                .filter(|value| *value > 0)
                .unwrap_or(120)
        });
        if self.samples.len() < window {
            return;
        }
        self.windows = self.windows.saturating_add(1);
        let lane = |name: &str, pick: fn(&SceneFrameCost) -> f64| {
            let mut values: Vec<f64> = self.samples.iter().map(pick).collect();
            let p50 = ShadowTimingLog::percentile(&mut values, 0.5);
            let p95 = ShadowTimingLog::percentile(&mut values, 0.95);
            format!("{name} p50 {p50:.6} p95 {p95:.6}")
        };
        let phases = [
            lane("prepare", |c| c.prepare),
            lane("record", |c| c.record),
            lane("finish", |c| c.finish),
            lane("queue-submit", |c| c.submit),
            lane("total", |c| c.prepare + c.record + c.finish + c.submit),
            lane("prepare.uniform", |c| c.preparation.uniform),
            lane("prepare.order", |c| c.preparation.order),
            lane("prepare.assemble", |c| c.preparation.assemble),
            lane("prepare.clip", |c| c.preparation.clip),
            lane("prepare.compact", |c| c.preparation.compact),
            lane("prepare.pack-upload", |c| c.preparation.upload),
            lane("prepare.bundles", |c| c.preparation.bundles),
            lane("items", |c| c.preparation.items as f64),
            lane("input-indices", |c| c.preparation.input_indices as f64),
            lane("output-indices", |c| c.preparation.output_indices as f64),
            lane("index-writes", |c| c.preparation.index_writes as f64),
            lane("logical-draws", |c| c.draws.logical_draws as f64),
            lane("draw-calls", |c| c.draws.draw_calls as f64),
            lane("pipeline-sets", |c| c.draws.pipeline_sets as f64),
            lane("material-sets", |c| c.draws.material_sets as f64),
            lane("bundle-hits", |c| c.bundles.hits as f64),
            lane("bundle-builds", |c| c.bundles.built as f64),
            lane("bundle-fallbacks", |c| c.bundles.fallback as f64),
            lane("bundle-resident", |c| c.bundles.resident as f64),
            lane("bundle-plan-bytes", |c| c.bundles.plan_bytes as f64),
        ];
        eprintln!(
            "SCENETIMING window {} n {} CPU ms | {}",
            self.windows,
            self.samples.len(),
            phases.join(" | "),
        );
        self.samples.clear();
    }
}

fn record_scene_timing(cost: SceneFrameCost) {
    thread_local! {
        static LOG: std::cell::RefCell<SceneTimingLog> =
            std::cell::RefCell::new(SceneTimingLog::default());
    }
    LOG.with_borrow_mut(|log| log.record(cost));
}

impl ShadowTimingLog {
    /// Nearest-rank percentile, the rule `metrics::percentile` states.
    fn percentile(values: &mut [f64], fraction: f64) -> f64 {
        if values.is_empty() {
            return 0.0;
        }
        values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        #[expect(
            clippy::cast_sign_loss,
            clippy::cast_possible_truncation,
            reason = "a nearest-rank index over a non-empty slice, clamped below"
        )]
        let rank = ((values.len() as f64) * fraction).ceil().max(1.0) as usize;
        values
            .get(rank.min(values.len()) - 1)
            .copied()
            .unwrap_or(0.0)
    }

    fn flush(&mut self, mode: ShadowTimingMode) {
        if mode == ShadowTimingMode::Off {
            return;
        }
        let cost = std::mem::take(&mut self.pending);
        if self.samples.try_reserve(1).is_err() {
            return;
        }
        self.samples.push(cost);
        self.frames = self.frames.saturating_add(1);
        if !self.frames.is_multiple_of(120) {
            return;
        }
        // Each line is its own **window** of 120 shadow frames, not a running
        // total: a session moves between scenes with very different volume
        // counts, and a cumulative percentile would mix them into a figure that
        // describes no frame anyone drew.
        let lane = |pick: fn(&ShadowFrameCost) -> f64| {
            let mut values: Vec<f64> = self.samples.iter().map(pick).collect();
            let p50 = Self::percentile(&mut values, 0.5);
            let p95 = Self::percentile(&mut values, 0.95);
            (p50, p95)
        };
        let retain = lane(|c| c.retain);
        let group = lane(|c| c.group);
        let encode = lane(|c| c.encode);
        let submit = lane(|c| c.submit);
        let gpu = lane(|c| c.gpu);
        let batches = lane(|c| c.batches);
        let volumes = lane(|c| c.volumes);
        let unbounded = lane(|c| c.unbounded);
        let changed = lane(|c| c.changed);
        let vertex_writes = lane(|c| c.vertex_writes);
        let vertex_initializations = lane(|c| c.vertex_initializations);
        let uploaded_bytes = lane(|c| c.uploaded_bytes);
        let raster_draws = lane(|c| c.raster_draws);
        let empty_scissors = lane(|c| c.empty_scissors);
        let pipeline_sets = lane(|c| c.pipeline_sets);
        let transform_sets = lane(|c| c.transform_sets);
        let vertex_sets = lane(|c| c.vertex_sets);
        let scissor_sets = lane(|c| c.scissor_sets);
        eprintln!(
            "SHADOWTIMING window {} n {} probe {} volumes p50 {:.0} unbounded p50 {:.0} batches p50 {:.0} | retain p50 {:.3} \
             p95 {:.3} | group p50 {:.3} p95 {:.3} | encode p50 {:.3} p95 {:.3} | submit p50 \
             {:.3} p95 {:.3} | gpu-wait p50 {:.3} p95 {:.3} ms | changed-volumes p50 {:.0} p95 {:.0} | vertex-writes p50 {:.0} p95 {:.0} | mapped-inits p50 {:.0} p95 {:.0} | vertex-upload-bytes p50 {:.0} p95 {:.0} | raster-draws p50 {:.0} p95 {:.0} | empty-scissors p50 {:.0} p95 {:.0} | pipeline-sets p50 {:.0} p95 {:.0} | transform-sets p50 {:.0} p95 {:.0} | vertex-sets p50 {:.0} p95 {:.0} | scissor-sets p50 {:.0} p95 {:.0}",
            self.frames / 120,
            self.samples.len(),
            crate::shadow_pass::probe().name(),
            volumes.0,
            unbounded.0,
            batches.0,
            retain.0,
            retain.1,
            group.0,
            group.1,
            encode.0,
            encode.1,
            submit.0,
            submit.1,
            gpu.0,
            gpu.1,
            changed.0,
            changed.1,
            vertex_writes.0,
            vertex_writes.1,
            vertex_initializations.0,
            vertex_initializations.1,
            uploaded_bytes.0,
            uploaded_bytes.1,
            raster_draws.0,
            raster_draws.1,
            empty_scissors.0,
            empty_scissors.1,
            pipeline_sets.0,
            pipeline_sets.1,
            transform_sets.0,
            transform_sets.1,
            vertex_sets.0,
            vertex_sets.1,
            scissor_sets.0,
            scissor_sets.1,
        );
        self.samples.clear();
    }
}

pub struct GeometryView {
    /// Size and sample count this view's offscreen targets currently have.
    pub target: CaptureTarget,
    pub texture: wgpu::Texture,
    /// Triangles in every first-pass submission the paint list carries.
    pub triangles: usize,
    scene: crate::scene_pass::ScenePass,
    /// The attachment views every frame binds, created once per target size,
    /// so `shadow_bindings` can keep the batches' immutable source bindings
    /// across frames instead of minting a uniform buffer and a bind group per
    /// batch per frame.
    views: TargetViews,
    blend_snapshot: crate::scene_feedback::GsBlendSnapshot,
    blend_sources: BlendSources,
    /// Colour slot one, present only while the shadow batches take the
    /// ping-pong pass; the single fetched pass never needs it.
    shadow_slot: std::cell::OnceCell<ShadowSlot>,
    shadow_colour: crate::shadow_resolve::ShadowResolve,
    shadow_volume: crate::shadow_volume::ShadowVolume,
    /// Source-colour bindings kept for as long as `views` are these views.
    shadow_bindings: std::cell::RefCell<crate::shadow_pass::SceneBindCache>,
    /// Per-component shadow-pass timing, off unless `LYCORIS_SHADOW_TIMING` is.
    shadow_timing: std::cell::RefCell<ShadowTimingLog>,
    gpu_timing: std::cell::RefCell<gpu_timing::GpuTiming>,
    /// What the last encoded frame's volumes were scissored to and which batch
    /// each landed in. Written by [`GeometryView::batch_volumes`] and read back
    /// by the callers that report the pass, so a shadow that prepares a volume
    /// and then draws nothing says which of the two it was instead of leaving
    /// the difference to a pixel diff.
    shadow_batch_rows: std::cell::RefCell<Vec<ShadowBatchRow>>,
    /// Per-caster volume buffers kept for as long as this scene is
    /// uploaded. Keyed by the caster's placement identity in
    /// `ScenePass::shadows`, which is this scene's own order, so replacing the
    /// scene replaces the set. `RefCell` because a frame is drawn through
    /// `&self` and retaining a buffer is the only mutation it performs.
    shadow_volumes: std::cell::RefCell<crate::shadow_volume::RetainedVolumes>,
    wave_filter: std::cell::RefCell<Option<crate::wave_filter_pass::WaveFilterPass>>,
    /// The filter texture's bucket-8 copy, allocated only once a record names it.
    filter_texture: Option<crate::wave_filter_pass::FilterTextureCapture>,
    /// The last finished picture, which strips sampling the frame on display
    /// read. Allocated once a picture is kept or a strip names it.
    displayed_frame: std::cell::OnceCell<DisplayedFrame>,
    /// The session asks for each new picture to be kept for the next.
    keep_displayed_frame: std::cell::Cell<bool>,
    /// The picture as it stands before bucket 8, which strips sampling the
    /// frame being drawn read. Allocated once a strip names it.
    drawing_frame: std::cell::OnceCell<DisplayedFrame>,
    myopia_state: std::cell::RefCell<Option<lycoris_engine::combat::myopia::MyopiaFrame>>,
    /// Mosaic filters published by the session for this picture.
    mosaic_state: std::cell::RefCell<Vec<lycoris_engine::tail_effects::MosaicDraw>>,
    light_filters_state:
        std::cell::Cell<Option<lycoris_engine::world::background_environment::LightSnapshot>>,
    light_flare_pass: std::cell::RefCell<Option<crate::light_flare_pass::LightFlarePass>>,
    /// The lens flares' packets and coverage investigators.
    lens_flare_pass: std::cell::RefCell<Option<crate::lens_flare_pass::LensFlarePass>>,
    /// The active camera's distance, the lens flares' axis distance.
    lens_flare_axis: std::cell::Cell<f32>,
    /// Native rows each shown black bar covers, for the depth of field, and
    /// whether Fit to window keeps them at the composed frame's edges.
    black_bar_rows: std::cell::Cell<(f32, bool)>,
    /// This frame's Fit to window canvas, for the light filters.
    frame_canvas: std::cell::Cell<lycoris_render::view::CanvasExtent>,
    /// The tick of the picture being drawn, when the presenter draws one. It
    /// only names the picture in a log line.
    picture_tick: std::cell::Cell<Option<u64>>,
    myopia_pass: std::cell::RefCell<Option<crate::myopia_pass::MyopiaPass>>,
    persistence_state: std::cell::Cell<
        Option<lycoris_engine::world::global_visual::persistence::PersistenceState>,
    >,
    persistence_pass: std::cell::RefCell<Option<crate::persistence_pass::PersistencePass>>,
    persistence_advance: std::cell::Cell<bool>,
    /// The depth-of-field post pass, prepared before playback starts and
    /// kept while camera focus is inactive (`crate::dof_pass`).
    dof: std::cell::RefCell<Option<crate::dof_pass::DofPass>>,
    display_alpha: std::cell::RefCell<Option<crate::display_alpha::DisplayAlpha>>,
    /// Set for one picture by the presenter when the event obi is down: the
    /// bust-up portraits are then held back from the scene pass and drawn by
    /// [`GeometryView::composite_overlay`] over the obi band, as the game
    /// draws them over its obi model.
    defer_portraits: std::cell::Cell<bool>,
    deferred_portraits: std::cell::RefCell<Option<DeferredPortraits>>,
    msaa_seed: std::cell::RefCell<Option<crate::msaa_seed::MsaaSeed>>,
    /// Colour groups of this view's last scenes, which size the next scene's
    /// finish segments.
    scene_finish: crate::scene_pass::encoder::FinishHistory,
    pub decoded_assets: usize,
    pub unresolved_assets: usize,
}

/// The attachment views one [`GeometryView`]'s passes bind, minted once per
/// target size.
///
/// A `wgpu::TextureView` owns a handle to the texture it was created from, so
/// these are what keeps the MSAA colour and the depth/stencil attachment
/// alive; the view holds no separate texture field for them. `resolved` names
/// the same texture as [`GeometryView::texture`], which stays public because
/// readback and the overlay pass copy out of it. Colour slot one is
/// [`ShadowSlot`].
struct TargetViews {
    /// The single-sample target every readback and the overlay pass use.
    resolved: wgpu::TextureView,
    /// Colour slot zero: the scene's own multisampled attachment.
    msaa: wgpu::TextureView,
    depth: wgpu::TextureView,
    /// The same attachment with only its depth aspect, which is what a bind
    /// group can sample: `DEPTH_FORMAT` is `Depth24PlusStencil8` and a view
    /// carrying both aspects is not bindable.
    depth_sample: wgpu::TextureView,
}

/// Feedback bindings follow the actual colour attachment; slot one's is
/// [`ShadowSlot::source`]. The resolved target is bindable only on the
/// single-sample path.
struct BlendSources {
    msaa: wgpu::BindGroup,
    resolved: Option<wgpu::BindGroup>,
}

impl BlendSources {
    fn new(
        device: &wgpu::Device,
        snapshot: &crate::scene_feedback::GsBlendSnapshot,
        views: &TargetViews,
        samples: u32,
    ) -> io::Result<Self> {
        Ok(Self {
            msaa: snapshot.source_bind(device, &views.msaa)?,
            resolved: (samples == 1)
                .then(|| snapshot.source_bind(device, &views.resolved))
                .transpose()?,
        })
    }
}

/// The picture's resolved colour target, with its MSAA colour and
/// depth/stencil attachments behind the views every frame binds.
fn target_attachments(
    device: &wgpu::Device,
    target: CaptureTarget,
) -> (wgpu::Texture, TargetViews) {
    let size = wgpu::Extent3d {
        width: target.width,
        height: target.height,
        depth_or_array_layers: 1,
    };
    let make_texture = |label, format, samples, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size,
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let texture = make_texture(
        "geometry view",
        crate::scene_pass::COLOUR_FORMAT,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            // `dof_pass` composites into its own target and copies the
            // answer back over the resolved frame, as the filter writes
            // the frame buffer it read.
            | wgpu::TextureUsages::COPY_DST,
    );
    let msaa = make_texture(
        "geometry MSAA",
        crate::scene_pass::COLOUR_FORMAT,
        target.sample_count,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let depth = make_texture(
        "geometry depth",
        crate::scene_pass::DEPTH_FORMAT,
        target.sample_count,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let views = TargetViews {
        resolved: texture.create_view(&Default::default()),
        msaa: msaa.create_view(&Default::default()),
        depth: depth.create_view(&Default::default()),
        depth_sample: depth.create_view(&wgpu::TextureViewDescriptor {
            aspect: wgpu::TextureAspect::DepthOnly,
            ..Default::default()
        }),
    };
    (texture, views)
}

/// Colour slot one, the shadow batches' other ping-pong slot, with its
/// feedback binding for the draws that continue in it.
struct ShadowSlot {
    view: wgpu::TextureView,
    source: wgpu::BindGroup,
}

impl ShadowSlot {
    /// A device error while creating the slot is returned, not raised through
    /// the device's error handler.
    fn new(
        device: &wgpu::Device,
        snapshot: &crate::scene_feedback::GsBlendSnapshot,
        target: CaptureTarget,
    ) -> io::Result<Self> {
        crate::scene_pass::ordered_alpha_admission::scoped_attempt(device, || {
            let view = device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("scene shadow MSAA"),
                    size: wgpu::Extent3d {
                        width: target.width,
                        height: target.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: target.sample_count,
                    dimension: wgpu::TextureDimension::D2,
                    format: crate::scene_pass::COLOUR_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default());
            let source = snapshot
                .source_bind(device, &view)
                .map_err(|error| error.to_string())?;
            Ok(Self { view, source })
        })
        .map_err(|error| io::Error::other(format!("shadow colour slot one: {error}")))
    }
}

/// A copy of the resolved target, the size of the target.
struct DisplayedFrame {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl DisplayedFrame {
    fn new(device: &wgpu::Device, target: CaptureTarget) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("displayed frame"),
            size: wgpu::Extent3d {
                width: target.width,
                height: target.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::scene_pass::COLOUR_FORMAT,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        Self { texture, view }
    }
}

/// The bust-up portraits of one picture, held back from its scene pass: each
/// portrait's slot and scissor, in draw order, and the presentation viewport.
struct DeferredPortraits {
    draws: Vec<(u8, Option<[u32; 4]>)>,
    viewport: Option<[u32; 4]>,
    ordered_blends: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 30.0,
            pitch: 0.0,
            zoom: 1.0,
        }
    }
}

/// Describe an exact RGBA readback mismatch without weakening the check.
///
/// The GPU validation paths deliberately require byte identity.  When that
/// fails, retaining the count, bounds and channel maxima makes an intermittent
/// failure actionable instead of reducing it to a boolean.
pub fn pixel_diff_summary(before: &[u8], after: &[u8], width: u32) -> String {
    if before.len() != after.len() || width == 0 {
        return format!(
            "different readback shapes: before {} bytes, after {} bytes, width {width}",
            before.len(),
            after.len()
        );
    }
    let mut changed = 0usize;
    let mut rgb_changed = 0usize;
    let mut alpha_changed = 0usize;
    let mut maximum = [0u8; 4];
    let mut bounds: Option<[u32; 4]> = None;
    let mut examples = Vec::new();
    for (index, (a, b)) in before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.as_chunks::<4>().0)
        .enumerate()
    {
        if a == b {
            continue;
        }
        changed += 1;
        rgb_changed += usize::from(a[..3] != b[..3]);
        alpha_changed += usize::from(a[3] != b[3]);
        for channel in 0..4 {
            maximum[channel] = maximum[channel].max(a[channel].abs_diff(b[channel]));
        }
        let index = index as u32;
        let point = [index % width, index / width];
        if examples.len() < 8 {
            examples.push(format!("({}, {}) {a:?}->{b:?}", point[0], point[1]));
        }
        match &mut bounds {
            Some([left, top, right, bottom]) => {
                *left = (*left).min(point[0]);
                *top = (*top).min(point[1]);
                *right = (*right).max(point[0]);
                *bottom = (*bottom).max(point[1]);
            }
            slot @ None => *slot = Some([point[0], point[1], point[0], point[1]]),
        }
    }
    format!(
        "{changed} pixels differ ({rgb_changed} RGB, {alpha_changed} alpha), max RGBA delta {maximum:?}, bounds {bounds:?}, first [{}]",
        examples.join(", ")
    )
}

/// One light-filter packet, in paint order.
#[derive(Debug, Clone, Copy, PartialEq)]
enum LightEffect {
    /// The light glare with AF && !AE, right after the opaque lists.
    Glare(crate::light_flare_pass::GlareSettings),
    /// The glare preparation, when either filter is on in masked mode.
    Prepare,
    /// The light flare, after the transparent list.
    Flare(crate::light_flare_pass::FlareSettings),
    /// Every lens-flare packet this frame prepared, in the lens-flare list.
    LensFlares,
    /// The depth-of-field filter, after list 8 and before list 9.
    DepthOfField,
}

/// The shadow pass for `samples`: on Metal, with one fetched pass per scene
/// when this device passed its check (`shadow_fetch`).
#[cfg_attr(not(target_vendor = "apple"), allow(unused_variables))]
fn shadow_colour(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    admission: Option<&crate::scene_pass::ordered_alpha_admission::Owner>,
    samples: u32,
) -> crate::shadow_resolve::ShadowResolve {
    let resolve = crate::shadow_resolve::ShadowResolve::new(device, samples);
    #[cfg(target_vendor = "apple")]
    if let Some(modules) = admission.and_then(|owner| {
        owner.shadow_fetch(samples, || {
            crate::shadow_fetch::qualify(device, queue, samples)
        })
    }) {
        return resolve.with_fetch(device, &modules);
    }
    resolve
}

/// Pending effects as (draw position, effect), in paint order. An effect at
/// position p is drawn before draw p; one at a span's end waits for the next
/// span or the end of the scene, so it lands after shadows and persistence.
fn light_segments(
    events: &mut Vec<(usize, LightEffect)>,
    range: std::ops::Range<usize>,
) -> Vec<(std::ops::Range<usize>, Vec<LightEffect>)> {
    let mut segments = Vec::new();
    let mut start = range.start;
    let mut before = Vec::new();
    while let Some(&(at, effect)) = events.first() {
        if at >= range.end {
            break;
        }
        events.remove(0);
        let at = at.max(start);
        if at > start {
            segments.push((start..at, std::mem::take(&mut before)));
            start = at;
        }
        before.push(effect);
    }
    segments.push((start..range.end, before));
    segments
}

/// Whether the glare prepare that ends `before` can be the first draw of the
/// span after it, which draws. Nothing else lies between them, so it is taken
/// off `before`.
fn take_trailing_prepare(before: &mut Vec<LightEffect>, span: &std::ops::Range<usize>) -> bool {
    let trailing = !span.is_empty() && matches!(before.last(), Some(LightEffect::Prepare));
    if trailing {
        before.pop();
    }
    trailing
}

/// Every pending effect at or before `at`, for a point between spans.
fn light_flush(events: &mut Vec<(usize, LightEffect)>, at: usize) -> Vec<LightEffect> {
    let split = events
        .iter()
        .take_while(|(position, _)| *position <= at)
        .count();
    events.drain(..split).map(|(_, effect)| effect).collect()
}

/// The Fit to window canvas a frame drawn through `camera` occupies: the
/// extent presentation widened the camera by ([`picture_canvas`] over this
/// same target, around its 4:3 or 16:9 composed frame). `NONE` for 4:3,
/// 16:9 and the inspection orbit, which keep every bit.
fn request_canvas(
    camera: Option<&lycoris_render::view::GameCamera>,
) -> lycoris_render::view::CanvasExtent {
    camera.map_or(
        lycoris_render::view::CanvasExtent::NONE,
        lycoris_render::view::GameCamera::canvas_extent,
    )
}

impl GeometryView {
    pub(crate) fn set_light_filters(
        &self,
        state: Option<lycoris_engine::world::background_environment::LightSnapshot>,
    ) {
        self.light_filters_state.set(state);
    }
    pub(crate) fn set_lens_flare_axis(&self, distance: f32) {
        self.lens_flare_axis.set(distance);
    }
    /// Name the picture the next frame draws, for its log lines.
    pub(crate) fn set_picture_tick(&self, tick: Option<u64>) {
        self.picture_tick.set(tick);
    }
    /// Whether this view's shadow batches take the ping-pong pass, the only
    /// one that draws into colour slot one. It is asked with the attachment
    /// size and copy switch [`Self::render_frame`] encodes the batches with.
    fn ping_pong_shadows(&self) -> bool {
        !crate::shadow_pass::draws_in_one_pass(
            &self.shadow_colour,
            Some([self.target.width, self.target.height]),
            crate::shadow_pass::probe().legacy_copy,
        )
    }
    /// Colour slot one, created the first time a frame needs it.
    fn shadow_slot_one(&self, device: &wgpu::Device) -> io::Result<&ShadowSlot> {
        if let Some(slot) = self.shadow_slot.get() {
            return Ok(slot);
        }
        let slot = ShadowSlot::new(device, &self.blend_snapshot, self.target)?;
        Ok(self.shadow_slot.get_or_init(|| slot))
    }
    /// A view whose shadows take the ping-pong pass creates slot one with
    /// its other targets. A failure here is retried, and reported, by the
    /// first frame with shadow batches.
    fn prime_shadow_slot(&self, device: &wgpu::Device) {
        if self.ping_pong_shadows()
            && let Ok(slot) = ShadowSlot::new(device, &self.blend_snapshot, self.target)
        {
            let _ = self.shadow_slot.set(slot);
        }
    }
    /// An optional effect cannot run for this picture. The picture is drawn
    /// without it, and the log says so ([`crate::fault_log`]): failing the
    /// whole scene for it froze or blanked the picture.
    fn skip_effect(&self, effect: &str, error: &dyn std::fmt::Display) {
        let picture = match self.picture_tick.get() {
            Some(tick) => format!("tick {tick}: "),
            None => String::new(),
        };
        crate::fault_log::report(
            "picture.effect-skipped",
            &format!("picture.effect-skipped: {picture}{effect}: {error}"),
        );
    }
    /// Make the persistence filter's target ready and find where it is drawn: its
    /// boundary in the prepared paint order and the TEX1 state it reads.
    fn prepare_persistence(
        &self,
        device: &wgpu::Device,
        pass: &mut Option<crate::persistence_pass::PersistencePass>,
    ) -> io::Result<(usize, u64)> {
        let size = [self.target.width, self.target.height];
        let samples = self.target.sample_count;
        if pass.is_none() {
            let created =
                crate::persistence_pass::PersistencePass::with_samples(device, size, samples);
            *pass = Some(created.map_err(io::Error::other)?);
        }
        let Some(target) = pass.as_mut() else {
            return Err(io::Error::other("persistence target owner absent"));
        };
        target
            .configure_target(device, size, samples)
            .map_err(io::Error::other)?;
        let boundary = self.scene.persistence_boundary()?;
        Ok((boundary, self.scene.persistence_tex1()?))
    }
    /// The native rows each black bar covers at the top and bottom of the
    /// picture this frame: zero when they are hidden or down. `framed`: Fit
    /// to window draws them at the composed frame's edges, not the canvas's.
    pub(crate) fn set_black_bar_rows(&self, rows: f32, framed: bool) {
        self.black_bar_rows.set((rows, framed));
    }
    /// Hold the next scene render's bust-up portraits back for
    /// [`Self::composite_overlay`] to draw over the event obi band. The next
    /// scene render consumes the request.
    pub(crate) fn defer_portraits_once(&self) {
        self.defer_portraits.set(true);
    }

    /// Draw the portraits the last scene render held back over what the
    /// picture holds now. Nothing when none are held.
    pub(crate) fn draw_deferred_portraits(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> io::Result<()> {
        let Some(held) = self.deferred_portraits.borrow_mut().take() else {
            return Ok(());
        };
        let multisampled = self.target.sample_count > 1;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("portrait over the obi"),
        });
        let (colour, source) = if multisampled {
            // The overlay drew into the resolved picture only. Seed the
            // multisampled attachment with it, so the portraits' resolve
            // keeps the obi band instead of the scene under it.
            let mut seed = self.msaa_seed.borrow_mut();
            if seed
                .as_ref()
                .is_none_or(|seed| seed.samples() != self.target.sample_count)
            {
                *seed = Some(crate::msaa_seed::MsaaSeed::new(
                    device,
                    self.target.sample_count,
                ));
            }
            if let Some(seed) = seed.as_ref() {
                seed.encode(device, &mut encoder, &self.views.resolved, &self.views.msaa);
            }
            (&self.views.msaa, &self.blend_sources.msaa)
        } else {
            (
                &self.views.resolved,
                self.blend_sources
                    .resolved
                    .as_ref()
                    .ok_or_else(|| io::Error::other("single-sample blend source absent"))?,
            )
        };
        let last = held.draws.len();
        let defer_resolve = held
            .draws
            .last()
            .is_some_and(|(slot, _)| self.scene.portrait_has_direct_draw(*slot));
        for (index, (slot, scissor)) in held.draws.into_iter().enumerate() {
            self.scene.encode_bustup_colour(
                &mut encoder,
                &self.blend_snapshot,
                source,
                &crate::scene_pass::SceneColourTarget {
                    colour,
                    resolve: (multisampled && (!defer_resolve || index + 1 == last))
                        .then_some(&self.views.resolved),
                    depth: &self.views.depth,
                    clear_colour: None,
                    clear_depth: index == 0,
                    viewport: held.viewport,
                    scissor,
                    prelude: None,
                },
                slot,
                held.ordered_blends,
            )?;
        }
        queue.submit([encoder.finish()]);
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn encode_light_events(
        &self,
        effects: &[LightEffect],
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        resolve: Option<&wgpu::TextureView>,
        viewport: [u32; 4],
    ) -> io::Result<()> {
        if effects.is_empty() {
            return Ok(());
        }
        let pass = self.light_flare_pass.borrow();
        let filters = || {
            pass.as_ref()
                .ok_or_else(|| io::Error::other("light filter GPU owner is absent"))
        };
        // These passes consume the multisampled target. Lens flares may
        // draw nothing and DoF is a separate submission, so neither is a
        // guaranteed replacement for the last resolve.
        let last_writer = effects.iter().rposition(|effect| {
            matches!(
                effect,
                LightEffect::Prepare | LightEffect::Glare(_) | LightEffect::Flare(_)
            )
        });
        let count = effects.len();
        let mut effects = effects.iter().peekable();
        while let Some(effect) = effects.next() {
            // A masked flare straight after the prepare reads only the
            // prepare's alpha; the pair draws as the one result.
            if matches!(effect, LightEffect::Prepare)
                && let Some(&&LightEffect::Flare(settings)) = effects.peek()
                && settings.masked()
            {
                effects.next();
                let resolve =
                    resolve.filter(|_| last_writer.is_none_or(|i| i < count - effects.len()));
                filters()?.encode_prepare_and_masked_flare(
                    encoder, target, resolve, viewport, settings,
                )?;
                continue;
            }
            let resolve = resolve.filter(|_| last_writer.is_none_or(|i| i < count - effects.len()));
            if matches!(effect, LightEffect::LensFlares) {
                if let Some(lens) = self.lens_flare_pass.borrow().as_ref() {
                    lens.encode_draw(encoder, target, resolve, viewport);
                }
                continue;
            }
            if matches!(effect, LightEffect::DepthOfField) {
                // `encode_boundary_events` runs it between submissions.
                continue;
            }
            let pass = filters()?;
            match *effect {
                LightEffect::LensFlares | LightEffect::DepthOfField => {}
                LightEffect::Prepare => pass.encode_prepare(encoder, target, resolve, viewport),
                LightEffect::Glare(settings) => {
                    self.blend_snapshot
                        .capture(encoder, source, Some(viewport))?;
                    pass.encode_glare(
                        queue,
                        encoder,
                        self.blend_snapshot.feedback_bind(),
                        target,
                        resolve,
                        viewport,
                        settings,
                        self.frame_canvas.get(),
                    )?;
                }
                LightEffect::Flare(settings) => {
                    // The flare reads the frame before it first writes
                    // `target`, so it reads the colour source itself.
                    pass.encode(
                        queue,
                        encoder,
                        source,
                        target,
                        resolve,
                        viewport,
                        settings,
                        self.frame_canvas.get(),
                    )?;
                }
            }
        }
        Ok(())
    }
    /// [`Self::encode_light_events`] with the depth-of-field filter among
    /// them: the scene drawn so far is submitted, filtered, and drawing goes
    /// on in a new encoder (re-seeding a multisampled `target` from the
    /// filtered picture). A multisampled span that does not resolve has no
    /// finished picture to filter; it leaves the filter to the frame's end.
    #[allow(clippy::too_many_arguments)]
    fn encode_boundary_events(
        &self,
        effects: Vec<LightEffect>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: &FrameRequest<'_>,
        encoder: &mut crate::scene_pass::encoder::OrderedSceneEncoder,
        gpu_sample: &mut Option<usize>,
        source: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        resolve: Option<&wgpu::TextureView>,
        viewport: [u32; 4],
        filtered: &mut bool,
    ) -> io::Result<()> {
        let Some(at) = effects
            .iter()
            .position(|effect| matches!(effect, LightEffect::DepthOfField))
        else {
            return self
                .encode_light_events(&effects, queue, encoder, source, target, resolve, viewport);
        };
        self.encode_light_events(
            &effects[..at],
            queue,
            encoder,
            source,
            target,
            resolve,
            viewport,
        )?;
        let multisampled = self.target.sample_count > 1;
        if !multisampled || resolve.is_some() {
            self.gpu_timing.borrow_mut().end(encoder, *gpu_sample);
            let scene = std::mem::replace(
                encoder,
                crate::scene_pass::encoder::OrderedSceneEncoder::new(
                    device,
                    "scene_after_depth_of_field",
                    &self.scene_finish,
                ),
            )
            .finish(&self.scene_finish)?;
            queue.submit(scene);
            self.run_depth_of_field(device, queue, request, multisampled.then_some(target), None)?;
            *filtered = true;
            *gpu_sample = self.gpu_timing.borrow_mut().begin(
                device,
                queue,
                encoder,
                "scene_after_depth_of_field",
                None,
                [
                    self.target.width,
                    self.target.height,
                    self.target.sample_count,
                ],
            );
        }
        self.encode_light_events(
            &effects[at + 1..],
            queue,
            encoder,
            source,
            target,
            resolve,
            viewport,
        )
    }
    pub(crate) fn set_mosaics(&self, mosaics: &[lycoris_engine::tail_effects::MosaicDraw]) {
        let mut state = self.mosaic_state.borrow_mut();
        state.clear();
        state.extend_from_slice(mosaics);
    }

    pub(crate) fn set_myopia(&self, frame: Option<lycoris_engine::combat::myopia::MyopiaFrame>) {
        *self.myopia_state.borrow_mut() = frame;
    }
    pub(crate) fn set_persistence(
        &self,
        state: Option<lycoris_engine::world::global_visual::persistence::PersistenceState>,
    ) {
        self.persistence_state.set(state);
    }
    pub(crate) fn set_persistence_advance(&self, advance: bool) {
        self.persistence_advance.set(advance);
    }
    pub(crate) fn export_persistence_media(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<crate::picture_media::PersistenceMediaState, String> {
        match self.persistence_pass.borrow().as_ref() {
            Some(pass) => crate::picture_media::PersistenceMediaState::from_pass(
                pass,
                pass.read_history(device, queue)?,
            ),
            None => crate::picture_media::PersistenceMediaState::new(None),
        }
    }

    pub(crate) fn persistence_checkpoint(
        &self,
    ) -> Option<crate::persistence_pass::PersistenceCheckpoint> {
        self.persistence_pass
            .borrow()
            .as_ref()
            .map(crate::persistence_pass::PersistencePass::checkpoint)
    }

    /// Undo the persistence draw since `checkpoint` (see
    /// [`crate::persistence_pass::PersistencePass::rewind`]).
    pub(crate) fn rewind_persistence(
        &self,
        checkpoint: crate::persistence_pass::PersistenceCheckpoint,
    ) -> bool {
        self.persistence_pass
            .borrow_mut()
            .as_mut()
            .is_some_and(|pass| pass.rewind(checkpoint))
    }

    pub(crate) fn take_persistence_pass(&self) -> Option<crate::persistence_pass::PersistencePass> {
        self.persistence_pass.borrow_mut().take()
    }

    pub(crate) fn restore_persistence_pass(&self, pass: crate::persistence_pass::PersistencePass) {
        *self.persistence_pass.borrow_mut() = Some(pass);
    }
    pub(crate) fn import_persistence_media(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        media: &crate::picture_media::PersistenceMediaState,
    ) -> Result<(), String> {
        media.validate()?;
        let mut retained = self.persistence_pass.borrow_mut();
        if retained.is_none() {
            *retained = Some(crate::persistence_pass::PersistencePass::with_samples(
                device,
                [self.target.width, self.target.height],
                self.target.sample_count,
            )?);
        }
        retained
            .as_mut()
            .ok_or("native persistence history owner is absent")?
            .import_history(queue, media.history.as_deref(), media.restarts)
    }
    pub(crate) fn set_registration_order(&self, orders: impl IntoIterator<Item = (u32, u64)>) {
        self.scene.set_registration_order(orders);
    }
    pub(crate) fn resolved_view(&self) -> &wgpu::TextureView {
        &self.views.resolved
    }

    pub fn copy_resolved_to(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        destination: &wgpu::Texture,
    ) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("copy resolved picture to display snapshot"),
        });
        encoder.copy_texture_to_texture(
            self.texture.as_image_copy(),
            destination.as_image_copy(),
            wgpu::Extent3d {
                width: self.target.width,
                height: self.target.height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
    }

    pub fn read_pixels(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let pitch = self.target.readback_row_pitch();
        let row = self.target.width as usize * 4;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("geometry readback"),
            size: u64::from(pitch) * u64::from(self.target.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pitch),
                    rows_per_image: None,
                },
            },
            self.texture.size(),
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device.poll(wgpu::PollType::wait_indefinitely())?;
        receiver.recv()??;
        let pixels = buffer.slice(..).get_mapped_range()?;
        let mut output = Vec::new();
        output.try_reserve_exact(row * self.target.height as usize)?;
        for line in pixels.chunks_exact(pitch as usize) {
            output.extend_from_slice(&line[..row]);
        }
        drop(pixels);
        buffer.unmap();
        Ok(output)
    }
    pub fn export_png(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        path: &std::path::Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let pixels = self.read_pixels(device, queue)?;
        if crate::scene_pass::particle_probe() {
            // Which tick's particles the written picture carries. The probe's
            // drawn/rewrite lines say what the scene held frame by frame; this
            // says what the capture froze.
            let (tick, digest, quads) = self.scene.particle_probe_state();
            eprintln!(
                "particles.probe capture path={} particle_tick={tick} digest={digest:016x} \
                 quads={quads} {} {} {}",
                path.display(),
                self.scene.particle_probe_gpu(device, queue),
                self.scene.particle_probe_order(),
                self.scene.particle_probe_draws()
            );
        }
        let file = std::fs::File::create_new(path)?;
        let mut encoder = png::Encoder::new(
            std::io::BufWriter::new(file),
            self.target.width,
            self.target.height,
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&pixels)?;
        writer.finish()?;
        Ok(())
    }
    pub fn check_pixels(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<usize, Box<dyn std::error::Error>> {
        let pixels = self.read_pixels(device, queue)?;
        // Distinguish shaded or textured output (including black) from the clear.
        let covered = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|rgba| {
                rgba[..3]
                    .iter()
                    .zip([9u8, 10, 13])
                    .any(|(&a, b)| a.abs_diff(b) > 2)
            })
            .count();
        if covered == 0 {
            return Err("geometry pass produced no visible pixels".into());
        }
        Ok(covered)
    }
    /// Caster triangles the paint list carries and that the ordinary RGB/depth
    /// pass excludes. The reduced-effects report states this count so a dropped
    /// shadow is never invisible to the user.
    pub fn retained_shadow_triangles(&self) -> usize {
        self.scene.stats.shadow_triangles
    }

    /// The prepared scene, for reports and diagnostics.
    pub fn scene(&self) -> &crate::scene_pass::ScenePass {
        &self.scene
    }

    pub(crate) fn set_package_visibility(&mut self, model: u32, hidden: &[(usize, u32)]) {
        self.scene.set_package_visibility(model, hidden);
    }

    /// Replace the camera fog sampled for the picture about to be drawn.
    ///
    /// Fog coefficients and FOGCOL live in the camera uniform, so changing
    /// them does not replace scene content. Callers separately include the
    /// enabled/always classification in their content identity because those
    /// bits decide which package vertices carry `FLAG_FOGGED`.
    pub fn set_fog(&mut self, fog: Option<crate::scene_pass::SceneFog>) {
        self.scene.options.fog = fog;
    }

    /// Facts the reduced-effects report reads. Every one is derived from the
    /// scene that was actually built, never asserted by the caller.
    pub fn scene_facts(
        &self,
        kind: crate::effects_report::SceneKind,
        address: String,
    ) -> crate::effects_report::SceneFacts {
        self.scene_facts_with_shadows(kind, address, 0, self.scene.shadows.len())
    }

    /// The same facts with the shadow pass's own measured result: how many
    /// volume/resolve batches were submitted for this scene and how many
    /// kept casters selected no light. Both are counted by the caller that
    /// ran the pass, never assumed here.
    pub fn scene_facts_with_shadows(
        &self,
        kind: crate::effects_report::SceneKind,
        address: String,
        shadow_volumes: usize,
        shadow_casters_unselected: usize,
    ) -> crate::effects_report::SceneFacts {
        let stats = &self.scene.stats;
        crate::effects_report::SceneFacts {
            kind,
            address,
            triangles: self.triangles,
            decoded_textures: self.decoded_assets,
            unresolved_textures: self.unresolved_assets,
            retained_shadow_triangles: self.retained_shadow_triangles(),
            volume_preview_submitted: false,
            ordered_submission: true,
            all_texture_slots_bound: self.unresolved_assets == 0,
            inherited_state_records: stats.inherited_state,
            unknown_zmsk_records: stats.unknown_zmsk,
            second_passes: stats.second_passes,
            shaded_records: stats.shaded_records,
            unshaded_records: stats.unshaded_records,
            lit_records: stats.lit_records,
            lighting_source: self.scene.lighting.clone(),
            ambient_substituted: self.scene.lighting_ambient_source
                == lycoris_render::ambient::AmbientSource::Substituted,
            ambient_engine_derived: self.scene.lighting_ambient_source.engine_derived(),
            ambient_note: format!(
                "ambient colour = {:?} ({})",
                self.scene.lighting_ambient,
                self.scene.lighting_ambient_source.name()
            ),
            script_hidden_nodes: stats.hidden_by_script_nodes,
            shadow_receiver: !self.scene.receivers.is_empty(),
            shadow_volumes,
            shadow_casters_unselected,
            // Set by whoever resolved the camera: this type renders with the
            // inspection orbit unless `render_frame` was handed a game one.
            game_projection: false,
            game_near_plane: false,
            particle_engines: stats.particle_engines,
            particle_quads: stats.particle_quads,
            particle_partial_spheres: stats.particle_partial_spheres,
            particle_unresolved: self.scene.particle_unresolved().to_vec(),
        }
    }

    pub fn new_with_scene(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        packages: &[crate::scene_pass::ScenePackage<'_>],
        target: CaptureTarget,
        options: crate::scene_pass::SceneOptions,
        lights: Option<&crate::materials::LightBindings>,
    ) -> io::Result<Self> {
        Self::new_with_live_scene(device, queue, packages, &[], target, options, lights)
    }

    /// Bring the uploaded scene's content to a new tick without replacing it.
    ///
    /// The scene keeps its offscreen targets, its shadow bindings and its
    /// kept volume set — none of them depends on where a placement stands —
    /// while [`crate::scene_pass::ScenePass::rewrite_content`] writes the posed
    /// vertex data of the placements that moved back into the buffers they
    /// already occupy. `triangles` is refreshed because a pose whose visibility
    /// lanes moved can change which records the paint list carries.
    ///
    /// An `Err` is a refusal, not a failure: the composed package list is not
    /// the uploaded one, and the caller rebuilds.
    pub fn rewrite_scene_content(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        packages: &[crate::scene_pass::ScenePackage<'_>],
        live: &[Option<crate::scene_pass::LivePlacement<'_>>],
        lights: Option<&crate::materials::LightBindings>,
        prepared: Option<&crate::scene_pass::PreparedSceneContent>,
    ) -> io::Result<crate::scene_pass::ContentRewrite> {
        let stats = self
            .scene
            .rewrite_content(device, queue, packages, live, lights, prepared)?;
        self.triangles = self.scene.stats.triangles;
        self.attach_filter_texture(device)?;
        self.attach_displayed_frame(device)?;
        self.attach_drawing_frame(device)?;
        Ok(stats)
    }

    /// Point a newly named FilterTexture slot at this view's bucket-8 copy.
    /// Scenes without such a record never allocate the copy.
    fn attach_filter_texture(&mut self, device: &wgpu::Device) -> io::Result<()> {
        if !self.scene.filter_texture_pending() {
            return Ok(());
        }
        let capture = self.filter_texture.get_or_insert_with(|| {
            crate::wave_filter_pass::FilterTextureCapture::new(
                device,
                &self.views.resolved,
                [self.target.width, self.target.height],
            )
        });
        self.scene.register_filter_texture(device, capture.view())
    }

    /// Point a newly named displayed-frame slot at this view's copy.
    fn attach_displayed_frame(&mut self, device: &wgpu::Device) -> io::Result<()> {
        if !self.scene.displayed_frame_pending() {
            return Ok(());
        }
        let target = self.target;
        let frame = self
            .displayed_frame
            .get_or_init(|| DisplayedFrame::new(device, target));
        self.scene.register_displayed_frame(device, &frame.view)
    }

    /// Point a newly named drawing-frame slot at this view's copy.
    fn attach_drawing_frame(&mut self, device: &wgpu::Device) -> io::Result<()> {
        if !self.scene.drawing_frame_pending() {
            return Ok(());
        }
        let target = self.target;
        let frame = self
            .drawing_frame
            .get_or_init(|| DisplayedFrame::new(device, target));
        self.scene.register_drawing_frame(device, &frame.view)
    }

    /// Whether each new picture is kept for the next to sample.
    pub(crate) fn set_frame_history(&self, keep: bool) {
        self.keep_displayed_frame.set(keep);
    }

    /// Keep the finished picture as the frame on display, once per new
    /// picture while the session asks for it.
    fn keep_finished_picture(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if !self.keep_displayed_frame.get() || !self.persistence_advance.get() {
            return;
        }
        let target = self.target;
        let frame = self
            .displayed_frame
            .get_or_init(|| DisplayedFrame::new(device, target));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("keep displayed frame"),
        });
        encoder.copy_texture_to_texture(
            self.texture.as_image_copy(),
            frame.texture.as_image_copy(),
            wgpu::Extent3d {
                width: target.width,
                height: target.height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
    }

    /// [`Self::new_with_scene`] with a live placement and pose per package.
    ///
    /// `live` is parallel to `packages` and an empty slice is exactly
    /// [`Self::new_with_scene`]; see [`crate::scene_pass::LivePlacement`].
    pub fn new_with_live_scene(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        packages: &[crate::scene_pass::ScenePackage<'_>],
        live: &[Option<crate::scene_pass::LivePlacement<'_>>],
        target: CaptureTarget,
        options: crate::scene_pass::SceneOptions,
        lights: Option<&crate::materials::LightBindings>,
    ) -> io::Result<Self> {
        Self::new_with_scene_content(device, queue, packages, live, target, options, lights, None)
    }

    /// Replace topology while keeping targets, shadow pipelines, source
    /// bindings and the registered egui texture. Caster ordinals belong to the
    /// layout, so only their kept volume buffers are reset on success.
    pub fn replace_scene_content(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        packages: &[crate::scene_pass::ScenePackage<'_>],
        live: &[Option<crate::scene_pass::LivePlacement<'_>>],
        lights: Option<&crate::materials::LightBindings>,
        prepared: &crate::scene_pass::PreparedSceneContent,
    ) -> io::Result<()> {
        self.scene
            .replace_scene_content(device, queue, packages, live, lights, prepared)?;
        *self.shadow_volumes.get_mut() = self.shadow_volume.retained(device);
        self.triangles = self.scene.stats.triangles;
        self.decoded_assets = self.scene.decoded_materials();
        self.unresolved_assets = self.scene.unresolved_materials().len();
        self.attach_filter_texture(device)?;
        self.attach_displayed_frame(device)?;
        self.attach_drawing_frame(device)
    }

    /// Give the view targets of `target`'s size while keeping its scene, the
    /// scene's pipelines and material library, and the game's persistence
    /// history and projector memory. Everything bound to the old targets is
    /// rebound or dropped, so the view draws what a new view of this size
    /// draws. A sample-count change is refused: it needs new pipelines. On
    /// an error the view keeps its old targets and still draws at that size.
    pub(crate) fn resize_targets(
        &mut self,
        device: &wgpu::Device,
        target: CaptureTarget,
    ) -> io::Result<()> {
        if target == self.target {
            return Ok(());
        }
        target.validate()?;
        if target.sample_count != self.target.sample_count {
            return Err(io::Error::other(format!(
                "a change from {}x to {}x samples needs a new view",
                self.target.sample_count, target.sample_count
            )));
        }
        let started = std::env::var_os("LYCORIS_LAYOUT_PROBE").map(|_| std::time::Instant::now());
        let previous = self.target;
        // Caches rebuilt on their next use go before the new targets are
        // made, so less of the old set is held while they are.
        self.forget_size_bound_state(device);
        let size = [target.width, target.height];
        let built = crate::scene_pass::ordered_alpha_admission::scoped_attempt(device, || {
            let (texture, views) = target_attachments(device, target);
            let blend_snapshot = self
                .blend_snapshot
                .resized(device, size)
                .map_err(|error| error.to_string())?;
            let blend_sources =
                BlendSources::new(device, &blend_snapshot, &views, target.sample_count)
                    .map_err(|error| error.to_string())?;
            Ok((texture, views, blend_snapshot, blend_sources))
        });
        let (texture, views, blend_snapshot, blend_sources) = built.map_err(|error| {
            io::Error::other(format!(
                "picture targets at {}x{}: {error}",
                target.width, target.height
            ))
        })?;
        self.target = target;
        self.texture = texture;
        self.views = views;
        self.blend_snapshot = blend_snapshot;
        self.blend_sources = blend_sources;
        self.prime_shadow_slot(device);
        // The filter-texture copy is the resolved target's size and samples
        // it, so a new one is made, and registered when the scene names it.
        self.filter_texture = None;
        self.scene.forget_filter_texture();
        if let Err(error) = self.attach_filter_texture(device) {
            self.skip_effect("filter texture", &error);
        }
        // The kept picture is the old size; the next one kept is the new.
        self.displayed_frame = std::cell::OnceCell::new();
        self.scene.forget_displayed_frame();
        if let Err(error) = self.attach_displayed_frame(device) {
            self.skip_effect("displayed frame", &error);
        }
        self.drawing_frame = std::cell::OnceCell::new();
        self.scene.forget_drawing_frame();
        if let Err(error) = self.attach_drawing_frame(device) {
            self.skip_effect("drawing frame", &error);
        }
        // The depth of field is rebound to the new targets, or left out and
        // rebuilt on its next use; it never stays bound to the old ones.
        let dof = self.dof.get_mut().take();
        let dof = match dof {
            Some(pass) => match pass.into_resized(
                device,
                target.width,
                target.height,
                &self.views.resolved,
                &self.views.depth_sample,
            ) {
                Ok(pass) => {
                    *self.dof.get_mut() = Some(pass);
                    "resized"
                }
                Err(error) => {
                    self.skip_effect("depth of field", &error);
                    "left out"
                }
            },
            None => "none",
        };
        if let Some(started) = started {
            eprintln!(
                "LAYOUTTIMING resize {}x{} to {}x{} samples={} total={:.3}ms dof={dof}",
                previous.width,
                previous.height,
                target.width,
                target.height,
                target.sample_count,
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
        Ok(())
    }

    /// Reset what a resize cannot carry over: objects bound to the old
    /// targets, or holding what was read at the old size. Each is rebuilt on
    /// its next use. Every field is named, so a new one has to be sorted here.
    fn forget_size_bound_state(&mut self, device: &wgpu::Device) {
        let Self {
            // Replaced by `resize_targets` once the new targets exist.
            target: _,
            texture: _,
            views: _,
            blend_snapshot: _,
            blend_sources: _,
            filter_texture: _,
            displayed_frame: _,
            drawing_frame: _,
            dof: _,
            // Independent of the target size.
            triangles: _,
            scene: _,
            shadow_colour: _,
            shadow_volume,
            shadow_timing: _,
            gpu_timing: _,
            scene_finish: _,
            light_flare_pass: _,
            display_alpha: _,
            msaa_seed: _,
            decoded_assets: _,
            unresolved_assets: _,
            // Follows the new size on its next use and keeps the game's history.
            persistence_pass: _,
            // Set for every picture.
            myopia_state: _,
            mosaic_state: _,
            light_filters_state: _,
            lens_flare_axis: _,
            black_bar_rows: _,
            frame_canvas: _,
            picture_tick: _,
            persistence_state: _,
            persistence_advance: _,
            keep_displayed_frame: _,
            defer_portraits: _,
            // Bound to the old targets or read at the old size.
            shadow_slot,
            shadow_bindings,
            shadow_batch_rows,
            shadow_volumes,
            wave_filter,
            myopia_pass,
            lens_flare_pass,
            deferred_portraits,
        } = self;
        *shadow_slot = std::cell::OnceCell::new();
        *shadow_bindings.get_mut() = Default::default();
        shadow_batch_rows.get_mut().clear();
        *shadow_volumes.get_mut() = shadow_volume.retained(device);
        *wave_filter.get_mut() = None;
        *myopia_pass.get_mut() = None;
        *lens_flare_pass.get_mut() = None;
        *deferred_portraits.get_mut() = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_scene_content(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        packages: &[crate::scene_pass::ScenePackage<'_>],
        live: &[Option<crate::scene_pass::LivePlacement<'_>>],
        target: CaptureTarget,
        options: crate::scene_pass::SceneOptions,
        lights: Option<&crate::materials::LightBindings>,
        prepared: Option<&crate::scene_pass::PreparedSceneContent>,
    ) -> io::Result<Self> {
        Self::new_with_scene_content_impl(
            device, queue, None, packages, live, target, options, lights, prepared,
        )
    }

    pub fn new_with_scene_owned(
        owner: &crate::scene_pass::ordered_alpha_admission::Owner,
        packages: &[crate::scene_pass::ScenePackage<'_>],
        target: CaptureTarget,
        options: crate::scene_pass::SceneOptions,
        lights: Option<&crate::materials::LightBindings>,
    ) -> io::Result<Self> {
        Self::new_with_scene_content_owned(owner, packages, &[], target, options, lights, None)
    }

    pub fn new_with_live_scene_owned(
        owner: &crate::scene_pass::ordered_alpha_admission::Owner,
        packages: &[crate::scene_pass::ScenePackage<'_>],
        live: &[Option<crate::scene_pass::LivePlacement<'_>>],
        target: CaptureTarget,
        options: crate::scene_pass::SceneOptions,
        lights: Option<&crate::materials::LightBindings>,
    ) -> io::Result<Self> {
        Self::new_with_scene_content_owned(owner, packages, live, target, options, lights, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_scene_content_owned(
        owner: &crate::scene_pass::ordered_alpha_admission::Owner,
        packages: &[crate::scene_pass::ScenePackage<'_>],
        live: &[Option<crate::scene_pass::LivePlacement<'_>>],
        target: CaptureTarget,
        options: crate::scene_pass::SceneOptions,
        lights: Option<&crate::materials::LightBindings>,
        prepared: Option<&crate::scene_pass::PreparedSceneContent>,
    ) -> io::Result<Self> {
        Self::new_with_scene_content_impl(
            owner.device(),
            owner.queue(),
            Some(owner),
            packages,
            live,
            target,
            options,
            lights,
            prepared,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_scene_content_impl(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        admission: Option<&crate::scene_pass::ordered_alpha_admission::Owner>,
        packages: &[crate::scene_pass::ScenePackage<'_>],
        live: &[Option<crate::scene_pass::LivePlacement<'_>>],
        target: CaptureTarget,
        options: crate::scene_pass::SceneOptions,
        lights: Option<&crate::materials::LightBindings>,
        prepared: Option<&crate::scene_pass::PreparedSceneContent>,
    ) -> io::Result<Self> {
        target.validate()?;
        // With no live actor the plain entry point is taken, so a scene that
        // has always been built this way still goes through exactly the call
        // it did before.
        let scene = if let Some(owner) = admission {
            crate::scene_pass::ScenePass::build_scene_content_owned(
                owner,
                packages,
                live,
                target.sample_count,
                options,
                lights,
                prepared,
            )?
        } else if let Some(prepared) = prepared {
            crate::scene_pass::ScenePass::build_scene_content(
                device,
                queue,
                packages,
                live,
                target.sample_count,
                options,
                lights,
                Some(prepared),
            )?
        } else if live.iter().all(Option::is_none) {
            crate::scene_pass::ScenePass::build_scene(
                device,
                queue,
                packages,
                target.sample_count,
                options,
                lights,
            )?
        } else {
            crate::scene_pass::ScenePass::build_scene_live(
                device,
                queue,
                packages,
                live,
                target.sample_count,
                options,
                lights,
            )?
        };
        for diagnostic in &scene.diagnostics {
            eprintln!("scene: {diagnostic}");
        }
        for reference in scene.unresolved_materials() {
            eprintln!("unresolved material: {}", reference.summary());
        }
        for shadow in &scene.shadows {
            eprintln!(
                "Pending shadow pass: FPS segment {}, flags {:#x}, {} retained source triangles, parameters {:?}; light/plane unavailable",
                shadow.mesh_segment,
                shadow.flags,
                shadow.vertices.len() / 3,
                shadow.parameters
            );
        }
        let (texture, views) = target_attachments(device, target);
        let shadow_volume = crate::shadow_volume::ShadowVolume::new(device, target.sample_count);
        let shadow_volumes = std::cell::RefCell::new(shadow_volume.retained(device));
        let blend_snapshot = crate::scene_feedback::GsBlendSnapshot::new(
            device,
            scene.feedback_layout(),
            [target.width, target.height],
            target.sample_count,
        )?;
        let blend_sources =
            BlendSources::new(device, &blend_snapshot, &views, target.sample_count)?;
        let mut result = Self {
            target,
            texture,
            triangles: scene.stats.triangles,
            decoded_assets: scene.decoded_materials(),
            unresolved_assets: scene.unresolved_materials().len(),
            scene,
            views,
            blend_snapshot,
            blend_sources,
            shadow_slot: std::cell::OnceCell::new(),
            shadow_colour: shadow_colour(device, queue, admission, target.sample_count),
            shadow_volume,
            shadow_bindings: std::cell::RefCell::default(),
            shadow_timing: std::cell::RefCell::default(),
            gpu_timing: std::cell::RefCell::default(),
            shadow_batch_rows: std::cell::RefCell::default(),
            shadow_volumes,
            wave_filter: std::cell::RefCell::new(None),
            filter_texture: None,
            displayed_frame: std::cell::OnceCell::new(),
            keep_displayed_frame: std::cell::Cell::new(false),
            drawing_frame: std::cell::OnceCell::new(),
            myopia_state: std::cell::RefCell::new(None),
            mosaic_state: std::cell::RefCell::new(Vec::new()),
            light_filters_state: std::cell::Cell::new(None),
            light_flare_pass: std::cell::RefCell::new(None),
            lens_flare_pass: std::cell::RefCell::new(None),
            lens_flare_axis: std::cell::Cell::new(0.0),
            black_bar_rows: std::cell::Cell::new((0.0, false)),
            frame_canvas: std::cell::Cell::new(lycoris_render::view::CanvasExtent::NONE),
            picture_tick: std::cell::Cell::new(None),
            myopia_pass: std::cell::RefCell::new(None),
            persistence_state: std::cell::Cell::new(None),
            persistence_pass: std::cell::RefCell::new(None),
            persistence_advance: std::cell::Cell::new(true),
            dof: std::cell::RefCell::new(None),
            display_alpha: std::cell::RefCell::new(None),
            defer_portraits: std::cell::Cell::new(false),
            deferred_portraits: std::cell::RefCell::new(None),
            msaa_seed: std::cell::RefCell::new(None),
            scene_finish: Default::default(),
        };
        result.prime_shadow_slot(device);
        result.attach_filter_texture(device)?;
        result.attach_displayed_frame(device)?;
        result.attach_drawing_frame(device)?;
        // Playback immediately submits its own selected camera. The inspection
        // draw would never be shown and must not add a second full pass at
        // each layout change; standalone viewers still receive their preview.
        if prepared.is_none() {
            result.render(device, queue, Camera::default())?;
        }
        Ok(result)
    }
    pub fn render(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: Camera,
    ) -> io::Result<()> {
        self.render_with_shadows(device, queue, camera, &[])
    }

    /// Submissions must use the same inspection world-to-clip transform as the
    /// receiver geometry. Scene loading supplies resolved lighting and volumes.
    pub fn render_with_shadows(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: Camera,
        shadows: &[crate::shadow_pass::SceneBatch<'_>],
    ) -> io::Result<()> {
        if !(-180.0..=180.0).contains(&camera.yaw)
            || !(-89.0..=89.0).contains(&camera.pitch)
            || !(0.1..=8.0).contains(&camera.zoom)
        {
            return Err(io::Error::other("invalid inspection camera"));
        }
        let (clip, view_matrix) =
            crate::inspection_camera::matrices(camera, self.scene.center(), self.scene.extent())?;
        self.render_frame(
            device,
            queue,
            &FrameRequest {
                projected: &[],
                clip,
                view: view_matrix,
                viewport: None,
                background: INSPECTION_BACKGROUND,
                shadows,
                camera: None,
                focus: None,
                shadow_clip: None,
            },
        )
    }

    /// The same colour pass, with the world-to-clip transform, the presentation
    /// viewport and the clear colour all stated by the caller.
    ///
    /// [`Self::render_with_shadows`] is this with the inspection orbit's
    /// matrices, no viewport restriction and the inspection background, so the
    /// two cannot drift. A caller drawing through
    /// `lycoris_render::view::GameCamera` supplies `wgpu_clip()` and `view()`
    /// here and letterboxes by **restricting the viewport**
    /// (`view::letterbox_viewport`), never by scaling the projection.
    pub fn render_frame(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: &FrameRequest<'_>,
    ) -> io::Result<()> {
        let (clip, view_matrix, mut shadows) = (request.clip, request.view, request.shadows);
        if let Some([x, y, width, height]) = request.viewport
            && (width == 0
                || height == 0
                || x.saturating_add(width) > self.target.width
                || y.saturating_add(height) > self.target.height)
        {
            return Err(io::Error::other(
                "presentation viewport is outside the render target",
            ));
        }
        let shadow_clip = request.shadow_clip.unwrap_or(clip);
        if shadows
            .iter()
            .flat_map(|batch| batch.volumes)
            .any(|submission| !submission.matches_transform(&shadow_clip))
        {
            return Err(io::Error::other(
                "shadow submission uses a stale receiver transform",
            ));
        }
        // The ping-pong shadow pass needs colour slot one. When it cannot be
        // created, this picture is drawn without its shadows, decided before
        // anything picks the colour attachment for them.
        let mut shadow_slot = self.shadow_slot.get();
        if shadow_slot.is_none() && !shadows.is_empty() && self.ping_pong_shadows() {
            match self.shadow_slot_one(device) {
                Ok(slot) => shadow_slot = Some(slot),
                Err(error) => {
                    self.skip_effect("shadows", &error);
                    shadows = &[];
                }
            }
        }
        let restrict = |pass: &mut wgpu::RenderPass<'_>| {
            if let Some([x, y, width, height]) = request.viewport {
                pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
                pass.set_scissor_rect(x, y, width, height);
            }
        };
        let timing = ShadowTimingMode::selected();
        let started = (timing != ShadowTimingMode::Off).then(std::time::Instant::now);
        let scene_started = scene_timing_enabled().then(std::time::Instant::now);
        let mut scene_cost = SceneFrameCost::default();
        let view = &self.views.resolved;
        let msaa_view = &self.views.msaa;
        let depth_view = &self.views.depth;
        // At one sample there is nothing to resolve: the colour pass draws
        // straight into the single-sample target, which is what the GS does.
        // A resolve target on a single-sample attachment is invalid, so this is
        // a branch rather than a no-op resolve.
        let multisampled = self.target.sample_count > 1;
        // DX12 can change stored MSAA samples when blended submissions share
        // a pass. Rebinding attachments between draws keeps them stable; this
        // backend emits no resource barrier for a Store/Load pair alone. Keep
        // the draw states, sample count and resolve points intact.
        let ordered_blends = multisampled && device.adapter_info().backend == wgpu::Backend::Dx12;
        let defer_portraits = self.defer_portraits.replace(false);
        self.deferred_portraits.borrow_mut().take();
        self.scene.set_pass_partition_viewport(
            [self.target.width, self.target.height],
            request.viewport,
        )?;
        // Fit to window: the screen-locked sub camera and the bust-up portraits
        // are drawn into the composed frame of the canvas.
        let canvas = request_canvas(request.camera);
        self.scene.set_canvas(canvas);
        self.frame_canvas.set(canvas);
        // The order, the near-plane rejection and the index upload happen once
        // for this camera; the resolve point comes back with them.
        self.scene.render_multipass(device, queue)?;
        let resolve_at = if scene_started.is_some() {
            self.scene.prepare_profiled(
                queue,
                &clip,
                &view_matrix,
                request.camera,
                Some(&mut scene_cost.preparation),
            )?
        } else {
            self.scene
                .prepare(queue, &clip, &view_matrix, request.camera)?
        };

        // Map setup creates the clear object even when every receiver is
        // clipped/transparent. Then bucket0 starts at that clear, before any
        // ordinary draw; absence of a surviving receiver is not its absence.
        let resolve_at = if self.scene.receivers.is_empty() {
            resolve_at
        } else {
            Some(resolve_at.unwrap_or(0))
        };
        if std::env::var_os("LYCORIS_BUSTUP_PROBE").is_some() {
            eprintln!(
                "BUSTUPPROBE packages {} with a bust-up {} items {}",
                self.scene.package_count(),
                self.scene.bustup_package_count(),
                self.scene.bustup_item_count(),
            );
        }
        // Everything from here to the encoder is an optional effect. One that
        // cannot be prepared is left out of this picture and logged
        // (`skip_effect`); the scene itself is still drawn.
        let bustups = match self.scene.prepare_bustups(queue) {
            Ok(bustups) => bustups,
            Err(error) => {
                self.skip_effect("bust-up portraits", &error);
                [None; 2]
            }
        };
        let split = resolve_at.is_some();
        let mut persistence_pass = self.persistence_pass.borrow_mut();
        // The persistence filter is drawn only when its target, its place in the paint
        // order and its TEX1 state are all known before anything is encoded.
        let persistence = match self.persistence_state.get() {
            Some(state) => match self.prepare_persistence(device, &mut persistence_pass) {
                Ok((boundary, tex1)) => Some((state, boundary, tex1)),
                Err(error) => {
                    self.skip_effect("persistence", &error);
                    None
                }
            },
            None => None,
        };
        let persistence_at = persistence.map(|(_, boundary, _)| boundary);
        let filters = self.scene.frame_filters();
        let myopia = *self.myopia_state.borrow();
        let mosaics = self.mosaic_state.borrow().clone();
        let mut wave_filter = self.wave_filter.borrow_mut();
        let mut myopia_pass = self.myopia_pass.borrow_mut();
        let mut wave_frame = !filters.is_empty() || myopia.is_some() || !mosaics.is_empty();
        let filter_texture_frame = self
            .filter_texture
            .as_ref()
            .filter(|_| self.scene.draws_filter_texture());
        let drawing_frame = self
            .drawing_frame
            .get()
            .filter(|_| self.scene.draws_drawing_frame());
        // The bucket-8 screen filters: a Myopia or mosaic fault keeps the
        // wave filters, and a wave-filter fault leaves all of them out.
        let mut prepare_filters = || -> io::Result<crate::wave_filter_pass::Order> {
            let capture_mode = self.scene.filter_capture_mode()?;
            if wave_filter
                .as_ref()
                .is_none_or(|pass| pass.mode() != capture_mode)
            {
                *wave_filter = Some(crate::wave_filter_pass::WaveFilterPass::new(
                    device,
                    view,
                    self.target.sample_count,
                    capture_mode,
                )?);
            }
            let pass = wave_filter
                .as_mut()
                .ok_or_else(|| io::Error::other("wave-filter pass absent"))?;
            pass.prepare(
                device,
                queue,
                &filters,
                crate::wave_filter_pass::Frame {
                    clip: &clip,
                    camera: request.camera,
                    viewport: request.viewport.unwrap_or([
                        0,
                        0,
                        self.target.width,
                        self.target.height,
                    ]),
                    target: [self.target.width, self.target.height],
                },
            )?;
            let mut prepare_myopia = || -> io::Result<crate::wave_filter_pass::Order> {
                let camera = request.camera.ok_or_else(|| {
                    io::Error::other("Myopia Draw requires its published native camera")
                })?;
                if myopia_pass
                    .as_ref()
                    .is_none_or(|pass| pass.mode() != capture_mode)
                {
                    *myopia_pass = Some(crate::myopia_pass::MyopiaPass::new(
                        device,
                        pass.snapshot(),
                        self.scene.feedback_layout(),
                        self.target.sample_count,
                        capture_mode,
                    ));
                }
                let owner = myopia_pass
                    .as_mut()
                    .ok_or_else(|| io::Error::other("Myopia GPU owner is absent"))?;
                // The snapshot is reallocated when a Fit to window canvas
                // changes size; rebind before drawing from it.
                owner.bind_source(device, pass);
                owner.prepare(device, queue, camera, myopia, &mosaics)?;
                let keys = crate::myopia_pass::registration_keys(myopia.as_ref(), &mosaics);
                self.scene.myopia_filter_order(&filters, &keys)
            };
            if myopia.is_some() || !mosaics.is_empty() {
                match prepare_myopia() {
                    Ok(order) => return Ok(order),
                    Err(error) => self.skip_effect("Myopia and mosaic filters", &error),
                }
            }
            self.scene.filter_order(&filters)
        };
        let filter_order = if wave_frame {
            match prepare_filters() {
                Ok(order) => Some(order),
                Err(error) => {
                    self.skip_effect("bucket-8 screen filters", &error);
                    wave_frame = false;
                    None
                }
            }
        } else {
            None
        };
        let filter_order = match filter_order {
            None if filter_texture_frame.is_some() || drawing_frame.is_some() => {
                Some(self.scene.filter_order(&[])?)
            }
            order => order,
        };
        #[cfg(test)]
        {
            let bundle_started = scene_started.map(|_| std::time::Instant::now());
            self.scene.prepare_bundles(device, split);
            if let Some(start) = bundle_started {
                scene_cost.preparation.bundles = start.elapsed().as_secs_f64() * 1000.0;
            }
        }
        let record_started = scene_started.map(|start| {
            let now = std::time::Instant::now();
            scene_cost.prepare = now.duration_since(start).as_secs_f64() * 1000.0;
            now
        });
        // The colour pass is split only when there is both a resolve point and
        // something to resolve; without a receiver the whole list is painted
        // in one span. A single-sample frame with shadow batches paints the
        // scene into slot zero so the batches have a source to read, and the
        // last batch writes the finished colour into `view` (a one-sample
        // attachment has no resolve target); with no batch it draws straight
        // into `view`, as the GS does. The light glare, its preparation and
        // the light flare are GS packets placed between the paint lists;
        // `LYCORIS_LIGHT_FILTERS=off` leaves them out of the same binary, a
        // measurement switch, never a policy.
        let light_state = self.light_filters_state.get().filter(|_| {
            !std::env::var_os("LYCORIS_LIGHT_FILTERS")
                .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("off"))
        });
        let glare = light_state
            .and_then(|state| state.glare)
            .and_then(crate::light_flare_pass::GlareSettings::from_state);
        let flare = light_state
            .and_then(|state| state.flare)
            .and_then(crate::light_flare_pass::FlareSettings::from_state);
        let mut light_events = Vec::new();
        // The light glare and flare are left out of a picture whose paint
        // order cannot place them.
        let light_boundaries = if glare.is_some() || flare.is_some() {
            let opaque_end = self.scene.light_prepare_boundary();
            let transparent_end = self.scene.light_flare_boundary();
            match (opaque_end, transparent_end) {
                (Ok(opaque_end), Ok(transparent_end)) => Some((opaque_end, transparent_end)),
                (Err(error), _) | (_, Err(error)) => {
                    self.skip_effect("light glare and flare", &error);
                    None
                }
            }
        } else {
            None
        };
        if let Some((opaque_end, transparent_end)) = light_boundaries {
            // Lists 0..6 precede the unmasked glare and Prepare; the alpha
            // clear keeps every one of them, particles included, out of the
            // masked filters.
            if let Some(glare) = glare.filter(|glare| !glare.masked()) {
                light_events.push((opaque_end, LightEffect::Glare(glare)));
            }
            if glare.is_some_and(|glare| glare.masked())
                || flare.is_some_and(|flare| flare.masked())
            {
                light_events.push((opaque_end, LightEffect::Prepare));
            }
            // The masked glare needs a non-empty transparent list.
            if let Some(glare) = glare.filter(|glare| glare.masked())
                && transparent_end > opaque_end
            {
                light_events.push((transparent_end, LightEffect::Glare(glare)));
            }
            if let Some(flare) = flare {
                light_events.push((transparent_end, LightEffect::Flare(flare)));
            }
        }
        let flare_viewport =
            request
                .viewport
                .unwrap_or([0, 0, self.target.width, self.target.height]);
        let light_filters = !light_events.is_empty();
        // Lens flares: each flare is prepared for rendering, the coverage
        // investigators having run on the readback the last frame stored.
        if let Some(camera) = request.camera
            && !self.scene.lens_flares().is_empty()
        {
            let mut slot = self.lens_flare_pass.borrow_mut();
            let mut pass_asked = false;
            let mut prepare_flares = || -> io::Result<Option<usize>> {
                let flare_camera = lycoris_render::lens_flare::FlareCamera::from_game_camera(
                    camera,
                    self.lens_flare_axis.get(),
                )?;
                if slot
                    .as_ref()
                    .is_none_or(|pass| pass.samples() != self.target.sample_count)
                {
                    *slot = Some(crate::lens_flare_pass::LensFlarePass::new(
                        device,
                        self.target.sample_count,
                    ));
                }
                let pass = slot
                    .as_mut()
                    .ok_or_else(|| io::Error::other("lens flare GPU owner is absent"))?;
                pass_asked = true;
                if pass.prepare(
                    device,
                    queue,
                    self.scene.lens_flares(),
                    &flare_camera,
                    flare_viewport,
                    [self.target.width, self.target.height],
                )? {
                    return Ok(Some(self.scene.lens_flare_boundary()?));
                }
                Ok(None)
            };
            match prepare_flares() {
                Ok(Some(boundary)) => light_events.push((boundary, LightEffect::LensFlares)),
                Ok(None) => {}
                Err(error) => {
                    self.skip_effect("lens flares", &error);
                    // A pass that stopped part-way holds coverage requests it
                    // never wrote the windows for, so it starts again from no
                    // coverage. A camera the flares cannot use asked nothing
                    // of the pass, which keeps its coverage.
                    if pass_asked {
                        *slot = None;
                    }
                }
            }
        } else {
            *self.lens_flare_pass.borrow_mut() = None;
        }
        // The depth-of-field filter is not depth-sorted: it runs after list 8
        // (and the glare, flare and filter-texture passes) and before list 9,
        // so lens flares and later lists stay sharp.
        let mut filtered = false;
        if request
            .focus
            .as_ref()
            .is_some_and(lycoris_engine::depth_of_field::FocusDepthState::active)
        {
            match self.scene.depth_of_field_boundary() {
                Ok(at) => {
                    // After the glare and flare an empty list 8 leaves at the
                    // same draw, before the lens flares an empty list 9 does.
                    let index = light_events
                        .iter()
                        .position(|(position, effect)| {
                            *position > at
                                || (*position == at && matches!(effect, LightEffect::LensFlares))
                        })
                        .unwrap_or(light_events.len());
                    light_events.insert(index, (at, LightEffect::DepthOfField));
                }
                Err(error) => self.skip_effect("depth of field placement", &error),
            }
        }
        if light_filters
            && self
                .light_flare_pass
                .borrow()
                .as_ref()
                .is_none_or(|pass| pass.samples() != self.target.sample_count)
        {
            *self.light_flare_pass.borrow_mut() =
                Some(crate::light_flare_pass::LightFlarePass::new(
                    device,
                    self.scene.feedback_layout(),
                    self.target.sample_count,
                ));
        }
        let (colour_view, colour_source) = if multisampled || !shadows.is_empty() {
            (msaa_view, &self.blend_sources.msaa)
        } else {
            (
                view,
                self.blend_sources
                    .resolved
                    .as_ref()
                    .ok_or_else(|| io::Error::other("single-sample blend source absent"))?,
            )
        };
        let mut encoder = crate::scene_pass::encoder::OrderedSceneEncoder::new(
            device,
            "scene_main",
            &self.scene_finish,
        );
        let mut gpu_sample = self.gpu_timing.borrow_mut().begin(
            device,
            queue,
            &mut encoder,
            "scene_main",
            None,
            [
                self.target.width,
                self.target.height,
                self.target.sample_count,
            ],
        );
        let submissions = self.scene.resolve_point().1;
        let first_end = if let Some(order) = &filter_order {
            if split {
                resolve_at.unwrap_or(order.capture_at).min(order.capture_at)
            } else {
                order.capture_at
            }
        } else if split {
            resolve_at.unwrap_or(submissions)
        } else {
            submissions
        };
        let first_end = first_end.min(persistence_at.unwrap_or(submissions));
        // A glare prepare right before a span is that span's first draw.
        let flare_pass = self.light_flare_pass.borrow();
        let draw_prepare = |pass: &mut wgpu::RenderPass<'_>| {
            if let Some(flare) = flare_pass.as_ref() {
                flare.draw_prepare_in_scene(pass);
            }
        };
        let prepare_first = |before: &mut Vec<LightEffect>, segment: &std::ops::Range<usize>| {
            (flare_pass.is_some() && take_trailing_prepare(before, segment))
                .then_some(&draw_prepare as &dyn Fn(&mut wgpu::RenderPass<'_>))
        };
        for (index, (segment, mut before)) in light_segments(&mut light_events, 0..first_end)
            .into_iter()
            .enumerate()
        {
            let prelude = prepare_first(&mut before, &segment);
            if !before.is_empty() {
                self.encode_boundary_events(
                    before,
                    device,
                    queue,
                    request,
                    &mut encoder,
                    &mut gpu_sample,
                    colour_source,
                    colour_view,
                    (multisampled && !split).then_some(view),
                    flare_viewport,
                    &mut filtered,
                )?;
            }
            // The first span carries the clears even when it draws nothing.
            if index == 0 || !segment.is_empty() {
                self.scene.encode_colour_range(
                    &mut encoder,
                    &self.blend_snapshot,
                    colour_source,
                    &crate::scene_pass::SceneColourTarget {
                        colour: colour_view,
                        resolve: (multisampled && !split).then_some(view),
                        depth: depth_view,
                        clear_colour: (index == 0).then_some(request.background),
                        clear_depth: index == 0,
                        viewport: request.viewport,
                        scissor: request.viewport,
                        prelude,
                    },
                    segment,
                    ordered_blends,
                )?;
            }
        }
        self.scene.encode_projected_shadows(
            device,
            &mut encoder,
            &self.blend_snapshot,
            colour_source,
            &crate::scene_pass::SceneColourTarget {
                colour: colour_view,
                resolve: multisampled.then_some(view),
                depth: depth_view,
                clear_colour: None,
                clear_depth: false,
                viewport: request.viewport,
                scissor: request.viewport,
                prelude: None,
            },
            request.projected,
        )?;
        let slot = crate::shadow_pass::encode_scene_slots(
            device,
            &mut encoder,
            &self.shadow_colour,
            &self.shadow_volume,
            crate::shadow_pass::SceneTargets {
                scissor: request.viewport,
                // Without slot one the batches take the single fetched pass,
                // which never touches it, or there are none.
                colour: [msaa_view, shadow_slot.map_or(msaa_view, |one| &one.view)],
                resolved: view,
                depth: depth_view,
                viewport: Some([self.target.width, self.target.height]),
                samples: self.target.sample_count,
                bindings: Some(&mut self.shadow_bindings.borrow_mut()),
                whole_target_copy: crate::shadow_pass::probe().legacy_copy,
            },
            shadows,
            4096,
        )?;
        // The workers finish the scene so far while the rest is recorded.
        encoder.pass_boundary()?;
        let (continued_view, continued_source) = if !multisampled {
            (
                view,
                self.blend_sources
                    .resolved
                    .as_ref()
                    .ok_or_else(|| io::Error::other("single-sample blend source absent"))?,
            )
        } else {
            match shadow_slot {
                Some(one) if slot != 0 => (&one.view, &one.source),
                _ => (msaa_view, &self.blend_sources.msaa),
            }
        };
        // Map setup appends a stencil-clear object after the shadow
        // prefix. It writes alpha 128 before later actor geometry, regardless
        // of whether any volume drew.
        let draw_alpha128 =
            |pass: &mut wgpu::RenderPass<'_>| self.shadow_colour.clear_alpha128(pass);
        let post_shadow = if split || persistence_at.is_some() {
            // The casters, after the resolve, into whichever slot the batches
            // ended in. Depth is loaded, so they still occlude. At one sample
            // the last batch already wrote `view`, so that is the slot.
            let after_end = filter_order
                .as_ref()
                .map_or(submissions, |order| order.capture_at);
            let after_start = if split {
                resolve_at.unwrap_or(0).min(after_end)
            } else {
                first_end
            };
            let boundary = persistence_at.unwrap_or(after_end);
            if boundary < after_start || boundary > after_end {
                return Err(io::Error::other(
                    "persistence boundary outside post-shadow, pre-filter scene span",
                ));
            }
            Some((
                after_end,
                boundary,
                light_segments(&mut light_events, after_start..boundary),
            ))
        } else {
            None
        };
        // When the actors' span follows with nothing in between, the clear is
        // its first draw.
        let alpha128_first = split
            && post_shadow.as_ref().is_some_and(|(_, _, segments)| {
                segments
                    .first()
                    .is_some_and(|(segment, before)| before.is_empty() && !segment.is_empty())
            });
        if split && !alpha128_first {
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("native post-shadow alpha clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: continued_view,
                    depth_slice: None,
                    resolve_target: multisampled.then_some(view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                }),
                ..Default::default()
            });
            if let Some([x, y, w, h]) = request.viewport {
                pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0., 1.);
                pass.set_scissor_rect(x, y, w, h);
            }
            self.shadow_colour.clear_alpha128(&mut pass);
        }
        if let Some((after_end, boundary, segments)) = post_shadow {
            for (index, (segment, mut before)) in segments.into_iter().enumerate() {
                let prelude = if index == 0 && alpha128_first {
                    Some(&draw_alpha128 as &dyn Fn(&mut wgpu::RenderPass<'_>))
                } else {
                    prepare_first(&mut before, &segment)
                };
                if !before.is_empty() {
                    self.encode_boundary_events(
                        before,
                        device,
                        queue,
                        request,
                        &mut encoder,
                        &mut gpu_sample,
                        continued_source,
                        continued_view,
                        multisampled.then_some(view),
                        flare_viewport,
                        &mut filtered,
                    )?;
                }
                if !segment.is_empty() {
                    self.scene.encode_colour_range(
                        &mut encoder,
                        &self.blend_snapshot,
                        continued_source,
                        &crate::scene_pass::SceneColourTarget {
                            colour: continued_view,
                            resolve: multisampled.then_some(view),
                            depth: depth_view,
                            clear_colour: None,
                            clear_depth: false,
                            viewport: request.viewport,
                            scissor: request.viewport,
                            prelude,
                        },
                        segment,
                        ordered_blends,
                    )?;
                }
            }
            if let Some((state, _, tex1)) = persistence {
                persistence_pass
                    .as_mut()
                    .ok_or_else(|| io::Error::other("native persistence Draw owner is absent"))?
                    .encode_target_with_advance(
                        device,
                        &mut encoder,
                        view,
                        continued_view,
                        multisampled.then_some(view),
                        request
                            .viewport
                            .unwrap_or([0, 0, self.target.width, self.target.height]),
                        state,
                        tex1,
                        self.persistence_advance.get(),
                    )
                    .map_err(io::Error::other)?;
            }
            if boundary < after_end {
                for (segment, mut before) in light_segments(&mut light_events, boundary..after_end)
                {
                    let prelude = prepare_first(&mut before, &segment);
                    if !before.is_empty() {
                        self.encode_boundary_events(
                            before,
                            device,
                            queue,
                            request,
                            &mut encoder,
                            &mut gpu_sample,
                            continued_source,
                            continued_view,
                            multisampled.then_some(view),
                            flare_viewport,
                            &mut filtered,
                        )?;
                    }
                    if !segment.is_empty() {
                        self.scene.encode_colour_range(
                            &mut encoder,
                            &self.blend_snapshot,
                            continued_source,
                            &crate::scene_pass::SceneColourTarget {
                                colour: continued_view,
                                resolve: multisampled.then_some(view),
                                depth: depth_view,
                                clear_colour: None,
                                clear_depth: false,
                                viewport: request.viewport,
                                scissor: request.viewport,
                                prelude,
                            },
                            segment,
                            ordered_blends,
                        )?;
                    }
                }
            }
        }
        if let Some(order) = &filter_order {
            // The filter texture captures after the light flare.
            let before = light_flush(&mut light_events, order.capture_at);
            {
                self.encode_boundary_events(
                    before,
                    device,
                    queue,
                    request,
                    &mut encoder,
                    &mut gpu_sample,
                    continued_source,
                    continued_view,
                    multisampled.then_some(view),
                    flare_viewport,
                    &mut filtered,
                )?;
            }
            if wave_frame {
                wave_filter
                    .as_ref()
                    .ok_or_else(|| io::Error::other("wave-filter pass absent"))?
                    .capture(&mut encoder);
            }
            if let Some(capture) = filter_texture_frame {
                capture.capture(queue, &mut encoder, self.scene.filter_capture_mode()?)?;
            }
            if let Some(frame) = drawing_frame {
                encoder.copy_texture_to_texture(
                    self.texture.as_image_copy(),
                    frame.texture.as_image_copy(),
                    wgpu::Extent3d {
                        width: self.target.width,
                        height: self.target.height,
                        depth_or_array_layers: 1,
                    },
                );
            }
            for (command_index, command) in order.after.iter().enumerate() {
                let resolve =
                    (multisampled && command_index + 1 == order.after.len()).then_some(view);
                match command {
                    crate::wave_filter_pass::Command::Scene(range) => {
                        self.scene.encode_colour_range(
                            &mut encoder,
                            &self.blend_snapshot,
                            continued_source,
                            &crate::scene_pass::SceneColourTarget {
                                colour: continued_view,
                                resolve,
                                depth: depth_view,
                                clear_colour: None,
                                clear_depth: false,
                                viewport: request.viewport,
                                scissor: request.viewport,
                                prelude: None,
                            },
                            range.clone(),
                            ordered_blends,
                        )?;
                    }
                    crate::wave_filter_pass::Command::Filter(index) => {
                        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("bucket8 filter"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: continued_view,
                                depth_slice: None,
                                resolve_target: resolve,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: Some(
                                wgpu::RenderPassDepthStencilAttachment {
                                    view: depth_view,
                                    depth_ops: Some(wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    }),
                                    stencil_ops: None,
                                },
                            ),
                            ..Default::default()
                        });
                        restrict(&mut pass);
                        wave_filter
                            .as_ref()
                            .ok_or_else(|| io::Error::other("wave-filter pass absent"))?
                            .encode(&mut pass, *index)?;
                    }
                    crate::wave_filter_pass::Command::Myopia(index) => {
                        let mosaic = myopia_pass
                            .as_ref()
                            .ok_or_else(|| io::Error::other("Myopia GPU owner is absent"))?;
                        if mosaic.needs_snapshot(*index) {
                            self.blend_snapshot.capture(
                                &mut encoder,
                                continued_source,
                                request.viewport,
                            )?;
                        }
                        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("bucket8 Myopia GS filter"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: continued_view,
                                depth_slice: None,
                                resolve_target: resolve,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: Some(
                                wgpu::RenderPassDepthStencilAttachment {
                                    view: depth_view,
                                    depth_ops: Some(wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    }),
                                    stencil_ops: None,
                                },
                            ),
                            ..Default::default()
                        });
                        restrict(&mut pass);
                        mosaic.encode(&mut pass, self.blend_snapshot.feedback_bind(), *index)?;
                    }
                }
            }
        }

        // The workers take the scene so far; the light, flare and portrait
        // passes after it finish on this thread.
        encoder.pass_boundary()?;
        let before = light_flush(&mut light_events, usize::MAX);
        {
            self.encode_boundary_events(
                before,
                device,
                queue,
                request,
                &mut encoder,
                &mut gpu_sample,
                continued_source,
                continued_view,
                multisampled.then_some(view),
                flare_viewport,
                &mut filtered,
            )?;
        }
        // The flare coverage investigators' stores read the finished world's Z,
        // before a portrait clears depth for its own draw.
        if let Some(pass) = self.lens_flare_pass.borrow_mut().as_mut() {
            pass.encode_coverage(device, &mut encoder, &self.views.depth_sample);
        }
        let filter_before_bustup = !filtered
            && bustups.iter().any(Option::is_some)
            && request
                .focus
                .as_ref()
                .is_some_and(lycoris_engine::depth_of_field::FocusDepthState::active);
        if filter_before_bustup {
            let continuation = multisampled.then_some(continued_view);
            self.gpu_timing.borrow_mut().end(&mut encoder, gpu_sample);
            let world = encoder.finish(&self.scene_finish)?;
            if crate::dof_pass::coalesce_submit_by_environment() {
                // Finish and submit world + DoF before portrait preparation:
                // later portrait writes must not replace scene resources that
                // either recorded command buffer observes.
                self.run_depth_of_field(
                    device,
                    queue,
                    request,
                    continuation,
                    Some(crate::scene_pass::encoder::single(world)?),
                )?;
            } else {
                queue.submit(world);
                self.run_depth_of_field(device, queue, request, continuation, None)?;
            }
            encoder = crate::scene_pass::encoder::OrderedSceneEncoder::new(
                device,
                "scene_portrait",
                &self.scene_finish,
            );
            gpu_sample = self.gpu_timing.borrow_mut().begin(
                device,
                queue,
                &mut encoder,
                "scene_portrait",
                None,
                [
                    self.target.width,
                    self.target.height,
                    self.target.sample_count,
                ],
            );
        }

        // A portrait's 576x416 window is the composed frame: 16:9 mode draws
        // it over the whole picture. Under Fit to window its camera is
        // widened to the canvas (`prepare_bustups`), so it draws over the
        // whole picture too and the frame lands at the same relative size;
        // a script scissor still maps onto that frame.
        let portrait_viewport = request.viewport;
        let portrait_frame = if canvas.is_none() {
            request.viewport
        } else {
            Some(crate::presentation::composed_viewport(
                request
                    .viewport
                    .unwrap_or([0, 0, self.target.width, self.target.height]),
                canvas,
            ))
        };
        let mut held_portraits = Vec::new();
        let portrait_count = bustups.iter().flatten().count();
        let defer_resolve = portrait_count > 1
            && bustups
                .iter()
                .flatten()
                .next_back()
                .is_some_and(|draw| self.scene.portrait_has_direct_draw(draw.slot));
        for (portrait_index, draw) in bustups.into_iter().flatten().enumerate() {
            let mut scissor = portrait_viewport;
            if let Some(rect) = draw.scissor
                && let Some([vx, vy, vw, vh]) =
                    portrait_frame.or(Some([0, 0, self.target.width, self.target.height]))
            {
                let scale_x = f32::from(vw as u16) / 576.0;
                let scale_y = f32::from(vh as u16) / 416.0;
                #[expect(
                    clippy::cast_sign_loss,
                    clippy::cast_possible_truncation,
                    reason = "SetScissor's four values are non-negative target pixels"
                )]
                let map = |value: i32, offset: u32, scale: f32, span: u32| -> u32 {
                    (offset + ((value.max(0) as f32) * scale) as u32).min(offset + span)
                };
                let x0 = map(rect[0], vx, scale_x, vw);
                let y0 = map(rect[1], vy, scale_y, vh);
                let x1 = map(rect[2], vx, scale_x, vw);
                let y1 = map(rect[3], vy, scale_y, vh);
                if x1 > x0 && y1 > y0 {
                    scissor = Some([x0, y0, x1 - x0, y1 - y0]);
                }
            }
            if defer_portraits {
                held_portraits.push((draw.slot, scissor));
                continue;
            }
            self.scene.encode_bustup_colour(
                &mut encoder,
                &self.blend_snapshot,
                continued_source,
                &crate::scene_pass::SceneColourTarget {
                    colour: continued_view,
                    resolve: (multisampled
                        && (!defer_resolve || portrait_index + 1 == portrait_count))
                        .then_some(view),
                    depth: depth_view,
                    clear_colour: None,
                    clear_depth: portrait_index == 0,
                    viewport: portrait_viewport,
                    scissor,
                    prelude: None,
                },
                draw.slot,
                ordered_blends,
            )?;
        }
        if !held_portraits.is_empty() {
            *self.deferred_portraits.borrow_mut() = Some(DeferredPortraits {
                draws: held_portraits,
                viewport: portrait_viewport,
                ordered_blends,
            });
        }
        let recorded = started.map(|start| start.elapsed().as_secs_f64() * 1000.0);
        let finish_started = record_started.map(|start| {
            let now = std::time::Instant::now();
            scene_cost.record = now.duration_since(start).as_secs_f64() * 1000.0;
            now
        });
        self.gpu_timing.borrow_mut().end(&mut encoder, gpu_sample);
        let command = encoder.finish(&self.scene_finish)?;
        let submit_started = finish_started.map(|start| {
            let now = std::time::Instant::now();
            scene_cost.finish = now.duration_since(start).as_secs_f64() * 1000.0;
            now
        });
        let coalesce_dof =
            !filter_before_bustup && !filtered && crate::dof_pass::coalesce_submit_by_environment();
        if coalesce_dof {
            self.run_depth_of_field(
                device,
                queue,
                request,
                None,
                Some(crate::scene_pass::encoder::single(command)?),
            )?;
        } else {
            queue.submit(command);
        }
        if let Some(start) = submit_started {
            scene_cost.submit = start.elapsed().as_secs_f64() * 1000.0;
        }
        if let (Some(start), Some(encode)) = (started, recorded) {
            let submitted = start.elapsed().as_secs_f64() * 1000.0;

            let gpu = if timing == ShadowTimingMode::Gpu {
                let waited = std::time::Instant::now();
                device
                    .poll(wgpu::PollType::wait_indefinitely())
                    .map_err(io::Error::other)?;
                waited.elapsed().as_secs_f64() * 1000.0
            } else {
                0.0
            };
            if !shadows.is_empty() {
                let mut log = self.shadow_timing.borrow_mut();
                log.pending.encode = encode;
                log.pending.submit = submitted - encode;
                log.pending.gpu = gpu;
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "a batch count this run never brings near 2^53"
                )]
                {
                    log.pending.batches = shadows.len() as f64;
                    let stats = self.shadow_volume.draw_stats();
                    log.pending.raster_draws = stats.draw_calls as f64;
                    log.pending.empty_scissors = stats.empty_scissors as f64;
                    log.pending.pipeline_sets = stats.pipeline_sets as f64;
                    log.pending.transform_sets = stats.transform_sets as f64;
                    log.pending.vertex_sets = stats.vertex_sets as f64;
                    log.pending.scissor_sets = stats.scissor_sets as f64;
                }
            }
        }
        // With a portrait, the world filter already ran before bucket10.
        // Otherwise this is the end of the world colour pass. The inactive
        // call still releases a cached DoF pass when the camera disables it.
        if !filter_before_bustup && !coalesce_dof && !filtered {
            self.run_depth_of_field(device, queue, request, None, None)?;
        }
        self.keep_finished_picture(device, queue);
        self.scene.finish_alpha_input_probe();
        // Summarization is outside both the scene phases and historical shadow
        // timers. The outer caller still observes this diagnostic overhead.
        if scene_started.is_some() {
            scene_cost.draws = self.scene.draw_stats();
            scene_cost.bundles = self.scene.bundle_stats();
            if std::env::var_os("LYCORIS_SCENE_FRAME_PROBE").is_some() {
                eprintln!(
                    "SCENEFRAME prepare_ms={:.4} record_ms={:.4} finish_ms={:.4} submit_ms={:.4}",
                    scene_cost.prepare, scene_cost.record, scene_cost.finish, scene_cost.submit,
                );
            }
            record_scene_timing(scene_cost);
        }
        Ok(())
    }

    /// Prepare target-bound focus resources before the first picture is shown.
    /// Pipeline compilation must finish before the playback clock advances.
    /// Camera focus controls execution, not the lifetime of these resources.
    pub(crate) fn prepare_depth_of_field(&self, device: &wgpu::Device) -> io::Result<()> {
        let mut slot = self.dof.borrow_mut();
        if !slot.as_ref().is_some_and(|pass| {
            pass.matches(
                crate::scene_pass::COLOUR_FORMAT,
                self.target.width,
                self.target.height,
                self.target.sample_count,
            )
        }) {
            *slot = Some(crate::dof_pass::DofPass::new(
                device,
                crate::scene_pass::COLOUR_FORMAT,
                self.target.width,
                self.target.height,
                self.target.sample_count,
                &self.views.resolved,
                &self.views.depth_sample,
            )?);
        }
        Ok(())
    }

    fn run_depth_of_field(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: &FrameRequest<'_>,
        continuation: Option<&wgpu::TextureView>,
        preceding: Option<wgpu::CommandBuffer>,
    ) -> io::Result<()> {
        let Some(state) = request.focus.as_ref().filter(|state| state.active()) else {
            if let Some(command) = preceding {
                queue.submit([command]);
            }
            return Ok(());
        };
        let rect = request
            .viewport
            .unwrap_or([0, 0, self.target.width, self.target.height]);
        // Fit to window filters the whole canvas, but the optics measure the
        // blur against the composed frame inside it (Hor+ or Vert+), so a blur
        // and the shown bars are what 4:3 or 16:9 mode draws at that frame.
        let canvas = request_canvas(request.camera);
        let composed =
            (!canvas.is_none()).then(|| crate::presentation::composed_viewport(rect, canvas));
        #[expect(
            clippy::cast_precision_loss,
            reason = "a draw target width this run never brings near 2^24"
        )]
        let width = composed.unwrap_or(rect)[2] as f32;
        let Some(mut focus) = crate::dof_pass::FrameFocus::resolve(state, width, &request.clip)
        else {
            if std::env::var("LYCORIS_DOF_TRACE").is_ok() {
                eprintln!("dof: FrameFocus::resolve refused this frame ({state:?})");
            }
            if let Some(command) = preceding {
                queue.submit([command]);
            }
            return Ok(());
        };
        // FrameRequest::camera names the game camera that supplied clip/view.
        // Every GameCamera shares GS Z; inspection matrices remain independent.
        focus.native_gs_depth = request.camera.is_some();
        (focus.covered_rows, focus.bars_framed) = self.black_bar_rows.get();
        focus.composed = composed;
        if let Err(error) = self.prepare_depth_of_field(device) {
            // The world is drawn; only its focus filter is left out.
            if let Some(command) = preceding {
                queue.submit([command]);
            }
            self.skip_effect("depth of field", &error);
            return Ok(());
        }
        let slot = self.dof.borrow();
        match slot.as_ref() {
            Some(pass) => pass.run(
                device,
                queue,
                &self.texture,
                rect,
                &focus,
                continuation,
                preceding,
            ),
            None => {
                if let Some(command) = preceding {
                    queue.submit([command]);
                }
                Ok(())
            }
        }
    }

    /// Retain this frame's volume buffers and say which key each draw took.
    ///
    /// One entry per prepared draw that produced a submission, in draw order.
    /// The buffers themselves live in [`Self::shadow_volumes`] for as long as
    /// this scene is uploaded: a draw whose identity word is unchanged writes
    /// nothing at all, one whose bytes still fit rewrites in place, and only a
    /// volume that grew takes a new buffer.
    fn retain_volumes(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        clip: &lycoris_assets::skin::MatrixRows,
        plan: &crate::shadow_pass::SceneShadowPlan,
    ) -> io::Result<Vec<RetainedShadowPhase>> {
        let pairs: Vec<_> = plan
            .draws
            .iter()
            .map(|d| (d.caster, d.light_index))
            .collect();
        let keys =
            crate::shadow_volume::volume_keys(&pairs, crate::shadow_pass::probe().legacy_keys)?;
        let mut volumes = self.shadow_volumes.borrow_mut();
        volumes.begin(queue, clip)?;
        let mut inputs = Vec::new();
        inputs
            .try_reserve_exact(plan.draws.len())
            .map_err(io::Error::other)?;
        for (draw, key) in plan.draws.iter().zip(&keys) {
            lycoris_assets::shadow::resolve_rgb(draw.rgb, [0; 3], draw.alpha)?;
            // Clipped/empty geometry still has a prime/resolve phase.
            // Keep that phase even when no vertex upload can affect a sample.
            if draw.vertices.is_empty()
                || (!crate::shadow_pass::probe().legacy_empty
                    && crate::shadow_volume::draws_nothing(
                        &draw.vertices,
                        clip,
                        self.target.width,
                        self.target.height,
                    ))
            {
                continue;
            }
            inputs.push(crate::shadow_volume::VolumeInput {
                key: *key,
                identity: draw.identity,
                vertices: &draw.vertices,
                max_vertices: draw.vertices.len().max(1),
            });
        }
        volumes.retain_many(device, queue, &inputs)?;
        let mut retained = Vec::new();
        retained
            .try_reserve_exact(plan.draws.len())
            .map_err(io::Error::other)?;
        for (draw, key) in plan.draws.iter().zip(keys) {
            retained.push(RetainedShadowPhase {
                volume: volumes.get(key).map(|_| key),
                rgb: draw.rgb,
                alpha: draw.alpha,
                setup: draw.setup,
                phase: draw.phase,
            });
        }
        volumes.end();
        Ok(retained)
    }

    /// A shadow phase cannot share a prime with a disjoint neighbour: prime 7
    /// writes viewport alpha, and each child resets all earlier child counters.
    fn batch_volumes(
        &self,
        retained: &[RetainedShadowPhase],
        volumes: &crate::shadow_volume::RetainedVolumes,
    ) -> io::Result<Vec<Vec<usize>>> {
        let mut rows = self.shadow_batch_rows.borrow_mut();
        rows.clear();
        rows.try_reserve(retained.len()).map_err(io::Error::other)?;
        let mut unbounded = 0;
        for (index, phase) in retained.iter().enumerate() {
            let rect = phase
                .volume
                .and_then(|key| volumes.get(key))
                .map(|volume| volume.scissor(self.target.width, self.target.height));
            unbounded += usize::from(rect == Some(None));
            rows.push(ShadowBatchRow {
                rect: rect.flatten().or(Some([0; 4])),
                rgb: phase.rgb,
                alpha: phase.alpha,
                batch: index,
            });
        }
        if ShadowTimingMode::selected() != ShadowTimingMode::Off {
            self.shadow_timing.borrow_mut().pending.unbounded = unbounded as f64;
        }
        Ok((0..retained.len()).map(|index| vec![index]).collect())
    }

    /// What the last encoded frame's volumes were scissored to, in draw order.
    ///
    /// One row per prepared draw that produced a kept volume. Empty until a
    /// frame with shadow batches has been encoded.
    #[must_use]
    pub fn shadow_batch_rows(&self) -> Vec<ShadowBatchRow> {
        self.shadow_batch_rows.borrow().clone()
    }

    /// The counter pass's own draw counters for the last frame encoded: how
    /// many volume draws were issued and how many were skipped for an empty
    /// scissor. A draw call is not a covered sample; this separates "no volume
    /// was drawn" from "a volume was drawn and counted nothing".
    #[must_use]
    pub fn shadow_draw_stats(&self) -> crate::shadow_volume::VolumeDrawStats {
        self.shadow_volume.draw_stats()
    }

    /// Prepare, upload and draw the scene's own kept casters.
    ///
    /// Volume geometry is drawn with this camera's exact clip rows and the
    /// counter/stencil/resolve batches sit between the receivers and the
    /// casters in the split colour pass. Each batch carries one colour and
    /// alpha and one set of mutually disjoint volumes.
    pub fn render_scene_shadows(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: Camera,
        plan: &crate::shadow_pass::SceneShadowPlan,
        setup: lycoris_assets::shadow::CounterSetup,
    ) -> io::Result<usize> {
        let (clip, view_matrix) =
            crate::inspection_camera::matrices(camera, self.scene.center(), self.scene.extent())?;
        let retained = self.retain_volumes(device, queue, &clip, plan)?;
        let volumes = self.shadow_volumes.borrow();
        let groups = self.batch_volumes(&retained, &volumes)?;
        let references = collect_batch_volumes(&groups, &retained, &volumes)?;
        let batches = collect_batches(&groups, &retained, &references, setup)?;
        self.render_frame(
            device,
            queue,
            &FrameRequest {
                clip,
                view: view_matrix,
                viewport: None,
                background: INSPECTION_BACKGROUND,
                shadows: &batches,
                projected: &plan.projected,
                camera: None,
                focus: None,
                shadow_clip: None,
            },
        )?;
        let count = batches.len();
        drop(batches);
        drop(references);
        drop(volumes);
        self.shadow_volumes.borrow_mut().stats.batches = count as u64;
        Ok(retained.len())
    }

    /// What the kept volume set did for the last frame drawn.
    #[must_use]
    pub fn shadow_volume_stats(&self) -> crate::shadow_volume::VolumeCacheStats {
        self.shadow_volumes.borrow().stats
    }

    /// [`Self::render_scene_shadows`] with the frame stated by the caller, so a
    /// scene drawn through `lycoris_render::view::GameCamera` gets the same
    /// counter/stencil/resolve pass at the same insertion point.
    ///
    /// `request.shadows` must be empty: the batches are built here, one per
    /// prepared draw, so each keeps its own colour and alpha. Volume geometry
    /// is uploaded with the frame's clip rows after
    /// `scene_pass::letterbox_clip` folds a restricted presentation viewport
    /// into them — the counter pass sets a scissor but no viewport, so without
    /// that a letterboxed frame would stretch every volume across the whole
    /// target while its receivers stayed inside the bars.
    pub fn render_scene_shadows_frame(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        request: &FrameRequest<'_>,
        plan: &crate::shadow_pass::SceneShadowPlan,
        setup: lycoris_assets::shadow::CounterSetup,
    ) -> io::Result<usize> {
        if !request.shadows.is_empty() {
            return Err(io::Error::other(
                "scene shadow batches are built here, not supplied",
            ));
        }
        let clip = crate::scene_pass::letterbox_clip(
            &request.clip,
            request.viewport,
            [self.target.width, self.target.height],
        )?;
        let timing = ShadowTimingMode::selected();
        let started = (timing != ShadowTimingMode::Off).then(std::time::Instant::now);
        let retained = self.retain_volumes(device, queue, &clip, plan)?;
        let retain_ms = started.map(|start| start.elapsed().as_secs_f64() * 1000.0);
        let volumes = self.shadow_volumes.borrow();
        let groups = self.batch_volumes(&retained, &volumes)?;
        let references = collect_batch_volumes(&groups, &retained, &volumes)?;
        let batches = collect_batches(&groups, &retained, &references, setup)?;
        if let (Some(start), Some(retain)) = (started, retain_ms) {
            #[expect(
                clippy::cast_precision_loss,
                reason = "a volume count this run never brings near 2^53"
            )]
            let volumes = retained.len() as f64;
            let mut log = self.shadow_timing.borrow_mut();
            #[expect(
                clippy::cast_precision_loss,
                reason = "bounded per-frame volume/write counts and byte sizes"
            )]
            let (changed, vertex_writes, vertex_initializations, uploaded_bytes) = (
                self.shadow_volumes.borrow().stats.frame_changed as f64,
                self.shadow_volumes.borrow().stats.frame_write_calls as f64,
                self.shadow_volumes.borrow().stats.frame_initializations as f64,
                self.shadow_volumes.borrow().stats.frame_uploaded_bytes as f64,
            );
            log.pending = ShadowFrameCost {
                retain,
                group: start.elapsed().as_secs_f64() * 1000.0 - retain,
                volumes,
                unbounded: log.pending.unbounded,
                changed,
                vertex_writes,
                vertex_initializations,
                uploaded_bytes,
                ..ShadowFrameCost::default()
            };
        }
        self.render_frame(
            device,
            queue,
            &FrameRequest {
                clip: request.clip,
                projected: &plan.projected,
                view: request.view,
                viewport: request.viewport,
                background: request.background,
                shadows: &batches,
                camera: request.camera,
                focus: request.focus,
                shadow_clip: Some(clip),
            },
        )?;
        let count = batches.len();
        drop(batches);
        drop(references);
        drop(volumes);
        self.shadow_volumes.borrow_mut().stats.batches = count as u64;
        self.shadow_timing.borrow_mut().flush(timing);
        Ok(count)
    }

    /// Draw a geometry-free picture while retaining the preceding field's
    /// resources. The next scene render owns its usual depth/MSAA clears.
    pub(crate) fn clear_frame(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        colour: wgpu::Color,
    ) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("clear-only picture"),
        });
        {
            let _pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear-only picture"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.views.resolved,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(colour),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        queue.submit([encoder.finish()]);
    }

    pub fn composite_overlay(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        overlay: &mut crate::overlay_pass::OverlayPass,
        placement: &lycoris_render::overlay::Placement,
        items: &[lycoris_render::overlay::OverlayItem],
        images: &[lycoris_render::overlay::OverlayImage],
    ) -> io::Result<crate::overlay_pass::OverlayFrame> {
        let view = self.texture.create_view(&Default::default());
        let draw = || crate::overlay_pass::OverlayDraw {
            target: &view,
            canvas: [self.target.width, self.target.height],
            placement,
            items,
            images,
        };
        if self.deferred_portraits.borrow().is_none() {
            return overlay.composite(device, queue, draw());
        }
        // The game draws the event obi as a model before the bust-ups,
        // and the message windows after them: the obi band goes under the
        // held-back portraits, the rest of the overlay over them.
        use crate::overlay_pass::OverlayLayer;
        let under = overlay.composite_layer(device, queue, draw(), OverlayLayer::ThroughBand)?;
        self.draw_deferred_portraits(device, queue)?;
        let over = overlay.composite_layer(device, queue, draw(), OverlayLayer::AfterBand)?;
        Ok(crate::overlay_pass::OverlayFrame {
            items: under.items + over.items,
            drawn: under.drawn + over.drawn,
            draw_calls: under.draw_calls + over.draw_calls,
            clipped: under.clipped + over.clipped,
            noted: under.noted + over.noted,
            unpublished: under.unpublished + over.unpublished,
            ..over
        })
    }

    /// Final GUI boundary only; retain GS alpha until all compositing is done.
    pub fn seal_display_alpha(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        // Same-binary measurement control: leave the display alpha raw.
        if std::env::var_os("LYCORIS_DISPLAY_ALPHA").is_some_and(|value| value == "raw") {
            return;
        }
        let mut held = self.display_alpha.borrow_mut();
        let seal = held.get_or_insert_with(|| crate::display_alpha::DisplayAlpha::new(device));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("finished GUI picture"),
        });
        seal.encode(&mut encoder, &self.views.resolved);
        queue.submit([encoder.finish()]);
    }

    /// Upload a prepared world-space volume with the receiver's exact clip rows.
    pub fn upload_shadow(
        &self,
        device: &wgpu::Device,
        camera: Camera,
        geometry: &lycoris_assets::terrain_shadow::SelectedVolumeGeometry,
        max_vertices: usize,
    ) -> io::Result<Option<crate::shadow_volume::VolumeSubmission>> {
        let (clip, _) =
            crate::inspection_camera::matrices(camera, self.scene.center(), self.scene.extent())?;
        self.shadow_volume
            .upload(device, &geometry.vertices, &clip, max_vertices)
    }

    /// Upload immutable light-row packets for this camera and draw in row order.
    /// Per-frame upload prevents reuse of a previous orbit's transform.
    pub fn render_volume_draws(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: Camera,
        draws: &[lycoris_assets::terrain_shadow::PreparedVolumeDraw],
        setup: lycoris_assets::shadow::CounterSetup,
    ) -> io::Result<()> {
        if draws.len() > 4096 {
            return Err(io::Error::other("volume draw budget"));
        }
        let mut uploaded = Vec::new();
        uploaded
            .try_reserve_exact(draws.len())
            .map_err(io::Error::other)?;
        let mut remaining = 4 * 1024 * 1024usize;
        for draw in draws {
            lycoris_assets::shadow::resolve_rgb(draw.rgb, [0; 3], draw.alpha)?;
            remaining = remaining
                .checked_sub(draw.geometry.vertices.len())
                .ok_or_else(|| io::Error::other("volume vertex budget"))?;
            if let Some(volume) =
                self.upload_shadow(device, camera, &draw.geometry, draw.geometry.vertices.len())?
            {
                uploaded.push((volume, draw));
            }
        }
        let mut references = Vec::new();
        references
            .try_reserve_exact(uploaded.len())
            .map_err(io::Error::other)?;
        references.extend(uploaded.iter().map(|(volume, _)| volume));
        let mut batches = Vec::new();
        batches
            .try_reserve_exact(uploaded.len())
            .map_err(io::Error::other)?;
        batches.extend(uploaded.iter().enumerate().map(|(i, (_, draw))| {
            crate::shadow_pass::SceneBatch {
                phase: crate::shadow_pass::ShadowPhase::COLOUR,
                volumes: std::slice::from_ref(&references[i]),
                rgb: draw.rgb,
                alpha: draw.alpha,
                setup,
            }
        }));
        self.render_with_shadows(device, queue, camera, &batches)
    }

    /// Submissions kept but excluded from ordinary RGB/depth drawing while
    /// the shadow volume pass is unimplemented. A capture must declare them as a
    /// reduction rather than present the picture as complete.
    pub fn excluded_shadow_draws(&self) -> usize {
        self.scene.stats.shadow_items
    }

    pub fn check_shadow(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let camera = Camera {
            yaw: 0.,
            pitch: 0.,
            zoom: 1.,
        };
        self.render(device, queue, camera)?;
        let original = self.read_pixels(device, queue)?;
        let [x, y, z] = self.scene.center();
        let e = self.scene.extent();
        // The synthetic probe spans the whole fitted view depth, so any surface
        // the camera can see is between the two caps. A narrower probe only
        // shadows whatever happens to sit at that depth, and with a background
        // receiver the near-plane stage leaves the front-most fragment right at
        // the front of the box, where a 0.49-extent cap never reaches it.
        let near = 0.999 * e;
        let plane = [0., 0., 1., -(z + near)];
        let flatten = lycoris_assets::shadow::flatten_matrix(
            lycoris_assets::shadow::Light::Directional([0., 0., 1.]),
            plane,
        )?;
        let vertices = lycoris_assets::shadow::volume_vertices(
            &[
                [x - 4. * e, y - 4. * e, z - near],
                [x + 4. * e, y - 4. * e, z - near],
                [x, y + 4. * e, z - near],
            ],
            &[[0, 1, 2]],
            &flatten,
            1,
        )?;
        let geometry = lycoris_assets::terrain_shadow::SelectedVolumeGeometry {
            vertices,
            projection: lycoris_assets::terrain_shadow::SelectedProjection {
                manager_light_index: 0,
                prepared: lycoris_assets::shadow::PreparedProjection {
                    plane,
                    colour_rate: lycoris_assets::shadow::ColourRateUpdate::Set(1.),
                    projection: Some(flatten),
                },
            },
        };
        let submission = self
            .upload_shadow(device, camera, &geometry, 24)?
            .ok_or("missing synthetic shadow")?;
        self.render_with_shadows(
            device,
            queue,
            camera,
            &[crate::shadow_pass::SceneBatch {
                phase: crate::shadow_pass::ShadowPhase::COLOUR,
                volumes: &[&submission],
                rgb: [19, 51, 43],
                alpha: 128,
                setup: lycoris_assets::shadow::CounterSetup {
                    destination_alpha_test: false,
                    prime_seven: true,
                },
            }],
        )?;
        let shaded = self.read_pixels(device, queue)?;
        let changed = original
            .as_chunks::<4>()
            .0
            .iter()
            .zip(shaded.as_chunks::<4>().0)
            .filter(|(a, b)| a != b)
            .count();
        // A z-pass volume counts only fragments that pass the depth test, so a
        // scene whose every record masks depth (`ZBUF_1.ZMSK = 1`) has no
        // receiver and cancels its own entries and exits. `paint.rs`'s
        // `shadow_resolve_index` records that as a legitimate empty result, not
        // a bug; it becomes a failure only when a receiver actually exists.
        let receivers = self.scene.stats.depth_writing;
        if changed == 0 && receivers != 0 {
            return Err("synthetic scene shadow changed no pixels".into());
        }
        if changed == 0 {
            println!(
                "Synthetic scene shadow changed no pixels: every submission masks depth writes (ZMSK = 1), so this scene has no receiver — the empty result the engine also produces"
            );
        }
        if self
            .render_with_shadows(
                device,
                queue,
                Camera { yaw: 10., ..camera },
                &[crate::shadow_pass::SceneBatch {
                    phase: crate::shadow_pass::ShadowPhase::COLOUR,
                    volumes: &[&submission],
                    rgb: [19, 51, 43],
                    alpha: 128,
                    setup: lycoris_assets::shadow::CounterSetup {
                        destination_alpha_test: false,
                        prime_seven: true,
                    },
                }],
            )
            .is_ok()
        {
            return Err("stale camera volume accepted".into());
        }
        if self.read_pixels(device, queue)? != shaded {
            return Err("rejected camera volume changed frame".into());
        }
        for instance in &self.scene.shadows {
            let positions = &instance.vertices;
            if positions.is_empty() {
                continue;
            }
            let mut triangles = Vec::new();
            let count = positions.len() / 3;
            triangles.try_reserve_exact(count)?;
            for i in 0..count {
                let base = u32::try_from(i.checked_mul(3).ok_or("shadow index overflow")?)?;
                triangles.push([base, base + 1, base + 2]);
            }
            let real_geometry = lycoris_assets::terrain_shadow::SelectedVolumeGeometry {
                vertices: lycoris_assets::shadow::volume_vertices(
                    positions, &triangles, &flatten, count,
                )?,
                projection: lycoris_assets::terrain_shadow::SelectedProjection {
                    manager_light_index: 0,
                    prepared: lycoris_assets::shadow::PreparedProjection {
                        plane,
                        colour_rate: lycoris_assets::shadow::ColourRateUpdate::Set(1.),
                        projection: Some(flatten),
                    },
                },
            };
            let volume_count = real_geometry.vertices.len();
            self.render_volume_draws(
                device,
                queue,
                camera,
                &[lycoris_assets::terrain_shadow::PreparedVolumeDraw {
                    geometry: real_geometry,
                    rgb: [19, 51, 43],
                    alpha: 128,
                }],
                lycoris_assets::shadow::CounterSetup {
                    destination_alpha_test: false,
                    prime_seven: true,
                },
            )?;
            let pixels = self.read_pixels(device, queue)?;
            let authored_changed = original
                .as_chunks::<4>()
                .0
                .iter()
                .zip(pixels.as_chunks::<4>().0)
                .filter(|(a, b)| a != b)
                .count();
            println!(
                "Authored shadow {:?}, FPS {}, flags {:#x}, caster {:?}: {count} source triangles, {} volume vertices, {authored_changed} changed pixels; explicit test plane/light, class unresolved",
                instance.attachment,
                instance.mesh_segment,
                instance.flags,
                instance.parameters.map(|p| p.caster_node),
                volume_count
            );
        }
        self.render(device, queue, camera)?;
        let reset = self.read_pixels(device, queue)?;
        if reset != original {
            return Err(format!(
                "scene shadow reset mismatch: {}",
                pixel_diff_summary(&original, &reset, self.target.width)
            )
            .into());
        }
        self.render(device, queue, Camera::default())?;
        println!(
            "Synthetic volume on real receiver: {changed} changed pixels; reset exact; scene lighting not inferred"
        );
        Ok(())
    }
}

/// One actual shadow tag phase, including a clipped phase with no vertices.
struct RetainedShadowPhase {
    volume: Option<crate::shadow_volume::VolumeKey>,
    rgb: [u8; 3],
    alpha: u8,
    setup: lycoris_assets::shadow::CounterSetup,
    phase: crate::shadow_pass::ShadowPhase,
}

fn collect_batch_volumes<'a>(
    groups: &[Vec<usize>],
    retained: &[RetainedShadowPhase],
    volumes: &'a crate::shadow_volume::RetainedVolumes,
) -> io::Result<Vec<Vec<&'a crate::shadow_volume::VolumeSubmission>>> {
    let mut references = Vec::new();
    for group in groups {
        let mut members = Vec::new();
        for index in group {
            let phase = retained
                .get(*index)
                .ok_or_else(|| io::Error::other("shadow phase index outside plan"))?;
            if let Some(key) = phase.volume {
                members.push(
                    volumes
                        .get(key)
                        .ok_or_else(|| io::Error::other("shadow volume missing"))?,
                );
            }
        }
        references.push(members);
    }
    Ok(references)
}

fn collect_batches<'a>(
    groups: &[Vec<usize>],
    retained: &[RetainedShadowPhase],
    references: &'a [Vec<&'a crate::shadow_volume::VolumeSubmission>],
    setup: lycoris_assets::shadow::CounterSetup,
) -> io::Result<Vec<crate::shadow_pass::SceneBatch<'a>>> {
    let mut batches = Vec::new();
    for (group, members) in groups.iter().zip(references) {
        if group.len() != 1 {
            return Err(io::Error::other(
                "native shadow phases cannot share a counter prime",
            ));
        }
        let first = retained
            .get(group[0])
            .ok_or_else(|| io::Error::other("shadow phase has no state"))?;
        batches.push(crate::shadow_pass::SceneBatch {
            volumes: members.as_slice(),
            rgb: first.rgb,
            alpha: first.alpha,
            setup: lycoris_assets::shadow::CounterSetup {
                destination_alpha_test: setup.destination_alpha_test,
                prime_seven: first.setup.prime_seven,
            },
            phase: first.phase,
        });
    }
    Ok(batches)
}
