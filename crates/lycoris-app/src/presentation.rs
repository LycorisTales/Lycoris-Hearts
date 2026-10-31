//! Main-thread upload and submission, with tick-tagged presentation counters.
//!
//! Plan section 3 puts window events, GUI and **GPU submission** on the main
//! thread and nothing else. This module is that thread's whole share of
//! playback: it collects the newest prepared [`FramePacket`], uploads what
//! changed, submits through the existing scene pass, and records what it
//! presented.
//!
//! # Counters
//!
//! `validation-tools-audit.md` finding 2: the legacy tools "discard any swap
//! whose presentation stamp is unchanged", so duplicates were never counted and
//! redraw-only swaps were folded into the same figures as tick-tagged ones.
//! Here **every** swap is recorded exactly once —
//! [`crate::metrics::PictureCounters::swapped`] for a swap that presented a new
//! tick and [`crate::metrics::PictureCounters::redraw`] for one that did not —
//! so duplicate, skipped, regressed and redraw-only are four independent
//! numbers from one measurement.
//!
//! # Retirement
//!
//! A layout generation replaces prepared scene content transactionally, retiring
//! removed materials and caster volumes while keeping the target and pipelines.
//! A session epoch change frees the native texture and drops [`GeometryView`]
//! at one named point. Native Reset(1) retires the scene while preserving the
//! running display-buffer and persistence histories for the title continuation.
//! `runtime-tests-audit.md` legacy compromise 5 records a
//! generation that retired only after `gc.collect()`; these are explicit
//! ownership points, with no per-event GPU asset history.
use crate::{
    geometry_view::{Camera, CaptureTarget, GeometryView},
    metrics::{PictureCounters, Stage, StageTimings},
    playback::{AheadPacket, AheadReadiness, FramePacket, PacketSlot},
    scene_pass::{SceneOptions, ScenePackage},
};
use egui_wgpu::{RenderState, wgpu};
use lycoris_render::view::{DisplayMode, GameCamera};
use std::time::Instant;

/// Full-resolution progressive AA history, distinct from native S/H media.
/// The cut may occur during a movie, after the last accepted scene picture.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HostAaDrawMediaState {
    pub cut_tick: u64,
    pub prepared: crate::native_visual::PreparedStamp,
    pub pixels: crate::host_aa_pass::HostAaMediaState,
}
impl HostAaDrawMediaState {
    pub fn validate(&self, target: u64) -> Result<(), String> {
        if self.cut_tick != target
            || self.prepared.tick > target
            || self.prepared.identity == [0; 32]
        {
            return Err("host AA media does not name the saved prepared picture".into());
        }
        self.pixels.validate()
    }
}

/// Choose the native CPU packet that MainLoop selected BEFORE its rebuild.
/// Only the initial pre-Run picture uses the constructor's initial packet.
fn host_aa_plan(
    packet: &FramePacket,
) -> Result<lycoris_engine::world::global_visual::CopyPlan, String> {
    let owner = &packet.global_visual;
    if !owner.source_qualified_host_aa() {
        return Err("host AA picture has no source-qualified compiler".into());
    }
    let plan = match owner.main_loop {
        Some(phase) if phase.serial == owner.main_loop_serial => phase.swap_plan,
        None if owner.main_loop_serial == 0 && packet.tick.0 == 0 => owner
            .plans
            .get(usize::from(owner.active_bank))
            .copied()
            .flatten(),
        _ => return Err("host AA picture has no matching CPU MainLoop boundary".into()),
    }
    .ok_or("host AA MainLoop selected no compiled packet")?;
    plan.validate().map_err(|error| error.to_string())?;
    Ok(plan)
}

fn picture_target(
    owner: &lycoris_engine::world::global_visual::GlobalVisualState,
) -> CaptureTarget {
    if owner.source_qualified_video() {
        CaptureTarget::console_draw_target()
    } else {
        CaptureTarget::picture()
    }
}

fn host_aa_advance(
    previous: Option<crate::native_visual::PreparedStamp>,
    picture: crate::native_visual::PreparedStamp,
) -> Result<bool, String> {
    if picture.identity == [0; 32] {
        return Err("host AA picture has no prepared identity".into());
    }
    if let Some(previous) = previous
        && (previous.tick > picture.tick || (previous.tick == picture.tick && previous != picture))
    {
        return Err("host AA picture regressed or changed a duplicate prepared identity".into());
    }
    Ok(previous != Some(picture))
}

/// What the viewing area is showing, as one explicit state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresentationState {
    /// No session, or a session that has produced no picture yet.
    Idle,
    /// A picture arrived but at least one placement is still loading, or the
    /// scene could not be uploaded yet. Plan section 3 requires this to be a
    /// visible state, and plan section 6 makes any in-play occurrence a gate
    /// failure — so it is counted, not smoothed over.
    Buffering {
        reason: String,
    },
    Presenting {
        tick: u64,
        placements: usize,
    },
    /// The upload or submission failed. A failed picture leaves **no** stale
    /// image claiming to be the current tick.
    Failed {
        message: String,
    },
}

/// The one GPU image a native dissolve keeps after its outgoing scene is
/// gone. This is a bounded lycostate leaf: 640x224 RGBA8 plus the engine frame
/// identity whose capture produced it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct DissolveMediaState {
    pub schema: u32,
    pub frozen_frame: u64,
    pub capture_ready: Option<u64>,
    pub rgba: Vec<u8>,
}

impl DissolveMediaState {
    const SCHEMA: u32 = 1;
    const BYTE_LEN: usize = 640 * 224 * 4;

    fn validate(&self) -> Result<(), String> {
        if self.schema != Self::SCHEMA {
            return Err(format!(
                "unsupported dissolve media schema {}; expected {}",
                self.schema,
                Self::SCHEMA
            ));
        }
        if self.rgba.len() != Self::BYTE_LEN {
            return Err(format!(
                "dissolve media has {} bytes; expected {}",
                self.rgba.len(),
                Self::BYTE_LEN
            ));
        }
        Ok(())
    }
}

/// Bounded captured-image and previous-output ownership for a native battle
/// entry. A restore reinstalls both images and the last completed sequence.
/// All four image channels retain native GS bytes, including alpha 128=one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct BattleInMediaState {
    pub schema: u32,
    pub frozen_frame: u64,
    pub last_sequence: Option<u64>,
    pub last_frame_words: Vec<u32>,
    pub capture_ready: Option<u64>,
    pub capture_rgba: Vec<u8>,
    pub feedback_rgba: Vec<u8>,
}
impl BattleInMediaState {
    const SCHEMA: u32 = 1;
    fn validate(&self) -> Result<(), String> {
        if self.schema != Self::SCHEMA {
            return Err(format!(
                "unsupported battle-entry media schema {}",
                self.schema
            ));
        }
        if self.capture_rgba.len() != crate::battle_in_pass::IMAGE_BYTES
            || self.feedback_rgba.len() != crate::battle_in_pass::IMAGE_BYTES
        {
            return Err("battle-entry media requires two complete 640x224 RGBA images".into());
        }
        let expected = if self.last_sequence.is_some() {
            crate::battle_in_pass::FRAME_WORDS
        } else {
            0
        };
        if self.last_frame_words.len() != expected {
            return Err(format!(
                "battle-entry media has {} frame words; expected {expected}",
                self.last_frame_words.len()
            ));
        }
        if self.capture_ready.is_some_and(|id| id != self.frozen_frame) {
            return Err("battle-entry readiness belongs to another capture".into());
        }
        Ok(())
    }
}

impl PresentationState {
    pub fn label(&self) -> String {
        match self {
            Self::Idle => "no picture".to_owned(),
            Self::Buffering { reason } => format!("buffering: {reason}"),
            Self::Presenting { tick, placements } => {
                format!("tick {tick} · {placements} placements")
            }
            Self::Failed { message } => format!("failed: {message}"),
        }
    }
}

/// When the uploaded scene is replaced.
///
/// A layout generation is **topology**: the ordered `(model index, disk, tree
/// segment)` of the placements that resolved. Everything a per-tick actor does
/// — moving, turning, being posed by the animation stage — happens *inside* one
/// generation, so plan section 3's "reuse compatible layouts" rule and per-tick
/// placement upload are two different questions and this enum keeps them apart.
///
/// `PerTick` is the **default**, because a picture must be a pure function of
/// its tick: under `PerLayout` a picture whose actors only moved or were
/// re-posed is drawn with the geometry of whichever tick last changed the
/// layout, so the same tick can be drawn differently in two runs.
///
/// [`crate::scene_pass::ScenePass::rewrite_content`] updates changed placements'
/// posed vertex data is written back into the buffers they already occupy, a
/// placement whose published pose page and composed root are unchanged writes
/// nothing, and only a topology change still rebuilds.
///
/// `PerLayout` stays selectable so the two can be compared, and it names its
/// own reduction: it draws each actor at the composed placement and published
/// pose of the tick its generation was built at rather than at every tick's,
/// and counts the pictures that leaves behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PoseUploadPolicy {
    /// Upload when the layout generation changes. Inside a generation the
    /// picture keeps the geometry it last uploaded, and the presenter reports
    /// how many pictures that left behind.
    PerLayout,
    /// Bring the uploaded content to the tick's own published state: rewrite
    /// the placements whose composed root or published pose moved, and leave
    /// the rest of the scene alone.
    #[default]
    PerTick,
}

impl PoseUploadPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::PerLayout => "per-layout",
            Self::PerTick => "per-tick",
        }
    }
}

/// Which camera the picture is drawn from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraMode {
    /// The camera the script published.
    Script,
    /// The viewer's own orbit, for inspection.
    Free,
}

/// The main thread's presentation stage.
/// What one collected packet did on the GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Submission {
    /// The colour pass ran for this packet.
    Drawn,
    /// Nothing drawable yet; the state says why. Counted as a swap, as
    /// before, because the presenter did show the picture it had.
    Buffering,
    /// The packet's layout failed to upload earlier; nothing was rendered
    /// and the packet is not a swap.
    Refused,
}

#[derive(Clone, Copy)]
struct PendingPicture {
    tick: u64,
    preparation_ms: f64,
    submission_ms: Option<f64>,
}

pub struct Presenter {
    pub counters: PictureCounters,
    pub timings: StageTimings,
    /// The viewer's inspection orbit, used by [`CameraMode::Free`].
    pub free_camera: Camera,
    pub camera_mode: CameraMode,
    pub display: DisplayMode,
    /// Filtering used by ordinary 3-D map, actor and particle materials.
    pub texture_filter: crate::materials::TextureFilter,
    /// Explicit sampling policy for this presenter; settings previews must not
    /// rely on a process-global default or a subsequently constructed viewer.
    pub texture_filtering: crate::materials::TextureFiltering,
    /// When the uploaded scene is replaced. See [`PoseUploadPolicy`].
    pub pose_upload: PoseUploadPolicy,
    /// Whether the map's scene shadow pass is prepared and submitted.
    ///
    /// On by default: a map whose `RLF2` groups bound to its scene is a shadow
    /// receiver, and an event's characters are the casters the Maps workspace
    /// never had — `map-view.md`'s "nothing casts in a map". Off measures the
    /// same picture without it, so the pass's cost against the 2.0 ms
    /// upload/submit budget is attributed rather than assumed.
    pub map_shadows_enabled: bool,

    pub depth_of_field_enabled: bool,
    /// Draw the event letterbox bands (the Black Bars setting).
    pub black_bars: bool,

    pub overlay_enabled: bool,
    /// One tick whose presented picture is written to this path as a PNG, for
    /// the visual reference a report cites. The export happens **after** the
    /// colour pass of that tick and reads the same offscreen target the window
    /// shows, so the file is the picture, not a re-render of it.
    pub capture: Option<(u64, std::path::PathBuf)>,
    /// For `--play-capture-after-seek`, the host epoch that was current when
    /// the seek was requested. Packets from that epoch cannot consume the
    /// capture; the seek target is published under a strictly newer one.
    /// `None` keeps ordinary capture behavior unchanged.
    pub capture_after_epoch: Option<u64>,
    /// The font, roster names and 2-D page the message overlay draws with, read
    /// once per source. `None` until a caller supplies them, which is the state
    /// a run whose source could not answer them stays in — and says so.
    script_texture_cache: lycoris_render::script_sprites::TextureCache,
    overlay_assets: Option<std::sync::Arc<crate::live_message::OverlayAssets>>,
    /// The laid page of each Run whose window was open, keyed by tick.
    overlay_channel: Option<std::sync::Arc<crate::live_message::LiveOverlayChannel>>,
    /// The 2-D pass itself, created on the first composited picture and
    /// released with the rest of the GPU state in [`Presenter::retire`].
    overlay_pass: Option<crate::overlay_pass::OverlayPass>,
    /// Pictures whose overlay was composited, and the items they drew.
    overlay_pictures: u64,
    overlay_items: u64,
    /// Pictures presented while a message window was open, and the ones of
    /// those whose laid page the channel could answer. A gap between the two is
    /// the measurable form of "the window was open and nothing was drawn".
    overlay_open_windows: u64,
    overlay_pages_drawn: u64,

    overlay_obi_bands: u64,
    overlay_obi_pictures: u64,
    /// What the last composited overlay did, for the inspector.
    last_overlay: Option<String>,
    /// Presented ticks whose message window was open, merged into contiguous
    /// spans. This is the list a capture is checked against: "the dialogue
    /// window is present in the picture at the ticks the message runtime
    /// reports open windows" is only falsifiable if the ticks are stated.
    overlay_window_spans: Vec<(u64, u64)>,
    /// Of those, the ticks whose laid page was also published — the spans a
    /// glyph could actually be drawn in.
    overlay_page_spans: Vec<(u64, u64)>,
    /// Codes [`Presenter::note_once`] has already stated.
    noted_codes: Vec<String>,
    dissolve_pass: Option<crate::dissolve_pass::DissolvePass>,
    dissolve_capture_ready: Option<u64>,

    staged_dissolve_media: Option<DissolveMediaState>,
    battle_in_pass: Option<crate::battle_in_pass::BattleInPass>,
    battle_capture_ready: Option<u64>,
    staged_battle_in_media: Option<BattleInMediaState>,
    staged_native_media: Option<crate::native_visual::NativeMediaState>,
    staged_persistence_media: Option<crate::native_visual::PersistenceMediaState>,
    /// A host sampler change rebuilds geometry but preserves native CPP history.
    staged_persistence_pass: Option<crate::persistence_pass::PersistencePass>,
    persistence_draw: Option<crate::native_visual::PreparedStamp>,
    staged_persistence_draw: Option<crate::native_visual::PersistenceDrawMediaState>,
    /// Host AA advances only at accepted ordinary picture boundaries. A
    /// speculative lookahead submit never changes these retained pixels.
    host_aa: Option<crate::host_aa_pass::HostAaPass>,
    host_aa_draw: Option<crate::native_visual::PreparedStamp>,
    staged_host_aa: Option<HostAaDrawMediaState>,
    native_video: Option<crate::native_visual::NativeVideo>,
    native_gpu: Option<crate::antialias_pass::AntialiasPass>,
    native_prepared: Option<crate::playback::RetainedPicture>,
    /// A due predecessor waiting for its asynchronous overlay inputs. Its
    /// original set remains owned here; successors cannot overtake it.
    native_waiting: Option<crate::playback::RetainedPicture>,
    native_receipt:
        Option<std::sync::mpsc::Receiver<lycoris_render::antialias_copy::CompletedSource>>,
    native_pending_copies: Vec<lycoris_engine::world::global_visual::CopyOperation>,
    sampler_reset_pending: bool,
    /// CGame::Reset(1) retires scene/process owners, while CDB and CPP live
    /// across the freshly created title task and its next MainLoop boundary.
    native_reset_pending: bool,
    view: Option<GeometryView>,
    texture: Option<egui::TextureId>,
    snapshots: Option<[DisplaySnapshot; 2]>,
    display_snapshot: usize,
    staged: Option<StagedPicture>,
    ahead_trace_rows: u64,
    /// Offscreen submission is counted only after this texture reaches the
    /// acquired window frame. A hidden tab can replace it without a swap.
    pending_picture: Option<PendingPicture>,
    uploaded_tick: Option<u64>,
    /// Camera admission of the committed display image, not a staged packet.
    uploaded_native_camera: bool,
    /// Failed selected picture, distinct from an earlier scene failure.
    failed_picture: Option<(u64, String)>,
    /// The map's prepared scene shadow pass for the uploaded scene, when a map
    /// is drawn. Held rather than rebuilt per frame: only a new upload or a
    /// camera-dependent plane re-prepares it.
    shadows: Option<crate::map_view::MapShadows>,
    /// The retained-volume statistics of the last shadowed picture.
    shadow_volume_stats: Option<crate::shadow_volume::VolumeCacheStats>,
    /// Inspector counts of the last canonically promoted shadow plan. The
    /// retained `shadows` plan may already belong to one staged successor.
    reported_map_shadows: Option<(usize, usize, (usize, usize))>,
    /// The last map a picture was drawn on, for the report.
    map: Option<String>,
    /// Pictures presented with a map under the actors, and without one.
    map_pictures: u64,
    mapless_pictures: u64,
    layout: Option<u64>,
    /// [`crate::playback::FramePacket::content`] of the picture whose geometry
    /// is currently on the GPU.
    content: Option<u64>,
    /// Pictures whose content differed from what was uploaded and were drawn
    /// with the uploaded geometry anyway, because the policy is `PerLayout`.
    stale_content: u64,
    /// Uploads the content revision forced, as opposed to a layout change.
    content_uploads: u64,
    /// What the content rewrites did, summed over the run: placements offered,
    /// placements that wrote nothing, placements rewritten, vertex bytes
    /// written, buffers grown and scenes re-laid out because a placement's byte
    /// length moved.
    rewrite: RewriteTotals,
    /// The last picture's rewrite, for the report's per-picture line.
    last_rewrite: Option<crate::scene_pass::ContentRewrite>,
    /// The published pose pages of the content currently uploaded.
    ///
    /// They are **pinned, not read**: `ScenePass` compares page *addresses*, so
    /// a page that is still uploaded must still be allocated or a later page
    /// could be handed the same address and be mistaken for it. Holding one
    /// `Arc` per uploaded placement is what makes that impossible.
    uploaded_pages: Vec<std::sync::Arc<lycoris_engine::session::PosePage>>,
    uploaded_packages: Vec<std::sync::Arc<Vec<u8>>>,
    uploaded_map: Option<std::sync::Arc<crate::picture_worker::PreparedMapScene>>,

    uploaded_map_hidden: Vec<(usize, u32)>,
    /// The last picture's actor accounting, for the report.
    last_actors: (usize, usize),
    /// Pictures observed, and how many kept their predecessor's layout.
    pictures: u64,
    layout_reuses: u64,
    /// A layout whose upload failed. Retrying it every frame would turn one
    /// failure into a stall, so it is remembered and reported once.
    refused_layout: Option<u64>,
    /// Rebuilds that failed, each remembered under `refused_layout`.
    refused_rebuilds: u64,
    /// Packets that were collected under a refused layout and therefore
    /// rendered nothing. They are not swaps.
    unrendered: u64,
    epoch: u64,
    /// New runtime selected without a GPU handle. Hide its predecessor now;
    /// the next presentation pass frees the native texture before collecting.
    runtime_reset_pending: bool,
    state: PresentationState,
    label: String,
    last_swap: Option<Instant>,
    uploads: u64,
    retired_layouts: u64,
    stale_packets: u64,
    /// What the last presented packet said about its camera and message
    /// window, for the inspectors and the report. Read-only facts: nothing here
    /// re-enters a Run.
    last_camera: Option<String>,
    last_message: Option<String>,

    ticks: Vec<i64>,
    /// The GUI thread-time stamp at each swap, in seconds.
    gui_seconds: Vec<f64>,
    /// Milliseconds the picture worker spent preparing each presented tick.
    picture_ms: Vec<Option<f64>>,
    submission_ms: Vec<Option<f64>>,
    notes: Vec<String>,
}

/// What every content rewrite of a run did, summed.
///
/// `pictures` counts the pictures a rewrite ran for, which is the denominator
/// the report's per-picture figures are read against. A picture whose
/// placements were all unchanged still ran a rewrite — it just wrote nothing,
/// and that is the case worth counting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct RewriteTotals {
    pictures: u64,
    placements: u64,
    unchanged: u64,
    rewritten: u64,
    /// Of [`Self::rewritten`], the placements written by
    /// `scene_pass::shade_only_content`: only the colour half of their content
    /// identity moved, so the vertex colour lane was patched in place and the
    /// geometry, the paint list and the shadow corners were left as uploaded.
    shaded_only: u64,
    /// Colour-lane rewrites the pass offered and refused, each written whole.
    shade_refused: u64,
    vertex_bytes: u64,
    /// Of [`Self::vertex_bytes`], the bytes those colour-lane rewrites changed.
    colour_bytes: u64,
    grown: u64,
    relaid_out: u64,
    /// Rewrites the pass refused because the composed package list was not the
    /// uploaded one — a visibility change that added or removed a drawable
    /// placement inside one layout generation. Each becomes a full rebuild.
    refused: u64,
    /// Attachments whose pose-independent VIF unpack was served from the
    /// retained one, and attachments a rewrite had to unpack. `model::prepare`'s
    /// decode is not a function of the pose, so a hit here is one decode of a
    /// package's records that a picture did not repeat.
    unpack_hits: u64,
    unpack_misses: u64,
    /// Bytes the retained unpacks held at the last rewrite, over every package
    /// of the uploaded scene. It is a level, not a total, so it is the last
    /// value rather than a sum.
    unpack_bytes: usize,
}

struct DisplaySnapshot {
    texture: wgpu::Texture,
    id: egui::TextureId,
}

impl DisplaySnapshot {
    /// One snapshot texture of `size`, registered for the egui mesh.
    fn new(render: &RenderState, size: [u32; 2], index: usize) -> Self {
        let texture = render.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(["cutscene display snapshot A", "cutscene display snapshot B"][index & 1]),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::scene_pass::COLOUR_FORMAT,
            usage: wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let id = render.renderer.write().register_native_texture(
            &render.device,
            &texture.create_view(&Default::default()),
            wgpu::FilterMode::Linear,
        );
        Self { texture, id }
    }
}

#[derive(Clone)]
struct DeferredPresentation {
    state: PresentationState,
    shadow_volume_stats: Option<crate::shadow_volume::VolumeCacheStats>,
    stale_content: u64,
    content_uploads: u64,
    rewrite: RewriteTotals,
    last_rewrite: Option<crate::scene_pass::ContentRewrite>,
    refused_rebuilds: u64,
    unrendered: u64,
    uploads: u64,
    retired_layouts: u64,
    overlay_pictures: u64,
    overlay_items: u64,
    overlay_open_windows: u64,
    overlay_pages_drawn: u64,
    overlay_obi_bands: u64,
    overlay_obi_pictures: u64,
    last_overlay: Option<String>,
    overlay_window_spans: Vec<(u64, u64)>,
    overlay_page_spans: Vec<(u64, u64)>,
    noted_codes: Vec<String>,
    notes: Vec<String>,
    label: String,
}

struct StagedPicture {
    ahead: AheadPacket,
    snapshot: usize,
    deferred: DeferredPresentation,
    submission_ms: f64,
    completed_at: Instant,
}

impl DeferredPresentation {
    fn capture(presenter: &Presenter) -> Self {
        // These lists are hard-capped (MAX_NOTES/MAX_SPANS). Lookahead never
        // clones the unbounded joined-window sample rows; only the bounded
        // report state that submit may change is hidden until promotion.
        Self {
            state: presenter.state.clone(),
            shadow_volume_stats: presenter.shadow_volume_stats,
            stale_content: presenter.stale_content,
            content_uploads: presenter.content_uploads,
            rewrite: presenter.rewrite,
            last_rewrite: presenter.last_rewrite,
            refused_rebuilds: presenter.refused_rebuilds,
            unrendered: presenter.unrendered,
            uploads: presenter.uploads,
            retired_layouts: presenter.retired_layouts,
            overlay_pictures: presenter.overlay_pictures,
            overlay_items: presenter.overlay_items,
            overlay_open_windows: presenter.overlay_open_windows,
            overlay_pages_drawn: presenter.overlay_pages_drawn,
            overlay_obi_bands: presenter.overlay_obi_bands,
            overlay_obi_pictures: presenter.overlay_obi_pictures,
            last_overlay: presenter.last_overlay.clone(),
            overlay_window_spans: presenter.overlay_window_spans.clone(),
            overlay_page_spans: presenter.overlay_page_spans.clone(),
            noted_codes: presenter.noted_codes.clone(),
            notes: presenter.notes.clone(),
            label: presenter.label.clone(),
        }
    }

    fn apply(self, presenter: &mut Presenter) {
        presenter.state = self.state;
        presenter.shadow_volume_stats = self.shadow_volume_stats;
        presenter.stale_content = self.stale_content;
        presenter.content_uploads = self.content_uploads;
        presenter.rewrite = self.rewrite;
        presenter.last_rewrite = self.last_rewrite;
        presenter.refused_rebuilds = self.refused_rebuilds;
        presenter.unrendered = self.unrendered;
        presenter.uploads = self.uploads;
        presenter.retired_layouts = self.retired_layouts;
        presenter.overlay_pictures = self.overlay_pictures;
        presenter.overlay_items = self.overlay_items;
        presenter.overlay_open_windows = self.overlay_open_windows;
        presenter.overlay_pages_drawn = self.overlay_pages_drawn;
        presenter.overlay_obi_bands = self.overlay_obi_bands;
        presenter.overlay_obi_pictures = self.overlay_obi_pictures;
        presenter.last_overlay = self.last_overlay;
        presenter.overlay_window_spans = self.overlay_window_spans;
        presenter.overlay_page_spans = self.overlay_page_spans;
        presenter.noted_codes = self.noted_codes;
        presenter.notes = self.notes;
        presenter.label = self.label;
    }
}

/// Retained joined-window rows.
const MAX_ROWS: usize = 32_768;
/// Retained notes.
const MAX_NOTES: usize = 64;

const CDB_WIDTH: i16 = 640;
const CDB_HEIGHT: i16 = 448;

pub(crate) fn published_game_camera(packet: &FramePacket) -> Option<GameCamera> {
    let frame = packet.camera.frame.as_ref()?;
    let basis =
        lycoris_assets::camera::CameraProjectionState::background_defaults(CDB_WIDTH, CDB_HEIGHT);
    lycoris_render::view::camera_from_frame(&basis, frame).ok()
}

fn capture_epoch_admitted(after: Option<u64>, presented: u64) -> bool {
    after.is_none_or(|origin| presented > origin)
}

impl Default for Presenter {
    fn default() -> Self {
        Self {
            counters: PictureCounters::default(),
            timings: StageTimings::default(),
            free_camera: Camera::default(),
            camera_mode: CameraMode::Free,
            display: DisplayMode::FourThree,
            texture_filter: crate::materials::TextureFilter::default(),
            texture_filtering: crate::materials::TextureFiltering::active(),
            pose_upload: PoseUploadPolicy::default(),
            map_shadows_enabled: true,
            depth_of_field_enabled: true,
            black_bars: true,
            overlay_enabled: true,
            capture: None,
            capture_after_epoch: None,
            script_texture_cache: Default::default(),
            overlay_assets: None,
            overlay_channel: None,
            overlay_pass: None,
            overlay_pictures: 0,
            overlay_items: 0,
            overlay_open_windows: 0,
            overlay_pages_drawn: 0,
            overlay_obi_bands: 0,
            overlay_obi_pictures: 0,
            last_overlay: None,
            overlay_window_spans: Vec::new(),
            overlay_page_spans: Vec::new(),
            noted_codes: Vec::new(),
            dissolve_pass: None,
            dissolve_capture_ready: None,
            staged_dissolve_media: None,
            battle_in_pass: None,
            battle_capture_ready: None,
            staged_battle_in_media: None,
            staged_native_media: None,
            staged_persistence_media: None,
            staged_persistence_pass: None,
            persistence_draw: None,
            staged_persistence_draw: None,
            host_aa: None,
            host_aa_draw: None,
            staged_host_aa: None,
            native_video: None,
            native_gpu: None,
            native_prepared: None,
            native_waiting: None,
            native_receipt: None,
            native_pending_copies: Vec::new(),
            sampler_reset_pending: false,
            view: None,
            texture: None,
            snapshots: None,
            display_snapshot: 0,
            staged: None,
            ahead_trace_rows: 0,
            pending_picture: None,
            uploaded_tick: None,
            uploaded_native_camera: false,
            failed_picture: None,
            shadows: None,
            shadow_volume_stats: None,
            reported_map_shadows: None,
            map: None,
            map_pictures: 0,
            mapless_pictures: 0,
            layout: None,
            content: None,
            stale_content: 0,
            content_uploads: 0,
            rewrite: RewriteTotals::default(),
            last_rewrite: None,
            uploaded_pages: Vec::new(),
            uploaded_packages: Vec::new(),
            uploaded_map: None,
            uploaded_map_hidden: Vec::new(),
            last_actors: (0, 0),
            pictures: 0,
            layout_reuses: 0,
            refused_layout: None,
            refused_rebuilds: 0,
            unrendered: 0,
            epoch: 0,
            runtime_reset_pending: false,
            native_reset_pending: false,
            state: PresentationState::Idle,
            label: String::new(),
            last_swap: None,
            uploads: 0,
            retired_layouts: 0,
            stale_packets: 0,
            last_camera: None,
            last_message: None,
            ticks: Vec::new(),
            gui_seconds: Vec::new(),
            picture_ms: Vec::new(),
            submission_ms: Vec::new(),
            notes: Vec::new(),
        }
    }
}

impl Presenter {
    /// Apply a renderer preference. The sampler lives in the material library,
    /// so changing it retires that library at the next presentation boundary.
    pub fn set_texture_filter(&mut self, filter: crate::materials::TextureFilter) {
        if self.texture_filter != filter {
            self.texture_filter = filter;
            self.runtime_reset_pending = true;
            self.sampler_reset_pending = true;
        }
    }
    pub fn set_texture_filtering(&mut self, filtering: crate::materials::TextureFiltering) {
        if self.texture_filtering != filtering {
            self.texture_filtering = filtering;
            self.runtime_reset_pending = true;
            self.sampler_reset_pending = true;
        }
    }
    pub fn state(&self) -> &PresentationState {
        &self.state
    }
    pub fn texture(&self) -> Option<egui::TextureId> {
        (!self.runtime_reset_pending && self.uploaded_tick.is_some())
            .then(|| {
                self.native_gpu
                    .as_ref()
                    .map(|gpu| gpu.texture_id)
                    .or_else(|| {
                        self.host_aa
                            .as_ref()
                            .filter(|pass| pass.initialized())
                            .map(|pass| pass.texture_id)
                    })
                    .or_else(|| {
                        self.snapshots
                            .as_ref()
                            .map(|snapshots| snapshots[self.display_snapshot].id)
                            .or(self.texture)
                    })
            })
            .flatten()
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn uploaded_tick(&self) -> Option<u64> {
        self.uploaded_tick
    }

    pub fn ready_tick(&self, slot: &PacketSlot) -> Option<(u64, lycoris_core::Tick)> {
        self.native_waiting
            .as_ref()
            .and_then(|owner| owner.packet.as_ref())
            .map(|packet| (packet.epoch, packet.tick))
            .or_else(|| slot.newest_due_tick())
    }

    pub fn uploaded_native_camera(&self) -> bool {
        self.uploaded_native_camera
    }

    /// Interlaced H contains224 physical rows displayed over448 scan lines.
    pub(crate) fn display_dimensions(&self) -> [u32; 2] {
        if self.native_video.is_some() {
            [640, 448]
        } else {
            self.host_aa
                .as_ref()
                .map(crate::host_aa_pass::HostAaPass::dimensions)
                .or_else(|| {
                    self.view
                        .as_ref()
                        .map(|view| [view.target.width, view.target.height])
                })
                .unwrap_or([1280, 720])
        }
    }
    pub(crate) fn display_content_rect(&self, aspect: f32) -> Option<[u32; 4]> {
        if self.native_video.is_some() {
            None
        } else {
            let target = self.display_dimensions();
            crate::picture_placement::content_rect(target[0], target[1], aspect).ok()
        }
    }

    pub(crate) fn native_video_active(&self) -> bool {
        self.native_video.is_some()
    }
    pub(crate) fn hide_native_picture(&mut self) {
        // A movie owns the surface, so this prepared transition cannot be
        // counted as a window swap. Its S/H work and FIFO ownership remain.
        if self.native_video.is_some() {
            self.pending_picture = None;
        }
    }

    fn native_video_mut(&mut self) -> Result<&mut crate::native_visual::NativeVideo, String> {
        self.native_video
            .as_mut()
            .ok_or_else(|| "native video owner is unavailable".to_owned())
    }
    fn native_gpu_mut(&mut self) -> Result<&mut crate::antialias_pass::AntialiasPass, String> {
        self.native_gpu
            .as_mut()
            .ok_or_else(|| "native S/H executor is unavailable".to_owned())
    }

    pub(crate) fn stage_native_media(
        &mut self,
        media: Option<crate::native_visual::NativeMediaState>,
        target: u64,
    ) -> Result<(), String> {
        if let Some(media) = &media {
            media.validate()?;
            if self.staged_host_aa.is_some() {
                return Err("saved picture has both host AA and native S/H media".into());
            }
            if media.target_tick() != target {
                return Err("native media cut does not name the saved prepared tick".into());
            }
        }
        self.staged_persistence_media = None;
        self.staged_persistence_pass = None;
        self.staged_native_media = media;
        Ok(())
    }

    pub(crate) fn export_native_media(
        &mut self,
        render: &RenderState,
        target: u64,
    ) -> Result<Option<crate::native_visual::NativeMediaState>, String> {
        if self.native_video.is_none() {
            return Ok(None);
        }
        if let Some((_, message)) = &self.failed_picture {
            return Err(format!(
                "native media owner is terminal after presentation refusal: {message}"
            ));
        }
        self.drain_native(render)?;
        let video = self
            .native_video
            .as_ref()
            .ok_or("native export has no video owner")?;
        if video.prepared.tick != target {
            return Err("native export has not drained through the saved prepared boundary".into());
        }
        let (source, history) = self
            .native_gpu
            .as_ref()
            .ok_or("native export has no S/H executor")?
            .read_images(render)?;
        let persistence = if let Some(staged) = &self.staged_persistence_media {
            staged.clone()
        } else if let Some(pass) = &self.staged_persistence_pass {
            crate::native_visual::PersistenceMediaState::from_pass(
                pass,
                pass.read_history(&render.device, &render.queue)?,
            )?
        } else {
            self.view
                .as_ref()
                .ok_or("native export has no scene history owner")?
                .export_persistence_media(&render.device, &render.queue)?
        };
        video.export(source, history, persistence).map(Some)
    }

    pub(crate) fn stage_persistence_media(
        &mut self,
        media: Option<crate::native_visual::PersistenceDrawMediaState>,
        target: u64,
    ) -> Result<(), String> {
        if let Some(media) = &media {
            media.validate(target)?;
            if self.staged_native_media.is_some() {
                return Err("saved picture has two persistence media owners".into());
            }
        }
        self.staged_persistence_draw = media;
        Ok(())
    }

    pub(crate) fn export_persistence_media(
        &self,
        render: &RenderState,
        target: u64,
    ) -> Result<Option<crate::native_visual::PersistenceDrawMediaState>, String> {
        if self.native_video.is_some() {
            return Ok(None);
        }
        let Some(prepared) = self.persistence_draw else {
            return Ok(None);
        };
        if let Some((_, message)) = &self.failed_picture {
            return Err(format!(
                "persistence media is unavailable after presentation refusal: {message}"
            ));
        }
        let pixels = if let Some(media) = &self.staged_persistence_media {
            media.clone()
        } else if let Some(pass) = &self.staged_persistence_pass {
            crate::native_visual::PersistenceMediaState::from_pass(
                pass,
                pass.read_history(&render.device, &render.queue)?,
            )?
        } else {
            self.view
                .as_ref()
                .ok_or("persistence export has no retained scene owner")?
                .export_persistence_media(&render.device, &render.queue)?
        };
        let media = crate::native_visual::PersistenceDrawMediaState {
            cut_tick: target,
            prepared,
            pixels,
        };
        media.validate(target)?;
        Ok(Some(media))
    }

    pub(crate) fn stage_host_aa_media(
        &mut self,
        media: Option<HostAaDrawMediaState>,
        target: u64,
    ) -> Result<(), String> {
        if let Some(media) = &media {
            media.validate(target)?;
            if self.staged_native_media.is_some() {
                return Err("saved picture has both host AA and native S/H media".into());
            }
            // Before the first picture the selected Resolution is the target.
            let target = self
                .view
                .as_ref()
                .map_or_else(CaptureTarget::picture, |view| view.target);
            if media.pixels.dimensions != [target.width, target.height] {
                // The history is a host picture at the Resolution selected
                // when the state was saved. Another Resolution has nothing to
                // continue from, so the pass starts fresh, as on a first frame.
                eprintln!(
                    "load state: saved host AA history is {}x{}, the host target is {}x{}; starting the AA pass fresh",
                    media.pixels.dimensions[0],
                    media.pixels.dimensions[1],
                    target.width,
                    target.height
                );
                self.staged_host_aa = None;
                return Ok(());
            }
        }
        self.staged_host_aa = media;
        Ok(())
    }

    pub(crate) fn export_host_aa_media(
        &self,
        render: &RenderState,
        target: u64,
    ) -> Result<Option<HostAaDrawMediaState>, String> {
        if self.native_video.is_some() {
            return Ok(None);
        }
        if let Some(staged) = &self.staged_host_aa {
            staged.validate(target)?;
            return Ok(Some(staged.clone()));
        }
        let Some(prepared) = self.host_aa_draw else {
            return Ok(None);
        };
        if let Some((_, message)) = &self.failed_picture {
            return Err(format!(
                "host AA media is unavailable after presentation refusal: {message}"
            ));
        }
        let media = HostAaDrawMediaState {
            cut_tick: target,
            prepared,
            pixels: self
                .host_aa
                .as_ref()
                .ok_or("host AA export lost its retained output")?
                .export(render)?,
        };
        media.validate(target)?;
        Ok(Some(media))
    }

    /// A port display derivative: the complete current host scene/overlay is
    /// blended with the previous ACCEPTED host output, using MainLoop's old
    /// compiled coefficient. This is not native Swap/Copy/FIELD scheduling.
    /// A duplicate paint or canceled speculative submit performs no operation.
    fn accept_host_aa_picture(
        &mut self,
        render: &RenderState,
        packet: &FramePacket,
        snapshot: Option<usize>,
    ) -> Result<(), String> {
        if !packet.global_visual.source_qualified_host_aa() {
            // A restored history has no picture to attach to; the state still
            // loads and the pass starts fresh when a qualified picture comes.
            self.staged_host_aa = None;
            if self.host_aa.is_some() {
                return Err("host AA history cannot attach to an unqualified picture".into());
            }
            return Ok(());
        }
        let plan = host_aa_plan(packet)?;
        let picture = crate::native_visual::PreparedStamp {
            tick: packet.tick.0,
            identity: packet.prepared_identity,
        };
        let advance = host_aa_advance(self.host_aa_draw, picture)?;
        let view = self
            .view
            .as_ref()
            .ok_or("host AA picture has no complete resolved scene")?;
        let dimensions = [view.target.width, view.target.height];
        if self
            .host_aa
            .as_ref()
            .is_some_and(|pass| pass.dimensions() != dimensions)
        {
            return Err("host AA target dimensions changed without a new display owner".into());
        }
        if let Some(staged) = &self.staged_host_aa {
            staged.validate(packet.tick.0)?;
            if staged.pixels.dimensions != dimensions
                || (staged.prepared.tick == picture.tick && staged.prepared != picture)
            {
                // A history saved at another Resolution, or one whose replay
                // reached a different picture, is not this picture's history:
                // the pass starts fresh instead of refusing the restore.
                eprintln!(
                    "load state: restored host AA history does not match this picture; starting the AA pass fresh"
                );
                self.staged_host_aa = None;
            }
        }
        if self.host_aa.is_none() {
            self.host_aa = Some(crate::host_aa_pass::HostAaPass::new(render, dimensions)?);
        }
        let pass = self
            .host_aa
            .as_mut()
            .ok_or("host AA executor is unavailable")?;
        if let Some(staged) = &self.staged_host_aa {
            // The movie may have held an older scene while the CPU cut advanced.
            // Import that actual output, then tag the restore paint as consumed
            // so neither it nor another repaint blends the history a second time.
            pass.import(render, &staged.pixels)?;
            self.host_aa_draw = Some(picture);
            self.staged_host_aa = None;
            return Ok(());
        }
        if !advance {
            if !pass.initialized() {
                return Err("duplicate host AA picture lost its retained output".into());
            }
            return Ok(());
        }
        let source = match snapshot {
            Some(index) => {
                &self
                    .snapshots
                    .as_ref()
                    .and_then(|pictures| pictures.get(index))
                    .ok_or("host AA lookahead promotion lost its raw snapshot")?
                    .texture
            }
            None => &view.texture,
        };
        pass.apply(render, source, plan.enabled, plan.coefficient)?;
        self.host_aa_draw = Some(picture);
        Ok(())
    }

    fn poll_native_receipt(&mut self) -> Result<(), String> {
        let Some(receiver) = &self.native_receipt else {
            return Ok(());
        };
        match receiver.try_recv() {
            Ok(receipt) => {
                self.native_video
                    .as_mut()
                    .ok_or("native GPU receipt outlived its owner")?
                    .finish(receipt)?;
                self.native_receipt = None;
                Ok(())
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => Ok(()),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("native Draw receipt disconnected before FinishPainting".into())
            }
        }
    }

    fn drain_native(&mut self, render: &RenderState) -> Result<(), String> {
        // USA Swap's WaitDrawingSync names the previous completed Draw. Its
        // port counterpart waits for that actual queue receipt, never a tick.
        crate::antialias_pass::drain(render)?;
        self.poll_native_receipt()?;
        if self.native_receipt.is_some() {
            return Err("native Draw fence completed without its named receipt".into());
        }
        if !self.native_pending_copies.is_empty() {
            let gpu = self
                .native_gpu
                .as_mut()
                .ok_or("native admitted Auto Copy has no executor")?;
            for operation in self.native_pending_copies.drain(..) {
                gpu.copy(render, operation)?;
            }
            crate::antialias_pass::drain(render)?;
        }
        Ok(())
    }

    fn submit_native_draw(
        &mut self,
        render: &RenderState,
        packet: &FramePacket,
    ) -> Result<(), String> {
        if packet.buffering != 0 {
            return Err("native prepared Draw still has unread scene dependencies".into());
        }
        match self.submit(render, packet)? {
            Submission::Drawn => {}
            Submission::Buffering => {
                return Err("native prepared Draw has unresolved scene inputs".into());
            }
            Submission::Refused => {
                return Err("native prepared Draw was refused before submission".into());
            }
        }
        let source = self
            .view
            .as_ref()
            .ok_or("native Draw has no source target")?;
        self.native_gpu
            .as_ref()
            .ok_or("native Draw has no S owner")?
            .capture_source(render, &source.texture)?;
        let picture = crate::native_visual::PreparedStamp {
            tick: packet.tick.0,
            identity: packet.prepared_identity,
        };
        let receipt = self
            .native_video
            .as_mut()
            .ok_or("native Draw has no video owner")?
            .draw_submitted(picture)?;
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        render.queue.on_submitted_work_done(move || {
            let _ = sender.try_send(receipt);
        });
        self.native_receipt = Some(receiver);
        Ok(())
    }

    fn present_native(
        &mut self,
        render: &RenderState,
        slot: &PacketSlot,
        packet: FramePacket,
    ) -> Result<(), String> {
        let tick = packet.tick.0;
        let picture = crate::native_visual::PreparedStamp {
            tick,
            identity: packet.prepared_identity,
        };
        // This recycling guard also covers every validation/refusal branch.
        let incoming =
            crate::playback::RetainedPicture::new(packet, std::sync::Arc::clone(slot.sets()));
        let packet = incoming
            .packet
            .as_ref()
            .ok_or("native incoming recycling guard has no packet")?;
        let started = Instant::now();
        // SystemParaCode_001 276D20: SetProgressiveMode's sceGsResetGraph
        // (124174/124194), then InitializeDB(true) deletes the CDB whose S/H
        // this owner holds (2B5B30) and builds a new one in the stored mode.
        let changed = self
            .native_video
            .as_ref()
            .is_some_and(|video| packet.global_visual.reset_graph != video.cpu.reset_graph);
        if changed {
            self.drain_native(render)?;
            if let Some(gpu) = self.native_gpu.take() {
                gpu.retire(render);
            }
            self.native_video = None;
            self.native_prepared = None;
        }
        // A reset in this boundary's own Run also outdates a first
        // attachment's Swap plan, which belonged to the deleted CDB.
        let reset = changed
            || packet.global_visual.reset_graph == Some(packet.global_visual.main_loop_serial);
        if self.native_video.is_none() {
            // A history saved by another build, or one whose replay reached a
            // different picture, starts S/H fresh instead of refusing the load.
            let mut fresh_restore = false;
            let restored = match self.staged_native_media.take() {
                Some(media) => match media.restore(&packet.global_visual, picture) {
                    Ok(video) => Some((media, video)),
                    Err(error) => {
                        eprintln!("load state: {error}; starting the native S/H history fresh");
                        fresh_restore = true;
                        None
                    }
                },
                None => None,
            };
            if let Some((media, video)) = restored {
                let mut gpu = crate::antialias_pass::AntialiasPass::new(render, video.config())?;
                gpu.import(render, &media.source, &media.history)?;
                self.staged_persistence_media = Some(media.persistence.clone());
                crate::antialias_pass::drain(render)?;
                self.native_video = Some(video);
                self.native_gpu = Some(gpu);
            } else {
                if !fresh_restore && !reset && packet.global_visual.main_loop_serial > 1 {
                    return Err("native resumed boundary lacks its retained S/H media; no history was reconstructed from the final picture".into());
                }
                let video = crate::native_visual::NativeVideo::new(&packet.global_visual, picture)?;
                self.native_gpu = Some(crate::antialias_pass::AntialiasPass::new(
                    render,
                    video.config(),
                )?);
                self.native_video = Some(video);
                // A fresh port attachment has no historical console image.
                // Its first actually prepared Draw and disabled-ABE/full Copy
                // establish an explicit overwrite anchor for future history.
                // After a reset the new CDB's bank 0 is that Copy: no H
                // crosses sceGsResetGraph.
                self.submit_native_draw(render, packet)?;
                self.drain_native(render)?;
                let operation = if reset {
                    self.native_video_mut()?.reset_copy()?
                } else {
                    self.native_video_mut()?.startup_copy()?
                };
                self.native_gpu_mut()?.copy(render, operation)?;
                self.native_video_mut()?.prepared_and_half(picture)?;
            }
        } else if self.native_video.as_ref().is_some_and(|video| {
            packet.global_visual.main_loop_serial == video.cpu.main_loop_serial
        }) {
            // Exact capture and preference refresh can republish one boundary.
            // They acknowledge its existing image without another Draw/Copy.
            let video = self
                .native_video
                .as_ref()
                .ok_or("native duplicate has no video owner")?;
            if video.prepared != picture || video.cpu != packet.global_visual {
                return Err("native duplicate prepared boundary has changed content".into());
            }
            self.drain_native(render)?;
            self.pending_picture = Some(PendingPicture {
                tick,
                preparation_ms: packet.preparation_ms,
                submission_ms: None,
            });
            self.uploaded_tick = Some(tick);
            self.uploaded_native_camera = published_game_camera(packet).is_some();
            self.failed_picture = None;
            self.state = PresentationState::Presenting {
                tick,
                placements: packet.placements.len(),
            };
            self.capture_tick(render, packet.epoch, tick);
            return Ok(());
        } else {
            self.drain_native(render)?;
            if let Some(operation) = self.native_video_mut()?.main_loop(&packet.global_visual)? {
                self.native_gpu_mut()?.copy(render, operation)?;
            }
            let previous = self
                .native_prepared
                .take()
                .ok_or("native OnPaint has no previously prepared list")?;
            let outcome = previous
                .packet
                .as_ref()
                .ok_or_else(|| "native prior prepared recycling guard has no packet".to_owned())
                .and_then(|packet| self.submit_native_draw(render, packet));
            if let Err(message) = outcome {
                // The old-S Swap is already a valid admitted display. Keep
                // the actual prior prepared owner as well; a failed Draw is
                // terminal and cannot be replaced by a later prepared list.
                self.native_prepared = Some(previous);
                return Err(message);
            }
            drop(previous);
            self.native_video_mut()?.prepared_and_half(picture)?;
        }
        self.observe(packet);
        self.uploaded_tick = Some(tick);
        self.uploaded_native_camera = published_game_camera(packet).is_some();
        self.failed_picture = None;
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        self.pending_picture = Some(PendingPicture {
            tick,
            preparation_ms: packet.preparation_ms,
            submission_ms: Some(elapsed),
        });
        self.state = PresentationState::Presenting {
            tick,
            placements: packet.placements.len(),
        };
        self.timings.record(Stage::UploadSubmit, elapsed);
        self.capture_tick(render, packet.epoch, tick);
        self.native_prepared = Some(incoming);
        Ok(())
    }

    /// State capture must not wait forever after its exact picture was refused.
    /// A failure on an older tick says nothing about the requested target.
    pub(crate) fn picture_failure(&self, tick: u64) -> Option<&str> {
        self.failed_picture
            .as_ref()
            .filter(|(failed_tick, _)| *failed_tick == tick)
            .map(|(_, message)| message.as_str())
    }

    pub(crate) fn native_picture_failure(&self) -> Option<(u64, &str)> {
        self.failed_picture
            .as_ref()
            .map(|(tick, message)| (*tick, message.as_str()))
    }

    /// A newly uploaded picture that still needs an actual window paint.
    ///
    /// A pre-acquire upload keeps this set while the swapchain is unavailable,
    /// so a retry cannot replace the packet before `mark_painted` records it and
    /// releases any exact first-picture or capture hold.
    #[must_use]
    pub fn picture_pending_paint(&self) -> bool {
        self.pending_picture.is_some() && !self.runtime_reset_pending
    }

    #[must_use]
    pub fn has_staged_picture(&self) -> bool {
        self.staged.is_some()
    }

    #[must_use]
    pub fn staged_readiness(&self, slot: &PacketSlot) -> Option<AheadReadiness> {
        self.staged
            .as_ref()
            .map(|staged| slot.ahead_readiness(&staged.ahead))
    }

    #[must_use]
    pub fn staged_due_tick(&self, slot: &PacketSlot) -> Option<(u64, lycoris_core::Tick)> {
        let staged = self.staged.as_ref()?;
        let packet = staged.ahead.packet()?;
        matches!(slot.ahead_readiness(&staged.ahead), AheadReadiness::Due)
            .then_some((packet.epoch, packet.tick))
    }

    /// Begin reporting for a new runtime, preserving inspection settings.
    /// Seeks deliberately do not call this: their earlier measurements remain
    /// evidence for the same run. GPU ownership is retired at the next sync.
    pub fn reset_measurements(&mut self) {
        self.runtime_reset_pending = true;
        self.sampler_reset_pending = false;
        self.counters = PictureCounters::default();
        self.timings = StageTimings::default();
        self.last_swap = None;
        self.pending_picture = None;
        self.uploaded_tick = None;
        self.uploaded_native_camera = false;
        self.failed_picture = None;
        self.ticks.clear();
        self.gui_seconds.clear();
        self.picture_ms.clear();
        self.submission_ms.clear();
        self.notes.clear();
        self.shadow_volume_stats = None;
        self.reported_map_shadows = None;
        self.map = None;
        self.map_pictures = 0;
        self.mapless_pictures = 0;
        self.stale_content = 0;
        self.content_uploads = 0;
        self.rewrite = RewriteTotals::default();
        self.last_rewrite = None;
        self.last_actors = (0, 0);
        self.pictures = 0;
        self.layout_reuses = 0;
        self.refused_layout = None;
        self.refused_rebuilds = 0;
        self.unrendered = 0;
        self.uploads = 0;
        self.retired_layouts = 0;
        self.stale_packets = 0;
        self.last_camera = None;
        self.last_message = None;
        self.overlay_pictures = 0;
        self.overlay_items = 0;
        self.overlay_open_windows = 0;
        self.overlay_pages_drawn = 0;
        self.overlay_obi_bands = 0;
        self.overlay_obi_pictures = 0;
        self.last_overlay = None;
        self.overlay_window_spans.clear();
        self.overlay_page_spans.clear();
        self.noted_codes.clear();
        self.ahead_trace_rows = 0;
        self.state = PresentationState::Idle;
        self.label.clear();
    }

    fn enter_epoch(&mut self, epoch: u64, render: Option<&RenderState>) {
        if self.runtime_reset_pending || epoch != self.epoch {
            let native_reset = self.native_reset_pending;
            let preserve_media =
                native_reset || (self.sampler_reset_pending && epoch == self.epoch);
            let preserve_native =
                preserve_media && (self.native_video.is_some() || self.native_waiting.is_some());
            let native = preserve_native.then(|| {
                (
                    self.native_video.take(),
                    self.native_gpu.take(),
                    self.native_prepared.take(),
                    self.native_waiting.take(),
                    self.native_receipt.take(),
                    std::mem::take(&mut self.native_pending_copies),
                    self.failed_picture.take(),
                    self.uploaded_tick,
                    self.uploaded_native_camera,
                    self.pending_picture.take(),
                    self.staged_persistence_media.take(),
                    self.staged_persistence_pass.take().or_else(|| {
                        self.view
                            .as_ref()
                            .and_then(GeometryView::take_persistence_pass)
                    }),
                )
            });
            let new_runtime = self.runtime_reset_pending;
            let persistence = (preserve_media && !preserve_native).then(|| {
                (
                    self.persistence_draw.take().filter(|_| !native_reset),
                    self.staged_persistence_media.take(),
                    self.staged_persistence_pass.take().or_else(|| {
                        self.view
                            .as_ref()
                            .and_then(GeometryView::take_persistence_pass)
                    }),
                )
            });
            let host_aa = preserve_media.then(|| {
                (
                    self.host_aa.take(),
                    self.host_aa_draw.take().filter(|_| !native_reset),
                )
            });
            self.retire(render);
            if let Some((pass, draw)) = host_aa {
                self.host_aa = pass;
                self.host_aa_draw = draw;
            }
            if let Some((draw, media, pass)) = persistence {
                self.persistence_draw = draw;
                self.staged_persistence_media = media;
                self.staged_persistence_pass = pass;
            }
            if let Some((
                video,
                gpu,
                prepared,
                waiting,
                receipt,
                pending,
                failed,
                tick,
                camera,
                picture,
                persistence_media,
                persistence_pass,
            )) = native
            {
                self.native_video = video;
                self.native_gpu = gpu;
                self.native_prepared = prepared;
                self.native_waiting = waiting;
                self.native_receipt = receipt;
                self.native_pending_copies = pending;
                self.failed_picture = failed;
                self.uploaded_tick = tick;
                self.uploaded_native_camera = camera;
                self.pending_picture = picture;
                self.staged_persistence_media = persistence_media;
                self.staged_persistence_pass = persistence_pass;
                if let Some((_, message)) = &self.failed_picture {
                    self.state = PresentationState::Failed {
                        message: message.clone(),
                    };
                }
            }
            self.runtime_reset_pending = false;
            self.sampler_reset_pending = false;
            self.native_reset_pending = false;
            self.epoch = epoch;
            self.last_swap = None;
            self.counters = PictureCounters::default();
            if new_runtime {
                // Retirement belongs to the previous runtime's ownership,
                // not the new runtime's upload/retirement accounting.
                self.retired_layouts = 0;
            }
        }
    }
    pub fn label(&self) -> &str {
        &self.label
    }
    pub fn uploads(&self) -> u64 {
        self.uploads
    }
    pub fn retired_layouts(&self) -> u64 {
        self.retired_layouts
    }
    pub fn stale_packets(&self) -> u64 {
        self.stale_packets
    }
    /// Pictures drawn with geometry uploaded for an earlier tick's placements
    /// and poses. Zero under [`PoseUploadPolicy::PerTick`]; under `PerLayout`
    /// it is exactly the reduced effect the report must state.
    pub fn stale_content(&self) -> u64 {
        self.stale_content
    }
    /// Uploads a content change forced, as opposed to a layout change.
    pub fn content_uploads(&self) -> u64 {
        self.content_uploads
    }
    /// What the content rewrites of this run did, as one report line: pictures
    /// rewritten, placements offered, placements that wrote nothing, placements
    /// written, bytes written and the per-picture means of the last three. Every
    /// figure is a count of what reached the GPU, not an estimate.
    #[must_use]
    pub fn rewrite_summary(&self) -> String {
        let totals = self.rewrite;
        let per = |value: u64| {
            if totals.pictures == 0 {
                "n/a".to_owned()
            } else {
                format!("{:.2}", value as f64 / totals.pictures as f64)
            }
        };
        format!(
            "{} picture(s) rewrote content: {} placement(s) offered, {} unchanged (wrote nothing), \
             {} rewritten ({} colour-lane only, {} colour-lane refused), {} vertex byte(s) written \
             ({} of them colour lane), {} buffer(s) grown, {} scene(s) re-laid out, \
             {} rewrite(s) refused and rebuilt. Retained unpack: {} attachment(s) served from the \
             pose-independent unpack, {} unpacked, {} byte(s) retained. Per picture: {} \
             placement(s) rewritten, {} colour-lane only, {} unchanged, {} vertex byte(s). Last \
             picture: {}",
            totals.pictures,
            totals.placements,
            totals.unchanged,
            totals.rewritten,
            totals.shaded_only,
            totals.shade_refused,
            totals.vertex_bytes,
            totals.colour_bytes,
            totals.grown,
            totals.relaid_out,
            totals.refused,
            totals.unpack_hits,
            totals.unpack_misses,
            totals.unpack_bytes,
            per(totals.rewritten),
            per(totals.shaded_only),
            per(totals.unchanged),
            per(totals.vertex_bytes),
            self.last_rewrite
                .map_or("no rewrite ran".to_owned(), |last| last.summary()),
        )
    }
    /// `(drawn, published)` actors of the last observed picture.
    pub fn last_actors(&self) -> (usize, usize) {
        self.last_actors
    }
    /// Pictures observed and the share of them that kept the previous layout
    /// generation — the presenter's own view of the reuse rate the picture
    /// worker also counts, so the two can be compared.
    pub fn layout_reuse(&self) -> (u64, u64) {
        (self.layout_reuses, self.pictures)
    }
    /// Rebuilds that failed and the packets that rendered nothing because of
    /// them, for the run report.
    #[must_use]
    pub fn refusals(&self) -> (u64, u64) {
        (self.refused_rebuilds, self.unrendered)
    }
    pub fn notes(&self) -> &[String] {
        &self.notes
    }
    /// The map the last observed picture was drawn on, when it carried one.
    pub fn last_map(&self) -> Option<&str> {
        self.map.as_deref()
    }
    /// `(with a map, without one)` over every observed picture.
    pub fn map_pictures(&self) -> (u64, u64) {
        (self.map_pictures, self.mapless_pictures)
    }
    /// The prepared volumes, selected casters and attached `RLF2` groups of the
    /// uploaded scene's shadow pass, when a map is drawn.
    /// What the retained shadow-volume set did for the last shadowed picture:
    /// buffers reused, rewritten, grown, allocated, evicted, the batches the
    /// disjoint grouping produced and the vertex bytes held.
    #[must_use]
    pub fn shadow_volume_stats(&self) -> Option<crate::shadow_volume::VolumeCacheStats> {
        self.shadow_volume_stats
    }

    pub fn map_shadows(&self) -> Option<(usize, usize, (usize, usize))> {
        self.reported_map_shadows
    }
    /// What the last presented picture's camera was drawn from.
    pub fn last_camera(&self) -> Option<&str> {
        self.last_camera.as_deref()
    }
    /// The last presented picture's message-window state.
    /// Attach the message overlay's assets and the session's page channel.
    ///
    /// Both are per-session: the assets come from the source the session was
    /// opened from, and the channel is the runtime's own. A presenter with
    /// neither composites the fades and says the message was not drawn.
    pub fn set_overlay(
        &mut self,
        assets: Option<std::sync::Arc<crate::live_message::OverlayAssets>>,
        channel: Option<std::sync::Arc<crate::live_message::LiveOverlayChannel>>,
    ) {
        self.script_texture_cache.clear();
        self.overlay_assets = assets;
        self.overlay_channel = channel;
    }

    /// A paused restore has only one target packet: do not permanently bake
    /// it before its asynchronous map-name text has arrived.
    fn overlay_dependencies_ready(&self, packet: &FramePacket) -> bool {
        let Some(plate) = packet
            .overlay
            .message
            .as_ref()
            .and_then(|message| message.windows.map_name.as_ref())
        else {
            return true;
        };
        let Some(loader) = self
            .overlay_assets
            .as_ref()
            .and_then(|assets| assets.map_name_packets.as_ref())
        else {
            return true;
        };
        // Cached errors remain the compositor's explicit diagnostics; only a
        // pending read asks the same packet to retry without advancing a Run.
        !matches!(loader.packet(plate.map, plate.packet), Ok(None))
    }

    /// True once the overlay has something to draw a message with.
    #[must_use]
    pub fn overlay_ready(&self) -> bool {
        self.overlay_assets.is_some()
    }

    /// Composited pictures, items drawn, ticks whose window was open and ticks
    /// of those whose laid page was answered.
    #[must_use]
    pub fn overlay_counters(&self) -> (u64, u64, u64, u64) {
        (
            self.overlay_pictures,
            self.overlay_items,
            self.overlay_open_windows,
            self.overlay_pages_drawn,
        )
    }

    #[must_use]
    pub fn overlay_obi_counters(&self) -> (u64, u64) {
        (self.overlay_obi_pictures, self.overlay_obi_bands)
    }

    /// What the last composited overlay drew.
    pub fn last_overlay(&self) -> Option<&str> {
        self.last_overlay.as_deref()
    }

    /// Presented ticks whose window was open, and those of them whose laid page
    /// was published, as contiguous spans.
    #[must_use]
    pub fn overlay_spans(&self) -> OverlaySpans<'_> {
        OverlaySpans {
            open_windows: &self.overlay_window_spans,
            published_pages: &self.overlay_page_spans,
        }
    }

    pub fn last_message(&self) -> Option<&str> {
        self.last_message.as_deref()
    }

    pub fn joined_window(&self) -> (&[i64], &[f64], &[Option<f64>]) {
        (&self.ticks, &self.gui_seconds, &self.picture_ms)
    }

    /// Upload and submission wall time for each tick in `joined_window`.
    /// Headless transitions have no GPU work and keep an explicit missing sample.
    pub fn joined_submission_ms(&self) -> &[Option<f64>] {
        &self.submission_ms
    }

    /// Fold one picture's rewrite into the run totals.
    fn record_rewrite(&mut self, stats: crate::scene_pass::ContentRewrite) {
        let totals = &mut self.rewrite;
        totals.pictures = totals.pictures.saturating_add(1);
        totals.placements = totals.placements.saturating_add(stats.placements as u64);
        totals.unchanged = totals.unchanged.saturating_add(stats.unchanged as u64);
        totals.rewritten = totals.rewritten.saturating_add(stats.rewritten as u64);
        totals.shaded_only = totals.shaded_only.saturating_add(stats.shaded_only as u64);
        totals.shade_refused = totals
            .shade_refused
            .saturating_add(stats.shade_refused as u64);
        totals.vertex_bytes = totals
            .vertex_bytes
            .saturating_add(stats.vertex_bytes as u64);
        totals.colour_bytes = totals
            .colour_bytes
            .saturating_add(stats.colour_bytes as u64);
        totals.grown = totals.grown.saturating_add(stats.grown as u64);
        totals.relaid_out = totals
            .relaid_out
            .saturating_add(u64::from(stats.relaid_out));
        totals.unpack_hits = totals.unpack_hits.saturating_add(stats.unpack_hits);
        totals.unpack_misses = totals.unpack_misses.saturating_add(stats.unpack_misses);
        // A level, not a total: what the retained unpacks hold right now.
        totals.unpack_bytes = stats.unpack_bytes;
        self.last_rewrite = Some(stats);
    }

    /// Hold package bytes and one `Arc` per placement's published pose page.
    ///
    /// The scene pass compares page **addresses**, so every page whose content
    /// is on the GPU must still be allocated: a freed page's address could
    /// otherwise be handed to a different page and read as "unchanged". This is
    /// the reason the presenter holds them; it never reads a track. Package
    /// allocation identity likewise keys retained materials across layouts.
    fn pin_pages(&mut self, resolved: &[&crate::playback::ScenePlacement]) {
        self.uploaded_pages.clear();
        self.uploaded_packages.clear();
        for placement in resolved {
            if let Some(package) = placement.package.as_ref() {
                self.uploaded_packages.push(std::sync::Arc::clone(package));
            }
            if let Some(page) = placement.page.as_ref() {
                self.uploaded_pages.push(std::sync::Arc::clone(page));
            }
        }
    }

    fn note(&mut self, message: String) {
        if self.notes.contains(&message) {
            return;
        }
        if self.notes.len() >= MAX_NOTES {
            self.notes.remove(0);
        }
        self.notes.push(message);
    }

    /// A note keyed by a stable code. The first occurrence is kept in full,
    /// including whatever tick-specific detail it carries, and every later one
    /// under the same code is dropped — so a per-tick refusal states itself
    /// once instead of filling the drawer with 600 copies.
    fn note_once(&mut self, code: &str, message: String) {
        if self.noted_codes.iter().any(|seen| seen == code) {
            return;
        }
        if self.noted_codes.len() < MAX_NOTES {
            self.noted_codes.push(code.to_owned());
        }
        // A failed overlay draw leaves a partial picture; say so in the log
        // (once per code) instead of only in the in-window notes.
        if code.starts_with("overlay.") {
            eprintln!("presenter: {message}");
        }
        self.note(message);
    }

    /// A presenter that draws from the script camera when the Run publishes
    /// one. A cutscene player's default; the free camera is one click away.
    pub fn with_script_camera() -> Self {
        Self {
            camera_mode: CameraMode::Script,
            ..Self::default()
        }
    }

    /// A redraw that presented no new picture. Counted separately from every
    /// tick-tagged figure; this is the counter finding 2 says the legacy never
    /// had.
    pub fn redraw(&mut self) {
        self.counters.redraw();
    }

    /// Called once after each acquired window frame. The caller checks whether
    /// its painted mesh includes this texture with a nonempty physical scissor.
    /// Held-picture redraws return their real tick without adding another swap.
    pub fn mark_painted(&mut self, picture_in_mesh: bool) -> Option<u64> {
        if self.native_video.is_some() && self.failed_picture.is_none() {
            let manager_present = self.native_gpu.is_some();
            let busy = !self.native_pending_copies.is_empty();
            let result = self.poll_native_receipt().and_then(|_| {
                self.native_video_mut()?
                    .vsync(manager_present, true, false, busy)
            });
            match result {
                Ok(Some(operation)) => self.native_pending_copies.push(operation),
                Ok(None) => {}
                Err(message) => {
                    self.failed_picture = self.uploaded_tick.map(|tick| (tick, message.clone()));
                    self.state = PresentationState::Failed { message };
                }
            }
        }
        if !picture_in_mesh || self.texture().is_none() {
            self.redraw();
            return None;
        }
        if let Some(picture) = self.pending_picture.take() {
            self.record_picture(picture);
        } else {
            self.redraw();
        }
        self.uploaded_tick
    }

    fn record_picture(&mut self, picture: PendingPicture) {
        self.counters.swapped(picture.tick as i64);
        let now = Instant::now();
        let interval = self
            .last_swap
            .map(|previous| now.duration_since(previous).as_secs_f64() * 1000.0);
        if let Some(interval) = interval {
            self.timings.presentation_interval.record(interval);
        }
        probe("swap", picture.tick as i64, interval);
        self.last_swap = Some(now);
        if self.ticks.len() < MAX_ROWS {
            self.ticks.push(picture.tick as i64);
            let seconds =
                self.gui_seconds.last().copied().unwrap_or(0.0) + interval.unwrap_or(0.0) / 1000.0;
            self.gui_seconds.push(seconds);
            self.picture_ms.push(Some(picture.preparation_ms));
            self.submission_ms.push(picture.submission_ms);
        }
    }

    /// Compile title overlay and captured-image pipelines during host admission.
    /// Call after the initial packet establishes this presenter's epoch; a
    /// later runtime retirement explicitly releases these resources.
    pub(crate) fn prepare_title_resources(&mut self, render: &RenderState) -> Result<(), String> {
        if self.dissolve_pass.is_none() {
            self.dissolve_pass = Some(crate::dissolve_pass::DissolvePass::new(&render.device));
        }
        if self.overlay_pass.is_none() {
            let started = Instant::now();
            self.overlay_pass = Some(
                crate::overlay_pass::OverlayPass::new(&render.device, &render.queue)
                    .map_err(|error| format!("title overlay preparation failed: {error}"))?,
            );
            crate::metrics::cadence_probe::record(
                "overlay_prepare",
                &format!(
                    "{},startup,{:.3}",
                    self.epoch,
                    started.elapsed().as_secs_f64() * 1000.0
                ),
            );
        }
        Ok(())
    }
    pub fn take_dissolve_capture_ready(&mut self) -> Option<u64> {
        self.dissolve_capture_ready.take()
    }
    pub fn take_battle_capture_ready(&mut self) -> Option<u64> {
        self.battle_capture_ready.take()
    }
    pub(crate) fn export_battle_in_media(
        &self,
        render: &RenderState,
    ) -> Result<Option<BattleInMediaState>, String> {
        let Some(pass) = self.battle_in_pass.as_ref() else {
            return Ok(None);
        };
        let Some(frozen_frame) = pass.frozen else {
            return Ok(None);
        };
        let (capture_rgba, feedback_rgba) = pass.export(&render.device, &render.queue)?;
        Ok(Some(BattleInMediaState {
            schema: BattleInMediaState::SCHEMA,
            frozen_frame,
            last_sequence: pass.sequence,
            last_frame_words: pass.words.clone(),
            capture_ready: self.battle_capture_ready,
            capture_rgba,
            feedback_rgba,
        }))
    }
    pub(crate) fn import_battle_in_media(
        &mut self,
        render: &RenderState,
        state: Option<&BattleInMediaState>,
    ) -> Result<(), String> {
        if let Some(state) = state {
            state.validate()?;
        }
        self.staged_battle_in_media = state.cloned();
        self.battle_in_pass = None;
        self.battle_capture_ready = None;
        let _ = render;
        Ok(())
    }
    fn prepare_battle_in(
        &mut self,
        render: &RenderState,
        packet: &FramePacket,
    ) -> Result<(), String> {
        let Some(frame) = packet.battle_in else {
            return Ok(());
        };
        if self.battle_in_pass.is_none() {
            let artwork = self
                .overlay_assets
                .as_ref()
                .and_then(|assets| assets.battle_in.as_ref())
                .ok_or("battle-entry Draw lacks the prepared ucMaskSif source")?;
            self.battle_in_pass = Some(crate::battle_in_pass::BattleInPass::new(
                &render.device,
                &render.queue,
                artwork,
            ));
        }
        if let Some(staged) = self.staged_battle_in_media.as_ref()
            && staged.frozen_frame == frame.id
        {
            self.battle_in_pass
                .as_mut()
                .ok_or("battle-entry GPU owner is absent")?
                .import(
                    &render.queue,
                    staged.frozen_frame,
                    staged.last_sequence,
                    &staged.last_frame_words,
                    &staged.capture_rgba,
                    &staged.feedback_rgba,
                )?;
            self.battle_capture_ready = staged.capture_ready;
            self.staged_battle_in_media = None;
        }
        Ok(())
    }
    fn composite_battle_in(
        &mut self,
        render: &RenderState,
        packet: &FramePacket,
    ) -> Result<(), String> {
        let Some(frame) = packet.battle_in else {
            if let Some(pass) = self.battle_in_pass.as_mut() {
                pass.clear();
            }
            self.battle_capture_ready = None;
            return Ok(());
        };
        let pass = self
            .battle_in_pass
            .as_mut()
            .ok_or("battle-entry GPU owner was not prepared")?;
        let target = self
            .view
            .as_ref()
            .ok_or("battle-entry scene target is absent")?
            .resolved_view();
        if pass.frozen != Some(frame.id) {
            if !frame.capture_pending {
                return Err(
                    "battle-entry frame was released without its retained outgoing capture".into(),
                );
            }
            pass.capture(&render.device, &render.queue, target, frame.id);
            self.staged_battle_in_media = None;
        }
        if frame.capture_pending {
            self.battle_capture_ready = Some(frame.id);
            pass.copy_feedback(&render.device, &render.queue, target)?;
        } else {
            pass.draw(&render.device, &render.queue, target, frame)?;
        }
        Ok(())
    }

    /// Persist the captured outgoing picture. None means no dissolve image
    /// has been captured, so a save coordinator must wait when the engine says
    /// an active transition still needs one.
    pub(crate) fn export_dissolve_media(
        &self,
        render: &RenderState,
    ) -> Result<Option<DissolveMediaState>, String> {
        let Some(pass) = self.dissolve_pass.as_ref() else {
            return Ok(None);
        };
        let Some(frozen_frame) = pass.frozen else {
            return Ok(None);
        };
        Ok(Some(DissolveMediaState {
            schema: DissolveMediaState::SCHEMA,
            frozen_frame,
            capture_ready: self.dissolve_capture_ready,
            rgba: pass.export_rgba(&render.device, &render.queue)?,
        }))
    }

    /// Install a saved captured image before the replayed transition is
    /// allowed to present. No outgoing scene is reconstructed or recaptured.
    pub(crate) fn import_dissolve_media(
        &mut self,
        render: &RenderState,
        state: Option<&DissolveMediaState>,
    ) -> Result<(), String> {
        let Some(state) = state else {
            self.dissolve_pass = None;
            self.dissolve_capture_ready = None;
            self.staged_dissolve_media = None;
            return Ok(());
        };
        state.validate()?;

        self.staged_dissolve_media = Some(state.clone());
        self.dissolve_pass = None;
        self.dissolve_capture_ready = None;
        let _ = render;
        Ok(())
    }

    /// Native fatal-battle Reset(1), not a new source or a user restart. The
    /// next title Run retains the actual previous Draw/Copy/CPP owners. Its
    /// launch must carry the next CPU MainLoop serial, and must not publish a
    /// second tick-zero picture for the already consumed reset boundary.
    pub(crate) fn retire_for_native_reset(
        &mut self,
        render: Option<&RenderState>,
    ) -> Result<(), String> {
        if self.native_video.is_some() {
            self.drain_native(render.ok_or("native reset requires its active GPU executor")?)?;
        }
        self.reset_measurements();
        self.native_reset_pending = true;
        Ok(())
    }

    pub fn retire(&mut self, render: Option<&RenderState>) {
        self.native_reset_pending = false;
        if let Some(gpu) = self.native_gpu.take()
            && let Some(render) = render
        {
            gpu.retire(render);
        }
        if let Some(pass) = self.host_aa.take()
            && let Some(render) = render
        {
            pass.retire(render);
        }
        self.host_aa_draw = None;
        self.native_video = None;
        self.native_prepared = None;
        self.native_waiting = None;
        self.native_receipt = None;
        self.native_pending_copies.clear();
        self.staged_persistence_media = None;
        self.staged_persistence_pass = None;
        self.persistence_draw = None;
        self.dissolve_pass = None;
        self.dissolve_capture_ready = None;
        self.battle_in_pass = None;
        self.battle_capture_ready = None;
        if let (Some(render), Some(texture)) = (render, self.texture.take()) {
            render.renderer.write().free_texture(&texture);
        }
        if let Some(snapshots) = self.snapshots.take()
            && let Some(render) = render
        {
            let mut renderer = render.renderer.write();
            for snapshot in snapshots {
                renderer.free_texture(&snapshot.id);
            }
        }
        // `AheadPacket` is a recycling guard. Dropping it here returns its
        // frame-buffer set even when the runtime disappeared before another
        // sync could restore the packet to its mailbox.
        self.staged = None;
        self.display_snapshot = 0;
        self.texture = None;
        self.pending_picture = None;
        self.uploaded_tick = None;
        self.uploaded_native_camera = false;
        self.failed_picture = None;
        if self.view.take().is_some() {
            self.retired_layouts = self.retired_layouts.saturating_add(1);
        }
        // The shadow plan names the retired scene's casters, so it is released
        // with the geometry it was prepared against and never outlives it.
        self.shadows = None;
        self.reported_map_shadows = None;
        self.layout = None;
        self.content = None;
        // The pages are pinned only for as long as the content built from them
        // is uploaded. Retiring the scene is exactly when that stops.
        self.uploaded_pages.clear();
        self.uploaded_packages.clear();
        self.uploaded_map = None;
        self.uploaded_map_hidden.clear();
        self.last_rewrite = None;
        // The 2-D pass owns pipelines and uploaded overlay textures, so it is
        // released at the same named point as the scene rather than kept alive
        // across a session it no longer belongs to.
        self.overlay_pass = None;
        self.state = PresentationState::Idle;
        self.label.clear();
    }

    fn ensure_display_snapshots(&mut self, render: &RenderState) -> Result<(), String> {
        if self.snapshots.is_some() {
            return Ok(());
        }
        let view = self
            .view
            .as_ref()
            .ok_or_else(|| "no resolved picture exists to seed GPU lookahead".to_owned())?;
        let size = [view.target.width, view.target.height];
        let first = DisplaySnapshot::new(render, size, 0);
        let second = DisplaySnapshot::new(render, size, 1);
        // Preserve the exact picture currently referenced by the egui mesh
        // before the mutable GeometryView target is overwritten by lookahead.
        // Queue order places this copy ahead of the future picture's submits.
        view.copy_resolved_to(&render.device, &render.queue, &first.texture);
        self.snapshots = Some([first, second]);
        self.display_snapshot = 0;
        Ok(())
    }

    fn copy_work_to_snapshot(
        &mut self,
        render: &RenderState,
        snapshot: usize,
    ) -> Result<(), String> {
        let view = self
            .view
            .as_ref()
            .ok_or_else(|| "the lookahead work target was retired".to_owned())?;
        let target = self
            .snapshots
            .as_mut()
            .and_then(|snapshots| snapshots.get_mut(snapshot))
            .ok_or_else(|| "the lookahead display snapshot was retired".to_owned())?;
        // A Resolution or Anti-Aliasing change rebuilds the work target at a
        // new size. The inactive snapshot is replaced at that size before the
        // copy; the displayed one keeps its picture until its own turn.
        let size = [view.target.width, view.target.height];
        if [target.texture.width(), target.texture.height()] != size {
            let replacement = DisplaySnapshot::new(render, size, snapshot);
            render.renderer.write().free_texture(&target.id);
            *target = replacement;
        }
        view.copy_resolved_to(&render.device, &render.queue, &target.texture);
        Ok(())
    }

    fn current_map_shadow_report(&self) -> Option<(usize, usize, (usize, usize))> {
        self.shadows.as_ref().map(|shadows| {
            (
                shadows.plan.draws.len(),
                shadows.plan.selected,
                shadows.attached_groups,
            )
        })
    }

    fn trace_ahead(&mut self, action: &str, tick: u64, detail: &str) {
        const MAX_AHEAD_TRACE_ROWS: u64 = 2_048;
        if self.ahead_trace_rows < MAX_AHEAD_TRACE_ROWS {
            eprintln!("GPUAHEAD {action} tick={tick} {detail}");
            self.ahead_trace_rows = self.ahead_trace_rows.saturating_add(1);
        }
    }

    /// Submit one immediate successor into the mutable work target and copy it
    /// to the inactive display snapshot. No packet metadata is exposed and no
    /// presentation counter advances until [`Self::promote_ahead`] rechecks
    /// the canonical audio gate.
    pub fn stage_ahead(&mut self, render: &RenderState, slot: &PacketSlot) -> bool {
        if self.native_video.is_some() || slot.native_fifo() {
            return false;
        }
        if self.staged.is_some() {
            if self.staged_readiness(slot).is_some_and(|readiness| {
                matches!(readiness, AheadReadiness::Restore | AheadReadiness::Discard)
            }) {
                self.cancel_ahead(slot);
            } else {
                return false;
            }
        }
        if self.pending_picture.is_some() || self.runtime_reset_pending || self.capture.is_some() {
            return false;
        }
        let Some(last) = self
            .counters
            .last_tick()
            .and_then(|tick| u64::try_from(tick).ok())
        else {
            return false;
        };
        let Some(ahead) = slot.take_next_for_stage(Some((self.epoch, lycoris_core::Tick(last))))
        else {
            return false;
        };
        let Some(packet) = ahead.packet() else {
            return false;
        };
        let tick = packet.tick.0;
        if !self.overlay_dependencies_ready(packet) {
            slot.restore_ahead(ahead);
            return false;
        }

        if packet.dissolve.is_some() || packet.global_visual.source_qualified_persistence() {
            slot.restore_ahead(ahead);
            return false;
        }
        if let Err(message) = self.ensure_display_snapshots(render) {
            self.trace_ahead("restore", tick, &format!("reason={message:?}"));
            slot.restore_ahead(ahead);
            return false;
        }
        let started = Instant::now();
        let before = DeferredPresentation::capture(self);
        // Presenter captures read the mutable work target. Lookahead must not
        // consume or write one before this packet is canonically promoted.
        let capture = self.capture.take();
        let capture_after_epoch = self.capture_after_epoch.take();
        let outcome = self.submit(render, packet);
        self.capture = capture;
        self.capture_after_epoch = capture_after_epoch;
        let inactive = 1 - self.display_snapshot;
        let drawn = matches!(&outcome, Ok(Submission::Drawn));
        let copy_error = if drawn {
            self.copy_work_to_snapshot(render, inactive).err()
        } else {
            None
        };
        if !drawn || copy_error.is_some() {
            before.apply(self);
            let detail = match (outcome, copy_error) {
                (_, Some(message)) => format!("copy_error={message:?}"),
                (Ok(value), None) => format!("outcome={value:?}"),
                (Err(message), None) => format!("error={message:?}"),
            };
            self.trace_ahead("restore", tick, &detail);
            slot.restore_ahead(ahead);
            return false;
        }
        let deferred = DeferredPresentation::capture(self);
        before.apply(self);
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        self.staged = Some(StagedPicture {
            ahead,
            snapshot: inactive,
            deferred,
            submission_ms: elapsed,
            completed_at: Instant::now(),
        });
        self.trace_ahead("stage-submit", tick, &format!("submit_ms={elapsed:.3}"));
        true
    }

    /// Promote a previously submitted picture only when the same mailbox gate
    /// that owns ordinary collection says it is due.
    pub fn promote_ahead(&mut self, render: &RenderState, slot: &PacketSlot) -> bool {
        let Some(readiness) = self.staged_readiness(slot) else {
            return false;
        };
        match readiness {
            AheadReadiness::Waiting => return false,
            AheadReadiness::Restore => {
                if let Some(staged) = self.staged.take() {
                    if let Some(tick) = staged.ahead.packet().map(|packet| packet.tick.0) {
                        self.trace_ahead("restore", tick, "reason=transport");
                    }
                    slot.restore_ahead(staged.ahead);
                }
                return false;
            }
            AheadReadiness::Discard => {
                if let Some(staged) = self.staged.take() {
                    if let Some(tick) = staged.ahead.packet().map(|packet| packet.tick.0) {
                        self.trace_ahead("discard", tick, "reason=epoch");
                    }
                    // AheadPacket's guard returns the lease to its originating
                    // runtime, which may differ from this current slot.
                    drop(staged);
                }
                return false;
            }
            AheadReadiness::Due => {}
        }
        let Some(staged) = self.staged.take() else {
            return false;
        };
        let StagedPicture {
            ahead,
            snapshot,
            deferred,
            submission_ms,
            completed_at,
        } = staged;
        let Some(packet) = ahead.packet() else {
            return false;
        };
        let tick = packet.tick.0;
        if let Err(message) = self.accept_host_aa_picture(render, packet, Some(snapshot)) {
            self.failed_picture = Some((tick, message.clone()));
            self.state = PresentationState::Failed { message };
            return false;
        }
        let lead_ms = completed_at.elapsed().as_secs_f64() * 1000.0;
        deferred.apply(self);
        self.observe(packet);
        self.reported_map_shadows = self.current_map_shadow_report();
        self.display_snapshot = snapshot;
        self.uploaded_tick = Some(tick);
        self.uploaded_native_camera = published_game_camera(packet).is_some();
        crate::metrics::cadence_probe::preparation("picture_upload", || {
            format!(
                "{},{},{},{:.3},{:.3}",
                packet.epoch,
                tick,
                packet.map.as_ref().map_or(-1i64, |map| i64::from(map.map)),
                packet.preparation_ms,
                submission_ms
            )
        });
        self.pending_picture = Some(PendingPicture {
            tick,
            preparation_ms: packet.preparation_ms,
            submission_ms: Some(submission_ms),
        });
        self.state = if packet.buffering != 0 {
            PresentationState::Buffering {
                reason: format!(
                    "{} of {} placements are still loading; the picture is submitted without them",
                    packet.buffering,
                    packet.placements.len()
                ),
            }
        } else {
            PresentationState::Presenting {
                tick,
                placements: packet.placements.len(),
            }
        };
        self.timings.record(Stage::UploadSubmit, submission_ms);
        self.capture_tick(render, packet.epoch, tick);
        for diagnostic in &packet.diagnostics {
            self.note(diagnostic.clone());
        }
        drop(ahead);
        self.trace_ahead(
            "promote",
            tick,
            &format!("lead_since_submit_ms={lead_ms:.3}"),
        );
        true
    }

    /// Return a still-current staged packet to ordinary collection. A stale
    /// epoch is discarded; dropping the guard remains an exact recycle fallback.
    pub fn cancel_ahead(&mut self, slot: &PacketSlot) {
        let Some(staged) = self.staged.take() else {
            return;
        };
        let tick = staged.ahead.packet().map(|packet| packet.tick.0);
        if matches!(slot.ahead_readiness(&staged.ahead), AheadReadiness::Discard) {
            if let Some(tick) = tick {
                self.trace_ahead("discard", tick, "reason=cancelled-epoch");
            }
            drop(staged);
        } else {
            if let Some(tick) = tick {
                self.trace_ahead("restore", tick, "reason=cancelled");
            }
            slot.restore_ahead(staged.ahead);
        }
    }

    fn take_for_presentation(&mut self, slot: &PacketSlot) -> Option<FramePacket> {
        self.native_waiting
            .take()
            .and_then(|mut owner| owner.packet.take())
            .or_else(|| slot.take())
    }

    fn wait_for_overlay(&mut self, slot: &PacketSlot, packet: FramePacket) {
        self.state = PresentationState::Buffering {
            reason: "Preparing map-name text for the exact picture".to_owned(),
        };
        if packet.ordered_presentation || packet.global_visual.source_qualified_video() {
            // Re-publishing appends behind an already queued successor. Keep
            // the selected predecessor and its original recycling guard until
            // its inputs arrive, without adding a queue position or frame set.
            self.native_waiting = Some(crate::playback::RetainedPicture::new(
                packet,
                std::sync::Arc::clone(slot.sets()),
            ));
        } else if let Some(packet) = slot.publish(packet, Instant::now()) {
            slot.sets().release(packet);
        }
    }

    /// Collect the next prepared picture and submit its offscreen image.
    ///
    /// Returns true for a submitted/buffering packet. Window presentation is
    /// accounted separately by `mark_painted` after the actual frame is painted.
    pub fn present(&mut self, render: &RenderState, slot: &PacketSlot, epoch: u64) -> bool {
        self.enter_epoch(epoch, Some(render));
        if (self.native_waiting.is_some() || slot.native_fifo())
            && let Some((_, message)) = &self.failed_picture
        {
            self.state = PresentationState::Failed {
                message: message.clone(),
            };
            return false;
        }
        let Some(packet) = self.take_for_presentation(slot) else {
            probe("empty", -1, None);
            return false;
        };
        if packet.epoch != self.epoch {
            self.stale_packets = self.stale_packets.saturating_add(1);
            let tick = packet.tick.0 as i64;
            slot.sets().release(packet);
            probe("stale", tick, None);
            return false;
        }
        if !self.overlay_dependencies_ready(&packet) {
            self.wait_for_overlay(slot, packet);
            return false;
        }
        if packet.global_visual.source_qualified_video() {
            let tick = packet.tick.0;
            match self.present_native(render, slot, packet) {
                Ok(()) => return true,
                Err(message) => {
                    self.note(format!(
                        "native AA presentation failed at tick {tick}: {message}"
                    ));
                    self.failed_picture = Some((tick, message.clone()));
                    self.state = PresentationState::Failed { message };
                    return false;
                }
            }
        }
        self.observe(&packet);
        let started = Instant::now();
        let mut outcome = (|| {
            // The work target can already contain a new scene when a required
            // overlay refuses. Pin the preceding committed display before
            // that target is rewritten; only a complete draw can replace it.
            if self.overlay_enabled
                && packet.overlay.message.is_some()
                && self.uploaded_tick.is_some()
            {
                self.ensure_display_snapshots(render)?;
            }
            self.submit(render, &packet)
        })();
        // Validate/copy the complete raw work image before committing temporal
        // history. A refused snapshot must leave the previous host output intact.
        let mut copied_snapshot = None;
        if matches!(&outcome, Ok(Submission::Drawn)) && self.snapshots.is_some() {
            let inactive = 1 - self.display_snapshot;
            match self.copy_work_to_snapshot(render, inactive) {
                Ok(()) => copied_snapshot = Some(inactive),
                Err(message) => outcome = Err(message),
            }
        }
        if matches!(&outcome, Ok(Submission::Drawn))
            && let Err(message) = self.accept_host_aa_picture(render, &packet, None)
        {
            outcome = Err(message);
        }
        if matches!(&outcome, Ok(Submission::Drawn))
            && let Some(snapshot) = copied_snapshot
        {
            self.display_snapshot = snapshot;
        }
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        self.timings.record(Stage::UploadSubmit, elapsed);
        // The picture-preparation stage is owned and sampled by the picture
        // worker, whose reservoir covers every picture it prepared — including
        // ones that were superseded before collection. Recording it again here
        // would count the presented subset twice and shift the p95.
        let tick = packet.tick.0;
        self.failed_picture = None;
        match outcome {
            Ok(Submission::Refused) => {
                self.unrendered = self.unrendered.saturating_add(1);
                let message = format!(
                    "layout {} was refused earlier; tick {tick} rendered nothing",
                    packet.layout
                );
                self.failed_picture = Some((tick, message.clone()));
                self.state = PresentationState::Failed { message };
            }
            Ok(Submission::Drawn | Submission::Buffering) => {
                if matches!(outcome, Ok(Submission::Drawn)) {
                    self.reported_map_shadows = self.current_map_shadow_report();
                    self.uploaded_tick = Some(tick);
                    self.uploaded_native_camera = published_game_camera(&packet).is_some();
                    if packet.global_visual.source_qualified_host_aa() {
                        self.capture_tick(render, packet.epoch, tick);
                    }
                    crate::metrics::cadence_probe::preparation("picture_upload", || {
                        format!(
                            "{},{},{},{:.3},{:.3}",
                            packet.epoch,
                            tick,
                            packet.map.as_ref().map_or(-1i64, |map| i64::from(map.map)),
                            packet.preparation_ms,
                            elapsed
                        )
                    });
                    self.pending_picture = Some(PendingPicture {
                        tick,
                        preparation_ms: packet.preparation_ms,
                        submission_ms: Some(elapsed),
                    });
                }
                self.state = if packet.buffering != 0 {
                    PresentationState::Buffering {
                        reason: format!(
                            "{} of {} placements are still loading; the picture is submitted \
                             without them",
                            packet.buffering,
                            packet.placements.len()
                        ),
                    }
                } else {
                    PresentationState::Presenting {
                        tick,
                        placements: packet.placements.len(),
                    }
                };
            }
            Err(message) => {
                // The failure also goes into the notes, so a run report states
                // why a layout was refused instead of only showing the upload
                // count stop rising.
                self.note(format!(
                    "presentation.failed: tick {} layout {}: {message}",
                    packet.tick.0, packet.layout
                ));
                self.failed_picture = Some((tick, message.clone()));
                self.state = PresentationState::Failed { message };
            }
        }
        for diagnostic in &packet.diagnostics {
            self.note(diagnostic.clone());
        }
        slot.sets().release(packet);
        matches!(self.state, PresentationState::Presenting { .. })
            || matches!(self.state, PresentationState::Buffering { .. })
    }

    /// The same collection, counting and interval accounting with no device.
    ///
    /// The headless `--play` path has no swap chain, so "presentation" is the
    /// packet transition itself. Everything a report reads — the four tick-tagged
    /// counters, the redraw counter, the interval samples and the joined window
    /// — is produced by the **same** code as the windowed path, so the two
    /// cannot report different numbers for the same events. Only
    /// [`Stage::UploadSubmit`] is absent, and an unmeasured stage never passes
    /// a budget.
    pub fn present_headless(&mut self, slot: &PacketSlot, epoch: u64) -> Option<u64> {
        self.enter_epoch(epoch, None);
        // A poll that finds nothing is **not** a redraw: no frame was painted.
        // Counting one here would inflate the redraw figure with the driver
        // loop's own polling rate, which is exactly the kind of measurement
        // artefact `validation-tools-audit.md` finding 2 warns about.
        let packet = slot.take()?;
        if packet.epoch != self.epoch {
            self.stale_packets = self.stale_packets.saturating_add(1);
            slot.sets().release(packet);
            return None;
        }
        // The picture-preparation stage is owned and sampled by the picture
        // worker, whose reservoir covers every picture it prepared — including
        // ones that were superseded before collection. Recording it again here
        // would count the presented subset twice and shift the p95.
        self.observe(&packet);
        let tick = packet.tick.0;
        self.record_picture(PendingPicture {
            tick,
            preparation_ms: packet.preparation_ms,
            submission_ms: None,
        });
        self.state = if packet.buffering != 0 {
            PresentationState::Buffering {
                reason: format!(
                    "{} of {} placements are still loading",
                    packet.buffering,
                    packet.placements.len()
                ),
            }
        } else {
            PresentationState::Presenting {
                tick,
                placements: packet.placements.len(),
            }
        };
        for diagnostic in &packet.diagnostics {
            self.note(diagnostic.clone());
        }
        slot.sets().release(packet);
        Some(tick)
    }

    /// Record the camera, message and placement facts of one packet.
    /// Reporting only: nothing here decides what is drawn.
    fn observe(&mut self, packet: &FramePacket) {
        self.pictures = self.pictures.saturating_add(1);
        if packet.layout_reused {
            self.layout_reuses = self.layout_reuses.saturating_add(1);
        }
        match &packet.map {
            Some(map) => {
                self.map_pictures = self.map_pictures.saturating_add(1);
                self.map = Some(format!(
                    "map {} (disk {}, {}) · {} draw items · receiver {} · {} node(s) hidden by the \
                     entry script · {}{}",
                    map.map,
                    map.disk,
                    map.address,
                    map.items,
                    map.receiver,
                    map.hidden_by_script,
                    match map.animation_frame {
                        Some(frame) => format!("map animation frame {frame}"),
                        None => "no map animation frame".to_owned(),
                    },
                    map.transition.map_or(String::new(), |target| format!(
                        " · drawn during a transition to map {target}"
                    )),
                ));
            }
            None => self.mapless_pictures = self.mapless_pictures.saturating_add(1),
        }
        self.last_actors = (
            packet
                .placements
                .iter()
                .filter(|placement| placement.package.is_some() && placement.visible)
                .count(),
            packet.placements.len(),
        );
        self.last_camera = Some(match (&packet.camera.frame, self.camera_mode) {
            (Some(_), CameraMode::Script) => format!(
                "script camera · fov {:.4} · widescreen {} · selector {}",
                packet.camera.fov,
                packet.camera.widescreen,
                packet
                    .camera
                    .selected
                    .map_or("none".to_owned(), |value| value.to_string()),
            ),
            (Some(_), CameraMode::Free) => "free camera (a script camera was published)".to_owned(),
            (None, _) => "free camera (this Run published no CameraFrame)".to_owned(),
        });
        self.last_message = packet.overlay.message.as_ref().map(|message| {
            format!(
                "window {} · packet {} · revealed {}/{} · waiting {} · portraits {}",
                if message.window_open() {
                    "open"
                } else {
                    "closed"
                },
                message.packet,
                message.revealed,
                message.total,
                message.waiting,
                message.portraits.len(),
            )
        });
    }

    /// Upload what changed and submit the colour pass.
    fn submit(&mut self, render: &RenderState, packet: &FramePacket) -> Result<Submission, String> {
        let _alpha_input_context = crate::scene_pass::alpha_probe::picture_context(
            packet.epoch,
            packet.tick.0,
            packet.map.as_ref().map_or(-1, |map| i64::from(map.map)),
        );
        static UPLOAD_PROBE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let probe = (*UPLOAD_PROBE.get_or_init(|| {
            std::env::var_os("LYCORIS_UPLOAD_PROBE").is_some_and(|value| value == "1")
        }))
        .then(Instant::now);
        let resolved: Vec<&crate::playback::ScenePlacement> = packet
            .placements
            .iter()
            .filter(|placement| placement.package.is_some() && placement.visible)
            .collect();
        // Absence of geometry is a valid picture (including the first Run).
        // Missing requested assets remain buffering; a prepared empty picture
        // submits the existing no-map black clear and its normal overlay.
        if resolved.is_empty() && packet.map.is_none() && empty_picture_is_pending(packet) {
            self.state = PresentationState::Buffering {
                reason: if packet.placements.is_empty() {
                    "the snapshot published no live actor and no map".to_owned()
                } else {
                    format!(
                        "none of the {} published actors has a visible, loaded package yet, and \
                         no map scene is prepared",
                        packet.placements.len()
                    )
                },
            };
            return Ok(Submission::Buffering);
        }
        if resolved.is_empty() && packet.map.is_none() {
            self.note("playback.clear-only: selected picture has no visible geometry; using the existing no-map opaque-black renderer clear".to_owned());
        }
        if self.refused_layout == Some(packet.layout) {
            return Ok(Submission::Refused);
        }
        // Topology first: a new layout generation always replaces the uploaded
        // scene. Then the content — the composed placements and the published
        // poses — which replaces it only under `PerTick`, because an upload is
        // a whole `ScenePass` build (see `PoseUploadPolicy`).
        // Camera visibility changes only the draw selection for ordinary map
        // meshes. Authored hides, and visibility for maps with capture filters
        // or shadow casters, still participate in the uploaded layout.
        let map_hidden = map_geometry_hidden_nodes(packet);
        // Camp and transition clear pictures have no geometry. Keep the last
        // bounded scene resident while drawing their actual empty background,
        // so returning to the field does not decode/upload its assets again.
        let focus_filter = self.depth_of_field_enabled
            && crate::dof_pass::enabled_by_environment()
            && self.camera_mode == CameraMode::Script
            && packet.camera.frame.is_some()
            && packet.camera.focus.active();
        let clear_only = clear_only_picture(packet, resolved.is_empty(), focus_filter);
        let target_changed = self
            .view
            .as_ref()
            .is_some_and(|view| view.target != picture_target(&packet.global_visual));
        let layout_changed = self.view.is_none()
            || (!clear_only
                && (self.layout != Some(packet.layout)
                    || self.uploaded_map_hidden != map_hidden
                    || target_changed));
        let content_changed = self.content != Some(packet.content);
        let content_upload = !clear_only
            && !layout_changed
            && content_changed
            && self.pose_upload == PoseUploadPolicy::PerTick;
        if !clear_only && !layout_changed && content_changed && !content_upload {
            self.stale_content = self.stale_content.saturating_add(1);
        }
        // A content upload is a **rewrite** first: the changed placements' posed
        // vertex data goes back into the buffers they already occupy, and the
        // shader module, the pipelines, the material library and the paint
        // order stay where they are. The pass refuses only when the composed
        // package list is not the uploaded one — a visibility change that added
        // or removed a drawable placement inside one layout generation — and
        // that falls back to a full rebuild rather than drawing a stale scene.
        let mut rewritten = false;
        // Install the sample before a possible content rewrite: enabled/always
        // decide which rebuilt vertices carry FLAG_FOGGED.
        if let Some(view) = self.view.as_mut() {
            view.set_fog(packet.map.as_ref().and_then(|map| map.fog));
        }
        if content_upload && !layout_changed {
            let (packages, live) = compose_scene(packet, &resolved);
            let lights = packet
                .map
                .as_ref()
                .and_then(crate::playback::MapPlacement::lights);
            let outcome = self.view.as_mut().map(|view| {
                view.rewrite_scene_content(
                    &render.device,
                    &render.queue,
                    &packages,
                    &live,
                    lights,
                    Some(&packet.prepared_scene),
                )
            });
            match outcome {
                Some(Ok(stats)) => {
                    self.record_rewrite(stats);
                    self.pin_pages(&resolved);
                    self.uploaded_map = packet
                        .map
                        .as_ref()
                        .map(|map| std::sync::Arc::clone(&map.scene));
                    rewritten = true;
                }
                Some(Err(error)) => {
                    self.rewrite.refused = self.rewrite.refused.saturating_add(1);
                    self.note(format!(
                        "playback.content-rewrite-refused: {error}; the picture is rebuilt instead \
                         of drawn with the previous tick's geometry"
                    ));
                }
                None => {}
            }
        }
        if (layout_changed || (content_upload && !rewritten))
            && let Err(error) = self.rebuild(render, &resolved, packet)
        {
            self.refused_layout = Some(packet.layout);
            self.refused_rebuilds = self.refused_rebuilds.saturating_add(1);
            // A lookahead attempt can fail before ordinary collection. Keep
            // its first cause observable even if only Refused reaches present.
            eprintln!(
                "presentation.failed: tick {} layout {}: {error}",
                packet.tick.0, packet.layout
            );
            for diagnostic in &packet.diagnostics {
                if diagnostic.starts_with("picture geometry preparation failed:") {
                    eprintln!("presentation.failed: tick {}: {diagnostic}", packet.tick.0);
                }
            }
            return Err(error);
        }
        if layout_changed || content_upload {
            self.layout = Some(packet.layout);
            self.content = Some(packet.content);
            self.uploaded_map_hidden = map_hidden.to_vec();
            if content_upload {
                self.content_uploads = self.content_uploads.saturating_add(1);
            }
        }
        if let Some(view) = self.view.as_mut() {
            let hidden = if packet
                .map
                .as_ref()
                .is_some_and(|map| map.scene.prepared.retain_camera_visibility)
            {
                map_hidden_nodes(packet)
            } else {
                &[]
            };
            view.set_package_visibility(crate::map_view::MAP_MODEL_INDEX, hidden);
        }
        let content_done = probe.map(|_| Instant::now());
        // The camera is resolved before the view is borrowed, because refusing
        // a frame is a note and a note is a mutable borrow of `self`.
        let mut camera_note: Option<String> = None;
        let game_camera = match (self.camera_mode, packet.camera.frame.as_ref()) {
            (CameraMode::Script, Some(frame)) => {
                let basis = lycoris_assets::camera::CameraProjectionState::background_defaults(
                    CDB_WIDTH, CDB_HEIGHT,
                );
                match lycoris_render::view::camera_from_frame(&basis, frame) {
                    Ok(camera) => Some(camera),
                    Err(error) => {
                        camera_note = Some(format!(
                            "camera.frame-refused: the published CameraFrame could not be turned \
                             into a GameCamera ({error}); this picture is drawn from the free \
                             camera instead of an invented projection"
                        ));
                        None
                    }
                }
            }
            (CameraMode::Script, None) => {
                camera_note = Some(
                    "camera.script-unpublished: this Run produced no CameraFrame, so the picture \
                     is drawn from the free camera. The published position/target/fov triple is \
                     not promoted into a projection."
                        .to_owned(),
                );
                None
            }
            (CameraMode::Free, _) => None,
        };
        if let Some(note) = camera_note {
            self.note(note);
        }

        if let Some(map) = packet
            .map
            .as_ref()
            .filter(|map| self.map_shadows_enabled && map.display_visible)
        {
            let uploaded = layout_changed || content_upload;
            let stale = self
                .shadows
                .as_ref()
                .is_none_or(|shadows| shadows.camera_dependent);
            if uploaded || stale {
                let outcome = self.view.as_ref().map(|view| {
                    (
                        view.scene().shadows.len(),
                        crate::map_view::prepare_shadows(
                            &map.scene.prepared,
                            view.scene(),
                            map.lights(),
                            game_camera.as_ref(),
                        ),
                    )
                });
                match outcome {
                    Some((casters, Ok(shadows))) => {
                        if uploaded {
                            // The per-caster branch lines are one per volume and
                            // the same sentence repeats; the report states how
                            // many volumes came from each branch instead of
                            // printing a hundred copies of one.
                            let mut branches: std::collections::BTreeMap<&str, usize> =
                                std::collections::BTreeMap::new();
                            for branch in &shadows.branches {
                                let kind = branch.kind.label();
                                *branches.entry(kind).or_default() += 1;
                            }
                            self.note(format!(
                                "playback.map-shadows: {casters} retained caster(s) from the \
                                 event's characters, {} selected, {} prepared volume(s), {} \
                                 suppressed, {} preserved; {} of {} RLF2 groups attached; \
                                 branches {branches:?}",
                                shadows.plan.selected,
                                shadows.plan.draws.len(),
                                shadows.plan.suppressed,
                                shadows.plan.preserved,
                                shadows.attached_groups.0,
                                shadows.attached_groups.1,
                            ));
                            for diagnostic in &shadows.plan.diagnostics {
                                self.note(format!("playback.map-shadows: {diagnostic}"));
                            }
                        }
                        self.shadows = Some(shadows);
                    }
                    Some((casters, Err(error))) => {
                        self.note(format!(
                            "playback.map-shadows: the map's shadow pass was refused ({error}); \
                             the picture is drawn without shadows and its {casters} retained \
                             caster(s) stay unselected"
                        ));
                        self.shadows = None;
                    }
                    None => {}
                }
            }
        } else {
            self.shadows = None;
        }
        let shadows_done = probe.map(|_| Instant::now());
        let Some(view) = self.view.as_ref() else {
            return Err("no scene is uploaded".to_owned());
        };
        let target = view.target;
        let aspect = lycoris_render::view::frame_aspect(
            self.display,
            lycoris_render::view::Presentation::Display,
            [target.width as f32, target.height as f32],
        );
        // The capture's own placement, and the same function the window's
        // picture widgets read their source rectangle from
        // (`crate::picture_placement`): 3-D, movie and capture cannot drift
        // apart because there is one rule and one call.
        let viewport = if packet.global_visual.source_qualified_video() {
            [0, 0, target.width, target.height]
        } else {
            crate::picture_placement::content_rect(target.width, target.height, aspect)
                .map_err(|error| error.to_string())?
        };

        let (clip, view_rows) = match &game_camera {
            Some(camera) => (
                camera.wgpu_clip().map_err(|error| error.to_string())?,
                *camera.view(),
            ),
            None => crate::inspection_camera::matrices(
                self.free_camera,
                view.scene().center(),
                view.scene().extent(),
            )
            .map_err(|error| error.to_string())?,
        };
        let request = crate::geometry_view::FrameRequest {
            projected: &[],
            clip,
            view: view_rows,
            viewport: Some(viewport),
            background: {
                let mut colour = match &packet.map {
                    Some(map) => match map.environment_colour {
                        Some(word) => crate::map_view::clear_colour(
                            lycoris_render::map_scene::BackgroundColour {
                                rgb: [
                                    (word & 0xFF) as u8,
                                    ((word >> 8) & 0xFF) as u8,
                                    ((word >> 16) & 0xFF) as u8,
                                ],
                            },
                        ),
                        None => {
                            crate::map_view::clear_colour(map.scene.prepared.controls.background)
                        }
                    },
                    None => wgpu::Color {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 1.0,
                    },
                };
                // USA273FEC..27401C supplies map alpha0x80 independently of
                // authored RGB; MainLoop2B5CE8 initializes no-map alpha0x81.
                // CPersistence reads that byte in its destination-alpha test.
                if packet.global_visual.source_qualified_persistence() {
                    colour.a = if packet.map.is_some() { 128.0 } else { 129.0 } / 255.0;
                }
                colour
            },
            shadows: &[],
            // The near-plane policy and the depth key's eye come from the
            // game camera when there is one; the inspection orbit has
            // neither, and passing it would claim a policy it does not have.
            camera: game_camera.as_ref(),

            focus: (self.depth_of_field_enabled
                && crate::dof_pass::enabled_by_environment()
                && game_camera.is_some())
            .then_some(packet.camera.focus),
            shadow_clip: None,
        };

        view.set_myopia(packet.myopia);
        view.set_mosaics(&packet.mosaics);
        view.set_light_filters(packet.light_filters);
        view.set_lens_flare_axis(packet.camera.focus.focus_distance);
        view.set_persistence(packet.global_visual.persistence);
        let persistence_stamp = crate::native_visual::PreparedStamp {
            tick: packet.tick.0,
            identity: packet.prepared_identity,
        };
        if let Some(staged) = self.staged_persistence_draw.take() {
            staged.validate(packet.tick.0)?;
            if !packet.global_visual.source_qualified_persistence()
                || (staged.prepared.tick == packet.tick.0 && staged.prepared != persistence_stamp)
            {
                // A history saved by another build, or one whose replay
                // reached a different picture, is not this picture's history.
                // Like host AA, the trail starts fresh instead of refusing
                // the restore.
                eprintln!(
                    "load state: restored persistence history does not match this picture; starting the persistence trail fresh"
                );
                self.staged_persistence_pass = None;
            } else {
                // A movie may have held an older scene Draw at this CPU cut. The
                // restore paint uses those exact pixels without recapturing the
                // current scene; a duplicate paint of the cut must do the same.
                self.persistence_draw = Some(persistence_stamp);
                self.staged_persistence_media = Some(staged.pixels);
            }
        }
        if self
            .persistence_draw
            .is_some_and(|prior| prior.tick == packet.tick.0 && prior != persistence_stamp)
        {
            return Err("duplicate persistence Draw changed its prepared identity".into());
        }
        // The full GS scheduler can accept several Draws of one prepared
        // list. Its admission owns advancement; ordinary duplicate refreshes
        // only redraw the already accepted picture.
        view.set_persistence_advance(
            packet.global_visual.source_qualified_video()
                || self.persistence_draw != Some(persistence_stamp),
        );
        if let Some(pass) = self.staged_persistence_pass.take() {
            view.restore_persistence_pass(pass);
        }
        if let Some(staged) = self.staged_persistence_media.as_ref() {
            view.import_persistence_media(&render.device, &render.queue, staged)?;
            self.staged_persistence_media = None;
        }
        view.set_registration_order(
            packet
                .map
                .iter()
                .map(|map| (crate::map_view::MAP_MODEL_INDEX, map.object_registration))
                .chain(
                    packet
                        .placements
                        .iter()
                        .map(|placement| (placement.model_index, placement.object_registration)),
                ),
        );

        let plan = match (&packet.map, self.shadows.as_ref()) {
            (Some(_), Some(shadows)) if !shadows.plan.draws.is_empty() => Some(&shadows.plan),
            _ => None,
        };
        if clear_only {
            view.clear_frame(&render.device, &render.queue, request.background);
        } else {
            match plan {
                Some(plan) => {
                    view.render_scene_shadows_frame(
                        &render.device,
                        &render.queue,
                        &request,
                        plan,
                        crate::map_view::SCENE_COUNTER_SETUP,
                    )
                    .map_err(|error| error.to_string())?;
                    self.shadow_volume_stats = Some(view.shadow_volume_stats());
                }
                None => view
                    .render_frame(&render.device, &render.queue, &request)
                    .map_err(|error| error.to_string())?,
            }
        }
        let scene_done = probe.map(|_| Instant::now());
        if packet.global_visual.source_qualified_persistence() {
            self.persistence_draw = Some(persistence_stamp);
        }

        if request.focus.is_some_and(|state| state.active()) {
            let focus = packet.camera.focus;
            self.note(format!(
                "playback.depth-of-field: camera+0x3E0 {} / +0x3E1 {}, focus +0x244 {:.4}, F +0x250 {:.4}, +0x278 {:.4} over a {:.0}-wide window -> hdr frame filter+0x4C8 {} / +0x4CC {} (camera manager run)",
                u8::from(focus.behind),
                u8::from(focus.front),
                focus.focus_distance,
                focus.f_value,
                focus.scale_x,
                focus.window_width,
                focus.layers_behind(),
                focus.layers_front(),
            ));
        }
        // A restored image is uploaded only when its own native dissolve
        // packet returns. This survives cold-runtime epoch retirement and
        // prevents any preceding target picture from clearing or recapturing
        // the saved outgoing frame.
        if let (Some(frame), Some(staged)) = (packet.dissolve, self.staged_dissolve_media.as_ref())
            && frame.id == staged.frozen_frame
        {
            let pass = self
                .dissolve_pass
                .get_or_insert_with(|| crate::dissolve_pass::DissolvePass::new(&render.device));
            pass.import_rgba(&render.queue, &staged.rgba)?;
            pass.frozen = Some(staged.frozen_frame);
            self.dissolve_capture_ready = staged.capture_ready;
            self.staged_dissolve_media = None;
        }
        // The pending capture packet still owns the outgoing scene. Include
        // its native colour overlays before freezing it: early title skip has
        // completed held black, while later skip has no black overlay.
        self.prepare_battle_in(render, packet)?;
        let capture_new = packet.dissolve.is_some_and(|frame| {
            self.dissolve_pass
                .as_ref()
                .is_none_or(|pass| pass.frozen != Some(frame.id))
        }) || packet.battle_in.is_some_and(|frame| {
            self.battle_in_pass
                .as_ref()
                .is_none_or(|pass| pass.frozen != Some(frame.id))
        });
        if capture_new {
            self.composite_overlay(render, packet, viewport)?;
        }
        // Draw the frozen outgoing picture over the incoming scene.
        if let Some(frame) = packet.dissolve {
            if self.dissolve_pass.is_none() {
                self.dissolve_pass = Some(crate::dissolve_pass::DissolvePass::new(&render.device));
            }
            if let (Some(view), Some(dissolve)) = (self.view.as_ref(), self.dissolve_pass.as_mut())
            {
                if dissolve.frozen != Some(frame.id) {
                    crate::metrics::cadence_probe::record(
                        "dissolve_capture",
                        &format!("{},{},{}", packet.epoch, packet.tick.0, frame.id),
                    );

                    dissolve.capture(&render.device, &render.queue, view.resolved_view());
                    dissolve.frozen = Some(frame.id);
                    // A different native capture supersedes a staged lycostate
                    // image; later runtime epochs must not resurrect it.
                    self.staged_dissolve_media = None;
                }
                if frame.capture_pending {
                    self.dissolve_capture_ready = Some(frame.id);
                } else {
                    dissolve.draw(
                        &render.device,
                        &render.queue,
                        view.resolved_view(),
                        frame.color,
                    );
                }
            }
        } else if let Some(dissolve) = self.dissolve_pass.as_mut() {
            // Keep one bounded allocation and its pipelines between effects,
            // but never reuse the previous effect's frozen image identity.
            dissolve.frozen = None;
        }
        self.composite_battle_in(render, packet)?;
        if !capture_new {
            self.composite_overlay(render, packet, viewport)?;
        }
        let overlay_done = probe.map(|_| Instant::now());
        if !packet.global_visual.source_qualified_aa()
            && let Some(view) = self.view.as_ref()
        {
            view.seal_display_alpha(&render.device, &render.queue);
        }
        let seal_done = probe.map(|_| Instant::now());
        if !packet.global_visual.source_qualified_aa() {
            self.capture_tick(render, packet.epoch, packet.tick.0);
        }
        let capture_done = probe.map(|_| Instant::now());
        if let (
            Some(start),
            Some(content),
            Some(shadows),
            Some(scene),
            Some(overlay),
            Some(seal),
            Some(capture),
        ) = (
            probe,
            content_done,
            shadows_done,
            scene_done,
            overlay_done,
            seal_done,
            capture_done,
        ) {
            eprintln!(
                "UPLOADTIMING tick={} layout={} content_ms={:.6} shadow_prepare_ms={:.6} scene_render_ms={:.6} overlay_ms={:.6} seal_ms={:.6} capture_ms={:.6} draw_submit_ms={:.6}",
                packet.tick.0,
                layout_changed,
                content.duration_since(start).as_secs_f64() * 1000.0,
                shadows.duration_since(content).as_secs_f64() * 1000.0,
                scene.duration_since(shadows).as_secs_f64() * 1000.0,
                overlay.duration_since(scene).as_secs_f64() * 1000.0,
                seal.duration_since(overlay).as_secs_f64() * 1000.0,
                capture.duration_since(seal).as_secs_f64() * 1000.0,
                capture.duration_since(shadows).as_secs_f64() * 1000.0,
            );
        }
        Ok(Submission::Drawn)
    }

    fn composite_debug_text(
        &mut self,
        assets: &crate::live_message::OverlayAssets,
        packet: &FramePacket,
        composed: &mut crate::live_message::PresentedOverlay,
    ) {
        if packet.overlay.debug_text.lines().is_empty() {
            return;
        }
        match crate::debug_text_draw::compose_debug_text(
            &assets.font,
            assets.glyph_raster().as_ref(),
            &packet.overlay.debug_text,
            crate::debug_text_draw::DEBUG_TEXT_FIRST_SEQUENCE,
            self.display,
        ) {
            Ok(debug_text) => {
                if debug_text.glyphs != 0 {
                    // Once per session: a capture's report says the debug
                    // block reached the picture, and with what.
                    self.note_once(
                        "overlay.debug-text",
                        format!(
                            "overlay.debug-text: the flag-8000 debug block's opcode 0x8f text is drawn through text message's own path (first at tick {}) — {}",
                            packet.tick.0,
                            debug_text.summary()
                        ),
                    );
                }
                composed.glyphs += debug_text.glyphs;
                composed.items.extend(debug_text.items);
                composed.images.extend(debug_text.images);
                for diagnostic in debug_text.diagnostics {
                    let code = diagnostic
                        .split_once(']')
                        .map_or(diagnostic.as_str(), |(code, _)| code)
                        .trim_start_matches('[')
                        .to_owned();
                    self.note_once(&code, diagnostic);
                }
            }
            Err(error) => self.note_once(
                "overlay.debug-text-failed",
                format!(
                    "overlay.debug-text-failed: the debug block's text could not be composed \
                     ({error}); the rest of the picture stands and nothing is substituted"
                ),
            ),
        }
    }

    fn composite_overlay(
        &mut self,
        render: &RenderState,
        packet: &FramePacket,
        viewport: [u32; 4],
    ) -> Result<(), String> {
        if !self.overlay_enabled {
            return Ok(());
        }
        let Some(message) = packet.overlay.message.as_ref() else {
            return Ok(());
        };
        let probe = std::env::var("LYCORIS_OVERLAY_PROBE_TICK")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            == Some(packet.tick.0);
        if probe {
            eprintln!(
                "overlay.probe tick={} epoch={} slot={} revealed={} page={} assets={}",
                packet.tick.0,
                packet.epoch,
                message.file_slot,
                message.revealed,
                self.overlay_channel
                    .as_ref()
                    .and_then(|c| c.page_at(packet.epoch, packet.tick.0))
                    .is_some(),
                self.overlay_assets.is_some()
            );
        }
        let published = message.window_open();
        if published {
            self.overlay_open_windows = self.overlay_open_windows.saturating_add(1);
            push_span(&mut self.overlay_window_spans, packet.tick.0);
        }
        let live = self
            .overlay_channel
            .as_ref()
            .and_then(|channel| channel.page_at(packet.epoch, packet.tick.0));
        if published && live.as_ref().is_some_and(|live| live.page.is_some()) {
            self.overlay_pages_drawn = self.overlay_pages_drawn.saturating_add(1);
            push_span(&mut self.overlay_page_spans, packet.tick.0);
        }
        let Some(assets) = self.overlay_assets.clone() else {
            if packet.overlay.battle_windows.is_some() {
                return Err(self.refuse_overlay(
                    "overlay.battle-assets-unavailable",
                    packet.tick.0,
                    std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "battle overlay compositor has no admitted base assets",
                    ),
                ));
            }
            if packet
                .overlay
                .camp_menu
                .as_ref()
                .is_some_and(|menu| menu.active)
            {
                self.require_camp_asset(
                    packet,
                    "overlay.camp-assets-unreadable",
                    "the active Camp's source assets are unavailable",
                )?;
            }
            if published {
                self.note_once(
                    "overlay.assets-absent",
                    "overlay.assets-absent: a message window is open and no overlay assets \
                     were attached to this presenter, so the dialogue line, its name \
                     plate and the colour fades are not composited"
                        .to_owned(),
                );
            }
            return Ok(());
        };
        if packet
            .overlay
            .camp_menu
            .as_ref()
            .is_some_and(|menu| menu.active)
            && message.windows.friend_dictionary.is_some()
            && (assets.friend_dictionary.is_none() || assets.camp_menu.is_none())
        {
            self.require_camp_asset(
                packet,
                "overlay.camp-dictionary-unreadable",
                "source Friends dictionary page or its Camp cursor texture page is unavailable",
            )?;
        }
        let mut composed = match crate::live_message::compose_presented_with_name_asset(
            &assets,
            message,
            live.as_ref().and_then(|live| live.page.as_ref()),
            crate::live_message::PublishedNameAsset {
                character: live.as_ref().and_then(|live| live.name_character),
                simple_packet: live.as_ref().and_then(|live| live.name_packet.as_deref()),
                local_tiles: live.as_ref().and_then(|live| live.local_tiles.as_deref()),
            },
            &packet.overlay.fade,
            self.display,
            self.black_bars,
        ) {
            Ok(composed) => composed,
            Err(error) => {
                return Err(self.refuse_overlay("overlay.compose-failed", packet.tick.0, error));
            }
        };
        if probe {
            eprintln!(
                "overlay.probe items={} glyphs={} diagnostics={:?}",
                composed.items.len(),
                composed.glyphs,
                composed.diagnostics
            );
        }

        self.composite_debug_text(&assets, packet, &mut composed);
        if let Some(frame) = &packet.overlay.battle_windows {
            crate::battle_window_draw::draw(
                &mut composed.items,
                &mut composed.images,
                frame,
                self.display,
            )
            .map_err(|error| {
                self.refuse_overlay("overlay.battle-window-draw-failed", packet.tick.0, error)
            })?;
            if !frame.menus.is_empty() {
                let Some(page) = assets.battle_tactics.as_ref() else {
                    return Err(self.refuse_overlay("overlay.battle-menu-assets-unavailable", packet.tick.0,
                        std::io::Error::new(std::io::ErrorKind::NotFound, "active battle menus require their prepared names, descriptions and face icons")));
                };
                crate::battle_tactics_draw::draw(
                    &mut composed.items,
                    &mut composed.images,
                    frame,
                    page,
                    self.display,
                    &assets.font,
                    assets.glyph_raster().as_ref(),
                    &mut composed.diagnostics,
                )
                .map_err(|error| {
                    self.refuse_overlay("overlay.battle-menu-draw-failed", packet.tick.0, error)
                })?;
            }
            if !frame.results.is_empty() {
                let Some(page) = assets.battle_results.as_ref() else {
                    return Err(self.refuse_overlay("overlay.battle-results-assets-unavailable", packet.tick.0,
                        std::io::Error::new(std::io::ErrorKind::NotFound, "active battle results require their prepared item, weapon and face icons")));
                };
                crate::battle_results_draw::draw(
                    &mut composed.items,
                    &mut composed.images,
                    frame,
                    &frame.results,
                    page,
                    self.display,
                    &assets.font,
                    assets.glyph_raster().as_ref(),
                    &mut composed.diagnostics,
                )
                .map_err(|error| {
                    self.refuse_overlay("overlay.battle-results-draw-failed", packet.tick.0, error)
                })?;
            }
        }
        #[cfg(feature = "step2-debug")]
        if let (Some(frame), Some(font)) = (
            packet.overlay.debug_free_camera.as_ref(),
            assets.debug_font.as_ref(),
        ) {
            let (items, images) = crate::debug_free_camera::compose_hud(font, frame);
            composed.items.extend(items);
            composed.images.extend(images);
        }
        if let Some(sprite) = packet.overlay.in_game_pause {
            if let Some(artwork) = assets.pause.as_ref() {
                match artwork.compose(sprite, 24576) {
                    Ok((item, image)) => {
                        composed.items.push(item);
                        composed.images.push(image);
                    }
                    Err(error) => self.note_once(
                        "overlay.pause-draw-failed",
                        format!("overlay.pause-draw-failed: {error}"),
                    ),
                }
            } else {
                self.note_once(
                    "overlay.pause-artwork-unavailable",
                    "The original pause atlas is unavailable for this source.".to_owned(),
                );
            }
        }
        #[cfg(feature = "step2-debug")]
        if let Some(frame) = packet.overlay.debug_menu.as_ref() {
            match crate::debug_menu::compose(
                &assets.font,
                assets.debug_font.as_ref(),
                frame,
                self.display,
            ) {
                Ok((items, images)) => {
                    composed.items.extend(items);
                    composed.images.extend(images);
                }
                Err(error) => self.note_once(
                    "overlay.debug-menu-draw-failed",
                    format!("overlay.debug-menu-draw-failed: {error}"),
                ),
            }
            if assets.debug_font.is_none() {
                self.note_once(
                    "overlay.debug-font-unavailable",
                    "The original small debug font in disc file4 is unavailable for this source."
                        .to_owned(),
                );
            }
        }
        // Act Work 0x4079B4..0x4079C4 hides every camp window (vt+0x28(0))
        // while the book view exists; only the book draws.
        let book = packet
            .overlay
            .camp_menu
            .as_ref()
            .filter(|menu| menu.active)
            .and_then(|menu| menu.items_book.filter(|book| book.view_present()));
        if let Some(book) = book.as_ref() {
            if let (Some(items_page), Some(textures)) =
                (assets.camp_items.as_ref(), assets.camp_menu.as_ref())
            {
                if let Err(error) = crate::camp_items_draw::draw_book(
                    &mut composed.items,
                    &mut composed.images,
                    items_page,
                    textures,
                    book,
                    self.display,
                    &assets.font,
                    assets.glyph_raster().as_ref(),
                    &mut composed.diagnostics,
                ) {
                    return Err(self.refuse_overlay(
                        "overlay.camp-book-draw-failed",
                        packet.tick.0,
                        error,
                    ));
                }
            } else {
                self.require_camp_asset(
                    packet,
                    "overlay.camp-book-unreadable",
                    "source Items PAF or Camp texture page unavailable",
                )?;
            }
        }
        if let Some(menu) = packet
            .overlay
            .camp_menu
            .as_ref()
            .filter(|menu| menu.active && book.is_none())
        {
            match assets.camp_menu.as_ref() {
                Some(page) => {
                    // A missing required source is noted once; the menu is
                    // still drawn, without the parts that source would draw.
                    if let Err(error) = page
                        .validate_required_sources(menu, packet.overlay.camp_presentation.as_ref())
                    {
                        let code = "overlay.camp-required-source-unreadable";
                        self.note_once(
                            code,
                            format!(
                                "{code}: omitted at tick {}: {error}; the unavailable Camp producer contributes no quad",
                                packet.tick.0
                            ),
                        );
                    }
                    if let Err(error) = crate::camp_menu_draw::draw_full(
                        &mut composed.items,
                        &mut composed.images,
                        page,
                        assets.camp_items.as_ref(),
                        menu,
                        packet.overlay.camp_presentation.as_ref(),
                        self.display,
                        &assets.font,
                        assets.glyph_raster().as_ref(),
                        &mut composed.diagnostics,
                    ) {
                        return Err(self.refuse_overlay(
                            "overlay.camp-menu-draw-failed",
                            packet.tick.0,
                            error,
                        ));
                    }
                }
                None => self.require_camp_asset(
                    packet,
                    "overlay.camp-menu-unreadable",
                    "archive 5 or its source texture pages did not decode",
                )?,
            }
        }
        if let Some(menu) = packet
            .overlay
            .camp_menu
            .as_ref()
            .filter(|menu| menu.active && book.is_none())
        {
            if menu.page == lycoris_engine::world::game_mode::CampPage::Items
                || menu
                    .status_personal
                    .is_some_and(|p| p.equipment.is_some() || p.info.detail.is_some())
                || (menu.page == lycoris_engine::world::game_mode::CampPage::Top
                    && menu.selection == 2)
            {
                if let (Some(items_page), Some(textures)) =
                    (assets.camp_items.as_ref(), assets.camp_menu.as_ref())
                {
                    if let Err(error) = crate::camp_items_draw::draw(
                        &mut composed.items,
                        &mut composed.images,
                        items_page,
                        textures,
                        assets.item_card.as_ref(),
                        menu,
                        self.display,
                        &assets.font,
                        assets.glyph_raster().as_ref(),
                        &mut composed.diagnostics,
                    ) {
                        return Err(self.refuse_overlay(
                            "overlay.camp-items-draw-failed",
                            packet.tick.0,
                            error,
                        ));
                    }
                } else {
                    self.require_camp_asset(
                        packet,
                        "overlay.camp-items-unreadable",
                        "source Items PAF or Camp texture page unavailable",
                    )?;
                }
            }
        }
        if let Some(menu) = packet.overlay.camp_menu.as_ref().filter(|menu| menu.active) {
            if menu.page == lycoris_engine::world::game_mode::CampPage::Link
                || (menu.page == lycoris_engine::world::game_mode::CampPage::Top
                    && menu.selection == 3)
            {
                if let (Some(link), Some(textures)) =
                    (assets.link_camp.as_ref(), assets.camp_menu.as_ref())
                {
                    if let Err(error) = crate::link_camp_draw::draw(
                        &mut composed.items,
                        &mut composed.images,
                        link,
                        textures,
                        assets.item_card.as_ref(),
                        menu,
                        packet.overlay.camp_presentation.as_ref(),
                        self.display,
                        &assets.font,
                        assets.glyph_raster().as_ref(),
                        &mut composed.diagnostics,
                    ) {
                        return Err(self.refuse_overlay(
                            "overlay.camp-link-draw-failed",
                            packet.tick.0,
                            error,
                        ));
                    }
                } else {
                    self.require_camp_asset(
                        packet,
                        "overlay.camp-link-unreadable",
                        "source PAF archive 5 or Camp texture page unavailable",
                    )?;
                }
            }
        }

        if let Some(menu) = packet.overlay.camp_menu.as_ref()
            && menu.active
            && let Some(map) = menu.map
            && let Some(region) = map.region
        {
            match assets.warp_window.as_ref() {
                Some(page) => {
                    let snapshot = lycoris_engine::message::warp::WarpSnapshot {
                        base: None,
                        name_map: None,
                        region,
                        points: Vec::new(),
                        selected_index: u8::MAX,
                        name: None,
                        location_code: map.location_code,
                        cursor: map.cursor_draw_position().map(|position| {
                            position.map(|value| value.round_ties_even() as i32 as i16)
                        }),
                        cursor_orbit: map.cursor_orbit.orbit,
                        covers: map.covers,
                        origin_point: 0,
                        navigable_mask: 0,
                        animation_clock_bits: 0,
                    };
                    let before = composed.items.len();
                    if let Err(error) = crate::warp_window_draw::draw(
                        &mut composed.items,
                        &mut composed.images,
                        page,
                        &snapshot,
                        &mut composed.diagnostics,
                    ) {
                        return Err(self.refuse_overlay(
                            "overlay.map-camp-draw-failed",
                            packet.tick.0,
                            error,
                        ));
                    }
                    if region == 2
                        && let Some(number) = map.floor_number.as_ref()
                        && let Err(error) = crate::warp_window_draw::draw_castle_floor(
                            &mut composed.items,
                            &mut composed.images,
                            page,
                            number,
                            &mut composed.diagnostics,
                        )
                    {
                        return Err(self.refuse_overlay(
                            "overlay.map-camp-castle-floor-failed",
                            packet.tick.0,
                            error,
                        ));
                    }
                    if let Err(error) = crate::warp_window_draw::draw_map_camp_marks(
                        &mut composed.items,
                        &mut composed.images,
                        page,
                        region,
                        &map,
                        &mut composed.diagnostics,
                    ) {
                        return Err(self.refuse_overlay(
                            "overlay.map-camp-marks-failed",
                            packet.tick.0,
                            error,
                        ));
                    }
                    let name = match map.name() {
                        Some(lycoris_engine::world::game_mode::MapName::Field(field)) => assets
                            .map_name_packets
                            .as_ref()
                            .map(|packets| packets.packet(field, 0))
                            .transpose()
                            .map(|asset| {
                                asset
                                    .flatten()
                                    .map(|asset| (asset.packet.to_vec(), asset.local_tiles.clone()))
                            }),
                        Some(lycoris_engine::world::game_mode::MapName::Point(point)) => menu
                            .map_region
                            .as_ref()
                            .map(|names| {
                                lycoris_session_assets::message_asset_from_rmf(
                                    &names.name_rmf,
                                    lycoris_engine::message::warp::name_packet(point),
                                    assets.build,
                                )
                            })
                            .transpose()
                            .map(|asset| {
                                asset
                                    .flatten()
                                    .map(|asset| (asset.packet.to_vec(), asset.local_tiles.clone()))
                            }),
                        None => Ok(None),
                    };
                    match name {
                        Ok(Some((name_packet, tiles))) => {
                            if let Err(error) = crate::warp_window_draw::draw_map_camp_name(
                                &mut composed.items,
                                &mut composed.images,
                                page,
                                region,
                                &name_packet,
                                tiles.as_deref(),
                                &assets.font,
                                assets.glyph_raster().as_ref(),
                                &mut composed.diagnostics,
                            ) {
                                return Err(self.refuse_overlay(
                                    "overlay.map-camp-name-failed",
                                    packet.tick.0,
                                    error,
                                ));
                            }
                        }
                        Ok(None) if map.name().is_some() => self.require_camp_asset(
                            packet,
                            "overlay.map-camp-name-unreadable",
                            "the active Map name's source message packet is unavailable",
                        )?,
                        Ok(None) => {}
                        Err(error) => {
                            return Err(self.refuse_overlay(
                                "overlay.map-camp-name-unreadable",
                                packet.tick.0,
                                error,
                            ));
                        }
                    }
                    crate::camp_dynamic_draw::widen_plane_items(
                        &mut composed.items[before..],
                        self.display,
                    );
                }
                None => self.require_camp_asset(
                    packet,
                    "overlay.map-camp-unreadable",
                    "source PAF5 map artwork is unavailable",
                )?,
            }
        }
        if let Some(menu) = packet.overlay.camp_menu.as_ref()
            && menu.active
            && (menu.ctrl_info.is_some() || menu.ctrl_info_exit.is_some())
        {
            match (assets.camp_items.as_ref(), assets.camp_menu.as_ref()) {
                (Some(items_page), Some(textures)) => {
                    if let Err(error) = crate::camp_items_draw::draw_ctrl_info(
                        &mut composed.items,
                        &mut composed.images,
                        items_page,
                        textures,
                        menu,
                        self.display,
                        &assets.font,
                        assets.glyph_raster().as_ref(),
                        &mut composed.diagnostics,
                    ) {
                        return Err(self.refuse_overlay(
                            "overlay.camp-ctrl-info-draw-failed",
                            packet.tick.0,
                            error,
                        ));
                    }
                }
                _ => self.require_camp_asset(
                    packet,
                    "overlay.camp-ctrl-info-unreadable",
                    "source CtrlInfo PAF or Camp texture page unavailable",
                )?,
            }
        }
        for sprite in &packet.overlay.script_sprites {
            match lycoris_render::script_sprites::compose(
                sprite,
                &mut self.script_texture_cache,
                packet.camera.widescreen,
            ) {
                Ok(Some((item, image))) => {
                    if let Some(image) = image {
                        if !composed.images.iter().any(|other| other.key == image.key) {
                            composed.images.push(image);
                        }
                    }
                    composed.items.push(item);
                }
                Ok(None) => {}
                Err(error) => self.note_once(
                    &format!("script-sprite.draw-{}-{}", sprite.group, sprite.slot),
                    format!("script-sprite draw refused (opcode 0x62 debug): {error}"),
                ),
            }
        }
        lycoris_render::overlay::submission_order(&mut composed.items);
        if composed.items.is_empty() {
            if composed.message_box.is_some() || !composed.windows_open.is_empty() {
                self.last_overlay = Some(format!(
                    "tick {}: no 2-D item drawn · windows {:?}{}",
                    packet.tick.0,
                    composed.windows_open,
                    match composed.message_box {
                        Some((stage, kind, cursor)) => format!(
                            " · message box window stage {stage} kind {kind} cursor {cursor}{}",
                            if composed.window_input_ready {
                                " (waiting for a button)"
                            } else {
                                ""
                            }
                        ),
                        None => String::new(),
                    }
                ));
            }
            for diagnostic in composed.diagnostics {
                let code = diagnostic
                    .split_once(']')
                    .map_or(diagnostic.as_str(), |(code, _)| code)
                    .trim_start_matches('[')
                    .to_owned();
                self.note_once(&code, diagnostic);
            }
            return Ok(());
        }
        if self.overlay_pass.is_none() {
            let started = Instant::now();
            match crate::overlay_pass::OverlayPass::new(&render.device, &render.queue) {
                Ok(pass) => {
                    self.overlay_pass = Some(pass);
                    crate::metrics::cadence_probe::record(
                        "overlay_prepare",
                        &format!(
                            "{},tick{},{:.3}",
                            packet.epoch,
                            packet.tick.0,
                            started.elapsed().as_secs_f64() * 1000.0
                        ),
                    );
                }
                Err(error) => {
                    return Err(self.refuse_overlay("overlay.pass-refused", packet.tick.0, error));
                }
            }
        }
        let (Some(pass), Some(view)) = (self.overlay_pass.as_mut(), self.view.as_ref()) else {
            return Err("required overlay lost its compositing pass or work target".into());
        };
        let box_of = |viewport: [u32; 4]| lycoris_render::overlay::PixelBox {
            x: viewport[0] as i32,
            y: viewport[1] as i32,
            width: viewport[2] as i32,
            height: viewport[3] as i32,
        };
        let placement = lycoris_render::overlay::Placement {
            canvas: [view.target.width, view.target.height],
            frame: box_of(viewport),
            plane: box_of(viewport),
        };
        let outcome = view.composite_overlay(
            &render.device,
            &render.queue,
            pass,
            &placement,
            &composed.items,
            &composed.images,
        );
        if probe {
            eprintln!("overlay.probe result={outcome:?}");
        }
        match outcome {
            Ok(frame) => {
                self.overlay_pictures = self.overlay_pictures.saturating_add(1);
                self.overlay_items = self.overlay_items.saturating_add(frame.drawn as u64);
                self.overlay_obi_bands = self
                    .overlay_obi_bands
                    .saturating_add(composed.obi_bands as u64);
                if composed.obi_bands != 0 {
                    self.overlay_obi_pictures = self.overlay_obi_pictures.saturating_add(1);
                }
                self.last_overlay = Some(format!(
                    "tick {}: {} item(s), {} drawn, {} clipped · {} fade quad(s), {} glyph \
                     quad(s), {} cursor quad(s), {} obi {} quad(s) at ramp {:.3} · window {}{}",
                    packet.tick.0,
                    frame.items,
                    frame.drawn,
                    frame.clipped,
                    composed.fades,
                    composed.glyphs,
                    composed.cursors,
                    composed.obi_bands,
                    if composed.obi_mesh {
                        "mesh"
                    } else {
                        "stand-in"
                    },
                    composed.obi_ramp,
                    if composed.window_open {
                        "open"
                    } else {
                        "closed"
                    },
                    match composed.message_box {
                        Some((stage, kind, cursor)) => format!(
                            " · windows {:?} · message box window stage {stage} kind {kind} cursor {cursor}{}",
                            composed.windows_open,
                            if composed.window_input_ready {
                                " (waiting for a button)"
                            } else {
                                ""
                            }
                        ),
                        None if !composed.windows_open.is_empty() =>
                            format!(" · windows {:?}", composed.windows_open),
                        None => String::new(),
                    },
                ));
            }
            Err(error) => {
                return Err(self.refuse_overlay("overlay.composite-failed", packet.tick.0, error));
            }
        }
        // A composed diagnostic carries its own `[code]`, and its body may name
        // the tick or the cursor clock — so it is keyed by the code and stated
        // once rather than once per Run.
        for diagnostic in composed.diagnostics {
            let code = diagnostic
                .split_once(']')
                .map_or(diagnostic.as_str(), |(code, _)| code)
                .trim_start_matches('[')
                .to_owned();
            self.note_once(&code, diagnostic);
        }
        Ok(())
    }

    fn refuse_overlay(&mut self, code: &str, tick: u64, error: impl std::fmt::Display) -> String {
        let message = format!(
            "{code}: required overlay of tick {tick} was refused ({error}); \
             the incomplete work target was not published"
        );
        self.note_once(code, message.clone());
        message
    }

    /// An unavailable Camp source is noted once and its quads are omitted;
    /// the rest of the overlay is still drawn.
    fn require_camp_asset(
        &mut self,
        packet: &FramePacket,
        code: &str,
        detail: &str,
    ) -> Result<(), String> {
        self.note_once(code, format!("{code}: omitted at tick {}: {detail}; the unavailable Camp producer contributes no quad", packet.tick.0));
        Ok(())
    }

    /// Write the picture just submitted to `capture`'s path, once, when its
    /// tick is the one asked for.
    ///
    /// This reads the same offscreen target the window is showing, after the
    /// colour pass of that tick, so the committed PNG is the picture rather
    /// than a second render of it. The request is consumed whatever happens:
    /// a failure is a note, never a retry every frame.
    pub(crate) fn capture_tick(&mut self, render: &RenderState, epoch: u64, tick: u64) {
        let Some((wanted, path)) = self.capture.as_ref() else {
            return;
        };
        if *wanted != tick || !capture_epoch_admitted(self.capture_after_epoch, epoch) {
            return;
        }
        let path = path.clone();
        let outcome = if let Some(gpu) = self.native_gpu.as_ref() {
            gpu.export_png(render, &path).and_then(|()| {
                use std::io::Write;
                let receipt = self
                    .native_video
                    .as_ref()
                    .ok_or("native H capture lost its video owner")?
                    .capture_receipt()?;
                let bytes =
                    serde_json::to_vec_pretty(&receipt).map_err(|error| error.to_string())?;
                let mut file = std::fs::File::create_new(path.with_extension("json"))
                    .map_err(|error| error.to_string())?;
                file.write_all(&bytes).map_err(|error| error.to_string())
            })
        } else if let Some(pass) = self.host_aa.as_ref().filter(|pass| pass.initialized()) {
            pass.export_png(render, &path)
        } else {
            match self.view.as_ref() {
                Some(view) => view
                    .export_png(&render.device, &render.queue, &path)
                    .map_err(|error| error.to_string()),
                None => Err("no scene was uploaded at the capture tick".to_owned()),
            }
        };
        self.capture = None;
        self.capture_after_epoch = None;
        self.note(match outcome {
            Ok(()) => format!(
                "playback.capture: tick {tick} written to {}",
                path.display()
            ),
            Err(error) => format!("playback.capture: tick {tick} was not written: {error}"),
        });
    }

    /// Replace scene content after validation, retaining targets and pipelines.
    fn rebuild(
        &mut self,
        render: &RenderState,
        resolved: &[&crate::playback::ScenePlacement],
        packet: &FramePacket,
    ) -> Result<(), String> {
        let (packages, live) = compose_scene(packet, resolved);

        let lights = packet
            .map
            .as_ref()
            .and_then(crate::playback::MapPlacement::lights);
        let fog = packet.map.as_ref().and_then(|map| map.fog);
        // The in-place replacement keeps the retained multipass targets, so a
        // layout that adds or drops one is built as a new view instead.
        // A Resolution or Anti-Aliasing change, or a switch between the
        // console and host targets, also needs targets of the new size.
        if let Some(view) = self.view.as_ref()
            && (view.target != picture_target(&packet.global_visual)
                || !view
                    .multipass_layout_matches(&packages)
                    .map_err(|error| error.to_string())?)
        {
            if let Some(texture) = self.texture.take() {
                render.renderer.write().free_texture(&texture);
            }
            self.view = None;
            self.retired_layouts = self.retired_layouts.saturating_add(1);
        }
        if let Some(view) = self.view.as_mut() {
            view.set_fog(fog);
            view.replace_scene_content(
                &render.device,
                &render.queue,
                &packages,
                &live,
                lights,
                &packet.prepared_scene,
            )
            .map_err(|error| error.to_string())?;
            self.retired_layouts = self.retired_layouts.saturating_add(1);
        } else {
            let view = GeometryView::new_with_scene_content_owned(
                &crate::scene_pass::ordered_alpha_admission::for_render(render),
                &packages,
                &live,
                picture_target(&packet.global_visual),
                SceneOptions {
                    sub_camera_dimensions: packet.global_visual.native_dimensions().map(|d| d.draw),
                    texture_filter: self.texture_filter,
                    texture_filtering: self.texture_filtering,
                    fog,
                    polygon_alpha_cap_enabled: packet
                        .global_visual
                        .persistence
                        .as_ref()
                        .is_some_and(|state| state.alpha_cap_enabled),
                    ..SceneOptions::default()
                },
                lights,
                Some(&packet.prepared_scene),
            )
            .map_err(|error| error.to_string())?;
            // DoF pipelines are expensive to compile cold. Build their
            // target-bound pass while the first-picture admission hold still
            // owns the clock, rather than on the first active camera after
            // audio has started. The environment switch is process-wide; the
            // interactive toggle is deliberately not a construction gate, so
            // turning the filter on later cannot introduce a live
            // presentation stall.
            if crate::dof_pass::enabled_by_environment() {
                view.prepare_depth_of_field(&render.device)
                    .map_err(|error| error.to_string())?;
            }
            let id = if packet.global_visual.source_qualified_video() {
                None
            } else {
                Some({
                    let texture = view.texture.create_view(&Default::default());
                    render.renderer.write().register_native_texture(
                        &render.device,
                        &texture,
                        wgpu::FilterMode::Linear,
                    )
                })
            };
            self.texture = id;
            self.view = Some(view);
        }
        self.shadows = None;
        self.last_rewrite = None;
        self.label = format!(
            "tick {} · layout {} · {} · {} placements · {} triangles · actors {}",
            packet.tick.0,
            packet.layout,
            packet
                .map
                .as_ref()
                .map_or("no map".to_owned(), |map| format!(
                    "map {} ({} items, receiver {})",
                    map.map, map.items, map.receiver
                )),
            packages.len(),
            self.view.as_ref().map_or(0, |view| view.triangles),
            resolved
                .iter()
                .map(|placement| format!(
                    "{}#{}v{}@({:.0},{:.0},{:.0})y{:.3}",
                    placement.actor.index,
                    placement.character,
                    placement.variant,
                    placement.position[0],
                    placement.position[1],
                    placement.position[2],
                    placement.yaw,
                ))
                .collect::<Vec<_>>()
                .join(" "),
        );
        self.uploads = self.uploads.saturating_add(1);
        self.pin_pages(resolved);
        self.uploaded_map = packet
            .map
            .as_ref()
            .map(|map| std::sync::Arc::clone(&map.scene));
        let posed = resolved
            .iter()
            .filter(|placement| placement.pose.is_some())
            .count();
        let bound: usize = resolved
            .iter()
            .map(|placement| placement.pose_bound)
            .sum::<usize>();
        let unbound: usize = resolved
            .iter()
            .map(|placement| placement.pose_unbound)
            .sum::<usize>();
        self.note(format!(
            "playback.placement-composed: every placement is drawn at the object matrix `make matrix` composes from its published position and posture (`lycoris_render::published::placement_matrix`), and {posed} of {} placement(s) compose their tree through the published pose — {bound} track(s) bound, {unbound} named no node.",
            resolved.len()
        ));
        match self.pose_upload {
            PoseUploadPolicy::PerLayout => self.note(
                "playback.upload-per-layout: the uploaded scene is replaced only when the layout \
                 generation changes, so an actor that moves or is re-posed inside one generation \
                 keeps the geometry that generation was built with, and the picture is therefore \
                 **not** a function of its tick alone. This is the comparison policy; \
                 `--play-pose-upload per-tick` is the default and rewrites the changed \
                 placements' vertex data in place."
                    .to_owned(),
            ),
            PoseUploadPolicy::PerTick => self.note(
                "playback.upload-per-tick: every picture is drawn at its own tick's composed \
                 placements and published poses. A topology change rebuilds the scene; everything \
                 else is `ScenePass::rewrite_content` — the changed placements' posed vertex data \
                 written back into the buffers they already occupy, keeping the shader module, \
                 the pipelines, the material library and the paint order. A placement whose \
                 published pose page and composed root are unchanged writes nothing."
                    .to_owned(),
            ),
        }
        let not_yaw_only = resolved
            .iter()
            .filter(|placement| !placement.yaw_only)
            .count();
        if not_yaw_only != 0 {
            self.note(format!(
                "playback.posture-pitch-or-roll: {not_yaw_only} placement(s) publish a pitch or a roll, which `placement_matrix` composes through `euler y axis`'s (Y*X)*Z order — a named policy, not transcribed `set posture` behaviour. The yaw-only case is the one the Map312 savestate verifies."
            ));
        }
        self.note(format!(
            "playback.pose-unrouted-lanes: {}",
            lycoris_render::published::PublishedPoseStats::unrouted_lanes()
        ));
        Ok(())
    }
}

/// Extend the last span by one tick, or open a new one. Bounded by
/// [`MAX_SPANS`]: a run that opened more windows than that reports the first
/// [`MAX_SPANS`] spans and the count says how many pictures there were.
fn push_span(spans: &mut Vec<(u64, u64)>, tick: u64) {
    let extend = spans
        .last()
        .is_some_and(|last| tick == last.1 || tick == last.1 + 1);
    if extend {
        if let Some(last) = spans.last_mut() {
            last.1 = tick;
        }
    } else if spans.len() < MAX_SPANS {
        spans.push((tick, tick));
    }
}

/// Retained window spans. A long event opens and closes its window hundreds of
/// times and the presenter shows only some of the ticks in between, so the spans
/// are many and short; the cap keeps the report bounded, and the four counters
/// beside it — not the list — are the complete figures.
const MAX_SPANS: usize = 1024;

/// The presented ticks a capture is checked against.
///
/// Both lists are `(first, last)` spans over **presented** ticks, which is what
/// makes "the dialogue window is present in the picture at the ticks the message
/// runtime reports open windows" falsifiable: a tick the presenter never showed
/// is not in either list.
#[derive(Debug, Clone, Copy)]
pub struct OverlaySpans<'a> {
    /// Ticks whose `MessageSnapshot::window_open` was true.
    pub open_windows: &'a [(u64, u64)],
    /// Those of them whose laid page the live channel could answer.
    pub published_pages: &'a [(u64, u64)],
}

fn empty_picture_is_pending(packet: &FramePacket) -> bool {
    packet.buffering != 0
        || packet
            .placements
            .iter()
            .any(|placement| placement.visible && placement.package.is_none())
}

/// Retain an uploaded field only when this picture needs no scene-owned
/// passes. Disabled CPP is not admitted by USA MakePaintingListSub1F1C10;
/// its retained history and accepted-picture stamp need no scene draw.
fn clear_only_picture(packet: &FramePacket, no_visible_actors: bool, focus_filter: bool) -> bool {
    no_visible_actors
        && packet.map.as_ref().is_none_or(|map| !map.display_visible)
        && !packet.prepared_scene.has_non_geometry_draws()
        && packet.myopia.is_none()
        && packet.mosaics.is_empty()
        && !packet
            .global_visual
            .persistence
            .as_ref()
            .is_some_and(|state| state.enabled)
        && !focus_filter
}

fn map_geometry_hidden_nodes(packet: &FramePacket) -> &[(usize, u32)] {
    match packet.map.as_ref() {
        Some(map) if map.scene.prepared.retain_camera_visibility => &map.hidden_nodes,
        _ => map_hidden_nodes(packet),
    }
}

pub(crate) fn map_hidden_nodes(packet: &FramePacket) -> &[(usize, u32)] {
    let Some(map) = packet.map.as_ref() else {
        return &[];
    };
    packet
        .map_facing_hidden
        .get_or_init(|| {
            let mut hidden = map.hidden_nodes.clone();
            if let Some(camera) = packet.camera.frame.as_ref().and_then(|frame| {
                let basis = lycoris_assets::camera::CameraProjectionState::background_defaults(
                    CDB_WIDTH, CDB_HEIGHT,
                );
                lycoris_render::view::camera_from_frame(&basis, frame).ok()
            }) {
                let planes = camera.frustum_planes().ok();
                for placement in &map.scene.prepared.placements {
                    let live = map
                        .pose
                        .as_ref()
                        .filter(|pose| pose.tree_index == placement.tree_index)
                        .map_or_else(Default::default, |pose| {
                            lycoris_render::object_cull::LiveWorlds::new(&pose.matrices)
                        });
                    let (culled, _refused) = match planes.as_ref() {
                        Some(planes) => lycoris_render::object_cull::culled_nodes(
                            camera.view(),
                            planes,
                            &placement.visibility_nodes,
                            live,
                        ),
                        None => lycoris_render::object_cull::facing_culled_nodes(
                            camera.view(),
                            &placement.visibility_nodes,
                            live,
                        ),
                    };
                    for node in culled {
                        hidden.push((placement.tree_index, node));
                    }
                    for node in lycoris_render::object_cull::lod_hidden_nodes(
                        Some(camera.view()),
                        &placement.lod_groups,
                        &placement.visibility_nodes,
                        live,
                    ) {
                        hidden.push((placement.tree_index, node));
                    }
                }
            } else {
                for placement in &map.scene.prepared.placements {
                    for node in lycoris_render::object_cull::lod_hidden_nodes(
                        None,
                        &placement.lod_groups,
                        &placement.visibility_nodes,
                        Default::default(),
                    ) {
                        hidden.push((placement.tree_index, node));
                    }
                }
            }
            crate::map_view::apply_hide_probe(map.scene.prepared.map, &mut hidden);
            hidden.sort_unstable();
            hidden.dedup();
            hidden
        })
        .as_slice()
}

pub(crate) fn map_facing_fade(packet: &FramePacket) -> Option<&crate::playback::MapFacingFade> {
    let map = packet.map.as_ref()?;
    packet
        .map_facing_fade
        .get_or_init(|| {
            let frame = packet.camera.frame.as_ref()?;
            let basis = lycoris_assets::camera::CameraProjectionState::background_defaults(
                CDB_WIDTH, CDB_HEIGHT,
            );
            let camera = lycoris_render::view::camera_from_frame(&basis, frame).ok()?;

            let posed_tree = match map.pose.as_ref() {
                Some(pose) => Some(pose.tree_index),
                None if map.scene.prepared.placements.len() == 1 => {
                    map.scene.prepared.placements.first().map(|p| p.tree_index)
                }
                None => None,
            }?;
            let placement = map
                .scene
                .prepared
                .placements
                .iter()
                .find(|placement| placement.tree_index == posed_tree)?;
            let live = map
                .pose
                .as_ref()
                .filter(|pose| pose.tree_index == placement.tree_index)
                .map_or_else(Default::default, |pose| {
                    lycoris_render::object_cull::LiveWorlds::new(&pose.matrices)
                });
            let (faded, _refused) = lycoris_render::object_cull::facing_faded_nodes(
                camera.view(),
                &placement.visibility_nodes,
                live,
            );
            if faded.is_empty() && map.object_alphas.is_empty() && map.object_rates.is_empty() {
                return None;
            }
            let mut alphas: Vec<(usize, f32)> = faded
                .iter()
                .filter(|(_, alpha)| *alpha < 1.0)
                .filter_map(|(node, alpha)| usize::try_from(*node).ok().map(|node| (node, *alpha)))
                .collect();
            alphas.extend_from_slice(&map.object_alphas);
            let applied = !alphas.is_empty() || !map.object_rates.is_empty();
            let mut pose = map
                .pose
                .as_ref()
                .map_or_else(lycoris_render::pose::ScenePose::stored, |pose| {
                    pose.pose.clone()
                });
            let count = pose
                .node_count()
                .max(placement.nodes)
                .max(alphas.iter().map(|(node, _)| node + 1).max().unwrap_or(0))
                .max(
                    map.object_rates
                        .iter()
                        .map(|row| row.node + 1)
                        .max()
                        .unwrap_or(0),
                );
            pose.multiply_node_alphas(count, &alphas).ok()?;
            pose.apply_background_object_rates(count, &map.object_rates)
                .ok()?;
            let parts = lycoris_render::map_pose::pose_digest_parts(&pose);
            let nodes = faded
                .iter()
                .map(|(node, alpha)| (placement.tree_index, *node, *alpha))
                .collect();
            Some(crate::playback::MapFacingFade {
                pose,
                parts,
                nodes,
                applied,
            })
        })
        .as_ref()
}

pub(crate) fn compose_scene<'a>(
    packet: &'a FramePacket,
    resolved: &[&'a crate::playback::ScenePlacement],
) -> (
    Vec<ScenePackage<'a>>,
    Vec<Option<crate::scene_pass::LivePlacement<'a>>>,
) {
    let map_hidden = map_geometry_hidden_nodes(packet);
    let mut packages: Vec<ScenePackage<'a>> = Vec::new();
    let mut live: Vec<Option<crate::scene_pass::LivePlacement<'a>>> = Vec::new();
    if let Some(map) = &packet.map {
        if map.display_visible {
            let mut package = crate::map_view::map_package(&map.scene.prepared, map_hidden, false);
            package.prepared_materials = map.scene.prepared_materials.as_deref();

            package.colour_rate = map.colour_rate;
            package.renderer_constructor_flags_59d = map.renderer_constructor_flags_59d;
            package.node_palette_morphs = &map.palette_morphs;
            packages.push(package);
        }

        if map.display_visible {
            let faded = map_facing_fade(packet).filter(|fade| fade.applied);
            live.push(
                faded
                    .map(|fade| (&fade.pose, fade.parts))
                    .or_else(|| map.pose())
                    .map(|(pose, parts)| crate::scene_pass::LivePlacement {
                        root: crate::map_view::map_root(),
                        pose,
                        // The map's pose is sampled fresh every Run rather than
                        // published as a page, so its two identity words are the
                        // two halves of its own digest.
                        page: parts.geometry,
                        colour_page: parts.colour,
                        node_colour_rates: &[],
                        shadow_colour_rate: map.colour_rate,
                    }),
            );
        }
    }
    for placement in resolved {
        let Some(bytes) = placement.package.as_ref() else {
            continue;
        };
        packages.push(ScenePackage {
            model_camera_binding: placement.model_camera_binding,
            renderer_constructor_flags_59d: None,
            filter_capture_mode: None,
            label: placement
                .address
                .clone()
                .unwrap_or_else(|| format!("character {}", placement.character)),
            bytes: bytes.as_slice(),
            prepared_materials: placement.prepared_materials.as_deref(),
            // The placement is the whole composed object matrix, so no
            // translation is left for the package's own root position —
            // the same split `live_actors::packages` makes for a savestate's
            // recorded `+0x90`.
            position: [0.0; 3],
            model_index: placement.model_index,
            receiver: false,
            focus: true,
            // A character package has no slot-2 entry script, so no
            // script hide applies to it.
            hidden_nodes: &[],

            palette_morph: placement.palette_morph,
            node_palette_morphs: &placement.node_palette_morphs,
            texture_modifiers: &placement.texture_modifiers,
            static_texture_comparison: false,

            colour_rate: placement.colour_rate,
            // The second camera, when this placement is a bust-up clone.
            bustup: placement.bustup,
        });
        // `LivePlacement` is the pair `scene_pass` already consumes for a
        // savestate's live characters: the runtime root the tree hangs
        // under, and the pose its nodes compose through. The picture worker
        // built both from the tick's own publication.
        live.push(Some(crate::scene_pass::LivePlacement {
            root: placement.root,
            pose: placement
                .pose
                .and_then(|index| packet.poses.get(index))
                .unwrap_or(&STORED_POSE),

            page: placement.pose_word,
            // Actor content uses the picture worker's full pose hash, including
            // RGBA and colour-rate lanes. A colour-only change updates this
            // page and rewrites the placement while preserving its paint plan.
            colour_page: 0,
            node_colour_rates: &placement.node_colour_rates,
            shadow_colour_rate: placement.shadow_colour_rate,
        }));
    }
    #[cfg(feature = "step2-debug")]
    if let Some(frame) = packet.overlay.debug_free_camera.as_ref() {
        let (marker, placement) = crate::debug_free_camera::marker(frame);
        packages.push(marker);
        live.push(placement);
    }
    (packages, live)
}

/// The identity pose, for a placement whose package carried no tree to bind
/// against. It is a constant rather than a per-call temporary because
/// `LivePlacement` borrows it.
static STORED_POSE: std::sync::LazyLock<lycoris_render::pose::ScenePose> =
    std::sync::LazyLock::new(lycoris_render::pose::ScenePose::stored);

/// One presenter row for `LYCORIS_CADENCE_PROBE`: what the slot held at this
/// frame, and the swap-to-swap interval when a picture was actually presented.
///
/// `outcome` is `empty` (the slot held nothing, so the frame was a redraw),
/// `stale` (a packet from a retired epoch) or `swap`. Nothing here is read
/// back; the switch is off unless a file was named.
fn probe(outcome: &str, tick: i64, interval_ms: Option<f64>) {
    if !crate::metrics::cadence_probe::enabled() {
        return;
    }
    crate::metrics::cadence_probe::record(
        "pre",
        &format!(
            "{outcome},{tick},{}",
            interval_ms.map_or_else(|| "-1".to_owned(), |value| format!("{value:.3}"))
        ),
    );
}

#[cfg(test)]
#[path = "../tests/unit/presentation/tests.rs"]
mod tests;
