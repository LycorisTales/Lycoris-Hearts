use crate::materials::{self, MaterialLibrary};
use crate::pass_timing::TimedPasses;
use crate::scene_feedback::{self, GsBlendSnapshot};
use egui_wgpu::wgpu::{self, util::DeviceExt};
use lycoris_formats::{chain, fps, model, palette_morph, texture, texture_order};
use lycoris_render::{
    blend::{self, BlendMode},
    bucket,
    near_clip::{self, ClipPolicy, ClipRecord, ClipScratch, RecordDiagnostic},
    paint::{DepthPolicy, DrawItem, PaintList, UvSource},
    particle_draw::{self, EngineDraw},
    scene,
    view::{GameCamera, ScreenPlacement},
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    io,
    sync::Arc,
    time::{Duration, Instant},
};

#[path = "scene_alpha_probe.rs"]
pub(crate) mod alpha_probe;

#[path = "scene_encoder.rs"]
pub(crate) mod encoder;

#[path = "scene_ordered_alpha.rs"]
mod ordered_alpha;

#[path = "scene_ordered_alpha_admission.rs"]
pub mod ordered_alpha_admission;

#[cfg(any(target_vendor = "apple", test))]
#[path = "scene_fetch.rs"]
pub(crate) mod fetch;
#[path = "scene_projected_shadow.rs"]
mod projected;
#[path = "scene_shadow_objects.rs"]
mod shadow_objects;
#[path = "scene_tails.rs"]
mod tails;
#[path = "scene_uv_islands.rs"]
mod uv_islands;

#[cfg(test)]
#[path = "../tests/unit/scene_pass_draw_tests.rs"]
pub(crate) mod draw_tests;

#[cfg(test)]
#[path = "../tests/unit/scene_projector_tests.rs"]
mod projector_tests;

#[cfg(test)]
#[path = "../tests/unit/scene_mip_footprint_tests.rs"]
mod mip_footprint_tests;

#[cfg(test)]
#[path = "../tests/unit/scene_feedback_coverage_tests.rs"]
mod feedback_coverage_tests;

#[cfg(test)]
#[path = "../tests/unit/scene_alpha_discard_tests.rs"]
mod alpha_discard_tests;

#[cfg(test)]
#[path = "../tests/unit/scene_pass_bundle.rs"]
mod bundle;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct BundleStats {
    pub hits: u64,
    pub built: u64,
    pub fallback: u64,
    pub resident: usize,

    pub plan_bytes: usize,
}

/// Only layout boundaries are logged. Material subphases are nested inside
/// `packages`; GPU upload time is host allocation/enqueue time, not GPU time.
struct LayoutProbe {
    started: Option<Instant>,
    checkpoint: Option<Instant>,
}

#[derive(Debug, Default)]
struct ScenePassProbe {
    picture: u64,
    spans: usize,
    submissions: usize,
    visible_records: usize,
    opaque_records: usize,
    alpha_records: usize,
    additive_records: usize,
    subtract_records: usize,
    source_records: usize,
    source_triangles: usize,
    ranges: usize,
    triangle_passes: usize,
    disjoint_source_triangles: usize,
    disjoint_uncertain_triangles: usize,
    disjoint_offscreen_triangles: usize,
    disjoint_saved_passes: usize,
    disjoint_max_group: usize,
    feedback_source_triangles: usize,
    feedback_ranges: usize,
    feedback_saved_passes: usize,
    feedback_max_group: usize,
    feedback_offscreen_triangles: usize,
    feedback_uncertain_triangles: usize,
    feedback_alpha_rejected: usize,
    range_build: Duration,
    encode_calls: usize,
    encode: Duration,
}

const MAX_DISJOINT_TRIANGLES_PER_PASS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PassViewport {
    target: [u32; 2],
    viewport: [u32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PixelBounds {
    /// Half-open 2x2 fragment-quad footprint.
    minimum: [f64; 2],
    maximum: [f64; 2],
}

impl PixelBounds {
    /// A footprint that meets every other.
    const EVERYWHERE: Self = Self {
        minimum: [f64::NEG_INFINITY; 2],
        maximum: [f64::INFINITY; 2],
    };

    fn overlaps(self, other: Self) -> bool {
        self.maximum[0] > other.minimum[0]
            && other.maximum[0] > self.minimum[0]
            && self.maximum[1] > other.minimum[1]
            && other.maximum[1] > self.minimum[1]
    }

    fn is_empty(self) -> bool {
        self.minimum[0] >= self.maximum[0] || self.minimum[1] >= self.maximum[1]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DisjointPassStats {
    source_triangles: usize,
    uncertain_triangles: usize,
    offscreen_triangles: usize,
    saved_passes: usize,
    max_group: usize,
}

impl ScenePassProbe {
    fn begin_picture(&mut self) {
        let picture = self.picture.saturating_add(1);
        *self = Self {
            picture,
            ..Self::default()
        };
    }
}

impl LayoutProbe {
    fn new() -> Self {
        let started = std::env::var_os("LYCORIS_LAYOUT_PROBE").map(|_| Instant::now());
        Self {
            started,
            checkpoint: started,
        }
    }

    fn mark(&mut self) -> Duration {
        self.checkpoint.map_or(Duration::ZERO, |previous| {
            let now = Instant::now();
            self.checkpoint = Some(now);
            now.duration_since(previous)
        })
    }

    fn report(
        &self,
        kind: &str,
        packages: usize,
        pipelines: usize,
        phases: &[(&str, Duration)],
        materials: materials::MaterialTiming,
    ) {
        if let Some(started) = self.started {
            use std::fmt::Write;
            let mut detail = String::new();
            for (name, elapsed) in phases {
                let _ = write!(detail, " {name}={:.3}ms", elapsed.as_secs_f64() * 1000.0);
            }
            eprintln!(
                "LAYOUTTIMING {kind} packages={packages} pipelines_added={pipelines} total={:.3}ms{detail} registration={:.3}ms decode={:.3}ms upload_enqueue={:.3}ms material_misses={} material_hits={} cold_unprepared={} cold_live={}",
                started.elapsed().as_secs_f64() * 1000.0,
                materials.registration.as_secs_f64() * 1000.0,
                materials.decode.as_secs_f64() * 1000.0,
                materials.upload.as_secs_f64() * 1000.0,
                materials.misses,
                materials.hits,
                materials.cold_unprepared,
                materials.cold_live
            );
        }
    }
}

/// The complete finite state space, without merging textured/untextured keys.
/// Prewarming this set changes neither state selection nor draw order.
fn pipeline_keys() -> impl Iterator<Item = PipelineKey> {
    BlendMode::ALL
        .into_iter()
        .filter(|blend| *blend != BlendMode::DestinationAdd || fast_alpha())
        .flat_map(|blend| {
            [false, true].into_iter().flat_map(move |depth_write| {
                [Cull::None, Cull::Back].into_iter().flat_map(move |cull| {
                    [false, true].into_iter().flat_map(move |textured| {
                        // Alpha prewarms both its hardware and exact pipelines.
                        let hardware = if blend == BlendMode::Alpha {
                            &[false, true][..]
                        } else if blend == BlendMode::DestinationAdd {
                            &[true][..]
                        } else {
                            &[false][..]
                        };
                        hardware.iter().map(move |&hardware_alpha| PipelineKey {
                            blend,
                            depth_write,
                            cull,
                            textured,
                            // Only flag-0x400 mesh nodes test it; their pipelines
                            // are built when such a node is first prepared.
                            destination_alpha: false,
                            hardware_alpha,
                            depth_always: false,
                            alpha_masked: false,
                        })
                    })
                })
            })
        })
}

/// The colour attachment format. Never an `…Srgb` variant.
pub const COLOUR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Depth/stencil format, shared with the shadow passes.
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
/// Bytes one scene vertex occupies: position, UV, GS colour bytes, flags, the
/// posed world normal used by the sphere-map second passes, and the UV box of
/// the vertex's island (`uv_islands`).
const VERTEX_STRIDE_BYTES: usize = 56;
/// Where a vertex's UV-island box sits: after the normal. A sphere-map vertex
/// has no island; for the object-eye shader these lanes carry the object's
/// world origin with w = 1 instead.
const ISLAND_LANE_OFFSET: usize = 40;
const VERTEX_STRIDE: u64 = VERTEX_STRIDE_BYTES as u64;
/// Where the four GS colour bytes sit inside one scene vertex: after the
/// twelve position bytes and the eight UV bytes, before the flag word. The
/// vertex writer's own layout, named once so the colour-lane rewrite and the
/// full write cannot disagree about it.
const COLOUR_LANE_OFFSET: usize = 20;
/// How many bytes a colour-lane rewrite actually changes.
const COLOUR_LANE_BYTES: usize = 4;

const FLAG_TEXTURED: u32 = 1;
const FLAG_PREMULTIPLY: u32 = 2;
const FLAG_ALPHA_TEST: u32 = 4;

const FLAG_FOGGED: u32 = 8;
/// The sphere-map second passes: generate UVs from the posed world normal and
/// the camera eye in the vertex shader, reflecting the direction from each
/// vertex, or from the object's origin, to the eye.
const FLAG_SPHERE_MAP: u32 = 16;
/// Apply the GS's integer source-term truncation before additive blending.
const FLAG_GS_ADD_TRUNCATE: u32 = 32;
/// Cd + floor(-Cs*As/128) = Cd - ceil(Cs*As/128).
const FLAG_GS_SUBTRACT_CEIL: u32 = 64;
/// The renderer's persistence flags bit 1 supplies FBA_1; the GS ORs written
/// alpha with 128.
const FLAG_FRAMEBUFFER_ALPHA: u32 = 256;
// The screen-UV shader over the filter texture: the texel is the bucket-8
// capture's pixel under the fragment.
const FLAG_SCREEN_CAPTURE: u32 = 512;
/// The strip samples the frame on display at its sample point's place on
/// screen (carried in the normal lanes), through the display buffer's
/// geometry; the texture gives colour only.
const FLAG_DISPLAYED_FRAME: u32 = 32768;
/// With [`FLAG_DISPLAYED_FRAME`]: the texture is the frame being drawn, read
/// at the sample point's own place.
const FLAG_DRAWING_FRAME: u32 = 65536;
/// TEST_1 DATE=1, DATM=1: draw only where the destination alpha's bit 7 is
/// set. A polygon object ORs 0x4000 into TEST_1 when its destination-alpha
/// mode is nonzero and 0x8000 when it is 2; the scene tree sets mode 2 for
/// node `+0x1C` bit 0x400 (types 1 and 8) and for a projected shadow whose
/// node `+0x90` is set, every light's copy included. Nothing sets mode 1, so
/// DATM=0 never occurs.
const FLAG_DESTINATION_ALPHA_TEST: u32 = 1024;
/// GS POINT (program 3): vs_main covers one native raster pixel.
const FLAG_PARTICLE_POINT: u32 = 128;
/// GS LINESTRIP segment (program 4, the line-particle VU program): the vertex
/// carries the segment's other end in its normal lanes and its side in `u`;
/// vs_main widens it to one native pixel after projection.
const FLAG_PARTICLE_LINE: u32 = 2048;
/// Filter sprite (program 8, the filter-sprite VU program): the texel is
/// the FilterTexture capture at the fragment's clip position scaled about the
/// view axis by the per-vertex normal lanes `uv_scale * (Sx, Sy)`.
const FLAG_PARTICLE_FILTER: u32 = 4096;
/// The projector pass (the VU projection shader): the normal lanes carry the
/// shader's `itof12` (s, t, q); vs_main multiplies them by `1/w` as the
/// standard polygonizer does (`mulq`) and the fragment divides S and T by Q,
/// as the GS does.
const FLAG_PROJECTOR: u32 = 8192;
/// The record's island lanes are live: a filtered tap stays inside the
/// texels of its UV island (`uv_islands`). Texture coordinates only; the
/// footprint and every other test are the triangle's as before.
const FLAG_UV_ISLAND: u32 = 16384;
const FLAG_DESTINATION_ADD: u32 = 131072;
/// FSS node `+0x1C` (`ssf::Node::attributes`) bit that selects the test.
const NODE_DESTINATION_ALPHA_TEST: u32 = 0x400;

/// Whether a mesh node's records draw under DATE=1, DATM=1. Only the
/// renderer objects of node types 1 and 8 test the bit; a particle node
/// (type 10) carrying it keeps destination-alpha mode 0, since nothing else
/// sets that mode.
fn node_destination_alpha_test(node: Option<&lycoris_formats::ssf::Node<'_>>) -> bool {
    node.is_some_and(|node| {
        node.is_mesh()
            && node
                .attributes()
                .is_ok_and(|attributes| attributes & NODE_DESTINATION_ALPHA_TEST != 0)
    })
}

fn framebuffer_alpha_flag(persistence_flags: Option<u8>) -> u32 {
    // The main loop sets the global persistence flag to 1, and the renderer
    // constructor captures it in persistence flags bit 1. Inspection nodes
    // without a publication use that ordinary constructor value; live
    // objects publish their kept creation flags and later writes.
    if persistence_flags.unwrap_or(0x0b) & 2 != 0 {
        FLAG_FRAMEBUFFER_ALPHA
    } else {
        0
    }
}

fn dx12_hal_attachment_probe() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("LYCORIS_DX12_HAL_PROBE").is_ok_and(|value| {
            matches!(
                value.as_str(),
                "om-rebind"
                    | "om-unbind-rebind"
                    | "heap-om-reset"
                    | "transition-color"
                    | "transition-depth"
                    | "transition-both"
            )
        })
    })
}

/// The Alpha entry that reads its destination through framebuffer fetch
/// (`fetch`): Apple GPUs only.
const FETCH_ENTRY: &str = "fs_fetch";

/// Alpha blends in hardware unless `LYCORIS_EXACT_ALPHA=1`.
pub(crate) fn fast_alpha() -> bool {
    static FAST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FAST.get_or_init(|| std::env::var_os("LYCORIS_EXACT_ALPHA").is_none_or(|value| value != "1"))
}

/// Hardware Alpha that keeps the alpha byte the record writes: source 0 is
/// the coefficient-scaled colour and that byte, source 1 the coefficient.
const DUAL_ALPHA_ENTRY: &str = r#"
struct DualOutput {
    @location(0) @blend_src(0) colour: vec4<f32>,
    @location(0) @blend_src(1) factor: vec4<f32>,
    @builtin(sample_mask) mask: u32,
}
@fragment
fn fs_dual_alpha(input: VertexOutput) -> DualOutput {
    let source = shade_fragment(input);
    let coefficient = clamp(source.a / GS_ONE, 0.0, 1.0);
    return DualOutput(
        vec4(source.rgb / GS_MAX * coefficient, framebuffer_alpha(source.a, input.flags)),
        vec4(coefficient),
        cutout_mask(),
    );
}
"#;

fn dual_source_blending(device: &wgpu::Device) -> bool {
    device
        .features()
        .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
}

fn dual_alpha_shader_source(samples: u32) -> String {
    format!(
        "enable dual_source_blending;\n{}\n{DUAL_ALPHA_ENTRY}",
        scene_shader_source(samples)
    )
}

fn scene_shader_source(samples: u32) -> std::borrow::Cow<'static, str> {
    scene_feedback::sample_frequency_source(include_str!("scene_pass.wgsl"), samples).into()
}

fn uses_nvidia_dx12_msaa_boundary(backend: wgpu::Backend, vendor: u32, sample_count: u32) -> bool {
    backend == wgpu::Backend::Dx12 && vendor == 0x10DE && sample_count > 1
}

/// Multisampled DX12 keeps every span's target clear in a pass of its own:
/// its blended draws need a pass or attachment-binding boundary after earlier
/// attachment writes, and a clear loaded into their pass has none.
fn keeps_separate_clear_pass(backend: wgpu::Backend, sample_count: u32) -> bool {
    backend == wgpu::Backend::Dx12 && sample_count > 1
}

/// Whether a span's target clear can be the load operation of its first
/// colour group's pass instead of a clear-only pass before it. A first group
/// that captures a destination snapshot needs the cleared target stored
/// before that capture.
fn clear_in_first_group(first_reads_destination: bool, separate_clear_pass: bool) -> bool {
    !first_reads_destination && !separate_clear_pass
}

/// Keep a span pass's draws inside the target's viewport and scissor.
fn restrict_to_target(pass: &mut wgpu::RenderPass<'_>, target: &SceneColourTarget<'_>) {
    if let Some([x, y, width, height]) = target.viewport {
        pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
    }
    if let Some([x, y, width, height]) = target.scissor {
        pass.set_scissor_rect(x, y, width, height);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Dx12PassPolicy {
    one_public_pass: bool,
    split_additive_draws: bool,
}

fn dx12_pass_policy(
    probe: Option<&std::ffi::OsStr>,
    nvidia_dx12_msaa_boundary: bool,
) -> Dx12PassPolicy {
    let automatic = probe.is_none() && nvidia_dx12_msaa_boundary;
    let mode = probe.map(|value| value.to_string_lossy());
    let same_pass = mode
        .as_deref()
        .is_some_and(|value| value.eq_ignore_ascii_case("same-pass"));
    let same_pass_records = mode
        .as_deref()
        .is_some_and(|value| value.eq_ignore_ascii_case("same-pass-records"));
    Dx12PassPolicy {
        one_public_pass: automatic || same_pass || same_pass_records,
        split_additive_draws: automatic || same_pass,
    }
}

/// Bytes the scene camera uniform occupies: two 4x4 rows, the fog pair and the
/// current camera eye. The eye is shared by paint ordering and sphere mapping.
/// The fog vector's fourth word carries Settings' Cut-out Edges
/// ([`materials::cutout_word`]).
const CAMERA_UNIFORM_BYTES: u64 = 176;

/// The fog state one scene pass draws with, in the form the shader reads.
///
/// Copy, so it lives inside [`SceneOptions`] and no call site changes shape.
/// The report-facing form — where the parameters came from, which channels were
/// sampled, what was refused — is `lycoris_render::fog::FogState`, which
/// [`Self::from_state`] reduces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneFog {
    pub enabled: bool,

    pub a: f32,

    pub b: f32,
    /// `FOGCOL`'s three GS bytes.
    pub colour: [u8; 3],

    pub always: bool,
    /// The finite threshold, kept for the report.
    pub threshold: Option<f32>,
}

impl SceneFog {
    pub fn from_state(state: &lycoris_render::fog::FogState) -> io::Result<Self> {
        let culling = state.camera.culling_fields().prepare()?;
        let (a, b) = state.coefficients();
        Ok(Self {
            enabled: state.enabled(),
            a,
            b,
            colour: state.colour_bytes(),
            always: culling.always(),
            threshold: culling.threshold(),
        })
    }

    /// The fog with its colour multiplied by a background tint given per
    /// channel in 128ths, in whole bytes.
    #[must_use]
    pub fn tinted(mut self, tint: [u8; 3]) -> Self {
        for (colour, tint) in self.colour.iter_mut().zip(tint) {
            *colour = ((u32::from(*colour) * u32::from(tint)) >> 7).min(255) as u8;
        }
        self
    }
}

/// Whether a single-sided record is culled, and which way round.
///
/// The per-record `u16` at geometry record `+0xC0` selects a VU1 loop with
/// **no** backface test or one that crosses the two most recent screen-space
/// edges and sets ADC on the failing completion vertex. After the
/// strip-parity normalisation `topology::triangles` applies, **front is
/// counter-clockwise on the y-down GS screen**; the inspection view negates
/// game Y, so front is clockwise in this pass's framebuffer. `two_sided_raw`
/// is 0, 1 or 2. Two-sidedness is cancelled only when adding the global
/// flag gives exactly 3. That flag is zero here, so any non-zero value is
/// two-sided, as `RecordState::two_sided` reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackfacePolicy {
    /// The engine reading above.
    #[default]
    CullBackFaces,
    /// Draw both faces of every record. Kept so the difference the VU1 test
    /// makes can be measured, and as the fallback if a backend disagrees about
    /// which winding a front face is.
    DrawBothFaces,
}

/// Whether the camera's `TEST_1` alpha test is applied.
///
/// Every record this pass draws takes its `TEST_1` from the camera, which sets
/// it once at construction (`0x0005000D`: `ATE = 1`, `ATST = GREATER`,
/// `AREF = 0`, `AFAIL = KEEP`, `ZTST = GEQUAL`): polygon and particle objects
/// copy it into their packet, replacing only DATE/DATM from the
/// destination-alpha mode. A polygon object would also force `ZTST = ALWAYS`
/// for a flag nothing sets. So the test is the same for every model and
/// particle record and is no per-draw choice. Other `ATE = 0` words (the
/// renderer's pre-update default `0x00050000`, and the shadow volume and
/// screen filter passes' `0x0003xxxx`) belong to other packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlphaTestPolicy {
    /// `floor(alpha) < 1` discards, the `ATST = GREATER, AREF = 0` form.
    #[default]
    DominantGreaterZero,
    /// No alpha test at all, the `ATE = 0` form. Inspection only.
    Off,
}

/// Face culling for one pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cull {
    None,
    /// Cull the back face, with front = clockwise in this pass's framebuffer.
    Back,
}

/// Everything that selects a graphics pipeline for one submission.
///
/// Nothing else may: two items with equal keys must be interchangeable as far
/// as the GPU state is concerned, and two items with different keys must never
/// share one pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PipelineKey {
    /// The GS `ALPHA_1` equation the record programs, already named by the
    /// render crate. Only four exist.
    pub blend: BlendMode,
    /// `ZBUF_1.ZMSK == 0`. A masked record still tests depth; it writes none.
    pub depth_write: bool,
    pub cull: Cull,
    /// `PRIM.TME`. Kept in the key because the colour scale differs: a textured
    /// record modulates on the 128 = 1.0 scale, an untextured one is on 0..255.
    pub textured: bool,
    /// TEST_1 DATE=1, DATM=1 from destination-alpha mode 2 (see
    /// `FLAG_DESTINATION_ALPHA_TEST`). The fragment stage reads the
    /// destination snapshot, so these records always take a fresh capture.
    pub destination_alpha: bool,
    /// Alpha blends in fixed-function hardware instead of the exact GS
    /// equation. It differs only by rounding while the coefficient stays at
    /// or below 1.0; a record known to pass that takes the exact path.
    pub hardware_alpha: bool,
    /// The depth test always passes (effect strips that ask for no test).
    pub depth_always: bool,
    /// The frame's alpha byte is kept: only colour is written (effect strips
    /// whose frame mask covers alpha).
    pub alpha_masked: bool,
}

impl PipelineKey {
    /// The feedback shader reads the equation from each vertex. Both
    /// equations bind the same pipeline, including staged and fetch draws.
    fn variant(self) -> Self {
        if self.blend == BlendMode::DestinationAdd && self.exact_alpha() {
            Self {
                blend: BlendMode::Alpha,
                hardware_alpha: false,
                ..self
            }
        } else {
            self
        }
    }

    /// The pipeline one paint item asks for.
    ///
    /// `zmsk` is `None` when the record inherits its whole state block, which
    /// the archive cannot answer.
    /// This treats an unknown `ZMSK` as 0 — the record writes depth — and the
    /// count of records that took that branch is reported so the choice is
    /// visible rather than buried.
    #[must_use]
    pub fn from_item(item: &DrawItem, backface: BackfacePolicy) -> Self {
        Self {
            blend: item.blend,
            depth_write: !item.zmsk.unwrap_or(false),
            cull: match (item.two_sided, backface) {
                (true, _) | (_, BackfacePolicy::DrawBothFaces) => Cull::None,
                (false, BackfacePolicy::CullBackFaces) => Cull::Back,
            },
            textured: item.textured,
            destination_alpha: false,
            hardware_alpha: matches!(item.blend, BlendMode::Alpha | BlendMode::DestinationAdd)
                && !item.shadow
                && fast_alpha(),
            depth_always: false,
            alpha_masked: false,
        }
    }

    /// The per-vertex flag word the shader reads for an item with this key.
    #[must_use]
    pub fn shader_flags(self, alpha_test: AlphaTestPolicy) -> u32 {
        let mut flags = 0;
        if self.textured {
            flags |= FLAG_TEXTURED;
        }
        // Alpha computes the complete signed GS equation using a destination
        // snapshot. Add/Subtract/Source supply a quantized source term to
        // hardware.
        if matches!(
            self.blend,
            BlendMode::Add | BlendMode::Subtract | BlendMode::Source
        ) {
            flags |= FLAG_PREMULTIPLY;
        }
        if matches!(self.blend, BlendMode::Add | BlendMode::Source) {
            flags |= FLAG_GS_ADD_TRUNCATE;
        }
        if self.blend == BlendMode::DestinationAdd {
            flags |= FLAG_DESTINATION_ADD;
        }
        if self.blend == BlendMode::Subtract {
            flags |= FLAG_GS_SUBTRACT_CEIL;
        }
        if alpha_test == AlphaTestPolicy::DominantGreaterZero {
            flags |= FLAG_ALPHA_TEST;
        }
        if self.destination_alpha {
            flags |= FLAG_DESTINATION_ALPHA_TEST;
        }
        flags
    }

    /// Alpha through the exact GS equation (a destination read). A DATE
    /// record always reads the destination.
    #[must_use]
    pub fn exact_alpha(self) -> bool {
        matches!(self.blend, BlendMode::Alpha | BlendMode::DestinationAdd)
            && (!self.hardware_alpha || self.destination_alpha)
    }

    /// Alpha blended in fixed-function hardware.
    // Normalized blend factors clamp above one. Keep destination addition
    // on feedback when a changing texture or vertex leaves its peak unknown.
    fn needs_alpha_feedback(self, peak: Option<u32>) -> bool {
        peak.map_or(self.blend == BlendMode::DestinationAdd, |value| value > 128)
    }

    fn hardware_alpha_blend(self) -> bool {
        self.blend == BlendMode::Alpha && !self.exact_alpha()
    }

    fn blend_state(self) -> Option<wgpu::BlendState> {
        let equation = self.blend.equation();
        let factor = |factor: blend::BlendFactor| match factor {
            blend::BlendFactor::Zero => wgpu::BlendFactor::Zero,
            blend::BlendFactor::One => wgpu::BlendFactor::One,
            blend::BlendFactor::OneMinusSourceAlpha => wgpu::BlendFactor::OneMinusSrcAlpha,
        };
        if self.blend == BlendMode::Opaque || self.exact_alpha() {
            return None;
        }
        // The shader supplies As/128 in RGB. Multiplication by the destination
        // leaves the source alpha channel free for the framebuffer byte.
        if self.blend == BlendMode::DestinationAdd {
            return Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Dst,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::REPLACE,
            });
        }
        // The second source carries the coefficient, so the record still
        // writes its own alpha byte.
        if self.hardware_alpha_blend() {
            return Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrc1Alpha,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::REPLACE,
            });
        }
        Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: factor(equation.source),
                dst_factor: factor(equation.destination),
                operation: match equation.operation {
                    blend::BlendOperation::Add => wgpu::BlendOperation::Add,
                    blend::BlendOperation::ReverseSubtract => wgpu::BlendOperation::ReverseSubtract,
                },
            },
            // The GS ALPHA register blends RGB only; the framebuffer alpha byte
            // is the source alpha the texture function produced.
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
        })
    }

    fn fragment_entry(self) -> &'static str {
        if self.hardware_alpha_blend() {
            // `build_pipeline` takes the dual-source entry where it exists.
            "fs_hardware_alpha"
        } else if self.exact_alpha() {
            // Already reads the destination; it applies the DATE test too.
            "fs_feedback"
        } else if self.destination_alpha {
            "fs_destination_alpha"
        } else {
            "fs_main"
        }
    }
}

#[must_use]
fn submission_shader_flags(key: PipelineKey, alpha_test: AlphaTestPolicy, sphere_map: bool) -> u32 {
    key.shader_flags(alpha_test) | if sphere_map { FLAG_SPHERE_MAP } else { 0 }
}

/// Switches that decide which records exist and how they are drawn. Every one
/// is stated in the capture report, because each changes the picture.
#[derive(Debug, Clone, Copy)]
pub struct SceneOptions {
    /// The sub-camera manager's anti-aliased draw dimensions, as the display
    /// setup initialized them.
    pub sub_camera_dimensions: Option<[u16; 2]>,
    /// The global persistence flag. Only renderer objects whose kept
    /// persistence flags bit 1 is clear receive the polygon alpha cap at
    /// LIGHTSTATE preparation.
    pub polygon_alpha_cap_enabled: bool,
    /// Passed to `scene::BuildOptions`. **True** here, unlike the render
    /// crate's structural-comparison default: the game submits these records
    /// and this pass retains them and reports them rather than dropping them
    /// before they can be counted.
    pub include_shadow: bool,
    /// **True**: dropping an all-blended mesh is a viewer convenience with no
    /// engine counterpart and would be a silent reduction.
    pub include_effects: bool,
    pub backface: BackfacePolicy,
    pub alpha_test: AlphaTestPolicy,
    pub depth: DepthPolicy,

    pub scale_flags: lycoris_render::map_scene::ScaleFlagPolicy,
    /// The GS fog this frame draws with, or `None` for a pass that states none.
    /// `None` is not "no fog authored": it is "no fog state was supplied", and
    /// the two read identically only because a scene with no fog state draws
    /// none. The reference-comparison path always supplies one.
    pub fog: Option<SceneFog>,
    /// Host presentation preference for ordinary 3-D map, actor and particle
    /// images. Engine-owned overlay and framebuffer-copy passes stay fixed.
    pub texture_filter: materials::TextureFilter,
    /// Host presentation preference for **minified** ordinary 3-D map and actor
    /// images: the game's own `TEX1 MXL = 0` sampling, or a generated mip
    /// chain with optional anisotropy. Its default is the process-wide
    /// selection, so every scene-building path picks the user's choice up
    /// without carrying it separately. Particle images keep the game's own
    /// sampler in every mode.
    pub texture_filtering: materials::TextureFiltering,
}

impl Default for SceneOptions {
    fn default() -> Self {
        Self {
            sub_camera_dimensions: None,
            polygon_alpha_cap_enabled: false,
            include_shadow: true,
            include_effects: true,
            backface: BackfacePolicy::default(),
            alpha_test: AlphaTestPolicy::default(),
            depth: DepthPolicy::default(),
            scale_flags: lycoris_render::map_scene::ScaleFlagPolicy::default(),
            fog: None,
            texture_filter: materials::TextureFilter::default(),
            texture_filtering: materials::TextureFiltering::active(),
        }
    }
}

/// What the pass built, for the reduced-effects report and the capture notes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SceneStats {
    /// Paint items, second passes included.
    pub items: usize,

    pub shadow_items: usize,
    pub shadow_triangles: usize,
    /// Triangles in every non-second-pass item.
    pub triangles: usize,
    /// Second rasterisations the paint list emitted.
    pub second_passes: usize,
    /// Records whose GS state came from whatever object was painted before.
    pub inherited_state: usize,
    /// Of those, the ones drawn with depth writes because `ZMSK` is unknown.
    pub unknown_zmsk: usize,
    /// Single-sided records, which `BackfacePolicy::CullBackFaces` culls.
    pub single_sided: usize,
    /// Submissions that write depth (`ZBUF_1.ZMSK == 0`). A scene with none has
    /// no shadow receiver, which is an engine consequence, not a pass defect.
    pub depth_writing: usize,
    /// Resident scene pipeline keys, including playback's finite prewarm set.
    /// This counts GPU resources, not the keys submitted by this picture.
    pub distinct_pipelines: usize,
    /// Whole triangles the near-plane policy rejected on the last render.
    pub rejected_triangles: usize,
    /// Nodes the file spawns hidden and this build therefore never submits.
    pub hidden_at_spawn: usize,

    pub hidden_by_script_items: usize,
    /// Distinct nodes those items belonged to.
    pub hidden_by_script_nodes: usize,

    pub lit_records: usize,
    /// Submissions whose vertex colour came out of `LightState::shade_block` —
    /// lit through the Lambert shader or unlit through the colour-rate shader.
    pub shaded_records: usize,
    /// Submissions that kept their stored colour because no light state could
    /// be assembled for them. Each one is named in the diagnostics.
    pub unshaded_records: usize,
    /// Accepted LIGHTSTATE rows summed over the objects that were shaded.
    pub light_rows: usize,
    /// Distinct objects a LIGHTSTATE was assembled for.
    pub shaded_objects: usize,

    pub authored_scale_flag_packages: usize,

    pub fogged_packages: usize,
    /// Submissions inside those packages.
    pub fogged_records: usize,
    /// Packages that assembled to no paint item and were skipped.
    pub empty_packages: usize,

    pub particle_engines: usize,
    /// Live elements those draws submitted, one quad each.
    pub particle_quads: usize,

    pub particle_partial_spheres: usize,

    pub uv_shift_records: usize,
    pub uv_shift_vertices: usize,
}

impl SceneStats {
    /// Fold one package's figures into a scene's.
    ///
    /// Every field is a per-package count except `distinct_pipelines` and
    /// `rejected_triangles`, which belong to the whole pass and to the last
    /// render; the caller sets those.
    fn accumulate(&mut self, other: &Self) {
        self.items += other.items;
        self.shadow_items += other.shadow_items;
        self.shadow_triangles += other.shadow_triangles;
        self.triangles += other.triangles;
        self.second_passes += other.second_passes;
        self.inherited_state += other.inherited_state;
        self.unknown_zmsk += other.unknown_zmsk;
        self.single_sided += other.single_sided;
        self.depth_writing += other.depth_writing;
        self.hidden_at_spawn += other.hidden_at_spawn;
        self.hidden_by_script_items += other.hidden_by_script_items;
        self.hidden_by_script_nodes += other.hidden_by_script_nodes;
        self.lit_records += other.lit_records;
        self.shaded_records += other.shaded_records;
        self.unshaded_records += other.unshaded_records;
        self.light_rows += other.light_rows;
        self.shaded_objects += other.shaded_objects;
        self.authored_scale_flag_packages += other.authored_scale_flag_packages;
        self.fogged_packages += other.fogged_packages;
        self.fogged_records += other.fogged_records;
        self.empty_packages += other.empty_packages;
        self.uv_shift_records += other.uv_shift_records;
        self.uv_shift_vertices += other.uv_shift_vertices;
    }
}

/// One submission, in build order. Paint order is applied per render.
///
/// `Clone` because a package's content is kept in its own index space and
/// concatenated into the flat submission list, so a content rewrite can
/// re-prepare one package without disturbing the rest.
#[derive(Clone)]
struct SceneItem {
    /// FSS tree ordinal and node, independent of the package's vertex base.
    /// Particle submissions have their own visibility and carry no mesh node.
    node: Option<(usize, u32)>,
    key: PipelineKey,
    material: usize,
    /// Material packet's validated TEX1_1 carry, checked when the persistence filter
    /// consumes the preceding GS state. Inspection can retain unknown packets.
    tex1_1: Result<Option<u64>, String>,
    /// A sphere-map second pass, whose UVs are generated from the camera.
    /// Kept separately from the shader flag so a sphere-only pass can be told
    /// apart when deciding pass boundaries.
    sphere_map: bool,
    /// One-based runtime target this submission samples, when it is a consumer.
    multipass_target: Option<u8>,
    shadow: bool,
    vertex_base: usize,
    vertex_count: usize,
    /// Triangle indices into the shared vertex buffer, in file order.
    triangles: Vec<[u32; 3]>,

    bustup: Option<u8>,
}

#[derive(Default)]
struct NodeVisibility {
    model: u32,
    hidden: Vec<(usize, u32)>,
}

impl NodeVisibility {
    fn includes(&self, model: u32, node: Option<(usize, u32)>) -> bool {
        model != self.model || node.is_none_or(|node| self.hidden.binary_search(&node).is_err())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MultipassSource {
    package: usize,
    tree_segment: usize,
    one_based_index: u8,
    camera_node: usize,
    dimension: u32,
}

struct MultipassImage {
    resolved: wgpu::TextureView,
    colour: wgpu::TextureView,
    depth: wgpu::TextureView,
}

struct MultipassTarget {
    source: MultipassSource,
    image: MultipassImage,
    camera: GameCamera,
    camera_buffer: wgpu::Buffer,
    camera_bind: wgpu::BindGroup,
    snapshot: GsBlendSnapshot,
    snapshot_source: wgpu::BindGroup,
}

#[derive(Default)]
struct MultipassDiscovery {
    sources: Vec<MultipassSource>,
    diagnostics: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BustupDraw {
    pub slot: u8,

    pub offset: [f32; 3],

    pub rotation: [f32; 3],

    pub nudge: [f32; 3],

    pub widescreen: bool,

    pub scissor: Option<[i32; 4]>,
}

/// One tick's frozen live particle elements, shared by `Arc`.
pub type ParticlePage = Arc<Vec<lycoris_engine::particles::SpriteElement>>;

pub struct SceneParticles {
    /// The tick these draws were prepared from, carried so a probe and a
    /// diagnostic can say which tick's particles a picture is actually drawing.
    pub tick: u64,
    /// The published sprite page these quads were read out of, pinned for the
    /// life of the content.
    ///
    /// It is **not** an identity. An earlier revision keyed the uploaded
    /// particle content on `Arc::as_ptr` of this page, on the argument that a
    /// page held alive cannot have its address reused; that is true and still
    /// insufficient, because a *held* address answers "is this the page I
    /// uploaded from", not "is this the picture this tick wants", and it could
    /// not be compared at all by the consumer that decides whether to rewrite —
    /// which is why the particles had to enter
    /// [`crate::playback::FramePacket::content`] as well. The identity is
    /// [`SceneParticles::digest`], a function of the drawn values.
    pub page: Option<ParticlePage>,
    /// One entry per publishing owner, in publication order: the map's tree
    /// first, then each actor's in slot order.
    pub sources: Vec<ParticleSourceDraws>,
    /// Character effect task level 9 publishes fixed world-space ribbon strips.
    pub tails: Vec<lycoris_engine::tail_effects::TailDraw>,
    /// What the preparation refused or could not complete, already named.
    pub notes: Vec<String>,
}

impl SceneParticles {
    /// What this picture's particles **are**:
    /// [`particle_draw::draw_digest`] over every owner's package digest and
    /// every drawn row. Two ticks share it exactly when they would be drawn
    /// identically, so it is safe both as this pass's rewrite key and as the
    /// particle half of [`crate::playback::FramePacket::content`].
    #[must_use]
    pub fn digest(&self) -> u64 {
        let mut digest = particle_draw::draw_digest(
            self.sources
                .iter()
                .map(|source| (source.pack.content_digest.as_str(), source.draws.as_slice())),
        );
        for source in &self.sources {
            digest ^= source.persistence_flags_59d.map_or(0x100, u64::from);
            digest = digest.wrapping_mul(0x0000_0100_0000_01b3);
        }
        if !self.tails.is_empty() {
            for tail in &self.tails {
                tail.fold_digest(&mut |word| {
                    for byte in word.to_le_bytes() {
                        digest ^= u64::from(byte);
                        digest = digest.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                });
            }
        }
        digest
    }
}

fn scene_vertex_usage() -> wgpu::BufferUsages {
    let mut usage = wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST;
    if particle_probe() {
        usage |= wgpu::BufferUsages::COPY_SRC;
    }
    usage
}

pub fn particle_probe() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("LYCORIS_PARTICLE_PROBE").is_some_and(|v| v == "1"))
}

fn map_cloud_probe_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("LYCORIS_MAP_CLOUD_PROBE").is_some())
}

/// The drawn pictures this process has expanded particles for, so a probe line
/// can be matched against the published one.
pub(crate) static PARTICLE_PROBE_FRAME: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// One owner's pinned package and the engine draws prepared from it.
pub struct ParticleSourceDraws {
    pub pack: Arc<lycoris_engine::world::MapParticlePack>,
    pub draws: Vec<EngineDraw>,
    /// The engine's persistence flags from the renderer constructor. Particle
    /// preparation writes bit 1 to the packet's FBA_1, so with the ordinary
    /// main-loop flag every particle pixel stores alpha >= 128 and the
    /// persistence filter's alpha-LESS-128 capture never takes it.
    pub persistence_flags_59d: Option<u8>,
}

/// What one particle content block is a pure function of.
///
/// [`SceneParticles::digest`] — every owner's package digest and every drawn
/// row — so this key changes exactly when the uploaded vertices would. It
/// replaces the published page's **address**, which changed when the page
/// changed but said nothing about whether the content differed, and an address
/// list per pinned source, which said the same thing about the packs. The
/// pinned packs' own identity is checked separately, by `Arc::ptr_eq` against
/// the sources the uploaded content holds: a pack re-allocated with identical
/// bytes has to re-resolve its images even though it draws the same picture.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ParticleKey {
    content: u64,
}

#[derive(Default)]
struct ParticleBuild {
    key: Option<ParticleKey>,
    /// [`SceneParticles::digest`], whatever the key mode: what this content
    /// **is**, for the probe and for a report that has to say whether two
    /// pictures carry the same particles.
    digest: u64,
    /// The tick these rows were published at, for the probe and for a
    /// diagnostic that has to name the particles a picture is carrying.
    tick: u64,
    /// The published page these rows were read out of, pinned for as long as
    /// the content built from it is uploaded. Identity is [`ParticleKey`].
    page: Option<ParticlePage>,
    /// The **centre** of every quad, repeated once per corner.
    ///
    /// This is what the near-plane stage sees, and it is the VU1 program's
    /// rule: the element's position is transformed once and only clip-space
    /// `x`/`y` is perturbed, so all four corners share the centre's `z`/`w`. A
    /// quad is therefore accepted or rejected as a unit.
    positions: Vec<[f32; 3]>,
    /// The expanded corner stream, which is a function of the camera and is
    /// rewritten by [`ScenePass::expand_particles`] whenever the basis moves.
    vertex_bytes: Vec<u8>,
    /// Tail mesh bytes are independent of the picture camera.
    tail_vertex_bytes: Vec<u8>,
    tail_textures: Vec<Option<Arc<lycoris_engine::tail_effects::TailTexture>>>,
    /// Per tail item, the frame it samples, if any.
    tail_screens: Vec<tails::TailFrame>,
    /// Package-local: `vertex_base` and every triangle index start at zero.
    items: Vec<SceneItem>,
    paint: Vec<DrawItem>,
    /// Per item, the image its draw samples and the source digest that keys it.
    images: Vec<Option<particle_draw::ParticleImage>>,
    /// Per item, which of the tick's sources its image is decoded out of.
    item_sources: Vec<usize>,
    /// Kept per-element rows, so a camera change re-expands without
    /// re-preparing the tick.
    draws: Vec<EngineDraw>,
    /// Per submitting draw, in the same order: the shader flag word.
    flags: Vec<u32>,
    // Maximum corner alpha per submitting engine draw, before texture modulation.
    // Tail meshes follow these items and have no inferred bound.
    alpha_peaks: Vec<u8>,
    /// Per source, in the same order as the tick's sources.
    digests: Vec<String>,
    engines: usize,
    quads: usize,

    partial_spheres: usize,
}

impl ParticleBuild {
    fn clear(&mut self) {
        self.key = None;
        self.digest = 0;
        self.tick = 0;
        self.page = None;
        self.positions.clear();
        self.vertex_bytes.clear();
        self.tail_vertex_bytes.clear();
        self.tail_textures.clear();
        self.tail_screens.clear();
        self.items.clear();
        self.paint.clear();
        self.images.clear();
        self.item_sources.clear();
        self.draws.clear();
        self.flags.clear();
        self.alpha_peaks.clear();
        self.digests.clear();
        self.engines = 0;
        self.quads = 0;
        self.partial_spheres = 0;
    }

    fn clone_from_source(&mut self, source: &Self) {
        self.key.clone_from(&source.key);
        self.digest = source.digest;
        self.tick = source.tick;
        self.page.clone_from(&source.page);
        self.positions.clone_from(&source.positions);
        self.vertex_bytes.clone_from(&source.vertex_bytes);
        self.tail_vertex_bytes.clone_from(&source.tail_vertex_bytes);
        self.tail_textures.clone_from(&source.tail_textures);
        self.tail_screens.clone_from(&source.tail_screens);
        self.items.clone_from(&source.items);
        self.paint.clone_from(&source.paint);
        self.images.clone_from(&source.images);
        self.item_sources.clone_from(&source.item_sources);
        self.draws.clone_from(&source.draws);
        self.flags.clone_from(&source.flags);
        self.alpha_peaks.clone_from(&source.alpha_peaks);
        self.digests.clone_from(&source.digests);
        self.engines = source.engines;
        self.quads = source.quads;
        self.partial_spheres = source.partial_spheres;
    }

    fn index_capacity(&self) -> usize {
        self.items.iter().map(|item| item.triangles.len() * 3).sum()
    }
}

fn apply_particle_colour_rates(
    lights: Option<&materials::LightBindings>,
    build: &mut ParticleBuild,
    diagnostics: &mut Vec<String>,
) {
    // `LYCORIS_PARTICLE_COLOUR_RATE=off` is this rule's measurement switch, the
    // same kind as `LYCORIS_PARTICLE_DRAW=off` and `LYCORIS_LIGHT_RATE=day`: a
    // before/after pair has to come out of **one** binary, or the two columns
    // are not comparable. It is never an acceptance configuration, and the
    // picture says which it ran under.
    if std::env::var_os("LYCORIS_PARTICLE_COLOUR_RATE")
        .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("off"))
    {
        if !build.draws.is_empty() {
            diagnostics.push(
                "particles.colour-rate-ablated: LYCORIS_PARTICLE_COLOUR_RATE=off; particle colour scaling not applied"
                    .to_owned(),
            );
        }
        return;
    }
    let mut applied: Vec<String> = Vec::new();
    for draw in &mut build.draws {
        let light_rate = lights.and_then(|bindings| {
            let state = match bindings.object_state(draw.light_mask, draw.position) {
                Ok(state) => state,
                Err(error) => {
                    diagnostics.push(format!(
                        "particles.colour-rate-refused: {} ({error}); light-manager factor omitted",
                        draw.label
                    ));
                    return None;
                }
            };
            particle_draw::colour_rate(particle_draw::EngineShading {
                lit: draw.lit,
                light_rate: draw.light_rate,
                colours: state.state.colours,
                ambient: state.state.ambient,
                base_colour: state.state.base_colour,
            })
        });
        let rate = combined_particle_colour_rate(draw.programmable_colour_rate, light_rate);
        draw.apply_colour_rate(rate);
        if let Some(rate) = rate
            && !draw.elements.is_empty()
        {
            applied.push(format!(
                "{} lit={} light_rate={} rate=({:.4}, {:.4}, {:.4}, {:.4})",
                draw.label, draw.lit, draw.light_rate, rate[0], rate[1], rate[2], rate[3]
            ));
        }
    }
    if !applied.is_empty() {
        diagnostics.push(format!(
            "particles.colour-rate: {} engine(s) had their colour rate applied on the host before the sprite loop reads their colour: {applied:?}",
            applied.len()
        ));
    }
    // The rate is a light-manager value, not a pool value, so it is **not** in
    // `SceneParticles::digest`. Fold it into this build's own rewrite key, or a
    // picture whose pool is unchanged while its lights move would keep the
    // previous picture's uploaded colours.
    let mut mixed = build.digest;
    for draw in &build.draws {
        for lane in draw.colour_rate.into_iter().flatten() {
            mixed ^= u64::from(lane.to_bits());
            mixed = mixed.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    build.digest = mixed;
    build.key = Some(ParticleKey { content: mixed });
}

fn combined_particle_colour_rate(
    programmable: [f32; 4],
    light: Option<[f32; 4]>,
) -> Option<[f32; 4]> {
    match light {
        Some(light) => Some(std::array::from_fn(|lane| light[lane] * programmable[lane])),
        None if programmable != [1.0; 4] => Some(programmable),
        None => None,
    }
}

fn build_particle_content(
    particles: &SceneParticles,
    options: SceneOptions,
    lights: Option<&materials::LightBindings>,
    diagnostics: &mut Vec<String>,
    build: &mut ParticleBuild,
) -> io::Result<()> {
    build.clear();
    build
        .digests
        .try_reserve(particles.sources.len())
        .map_err(other)?;
    for source in &particles.sources {
        build.digests.push(source.pack.content_digest.clone());
    }
    build.page.clone_from(&particles.page);
    build.tick = particles.tick;
    build.digest = particles.digest();
    build.key = Some(ParticleKey {
        content: build.digest,
    });
    for source in &particles.sources {
        build.draws.extend(source.draws.iter().cloned());
    }
    // The VU colour-rate stage runs on the whole element stream before the
    // particle loop reads one colour, so the rate is folded here — into the
    // kept draws `expand_particle_corners` writes from — and not into the
    // paint items below, which carry no colour.
    apply_particle_colour_rates(lights, build, diagnostics);
    for (source_index, draw) in particles
        .sources
        .iter()
        .enumerate()
        .flat_map(|(index, source)| source.draws.iter().map(move |draw| (index, draw)))
    {
        build.engines += 1;
        if !draw.sphere_complete {
            build.partial_spheres += 1;
        }
        if draw.elements.is_empty() {
            continue;
        }
        let state = lycoris_render::sprites::SpriteState::new(draw.blend);
        let paint = DrawItem {
            name: Some(draw.label.clone()),
            model_index: draw.model_index,
            node_index: draw.node_index,
            record_index: 0,
            render_pass: draw.render_pass,
            clone_passes: draw.clone_passes,
            bucket: draw.bucket,
            blend: draw.blend,
            texture: None,
            triangles: u32::try_from(draw.elements.len() * 2).map_err(other)?,
            inherits_state: false,
            textured: draw.textured,
            two_sided: state.two_sided,
            // `ZBUF_1.ZMSK`: every particle renderer's first chunk sends the
            // camera's ZMSK 1 pair when its depth-write mask is set
            // (`particle_draw::depth_write_masked`). Only an engine whose bytes
            // did not resolve keeps `SpriteState`'s blended rule. Stating it
            // is the point: an unknown `ZMSK` writes depth.
            zmsk: Some(draw.zmsk.unwrap_or(state.zmsk)),
            lit: false,
            scissoring: false,
            second_pass: false,
            uv_source: UvSource::Stored,
            shadow: false,
            screen_locked: draw.screen_locked,
            colour_sum: 0.0,
            sphere: Some(draw.sphere),
            forced_sort_depth: None,
            transparent_tail: false,
        };
        // The same two functions every mesh submission uses, so a particle and
        // a record with the same state cannot end up on different pipelines.
        let key = PipelineKey::from_item(&paint, options.backface);
        let mut flags = key.shader_flags(options.alpha_test)
            | framebuffer_alpha_flag(particles.sources[source_index].persistence_flags_59d);
        match draw.shape {
            // A GS raster pixel, after projection.
            particle_draw::ElementShape::Point => flags |= FLAG_PARTICLE_POINT,
            particle_draw::ElementShape::LineStrip => flags |= FLAG_PARTICLE_LINE,
            // The capture under the fragment, as the screen-UV shader reads
            // it, with the filter's own scale (attribute arm 5: TRISTRIP | TME).
            particle_draw::ElementShape::FilterSprite { .. } => {
                flags |= FLAG_SCREEN_CAPTURE | FLAG_PARTICLE_FILTER;
            }
            _ => {}
        }
        let vertex_base = build.positions.len();
        let count = draw
            .elements
            .len()
            .checked_mul(4)
            .ok_or_else(|| other("particle vertex overflow"))?;
        build.positions.try_reserve(count).map_err(other)?;
        let mut triangles = Vec::new();
        triangles
            .try_reserve_exact(draw.elements.len() * 2)
            .map_err(other)?;
        let mut peak = 0u8;
        for (index, element) in draw.elements.iter().enumerate() {
            // quad_for uses the same endpoint colours for every camera.
            peak = peak.max(element.colour[3] as u8);
            if let Some(tail) = element.tail_colour {
                peak = peak.max(tail[3] as u8);
            }
            let base = u32::try_from(vertex_base + index * 4).map_err(other)?;
            // The centre, once per corner: the near-plane stage and the depth
            // key see what VU1 sees.
            for _ in 0..4 {
                build.positions.push(element.centre);
            }
            triangles.push([base, base + 1, base + 2]);
            triangles.push([base + 1, base + 2, base + 3]);
        }
        build.alpha_peaks.try_reserve(1).map_err(other)?;
        build.alpha_peaks.push(peak);
        build.quads += draw.elements.len();
        build.items.try_reserve(1).map_err(other)?;
        build.items.push(SceneItem {
            node: None,
            key,
            // Symbolic until the GPU owner resolves the image.
            material: 0,
            tex1_1: Ok(None),
            sphere_map: false,
            multipass_target: None,
            shadow: false,
            vertex_base,
            vertex_count: count,
            triangles,
            bustup: None,
        });
        build.images.try_reserve(1).map_err(other)?;
        build.images.push(draw.image);
        build.item_sources.try_reserve(1).map_err(other)?;
        build.item_sources.push(source_index);
        build.flags.try_reserve(1).map_err(other)?;
        build.flags.push(flags);
        build.paint.try_reserve(1).map_err(other)?;
        build.paint.push(paint);
    }
    tails::append_content(&particles.tails, options, build)?;
    // The corner stream needs a camera, which this stage does not have. It is
    // sized here so assembly's offsets are final, and written by
    // `ScenePass::expand_particles` before the first picture is encoded.
    build
        .vertex_bytes
        .try_reserve_exact(build.positions.len() * VERTEX_STRIDE as usize)
        .map_err(other)?;
    build
        .vertex_bytes
        .resize(build.positions.len() * VERTEX_STRIDE as usize, 0);
    Ok(())
}

/// Line particles transform each stream vertex by the object's view matrix
/// and then the camera's clip matrix. The `CLIPw.xyz` test accepts a vertex
/// when every lane of `clip.xyz` lies in `[-|w|, +|w|]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ParticleClip {
    /// World to game view (z forward), [`GameCamera::clip_rows`] of the
    /// identity model.
    view: [[f32; 4]; 3],
    /// [`GameCamera::clip_matrix`], the camera's clip matrix.
    clip: [[f32; 4]; 4],
}

impl ParticleClip {
    pub(crate) fn from_camera(camera: &GameCamera) -> io::Result<Self> {
        const IDENTITY: [[f32; 4]; 4] = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        Ok(Self {
            view: camera.clip_rows(&IDENTITY),
            clip: camera.clip_matrix()?,
        })
    }

    #[cfg(test)]
    pub(crate) fn from_rows(view: [[f32; 4]; 3], clip: [[f32; 4]; 4]) -> Self {
        Self { view, clip }
    }

    /// No clip flag: the vertex is within the clip matrix's box.
    pub(crate) fn inside(&self, point: [f32; 3]) -> bool {
        let row = |r: [f32; 4]| r[0] * point[0] + r[1] * point[1] + r[2] * point[2] + r[3];
        let view = [row(self.view[0]), row(self.view[1]), row(self.view[2]), 1.0];
        let clip: [f32; 4] = std::array::from_fn(|lane| {
            let r = self.clip[lane];
            r[0] * view[0] + r[1] * view[1] + r[2] * view[2] + r[3] * view[3]
        });
        let w = clip[3].abs();
        clip[..3].iter().all(|lane| (-w..=w).contains(lane))
    }
}

/// Per-camera inputs of the particle corner stream beyond the billboard.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct ParticleFrame {
    /// The game camera's clip judgement; `None` (inspection camera, or a
    /// degenerate clip window) leaves every segment to host clipping.
    pub clip: Option<ParticleClip>,
    /// The sub camera's, for engines that take their owner's camera.
    pub locked_clip: Option<ParticleClip>,
    /// The filter texture's latest capture mode.
    pub capture_mode: u8,
}

/// Write one tick's particle corners for one camera basis.
///
/// `right`/`up` are
/// [`lycoris_render::particle_draw::camera_billboard_axes`] of the view the
/// picture is drawn from. The quad follows the selected VU particle program;
/// ordinary sprites use `M = R(theta) . diag(Sx, Sy)`, renderer 4 supplies its
/// head/tail ribbon, and renderer 6 is camera-independent. Each GS corner
/// colour is one whole byte per lane: record modulation and the VU colour-rate
/// stage are already applied, and the VU's `ftoi0` truncation is reproduced.
/// `locked` is the sub camera's billboard basis: an engine that takes its
/// owner's specified camera faces that camera, not the game camera.
fn expand_particle_corners(
    build: &ParticleBuild,
    right: [f32; 3],
    up: [f32; 3],
    locked: Option<([f32; 3], [f32; 3])>,
    frame: ParticleFrame,
    out: &mut Vec<u8>,
) -> io::Result<()> {
    out.clear();
    let mut submitting = build
        .draws
        .iter()
        .filter(|draw| !draw.elements.is_empty())
        .zip(&build.flags);
    for (draw, &flags) in &mut submitting {
        let (right, up) = locked.filter(|_| draw.screen_locked).unwrap_or((right, up));
        let clip = if draw.screen_locked && locked.is_some() {
            frame.locked_clip
        } else {
            frame.clip
        };
        for element in &draw.elements {
            let mut quad = element.quad_for(draw.shape, right, up);
            match draw.shape {
                // `fcand 0xFFF` after each CLIPw: a
                // vertex is stored with ADC when either end of its segment
                // has a clip flag, so the segment draws nothing. Unwidened,
                // the host quad has no area.
                particle_draw::ElementShape::LineStrip => {
                    let tail = element.tail.unwrap_or(element.centre);
                    let dropped =
                        clip.is_some_and(|clip| !clip.inside(element.centre) || !clip.inside(tail));
                    if dropped {
                        quad.uvs = [[0.0; 2]; 4];
                    }
                }
                // ST/Q adds the engine offset to the screen mapping.
                // `uv` carries the offset in native GS pixels.
                particle_draw::ElementShape::FilterSprite { uv_offset, .. } => {
                    quad.uvs =
                        [particle_draw::filter_uv_offset_pixels(uv_offset, frame.capture_mode); 4];
                }
                _ => {}
            }
            // The normal lanes carry what vs_main and the fragment stage need
            // beyond the corner: a segment's other end, or a filter sprite's
            // UV scale.
            let normals = match draw.shape {
                particle_draw::ElementShape::LineStrip => {
                    Some(std::array::from_fn(|corner| quad.corners[corner ^ 2]))
                }
                particle_draw::ElementShape::FilterSprite { uv_scale, .. } => {
                    let [x, y] = particle_draw::filter_uv_scale(uv_scale, element.rotation);
                    Some([[x, y, 0.0]; 4])
                }
                _ => None,
            };
            append_particle_quad(&quad, flags, normals, out);
        }
    }
    out.extend_from_slice(&build.tail_vertex_bytes);
    if out.len() != build.positions.len() * VERTEX_STRIDE as usize {
        return Err(other("particle corner stream and position lengths differ"));
    }
    Ok(())
}

fn append_particle_quad(
    quad: &lycoris_render::sprites::SpriteQuad,
    flags: u32,
    normals: Option<[[f32; 3]; 4]>,
    out: &mut Vec<u8>,
) {
    for corner in 0..4 {
        let colour: [u8; 4] =
            std::array::from_fn(|lane| quad.colours[corner][lane].clamp(0.0, 255.0) as u8);
        let mut word = [0u8; VERTEX_STRIDE as usize];
        for (slot, value) in word
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(quad.corners[corner].iter().chain(&quad.uvs[corner]))
        {
            *slot = value.to_le_bytes();
        }
        word[20..24].copy_from_slice(&colour);
        word[24..28].copy_from_slice(&flags.to_le_bytes());
        if flags & FLAG_PARTICLE_POINT != 0 {
            // A GS POINT has no world-space width. Its four host vertices
            // share one position and encode raster-pixel corners for vs_main.
            word[28..32].copy_from_slice(&((corner & 1) as f32).to_le_bytes());
            word[32..36].copy_from_slice(&((corner >> 1) as f32).to_le_bytes());
        } else if let Some(normals) = normals {
            for (lane, value) in normals[corner].iter().enumerate() {
                word[28 + lane * 4..32 + lane * 4].copy_from_slice(&value.to_le_bytes());
            }
        }
        out.extend_from_slice(&word);
    }
}

/// Resolve each particle submission's image on the GPU owner's thread.
fn resolve_particle_materials(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    library: &mut MaterialLibrary,
    sources: &[Arc<lycoris_engine::world::MapParticlePack>],
    build: &mut ParticleBuild,
) -> io::Result<()> {
    if build.items.is_empty() {
        return Ok(());
    }
    if sources.len() != build.digests.len() {
        return Err(other("particle source count differs from prepared content"));
    }
    for (pack, digest) in sources.iter().zip(&build.digests) {
        if pack.content_digest != *digest {
            return Err(other("particle source differs from prepared content"));
        }
    }
    for (((item, image), owner), flags) in build
        .items
        .iter_mut()
        .zip(&build.images)
        .zip(&build.item_sources)
        .zip(&build.flags)
    {
        let pack = sources
            .get(*owner)
            .ok_or_else(|| other("particle content names missing source pack"))?;
        item.material = match image {
            // The particle engine looks up the FilterTexture name
            // (0x4674404C) and binds the filter texture's capture, the frame
            // painted before bucket 8.
            None if flags & FLAG_PARTICLE_FILTER != 0 => library.filter_texture_material()?,
            Some(image) => library.resolve_particle(
                device,
                queue,
                materials::ParticleImageRequest {
                    source: &pack.package,
                    digest: &pack.content_digest,
                    fis_offset: image.fis_offset,
                    csa: image.csa,

                    address: materials::AddressMode::Repeat,
                },
            )?,
            None => 0,
        };
    }
    tails::resolve_materials(device, queue, library, build)?;
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SceneDrawStats {
    pub logical_draws: u64,
    pub draw_calls: u64,
    pub pipeline_sets: u64,
    pub material_sets: u64,
}

/// One row of [`ScenePass::draw_outcomes`]:
/// `(model_index, node_index, record_index, triangles, kept triangles)`.
pub type DrawOutcome = (u32, u32, u32, u32, usize);

/// Reusable per-render buffers. Held behind a `RefCell` so `render` keeps the
/// `&self` signature the capture path and the viewport already call.
#[derive(Default)]
struct ClipState {
    /// GPU index-buffer offset of this camera's compacted CPU index stream.
    index_base: usize,
    /// Exact rows uploaded for this camera, absent for synthetic/unknown data.
    clip_rows: Option<[[f32; 4]; 4]>,
    sub_camera_clip_rows: Option<[[f32; 4]; 4]>,
    sub_camera_records: Vec<ClipRecord>,
    sub_camera_indices: Vec<usize>,
    sub_camera_diagnostics: Vec<RecordDiagnostic>,
    scratch: ClipScratch,
    ordered: Vec<u32>,
    output: Vec<u32>,
    records: Vec<ClipRecord>,
    diagnostics: Vec<RecordDiagnostic>,
    bases: Vec<usize>,
    counts: Vec<usize>,
    starts: Vec<usize>,
    /// `(item index, first index, index count)` in submission order.
    draws: Vec<(usize, u32, u32)>,
    rejected: usize,
    /// Position in `draws` the shadow resolve is inserted at, from
    /// `PaintList::shadow_resolve_index`. `None` means no receiver.
    resolve_at: Option<usize>,
}

/// A zero-alpha triangle with the packed GS alpha test enabled cannot write
/// colour, FBA or depth: shade_fragment discards before those operations.
/// Use the same kept package/index mapping as alpha_probe::triangle_bin.
/// Camera-late Fresnel and particles do not use these final kept bytes.
fn alpha_test_discards_triangle(
    builds: &[PackageBuild],
    offsets: &[PackageOffsets],
    particle_item_base: usize,
    items: &[SceneItem],
    state: &ClipState,
    item_index: usize,
    triangle: u32,
) -> bool {
    let Some(item) = items.get(item_index) else {
        return false;
    };
    if item.shadow
        || !matches!(item.key.blend, BlendMode::Alpha | BlendMode::DestinationAdd)
        || item_index >= particle_item_base
    {
        return false;
    }
    let Some(package) = offsets
        .partition_point(|offset| offset.item_base <= item_index)
        .checked_sub(1)
    else {
        return false;
    };
    let Some((build, offset)) = builds.get(package).zip(offsets.get(package)) else {
        return false;
    };
    let Some(local_item) = item_index
        .checked_sub(offset.item_base)
        .and_then(|index| build.items.get(index))
    else {
        return false;
    };
    let Some(begin) = usize::try_from(triangle)
        .ok()
        .and_then(|index| index.checked_sub(state.index_base))
    else {
        return false;
    };
    let Some(indices) = begin
        .checked_add(3)
        .and_then(|end| state.output.get(begin..end))
    else {
        return false;
    };
    for &index in indices {
        let Some(local) = usize::try_from(index)
            .ok()
            .and_then(|index| index.checked_sub(offset.vertex_base))
        else {
            return false;
        };
        if local
            .checked_sub(local_item.vertex_base)
            .is_none_or(|relative| relative >= local_item.vertex_count)
        {
            return false;
        }
        let Some(begin) = local.checked_mul(VERTEX_STRIDE_BYTES) else {
            return false;
        };
        let Some(bytes) = begin
            .checked_add(VERTEX_STRIDE_BYTES)
            .and_then(|end| build.vertex_bytes.get(begin..end))
        else {
            return false;
        };
        let flags = u32::from_le_bytes(bytes[24..28].try_into().expect("packed vertex flags"));
        let known_flags = FLAG_TEXTURED
            | FLAG_PREMULTIPLY
            | FLAG_ALPHA_TEST
            | FLAG_FOGGED
            | FLAG_SPHERE_MAP
            | FLAG_DESTINATION_ADD
            | FLAG_GS_ADD_TRUNCATE
            | FLAG_GS_SUBTRACT_CEIL
            | FLAG_FRAMEBUFFER_ALPHA
            | FLAG_UV_ISLAND;
        if flags & FLAG_ALPHA_TEST == 0
            || flags & !known_flags != 0
            || (flags & FLAG_TEXTURED != 0) != item.key.textured
            || bytes[COLOUR_LANE_OFFSET + 3] != 0
        {
            return false;
        }
        if build.reflect_records.iter().any(|record| {
            record.fresnel.is_some()
                && local
                    .checked_sub(record.vertex_base)
                    .is_some_and(|relative| relative < record.positions.len())
        }) {
            return false;
        }
    }
    true
}

/// Which part of the prepared submission order one colour pass records.
///
/// A character's shadow is resolved at an insertion point in the object
/// manager's list — after the background receivers and before the
/// characters (`paint.rs::shadow_resolve_index`) — so the colour pass is
/// recorded in two spans with the counter/stencil/resolve pass between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(test)]
pub enum SceneSpan {
    All,
    BeforeResolve,
    AfterResolve,
}

#[cfg(test)]
impl SceneSpan {
    /// The half-open range of the prepared submission order this span covers.
    ///
    /// `resolve_at` is `PaintList::shadow_resolve_index`'s answer. `None` means
    /// no receiver, and then there is no insertion point at all: the whole list
    /// is "before" and nothing is "after", so a caller that splits anyway still
    /// paints every submission exactly once.
    #[must_use]
    pub fn range(self, len: usize, resolve_at: Option<usize>) -> std::ops::Range<usize> {
        let split = resolve_at.unwrap_or(len).min(len);
        match self {
            Self::All => 0..len,
            Self::BeforeResolve => 0..split,
            Self::AfterResolve => split..len,
        }
    }
}

/// Split an ordered submission range so each selected index is a singleton and
/// every run between selected indices stays contiguous. Keeping absolute
/// submission coordinates lets callers partition filter-order slices without
/// translating them through a whole-scene span.
fn isolate_ranges(
    span: std::ops::Range<usize>,
    mut selected: impl FnMut(usize) -> bool,
) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut ordinary_start = span.start;
    for index in span.clone() {
        if selected(index) {
            if ordinary_start < index {
                ranges.push(ordinary_start..index);
            }
            ranges.push(index..index + 1);
            ordinary_start = index + 1;
        }
    }
    if ordinary_start < span.end {
        ranges.push(ordinary_start..span.end);
    }
    // An empty slice can still own a clear/load and resolve render pass.
    if ranges.is_empty() {
        ranges.push(span);
    }
    ranges
}

/// One render-pass unit from the canonical prepared submission order.
///
/// `indices` names whole consecutive triangles inside the single submission in
/// `submissions`. The production DX12 path uses one three-index range per pass;
/// the opt-in disjoint diagnostic may retain several proven-disjoint triangles.
/// Ordinary ranges leave it `None` and emit complete submissions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScenePassRange {
    submissions: std::ops::Range<usize>,
    indices: Option<std::ops::Range<u32>>,
}

impl From<std::ops::Range<usize>> for ScenePassRange {
    fn from(submissions: std::ops::Range<usize>) -> Self {
        Self {
            submissions,
            indices: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PassIsolation {
    Ordinary,
    Submission,
    Triangles,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrianglePassMode {
    Sphere,
    Add,
    Blend,
    All,
}

fn scene_pass_isolation(
    count: u32,
    shadow: bool,
    blend: BlendMode,
    sphere_map: bool,
    mode: TrianglePassMode,
) -> PassIsolation {
    if count == 0 || shadow {
        return PassIsolation::Ordinary;
    }
    let split_triangles = match mode {
        TrianglePassMode::Sphere => sphere_map,
        TrianglePassMode::Add => blend == BlendMode::Add,
        TrianglePassMode::Blend => blend != BlendMode::Opaque,
        TrianglePassMode::All => true,
    };
    if split_triangles {
        PassIsolation::Triangles
    } else if blend != BlendMode::Opaque {
        PassIsolation::Submission
    } else {
        PassIsolation::Ordinary
    }
}

/// Preserve a prepared order while replacing selected submissions with one
/// pass unit per indexed triangle. This never mutates `ClipState::draws`, so
/// shadow/filter insertion coordinates and near-clip diagnostics keep their
/// canonical one-entry-per-record meaning.
/// Triangles an ordinary unit may hold and still wait behind Alpha layers.
const DEFERRED_TRIANGLE_LIMIT: u32 = 4096;

/// Whether any footprint of `a` meets any of `b`; empty ones meet nothing.
fn bounds_meet(a: &[PixelBounds], b: &[PixelBounds]) -> bool {
    a.iter()
        .filter(|x| !x.is_empty())
        .any(|x| b.iter().any(|y| !y.is_empty() && x.overlaps(*y)))
}

/// Ordinary units waiting behind pending Alpha layers, their footprints and
/// the pending layers' footprints.
#[derive(Default)]
struct Waiting {
    units: Vec<ScenePassRange>,
    ordinary: Vec<PixelBounds>,
    alpha: Vec<PixelBounds>,
    bounded: usize,
}

impl Waiting {
    /// After the pending layers: the waiting units as one pass.
    fn flush(&mut self, result: &mut Vec<Vec<ScenePassRange>>) {
        if !self.units.is_empty() {
            result.push(std::mem::take(&mut self.units));
        }
        self.ordinary.clear();
        self.alpha.clear();
        self.bounded = 0;
    }
}

fn isolate_pass_ranges(
    draws: &[(usize, u32, u32)],
    span: std::ops::Range<usize>,
    mut isolation: impl FnMut(usize, (usize, u32, u32)) -> io::Result<PassIsolation>,
) -> io::Result<Vec<ScenePassRange>> {
    let selected = draws
        .get(span.clone())
        .ok_or_else(|| other("submission span is outside the prepared order"))?;
    let mut ranges = Vec::new();
    let mut ordinary_start = span.start;
    for (relative, &draw) in selected.iter().enumerate() {
        let index = span.start + relative;
        let kind = isolation(index, draw)?;
        if kind == PassIsolation::Ordinary {
            continue;
        }
        if ordinary_start < index {
            ranges.push((ordinary_start..index).into());
        }
        if kind == PassIsolation::Submission {
            ranges.push((index..index + 1).into());
        } else {
            let (_, start, count) = draw;
            if count % 3 != 0 {
                return Err(other("prepared submission has a partial triangle"));
            }
            let end = start
                .checked_add(count)
                .ok_or_else(|| other("submission index range overflow"))?;
            for triangle in (start..end).step_by(3) {
                let triangle_end = triangle
                    .checked_add(3)
                    .ok_or_else(|| other("triangle index range overflow"))?;
                ranges.push(ScenePassRange {
                    submissions: index..index + 1,
                    indices: Some(triangle..triangle_end),
                });
            }
        }
        ordinary_start = index + 1;
    }
    if ordinary_start < span.end {
        ranges.push((ordinary_start..span.end).into());
    }
    // An empty slice can still own a clear/load and resolve render pass.
    if ranges.is_empty() {
        ranges.push(span.into());
    }
    Ok(ranges)
}

/// Greedily combine consecutive triangles whose conservative fragment-quad
/// footprints cannot intersect. The returned index ranges remain contiguous,
/// so their draw order and source index stream are unchanged.
fn group_disjoint_triangles(
    start: u32,
    count: u32,
    bounds: impl FnMut(u32) -> Option<PixelBounds>,
) -> io::Result<(Vec<std::ops::Range<u32>>, DisjointPassStats)> {
    group_disjoint_footprints(
        start,
        count,
        bounds,
        PixelBounds::is_empty,
        PixelBounds::overlaps,
    )
}

fn group_disjoint_footprints<T: Copy>(
    start: u32,
    count: u32,
    mut bounds: impl FnMut(u32) -> Option<T>,
    is_empty: impl Fn(T) -> bool,
    overlaps: impl Fn(T, T) -> bool,
) -> io::Result<(Vec<std::ops::Range<u32>>, DisjointPassStats)> {
    if !count.is_multiple_of(3) {
        return Err(other("prepared submission has a partial triangle"));
    }
    let end = start
        .checked_add(count)
        .ok_or_else(|| other("submission index range overflow"))?;
    let mut ranges = Vec::new();
    let mut footprints = Vec::new();
    footprints
        .try_reserve_exact(MAX_DISJOINT_TRIANGLES_PER_PASS)
        .map_err(other)?;
    let mut stats = DisjointPassStats {
        source_triangles: (count / 3) as usize,
        ..DisjointPassStats::default()
    };
    let mut group_start = start;
    for triangle in (start..end).step_by(3) {
        let Some(footprint) = bounds(triangle) else {
            if group_start < triangle {
                ranges.push(group_start..triangle);
                let grouped = ((triangle - group_start) / 3) as usize;
                stats.max_group = stats.max_group.max(grouped);
            }
            let triangle_end = triangle
                .checked_add(3)
                .ok_or_else(|| other("triangle index range overflow"))?;
            ranges.push(triangle..triangle_end);
            stats.max_group = stats.max_group.max(1);
            stats.uncertain_triangles = stats.uncertain_triangles.saturating_add(1);
            footprints.clear();
            group_start = triangle_end;
            continue;
        };
        if is_empty(footprint) {
            stats.offscreen_triangles = stats.offscreen_triangles.saturating_add(1);
            // An empty footprint cannot constrain a later primitive. Keep its
            // indices in order without filling the bounded overlap work list.
            continue;
        }
        if footprints.len() == MAX_DISJOINT_TRIANGLES_PER_PASS
            || footprints
                .iter()
                .any(|prior: &T| overlaps(*prior, footprint))
        {
            ranges.push(group_start..triangle);
            let grouped = ((triangle - group_start) / 3) as usize;
            stats.max_group = stats.max_group.max(grouped);
            footprints.clear();
            group_start = triangle;
        }
        footprints.push(footprint);
    }
    if group_start < end {
        ranges.push(group_start..end);
        let grouped = ((end - group_start) / 3) as usize;
        stats.max_group = stats.max_group.max(grouped);
    }
    stats.saved_passes = stats.source_triangles.saturating_sub(ranges.len());
    Ok((ranges, stats))
}

/// Preserve every overlapping primitive's order, while allowing independent
/// triangles to share an earlier destination snapshot. Limit the scheduling
/// window so dense meshes cannot introduce unbounded quadratic CPU work.
#[cfg(test)]
fn layer_disjoint_footprints<T: Copy>(
    start: u32,
    count: u32,
    mut coverage: impl FnMut(u32) -> Option<T>,
    is_empty: impl Fn(T) -> bool,
    overlaps: impl Fn(T, T) -> bool,
) -> io::Result<(Vec<Vec<std::ops::Range<u32>>>, DisjointPassStats)> {
    if !count.is_multiple_of(3) {
        return Err(other("prepared submission has a partial triangle"));
    }
    let end = start
        .checked_add(count)
        .ok_or_else(|| other("submission index range overflow"))?;
    let mut result = Vec::new();
    let mut layers: Vec<Vec<std::ops::Range<u32>>> = Vec::new();
    let mut preceding: Vec<(T, usize)> = Vec::new();
    let mut stats = DisjointPassStats {
        source_triangles: (count / 3) as usize,
        ..DisjointPassStats::default()
    };
    for triangle in (start..end).step_by(3) {
        let footprint = coverage(triangle);
        if footprint.is_some_and(&is_empty) {
            stats.offscreen_triangles += 1;
            continue;
        }
        if preceding.len() == MAX_DISJOINT_TRIANGLES_PER_PASS || footprint.is_none() {
            result.append(&mut layers);
            preceding.clear();
        }
        let Some(footprint) = footprint else {
            result.push(vec![triangle..triangle + 3]);
            stats.uncertain_triangles += 1;
            continue;
        };
        let layer = preceding
            .iter()
            .filter(|(prior, _)| overlaps(*prior, footprint))
            .map(|(_, layer)| layer + 1)
            .max()
            .unwrap_or(0);
        while layers.len() <= layer {
            layers.push(Vec::new());
        }
        if let Some(last) = layers[layer].last_mut().filter(|last| last.end == triangle) {
            last.end += 3;
        } else {
            layers[layer].push(triangle..triangle + 3);
        }
        preceding.push((footprint, layer));
    }
    result.append(&mut layers);
    stats.max_group = result
        .iter()
        .map(|ranges| {
            ranges
                .iter()
                .map(|range| ((range.end - range.start) / 3) as usize)
                .sum()
        })
        .max()
        .unwrap_or(0);
    stats.saved_passes = stats.source_triangles.saturating_sub(result.len());
    Ok((result, stats))
}

// These limits bound host scheduling work, never scene content. Reaching any
// limit emits the pending layers and starts a new exact destination snapshot.
/// The smallest feedback tile; see [`feedback_tile_pixels`].
const FEEDBACK_TILE_PIXELS: f64 = 64.0;
const MAX_FEEDBACK_TILE_MEMBERS: usize = 64;
const MAX_FEEDBACK_WINDOW_TRIANGLES: usize = 4096;
const MAX_FEEDBACK_FOOTPRINT_TILES: usize = 256;
const MAX_FEEDBACK_WINDOW_MEMBERSHIPS: usize = 16_384;

/// The feedback tile size for a target: 64 pixels, doubled until the whole
/// target spans at most [`MAX_FEEDBACK_FOOTPRINT_TILES`] tiles. Content grows
/// with the resolution, so the grid keeps the density it has at 720 lines and
/// a triangle covering most of the picture stays an ordinary footprint rather
/// than a pass break drawn as its own layer.
fn feedback_tile_pixels(target: [u32; 2]) -> f64 {
    let tiles =
        |tile: f64| (f64::from(target[0]) / tile).ceil() * (f64::from(target[1]) / tile).ceil();
    let mut tile = FEEDBACK_TILE_PIXELS;
    while tiles(tile) > MAX_FEEDBACK_FOOTPRINT_TILES as f64 {
        tile *= 2.0;
    }
    tile
}

#[derive(Clone, Copy)]
struct FeedbackTiles {
    minimum: [u32; 2],
    maximum: [u32; 2],
}

impl FeedbackTiles {
    fn covering(bounds: PixelBounds, tile: f64) -> Option<Self> {
        let mut minimum = [0; 2];
        let mut maximum = [0; 2];
        for axis in 0..2 {
            let low = bounds.minimum[axis];
            let high = bounds.maximum[axis];
            if !low.is_finite() || !high.is_finite() || low < 0.0 || low >= high {
                return None;
            }
            // Division by a power of two is exact for the kept finite
            // integral pixel bounds. Half-open touching tiles need not share
            // an entry; every positive-area bounds overlap necessarily does.
            let first = (low / tile).floor();
            let after_last = (high / tile).ceil();
            if after_last > f64::from(u32::MAX) || first >= after_last {
                return None;
            }
            minimum[axis] = first as u32;
            maximum[axis] = after_last as u32;
        }
        let width = usize::try_from(maximum[0] - minimum[0]).ok()?;
        let height = usize::try_from(maximum[1] - minimum[1]).ok()?;
        (width.checked_mul(height)? <= MAX_FEEDBACK_FOOTPRINT_TILES)
            .then_some(Self { minimum, maximum })
    }

    fn keys(self) -> impl Iterator<Item = (u32, u32)> {
        (self.minimum[1]..self.maximum[1])
            .flat_map(move |y| (self.minimum[0]..self.maximum[0]).map(move |x| (x, y)))
    }

    fn len(self) -> usize {
        // covering() checked the product against the small per-footprint cap.
        ((self.maximum[0] - self.minimum[0]) * (self.maximum[1] - self.minimum[1])) as usize
    }
}

/// Keep the original exact coverage predicate and dependency layering, but
/// bound the active work by local screen occupancy instead of flushing every
/// 64 triangles even when they cover independent regions of the target.
/// `tile` is the occupancy grid's cell size ([`feedback_tile_pixels`]).
fn layer_spatial_feedback_footprints(
    start: u32,
    count: u32,
    tile: f64,
    mut coverage: impl FnMut(u32) -> Option<TriangleCoverage>,
) -> io::Result<(Vec<Vec<std::ops::Range<u32>>>, DisjointPassStats)> {
    if !count.is_multiple_of(3) {
        return Err(other("prepared submission has a partial triangle"));
    }
    let end = start
        .checked_add(count)
        .ok_or_else(|| other("submission index range overflow"))?;
    let mut result = Vec::new();
    let mut layers: Vec<Vec<std::ops::Range<u32>>> = Vec::new();
    let mut preceding: Vec<(TriangleCoverage, usize)> = Vec::new();
    let mut seen: Vec<u32> = Vec::new();
    let mut tiles: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
    let mut memberships = 0usize;
    let mut stats = DisjointPassStats {
        source_triangles: (count / 3) as usize,
        ..DisjointPassStats::default()
    };
    for triangle in (start..end).step_by(3) {
        let footprint = coverage(triangle);
        if footprint.is_some_and(TriangleCoverage::is_empty) {
            stats.offscreen_triangles += 1;
            continue;
        }
        let covered =
            footprint.and_then(|footprint| FeedbackTiles::covering(footprint.bounds, tile));
        let full = preceding.len() == MAX_FEEDBACK_WINDOW_TRIANGLES
            || covered.is_some_and(|covered| {
                memberships + covered.len() > MAX_FEEDBACK_WINDOW_MEMBERSHIPS
                    || covered.keys().any(|key| {
                        tiles
                            .get(&key)
                            .is_some_and(|members| members.len() == MAX_FEEDBACK_TILE_MEMBERS)
                    })
            });
        if full || covered.is_none() {
            result.append(&mut layers);
            preceding.clear();
            seen.clear();
            tiles.clear();
            memberships = 0;
        }
        let (Some(footprint), Some(covered)) = (footprint, covered) else {
            // Unknown, non-finite or excessively wide footprints are complete
            // barriers. They are still rendered, with the original per-triangle
            // capture, and cannot commute with either neighbouring window.
            result.push(vec![triangle..triangle + 3]);
            stats.uncertain_triangles += usize::from(footprint.is_none());
            continue;
        };
        let mut layer = 0;
        for key in covered.keys() {
            if let Some(members) = tiles.get(&key) {
                for &index in members {
                    // A prior triangle may occupy several shared tiles; apply
                    // the unchanged exact predicate only once for this pair.
                    if seen[index] == triangle {
                        continue;
                    }
                    seen[index] = triangle;
                    let (prior, prior_layer) = preceding[index];
                    if prior.overlaps(footprint) {
                        layer = layer.max(prior_layer + 1);
                    }
                }
            }
        }
        while layers.len() <= layer {
            layers.push(Vec::new());
        }
        if let Some(last) = layers[layer].last_mut().filter(|last| last.end == triangle) {
            last.end += 3;
        } else {
            layers[layer].push(triangle..triangle + 3);
        }
        let index = preceding.len();
        preceding.push((footprint, layer));
        // A validated triangle start can never be u32::MAX: three indices must
        // fit below the checked range end. This sentinel cannot alias a visit.
        seen.push(u32::MAX);
        memberships += covered.len();
        for key in covered.keys() {
            tiles.entry(key).or_default().push(index);
        }
    }
    result.append(&mut layers);
    stats.max_group = result
        .iter()
        .map(|ranges| {
            ranges
                .iter()
                .map(|range| ((range.end - range.start) / 3) as usize)
                .sum()
        })
        .max()
        .unwrap_or(0);
    stats.saved_passes = stats.source_triangles.saturating_sub(result.len());
    Ok((result, stats))
}

/// A conservative interval around the shader's four-term f32 dot product.
/// Inputs are exact f32 values widened to f64. Eight epsilons cover the four
/// products, their three additions and either fused or unfused GPU lowering.
fn clip_interval(row: &[f32; 4], point: &[f32; 3]) -> Option<(f64, f64)> {
    let values = [
        f64::from(row[0]) * f64::from(point[0]),
        f64::from(row[1]) * f64::from(point[1]),
        f64::from(row[2]) * f64::from(point[2]),
        f64::from(row[3]),
    ];
    let centre: f64 = values.iter().sum();
    let magnitude: f64 = values.iter().map(|value| value.abs()).sum();
    let error = magnitude * f64::from(f32::EPSILON) * 8.0 + f64::from(f32::MIN_POSITIVE);
    let minimum = centre - error;
    let maximum = centre + error;
    (minimum.is_finite() && maximum.is_finite()).then_some((minimum, maximum))
}

fn quotient_interval(numerator: (f64, f64), denominator: (f64, f64)) -> Option<(f64, f64)> {
    if denominator.0 <= 0.0 {
        return None;
    }
    let values = [
        numerator.0 / denominator.0,
        numerator.0 / denominator.1,
        numerator.1 / denominator.0,
        numerator.1 / denominator.1,
    ];
    let minimum = values.into_iter().fold(f64::INFINITY, f64::min);
    let maximum = values.into_iter().fold(f64::NEG_INFINITY, f64::max);
    (minimum.is_finite() && maximum.is_finite()).then_some((minimum, maximum))
}

/// Each corner's clip-space x, y, z and w intervals.
type TriangleClips = [[(f64, f64); 4]; 3];

/// Each corner's NDC x and y intervals.
type CornerNdc = [[(f64, f64); 2]; 3];

/// The clip-space intervals of one kept triangle's corners, or `None`
/// for a short index slice, an index out of range or a non-finite value.
fn triangle_clips(
    triangle: &[u32],
    positions: &[[f32; 3]],
    clip_rows: &[[f32; 4]; 4],
) -> Option<TriangleClips> {
    if triangle.len() != 3 {
        return None;
    }
    let mut clips = [[(0.0, 0.0); 4]; 3];
    for (clip, &index) in clips.iter_mut().zip(triangle) {
        let point = positions.get(index as usize)?;
        for (value, row) in clip.iter_mut().zip(clip_rows) {
            *value = clip_interval(row, point)?;
        }
    }
    Some(clips)
}

/// Project one kept triangle and expand it to every 2x2 fragment quad any
/// covered sample could execute in. A one-pixel guard precedes quad alignment
/// for raster edge and viewport rounding. Any uncertainty returns `None`,
/// which the caller keeps as a singleton pass.
fn triangle_pixel_bounds(
    triangle: &[u32],
    positions: &[[f32; 3]],
    clip_rows: &[[f32; 4]; 4],
    frame: PassViewport,
) -> Option<PixelBounds> {
    clip_triangle_pixel_bounds(&triangle_clips(triangle, positions, clip_rows)?, frame)
}

/// Bounds after the shader's complete homogeneous transform. Projected SPF
/// shadows have an additional transform, including a nonconstant W for point
/// lights, so they supply intervals for both dot-product stages here.
fn clip_triangle_pixel_bounds(clips: &TriangleClips, frame: PassViewport) -> Option<PixelBounds> {
    clip_triangle_pixel_bounds_ndc(clips, frame).map(|(bounds, _)| bounds)
}

/// [`clip_triangle_pixel_bounds`] with the corners' NDC intervals it divided.
/// The NDC intervals are present when the triangle reached the divide.
fn clip_triangle_pixel_bounds_ndc(
    clips: &TriangleClips,
    frame: PassViewport,
) -> Option<(PixelBounds, Option<CornerNdc>)> {
    if frame.viewport[2] == 0 || frame.viewport[3] == 0 {
        return None;
    }
    // Test homogeneous clip planes before dividing by W. In particular, a
    // particle wholly behind the camera has no fragments, rather than an
    // unknown footprint requiring a full-target feedback copy per triangle.
    let mut outside = [true; 6];
    for &[x, y, z, w] in clips {
        for (outside, rejected) in outside.iter_mut().zip([
            x.1 < -w.1,
            x.0 > w.1,
            y.1 < -w.1,
            y.0 > w.1,
            z.1 < 0.0,
            z.0 > w.1,
        ]) {
            *outside &= rejected;
        }
    }
    if outside.into_iter().any(|outside| outside) {
        let empty = PixelBounds {
            minimum: [0.0; 2],
            maximum: [0.0; 2],
        };
        return Some((empty, None));
    }
    let mut ndc = [[(0.0, 0.0); 2]; 3];
    let mut ndc_minimum = [f64::INFINITY; 2];
    let mut ndc_maximum = [f64::NEG_INFINITY; 2];
    for (corner, clip) in ndc.iter_mut().zip(clips) {
        for axis in 0..2 {
            let coordinate = quotient_interval(clip[axis], clip[3])?;
            corner[axis] = coordinate;
            ndc_minimum[axis] = ndc_minimum[axis].min(coordinate.0);
            ndc_maximum[axis] = ndc_maximum[axis].max(coordinate.1);
        }
    }
    let viewport = frame.viewport.map(f64::from);
    let x = [
        (ndc_minimum[0] * 0.5 + 0.5) * viewport[2] + viewport[0],
        (ndc_maximum[0] * 0.5 + 0.5) * viewport[2] + viewport[0],
    ];
    // WGPU's framebuffer Y grows down. Swapping the endpoints is enough for
    // bounds; the conservative interval remains the same set of pixels.
    let y = [
        (-ndc_maximum[1] * 0.5 + 0.5) * viewport[3] + viewport[1],
        (-ndc_minimum[1] * 0.5 + 0.5) * viewport[3] + viewport[1],
    ];
    let mut minimum = [0.0; 2];
    let mut maximum = [0.0; 2];
    for (axis, bounds) in [x, y].into_iter().enumerate() {
        // Half-open 2x2 quad coordinates, with a one-pixel uncertainty guard.
        let target = f64::from(frame.target[axis]);
        minimum[axis] = (((bounds[0].floor() - 1.0) / 2.0).floor() * 2.0).clamp(0.0, target);
        maximum[axis] = (((bounds[1].ceil() + 1.0) / 2.0).ceil() * 2.0).clamp(0.0, target);
    }
    minimum
        .iter()
        .chain(&maximum)
        .all(|value| value.is_finite())
        .then_some((PixelBounds { minimum, maximum }, Some(ndc)))
}

#[derive(Clone, Copy, Debug)]
struct RasterCorner {
    /// Identical shader position inputs produce identical shared endpoints,
    /// even when an asset duplicates vertices to carry different UVs/colours.
    world_bits: [u32; 3],
    screen: [(f64, f64); 2],
}

#[derive(Clone, Copy, Debug)]
struct TriangleCoverage {
    bounds: PixelBounds,
    /// Only unclipped, finite triangles can qualify for the shared-edge rule.
    corners: Option<[RasterCorner; 3]>,
    // Shared endpoints require identical shader projection inputs, including
    // the selected main/sub camera and the actual pass viewport. No hash.
    projection_rows: [[u32; 4]; 4],
    projection_viewport: [u32; 4],
    /// Rows of any transform the shader applies before `projection_rows`:
    /// a projected shadow's flatten matrix, zero for ordinary scene items.
    /// Identical source positions share a raster position only under the
    /// same rows, so the shared-edge proof requires them to be equal too.
    source_rows: [[u32; 4]; 4],
}

impl TriangleCoverage {
    fn is_empty(self) -> bool {
        self.bounds.is_empty()
    }

    fn with_cull(mut self, cull: Cull, front: wgpu::FrontFace) -> Self {
        if cull == Cull::Back
            && let Some(corners) = self.corners
        {
            let area = edge_side_interval(corners[0].screen, corners[1].screen, corners[2].screen);
            // Screen Y points down: the established Ccw front has a negative
            // cross product. Ambiguous or clipped triangles retain feedback.
            let rejected = match front {
                wgpu::FrontFace::Ccw => area.0 > 0.0,
                wgpu::FrontFace::Cw => area.1 < 0.0,
            };
            if rejected {
                self.bounds = PixelBounds {
                    minimum: [0.0; 2],
                    maximum: [0.0; 2],
                };
                self.corners = None;
            }
        }
        self
    }

    fn overlaps(self, other: Self) -> bool {
        self.bounds.overlaps(other.bounds)
            && !self.has_disjoint_shared_edge(other)
            && !self.has_separating_edge(other)
    }

    fn has_separating_edge(self, other: Self) -> bool {
        let (Some(left), Some(right)) = (self.corners, other.corners) else {
            return false;
        };
        // Bounding boxes of sloping, disjoint triangles often overlap. Prove
        // separation against the actual edges, retaining the same conservative
        // shader/raster intervals as the shared-edge proof below.
        [(&left, &right), (&right, &left)]
            .into_iter()
            .any(|(a, b)| {
                (0..3).any(|edge| {
                    let start = a[edge].screen;
                    let end = a[(edge + 1) % 3].screen;
                    let inside = edge_side_interval(start, end, a[(edge + 2) % 3].screen);
                    b.iter().all(|corner| {
                        let outside = edge_side_interval(start, end, corner.screen);
                        (inside.0 > 0.0 && outside.1 < 0.0) || (inside.1 < 0.0 && outside.0 > 0.0)
                    })
                })
            })
    }

    /// Cover a large sloped triangle with horizontal bands. The true vertices
    /// lie inside the corner intervals. The same barycentric weights on
    /// their centres give a point at most the largest half-width away.
    /// Expand each band in Y before clipping and expand the result in X.
    fn capture_bands(self, rect: [u32; 4], boxes: &mut Vec<[u32; 4]>) {
        let [left, top, right, bottom] = rect;
        let area = right.saturating_sub(left) as u64 * bottom.saturating_sub(top) as u64;
        let Some(corners) = self.corners.filter(|_| area >= 65536 && bottom - top >= 64) else {
            boxes.push(rect);
            return;
        };
        let mut error = [0.0f64; 2];
        let points = corners.map(|c| {
            std::array::from_fn::<_, 2, _>(|i| {
                let (lo, hi) = c.screen[i];
                error[i] = error[i].max((hi - lo) * 0.5 + 1.);
                (hi + lo) * 0.5
            })
        });
        let bands = if area >= 262144 { 8 } else { 4 };
        let step = (bottom - top).div_ceil(bands).next_multiple_of(2);
        let mut y = top;
        while y < bottom {
            let end = (y + step).min(bottom);
            let low = f64::from(y) - error[1];
            let high = f64::from(end) + error[1];
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            for i in 0..3 {
                let [x0, y0] = points[i];
                let [x1, y1] = points[(i + 1) % 3];
                if y0 >= low && y0 <= high {
                    min = min.min(x0);
                    max = max.max(x0);
                }
                for cut in [low, high] {
                    if cut > y0.min(y1) && cut < y0.max(y1) {
                        let x = x0 + (x1 - x0) * ((cut - y0) / (y1 - y0));
                        min = min.min(x);
                        max = max.max(x);
                    }
                }
            }
            if min <= max {
                let x0 = (((min - error[0]) * 0.5).floor() * 2.) as u32;
                let x1 = (((max + error[0]) * 0.5).ceil() * 2.) as u32;
                boxes.push([left.max(x0), y, right.min(x1), end]);
            }
            y = end;
        }
    }

    fn has_disjoint_shared_edge(self, other: Self) -> bool {
        if self.projection_rows != other.projection_rows
            || self.projection_viewport != other.projection_viewport
            || self.source_rows != other.source_rows
        {
            return false;
        }
        let (Some(left), Some(right)) = (self.corners, other.corners) else {
            return false;
        };
        let mut shared = [(0usize, 0usize); 2];
        let mut count = 0;
        for (a, corner) in left.iter().enumerate() {
            for (b, other_corner) in right.iter().enumerate() {
                if corner.world_bits == other_corner.world_bits {
                    if count == shared.len() {
                        // Coincident/degenerate triangles are not adjacent.
                        return false;
                    }
                    shared[count] = (a, b);
                    count += 1;
                }
            }
        }
        if count != 2 {
            return false;
        }
        let Some(left_tip) = (0..3).find(|&a| !shared.iter().any(|pair| pair.0 == a)) else {
            return false;
        };
        let Some(right_tip) = (0..3).find(|&b| !shared.iter().any(|pair| pair.1 == b)) else {
            return false;
        };
        let a = left[shared[0].0].screen;
        let b = left[shared[1].0].screen;
        let side_left = edge_side_interval(a, b, left[left_tip].screen);
        let side_right = edge_side_interval(a, b, right[right_tip].screen);
        // Each endpoint interval includes the existing one-pixel raster guard.
        // A strict opposite-side proof therefore survives vertex snapping and
        // either lowering of the shader dot products. D3D/Vulkan's ordinary
        // triangle fill rule assigns a shared-edge sample to exactly one side.
        // fs_feedback textureLoad has no destination derivatives: helper lanes
        // may overlap, but only covered samples can store colour/depth.
        (side_left.1 < 0.0 && side_right.0 > 0.0) || (side_left.0 > 0.0 && side_right.1 < 0.0)
    }
}

fn edge_side_interval(a: [(f64, f64); 2], b: [(f64, f64); 2], p: [(f64, f64); 2]) -> (f64, f64) {
    let subtract = |x: (f64, f64), y: (f64, f64)| (x.0 - y.1, x.1 - y.0);
    let multiply = |x: (f64, f64), y: (f64, f64)| {
        let values = [x.0 * y.0, x.0 * y.1, x.1 * y.0, x.1 * y.1];
        (
            values.into_iter().fold(f64::INFINITY, f64::min),
            values.into_iter().fold(f64::NEG_INFINITY, f64::max),
        )
    };
    let first = multiply(subtract(b[0], a[0]), subtract(p[1], a[1]));
    let second = multiply(subtract(b[1], a[1]), subtract(p[0], a[0]));
    let side = subtract(first, second);
    let magnitude = first.0.abs() + first.1.abs() + second.0.abs() + second.1.abs();
    let error = magnitude * f64::EPSILON * 8.0 + f64::MIN_POSITIVE;
    (side.0 - error, side.1 + error)
}

fn particle_triangle_coverage(
    triangle: &[u32],
    uploaded: &[u8],
    vertex_base: usize,
    clip_rows: &[[f32; 4]; 4],
    frame: PassViewport,
) -> Option<TriangleCoverage> {
    let positions = particle_triangle_positions(triangle, uploaded, vertex_base)?;
    triangle_coverage(&[0, 1, 2], &positions, clip_rows, frame)
}

/// One expanded particle triangle's world positions, read from the bytes
/// uploaded for this camera, or `None` when they cannot bound its fragments.
fn particle_triangle_positions(
    triangle: &[u32],
    uploaded: &[u8],
    vertex_base: usize,
) -> Option<[[f32; 3]; 3]> {
    if triangle.len() != 3 {
        return None;
    }
    let mut positions = [[0.0; 3]; 3];
    for (position, &index) in positions.iter_mut().zip(triangle) {
        let start = (index as usize)
            .checked_sub(vertex_base)?
            .checked_mul(VERTEX_STRIDE_BYTES)?;
        let vertex = uploaded.get(start..start.checked_add(VERTEX_STRIDE_BYTES)?)?;
        let flags = u32::from_le_bytes(vertex[24..28].try_into().ok()?);
        // POINT corners and LINE widths are generated in clip space by
        // vs_main, so their stored world position alone cannot bound their
        // raster coverage.
        if flags & (FLAG_PARTICLE_POINT | FLAG_PARTICLE_LINE) != 0 {
            return None;
        }
        for (axis, value) in position.iter_mut().enumerate() {
            *value = f32::from_le_bytes(vertex[axis * 4..axis * 4 + 4].try_into().ok()?);
        }
    }
    Some(positions)
}

/// How far past the viewport's sides, in pixels, a corner may lie and still
/// be rasterized from its own position. Desktop GPUs scissor rather than
/// clip well beyond this.
const GUARD_BAND_PIXELS: f64 = 8192.0;

fn triangle_coverage(
    triangle: &[u32],
    positions: &[[f32; 3]],
    clip_rows: &[[f32; 4]; 4],
    frame: PassViewport,
) -> Option<TriangleCoverage> {
    let clips = triangle_clips(triangle, positions, clip_rows)?;
    let (bounds, divided) = clip_triangle_pixel_bounds_ndc(&clips, frame)?;
    let corners = (|| {
        let empty = RasterCorner {
            world_bits: [0; 3],
            screen: [(0.0, 0.0); 2],
        };
        let mut corners = [empty; 3];
        for (slot, (corner, &index)) in corners.iter_mut().zip(triangle).enumerate() {
            let point = positions.get(index as usize)?;
            let clip = &clips[slot];
            let w = clip[3];
            let z = quotient_interval(clip[2], w)?;
            // Keep every primitive touching a clip plane on the bounds-only
            // path. Neither GPU clipping nor a guessed near-plane intersection
            // can create a shared endpoint for this proof.
            if z.0 <= 0.0 || z.1 >= 1.0 {
                return None;
            }
            corner.world_bits = point.map(f32::to_bits);
            for axis in 0..2 {
                // The bounds divided these already, unless the triangle lay
                // wholly outside a clip plane.
                let ndc = match divided {
                    Some(divided) => divided[slot][axis],
                    None => quotient_interval(clip[axis], w)?,
                };
                let (low, high) = if axis == 0 { ndc } else { (-ndc.1, -ndc.0) };
                let origin = f64::from(frame.viewport[axis]);
                let extent = f64::from(frame.viewport[axis + 2]);
                let screen = (
                    (low * 0.5 + 0.5) * extent + origin - 1.0,
                    (high * 0.5 + 0.5) * extent + origin + 1.0,
                );
                // Past the viewport's sides the rasterizer scissors inside its
                // guard band instead of clipping, so a corner there keeps its
                // exact position. Farther out it may be clipped.
                if screen.0 < origin - GUARD_BAND_PIXELS
                    || screen.1 > origin + extent + GUARD_BAND_PIXELS
                {
                    return None;
                }
                corner.screen[axis] = screen;
            }
        }
        Some(corners)
    })();
    Some(TriangleCoverage {
        bounds,
        corners,
        projection_rows: clip_rows.map(|row| row.map(f32::to_bits)),
        projection_viewport: frame.viewport,
        source_rows: [[0; 4]; 4],
    })
}

/// A triangle's pixel bounds after the item's face culling. Only back-face
/// rejection reads the raster corners.
fn culled_triangle_bounds(
    triangle: &[u32],
    positions: &[[f32; 3]],
    clip_rows: &[[f32; 4]; 4],
    frame: PassViewport,
    cull: Cull,
    front: wgpu::FrontFace,
) -> Option<PixelBounds> {
    if cull == Cull::Back {
        triangle_coverage(triangle, positions, clip_rows, frame)
            .map(|coverage| coverage.with_cull(cull, front).bounds)
    } else {
        triangle_pixel_bounds(triangle, positions, clip_rows, frame)
    }
}

/// Caster geometry one shadow-branch node contributes, with everything the
/// volume pass needs beside the light manager and the terrain plane.
///
/// `Clone` for the same reason [`SceneItem`] is: a package's casters are
/// kept in its own content and concatenated into the scene's list.
#[derive(Clone)]
pub struct RetainedShadow {
    /// The renderer's persistence flags bit 1, restored by the primary colour
    /// epilogue.
    pub framebuffer_alpha_msb: bool,
    pub native: lycoris_engine::animation_shadow::ShadowObject,
    pub model_index: u32,
    pub registration: u64,
    pub sorted_at_map_attach: bool,
    /// Original material records, rebased into the scene's item array.
    pub records: Vec<usize>,
    pub projected_parameters: Option<crate::shadow_pass::ProjectedShadowParameters>,
    pub attachment: Option<lycoris_assets::assembly::AttachmentSource>,
    pub mesh_segment: usize,
    pub flags: u32,
    pub parameters: Option<lycoris_formats::ssf::VolumeShadowParameters>,
    /// World-space triangle corners, three per triangle.
    pub vertices: Vec<[f32; 3]>,
    /// World translation of the shadow object itself, which the above-light
    /// gate and the height fade read.
    pub shadow_position: [f32; 3],

    pub caster_position: [f32; 3],
    /// The caster's FSS `+0x10` light mask, the object side of
    /// `ManagerEligibility::accepts`.
    pub caster_light_mask: u32,

    pub probe_y_offset: f32,

    pub root_local_y: f32,

    pub programmable_colour_rate: [f32; 4],
    /// The shadow object's concatenated FSS ordinal, which names its own
    /// object rate row.
    pub ordinal: Option<u32>,
}

pub struct ScenePass {
    camera_layout: wgpu::BindGroupLayout,
    projected_pass: RefCell<Option<projected::ProjectedPass>>,
    pipelines: BTreeMap<PipelineKey, wgpu::RenderPipeline>,
    /// Alpha keys drawn with framebuffer fetch, in the ordinary pass; `None`
    /// keeps Alpha on the snapshot paths (layered or ordered).
    fetch_pipelines: Option<BTreeMap<PipelineKey, wgpu::RenderPipeline>>,
    /// Multisampled layered Alpha: each Alpha key's per-pixel and per-sample
    /// stage pipelines ([`build_alpha_stage_pipelines`]). Empty at one sample
    /// or with framebuffer fetch.
    alpha_stage_pipelines: BTreeMap<PipelineKey, [wgpu::RenderPipeline; 2]>,
    front_face: wgpu::FrontFace,
    camera_buffer: wgpu::Buffer,
    camera_bind: wgpu::BindGroup,
    sub_camera: Option<GameCamera>,
    sub_camera_buffer: wgpu::Buffer,
    sub_camera_bind: wgpu::BindGroup,

    bustup_camera_buffer: [wgpu::Buffer; 2],
    bustup_camera_bind: [wgpu::BindGroup; 2],
    /// The manager list's lens-flare objects as this content holds them.
    lens_flares: Vec<materials::LensFlareSource>,
    /// Source-declared object-manager textures. Each target is rendered from
    /// its own camera immediately before the ordinary scene samples it.
    multipass: Vec<MultipassTarget>,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    /// Bytes [`Self::vertices`] holds, and indices [`Self::indices`] holds. A
    /// content rewrite writes inside them and grows the buffer only when a
    /// placement's own byte length grew past what is already allocated.
    vertex_capacity: usize,
    index_capacity: usize,
    /// World-space positions, the near-clip input.
    positions: Vec<[f32; 3]>,

    reflect_scratch: RefCell<Vec<u8>>,
    list: PaintList,
    registration_order: RefCell<BTreeMap<u32, u64>>,
    items: Vec<SceneItem>,
    visibility: NodeVisibility,

    builds: Vec<PackageBuild>,
    /// What each package's kept content was produced from. A rewrite
    /// compares this and writes nothing where it agrees.
    keys: Vec<ContentKey>,
    /// Where each package's content landed in the flat buffers.
    offsets: Vec<PackageOffsets>,
    /// The tick's particle content, concatenated after every package, and where
    /// it landed. Keeping it last is what makes a per-tick live-count change
    /// local: no package's vertex base, item base or triangle indices move.
    particles: ParticleBuild,
    particle_offset: PackageOffsets,
    /// Each receiving mesh's last projector.
    projector_memory: crate::projector_pass::ReceiverMemory,
    /// The flat buffers hold a projector block (between the packages and the
    /// particles) or a lit receiver's override bind. Only then, or while the
    /// map publishes projectors, does a rewrite relay the scene out; with no
    /// projector this stays `false`.
    projector_block: bool,
    /// Every owner's package the uploaded particle images were decoded out of,
    /// in the same order [`ParticleBuild::item_sources`] indexes.
    particle_sources: Vec<Arc<lycoris_engine::world::MapParticlePack>>,
    /// The billboard basis the uploaded particle corners were expanded against,
    /// as bit patterns. `None` means the corner stream on the GPU is the
    /// placeholder assembly sized and has not been written for a camera yet.
    particle_axes: Cell<Option<[u32; 12]>>,
    /// Reused staging bytes for that expansion; nothing is allocated per frame.
    particle_scratch: RefCell<Vec<u8>>,
    /// The shader module and pipeline layout the pipelines were built from,
    /// kept so a rewrite that needs a state the build never saw compiles one
    /// pipeline instead of replacing the pass.
    shader: wgpu::ShaderModule,
    pipeline_layout: wgpu::PipelineLayout,
    feedback_layout: wgpu::BindGroupLayout,
    sample_count: u32,
    /// NVIDIA DX12 MSAA uses one public pass and lets the bounded HAL
    /// workaround rebind OM attachments at blended draw boundaries.
    nvidia_dx12_msaa_boundary: bool,
    /// Span clears always get a clear-only pass ([`keeps_separate_clear_pass`]).
    separate_clear_pass: bool,
    clip: RefCell<ClipState>,
    /// Each portrait's order, clipped against its camera and compacted into
    /// a disjoint range at the tail of the shared index buffer.
    bustup_clip: [RefCell<ClipState>; 2],
    /// Indices [`Self::prepare`] wrote at the head of the index buffer, which
    /// is where [`Self::prepare_bustup`] starts. The two orders are disjoint —
    /// a bust-up item is excluded from the scene order — so the buffer that
    /// held one holds both.
    scene_indices: Cell<usize>,
    draw_stats: Cell<SceneDrawStats>,
    /// Present only when `LYCORIS_SCENE_PASS_PROBE` was set before this scene
    /// was constructed. The disabled path performs no environment lookup or
    /// timing work per picture.
    pass_probe: Option<RefCell<ScenePassProbe>>,
    alpha_input_probe: Option<RefCell<alpha_probe::AlphaInputProbe>>,
    ordered_alpha: Option<RefCell<ordered_alpha::OrderedAlpha>>,
    /// Exact frame transform inputs for the opt-in disjoint-pass diagnostic.
    /// A missing viewport makes every triangle uncertain/singleton.
    pass_viewport: Cell<Option<PassViewport>>,
    /// Fit to window's canvas for this picture ([`Self::set_canvas`]); none
    /// in 4:3, 16:9 and under the inspection orbit.
    canvas: Cell<lycoris_render::view::CanvasExtent>,
    #[cfg(test)]
    bundles: RefCell<bundle::BundleCache>,
    #[cfg(test)]
    bundle_reference: Cell<bool>,
    /// Independent research pixel oracle: one full-target snapshot per
    /// triangle, without the optimized path's coverage or alpha proofs.
    #[cfg(test)]
    feedback_reference_per_triangle: bool,
    materials: MaterialLibrary,
    pub shadows: Vec<RetainedShadow>,

    pub shadow_sphere_centers: Vec<[f32; 3]>,
    pub diagnostics: Vec<String>,
    pub stats: SceneStats,
    pub options: SceneOptions,
    /// Model indices of the background placements painted before the
    /// shadow resolve. Empty means no receiver, which `shadow_resolve_index`
    /// answers with `None` and the report states as `shadows.no-receiver`.
    pub receivers: Vec<u32>,
    /// What shaded this scene, or `None` when nothing did.
    pub lighting: Option<String>,
    /// The manager ambient the light state was assembled with.
    pub lighting_ambient: [f32; 4],
    /// Where that ambient came from: `lycoris_render::ambient`'s decode of the
    /// lighting package's FSS opcode-4 record, the constructor's own quadword,
    /// a day clock this workspace cannot sample, or an operator substitution.
    /// The report reads this, never the value.
    pub lighting_ambient_source: lycoris_render::ambient::AmbientSource,
    /// World-space box over every submission, focus or not.
    pub scene_box: ([f32; 3], [f32; 3]),
    /// World-space box over the receiver packages alone, which is the geometry
    /// painted before the shadow resolve.
    pub receiver_box: Option<([f32; 3], [f32; 3])>,
    center: [f32; 3],
    extent: f32,
}

/// Attachments and raster bounds for one ordered scene colour operation.
/// Feedback always reads the stored samples of `colour`, before its resolve.
pub(crate) struct SceneColourTarget<'a> {
    pub(crate) colour: &'a wgpu::TextureView,
    pub(crate) resolve: Option<&'a wgpu::TextureView>,
    pub(crate) depth: &'a wgpu::TextureView,
    pub(crate) clear_colour: Option<wgpu::Color>,
    pub(crate) clear_depth: bool,
    pub(crate) viewport: Option<[u32; 4]>,
    pub(crate) scissor: Option<[u32; 4]>,
    /// A full-screen draw that precedes the span, such as an alpha clear.
    /// It goes where the span's clear would: at the start of the first
    /// colour group's pass, or in the clear-only pass before it.
    pub(crate) prelude: Option<&'a dyn Fn(&mut wgpu::RenderPass<'_>)>,
}

/// One package drawn into a scene, with the identity the paint order needs.
///
/// The object array is append-only and `model_index` is its creation order,
/// so a map placed before a character gets the lower index and therefore
/// paints first inside bucket 0 — which is exactly where the shadow resolve
/// is inserted.
pub struct ScenePackage<'a> {
    /// The ordinary attach/clone camera binding, distinct from SC2D bustups.
    pub model_camera_binding: Option<lycoris_engine::session::ModelCameraBinding>,
    pub filter_capture_mode: Option<u8>,
    /// The persistence flags at tree creation for a kept map resource. This remains valid for
    /// static maps and every FSS tree, independently of a sampled animation.
    pub renderer_constructor_flags_59d: Option<u8>,
    /// Optional immutable pixels from the loader, pinned to these exact bytes.
    pub prepared_materials: Option<&'a materials::PreparedMaterials>,
    /// VFS address, for diagnostics and the capture report.
    pub label: String,
    pub bytes: &'a [u8],
    /// Explicit runtime root translation. No event placement is inferred.
    pub position: [f32; 3],
    pub model_index: u32,
    /// This package's objects are shadow receivers: they are painted before the
    /// resolve. A caster-only package is `false`.
    pub receiver: bool,
    /// The inspection camera fits its orthographic box to the focus packages
    /// alone, so a character drawn over a whole map is still framed by its own
    /// bounds. With no focus package every package is fitted.
    pub focus: bool,

    pub hidden_nodes: &'a [(usize, u32)],

    pub palette_morph: palette_morph::LiveParameters,
    pub node_palette_morphs: &'a [lycoris_engine::session::NodePaletteMorphPresentation],
    /// Exact selected-model SPF/IDOM scroll, order and UV modifier values.
    pub texture_modifiers: &'a [lycoris_engine::session::NodeTextureModifierPresentation],
    /// Inspection-only authored-material comparison. Keeps the same live World
    /// snapshot and pose while bypassing all texture animation at material
    /// resolution; it is never set by normal playback.
    pub static_texture_comparison: bool,

    pub colour_rate: [f32; 4],
    /// This package is a **bust-up clone**, drawn through its own camera
    /// rather than the scene's. See [`BustupDraw`].
    pub bustup: Option<BustupDraw>,
}

pub struct LivePlacement<'a> {
    pub root: lycoris_assets::transform::NodeMatrices,
    /// The sampled animation frame, resolved against this package's own tree.
    pub pose: &'a lycoris_render::pose::ScenePose,

    pub page: u64,

    pub colour_page: u64,
    /// Complete named object rates by concatenated FSS node ordinal.
    pub node_colour_rates: &'a [lycoris_engine::session::NodeColourRatePresentation],
    /// Effective actor renderer rate for shadow and particle-style handler
    /// objects. Mesh alpha is already carried by `pose`; the shadow volume is
    /// a separate object and needs the same physical programmable slots.
    pub shadow_colour_rate: [f32; 4],
}

fn other(message: impl ToString) -> io::Error {
    io::Error::other(message.to_string())
}

fn package_contexts(
    bytes: &[u8],
) -> io::Result<Vec<(usize, lycoris_formats::ssf::MultipassContext)>> {
    let mut contexts = Vec::new();
    for (tree_segment, segment) in chain::segments(bytes, 65536)?
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
    {
        let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
        contexts.extend(
            tree.multipass_contexts()?
                .into_iter()
                .map(|context| (tree_segment, context)),
        );
    }
    Ok(contexts)
}

fn multipass_sources(packages: &[ScenePackage<'_>]) -> io::Result<MultipassDiscovery> {
    let mut discovery = MultipassDiscovery::default();
    for (package_index, package) in packages.iter().enumerate() {
        let uncached;
        let contexts = if let Some(owner) = package
            .prepared_materials
            .filter(|m| m.matches(package.bytes))
        {
            if let Some(saved) = owner.multipass.get() {
                saved
            } else {
                let found = package_contexts(package.bytes)?;
                owner.multipass.get_or_init(|| found)
            }
        } else {
            uncached = package_contexts(package.bytes)?;
            &uncached
        };
        for &(tree_segment, context) in contexts {
            if context.mode != 0 {
                discovery.diagnostics.push(format!(
                    "{} multipass context {}: unsupported camera mode {}",
                    package.label, context.one_based_index, context.mode
                ));
                continue;
            }
            if discovery
                .sources
                .iter()
                .any(|source: &MultipassSource| source.one_based_index == context.one_based_index)
            {
                discovery.diagnostics.push(format!(
                    "multipass context {} declared by several tables; first used",
                    context.one_based_index
                ));
                continue;
            }
            discovery.sources.try_reserve(1).map_err(other)?;
            discovery.sources.push(MultipassSource {
                package: package_index,
                tree_segment,
                one_based_index: context.one_based_index,
                camera_node: context.camera_node,
                dimension: context.dimension,
            });
        }
    }
    discovery
        .sources
        .sort_by_key(|source| source.one_based_index);
    Ok(discovery)
}

/// One multipass context's target: its image, camera binding and blend
/// snapshot.
fn multipass_target(
    device: &wgpu::Device,
    camera_layout: &wgpu::BindGroupLayout,
    feedback_layout: &wgpu::BindGroupLayout,
    sample_count: u32,
    source: MultipassSource,
    image: MultipassImage,
    camera: GameCamera,
) -> io::Result<MultipassTarget> {
    let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("multipass camera"),
        size: CAMERA_UNIFORM_BYTES,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let camera_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("multipass camera"),
        layout: camera_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: camera_buffer.as_entire_binding(),
        }],
    });
    let snapshot =
        GsBlendSnapshot::new(device, feedback_layout, [source.dimension; 2], sample_count)?;
    let snapshot_source = snapshot.source_bind(device, &image.colour)?;
    Ok(MultipassTarget {
        source,
        image,
        camera,
        camera_buffer,
        camera_bind,
        snapshot,
        snapshot_source,
    })
}

fn multipass_images(
    device: &wgpu::Device,
    sources: &[MultipassSource],
    sample_count: u32,
) -> io::Result<Vec<MultipassImage>> {
    let mut images = Vec::new();
    images.try_reserve_exact(sources.len()).map_err(other)?;
    for source in sources {
        let limit = device.limits().max_texture_dimension_2d;
        if source.dimension == 0 || source.dimension > limit {
            return Err(other(format!(
                "multipass context {} dimension {} exceeds GPU limit {limit}",
                source.one_based_index, source.dimension
            )));
        }
        let size = wgpu::Extent3d {
            width: source.dimension,
            height: source.dimension,
            depth_or_array_layers: 1,
        };
        let make = |label, samples, format, usage| {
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
        let resolved = make(
            "multipass resolved colour",
            1,
            COLOUR_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let colour = (sample_count > 1).then(|| {
            make(
                "multipass MSAA colour",
                sample_count,
                COLOUR_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            )
        });
        let depth = make(
            "multipass depth",
            sample_count,
            DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        images.push(MultipassImage {
            resolved: resolved.create_view(&Default::default()),
            colour: match &colour {
                Some(colour) => colour,
                None => &resolved,
            }
            .create_view(&Default::default()),
            depth: depth.create_view(&Default::default()),
        });
    }
    Ok(images)
}

fn multipass_camera(
    source: MultipassSource,
    packages: &[ScenePackage<'_>],
    live: &[Option<LivePlacement<'_>>],
    options: SceneOptions,
) -> io::Result<GameCamera> {
    let package = packages
        .get(source.package)
        .ok_or_else(|| other("multipass source package is missing"))?;
    let segments = chain::segments(package.bytes, 65536)?;
    let segment = segments
        .get(source.tree_segment)
        .ok_or_else(|| other("multipass source tree is missing"))?;
    let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
    let camera = lycoris_assets::camera::bind(&tree, &segments, 65536)?
        .into_iter()
        .find(|camera| camera.node_index == source.camera_node)
        .ok_or_else(|| other("multipass context does not name an RMAC camera node"))?;
    let placement = live.get(source.package).and_then(Option::as_ref);
    let root = match placement {
        Some(placement) => placement.root,
        None => lycoris_assets::transform::translated_root(package.position)?,
    };
    let scale_mode = match options.scale_flags {
        lycoris_render::map_scene::ScaleFlagPolicy::ForceInherit => {
            lycoris_assets::transform::ScaleFlagMode::ForceInherit
        }
        lycoris_render::map_scene::ScaleFlagPolicy::Archive => {
            lycoris_render::map_scene::package_scale_flag_mode(
                &segments,
                &lycoris_render::map_scene::MapSceneLimits::default(),
            )?
        }
    };
    let pose = placement.map(|placement| placement.pose);
    let worlds = lycoris_assets::lights::evaluate_tree_with(
        &tree,
        &segments,
        root,
        scale_mode,
        65536,
        |index, local| match pose.filter(|pose| pose.applies_to(segment.offset)) {
            Some(pose) => {
                let posed = pose.node(index);
                (posed.local_transform(local), posed.target_roll)
            }
            None => (local, None),
        },
    )?;
    let world = worlds
        .get(camera.node_index)
        .copied()
        .flatten()
        .ok_or_else(|| other("multipass camera world matrix is unresolved"))?
        .world;
    let dimension = i16::try_from(source.dimension)
        .map_err(|_| other("multipass camera dimension exceeds signed screen range"))?;
    let mut projection =
        lycoris_assets::camera::CameraProjectionState::background_defaults(dimension, dimension);
    projection.ratio_27c = 1.0;
    projection.angle_260 = std::f32::consts::FRAC_PI_4;
    projection.viewport_290[2] = 20.0;
    projection.viewport_2a0[2] = 40_000.0;
    projection.flag_3dd = 0;
    GameCamera::new(
        &projection,
        ScreenPlacement {
            depth_3cc: 20.0,
            depth_3d0: 64_000.0,
            ..ScreenPlacement::default()
        },
        &world,
    )
}

fn multipass_cameras(
    sources: &[MultipassSource],
    packages: &[ScenePackage<'_>],
    live: &[Option<LivePlacement<'_>>],
    options: SceneOptions,
) -> io::Result<Vec<GameCamera>> {
    sources
        .iter()
        .copied()
        .map(|source| multipass_camera(source, packages, live, options))
        .collect()
}

impl ScenePass {
    pub fn center(&self) -> [f32; 3] {
        self.center
    }
    pub fn extent(&self) -> f32 {
        self.extent
    }
    /// Distinct decoded material images, excluding the neutral bind.
    pub fn decoded_materials(&self) -> usize {
        self.materials.decoded()
    }
    /// Texture references that named no decodable image. Each is reported; none
    /// is silently replaced by pixels.
    /// Particle images this scene could not decode, one line each.
    pub fn particle_unresolved(&self) -> &[String] {
        self.materials.particle_unresolved()
    }

    pub fn unresolved_materials(&self) -> &[materials::UnresolvedReference] {
        self.materials.unresolved()
    }

    /// Build the whole scene: paint list, world-space geometry, materials,
    /// per-object lighting and every pipeline the list asks for.
    ///
    /// Packages are drawn in the order given and keep the `model_index` each
    /// one declares, which is the object array's creation order and therefore
    /// the paint order's tie-break. Nothing about a package is inferred from
    /// its contents: whether it is a receiver, where its root sits and whether
    /// the camera fits to it are all stated by the caller.
    pub fn build_scene(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        packages: &[ScenePackage<'_>],
        sample_count: u32,
        options: SceneOptions,
        lights: Option<&materials::LightBindings>,
    ) -> io::Result<Self> {
        Self::build_scene_live(device, queue, packages, &[], sample_count, options, lights)
    }

    pub fn build_scene_live(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        packages: &[ScenePackage<'_>],
        live: &[Option<LivePlacement<'_>>],
        sample_count: u32,
        options: SceneOptions,
        lights: Option<&materials::LightBindings>,
    ) -> io::Result<Self> {
        Self::build_scene_content(
            device,
            queue,
            packages,
            live,
            sample_count,
            options,
            lights,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_scene_content(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        packages: &[ScenePackage<'_>],
        live: &[Option<LivePlacement<'_>>],
        sample_count: u32,
        options: SceneOptions,
        lights: Option<&materials::LightBindings>,
        prepared: Option<&PreparedSceneContent>,
    ) -> io::Result<Self> {
        Self::build_scene_content_impl(
            device,
            queue,
            None,
            packages,
            live,
            sample_count,
            options,
            lights,
            prepared,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_scene_content_owned(
        owner: &ordered_alpha_admission::Owner,
        packages: &[ScenePackage<'_>],
        live: &[Option<LivePlacement<'_>>],
        sample_count: u32,
        options: SceneOptions,
        lights: Option<&materials::LightBindings>,
        prepared: Option<&PreparedSceneContent>,
    ) -> io::Result<Self> {
        Self::build_scene_content_impl(
            owner.device(),
            owner.queue(),
            Some(owner),
            packages,
            live,
            sample_count,
            options,
            lights,
            prepared,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_scene_content_impl(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        admission: Option<&ordered_alpha_admission::Owner>,
        packages: &[ScenePackage<'_>],
        live: &[Option<LivePlacement<'_>>],
        sample_count: u32,
        options: SceneOptions,
        lights: Option<&materials::LightBindings>,
        prepared: Option<&PreparedSceneContent>,
    ) -> io::Result<Self> {
        if packages.is_empty() && prepared.is_none() {
            return Err(other("scene has no packages"));
        }
        if prepared.is_some_and(|content| !content.valid || content.keys.len() != packages.len()) {
            return Err(other(
                "picture CPU preparation did not complete for this layout",
            ));
        }
        let mut options = options;
        if let Some(prepared) = prepared {
            options.polygon_alpha_cap_enabled = prepared.polygon_alpha_cap_enabled;
        }
        let adapter_info = device.adapter_info();
        let nvidia_dx12_msaa_boundary =
            uses_nvidia_dx12_msaa_boundary(adapter_info.backend, adapter_info.vendor, sample_count);
        let separate_clear_pass = keeps_separate_clear_pass(adapter_info.backend, sample_count);
        let mut probe = LayoutProbe::new();
        let mut diagnostics = Vec::new();
        let discovery = multipass_sources(packages)?;
        diagnostics.extend(discovery.diagnostics);
        let multipass_sources = discovery.sources;
        let multipass_images = multipass_images(device, &multipass_sources, sample_count)?;
        let multipass_cameras = multipass_cameras(&multipass_sources, packages, live, options)?;
        let mut library = MaterialLibrary::new_with_filter(
            device,
            queue,
            16 * 1024 * 1024,
            options.texture_filter,
            options.texture_filtering,
        )?;
        for (source, image) in multipass_sources.iter().zip(&multipass_images) {
            library.register_multipass_target(
                device,
                u32::from(source.one_based_index),
                &image.resolved,
            )?;
            diagnostics.push(format!(
                "multipass context {}: {}x{}, package {}, tree segment {}, camera node {}",
                source.one_based_index,
                source.dimension,
                source.dimension,
                source.package,
                source.tree_segment,
                source.camera_node
            ));
            diagnostics.push(format!(
                "multipass context {} uses the host {:?} colour / {:?} depth target at {} sample(s); native PSMCT16/PSMZ16 quantization is not modeled",
                source.one_based_index,
                COLOUR_FORMAT,
                DEPTH_FORMAT,
                sample_count
            ));
        }
        let mut context = ContentContext::new(options, lights);
        // The manager list is an input to every stored colour, so it is part
        // of the content identity (`ContentKey::lights`).
        let light_digest = lights.map_or(0, materials::LightBindings::shading_digest);
        let fog_key = prepared.map_or_else(
            || fog_content_key(options.fog, None),
            |content| content.fog_key,
        );
        let mut builds: Vec<PackageBuild> = Vec::new();
        builds.try_reserve_exact(packages.len()).map_err(other)?;
        let mut keys: Vec<ContentKey> = Vec::new();
        keys.try_reserve_exact(packages.len()).map_err(other)?;
        for (index, package) in packages.iter().enumerate() {
            let placement = live.get(index).and_then(Option::as_ref);
            let package_id = match package.prepared_materials {
                Some(prepared) => library.register_package_prepared(
                    &package.label,
                    package.bytes,
                    Some(prepared),
                )?,
                None => library.register_package(&package.label, package.bytes)?,
            };
            keys.push(content_key_with_alpha(
                package,
                placement,
                light_digest,
                fog_key,
                options.polygon_alpha_cap_enabled,
            ));
            let mut build = PackageBuild::new(Some(package_id));
            if let Some(prepared) = prepared {
                let source = prepared
                    .builds
                    .get(index)
                    .filter(|_| prepared.keys.get(index) == keys.get(index))
                    .ok_or_else(|| other("prepared scene does not match selected picture"))?;
                apply_prepared_package(
                    device,
                    queue,
                    &mut library,
                    package,
                    source,
                    &mut build,
                    false,
                )?;
            } else {
                prepare_package_content(
                    Some((device, queue, &mut library)),
                    package,
                    placement,
                    &mut context,
                    &mut diagnostics,
                    &mut build,
                )?;
            }
            builds.push(build);
        }
        if let Some(prepared) = prepared {
            diagnostics.extend(prepared.diagnostics.iter().cloned());
        }
        let mut particles = ParticleBuild::default();
        let particle_sources = prepared
            .map(|prepared| prepared.particle_sources.clone())
            .unwrap_or_default();
        if let Some(prepared) = prepared {
            particles.clone_from_source(&prepared.particles);
            resolve_particle_materials(
                device,
                queue,
                &mut library,
                &particle_sources,
                &mut particles,
            )?;
        }
        // The sampling this content was uploaded under, and what that cost.
        // Stated by every scene so a capture report says which mode produced
        // it rather than leaving the reader to infer it from the pixels.
        diagnostics.try_reserve(1).map_err(other)?;
        diagnostics.push(format!(
            "materials: {} tap, {} minification; {} texel(s) uploaded, {} of them generated mip levels",
            library.filter().label(),
            library.filtering().label(),
            library.uploaded_texels(),
            library.mip_texels(),
        ));
        let package_time = probe.mark();
        let assembled = assemble(&builds, packages, &particles, &ProjectorBuild::default())?;
        let assemble_time = probe.mark();

        let vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene vertices"),
            size: assembled.vertex_len.max(4) as u64,

            usage: scene_vertex_usage(),
            mapped_at_creation: false,
        });
        write_scene_vertices(
            queue,
            &vertices,
            scene_vertex_sources(&builds, &ProjectorBuild::default(), &particles),
        )?;
        let indices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene indices in paint order"),
            size: (assembled.index_capacity.max(1) as u64) * 4,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene camera"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                // FRAGMENT as well as VERTEX: FOGCOL is a fragment-stage term.
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene camera"),
            size: CAMERA_UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene camera"),
            layout: &camera_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });
        let feedback_layout = scene_feedback::layout(device, sample_count);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene pass"),
            bind_group_layouts: &[
                Some(&camera_layout),
                Some(library.layout()),
                Some(&feedback_layout),
            ],
            ..Default::default()
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene pass"),
            source: wgpu::ShaderSource::Wgsl(scene_shader_source(sample_count)),
        });
        let ordered_alpha = admission
            .map(|owner| {
                ordered_alpha::OrderedAlpha::new_if_enabled(
                    owner,
                    &camera_layout,
                    library.layout(),
                    &feedback_layout,
                    sample_count,
                )
            })
            .transpose()?
            .flatten()
            .map(RefCell::new);
        let resource_time = probe.mark();
        let mut pipelines = BTreeMap::new();
        // The effect strips' own pipelines only when a mod draws them.
        let effect_strips = if prepared.is_some() && crate::mods_state::feature_enabled("kh2-combo")
        {
            tails::effect_strip_keys(options)
        } else {
            Vec::new()
        };
        // Playback's first-picture hold stops the producer while this
        // initial pass is uploaded, including an authored empty first scene.
        // Prepare the finite set now so the first map/actor cannot compile a
        // new scene pipeline after the audio clock has begun advancing.
        if prepared.is_some() {
            for key in pipeline_keys().chain(effect_strips.iter().copied()) {
                pipelines
                    .entry(key)
                    .or_insert_with(|| build_pipeline(device, &layout, &shader, key, sample_count));
            }
        }
        for item in &assembled.items {
            let key = item.key.variant();
            pipelines
                .entry(key)
                .or_insert_with(|| build_pipeline(device, &layout, &shader, key, sample_count));
        }
        let pipeline_time = probe.mark();
        let mut stats = assembled.stats;
        stats.distinct_pipelines = pipelines.len();
        probe.report(
            "initial",
            packages.len(),
            pipelines.len(),
            &[
                ("packages", package_time),
                ("assemble", assemble_time),
                ("resources", resource_time),
                ("pipelines", pipeline_time),
            ],
            library.timing(),
        );

        let sub_camera = options
            .sub_camera_dimensions
            .map(lycoris_render::view::ordinary_sub_camera)
            .transpose()?;
        let sub_camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ordinary SubCamera"),
            size: CAMERA_UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sub_camera_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ordinary SubCamera"),
            layout: &camera_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: sub_camera_buffer.as_entire_binding(),
            }],
        });
        let bustup_camera_buffer = std::array::from_fn(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("bust-up camera"),
                size: CAMERA_UNIFORM_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let bustup_camera_bind = std::array::from_fn(|slot| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bust-up camera"),
                layout: &camera_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: bustup_camera_buffer[slot].as_entire_binding(),
                }],
            })
        });
        let multipass = multipass_sources
            .into_iter()
            .zip(multipass_images)
            .zip(multipass_cameras)
            .map(|((source, image), camera)| {
                multipass_target(
                    device,
                    &camera_layout,
                    &feedback_layout,
                    sample_count,
                    source,
                    image,
                    camera,
                )
            })
            .collect::<io::Result<Vec<_>>>()?;
        let fetch_pipelines = fetch_pipelines(
            device,
            queue,
            admission,
            &layout,
            &shader,
            sample_count,
            &effect_strips,
        );
        let mut scene = Self {
            lens_flares: lights.map_or_else(Vec::new, materials::LightBindings::lens_flare_sources),
            pipelines,
            fetch_pipelines,
            alpha_stage_pipelines: BTreeMap::new(),
            front_face: front_face(),
            camera_buffer,
            camera_layout,
            projected_pass: RefCell::new(None),
            camera_bind,
            sub_camera,
            sub_camera_buffer,
            sub_camera_bind,
            bustup_camera_buffer,
            bustup_camera_bind,
            multipass,
            vertices,
            indices,
            vertex_capacity: assembled.vertex_len,
            index_capacity: assembled.index_capacity,
            positions: assembled.positions,
            reflect_scratch: RefCell::new(Vec::new()),
            list: assembled.list,
            registration_order: RefCell::new(BTreeMap::new()),
            items: assembled.items,
            visibility: NodeVisibility::default(),
            builds,
            keys,
            offsets: assembled.offsets,
            particles,
            particle_offset: assembled.particle_offset,
            projector_memory: crate::projector_pass::ReceiverMemory::default(),
            projector_block: false,
            particle_sources,
            particle_axes: Cell::new(None),
            particle_scratch: RefCell::new(Vec::new()),
            shader,
            pipeline_layout: layout,
            feedback_layout,
            sample_count,
            nvidia_dx12_msaa_boundary,
            separate_clear_pass,
            clip: RefCell::new(ClipState::default()),
            bustup_clip: std::array::from_fn(|_| RefCell::new(ClipState::default())),
            scene_indices: Cell::new(0),
            draw_stats: Cell::new(SceneDrawStats::default()),
            pass_probe: std::env::var_os("LYCORIS_SCENE_PASS_PROBE")
                .map(|_| RefCell::new(ScenePassProbe::default())),
            alpha_input_probe: alpha_probe::AlphaInputProbe::new().map(RefCell::new),
            ordered_alpha,
            pass_viewport: Cell::new(None),
            canvas: Cell::new(lycoris_render::view::CanvasExtent::NONE),
            #[cfg(test)]
            bundles: RefCell::new(bundle::BundleCache::default()),
            #[cfg(test)]
            bundle_reference: Cell::new(true),
            #[cfg(test)]
            feedback_reference_per_triangle: std::env::var_os("LYCORIS_RESEARCH_FEEDBACK_BASELINE")
                .is_some_and(|value| value == "1"),
            materials: library,
            shadows: assembled.shadows,
            shadow_sphere_centers: assembled.sphere_centers,
            diagnostics,
            stats,
            options,
            receivers: assembled.receivers,
            lighting: lights.map(materials::LightBindings::summary),
            lighting_ambient: lights.map_or([0.0; 4], |bindings| bindings.ambient),
            lighting_ambient_source: lights.map_or(
                lycoris_render::ambient::AmbientSource::Constructed,
                |bindings| bindings.ambient_source,
            ),
            scene_box: assembled.scene_box,
            receiver_box: assembled.receiver_box,
            center: assembled.center,
            extent: assembled.extent,
        };
        scene.settle_alpha_paths(device);
        // Projected shadows join the same finite prepared set.
        if prepared.is_some() {
            scene.prewarm_projected(device)?;
        }
        Ok(scene)
    }

    /// Hardware Alpha cannot raise a colour past its source as the GS does
    /// with an alpha over 128: an item known to reach that goes back to the
    /// exact path, with its pipeline.
    fn settle_alpha_paths(&mut self, device: &wgpu::Device) {
        let peaks = self.materials.fixed_alpha_peaks();
        let exact: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(index, item)| {
                item.key.hardware_alpha
                    && !item.shadow
                    && item
                        .key
                        .needs_alpha_feedback(self.alpha_peak(*index, item, &peaks))
            })
            .map(|(index, _)| index)
            .collect();
        let mut missing = Vec::new();
        for index in exact {
            let key = &mut self.items[index].key;
            key.hardware_alpha = false;
            let key = key.variant();
            if !self.pipelines.contains_key(&key) && !missing.contains(&key) {
                missing.push(key);
            }
        }
        for key in missing {
            let pipeline = build_pipeline(
                device,
                &self.pipeline_layout,
                &self.shader,
                key,
                self.sample_count,
            );
            self.pipelines.insert(key, pipeline);
        }
        self.build_missing_alpha_stage_pipelines(device);
    }

    /// Maximum modulated alpha for measured, fixed inputs.
    fn alpha_peak(
        &self,
        index: usize,
        item: &SceneItem,
        peaks: &BTreeMap<usize, u8>,
    ) -> Option<u32> {
        let vertex = if let Some(local) = index.checked_sub(self.particle_offset.item_base) {
            // The camera-facing stream is still a placeholder during planning.
            *self.particles.alpha_peaks.get(local)?
        } else {
            let package = self
                .offsets
                .partition_point(|offset| offset.item_base <= index)
                .checked_sub(1)?;
            let build = self.builds.get(package)?;
            let offset = self.offsets.get(package)?;
            let local = item.vertex_base.checked_sub(offset.vertex_base)?;
            // Fresnel rewrites these vertices' alpha each picture.
            let end = local.saturating_add(item.vertex_count);
            if build.reflect_records.iter().any(|record| {
                record.fresnel.is_some()
                    && record.vertex_base < end
                    && local < record.vertex_base + record.positions.len()
            }) {
                return None;
            }
            let stride = VERTEX_STRIDE as usize;
            build
                .vertex_bytes
                .get(local.checked_mul(stride)?..end.checked_mul(stride)?)?
                .chunks_exact(stride)
                .map(|vertex| vertex[COLOUR_LANE_OFFSET + 3])
                .max()?
        };
        let peak = if item.key.textured {
            let texel = *peaks.get(&item.material)?;
            u32::from(texel) * u32::from(vertex) >> 7
        } else {
            u32::from(vertex)
        };
        Some(peak)
    }

    /// The stage pipelines of every Alpha key [`Self::pipelines`] holds that
    /// has none yet, when multisampled Alpha takes the layered path.
    fn build_missing_alpha_stage_pipelines(&mut self, device: &wgpu::Device) {
        if self.sample_count <= 1 || self.fetch_pipelines.is_some() {
            return;
        }
        let missing: Vec<PipelineKey> = self
            .pipelines
            .keys()
            .filter(|key| key.exact_alpha())
            .filter(|key| !self.alpha_stage_pipelines.contains_key(key))
            .copied()
            .collect();
        for key in missing {
            let stages = build_alpha_stage_pipelines(
                device,
                &self.pipeline_layout,
                &self.shader,
                key,
                self.sample_count,
            );
            self.alpha_stage_pipelines.insert(key, stages);
        }
    }

    /// Replace a layout transactionally, retaining compatible GPU resources.
    /// The caller must pin package bytes until replacement succeeds.
    pub fn replace_scene_content(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        packages: &[ScenePackage<'_>],
        live: &[Option<LivePlacement<'_>>],
        lights: Option<&materials::LightBindings>,
        prepared: &PreparedSceneContent,
    ) -> io::Result<()> {
        let mut probe = LayoutProbe::new();
        let material_before = self.materials.timing();
        if !prepared.valid || prepared.keys.len() != packages.len() {
            return Err(other(
                "replacement CPU preparation did not complete for this layout",
            ));
        }
        self.options.polygon_alpha_cap_enabled = prepared.polygon_alpha_cap_enabled;
        let discovery = multipass_sources(packages)?;
        let incoming_multipass = discovery.sources;
        let retained_multipass: Vec<_> =
            self.multipass.iter().map(|target| target.source).collect();
        let multipass_cameras =
            multipass_cameras(&incoming_multipass, packages, live, self.options)?;
        // A layout that adds, drops or changes a multipass context retargets
        // only those contexts and keeps the rest of the pass: its pipelines,
        // targets and every decoded image the next layout still draws. A new
        // context's target is built here and registered only in the staged
        // library; the kept targets move at commit. Retiring the whole
        // view instead cost the first battle picture after the `archdemon_orbs`
        // map 115-127 ms.
        let mut created_multipass = Vec::new();
        if incoming_multipass != retained_multipass {
            let added: Vec<_> = incoming_multipass
                .iter()
                .zip(&multipass_cameras)
                .filter(|(source, _)| !retained_multipass.contains(source))
                .collect();
            let sources: Vec<_> = added.iter().map(|(source, _)| **source).collect();
            let images = multipass_images(device, &sources, self.sample_count)?;
            created_multipass
                .try_reserve_exact(added.len())
                .map_err(other)?;
            for ((source, camera), image) in added.into_iter().zip(images) {
                created_multipass.push(multipass_target(
                    device,
                    &self.camera_layout,
                    &self.feedback_layout,
                    self.sample_count,
                    *source,
                    image,
                    *camera,
                )?);
            }
        }
        // The manager list is an input to every stored colour, so it is part
        // of the content identity (`ContentKey::lights`).
        let light_digest = lights.map_or(0, materials::LightBindings::shading_digest);
        let fog_key = prepared.fog_key;
        let keys: Vec<_> = packages
            .iter()
            .enumerate()
            .map(|(index, package)| {
                content_key_with_alpha(
                    package,
                    live.get(index).and_then(Option::as_ref),
                    light_digest,
                    fog_key,
                    self.options.polygon_alpha_cap_enabled,
                )
            })
            .collect();
        if keys != prepared.keys || prepared.builds.len() != packages.len() {
            return Err(other(
                "replacement CPU content does not match the selected picture",
            ));
        }
        // The previous picture pins the bytes underlying its keys. Match each
        // registration at most once; distinct placements never acquire each
        // other's material identity merely because they share a VFS label.
        let mut used = vec![false; self.keys.len()];
        let owners: Vec<_> = keys
            .iter()
            .map(|key| {
                let index = self.keys.iter().enumerate().position(|(index, old)| {
                    !used.get(index).copied().unwrap_or(true)
                        && old.bytes == key.bytes
                        && old.model_index == key.model_index
                })?;
                if let Some(slot) = used.get_mut(index) {
                    *slot = true;
                }
                self.builds.get(index)?.package_id
            })
            .collect();
        // Staging keeps the old pass intact on any decode/allocation failure.
        // Only old+new layouts can coexist; removed packages are never cached
        // across later layouts and the pixel budget is refunded on eviction.
        let mut library = self.materials.clone();
        for source in &retained_multipass {
            if !incoming_multipass
                .iter()
                .any(|incoming| incoming.one_based_index == source.one_based_index)
            {
                library.unregister_multipass_target(u32::from(source.one_based_index));
            }
        }
        library.retain_packages(&owners.iter().flatten().copied().collect());
        // The particle images the incoming picture still draws, by the source
        // digest that keys them. `retain_packages` keeps every particle bind
        // alive because it cannot tell which are wanted; this is the half that
        // can. Both run **before** the replacement decodes anything, so a slot
        // this frees is reusable and a slot it keeps can never be handed to
        // another image while `particle_cache` still names it.
        library.retain_particle_sources(
            &prepared
                .particle_sources
                .iter()
                .map(|source| source.content_digest.clone())
                .chain(tails::material_digests(&prepared.particles.tail_textures))
                .collect(),
        );
        // Before any package resolves an `MlPs` reference against them.
        for target in &created_multipass {
            library.register_multipass_target(
                device,
                u32::from(target.source.one_based_index),
                &target.image.resolved,
            )?;
        }
        let mut builds = Vec::new();
        builds.try_reserve_exact(packages.len()).map_err(other)?;
        for (index, package) in packages.iter().enumerate() {
            let id = match owners.get(index).copied().flatten() {
                Some(id) => id,
                None => library.register_package_prepared(
                    &package.label,
                    package.bytes,
                    package.prepared_materials,
                )?,
            };
            let source = prepared
                .builds
                .get(index)
                .ok_or_else(|| other("missing prepared replacement package"))?;
            let mut build = PackageBuild::new(Some(id));
            apply_prepared_package(
                device,
                queue,
                &mut library,
                package,
                source,
                &mut build,
                false,
            )?;
            builds.push(build);
        }
        let mut particles = ParticleBuild::default();
        particles.clone_from_source(&prepared.particles);
        let particle_sources = prepared.particle_sources.clone();
        resolve_particle_materials(
            device,
            queue,
            &mut library,
            &particle_sources,
            &mut particles,
        )?;
        let package_time = probe.mark();
        // The map's projectors, as `rewrite_content` builds them; none on
        // every map without one, which leaves this assembly as it was.
        let projector_build = match prepared.projectors.as_ref().filter(|p| !p.is_empty()) {
            Some(presentation) => build_projector_passes(
                device,
                queue,
                &mut library,
                presentation,
                &mut self.projector_memory,
                &builds,
                packages,
            ),
            None => ProjectorBuild::default(),
        };
        let assembled = assemble(&builds, packages, &particles, &projector_build)?;
        let assemble_time = probe.mark();
        let mut added_pipelines = BTreeMap::new();
        for item in &assembled.items {
            let key = item.key.variant();
            if !self.pipelines.contains_key(&key) {
                added_pipelines.entry(key).or_insert_with(|| {
                    build_pipeline(
                        device,
                        &self.pipeline_layout,
                        &self.shader,
                        key,
                        self.sample_count,
                    )
                });
            }
        }
        let pipeline_time = probe.mark();
        let added_count = added_pipelines.len();

        #[cfg(test)]
        self.bundles.get_mut().clear();
        if assembled.vertex_len > self.vertex_capacity {
            self.vertices = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("scene vertices"),
                size: assembled.vertex_len as u64,
                usage: scene_vertex_usage(),
                mapped_at_creation: false,
            });
            self.vertex_capacity = assembled.vertex_len;
        }
        if assembled.index_capacity > self.index_capacity {
            self.indices = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("scene indices in paint order"),
                size: assembled.index_capacity as u64 * 4,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.index_capacity = assembled.index_capacity;
        }
        write_scene_vertices(
            queue,
            &self.vertices,
            scene_vertex_sources(&builds, &projector_build, &particles),
        )?;
        self.pipelines.extend(added_pipelines);
        self.builds = builds;
        self.keys = keys;
        self.materials = library;
        self.positions = assembled.positions;
        self.items = assembled.items;
        self.list = assembled.list;
        self.shadows = assembled.shadows;
        self.shadow_sphere_centers = assembled.sphere_centers;
        self.offsets = assembled.offsets;
        self.particles = particles;
        self.particle_offset = assembled.particle_offset;
        // The new items, packages and textures decide which Alpha stays exact.
        self.settle_alpha_paths(device);
        self.projector_block = !projector_build.is_empty();
        self.particle_sources = particle_sources;
        self.particle_axes.set(None);
        if incoming_multipass == retained_multipass {
            for (target, camera) in self.multipass.iter_mut().zip(multipass_cameras) {
                target.camera = camera;
            }
        } else {
            let mut retained = std::mem::take(&mut self.multipass);
            let mut created = created_multipass.into_iter();
            for (source, camera) in incoming_multipass.iter().zip(multipass_cameras) {
                // Sources were matched against the kept list above, and a
                // target was built for every one it lacks, in this order.
                let mut target = match retained.iter().position(|target| target.source == *source) {
                    Some(position) => retained.swap_remove(position),
                    None => created
                        .next()
                        .expect("a target was built for every added multipass context"),
                };
                target.camera = camera;
                self.multipass.push(target);
            }
        }
        self.receivers = assembled.receivers;
        self.scene_box = assembled.scene_box;
        self.receiver_box = assembled.receiver_box;
        self.center = assembled.center;
        self.extent = assembled.extent;
        self.stats = assembled.stats;
        self.stats.distinct_pipelines = self.pipelines.len();
        self.diagnostics.clone_from(&prepared.diagnostics);
        for diagnostic in discovery.diagnostics {
            if !self.diagnostics.contains(&diagnostic) {
                self.diagnostics.push(diagnostic);
            }
        }
        self.lighting = lights.map(materials::LightBindings::summary);
        self.lighting_ambient = lights.map_or([0.0; 4], |bindings| bindings.ambient);
        self.lighting_ambient_source = lights.map_or(
            lycoris_render::ambient::AmbientSource::Constructed,
            |bindings| bindings.ambient_source,
        );
        *self.clip.get_mut() = ClipState::default();
        let commit_time = probe.mark();
        probe.report(
            "replace",
            packages.len(),
            added_count,
            &[
                ("packages", package_time),
                ("assemble", assemble_time),
                ("pipelines", pipeline_time),
                ("commit", commit_time),
            ],
            self.materials.timing().since(material_before),
        );
        Ok(())
    }

    /// Rewrite the content of the placements one tick changed, in place.
    ///
    /// The **content** half of [`crate::presentation::PoseUploadPolicy`]: a
    /// topology change still rebuilds, but changed placements re-run
    /// `lycoris_render::pose::prepare_posed` and `scene::build_package_posed`
    /// and write their vertex data back at the offsets they occupy. A
    /// placement whose [`ContentKey`] (package bytes, root matrix and pinned
    /// pose page address) is unchanged writes nothing. One whose byte length
    /// **grows or shrinks** makes the scene concatenate again from the
    /// kept per-package content, counted separately.
    pub fn rewrite_content(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        packages: &[ScenePackage<'_>],
        live: &[Option<LivePlacement<'_>>],
        lights: Option<&materials::LightBindings>,
        prepared: Option<&PreparedSceneContent>,
    ) -> io::Result<ContentRewrite> {
        if prepared.is_some_and(|content| !content.valid) {
            return Err(other("picture CPU preparation did not complete"));
        }
        if let Some(prepared) = prepared {
            self.options.polygon_alpha_cap_enabled = prepared.polygon_alpha_cap_enabled;
        }
        self.lens_flares =
            lights.map_or_else(Vec::new, materials::LightBindings::lens_flare_sources);
        if packages.len() != self.builds.len() {
            return Err(other(
                "content rewrite package count differs from uploaded scene",
            ));
        }
        let discovery = multipass_sources(packages)?;
        let incoming_multipass = discovery.sources;
        let retained_multipass: Vec<_> =
            self.multipass.iter().map(|target| target.source).collect();
        if incoming_multipass != retained_multipass {
            return Err(other("content rewrite changes multipass target layout"));
        }
        let multipass_cameras =
            multipass_cameras(&incoming_multipass, packages, live, self.options)?;
        let mut rewrite = ContentRewrite {
            placements: packages.len(),
            ..ContentRewrite::default()
        };
        let mut context = ContentContext::new(self.options, lights);
        // The manager list is an input to every stored colour, so it is part
        // of the content identity (`ContentKey::lights`).
        let light_digest = lights.map_or(0, materials::LightBindings::shading_digest);
        let fog_key = prepared.map_or_else(
            || fog_content_key(self.options.fog, None),
            |content| content.fog_key,
        );
        // The gate was already stated once for this scene; a per-tick rewrite
        // must not restate it every tick.
        context.reported_fog_gate = true;
        let mut diagnostics: Vec<String> = Vec::new();
        diagnostics.extend(discovery.diagnostics);
        if let Some(prepared) = prepared {
            diagnostics.extend(prepared.diagnostics.iter().cloned());
        }
        let mut changed: Vec<ChangedPackage> = Vec::new();
        let mut relayout = false;
        for (index, package) in packages.iter().enumerate() {
            let placement = live.get(index).and_then(Option::as_ref);
            let key = content_key_with_alpha(
                package,
                placement,
                light_digest,
                fog_key,
                self.options.polygon_alpha_cap_enabled,
            );
            let retained = self
                .keys
                .get(index)
                .ok_or_else(|| other("content rewrite names no key"))?;
            if *retained == key {
                rewrite.unchanged += 1;
                continue;
            }
            // The slot must still hold the same *package*. Its material
            // identity was minted once, and handing another package's bytes to
            // it would resolve that package's references against this one's
            // decoded images. A composition that moved a package between slots
            // is a scene replacement, and the caller is told so.
            if !retained.same_slot(&key) {
                return Err(other(format!(
                    "placement {index} package differs from uploaded scene"
                )));
            }
            let before = {
                let build = self
                    .builds
                    .get(index)
                    .ok_or_else(|| other("content rewrite names no package"))?;
                (
                    build.vertex_bytes.len(),
                    build.items.len(),
                    build.shadows.len(),
                )
            };
            // Only the colour half moved. The geometry this slot already holds
            // is the geometry this picture draws, so its four colour bytes per
            // vertex are patched and everything else is left where it is: the
            // flat positions, the paint list, the shadow corners and the
            // kept wave filters are all untouched below.
            let shade_only = context.colour_lane
                && retained.same_geometry(&key)
                && self
                    .builds
                    .get(index)
                    .is_some_and(|build| build.shade.complete)
                && prepared.is_none_or(|prepared| {
                    prepared
                        .builds
                        .get(index)
                        .is_some_and(|source| source.shade.complete)
                });
            let replanned = {
                let build = self
                    .builds
                    .get_mut(index)
                    .ok_or_else(|| other("content rewrite names no package"))?;
                if let Some(prepared) = prepared {
                    let source = prepared
                        .builds
                        .get(index)
                        .filter(|_| prepared.keys.get(index) == Some(&key))
                        .ok_or_else(|| {
                            other("prepared content does not match the selected picture")
                        })?;
                    apply_prepared_package(
                        device,
                        queue,
                        &mut self.materials,
                        package,
                        source,
                        build,
                        shade_only,
                    )?
                } else if shade_only {
                    shade_only_content(placement, &context, package.colour_rate, build)?;
                    false
                } else {
                    prepare_package_content(
                        Some((device, queue, &mut self.materials)),
                        package,
                        placement,
                        &mut context,
                        &mut diagnostics,
                        build,
                    )?
                }
            };
            let build = self
                .builds
                .get(index)
                .ok_or_else(|| other("content rewrite names no package"))?;
            if build.vertex_bytes.len() != before.0
                || build.items.len() != before.1
                || build.shadows.len() != before.2
            {
                relayout = true;
            }
            rewrite.rewritten += 1;
            rewrite.replanned += usize::from(replanned);
            rewrite.shaded_only += usize::from(shade_only);
            if shade_only {
                rewrite.colour_bytes += build.positions.len() * COLOUR_LANE_BYTES;
            }
            rewrite.items += build.items.len();
            rewrite.vertex_bytes += build.vertex_bytes.len();
            if let Some(stored) = self.keys.get_mut(index) {
                *stored = key;
            }
            changed.try_reserve(1).map_err(other)?;
            changed.push(ChangedPackage {
                index,
                replanned,
                shade_only,
            });
        }
        rewrite.diagnostics = diagnostics.len();
        rewrite.unpack_hits = context.unpack_hits;
        rewrite.unpack_misses = context.unpack_misses;
        rewrite.unpack_bytes = self
            .builds
            .iter()
            .map(|build| build.unpack.retained_bytes())
            .sum();
        if let Some(prepared) = prepared {
            rewrite.unpack_hits = prepared.stats.unpack_hits;
            rewrite.unpack_misses = prepared.stats.unpack_misses;
            rewrite.unpack_bytes = prepared.stats.unpack_bytes;
            rewrite.shade_refused = prepared.stats.shade_refused;
            rewrite.seeded = prepared.stats.seeded;
        }
        // The tick's particles. Their key is the published sprite page and the
        // camera basis, so a repeated picture writes none of this; a live count
        // that moved changes only the particle range, because assembly put it
        // after every package.
        let mut particles_changed = false;
        if let Some(prepared) = prepared {
            let held_tick = self.particles.tick;
            let held_key = self.particles.key.as_ref().map_or(0, |key| key.content);
            let source_moved = self.particle_sources.len() != prepared.particle_sources.len()
                || self
                    .particle_sources
                    .iter()
                    .zip(&prepared.particle_sources)
                    .any(|(held, incoming)| !Arc::ptr_eq(held, incoming));
            if source_moved || self.particles.key != prepared.particles.key {
                self.particles.clone_from_source(&prepared.particles);
                self.particle_sources.clone_from(&prepared.particle_sources);
                let sources = self.particle_sources.clone();
                resolve_particle_materials(
                    device,
                    queue,
                    &mut self.materials,
                    &sources,
                    &mut self.particles,
                )?;
                self.particle_axes.set(None);
                particles_changed = true;
            }
            if particle_probe() {
                eprintln!(
                    "particles.probe rewrite prepared_tick={} held_tick={held_tick} \
                     prepared_key={:016x} held_key={held_key:016x} rewritten={particles_changed}",
                    prepared.particles.tick,
                    prepared.particles.key.as_ref().map_or(0, |key| key.content),
                );
            }
        }
        rewrite.particles_rewritten = particles_changed;
        rewrite.particle_engines = self.particles.engines;
        rewrite.particle_quads = self.particles.quads;
        // The map's projectors (the projector manager, published per picture).
        // A projector moves every tick and the projector is chosen per receiver,
        // so while any exists, or the buffers still hold a projector block or
        // a receiver's override bind, the scene is laid out again. With none,
        // both are false and this rewrite takes exactly the paths it took
        // before projectors existed.
        let projectors = prepared
            .and_then(|content| content.projectors.as_ref())
            .filter(|presentation| !presentation.is_empty())
            .map(Arc::clone);
        let projectors_relayout = projectors.is_some() || self.projector_block;
        if projectors_relayout {
            relayout = true;
        }
        if changed.is_empty() && !particles_changed && !projectors_relayout {
            for (target, camera) in self.multipass.iter_mut().zip(multipass_cameras) {
                target.camera = camera;
            }
            return Ok(rewrite);
        }
        #[cfg(test)]
        if particles_changed {
            self.bundles.get_mut().clear();
        }
        #[cfg(test)]
        if relayout || changed.iter().any(|package| package.replanned) {
            self.bundles.get_mut().clear();
        }
        if relayout {
            // A placement's byte length moved, so every later offset moves with
            // it: the scene is concatenated again from the kept per-package
            // content and written whole. Only the buffers grow; the pipelines,
            // the shader module and the material library do not.
            let projector_build = match &projectors {
                Some(presentation) => build_projector_passes(
                    device,
                    queue,
                    &mut self.materials,
                    presentation,
                    &mut self.projector_memory,
                    &self.builds,
                    packages,
                ),
                None => ProjectorBuild::default(),
            };
            let assembled = assemble(&self.builds, packages, &self.particles, &projector_build)?;
            self.projector_block = !projector_build.is_empty();
            if assembled.vertex_len > self.vertex_capacity {
                self.vertices = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("scene vertices"),
                    size: assembled.vertex_len as u64,
                    usage: scene_vertex_usage(),
                    mapped_at_creation: false,
                });
                self.vertex_capacity = assembled.vertex_len;
                rewrite.grown += 1;
            }
            if assembled.index_capacity > self.index_capacity {
                self.indices = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("scene indices in paint order"),
                    size: (assembled.index_capacity as u64) * 4,
                    usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.index_capacity = assembled.index_capacity;
                rewrite.grown += 1;
            }
            write_scene_vertices(
                queue,
                &self.vertices,
                scene_vertex_sources(&self.builds, &projector_build, &self.particles),
            )?;
            rewrite.vertex_bytes = assembled.vertex_len;
            rewrite.relaid_out = true;
            self.positions = assembled.positions;
            self.items = assembled.items;
            self.list = assembled.list;
            self.shadows = assembled.shadows;
            self.shadow_sphere_centers = assembled.sphere_centers;
            self.offsets = assembled.offsets;
            self.particle_offset = assembled.particle_offset;
            // Assembly supplies placeholder particle vertices. Even unchanged
            // particles need expansion into their new GPU buffer span.
            self.particle_axes.set(None);
            self.receivers = assembled.receivers;
            self.scene_box = assembled.scene_box;
            self.receiver_box = assembled.receiver_box;
            self.center = assembled.center;
            self.extent = assembled.extent;
            self.stats = assembled.stats;
        } else {
            // A growth reuploads the complete updated prefix to the new buffer.
            let growing = particles_changed
                && self
                    .particle_offset
                    .vertex_base
                    .checked_mul(VERTEX_STRIDE as usize)
                    .and_then(|base| base.checked_add(self.particles.vertex_bytes.len()))
                    .is_none_or(|end| end > self.vertex_capacity);
            for &ChangedPackage {
                index,
                replanned,
                shade_only,
            } in &changed
            {
                let offset = *self
                    .offsets
                    .get(index)
                    .ok_or_else(|| other("content rewrite names no offset"))?;
                let build = self
                    .builds
                    .get(index)
                    .ok_or_else(|| other("content rewrite names no package"))?;
                // A colour-lane rewrite changed no position, no paint item and
                // no shadow corner, so the flat buffers already hold this
                // picture's values and are not written again.
                if !shade_only {
                    splice_package(
                        build,
                        offset,
                        replanned,
                        SceneBuffers {
                            positions: &mut self.positions,
                            items: &mut self.items,
                            list: &mut self.list,
                            shadows: &mut self.shadows,
                            centers: &mut self.shadow_sphere_centers,
                        },
                    )?;
                } else {
                    let end = offset
                        .shadow_base
                        .checked_add(build.shadows.len())
                        .ok_or_else(|| other("shadow rate range overflow"))?;
                    let flat = self
                        .shadows
                        .get_mut(offset.shadow_base..end)
                        .ok_or_else(|| other("shadow rate range outside scene"))?;
                    for (target, source) in flat.iter_mut().zip(&build.shadows) {
                        target.programmable_colour_rate = source.programmable_colour_rate;
                    }
                }
                if !growing {
                    queue.write_buffer(
                        &self.vertices,
                        offset.vertex_base as u64 * VERTEX_STRIDE,
                        &build.vertex_bytes,
                    );
                }
            }
            if particles_changed {
                self.splice_particles(device, queue, &mut rewrite)?;
            }
            let (scene_box, focus_box, receiver_box) = package_boxes(&self.builds, packages);
            let clear_only = completed_empty_scene(&self.builds, packages);
            self.scene_box = scene_box
                .or_else(|| clear_only.then_some(([0.0; 3], [0.0; 3])))
                .ok_or_else(|| other("scene produced no bounds"))?;
            self.receiver_box = receiver_box;
            let (center, extent) = if clear_only {
                ([0.0; 3], 1.0)
            } else {
                fitted_view(focus_box.or(scene_box))?
            };
            self.center = center;
            self.extent = extent;
            let mut stats = SceneStats::default();
            for build in &self.builds {
                stats.accumulate(&build.stats);
            }
            stats.particle_engines = self.particles.engines;
            stats.particle_quads = self.particles.quads;
            stats.particle_partial_spheres = self.particles.partial_spheres;
            stats.items += self.particles.items.len();
            stats.triangles += self.particles.quads * 2;
            self.stats = stats;
        }
        // A pose that moved a record into another blend or depth state names a
        // pipeline the build never saw. It is compiled from the kept shader
        // module and layout; every pipeline the scene already has is kept.
        let mut missing: Vec<PipelineKey> = Vec::new();
        for item in &self.items {
            let key = item.key.variant();
            if !self.pipelines.contains_key(&key) && !missing.contains(&key) {
                missing.try_reserve(1).map_err(other)?;
                missing.push(key);
            }
        }
        for key in missing {
            let pipeline = build_pipeline(
                device,
                &self.pipeline_layout,
                &self.shader,
                key,
                self.sample_count,
            );
            self.pipelines.insert(key, pipeline);
        }
        self.settle_alpha_paths(device);
        self.stats.distinct_pipelines = self.pipelines.len();
        for diagnostic in diagnostics {
            if self.diagnostics.len() >= MAX_REWRITE_DIAGNOSTICS
                || self.diagnostics.contains(&diagnostic)
            {
                continue;
            }
            self.diagnostics.try_reserve(1).map_err(other)?;
            self.diagnostics.push(diagnostic);
        }
        for (target, camera) in self.multipass.iter_mut().zip(multipass_cameras) {
            target.camera = camera;
        }
        Ok(rewrite)
    }

    /// Expand this tick's particle quads for one camera and upload them.
    ///
    /// The billboard depends on the camera, which is not known where the tick
    /// is prepared, so the corners are written here, per camera, advancing no
    /// pool and reading no live world. An unmoved basis writes nothing.
    ///
    /// `view_rows` is `GameCamera::view()` (world-to-view as `M * point`), so
    /// the camera's axes are its **rows**: the basis comes from
    /// [`lycoris_render::particle_draw::camera_billboard_axes`], **not** from
    /// `sprites::billboard_axes`, which takes columns; the transposed basis
    /// collapses every sprite to a sliver whenever the camera is rotated.
    fn expand_particles(
        &self,
        queue: &wgpu::Queue,
        view_rows: &[[f32; 4]; 4],
        sub_view: Option<&[[f32; 4]; 4]>,
        camera: Option<&GameCamera>,
    ) -> io::Result<()> {
        let probe = particle_probe()
            .then(|| PARTICLE_PROBE_FRAME.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1);
        if self.particles.items.is_empty() {
            if let Some(frame) = probe {
                eprintln!(
                    "particles.probe drawn frame={frame} particle_tick={} quads=0 engines={} \
                     wrote=empty",
                    self.particles.tick, self.particles.engines,
                );
            }
            return Ok(());
        }
        let (right, up) = lycoris_render::particle_draw::camera_billboard_axes(view_rows);
        let locked = sub_view
            .filter(|_| self.particles.draws.iter().any(|draw| draw.screen_locked))
            .map(lycoris_render::particle_draw::camera_billboard_axes);
        let (locked_right, locked_up) = locked.unwrap_or(([0.0; 3], [0.0; 3]));
        let axes: [u32; 12] = std::array::from_fn(|lane| match lane {
            0..3 => right[lane].to_bits(),
            3..6 => up[lane - 3].to_bits(),
            6..9 => locked_right[lane - 6].to_bits(),
            _ => locked_up[lane - 9].to_bits(),
        });
        let lines = self
            .particles
            .draws
            .iter()
            .any(|draw| draw.shape == particle_draw::ElementShape::LineStrip);
        let filters = self
            .particles
            .draws
            .iter()
            .any(|draw| matches!(draw.shape, particle_draw::ElementShape::FilterSprite { .. }));
        // A line strip's clip judgement follows the whole camera, not only
        // its rotation, so a picture with one is always rewritten.
        let unchanged = !lines && self.particle_axes.get() == Some(axes);
        let mut scratch = self.particle_scratch.borrow_mut();
        if !unchanged {
            // A degenerate clip window has no judgement to make; those
            // segments keep host clipping rather than stopping the picture.
            let frame = ParticleFrame {
                clip: camera.and_then(|camera| ParticleClip::from_camera(camera).ok()),
                locked_clip: self
                    .sub_camera
                    .as_ref()
                    .and_then(|camera| ParticleClip::from_camera(camera).ok()),
                capture_mode: if filters {
                    self.filter_capture_mode()?
                } else {
                    0
                },
            };
            expand_particle_corners(&self.particles, right, up, locked, frame, &mut scratch)?;
            queue.write_buffer(
                &self.vertices,
                self.particle_offset.vertex_base as u64 * VERTEX_STRIDE,
                &scratch,
            );
            self.particle_axes.set(Some(axes));
        }
        if let Some(frame) = probe {
            // The bytes the GPU actually holds for this picture's particles:
            // the ones just written, or the ones a short circuit left standing.
            let mut corners = 0xcbf2_9ce4_8422_2325u64;
            for byte in scratch.iter() {
                corners ^= u64::from(*byte);
                corners = corners.wrapping_mul(0x0000_0100_0000_01b3);
            }
            let mut basis = 0xcbf2_9ce4_8422_2325u64;
            for lane in axes {
                for byte in lane.to_le_bytes() {
                    basis ^= u64::from(byte);
                    basis = basis.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
            eprintln!(
                "particles.probe drawn frame={frame} particle_tick={} digest={:016x} \
                 key={:016x} page={:#018x} quads={} engines={} base={} axes={basis:016x} \
                 corners={corners:016x} wrote={}",
                self.particles.tick,
                self.particles.digest,
                self.particles.key.as_ref().map_or(0, |key| key.content),
                self.particles
                    .page
                    .as_ref()
                    .map_or(0, |page| Arc::as_ptr(page) as usize),
                self.particles.quads,
                self.particles.engines,
                self.particle_offset.vertex_base,
                !unchanged,
            );
            // One line per submitting draw: what each engine actually expands
            // to, so a picture that is missing an engine's contribution can be
            // told from one whose contribution is drawn and then covered.
            for draw in self
                .particles
                .draws
                .iter()
                .filter(|d| !d.elements.is_empty())
            {
                let mut minimum = [f32::INFINITY; 3];
                let mut maximum = [f32::NEG_INFINITY; 3];
                let mut alpha = 0.0f32;
                for element in &draw.elements {
                    let quad = element.quad_for(draw.shape, right, up);
                    alpha = alpha.max(element.colour[3]);
                    for corner in quad.corners {
                        for axis in 0..3 {
                            minimum[axis] = minimum[axis].min(corner[axis]);
                            maximum[axis] = maximum[axis].max(corner[axis]);
                        }
                    }
                }
                eprintln!(
                    "particles.probe draw label={} elements={} blend={:?} bucket={} \
                     image={:?} max_alpha={alpha:.2} min={minimum:?} max={maximum:?}",
                    draw.label,
                    draw.elements.len(),
                    draw.blend,
                    draw.bucket,
                    draw.image,
                );
            }
        }
        Ok(())
    }

    /// The particle content this scene currently holds: the tick it was
    /// published at, [`SceneParticles::digest`] and the quad count. It exists
    /// for `LYCORIS_PARTICLE_PROBE`, so a capture can say which tick's
    /// particles the picture it wrote actually carries.
    pub(crate) fn particle_probe_state(&self) -> (u64, u64, usize) {
        (
            self.particles.tick,
            self.particles.digest,
            self.particles.quads,
        )
    }

    pub(crate) fn particle_probe_gpu(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> String {
        let length = self.particles.vertex_bytes.len() as u64;
        if length == 0 {
            return "gpu=empty".to_owned();
        }
        let offset = self.particle_offset.vertex_base as u64 * VERTEX_STRIDE;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("particle vertex probe"),
            size: length,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.vertices, offset, &readback, 0, length);
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        if device.poll(wgpu::PollType::wait_indefinitely()).is_err() {
            return "gpu=poll-failed".to_owned();
        }
        if receiver.recv().is_err() {
            return "gpu=unmapped".to_owned();
        }
        let Ok(bytes) = readback.slice(..).get_mapped_range() else {
            return "gpu=unreadable".to_owned();
        };
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in bytes.iter() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        // The first quad's colour, as the GPU holds it: bytes 20..24 of the
        // first vertex. It is the lane the divergence this probe chases moves.
        let colour: Vec<u8> = bytes.get(20..24).map(<[u8]>::to_vec).unwrap_or_default();
        drop(bytes);
        readback.unmap();
        format!("gpu={hash:016x} first_colour={colour:?} bytes={length} offset={offset}")
    }

    /// The submission order the last picture was drawn in, hashed, with the
    /// positions the particle items took in it. `LYCORIS_PARTICLE_PROBE` only:
    /// an additive draw that saturates is order-dependent, so a picture that
    /// differs with identical vertices has to be checked against the order the
    /// near-plane stage and the depth sort produced.
    pub(crate) fn particle_probe_order(&self) -> String {
        let state = self.clip.borrow();
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for (item, start, count) in &state.draws {
            for value in [*item as u64, *start as u64, *count as u64] {
                for byte in value.to_le_bytes() {
                    hash ^= u64::from(byte);
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
        let particles: Vec<String> = state
            .draws
            .iter()
            .enumerate()
            .filter(|(_, (item, _, _))| *item >= self.particle_offset.item_base)
            .map(|(at, (item, start, count))| format!("at {at} item {item} {start}..+{count}"))
            .collect();
        format!(
            "order={hash:016x} draws={} rejected={} particles=[{}]",
            state.draws.len(),
            state.rejected,
            particles.join(", ")
        )
    }

    /// Everything between this scene's particle rows and the pixels: the
    /// resolved material and shader flags of every particle submission, where
    /// each one sits in the painted order, and the colours the first draw's
    /// elements carry. `LYCORIS_PARTICLE_PROBE` only.
    pub(crate) fn particle_probe_draws(&self) -> String {
        let items: Vec<String> = self
            .particles
            .items
            .iter()
            .zip(&self.particles.paint)
            .zip(&self.particles.flags)
            .map(|((item, paint), flags)| {
                format!(
                    "(node {} material {} flags {flags:#x} base {} tris {} bucket {} blend {})",
                    paint.node_index,
                    item.material,
                    item.vertex_base,
                    item.triangles.len(),
                    paint.bucket,
                    paint.blend.name(),
                )
            })
            .collect();
        let colours: Vec<String> = self
            .particles
            .draws
            .iter()
            .flat_map(|draw| draw.elements.iter())
            .map(|element| {
                format!(
                    "({:.4},{:.4},{:.4},{:.4})",
                    element.colour[0], element.colour[1], element.colour[2], element.colour[3]
                )
            })
            .collect();
        format!(
            "items {} of {} painted, offset {:?}: {}; colours {}",
            self.particles.items.len(),
            self.list.items.len(),
            self.particle_offset,
            items.join(" "),
            colours.join(" ")
        )
    }

    /// Replace the particle tail of the flat buffers in place.
    ///
    /// The particle content is concatenated after every package, so its length
    /// is the only one that may move without disturbing an offset: the
    /// positions, the submissions and the paint items are truncated back to the
    /// bases assembly recorded and re-extended, and one queue write covers the
    /// new vertex bytes. Nothing before [`Self::particle_offset`] is read or
    /// written. A picture whose particles grew past the buffer reallocates and
    /// re-uploads, which is counted as a growth exactly as a package's is.
    fn splice_particles(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rewrite: &mut ContentRewrite,
    ) -> io::Result<()> {
        let offset = self.particle_offset;
        if offset.vertex_base > self.positions.len()
            || offset.item_base > self.items.len()
            || offset.item_base > self.list.items.len()
        {
            return Err(other("particle range outside uploaded scene"));
        }
        self.positions.truncate(offset.vertex_base);
        self.items.truncate(offset.item_base);
        self.list.items.truncate(offset.item_base);
        self.positions
            .try_reserve(self.particles.positions.len())
            .map_err(other)?;
        self.positions.extend_from_slice(&self.particles.positions);
        self.items
            .try_reserve(self.particles.items.len())
            .map_err(other)?;
        for item in &self.particles.items {
            self.items.push(rebase_item(item, offset.vertex_base)?);
        }
        self.list
            .items
            .try_reserve(self.particles.paint.len())
            .map_err(other)?;
        self.list.items.extend(self.particles.paint.iter().cloned());
        let base = offset.vertex_base as u64 * VERTEX_STRIDE;
        let end = base
            .checked_add(self.particles.vertex_bytes.len() as u64)
            .ok_or_else(|| other("particle vertex range overflow"))?;
        if end > self.vertex_capacity as u64 {
            // Grow, then re-upload every package's bytes: the buffer is new, so
            // the untouched prefix has to be written into it as well.
            let size = usize::try_from(end).map_err(other)?;
            self.vertices = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("scene vertices"),
                size: size as u64,
                usage: scene_vertex_usage(),
                mapped_at_creation: false,
            });
            self.vertex_capacity = size;
            rewrite.grown += 1;
            for (index, build) in self.builds.iter().enumerate() {
                let package = self
                    .offsets
                    .get(index)
                    .ok_or_else(|| other("package has no offset"))?;
                queue.write_buffer(
                    &self.vertices,
                    package.vertex_base as u64 * VERTEX_STRIDE,
                    &build.vertex_bytes,
                );
            }
        }
        // The splice invalidates particle_axes. The first camera uploads all
        // real corners, including the tail mesh, before consuming this range.
        let index_capacity: usize = self.items.iter().map(|item| item.triangles.len() * 3).sum();
        if index_capacity > self.index_capacity {
            self.indices = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("scene indices in paint order"),
                size: (index_capacity as u64) * 4,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.index_capacity = index_capacity;
            rewrite.grown += 1;
        }
        Ok(())
    }

    /// Order, clip and upload for one camera without recording a pass.
    ///
    /// Returns where in the submission order the shadow resolve is inserted:
    /// `PaintList::shadow_resolve_index` over the receiver model indices this
    /// scene was built with. `None` is "no receiver", the legitimate empty
    /// result — never a silent decision to resolve somewhere else.
    ///
    /// `camera` is the game camera the frame is drawn with, or `None` for the
    /// inspection orbit. It selects the near-plane policy ([`clip_policy`]) and
    /// the eye shared by the depth key and the sphere-map submissions.
    pub fn prepare(
        &self,
        queue: &wgpu::Queue,
        clip_rows: &[[f32; 4]; 4],
        view_rows: &[[f32; 4]; 4],
        camera: Option<&GameCamera>,
    ) -> io::Result<Option<usize>> {
        self.prepare_profiled(queue, clip_rows, view_rows, camera, None)
    }

    /// Supply the target and active viewport used by the opt-in disjoint-pass
    /// diagnostic. GeometryView has already validated these values; this check
    /// keeps direct/test callers from making an unsafe grouping claim.
    pub(crate) fn set_pass_partition_viewport(
        &self,
        target: [u32; 2],
        viewport: Option<[u32; 4]>,
    ) -> io::Result<()> {
        let viewport = viewport.unwrap_or([0, 0, target[0], target[1]]);
        if target.contains(&0)
            || viewport[2] == 0
            || viewport[3] == 0
            || viewport[0].saturating_add(viewport[2]) > target[0]
            || viewport[1].saturating_add(viewport[3]) > target[1]
        {
            self.pass_viewport.set(None);
            return Err(other("scene pass viewport is outside the render target"));
        }
        self.pass_viewport
            .set(Some(PassViewport { target, viewport }));
        Ok(())
    }

    /// Fit to window: the canvas the main camera draws this picture into,
    /// set before [`Self::prepare`]. The screen-locked sub camera keeps its
    /// native window, lens, near plane and guard band; only its visible
    /// window grows by the same extent, so the native window lands on the
    /// composed 16:9 frame at the size 16:9 mode gives it over the whole
    /// picture. [`lycoris_render::view::CanvasExtent::NONE`] keeps every bit.
    pub(crate) fn set_canvas(&self, canvas: lycoris_render::view::CanvasExtent) {
        self.canvas.set(canvas);
    }

    /// Render every active authored multipass producer into its runtime texture.
    ///
    /// Each target submission is completed before the ordinary scene order is
    /// prepared, so a matching `MlPs,n` consumer samples this frame's producer
    /// result. The pass-specific order contains direct members and authored
    /// clones only; it never copies the main framebuffer or guesses producers
    /// from the consumer geometry.
    pub(crate) fn render_multipass(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> io::Result<()> {
        for target in &self.multipass {
            let pass_index = target.source.one_based_index;
            if !self
                .items
                .iter()
                .any(|item| item.multipass_target == Some(pass_index))
            {
                continue;
            }

            let clip = target.camera.wgpu_clip()?;
            let view = target.camera.view();
            let mut bytes = [0u8; CAMERA_UNIFORM_BYTES as usize];
            let eye = camera_eye(&target.camera);
            self.prepare_camera_scrolls(queue, eye, None, Some(pass_index))?;
            self.prepare_camera_vertex_materials(queue, eye, view, None, Some(pass_index))?;
            let tail = [
                0.0f32,
                0.0,
                0.0,
                materials::cutout_word(),
                0.0,
                0.0,
                0.0,
                0.0,
                eye[0],
                eye[1],
                eye[2],
                target.camera.far(),
            ];
            for (chunk, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(
                clip.iter()
                    .flatten()
                    .chain(view.iter().flatten())
                    .chain(tail.iter()),
            ) {
                chunk.copy_from_slice(&value.to_le_bytes());
            }
            queue.write_buffer(&target.camera_buffer, 0, &bytes);
            self.expand_particles(queue, view, None, Some(&target.camera))?;
            self.prepare_indices_into(
                queue,
                view,
                Some(&target.camera),
                None,
                None,
                0,
                Some(pass_index),
            )?;
            self.clip.borrow_mut().clip_rows = Some(clip);

            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("multipass producer encoder"),
            });
            {
                let state = self.clip.borrow();
                self.encode_colour_draws(
                    &mut encoder,
                    &target.snapshot,
                    &target.snapshot_source,
                    &SceneColourTarget {
                        colour: &target.image.colour,
                        resolve: (self.sample_count > 1).then_some(&target.image.resolved),
                        depth: &target.image.depth,
                        clear_colour: Some(wgpu::Color::TRANSPARENT),
                        // Host forward depth LessEqual is the semantic
                        // counterpart of GS GEQUAL with its depth-0 clear.
                        clear_depth: true,
                        viewport: None,
                        scissor: None,
                        prelude: None,
                    },
                    &state,
                    &target.camera_bind,
                    false,
                    vec![(0..state.draws.len()).into()],
                )?;
            }
            queue.submit([encoder.finish()]);
        }
        Ok(())
    }

    /// Texture tag mode 2 is evaluated at draw preparation, after the worker has
    /// posed each mesh and before this view samples its material. Only a real
    /// game camera supplies the camera pointer; the inspection orbit
    /// leaves the constructor or last kept counters in place.
    fn prepare_camera_scrolls(
        &self,
        queue: &wgpu::Queue,
        eye: [f32; 3],
        bustup_slot: Option<u8>,
        multipass: Option<u8>,
    ) -> io::Result<()> {
        let bustup = bustup_slot.is_some();
        for (package, build) in self.builds.iter().enumerate() {
            if build.bustup.map(|draw| draw.slot) != bustup_slot || build.plan.is_none() {
                continue;
            }
            for record in &build.camera_scroll_records {
                if record.bustup != bustup {
                    continue;
                }
                let selected = match multipass {
                    Some(pass) => {
                        record.render_pass == pass
                            || pass.checked_sub(1).is_some_and(|bit| {
                                1u32.checked_shl(u32::from(bit))
                                    .is_some_and(|mask| record.clone_passes & mask != 0)
                            })
                    }
                    None => bustup || record.render_pass == 0,
                };
                if !selected {
                    continue;
                }
                // A lit receiver may draw an override bind, whose scroll is its own.
                let material = drawn_material(&self.items, &self.offsets, package, record.item)?;
                let eye = if record.screen_locked && !bustup && multipass.is_none() {
                    camera_eye(
                        self.sub_camera
                            .as_ref()
                            .ok_or_else(|| other("specified-camera object has no SubCamera"))?,
                    )
                } else {
                    eye
                };
                self.materials
                    .update_camera_scroll(queue, material, &record.world, eye)?;
            }
        }
        Ok(())
    }

    fn prepare_camera_vertex_materials(
        &self,
        queue: &wgpu::Queue,
        eye: [f32; 3],
        view_rows: &[[f32; 4]; 4],
        bustup_slot: Option<u8>,
        multipass_target: Option<u8>,
    ) -> io::Result<()> {
        let mut bytes = self.reflect_scratch.borrow_mut();
        let mut uvs = Vec::<[f32; 2]>::new();
        let bustup = bustup_slot.is_some();
        for (package, build) in self.builds.iter().enumerate() {
            if build.bustup.map(|draw| draw.slot) != bustup_slot {
                continue;
            }
            let package_base = self
                .offsets
                .get(package)
                .ok_or_else(|| other("reflect package has no vertex offset"))?
                .vertex_base;
            for record in &build.reflect_records {
                let in_context = match multipass_target {
                    Some(pass) => {
                        record.render_pass == pass
                            || pass.checked_sub(1).is_some_and(|bit| {
                                1u32.checked_shl(u32::from(bit))
                                    .is_some_and(|mask| record.clone_passes & mask != 0)
                            })
                    }
                    None if bustup => true,
                    None => record.render_pass == 0,
                };
                if record.bustup != bustup || !in_context {
                    continue;
                }
                let (eye, view_rows) =
                    if record.screen_locked && !bustup && multipass_target.is_none() {
                        let sub_camera = self
                            .sub_camera
                            .as_ref()
                            .ok_or_else(|| other("specified-camera object has no SubCamera"))?;
                        (camera_eye(sub_camera), sub_camera.view())
                    } else {
                        (eye, view_rows)
                    };
                let count = record.positions.len();
                let start = record
                    .vertex_base
                    .checked_mul(VERTEX_STRIDE as usize)
                    .ok_or_else(|| other("reflect byte offset overflow"))?;
                let length = count
                    .checked_mul(VERTEX_STRIDE as usize)
                    .ok_or_else(|| other("reflect byte length overflow"))?;
                let source = build
                    .vertex_bytes
                    .get(start..start + length)
                    .ok_or_else(|| other("reflect bytes outside package"))?;
                bytes.clear();
                bytes.try_reserve(source.len()).map_err(other)?;
                bytes.extend_from_slice(source);
                uvs.clear();
                uvs.try_reserve(count).map_err(other)?;
                for vertex in bytes.chunks_exact(VERTEX_STRIDE as usize) {
                    let u = f32::from_le_bytes(vertex[12..16].try_into().map_err(other)?);
                    let v = f32::from_le_bytes(vertex[16..20].try_into().map_err(other)?);
                    uvs.push([u, v]);
                }
                for block in &record.blocks {
                    lycoris_render::reflect::apply_record(
                        block,
                        &record.positions,
                        &record.normals,
                        &mut uvs,
                        &record.world,
                        eye,
                    )?;
                }
                for (vertex, uv) in bytes.chunks_exact_mut(VERTEX_STRIDE as usize).zip(&uvs) {
                    vertex[12..16].copy_from_slice(&uv[0].to_le_bytes());
                    vertex[16..20].copy_from_slice(&uv[1].to_le_bytes());
                    // Reflected UVs are no longer the stored ones the island
                    // lanes measure.
                    let flags = u32::from_le_bytes(vertex[24..28].try_into().map_err(other)?)
                        & !FLAG_UV_ISLAND;
                    vertex[24..28].copy_from_slice(&flags.to_le_bytes());
                }
                if let Some(fresnel) = record.fresnel {
                    for (vertex, normal) in bytes
                        .chunks_exact_mut(VERTEX_STRIDE as usize)
                        .zip(&record.normals)
                    {
                        vertex[COLOUR_LANE_OFFSET + 3] = fresnel.alpha(*normal, view_rows)?;
                    }
                }
                let base = package_base
                    .checked_add(record.vertex_base)
                    .and_then(|value| value.checked_mul(VERTEX_STRIDE as usize))
                    .ok_or_else(|| other("reflect upload offset overflow"))?;
                queue.write_buffer(&self.vertices, base as u64, &bytes);
            }
        }
        Ok(())
    }

    /// Optional disjoint preparation phases; callers keep the outer wall time.
    pub(crate) fn prepare_profiled(
        &self,
        queue: &wgpu::Queue,
        clip_rows: &[[f32; 4]; 4],
        view_rows: &[[f32; 4]; 4],
        camera: Option<&GameCamera>,
        mut cost: Option<&mut ScenePreparationCost>,
    ) -> io::Result<Option<usize>> {
        let mut phase = cost.as_ref().map(|_| Instant::now());
        self.draw_stats.set(SceneDrawStats::default());
        if let Some(probe) = &self.alpha_input_probe {
            probe.borrow_mut().begin_picture();
        }
        if let Some(probe) = &self.pass_probe {
            probe.borrow_mut().begin_picture();
        }
        #[cfg(test)]
        self.bundles.borrow_mut().begin_frame();
        let mut bytes = [0u8; CAMERA_UNIFORM_BYTES as usize];
        // The fog pair follows the two matrices: (A, B, enabled, 0) then
        // FOGCOL's three bytes as floats. A pass with no fog state writes zeros,
        // which the shader's `fog.z != 0` test reads as "no fog".
        let fog = self.options.fog.unwrap_or(SceneFog {
            enabled: false,
            a: 0.0,
            b: 0.0,
            colour: [0; 3],
            always: false,
            threshold: None,
        });
        let eye = self.eye(view_rows, camera)?;
        if camera.is_some() || self.sub_camera.is_some() {
            self.prepare_camera_scrolls(queue, eye, None, None)?;
        }
        self.prepare_camera_vertex_materials(queue, eye, view_rows, None, None)?;
        let tail = [
            fog.a,
            fog.b,
            f32::from(u8::from(fog.enabled)),
            materials::cutout_word(),
            f32::from(fog.colour[0]),
            f32::from(fog.colour[1]),
            f32::from(fog.colour[2]),
            0.0,
            eye[0],
            eye[1],
            eye[2],
            camera.map_or(0.0, GameCamera::far),
        ];
        for (chunk, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(
            clip_rows
                .iter()
                .flatten()
                .chain(view_rows.iter().flatten())
                .chain(tail.iter()),
        ) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        queue.write_buffer(&self.camera_buffer, 0, &bytes);
        if let Some(sub_camera) = &self.sub_camera {
            let clip = sub_camera.with_canvas(self.canvas.get()).wgpu_clip()?;
            let eye = camera_eye(sub_camera);
            let tail = [
                0.0f32,
                0.0,
                0.0,
                materials::cutout_word(),
                0.0,
                0.0,
                0.0,
                0.0,
                eye[0],
                eye[1],
                eye[2],
                sub_camera.far(),
            ];
            for (chunk, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(
                clip.iter()
                    .flatten()
                    .chain(sub_camera.view().iter().flatten())
                    .chain(tail.iter()),
            ) {
                chunk.copy_from_slice(&value.to_le_bytes());
            }
            queue.write_buffer(&self.sub_camera_buffer, 0, &bytes);
        }
        let sub_view = self.sub_camera.as_ref().map(GameCamera::view);
        self.expand_particles(queue, view_rows, sub_view, camera)?;
        if let Some(cost) = cost.as_deref_mut() {
            cost.uniform = preparation_mark(&mut phase);
        }
        self.prepare_indices(queue, view_rows, camera, cost)?;
        self.clip.borrow_mut().clip_rows = Some(*clip_rows);
        Ok(self.clip.borrow().resolve_at)
    }

    /// How many packages this scene holds; a probe input.
    #[must_use]
    pub fn package_count(&self) -> usize {
        self.builds.len()
    }

    /// How many of them are bust-up clones.
    #[must_use]
    pub fn bustup_package_count(&self) -> usize {
        self.builds
            .iter()
            .filter(|build| build.bustup.is_some())
            .count()
    }

    /// How many submissions the bust-up context owns.
    #[must_use]
    pub fn bustup_item_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.bustup.is_some())
            .count()
    }

    /// Prepare each portrait with its own camera and a disjoint index range.
    pub fn prepare_bustups(&self, queue: &wgpu::Queue) -> io::Result<[Option<BustupDraw>; 2]> {
        let mut draws = [None; 2];
        let mut index_base = self.scene_indices.get();
        for slot in 0..2 {
            let Some((camera, draw)) = bustup_camera(&self.builds, slot)? else {
                continue;
            };
            // Fit to window: the portrait's 576x416 window is the composed
            // frame, and the camera is widened to the canvas as the scene's
            // own is, so the portrait draws over the whole picture. What the
            // native screen edge cut off then shows in the window's extra
            // room, as the layout UI does, instead of a
            // straight cut at the frame's edge. No canvas leaves it as it was.
            let camera = camera.with_canvas(self.canvas.get());
            let clip = camera.wgpu_clip()?;
            let written =
                self.prepare_bustup(queue, &clip, camera.view(), &camera, slot, index_base)?;
            index_base += written;
            if written != 0 {
                draws[usize::from(slot)] = Some(draw);
            }
        }
        Ok(draws)
    }

    fn prepare_bustup(
        &self,
        queue: &wgpu::Queue,
        clip_rows: &[[f32; 4]; 4],
        view_rows: &[[f32; 4]; 4],
        camera: &GameCamera,
        slot: u8,
        index_base: usize,
    ) -> io::Result<usize> {
        let mut bytes = [0u8; CAMERA_UNIFORM_BYTES as usize];
        let eye = camera_eye(camera);
        self.prepare_camera_scrolls(queue, eye, Some(slot), None)?;
        self.prepare_camera_vertex_materials(queue, eye, view_rows, Some(slot), None)?;
        let tail = [
            0.0f32,
            0.0,
            0.0,
            materials::cutout_word(),
            0.0,
            0.0,
            0.0,
            0.0,
            eye[0],
            eye[1],
            eye[2],
            camera.far(),
        ];
        for (chunk, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(
            clip_rows
                .iter()
                .flatten()
                .chain(view_rows.iter().flatten())
                .chain(tail.iter()),
        ) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        queue.write_buffer(&self.bustup_camera_buffer[usize::from(slot)], 0, &bytes);
        let written = self.prepare_indices_into(
            queue,
            view_rows,
            Some(camera),
            None,
            Some(slot),
            index_base,
            None,
        )?;
        self.bustup_clip[usize::from(slot)].borrow_mut().clip_rows = Some(*clip_rows);
        Ok(written)
    }

    pub(crate) fn feedback_layout(&self) -> &wgpu::BindGroupLayout {
        &self.feedback_layout
    }

    /// A record names FilterTexture and the frame owner has not yet pointed
    /// its slot at a capture.
    pub(crate) fn filter_texture_pending(&self) -> bool {
        self.materials.filter_texture_pending()
    }

    /// A strip samples the frame on display and no copy is registered.
    pub(crate) fn displayed_frame_pending(&self) -> bool {
        self.materials.displayed_frame_pending()
    }

    pub(crate) fn register_displayed_frame(
        &mut self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
    ) -> io::Result<()> {
        self.materials.register_displayed_frame(device, view)
    }

    /// The registered copy was replaced: the slot is pending again.
    pub(crate) fn forget_displayed_frame(&mut self) {
        self.materials.forget_displayed_frame();
    }

    /// A strip samples the frame being drawn and no copy is registered.
    pub(crate) fn drawing_frame_pending(&self) -> bool {
        self.materials.drawing_frame_pending()
    }

    pub(crate) fn register_drawing_frame(
        &mut self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
    ) -> io::Result<()> {
        self.materials.register_drawing_frame(device, view)
    }

    /// The registered copy was replaced: the slot is pending again.
    pub(crate) fn forget_drawing_frame(&mut self) {
        self.materials.forget_drawing_frame();
    }

    /// Whether this frame's paint list draws a strip over the frame being
    /// drawn, so the bucket-8 copy is taken only for frames that read it.
    pub(crate) fn draws_drawing_frame(&self) -> bool {
        let Some(slot) = self.materials.drawing_frame_index() else {
            return false;
        };
        self.clip.borrow().draws.iter().any(|&(index, _, count)| {
            count != 0
                && self
                    .items
                    .get(index)
                    .is_some_and(|item| item.material == slot)
        })
    }

    pub(crate) fn register_filter_texture(
        &mut self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
    ) -> io::Result<()> {
        self.materials.register_filter_texture(device, view)
    }

    /// The registered capture was replaced: the FilterTexture slot is pending
    /// again until the frame owner registers the new one.
    pub(crate) fn forget_filter_texture(&mut self) {
        self.materials.forget_filter_texture();
    }

    /// Whether this frame's paint list draws a FilterTexture record, so the
    /// bucket-8 copy is taken only for frames that read it.
    pub(crate) fn draws_filter_texture(&self) -> bool {
        let Some(slot) = self.materials.filter_texture_index() else {
            return false;
        };
        self.clip.borrow().draws.iter().any(|&(index, _, count)| {
            count != 0
                && self
                    .items
                    .get(index)
                    .is_some_and(|item| item.material == slot)
        })
    }

    /// Encode an ordered colour span, including the destination dependencies
    /// that cannot be represented by fixed-function Alpha blending.
    pub(crate) fn encode_colour_range(
        &self,
        encoder: &mut impl encoder::ColourEncoder,
        snapshot: &GsBlendSnapshot,
        source: &wgpu::BindGroup,
        target: &SceneColourTarget<'_>,
        range: std::ops::Range<usize>,
        ordered_blends: bool,
    ) -> io::Result<()> {
        let ranges = if ordered_blends {
            self.ordered_pass_ranges(range)?
        } else {
            vec![range.into()]
        };
        let state = self.clip.borrow();
        self.encode_colour_draws(
            encoder,
            snapshot,
            source,
            target,
            &state,
            &self.camera_bind,
            true,
            ranges,
        )
    }

    pub(crate) fn portrait_has_direct_draw(&self, slot: u8) -> bool {
        self.bustup_clip
            .get(usize::from(slot))
            .is_some_and(|state| {
                state.borrow().draws.iter().any(|&(index, _, count)| {
                    count > 0
                        && self.items.get(index).is_some_and(|item| {
                            !item.shadow
                                && item.key.blend == BlendMode::Opaque
                                && !item.key.destination_alpha
                        })
                })
            })
    }

    pub(crate) fn encode_bustup_colour(
        &self,
        encoder: &mut impl encoder::ColourEncoder,
        snapshot: &GsBlendSnapshot,
        source: &wgpu::BindGroup,
        target: &SceneColourTarget<'_>,
        slot: u8,
        _ordered_blends: bool,
    ) -> io::Result<()> {
        let state = self
            .bustup_clip
            .get(usize::from(slot))
            .ok_or_else(|| other("bust-up slot is outside the two portrait slots"))?
            .borrow();
        self.encode_colour_draws(
            encoder,
            snapshot,
            source,
            target,
            &state,
            &self.bustup_camera_bind[usize::from(slot)],
            false,
            vec![(0..state.draws.len()).into()],
        )
    }

    /// Refine any backend pass partition with mandatory Alpha dependencies.
    /// Neither an inspection switch nor a backend workaround can suppress
    /// these boundaries. Only primitives with proven disjoint
    /// conservative fragment footprints, or an exact common edge separating
    /// their covered samples, may share a destination snapshot. The order of
    /// every pair whose samples may overlap remains unchanged.
    ///
    /// Each range is its own backend partition unless `one_partition`: then
    /// the ranges are slices of one partition (the triangles of a layered
    /// Alpha run, handed back by the ordered engine one submission slice at
    /// a time), and Alpha triangles are layered across all of them, as the
    /// partition itself would have been.
    fn feedback_pass_ranges(
        &self,
        state: &ClipState,
        target: &SceneColourTarget<'_>,
        ranges: Vec<ScenePassRange>,
        one_partition: bool,
    ) -> io::Result<Vec<Vec<ScenePassRange>>> {
        let draws = &state.draws;
        let needs_feedback = |(item, _, count): (usize, u32, u32)| -> io::Result<bool> {
            let item = self
                .items
                .get(item)
                .ok_or_else(|| other("submission names no scene item"))?;
            Ok(count != 0 && self.reads_destination_snapshot(item))
        };
        let mut result = Vec::new();
        let mut feedback = Vec::new();
        // Ordinary draws waiting behind the pending Alpha layers: none of
        // their fragments meets a pending Alpha triangle, so drawing them
        // after those layers leaves every pixel as the submitted order does.
        let mut waiting = Waiting::default();
        for range in ranges {
            let units = if range.indices.is_some() {
                vec![range]
            } else {
                isolate_pass_ranges(draws, range.submissions, |_, draw| {
                    Ok(if needs_feedback(draw)? {
                        PassIsolation::Submission
                    } else {
                        PassIsolation::Ordinary
                    })
                })?
            };
            let unit_count = units.len();
            for (position, unit) in units.into_iter().enumerate() {
                let selected = draws
                    .get(unit.submissions.clone())
                    .ok_or_else(|| other("submission span is outside the prepared order"))?;
                if selected.len() != 1 || !needs_feedback(selected[0])? {
                    // Only a crossing of ordinary and feedback draws needs
                    // the bounds test. Consecutive feedback units are projected
                    // by the layer planner, and a final ordinary unit stays last.
                    if !feedback.is_empty()
                        && (one_partition || position + 1 < unit_count)
                        && let Some(bounds) = self.deferrable_bounds(state, target, &unit)
                    {
                        for pending in &feedback[waiting.bounded..] {
                            waiting.alpha.extend(
                                self.unit_bounds(state, target, pending)
                                    .unwrap_or_else(|| vec![PixelBounds::EVERYWHERE]),
                            );
                        }
                        waiting.bounded = feedback.len();
                        if !bounds_meet(&bounds, &waiting.alpha) {
                            waiting.ordinary.extend(bounds);
                            waiting.units.push(unit);
                            continue;
                        }
                    }
                    self.append_feedback_groups(state, target, &mut feedback, &mut result)?;
                    waiting.flush(&mut result);
                    result.push(vec![unit]);
                    continue;
                }
                if !waiting.units.is_empty() {
                    let bounds = self
                        .unit_bounds(state, target, &unit)
                        .unwrap_or_else(|| vec![PixelBounds::EVERYWHERE]);
                    if bounds_meet(&bounds, &waiting.ordinary) {
                        self.append_feedback_groups(state, target, &mut feedback, &mut result)?;
                        waiting.flush(&mut result);
                    }
                    waiting.alpha.extend(bounds);
                    waiting.bounded = feedback.len() + 1;
                }
                feedback.push(unit);
            }
            if !one_partition {
                self.append_feedback_groups(state, target, &mut feedback, &mut result)?;
                waiting.flush(&mut result);
            }
        }
        self.append_feedback_groups(state, target, &mut feedback, &mut result)?;
        waiting.flush(&mut result);
        // Even a wholly clipped span can own the target clear and resolve.
        if result.is_empty() {
            result.push(vec![(0..0).into()]);
        }
        Ok(result)
    }

    /// Every triangle's fragment footprint in a unit, or `None` when one has
    /// no known footprint or the unit is too large to bound.
    fn unit_bounds(
        &self,
        state: &ClipState,
        target: &SceneColourTarget<'_>,
        unit: &ScenePassRange,
    ) -> Option<Vec<PixelBounds>> {
        let draws = if unit.indices.is_some() {
            vec![self.range_triangle_draw(&state.draws, unit).ok()?]
        } else {
            state.draws.get(unit.submissions.clone())?.to_vec()
        };
        let mut bounds = Vec::new();
        for (item, start, count) in draws {
            if count / 3 > DEFERRED_TRIANGLE_LIMIT {
                return None;
            }
            for triangle in (start..start.checked_add(count)?).step_by(3) {
                bounds.push(self.feedback_triangle_bounds(state, target, item, triangle)?);
            }
        }
        Some(bounds)
    }

    /// [`Self::unit_bounds`] of an ordinary unit that may wait behind Alpha
    /// layers: whole submissions of colour draws, no shadow volumes.
    fn deferrable_bounds(
        &self,
        state: &ClipState,
        target: &SceneColourTarget<'_>,
        unit: &ScenePassRange,
    ) -> Option<Vec<PixelBounds>> {
        if unit.indices.is_some() {
            return None;
        }
        let plain = state
            .draws
            .get(unit.submissions.clone())?
            .iter()
            .all(|&(item, _, _)| self.items.get(item).is_some_and(|item| !item.shadow));
        if !plain {
            return None;
        }
        self.unit_bounds(state, target, unit)
    }

    fn append_feedback_groups(
        &self,
        state: &ClipState,
        target: &SceneColourTarget<'_>,
        units: &mut Vec<ScenePassRange>,
        result: &mut Vec<Vec<ScenePassRange>>,
    ) -> io::Result<()> {
        if units.is_empty() {
            return Ok(());
        }
        // The dependency proof is about covered samples, so it also applies
        // across material/submission boundaries. Keep backend partitions and
        // non-Alpha draws as barriers, and retain each triangle's real source
        // submission and absolute index when mapping the bounded layers back.
        let mut triangles = Vec::new();
        let mut source_triangles = self.pass_probe.as_ref().map(|_| 0usize);
        for unit in units.drain(..) {
            let (item, start, count) = if unit.indices.is_some() {
                self.range_triangle_draw(&state.draws, &unit)?
            } else {
                state.draws[unit.submissions.start]
            };
            if !count.is_multiple_of(3) {
                return Err(other("prepared submission has a partial triangle"));
            }
            let end = start
                .checked_add(count)
                .ok_or_else(|| other("submission index range overflow"))?;
            if let Some(source_triangles) = &mut source_triangles {
                *source_triangles += (count / 3) as usize;
            }
            triangles.extend(
                (start..end)
                    .step_by(3)
                    .filter(|&index| !self.alpha_test_discards_triangle(state, item, index))
                    .map(|index| (unit.submissions.start, item, index)),
            );
        }
        let count = u32::try_from(triangles.len())
            .ok()
            .and_then(|n| n.checked_mul(3))
            .ok_or_else(|| other("feedback triangle count overflow"))?;
        let size = target.colour.texture().size();
        let tile = feedback_tile_pixels([size.width, size.height]);
        let (groups, stats) = layer_spatial_feedback_footprints(0, count, tile, |triangle| {
            let (_, item, index) = triangles[(triangle / 3) as usize];
            self.feedback_triangle_coverage(state, target, item, index)
        })?;
        if self
            .pass_probe
            .as_ref()
            .is_some_and(|probe| probe.borrow().picture == 1)
            && std::env::var_os("LYCORIS_FEEDBACK_ITEMS").is_some()
        {
            eprintln!(
                "FEEDBACKITEM submissions={} stats={stats:?} groups={}",
                triangles
                    .iter()
                    .map(|&(submission, _, _)| submission)
                    .collect::<std::collections::BTreeSet<_>>()
                    .len(),
                groups.len()
            );
        }
        if let Some(probe) = &self.pass_probe {
            let mut probe = probe.borrow_mut();
            let source_triangles = source_triangles.expect("enabled pass probe source count");
            let rejected = source_triangles - stats.source_triangles;
            // Keep source/saved counts relative to every original triangle,
            // while distinguishing alpha rejection from geometric clipping.
            probe.feedback_source_triangles += source_triangles;
            probe.feedback_alpha_rejected += rejected;
            probe.feedback_ranges += groups.len();
            probe.feedback_saved_passes += stats.saved_passes + rejected;
            probe.feedback_max_group = probe.feedback_max_group.max(stats.max_group);
            probe.feedback_offscreen_triangles += stats.offscreen_triangles;
            probe.feedback_uncertain_triangles += stats.uncertain_triangles;
        }
        for group in groups {
            let mut mapped: Vec<ScenePassRange> = Vec::new();
            for triangle in group.into_iter().flat_map(|indices| indices.step_by(3)) {
                let (submission, _, index) = triangles[(triangle / 3) as usize];
                if let Some(last) = mapped.last_mut().filter(|last| {
                    last.submissions.start == submission
                        && last
                            .indices
                            .as_ref()
                            .is_some_and(|indices| indices.end == index)
                }) {
                    last.indices.as_mut().expect("triangle range").end += 3;
                } else {
                    mapped.push(ScenePassRange {
                        submissions: submission..submission + 1,
                        indices: Some(index..index + 3),
                    });
                }
            }
            result.push(mapped);
        }
        Ok(())
    }

    /// Whether this record's fragments read a destination snapshot captured
    /// just before its layer: integer GS Alpha without framebuffer fetch, and
    /// every DATE record (TEST_1 from the destination-alpha mode), whose
    /// test reads the destination alpha in any blend mode. A DATE record's
    /// triangles are layered like Alpha ones, so each sees the alpha the
    /// records before it wrote, as the GS tests pixel by pixel.
    fn reads_destination_snapshot(&self, item: &SceneItem) -> bool {
        !item.shadow
            && (item.key.destination_alpha
                || (item.key.exact_alpha() && self.fetch_pipelines.is_none()))
    }

    fn alpha_test_discards_triangle(&self, state: &ClipState, item: usize, triangle: u32) -> bool {
        #[cfg(test)]
        if self.feedback_reference_per_triangle {
            return false;
        }
        alpha_test_discards_triangle(
            &self.builds,
            &self.offsets,
            self.particle_offset.item_base,
            &self.items,
            state,
            item,
            triangle,
        )
    }

    fn item_clip_rows(&self, state: &ClipState, item: usize) -> Option<[[f32; 4]; 4]> {
        if self.list.items.get(item)?.screen_locked
            && let Some(rows) = state.sub_camera_clip_rows
        {
            Some(rows)
        } else {
            state.clip_rows
        }
    }

    /// The bounds of [`Self::feedback_triangle_coverage`] after culling,
    /// without building raster corners that culling would not read.
    fn feedback_triangle_bounds(
        &self,
        state: &ClipState,
        target: &SceneColourTarget<'_>,
        item: usize,
        triangle: u32,
    ) -> Option<PixelBounds> {
        let cull = self.items.get(item)?.key.cull;
        let (indices, clip_rows, frame) =
            self.feedback_triangle_input(state, target, item, triangle)?;
        let front = self.front_face;
        if item >= self.particle_offset.item_base {
            let positions = particle_triangle_positions(
                indices,
                &self.particle_scratch.borrow(),
                self.particle_offset.vertex_base,
            )?;
            culled_triangle_bounds(&[0, 1, 2], &positions, &clip_rows, frame, cull, front)
        } else {
            culled_triangle_bounds(indices, &self.positions, &clip_rows, frame, cull, front)
        }
    }

    /// One alpha triangle's indices, its item's clip rows and the pass
    /// viewport it rasterizes in.
    fn feedback_triangle_input<'s>(
        &self,
        state: &'s ClipState,
        target: &SceneColourTarget<'_>,
        item: usize,
        triangle: u32,
    ) -> Option<(&'s [u32], [[f32; 4]; 4], PassViewport)> {
        #[cfg(test)]
        if self.feedback_reference_per_triangle {
            // Independent pixel oracle: no geometric bounds, culling, or
            // shared snapshots from the optimized path.
            return None;
        }
        let begin = usize::try_from(triangle)
            .ok()?
            .checked_sub(state.index_base)?;
        let size = target.colour.texture().size();
        let indices = state.output.get(begin..begin.checked_add(3)?)?;
        let clip_rows = self.item_clip_rows(state, item)?;
        let frame = PassViewport {
            target: [size.width, size.height],
            viewport: target.viewport.unwrap_or([0, 0, size.width, size.height]),
        };
        Some((indices, clip_rows, frame))
    }

    fn feedback_triangle_coverage(
        &self,
        state: &ClipState,
        target: &SceneColourTarget<'_>,
        item: usize,
        triangle: u32,
    ) -> Option<TriangleCoverage> {
        let (indices, clip_rows, frame) =
            self.feedback_triangle_input(state, target, item, triangle)?;
        // The kept particle positions are centres used for sorting. Read
        // the expanded bytes uploaded for this camera to bound the fragments
        // instead. Disjoint sprites can then share an exact GS snapshot, and
        // overlapping sprites copy only their covered rectangle.
        let coverage = if item >= self.particle_offset.item_base {
            particle_triangle_coverage(
                indices,
                &self.particle_scratch.borrow(),
                self.particle_offset.vertex_base,
                &clip_rows,
                frame,
            )
        } else {
            triangle_coverage(indices, &self.positions, &clip_rows, frame)
        }?;
        Some(coverage.with_cull(self.items.get(item)?.key.cull, self.front_face))
    }

    /// Rectangles covering every fragment of `triangles` within the target's
    /// scissor, or the whole scissor when a triangle has no bounds.
    fn feedback_capture_rects(
        &self,
        state: &ClipState,
        target: &SceneColourTarget<'_>,
        triangles: impl Iterator<Item = (usize, u32)>,
    ) -> Vec<[u32; 4]> {
        let size = target.colour.texture().size();
        let scissor = target.scissor.unwrap_or([0, 0, size.width, size.height]);
        let [x, y, width, height] = scissor;
        let mut boxes = Vec::new();
        for (item, triangle) in triangles {
            let Some(coverage) = self.feedback_triangle_coverage(state, target, item, triangle)
            else {
                return vec![scissor];
            };
            let bounds = coverage.bounds;
            // Bounds are finite, integral, nonnegative target pixels. A box
            // left empty by the scissor cannot cover a sample.
            let rect = [
                (bounds.minimum[0] as u32).max(x),
                (bounds.minimum[1] as u32).max(y),
                (bounds.maximum[0] as u32).min(x.saturating_add(width)),
                (bounds.maximum[1] as u32).min(y.saturating_add(height)),
            ];
            if self.items[item].key.blend == BlendMode::DestinationAdd && self.sample_count > 1 {
                coverage.capture_bands(rect, &mut boxes);
            } else {
                boxes.push(rect);
            }
        }
        scene_feedback::covering_rects(boxes)
    }

    fn range_triangle_draw(
        &self,
        draws: &[(usize, u32, u32)],
        range: &ScenePassRange,
    ) -> io::Result<(usize, u32, u32)> {
        let indices = range
            .indices
            .as_ref()
            .ok_or_else(|| other("triangle pass has no index range"))?;
        if range.submissions.end != range.submissions.start.saturating_add(1) {
            return Err(other("triangle pass does not name one submission"));
        }
        let &(item, start, count) = draws
            .get(range.submissions.start)
            .ok_or_else(|| other("triangle pass submission is outside the prepared order"))?;
        let end = start
            .checked_add(count)
            .ok_or_else(|| other("submission index range overflow"))?;
        let count = indices.end.checked_sub(indices.start);
        let offset = indices.start.checked_sub(start);
        if count.is_none_or(|n| n == 0 || n % 3 != 0)
            || offset.is_none_or(|n| n % 3 != 0)
            || indices.end > end
        {
            return Err(other("triangle pass is outside its prepared submission"));
        }
        Ok((
            item,
            indices.start,
            count.ok_or_else(|| other("triangle range underflow"))?,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_colour_draws(
        &self,
        encoder: &mut impl encoder::ColourEncoder,
        snapshot: &GsBlendSnapshot,
        source: &wgpu::BindGroup,
        target: &SceneColourTarget<'_>,
        state: &ClipState,
        camera: &wgpu::BindGroup,
        allow_sub_camera: bool,
        ranges: Vec<ScenePassRange>,
    ) -> io::Result<()> {
        if self.fetch_pipelines.is_none()
            && let Some(ordered) = &self.ordered_alpha
            && ordered.borrow_mut().encode(
                self,
                encoder,
                snapshot,
                source,
                target,
                state,
                camera,
                allow_sub_camera,
                &ranges,
            )?
        {
            return Ok(());
        }
        self.encode_colour_draws_legacy(
            encoder,
            snapshot,
            source,
            target,
            state,
            camera,
            allow_sub_camera,
            ranges,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_colour_draws_legacy(
        &self,
        encoder: &mut impl encoder::ColourEncoder,
        snapshot: &GsBlendSnapshot,
        source: &wgpu::BindGroup,
        target: &SceneColourTarget<'_>,
        state: &ClipState,
        camera: &wgpu::BindGroup,
        allow_sub_camera: bool,
        ranges: Vec<ScenePassRange>,
        one_partition: bool,
    ) -> io::Result<()> {
        let draws = &state.draws;
        let ranges = self.feedback_pass_ranges(state, target, ranges, one_partition)?;
        let mut first = ranges
            .first()
            .map(|group| self.colour_group(draws, group))
            .transpose()?;
        let clears =
            target.clear_colour.is_some() || target.clear_depth || target.prelude.is_some();
        let clear_in_first = clears
            && first.is_some()
            && clear_in_first_group(
                first.as_ref().is_some_and(|(_, feedback)| *feedback),
                self.separate_clear_pass,
            );
        // A clear that cannot load into the first group's pass gets its own,
        // so a first snapshot capture sees the cleared target. Later
        // boundaries preserve both depth and colour samples. A span with no
        // groups has no first pass, so its clear gets one too.
        if clears && !clear_in_first {
            let mut pass = encoder
                .raw()
                .timed_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("scene colour clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target.colour,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: target
                                .clear_colour
                                .map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: target.depth,
                        depth_ops: Some(wgpu::Operations {
                            load: if target.clear_depth {
                                wgpu::LoadOp::Clear(1.0)
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
            if let Some(prelude) = target.prelude {
                restrict_to_target(&mut pass, target);
                prelude(&mut pass);
            }
        }
        let mut stencil_layer = 0u32;
        for (index, group) in ranges.iter().enumerate() {
            let (selected, feedback) = match first.take() {
                Some(group_zero) => group_zero,
                None => self.colour_group(draws, group)?,
            };
            let clear_here = index == 0 && clear_in_first;
            // The preceding pass has ended. Rotate only here, before the
            // complete snapshot capture + colour draw dependency pair.
            if let Some(probe) = &self.alpha_input_probe {
                probe
                    .borrow_mut()
                    .observe_group(self, state, &selected, feedback);
            }
            encoder.before_colour_group()?;
            if feedback {
                snapshot.capture_rects(
                    encoder.raw(),
                    source,
                    &self.feedback_capture_rects(
                        state,
                        target,
                        selected.iter().flat_map(|&(item, start, count)| {
                            (start..start + count)
                                .step_by(3)
                                .map(move |index| (item, index))
                        }),
                    ),
                )?;
            }
            // A multisampled Alpha layer draws in two stages: once per pixel
            // where the destination's samples agree, marking the samples it
            // writes with this layer's stencil value, then per sample on the
            // rest. Each layer has its own value; the first staged layer of
            // this call clears the stencil, which only shadow batches use and
            // clear for themselves.
            let staged = feedback
                && !self.alpha_stage_pipelines.is_empty()
                && selected.iter().all(|&(item, _, _)| {
                    self.items.get(item).is_some_and(|item| {
                        self.alpha_stage_pipelines.contains_key(&item.key.variant())
                    })
                });
            let stencil_ops = staged.then(|| {
                let load = if stencil_layer == 0 || stencil_layer == u32::from(u8::MAX) {
                    stencil_layer = 1;
                    wgpu::LoadOp::Clear(0)
                } else {
                    stencil_layer += 1;
                    wgpu::LoadOp::Load
                };
                wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                }
            });
            let mut pass = encoder
                .raw()
                .timed_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(if feedback {
                        "scene GS integer Alpha"
                    } else {
                        "scene colour span"
                    }),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target.colour,
                        depth_slice: None,
                        resolve_target: if index + 1 == ranges.len() {
                            target.resolve
                        } else {
                            None
                        },
                        ops: wgpu::Operations {
                            load: match target.clear_colour {
                                Some(colour) if clear_here => wgpu::LoadOp::Clear(colour),
                                _ => wgpu::LoadOp::Load,
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: target.depth,
                        depth_ops: Some(wgpu::Operations {
                            load: if clear_here && target.clear_depth {
                                wgpu::LoadOp::Clear(1.0)
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops,
                    }),
                    ..Default::default()
                });
            restrict_to_target(&mut pass, target);
            if clear_here && let Some(prelude) = target.prelude {
                prelude(&mut pass);
            }
            pass.set_bind_group(2, snapshot.feedback_bind(), &[]);
            let coverage = Some((state, target));
            if staged {
                pass.set_stencil_reference(stencil_layer);
                for stage in [AlphaStage::Pixel, AlphaStage::Edges] {
                    self.encode_draws(
                        &mut pass,
                        &selected,
                        camera,
                        allow_sub_camera,
                        coverage,
                        stage,
                    )?;
                }
            } else {
                self.encode_draws(
                    &mut pass,
                    &selected,
                    camera,
                    allow_sub_camera,
                    coverage,
                    AlphaStage::Whole,
                )?;
            }
        }
        Ok(())
    }

    /// The draws one colour group records, and whether its pass first
    /// captures a destination snapshot for them.
    fn colour_group(
        &self,
        draws: &[(usize, u32, u32)],
        group: &[ScenePassRange],
    ) -> io::Result<(Vec<(usize, u32, u32)>, bool)> {
        let mut selected = Vec::new();
        for range in group {
            if range.indices.is_some() {
                selected.push(self.range_triangle_draw(draws, range)?);
            } else {
                selected.extend_from_slice(
                    draws
                        .get(range.submissions.clone())
                        .ok_or_else(|| other("submission span is outside the prepared order"))?,
                );
            }
        }
        let feedback = group.first().is_some_and(|range| range.indices.is_some())
            && selected.first().is_some_and(|&(item, _, _)| {
                self.items
                    .get(item)
                    .is_some_and(|item| self.reads_destination_snapshot(item))
            });
        Ok((selected, feedback))
    }

    pub(crate) fn bundle_stats(&self) -> BundleStats {
        #[cfg(test)]
        {
            self.bundles.borrow().stats()
        }
        #[cfg(not(test))]
        {
            BundleStats::default()
        }
    }

    // Off in normal play: it does not match exactly on DX12 at 4x. Kept
    // for diagnosis only; no runtime knob can enable it.

    pub(crate) fn finish_alpha_input_probe(&self) {
        if let Some(ordered) = &self.ordered_alpha {
            ordered.borrow_mut().finish_picture();
        }
        if let Some(probe) = &self.alpha_input_probe {
            probe
                .borrow_mut()
                .finish_picture(self.options.polygon_alpha_cap_enabled);
        }
    }

    pub(crate) fn draw_stats(&self) -> SceneDrawStats {
        let draws = self.draw_stats.get();
        if let Some(probe) = &self.pass_probe {
            let probe = probe.borrow();
            eprintln!(
                "SCENEPASSTIMING picture={} spans={} submissions={} visible_records={} opaque_records={} alpha_records={} additive_records={} subtract_records={} source_records={} source_triangles={} ranges={} triangle_passes={} disjoint_source_triangles={} disjoint_uncertain_triangles={} disjoint_offscreen_triangles={} disjoint_saved_passes={} disjoint_max_group={} range_build_ms={:.4} encode_calls={} encode_ms={:.4} logical_draws={} draw_calls={} pipeline_sets={} material_sets={}",
                probe.picture,
                probe.spans,
                probe.submissions,
                probe.visible_records,
                probe.opaque_records,
                probe.alpha_records,
                probe.additive_records,
                probe.subtract_records,
                probe.source_records,
                probe.source_triangles,
                probe.ranges,
                probe.triangle_passes,
                probe.disjoint_source_triangles,
                probe.disjoint_uncertain_triangles,
                probe.disjoint_offscreen_triangles,
                probe.disjoint_saved_passes,
                probe.disjoint_max_group,
                probe.range_build.as_secs_f64() * 1000.0,
                probe.encode_calls,
                probe.encode.as_secs_f64() * 1000.0,
                draws.logical_draws,
                draws.draw_calls,
                draws.pipeline_sets,
                draws.material_sets,
            );
            eprintln!(
                "SCENEFEEDBACKTIMING picture={} source_triangles={} ranges={} saved_passes={} max_group={} offscreen_triangles={} uncertain_triangles={} feedback_alpha_rejected={}",
                probe.picture,
                probe.feedback_source_triangles,
                probe.feedback_ranges,
                probe.feedback_saved_passes,
                probe.feedback_max_group,
                probe.feedback_offscreen_triangles,
                probe.feedback_uncertain_triangles,
                probe.feedback_alpha_rejected,
            );
        }
        draws
    }

    /// Partition one ordered submission slice at the MSAA state combination
    /// that requires an attachment boundary on DX12. Ordinary opaque
    /// submissions remain in contiguous ranges; every visible blended draw is
    /// isolated so callers can store/load around it without moving the span's
    /// resolve point. This includes depth-read-only blends: they can intersect
    /// depth stored by an earlier opaque submission.
    pub(crate) fn blend_pass_ranges(
        &self,
        span: std::ops::Range<usize>,
    ) -> Vec<std::ops::Range<usize>> {
        let state = self.clip.borrow();
        debug_assert!(state.draws.get(span.clone()).is_some());
        // `LYCORIS_DX12_PASS_PROBE=all` isolates every submitted primitive
        // record, to tell whether residual DX12 sample variance crosses an
        // opaque/masked attachment write or lies inside one submission; the
        // normal DX12 partition is unchanged unless the process opts in.
        let isolate_all = std::env::var_os("LYCORIS_DX12_PASS_PROBE")
            .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("all"));
        isolate_ranges(span, |index| {
            let (item, _, count) = state.draws[index];
            count != 0
                && self.items.get(item).is_some_and(|item| {
                    !item.shadow && (isolate_all || item.key.blend != BlendMode::Opaque)
                })
        })
    }

    /// Diagnostic variant: keep every established pass boundary except
    /// between consecutive additive triangles whose conservative 2x2 fragment
    /// quad footprints are pairwise disjoint. The canonical record order and
    /// compacted index stream are unchanged.
    fn disjoint_additive_pass_ranges(
        &self,
        span: std::ops::Range<usize>,
    ) -> io::Result<(Vec<ScenePassRange>, DisjointPassStats)> {
        let state = self.clip.borrow();
        let selected = state
            .draws
            .get(span.clone())
            .ok_or_else(|| other("submission span is outside the prepared order"))?;
        let frame = self.pass_viewport.get();
        let mut ranges = Vec::new();
        let mut stats = DisjointPassStats::default();
        let mut ordinary_start = span.start;
        for (relative, &(item_index, start, count)) in selected.iter().enumerate() {
            let submission = span.start + relative;
            let item = self
                .items
                .get(item_index)
                .ok_or_else(|| other("submission names no scene item"))?;
            let isolation = scene_pass_isolation(
                count,
                item.shadow,
                item.key.blend,
                item.sphere_map,
                TrianglePassMode::Add,
            );
            if isolation == PassIsolation::Ordinary {
                continue;
            }
            if ordinary_start < submission {
                ranges.push((ordinary_start..submission).into());
            }
            if isolation == PassIsolation::Submission {
                ranges.push((submission..submission + 1).into());
            } else {
                let (groups, record_stats) = group_disjoint_triangles(start, count, |triangle| {
                    let frame = frame?;

                    if item_index >= self.particle_offset.item_base {
                        return None;
                    }
                    let begin = usize::try_from(triangle).ok()?;
                    let end = begin.checked_add(3)?;
                    triangle_pixel_bounds(
                        state.output.get(begin..end)?,
                        &self.positions,
                        &self.item_clip_rows(&state, item_index)?,
                        frame,
                    )
                })?;
                stats.source_triangles = stats
                    .source_triangles
                    .saturating_add(record_stats.source_triangles);
                stats.uncertain_triangles = stats
                    .uncertain_triangles
                    .saturating_add(record_stats.uncertain_triangles);
                stats.offscreen_triangles = stats
                    .offscreen_triangles
                    .saturating_add(record_stats.offscreen_triangles);
                stats.saved_passes = stats.saved_passes.saturating_add(record_stats.saved_passes);
                stats.max_group = stats.max_group.max(record_stats.max_group);
                for indices in groups {
                    ranges.push(ScenePassRange {
                        submissions: submission..submission + 1,
                        indices: Some(indices),
                    });
                }
            }
            ordinary_start = submission + 1;
        }
        if ordinary_start < span.end {
            ranges.push((ordinary_start..span.end).into());
        }
        if ranges.is_empty() {
            ranges.push(span.into());
        }
        Ok((ranges, stats))
    }

    /// The ordered colour-pass units for one canonical submission span.
    ///
    /// Additive submissions get one pass per triangle, other blended ones one
    /// pass per record, and opaque ones contiguous runs. On affected NVIDIA
    /// DX12 multisample adapters the HAL attachment boundary permits one
    /// public pass while additive records keep one draw per triangle.
    /// `LYCORIS_DX12_PASS_PROBE` selects other partitions for measurement
    /// (`records`, `disjoint`, `sphere-triangles`, `blend-triangles`,
    /// `triangles-all`, `same-pass`, `same-pass-records`). All preserve the
    /// canonical order and insertion coordinates.
    pub(crate) fn ordered_pass_ranges(
        &self,
        span: std::ops::Range<usize>,
    ) -> io::Result<Vec<ScenePassRange>> {
        let started = self.pass_probe.as_ref().map(|_| Instant::now());
        let probe = std::env::var_os("LYCORIS_DX12_PASS_PROBE");
        let policy = dx12_pass_policy(probe.as_deref(), self.nvidia_dx12_msaa_boundary);
        let mut disjoint_stats = DisjointPassStats::default();
        let ranges = if policy.one_public_pass {
            vec![span.clone().into()]
        } else if probe
            .as_ref()
            .is_some_and(|value| matches!(value.to_string_lossy().as_ref(), "records" | "all"))
        {
            self.blend_pass_ranges(span.clone())
                .into_iter()
                .map(ScenePassRange::from)
                .collect()
        } else if probe
            .as_ref()
            .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("disjoint"))
        {
            let (ranges, stats) = self.disjoint_additive_pass_ranges(span.clone())?;
            disjoint_stats = stats;
            ranges
        } else {
            let mode = match probe.as_ref().map(|value| value.to_string_lossy()) {
                Some(value) if value == "triangles-all" => TrianglePassMode::All,
                Some(value) if value == "sphere-triangles" => TrianglePassMode::Sphere,
                Some(value) if value == "blend-triangles" => TrianglePassMode::Blend,
                _ => TrianglePassMode::Add,
            };
            let state = self.clip.borrow();
            isolate_pass_ranges(&state.draws, span.clone(), |_, (item, _, count)| {
                if count == 0 {
                    return Ok(PassIsolation::Ordinary);
                }
                let item = self
                    .items
                    .get(item)
                    .ok_or_else(|| other("submission names no scene item"))?;
                Ok(scene_pass_isolation(
                    count,
                    item.shadow,
                    item.key.blend,
                    item.sphere_map,
                    mode,
                ))
            })?
        };
        if let (Some(started), Some(probe)) = (started, &self.pass_probe) {
            let state = self.clip.borrow();
            let draws = state
                .draws
                .get(span)
                .ok_or_else(|| other("submission span is outside the prepared order"))?;
            let mut probe = probe.borrow_mut();
            probe.spans = probe.spans.saturating_add(1);
            probe.submissions = probe.submissions.saturating_add(draws.len());
            probe.ranges = probe.ranges.saturating_add(ranges.len());
            probe.triangle_passes = probe.triangle_passes.saturating_add(
                ranges
                    .iter()
                    .filter(|range| range.indices.is_some())
                    .count(),
            );
            probe.disjoint_source_triangles = probe
                .disjoint_source_triangles
                .saturating_add(disjoint_stats.source_triangles);
            probe.disjoint_uncertain_triangles = probe
                .disjoint_uncertain_triangles
                .saturating_add(disjoint_stats.uncertain_triangles);
            probe.disjoint_offscreen_triangles = probe
                .disjoint_offscreen_triangles
                .saturating_add(disjoint_stats.offscreen_triangles);
            probe.disjoint_saved_passes = probe
                .disjoint_saved_passes
                .saturating_add(disjoint_stats.saved_passes);
            probe.disjoint_max_group = probe.disjoint_max_group.max(disjoint_stats.max_group);
            probe.range_build += started.elapsed();
            for &(item, _, count) in draws {
                let Some(item) = self.items.get(item) else {
                    continue;
                };
                if count == 0 || item.shadow {
                    continue;
                }
                probe.visible_records = probe.visible_records.saturating_add(1);
                probe.source_triangles =
                    probe.source_triangles.saturating_add((count / 3) as usize);
                match item.key.blend {
                    BlendMode::Opaque => {
                        probe.opaque_records = probe.opaque_records.saturating_add(1);
                    }
                    BlendMode::Alpha | BlendMode::DestinationAdd => {
                        probe.alpha_records = probe.alpha_records.saturating_add(1);
                    }
                    BlendMode::Add => {
                        probe.additive_records = probe.additive_records.saturating_add(1);
                    }
                    BlendMode::Subtract => {
                        probe.subtract_records = probe.subtract_records.saturating_add(1);
                    }
                    BlendMode::Source => {
                        probe.source_records = probe.source_records.saturating_add(1);
                    }
                }
            }
        }
        Ok(ranges)
    }

    /// One prepared order, recorded against one camera bind group. `stage`
    /// picks the Alpha keys' stage pipelines for a staged layer.
    fn encode_draws(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        draws: &[(usize, u32, u32)],
        camera: &wgpu::BindGroup,
        allow_sub_camera: bool,
        coverage: Option<(&ClipState, &SceneColourTarget<'_>)>,
        stage: AlphaStage,
    ) -> io::Result<()> {
        if draws.is_empty() {
            return Ok(());
        }
        pass.set_bind_group(0, camera, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        let pass_probe = std::env::var_os("LYCORIS_DX12_PASS_PROBE");
        let same_pass_additive_draws =
            dx12_pass_policy(pass_probe.as_deref(), self.nvidia_dx12_msaa_boundary)
                .split_additive_draws;
        // The vendored DX12 HAL consumes this otherwise ordinary debug marker
        // as a default-off attachment-boundary discriminator. It is deliberately
        // coupled to same-pass so no production pass partition can emit it.
        let attachment_boundary_probe = same_pass_additive_draws && dx12_hal_attachment_probe();
        let mut current = None;
        let mut material = None;
        let mut camera_is_sub = false;
        let mut previous_was_isolated = false;
        let mut saw_draw = false;
        let mut stats = self.draw_stats.get();
        let mut pending: Option<std::ops::Range<u32>> = None;
        for &(index, start, count) in draws {
            if count == 0 {
                continue;
            }
            let item = self
                .items
                .get(index)
                .ok_or_else(|| other("submission names no scene item"))?;
            if item.shadow {
                continue;
            }
            let use_sub = allow_sub_camera
                && self
                    .list
                    .items
                    .get(index)
                    .ok_or_else(|| other("submission names no paint camera binding"))?
                    .screen_locked;
            let end = start
                .checked_add(count)
                .ok_or_else(|| other("submission index range overflow"))?;
            // Only join complete, adjacent opaque primitives in the same pass.
            // Flush before changing any binding or crossing a feedback draw.
            let mergeable = stage == AlphaStage::Whole
                && pass_probe.is_none()
                && item.key.blend == BlendMode::Opaque
                && !item.key.destination_alpha
                && count.is_multiple_of(3);
            if let Some(range) = pending.take() {
                if mergeable
                    && range.end == start
                    && camera_is_sub == use_sub
                    && current == Some(item.key.variant())
                    && material == Some(item.material)
                {
                    pending = Some(range.start..end);
                    stats.logical_draws += 1;
                    continue;
                }
                pass.draw_indexed(range, 0, 0..1);
                stats.draw_calls += 1;
            }
            if camera_is_sub != use_sub {
                if use_sub && self.sub_camera.is_none() {
                    return Err(other("specified-camera draw has no SubCamera"));
                }
                pass.set_bind_group(
                    0,
                    if use_sub {
                        &self.sub_camera_bind
                    } else {
                        camera
                    },
                    &[],
                );
                camera_is_sub = use_sub;
            }
            let variant = item.key.variant();
            if current != Some(variant) {
                let fetched = self
                    .fetch_pipelines
                    .as_ref()
                    // A DATE record keeps the snapshot pipeline: its layers
                    // were captured for it like the non-fetch Alpha path.
                    .filter(|_| variant.exact_alpha() && !variant.destination_alpha);
                let staged = match stage {
                    AlphaStage::Whole => None,
                    AlphaStage::Pixel => self.alpha_stage_pipelines.get(&variant).map(|p| &p[0]),
                    AlphaStage::Edges => self.alpha_stage_pipelines.get(&variant).map(|p| &p[1]),
                };
                pass.set_pipeline(match staged {
                    Some(pipeline) => pipeline,
                    None => fetched
                        .unwrap_or(&self.pipelines)
                        .get(&variant)
                        .ok_or_else(|| other("no pipeline for a submitted state"))?,
                });
                current = Some(variant);
                stats.pipeline_sets += 1;
            }
            if material != Some(item.material) {
                pass.set_bind_group(
                    1,
                    self.materials
                        .bind(item.material)
                        .ok_or_else(|| other("submission names no material bind"))?,
                    &[],
                );
                material = Some(item.material);
                stats.material_sets += 1;
            }
            let isolated = item.key.blend != BlendMode::Opaque;
            // Reproduce the known public-pass boundary set once at every
            // transition involving an isolated record. Adjacent isolated
            // records share the one boundary between them; the containing
            // public pass itself supplies the leading/trailing boundaries.
            if attachment_boundary_probe && saw_draw && (isolated || previous_was_isolated) {
                pass.insert_debug_marker("lycoris.dx12.attachment-boundary");
            }
            if mergeable {
                pending = Some(start..end);
            } else if same_pass_additive_draws && item.key.blend == BlendMode::Add {
                if count % 3 != 0 {
                    return Err(other(
                        "same-pass additive diagnostic received a partial triangle",
                    ));
                }
                // Keep the driver's established one-triangle draw shape even
                // for disjoint visible primitives: larger draws can change
                // MSAA interpolation rounding. Empty conservative footprints
                // have no samples or depth writes, so only those are omitted.
                // Explicit probes and unknown coverage keep every draw.
                for triangle in (start..end).step_by(3) {
                    if pass_probe.is_none()
                        && coverage.is_some_and(|(state, target)| {
                            self.feedback_triangle_bounds(state, target, index, triangle)
                                .is_some_and(PixelBounds::is_empty)
                        })
                    {
                        continue;
                    }
                    if attachment_boundary_probe && triangle != start {
                        pass.insert_debug_marker("lycoris.dx12.attachment-boundary");
                    }
                    let triangle_end = triangle + 3;
                    pass.draw_indexed(triangle..triangle_end, 0, 0..1);
                    stats.draw_calls += 1;
                }
            } else {
                pass.draw_indexed(start..end, 0, 0..1);
                stats.draw_calls += 1;
            }
            previous_was_isolated = isolated;
            saw_draw = true;
            stats.logical_draws += 1;
        }
        if let Some(range) = pending {
            pass.draw_indexed(range, 0, 0..1);
            stats.draw_calls += 1;
        }
        self.draw_stats.set(stats);
        Ok(())
    }

    /// Whole triangles the near-plane policy rejected on the last render.
    pub fn rejected_triangles(&self) -> usize {
        self.clip.borrow().rejected
    }

    /// Per-submission near-plane outcome of the last render, in paint order:
    /// `(model_index, node_index, record_index, triangles, kept triangles)`.
    ///
    /// Read-only accessor for `map_view`'s per-node draw dump. The pass already
    /// keeps both halves: `ClipState::draws` names the paint item and
    /// `ClipState::diagnostics` carries `near_clip`'s `kept_indices` for the
    /// same record in the same order — and nothing here recomputes or changes
    /// them.
    pub fn draw_outcomes(&self) -> Vec<DrawOutcome> {
        let state = self.clip.borrow();
        state
            .draws
            .iter()
            .zip(state.diagnostics.iter())
            .filter_map(|(&(item, _, _), diagnostic)| {
                let item = self.list.items.get(item)?;
                Some((
                    item.model_index,
                    item.node_index,
                    item.record_index,
                    item.triangles,
                    diagnostic.kept_indices / 3,
                ))
            })
            .collect()
    }

    /// Where the last prepared order inserts the shadow resolve, and how many
    /// submissions fall on each side of it. `None` is "no receiver".
    pub fn resolve_point(&self) -> (Option<usize>, usize) {
        let state = self.clip.borrow();
        (state.resolve_at, state.draws.len())
    }

    /// The persistence filter is queued after buckets 0..3 and before 4..12.
    /// Return the boundary in the same prepared submission coordinates used
    /// by `encode_colour_range`, retaining even fully clipped records.
    pub(crate) fn persistence_boundary(&self) -> io::Result<usize> {
        let state = self.clip.borrow();
        for (position, (index, _, _)) in state.draws.iter().enumerate() {
            let item = self
                .list
                .items
                .get(*index)
                .ok_or_else(|| other("persistence boundary names no painted object"))?;
            if item.bucket >= 4 {
                return Ok(position);
            }
        }
        Ok(state.draws.len())
    }

    /// The paint order is lists 0..6, then the unmasked light glare and its
    /// preparation, then the depth-sorted list 7. Return the first draw of
    /// list 7 or later.
    pub(crate) fn light_prepare_boundary(&self) -> io::Result<usize> {
        let state = self.clip.borrow();
        for (position, (index, _, _)) in state.draws.iter().enumerate() {
            let item = self
                .list
                .items
                .get(*index)
                .ok_or_else(|| other("light prepare boundary names no painted object"))?;
            if item.bucket >= 7 {
                return Ok(position);
            }
        }
        Ok(state.draws.len())
    }

    pub(crate) fn lens_flares(&self) -> &[materials::LensFlareSource] {
        &self.lens_flares
    }

    /// A lens flare is transparency class 9, so it paints in list 9 (class n
    /// goes in list n), unsorted, in creation order. The flares were created with their tree
    /// and are placed after every other class-9 object, before class 10.
    pub(crate) fn lens_flare_boundary(&self) -> io::Result<usize> {
        let state = self.clip.borrow();
        for (position, (index, _, _)) in state.draws.iter().enumerate() {
            let item = self
                .list
                .items
                .get(*index)
                .ok_or_else(|| other("lens flare boundary names no painted object"))?;
            if item.bucket >= 10 {
                return Ok(position);
            }
        }
        Ok(state.draws.len())
    }

    /// The depth-of-field filter paints after the bucket-8 list and the
    /// lock-free filter, before the bucket-9 list. Return the first draw of
    /// bucket 9 or later.
    pub(crate) fn depth_of_field_boundary(&self) -> io::Result<usize> {
        let state = self.clip.borrow();
        for (position, (index, _, _)) in state.draws.iter().enumerate() {
            let item = self
                .list
                .items
                .get(*index)
                .ok_or_else(|| other("depth of field boundary names no painted object"))?;
            if item.bucket >= 9 {
                return Ok(position);
            }
        }
        Ok(state.draws.len())
    }

    /// The light flare paints after the transparent list, before the filter
    /// texture and the bucket-8 list.
    pub(crate) fn light_flare_boundary(&self) -> io::Result<usize> {
        let state = self.clip.borrow();
        for (position, (index, _, _)) in state.draws.iter().enumerate() {
            let item = self
                .list
                .items
                .get(*index)
                .ok_or_else(|| other("light flare boundary names no painted object"))?;
            if item.bucket >= 8 {
                return Ok(position);
            }
        }
        Ok(state.draws.len())
    }

    /// The camera setup programs TEX1_1=0x61. Fold the effective material
    /// packets in actual paint order up to the persistence filter;
    /// clipping geometry does not remove a preceding GS register packet.
    pub(crate) fn persistence_tex1(&self) -> io::Result<u64> {
        let boundary = self.persistence_boundary()?;
        let state = self.clip.borrow();
        let mut tex1 = 0x61;
        for (index, _, _) in state.draws.iter().take(boundary) {
            let item = self
                .items
                .get(*index)
                .ok_or_else(|| other("persistence state names no prepared object"))?;
            if let Some(value) = item.tex1_1.as_ref().map_err(other)? {
                tex1 = *value;
            }
        }
        Ok(tex1)
    }

    /// Submissions per paint bucket, in ascending bucket order. The resolve
    /// point can only be inside bucket 0, so a scene whose receivers are all
    /// transparent has nothing painted before it.
    pub fn bucket_counts(&self) -> BTreeMap<u8, usize> {
        let mut counts = BTreeMap::new();
        for item in &self.list.items {
            *counts.entry(item.bucket).or_insert(0) += 1;
        }
        counts
    }

    pub(crate) fn wave_filters(&self) -> Vec<crate::wave_filter_pass::Filter<'_>> {
        self.keys
            .iter()
            .zip(&self.builds)
            .flat_map(|(key, build)| {
                build
                    .wave_filters
                    .iter()
                    .map(move |prepared| crate::wave_filter_pass::Filter {
                        model: key.model_index,
                        instance: &prepared.instance,
                        mesh: &prepared.mesh,
                    })
            })
            .collect()
    }

    pub(crate) fn frame_filters(&self) -> Vec<crate::wave_filter_pass::FrameFilter<'_>> {
        let mut filters: Vec<_> = self
            .wave_filters()
            .into_iter()
            .map(|filter| crate::wave_filter_pass::FrameFilter {
                model: filter.model,
                node: filter.instance.node,
                world: &filter.instance.world,
                blend_index: filter.instance.filter.blend_index,
                depth_always: filter.instance.filter.depth_always,
                texture_scale: filter.instance.filter.texture_scale,
                mesh: filter.mesh,
            })
            .collect();
        filters.extend(self.keys.iter().zip(&self.builds).flat_map(|(key, build)| {
            build
                .block_filters
                .iter()
                .map(move |prepared| crate::wave_filter_pass::FrameFilter {
                    model: key.model_index,
                    node: prepared.instance.node,
                    world: &prepared.instance.world,
                    blend_index: prepared.instance.filter.blend_index,
                    depth_always: prepared.instance.filter.depth_always,
                    texture_scale: prepared.instance.filter.texture_scale,
                    mesh: &prepared.mesh,
                })
        }));
        filters
    }
    pub(crate) fn filter_order(
        &self,
        filters: &[crate::wave_filter_pass::FrameFilter<'_>],
    ) -> io::Result<crate::wave_filter_pass::Order> {
        self.filter_order_impl(filters, &[])
    }
    /// `mosaics` are the Myopia and character mosaic registration keys in
    /// `MyopiaPass` draw order.
    pub(crate) fn myopia_filter_order(
        &self,
        filters: &[crate::wave_filter_pass::FrameFilter<'_>],
        mosaics: &[u64],
    ) -> io::Result<crate::wave_filter_pass::Order> {
        self.filter_order_impl(filters, mosaics)
    }
    pub(crate) fn set_registration_order(&self, orders: impl IntoIterator<Item = (u32, u64)>) {
        let mut retained = self.registration_order.borrow_mut();
        retained.clear();
        retained.extend(orders.into_iter().filter(|(_, serial)| *serial != 0));
        // Tail mesh indices encode their shared object-manager registration key,
        // so unsorted strips interleave with model births in the game's order.
        retained.extend(tails::registration_order(&self.particles.paint));
    }
    fn filter_order_impl(
        &self,
        filters: &[crate::wave_filter_pass::FrameFilter<'_>],
        mosaics: &[u64],
    ) -> io::Result<crate::wave_filter_pass::Order> {
        let state = self.clip.borrow();
        let registrations = self.registration_order.borrow();
        let registration = |model: u32| {
            registrations
                .get(&model)
                .copied()
                .unwrap_or(u64::from(model))
        };
        let objects: Vec<_> = state
            .draws
            .iter()
            .map(|(index, _, _)| {
                self.list
                    .items
                    .get(*index)
                    .map(|item| (item.bucket, registration(item.model_index), item.node_index))
                    .ok_or_else(|| other("filter insertion names no painted object"))
            })
            .collect::<io::Result<_>>()?;
        let filters = filters
            .iter()
            .map(|filter| {
                Ok((
                    registration(filter.model),
                    u32::try_from(filter.node).map_err(other)?,
                ))
            })
            .collect::<io::Result<Vec<_>>>()?;
        Ok(crate::wave_filter_pass::registered_order(
            &objects, &filters, mosaics,
        ))
    }

    pub(crate) fn filter_capture_mode(&self) -> io::Result<u8> {
        crate::wave_filter_pass::capture_mode(self.keys.iter().map(|key| key.filter_capture_mode))
    }

    /// The eye the within-bucket depth key is scored from.
    ///
    /// A game camera has a real one — [`camera_eye`], its world translation.
    /// The inspection camera is orthographic and therefore has no eye point.
    /// `DepthPolicy::NearPointDistance` scores `|centre - eye| - radius`, which
    /// under an orthographic view is monotone in the view depth for any eye far
    /// enough back along the view direction, so the eye is placed there: view
    /// row 2 is the unit forward direction divided by the fitted extent, and
    /// the eye sits a thousand extents behind the fitted centre.
    fn eye(&self, view_rows: &[[f32; 4]; 4], camera: Option<&GameCamera>) -> io::Result<[f32; 3]> {
        if let Some(camera) = camera {
            return Ok(camera_eye(camera));
        }
        inspection_eye(self.center, view_rows)
    }

    /// Paint order, near-plane rejection, compaction and the index upload.
    fn prepare_indices(
        &self,
        queue: &wgpu::Queue,
        view_rows: &[[f32; 4]; 4],
        camera: Option<&GameCamera>,
        cost: Option<&mut ScenePreparationCost>,
    ) -> io::Result<()> {
        let written = self.prepare_indices_into(queue, view_rows, camera, cost, None, 0, None)?;
        self.scene_indices.set(written);
        Ok(())
    }

    /// Set a sorted map visibility mask without touching kept geometry.
    pub(crate) fn set_package_visibility(&mut self, model: u32, hidden: &[(usize, u32)]) {
        self.visibility.model = model;
        self.visibility.hidden.clear();
        self.visibility.hidden.extend_from_slice(hidden);
        debug_assert!(hidden.windows(2).all(|pair| pair[0] < pair[1]));
    }

    /// One camera's ordered, near-clipped, compacted submission.
    ///
    /// `bustup_slot` selects one portrait's submissions, or the ordinary scene
    /// when absent. Each camera writes a disjoint range in the index buffer.
    #[allow(clippy::too_many_arguments)]
    fn prepare_indices_into(
        &self,
        queue: &wgpu::Queue,
        view_rows: &[[f32; 4]; 4],
        camera: Option<&GameCamera>,
        mut cost: Option<&mut ScenePreparationCost>,
        bustup_slot: Option<u8>,
        index_base: usize,
        multipass: Option<u8>,
    ) -> io::Result<usize> {
        let mut phase = cost.as_ref().map(|_| Instant::now());
        // The ordinary camera pointer survives model cloning independently
        // of the constructor-cleared bucket bit. A sorted inherited object
        // must therefore score depth from the sub camera, like its draw/culling.
        // Explicit portrait and multipass contexts override that pointer.
        use lycoris_render::paint::SortCamera;
        let specified = if bustup_slot.is_none() && multipass.is_none() {
            self.sub_camera
                .as_ref()
                .map(|camera| SortCamera::ViewZ(camera.view()[2]))
        } else {
            None
        };
        let sort_camera = match camera {
            Some(camera) => SortCamera::ViewZ(camera.view()[2]),
            None => SortCamera::Eye(self.eye(view_rows, None)?),
        };
        let order = self.list.paint_order_admitted(
            sort_camera,
            specified,
            self.options.depth,
            &self.registration_order.borrow(),
            |index, paint| {
                let Some(item) = self.items.get(index) else {
                    return false;
                };
                if !self.visibility.includes(paint.model_index, item.node) {
                    return false;
                }
                match multipass {
                    Some(pass) => {
                        item.bustup.is_none()
                            && (paint.render_pass == pass
                                || pass.checked_sub(1).is_some_and(|bit| {
                                    1u32.checked_shl(u32::from(bit))
                                        .is_some_and(|mask| paint.clone_passes & mask != 0)
                                }))
                    }
                    None if bustup_slot.is_some() => item.bustup == bustup_slot,
                    None => item.bustup.is_none() && paint.render_pass == 0,
                }
            },
        )?;
        if let Some(cost) = cost.as_deref_mut() {
            cost.order = preparation_mark(&mut phase);
            cost.items = order.len();
        }
        // near_clip::view_depth negates row 2 to recover the engine's forward
        // depth from a GL-style view; both projections' row 2 already grows
        // into the screen, so it is negated first and the two cancel. This is
        // `GameCamera::clip_rows` at the identity model matrix, which is what
        // the positions are already in.
        let mut rows = [[0.0f32; 4]; 3];
        for (index, row) in rows.iter_mut().enumerate() {
            let source = view_rows
                .get(index)
                .ok_or_else(|| other("view matrix is short"))?;
            for (value, source) in row.iter_mut().zip(source) {
                *value = if index == 2 { -*source } else { *source };
            }
        }
        let policy = clip_policy(camera);
        let sub_camera = if bustup_slot.is_none()
            && multipass.is_none()
            && order
                .iter()
                .any(|&index| self.list.items.get(index).is_some_and(|p| p.screen_locked))
        {
            Some(
                self.sub_camera
                    .as_ref()
                    .ok_or_else(|| other("specified-camera object has no SubCamera"))?,
            )
        } else {
            None
        };

        let mut state = if let Some(slot) = bustup_slot {
            self.bustup_clip[usize::from(slot)].borrow_mut()
        } else {
            self.clip.borrow_mut()
        };
        let state = &mut *state;
        state.index_base = index_base;
        state.clip_rows = None;
        // Fit to window: drawn into the composed frame ([`Self::set_canvas`]).
        state.sub_camera_clip_rows = sub_camera
            .map(|camera| camera.with_canvas(self.canvas.get()).wgpu_clip())
            .transpose()?;
        state.sub_camera_records.clear();
        state.sub_camera_indices.clear();
        state.sub_camera_diagnostics.clear();
        state.ordered.clear();
        state.records.clear();
        state.bases.clear();
        state.counts.clear();
        state.starts.clear();
        state.draws.clear();
        state.records.try_reserve(order.len()).map_err(other)?;
        state.bases.try_reserve(order.len()).map_err(other)?;
        for &index in &order {
            let item = self
                .items
                .get(index)
                .ok_or_else(|| other("paint order names no scene item"))?;
            let base = state.ordered.len();
            state
                .ordered
                .try_reserve(item.triangles.len() * 3)
                .map_err(other)?;
            for triangle in &item.triangles {
                state.ordered.extend_from_slice(triangle);
            }
            let paint = self.list.items.get(index);
            let scissoring = paint.is_some_and(|p| p.scissoring);
            let selected_camera = sub_camera.filter(|_| paint.is_some_and(|p| p.screen_locked));
            if let Some(selected) = selected_camera {
                state.sub_camera_indices.try_reserve(1).map_err(other)?;
                state.sub_camera_indices.push(state.records.len());
                state.sub_camera_records.try_reserve(1).map_err(other)?;
                state.sub_camera_records.push(ClipRecord {
                    vertex_base: item.vertex_base,
                    vertex_count: item.vertex_count,
                    index_base: base,
                    index_count: state.ordered.len() - base,
                    skip: false,
                    scissoring,
                    rows: selected.clip_rows(&[
                        [1.0, 0.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0, 0.0],
                        [0.0, 0.0, 0.0, 1.0],
                    ]),
                });
            }
            state.records.push(ClipRecord {
                vertex_base: item.vertex_base,
                vertex_count: item.vertex_count,
                index_base: base,
                index_count: state.ordered.len() - base,
                skip: selected_camera.is_some(),
                scissoring,
                rows,
            });
            state.bases.push(base);
        }
        state.output.clear();
        state
            .output
            .try_reserve(state.ordered.len())
            .map_err(other)?;
        state.output.resize(state.ordered.len(), 0);
        state.diagnostics.clear();
        state
            .diagnostics
            .try_reserve(state.records.len())
            .map_err(other)?;
        state
            .diagnostics
            .resize(state.records.len(), RecordDiagnostic::default());
        if let Some(cost) = cost.as_deref_mut() {
            cost.assemble = preparation_mark(&mut phase);
            cost.input_indices = state.ordered.len();
        }
        near_clip::clip_records(
            &policy,
            &self.positions,
            &state.ordered,
            &state.records,
            &mut state.scratch,
            &mut state.output,
            &mut state.diagnostics,
        )?;
        if let Some(selected) = sub_camera {
            state
                .sub_camera_diagnostics
                .try_reserve(state.sub_camera_records.len())
                .map_err(other)?;
            state
                .sub_camera_diagnostics
                .resize(state.sub_camera_records.len(), RecordDiagnostic::default());
            near_clip::clip_records(
                &selected.clip_policy(),
                &self.positions,
                &state.ordered,
                &state.sub_camera_records,
                &mut state.scratch,
                &mut state.output,
                &mut state.sub_camera_diagnostics,
            )?;
            for (&index, diagnostic) in state
                .sub_camera_indices
                .iter()
                .zip(&state.sub_camera_diagnostics)
            {
                *state.diagnostics.get_mut(index).ok_or_else(|| {
                    other("SubCamera clipping diagnostic leaves the submission order")
                })? = *diagnostic;
            }
        }
        if let Some(cost) = cost.as_deref_mut() {
            cost.clip = preparation_mark(&mut phase);
        }
        state.rejected = state
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.rejected_triangles)
            .sum();
        state
            .counts
            .try_reserve(state.records.len())
            .map_err(other)?;
        state
            .counts
            .extend(state.diagnostics.iter().map(|d| d.kept_indices));
        state
            .starts
            .try_reserve(state.records.len())
            .map_err(other)?;
        state.starts.resize(state.records.len(), 0);
        let capacity = state.ordered.len();
        near_clip::compact_indices(
            &state.bases,
            &state.counts,
            capacity,
            &mut state.output,
            &mut state.starts,
        )?;
        let total: usize = state.counts.iter().sum();
        state.resolve_at = if bustup_slot.is_some() || multipass.is_some() {
            // The bust-up context has no shadow receiver and no resolve point.
            None
        } else {
            self.list.shadow_resolve_index(&order, &self.receivers)
        };
        state.draws.try_reserve(order.len()).map_err(other)?;
        for ((&item, &start), &count) in order.iter().zip(&state.starts).zip(&state.counts) {
            state.draws.push((
                item,
                u32::try_from(start.checked_add(index_base).ok_or_else(|| {
                    other("bust-up submission start is outside the index buffer")
                })?)
                .map_err(other)?,
                u32::try_from(count).map_err(other)?,
            ));
        }
        if let Some(cost) = cost.as_deref_mut() {
            cost.compact = preparation_mark(&mut phase);
            cost.output_indices = total;
        }
        if total != 0 {
            let survivors = state
                .output
                .get(..total)
                .ok_or_else(|| other("compacted index range is short"))?;
            let byte_base = u64::try_from(index_base).map_err(other)? * 4;
            let size = std::mem::size_of_val(survivors) as u64;
            let end = byte_base
                .checked_add(size)
                .ok_or_else(|| other("index upload range overflow"))?;
            if end > (self.index_capacity as u64) * 4 {
                return Err(other("prepared orders exceed uploaded index buffer"));
            }
            if let Some(size) = wgpu::BufferSize::new(size)
                && let Some(mut staging) = queue.write_buffer_with(&self.indices, byte_base, size)
            {
                let (words, _) = staging.slice(..).into_chunks::<4>();
                words.write_iter(survivors.iter().map(|i| i.to_le_bytes()));
            }
        }
        if let Some(cost) = cost {
            cost.upload = preparation_mark(&mut phase);
            cost.index_writes = usize::from(total != 0);
        }
        Ok(total)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ScenePreparationCost {
    pub bundles: f64,
    pub uniform: f64,
    pub order: f64,
    pub assemble: f64,
    pub clip: f64,
    pub compact: f64,
    pub upload: f64,
    pub items: usize,
    pub input_indices: usize,
    pub output_indices: usize,
    pub index_writes: usize,
}

fn preparation_mark(phase: &mut Option<Instant>) -> f64 {
    let Some(previous) = phase.as_mut() else {
        return 0.0;
    };
    let now = Instant::now();
    let elapsed = now.duration_since(*previous).as_secs_f64() * 1000.0;
    *previous = now;
    elapsed
}

// ---------------------------------------------------------------------------
// Per-package content: what a tick can rewrite without rebuilding a scene
// ---------------------------------------------------------------------------

/// Vertices one scene may hold, shared across its packages.
const VERTEX_BUDGET: usize = 4 * 1024 * 1024;
/// Diagnostics a content rewrite may add to the scene's list. A rewrite runs
/// per tick, so its diagnostics are deduplicated and capped rather than
/// appended for the length of a run.
const MAX_REWRITE_DIAGNOSTICS: usize = 256;

/// A world-space axis-aligned box.
type Bounds = ([f32; 3], [f32; 3]);

/// What one content rewrite did, per picture.
///
/// `unchanged + rewritten == placements`. `vertex_bytes` is what actually
/// reached the GPU: the sum over the rewritten placements, or — on a re-layout
/// — the whole scene.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContentRewrite {
    /// Packages the uploaded scene holds.
    pub placements: usize,
    /// Placements whose [`ContentKey`] was unchanged, which wrote nothing.
    pub unchanged: usize,
    /// Placements re-prepared and written back.
    pub rewritten: usize,
    /// Of those, the ones whose paint list had to be rebuilt as well because
    /// the pose's visibility or colour-rate lanes moved.
    pub replanned: usize,
    /// Of the rewritten placements, the ones written by [`shade_only_content`]:
    /// only the colour half of their content identity moved, so the kernel was
    /// re-run and the four colour bytes of each vertex were patched in place
    /// while the positions, UVs, flag words, paint list, bounds and shadow
    /// corners stayed as uploaded.
    pub shaded_only: usize,
    /// Placements the colour-lane rewrite was offered and **refused**, which
    /// were then written whole. A refusal is a kept build that cannot
    /// answer for its own offsets; it is counted and said, never absorbed.
    pub shade_refused: usize,
    /// Of [`Self::vertex_bytes`], the bytes those colour-lane rewrites actually
    /// changed: four per vertex. The rest of each such placement's vertex range
    /// is rewritten with the bytes it already held, which is what the
    /// interleaved layout costs and what a separate colour stream would save.
    pub colour_bytes: usize,
    /// GPU buffers reallocated because the new content no longer fitted.
    pub grown: usize,
    /// Whether the whole scene had to be concatenated again because a
    /// placement's byte length moved.
    pub relaid_out: bool,
    /// Vertex bytes written to the GPU.
    pub vertex_bytes: usize,
    /// Paint items the rewritten placements produced.
    pub items: usize,
    /// Diagnostics the rewrite produced.
    pub diagnostics: usize,
    /// Attachments whose pose-independent VIF unpack was served from the
    /// kept one, over this rewrite.
    pub unpack_hits: u64,
    /// Attachments this rewrite had to unpack: a package the kept set does
    /// not hold, or one it had to release.
    pub unpack_misses: u64,
    /// Heap the kept unpacks hold over every package of the uploaded scene,
    /// as `lycoris_formats::model::Unpacked::retained_bytes` accounts for it.
    pub unpack_bytes: usize,
    /// Particle engines this content ordered a draw for.
    pub particle_engines: usize,
    /// Live elements those draws submitted.
    pub particle_quads: usize,
    /// Whether the particle content was written again for this picture. It is a
    /// pure function of the published sprite page and the camera basis, so a
    /// repeated picture writes none.
    pub particles_rewritten: bool,
    /// Of the placements, the ones continued from the previous picture's
    /// content instead of this content's own build or a build from nothing.
    pub seeded: usize,
}

impl ContentRewrite {
    /// One report line: what this rewrite skipped, wrote and grew.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{} placement(s), {} unchanged, {} rewritten ({} re-planned, {} colour-lane only, {} \
             colour-lane refused), {} buffer(s) grown, {} vertex byte(s) ({} colour byte(s)), {} \
             item(s), unpack {} hit / {} miss, {} retained byte(s), particles {} engine(s) / {} \
             quad(s){}{}",
            self.placements,
            self.unchanged,
            self.rewritten,
            self.replanned,
            self.shaded_only,
            self.shade_refused,
            self.grown,
            self.vertex_bytes,
            self.colour_bytes,
            self.items,
            self.unpack_hits,
            self.unpack_misses,
            self.unpack_bytes,
            self.particle_engines,
            self.particle_quads,
            if self.particles_rewritten {
                " rewritten"
            } else {
                " unchanged"
            },
            if self.relaid_out {
                ", scene re-laid out"
            } else {
                ""
            },
        )
    }
}

/// What one package's uploaded content was produced from.
///
/// Two pictures whose key agrees for a package produce byte-identical vertex
/// data for it, so [`ScenePass::rewrite_content`] writes nothing for that
/// package. The pose half is the **address** of the immutable published pose
/// page ([`LivePlacement::page`]): the session republishes the same `Arc` for
/// as long as an actor's rows are unchanged
/// (`lycoris_engine::session::PosePage`), which makes the comparison one word
/// instead of a walk over every track. The caller must pin every uploaded page
/// for as long as it is uploaded, or a freed page's address could be reused by
/// a different one; the presenter does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ContentKey {
    model_camera_binding: Option<lycoris_engine::session::ModelCameraBinding>,
    filter_capture_mode: Option<u8>,
    renderer_constructor_flags_59d: Option<u8>,
    /// `ScenePackage::bytes` as `(address, length)`.
    bytes: (usize, usize),

    hidden: (u64, usize),
    /// The published pose page's address, or 0 for a package with no live pose.
    page: u64,
    /// Whether a [`LivePlacement`] was supplied at all.
    live: bool,
    /// The composed runtime root — `base` then `world` — as bit patterns, so a
    /// lane that moved to a signed zero is a different placement.
    root: [u32; 32],
    /// `ScenePackage::position`, as bit patterns.
    position: [u32; 3],
    model_index: u32,
    receiver: bool,
    focus: bool,

    colour: (u64, u64),
    polygon_alpha_cap_enabled: bool,
    persistence_flags: u64,

    morph: palette_morph::LiveParameters,
    morph_record_digest: u64,
    texture_record_digest: u64,
    static_texture_comparison: bool,

    rate: [u32; 4],
    /// Named object colour/alpha rows; a change rewrites vertex colours.
    node_rate_digest: u64,
    /// [`LivePlacement::shadow_colour_rate`] as bit patterns. This changes
    /// shadow resolve colour without moving its volume geometry.
    shadow_rate: [u32; 4],
    /// [`ScenePackage::bustup`]'s slot, so a package that becomes a portrait —
    /// or stops being one — replans and re-mints its items with the right
    /// [`SceneItem::bustup`] flag.
    bustup: Option<u8>,
    /// The finite fog threshold and the camera that classifies each authored
    /// object sphere. Zero when fog is disabled.
    fog: u64,
}

impl ContentKey {
    /// Whether two keys name the same **slot**: the same package bytes, the
    /// same hides, the same paint ordinal and the same role in the scene.
    ///
    /// Everything else — where the placement stands, how it is posed — is what
    /// a rewrite exists to change. This is what a rewrite may *not* change,
    /// because the material identity, the paint order and the buffer offsets
    /// were all minted against it.
    fn same_slot(&self, other: &Self) -> bool {
        self.model_camera_binding == other.model_camera_binding
            && self.bytes == other.bytes
            && self.hidden == other.hidden
            && self.model_index == other.model_index
            && self.receiver == other.receiver
            && self.focus == other.focus
            && self.live == other.live
    }

    /// Whether two keys agree on **everything a vertex's geometry is a function
    /// of** — the package bytes, the hides, the placement, the paint role and
    /// the geometry half of the pose — and differ, if at all, only in
    /// [`Self::colour`].
    ///
    /// Two keys that agree here produce byte-identical positions, UVs, flag
    /// words, triangles, bounds and shadow corners, and can differ only in the
    /// four colour bytes of each vertex. That is what licenses a shade-only
    /// rewrite, and it is stated as one predicate so the licence and the
    /// rewrite cannot drift apart.
    fn same_geometry(&self, other: &Self) -> bool {
        self.same_slot(other)
            && self.filter_capture_mode == other.filter_capture_mode
            && self.renderer_constructor_flags_59d == other.renderer_constructor_flags_59d
            && self.page == other.page
            && self.root == other.root
            && self.position == other.position
            && self.morph == other.morph
            && self.morph_record_digest == other.morph_record_digest
            && self.texture_record_digest == other.texture_record_digest
            && self.static_texture_comparison == other.static_texture_comparison
            && self.persistence_flags == other.persistence_flags
            && self.bustup == other.bustup
            && self.fog == other.fog
    }
}

/// The identity one package's content is a pure function of, split into the
/// geometry half and the colour half. See [`ContentKey::same_geometry`].
fn palette_record_digest(rows: &[lycoris_engine::session::NodePaletteMorphPresentation]) -> u64 {
    if rows.is_empty() {
        return 0;
    }
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for row in rows {
        for word in [
            row.mesh.tree_offset as u32,
            row.mesh.node as u32,
            row.segment_offset as u32,
            row.record_offset as u32,
            row.slot as u32,
            row.id,
            row.variant as u32,
            row.value.to_bits(),
        ] {
            hash = hash.wrapping_mul(0x100_0000_01b3) ^ u64::from(word);
        }
    }
    hash
}

fn material_texture_row(
    value: lycoris_engine::animation_texture_modifier::TextureModifierValue,
) -> bool {
    use lycoris_engine::animation_texture_modifier::TextureModifierValue;
    matches!(
        value,
        TextureModifierValue::Scroll { .. } | TextureModifierValue::Order { .. }
    )
}

fn active_material_slots(
    rows: &[lycoris_engine::session::NodeTextureModifierPresentation],
) -> std::collections::BTreeSet<(usize, usize, usize, i32)> {
    rows.iter()
        .filter(|row| material_texture_row(row.value) && row.value != row.initial)
        .map(|row| {
            (
                row.mesh.tree_offset,
                row.mesh.node,
                row.segment_offset,
                row.slot,
            )
        })
        .collect()
}

fn texture_record_digest(rows: &[lycoris_engine::session::NodeTextureModifierPresentation]) -> u64 {
    use lycoris_engine::animation_texture_modifier::TextureModifierValue;
    let active = active_material_slots(rows);
    if active.is_empty() {
        return 0;
    }
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for row in rows {
        let key = (
            row.mesh.tree_offset,
            row.mesh.node,
            row.segment_offset,
            row.slot,
        );
        if !active.contains(&key) {
            continue;
        }
        let (kind, lanes) = match row.value {
            TextureModifierValue::Scroll { counters } => {
                (0u32, [counters[0] as u32, counters[1] as u32])
            }
            TextureModifierValue::Order { frame } => (1u32, [frame as u32, 0]),
            _ => continue,
        };
        for word in [
            row.mesh.tree_offset as u32,
            row.mesh.node as u32,
            row.segment_offset as u32,
            row.record_offset as u32,
            row.slot as u32,
            row.id,
            kind,
            lanes[0],
            lanes[1],
        ] {
            hash = hash.wrapping_mul(0x100_0000_01b3) ^ u64::from(word);
        }
    }
    hash
}

fn mesh_texture_records(
    rows: &[lycoris_engine::session::NodeTextureModifierPresentation],
    mesh: Option<lycoris_engine::animation_colour::ColourObjectId>,
    segment_offset: usize,
) -> Vec<lycoris_render::map_material::LiveTextureRecord> {
    use lycoris_engine::animation_texture_modifier::TextureModifierValue;
    let Some(mesh) = mesh else {
        return Vec::new();
    };
    let active = active_material_slots(rows);
    rows.iter()
        .filter(|row| {
            row.mesh == mesh
                && row.segment_offset == segment_offset
                && active.contains(&(mesh.tree_offset, mesh.node, segment_offset, row.slot))
        })
        .filter_map(|row| {
            let value = match row.value {
                TextureModifierValue::Scroll { counters } => {
                    lycoris_render::map_material::LiveTextureValue::Scroll(counters)
                }
                TextureModifierValue::Order { frame } => {
                    lycoris_render::map_material::LiveTextureValue::Order(frame)
                }
                _ => return None,
            };
            Some(lycoris_render::map_material::LiveTextureRecord {
                offset: row.record_offset,
                value,
            })
        })
        .collect()
}

#[cfg(test)]
fn content_key(
    package: &ScenePackage<'_>,
    live: Option<&LivePlacement<'_>>,
    lights: u64,
    fog: u64,
) -> ContentKey {
    content_key_with_alpha(package, live, lights, fog, false)
}

fn content_key_with_alpha(
    package: &ScenePackage<'_>,
    live: Option<&LivePlacement<'_>>,
    lights: u64,
    fog: u64,
    polygon_alpha_cap_enabled: bool,
) -> ContentKey {
    let mut root = [0u32; 32];
    if let Some(placement) = live {
        for (slot, value) in root.iter_mut().zip(
            placement
                .root
                .base
                .iter()
                .flatten()
                .chain(placement.root.world.iter().flatten()),
        ) {
            *slot = value.to_bits();
        }
    }
    let hidden_digest = package
        .hidden_nodes
        .iter()
        .fold(0xcbf2_9ce4_8422_2325u64, |hash, row| {
            hash.wrapping_mul(0x100_0000_01b3) ^ row.0 as u64 ^ (u64::from(row.1) << 32)
        });
    ContentKey {
        model_camera_binding: package.model_camera_binding,
        filter_capture_mode: package.filter_capture_mode,
        renderer_constructor_flags_59d: package.renderer_constructor_flags_59d,
        bytes: (package.bytes.as_ptr() as usize, package.bytes.len()),
        hidden: (hidden_digest, package.hidden_nodes.len()),
        page: live.map_or(0, |placement| placement.page),
        live: live.is_some(),
        root,
        position: std::array::from_fn(|axis| package.position[axis].to_bits()),
        model_index: package.model_index,
        receiver: package.receiver,
        focus: package.focus,
        colour: (live.map_or(0, |placement| placement.colour_page), lights),
        polygon_alpha_cap_enabled,
        persistence_flags: live.map_or(0, |placement| {
            let mut hash = 0u64;
            for index in 0..placement.pose.node_count() {
                if let Some(flags) = placement.pose.node(index).persistence_flags_59d {
                    hash = hash.wrapping_mul(0x100_0000_01b3)
                        ^ index as u64
                        ^ (u64::from(flags) << 32)
                        ^ (1 << 40);
                }
            }
            hash
        }),
        morph: package.palette_morph,
        morph_record_digest: palette_record_digest(package.node_palette_morphs),
        texture_record_digest: texture_record_digest(package.texture_modifiers),
        static_texture_comparison: package.static_texture_comparison,
        rate: std::array::from_fn(|lane| package.colour_rate[lane].to_bits()),
        node_rate_digest: live.map_or(0, |placement| {
            if placement.node_colour_rates.is_empty() {
                return 0;
            }
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            for row in placement.node_colour_rates {
                for word in std::iter::once(row.node).chain(row.value.into_iter().map(f32::to_bits))
                {
                    hash = hash.wrapping_mul(0x100_0000_01b3) ^ u64::from(word);
                }
            }
            hash
        }),
        shadow_rate: std::array::from_fn(|lane| {
            live.map_or(package.colour_rate[lane], |placement| {
                placement.shadow_colour_rate[lane]
            })
            .to_bits()
        }),
        bustup: package.bustup.map(|bustup| bustup.slot),
        fog,
    }
}

fn fog_content_key(fog: Option<SceneFog>, camera: Option<&GameCamera>) -> u64 {
    let Some(fog) = fog.filter(|fog| fog.enabled) else {
        return 0;
    };
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut fold = |word: u32| {
        for byte in word.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    match fog.threshold {
        Some(threshold) => {
            fold(1);
            fold(threshold.to_bits());
        }
        None => fold(0),
    }
    fold(u32::from(fog.always));
    if !fog.always {
        match camera {
            None => fold(u32::MAX),
            Some(camera) => {
                for value in camera.world().iter().flatten() {
                    fold(value.to_bits());
                }
                let projection = camera.projection_state();
                let canvas = camera.canvas();
                for value in projection
                    .viewport_290
                    .iter()
                    .chain(&projection.viewport_2a0)
                    .chain(&canvas)
                    .chain([
                        &projection.scale_254,
                        &projection.scale_258,
                        &projection.angle_260,
                        &projection.ratio_27c,
                    ])
                {
                    fold(value.to_bits());
                }
                fold(u32::from(projection.flag_3dd));
            }
        }
    }
    hash
}

/// One submitted record's state, resolved once and kept.
#[derive(Debug, Clone)]
struct PlannedSubmission {
    /// FPS segment needed to resolve the symbolic texture on the GPU owner.
    segment_index: usize,
    mesh: Option<lycoris_engine::animation_colour::ColourObjectId>,
    /// Bind index in the material library.
    material: usize,
    /// `CLAMP_1` addressing chosen at plan time ([`materials::address_mode`]).
    address: materials::AddressMode,
    tex1_1: Result<Option<u64>, String>,
    /// One-based runtime target this material samples, when named by `MlPs`.
    multipass_target: Option<u8>,
    animation: Option<lycoris_render::map_material::AnimatedBinding>,
    /// The palette-morph values its material decodes with: the package's
    /// morph rows and the node's own animation writes.
    palette: Vec<palette_morph::RecordLiveValue>,
    key: PipelineKey,
    /// The shader flag word, fog included.
    flags: u32,

    tint: Option<usize>,
}

#[derive(Clone)]
struct PackagePlan {
    model_camera_binding: Option<lycoris_engine::session::ModelCameraBinding>,
    /// The command-plan identity this plan was built under.
    paint: u64,
    renderer_constructor_flags_59d: Option<u8>,
    /// Map tree nodes after attaching the data clears every persistence flag. Keys use
    /// the actual chain segment and local node, including unanimated trees.
    constructor_persistence: BTreeMap<(usize, usize), u8>,

    morph: palette_morph::LiveParameters,
    morph_record_digest: u64,
    texture_record_digest: u64,
    static_texture_comparison: bool,
    /// The bust-up slot the items were submitted under. Each item carries it
    /// for the per-slot draw filter, so a bust-up that changes slot (creating
    /// a bust-up can move an existing one) must replan; a reused plan drew it
    /// in neither slot.
    bustup_slot: Option<u8>,
    /// The submitted paint items, after the entry script's hides.
    items: Vec<DrawItem>,
    /// `(assembled instance, record)` behind each item.
    sources: Vec<(usize, usize)>,
    /// Per item, in the same order.
    submissions: Vec<PlannedSubmission>,
    tints: Vec<materials::RgbaTint>,
    /// Counters the item loop cannot recount because they are about what was
    /// *not* submitted.
    hidden_at_spawn: usize,
    hidden_by_script_items: usize,
    hidden_by_script_nodes: usize,
    /// This package assembled to no paint item and draws nothing.
    empty: bool,
}

impl PackagePlan {
    /// The plan of a package left out of a picture because it could not be
    /// prepared: an empty package, which submits nothing.
    fn left_out(package: &ScenePackage<'_>) -> Self {
        Self {
            model_camera_binding: None,
            paint: 0,
            renderer_constructor_flags_59d: None,
            constructor_persistence: BTreeMap::new(),
            morph: package.palette_morph,
            morph_record_digest: 0,
            texture_record_digest: 0,
            static_texture_comparison: false,
            bustup_slot: None,
            items: Vec::new(),
            sources: Vec::new(),
            submissions: Vec::new(),
            tints: Vec::new(),
            hidden_at_spawn: 0,
            hidden_by_script_items: 0,
            hidden_by_script_nodes: 0,
            empty: true,
        }
    }
}

#[derive(Clone)]
struct ReflectRecord {
    vertex_base: usize,
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    world: lycoris_assets::skin::MatrixRows,
    blocks: Vec<lycoris_render::reflect::CameraUvBlock>,
    /// Selector 44 replaces alpha after the lighting shader. Kept
    /// beside Reflect so a draw carrying both updates one vertex block once.
    fresnel: Option<lycoris_render::fresnel::Fresnel>,
    bustup: bool,
    screen_locked: bool,
    render_pass: u8,
    clone_passes: u32,
}

/// One draw's posed object matrix and material owner for texture tag
/// mode 2.
#[derive(Clone, Copy)]
struct CameraScrollRecord {
    item: usize,
    world: lycoris_assets::skin::MatrixRows,
    bustup: bool,
    screen_locked: bool,
    render_pass: u8,
    clone_passes: u32,
}

struct PackageBuild {
    /// [`ScenePackage::bustup`] as this build last saw it: the second camera's
    /// whole parameter set for a portrait package, `None` for a scene one.
    bustup: Option<BustupDraw>,
    /// The clone's posed `BustupBase` world matrix (or its root's), whole:
    /// the portrait camera hangs off this node, so it inherits
    /// the node's rotation as well as its translation.
    bustup_node: Option<lycoris_assets::skin::MatrixRows>,
    /// The material-library identity this package's slots resolve under. It is
    /// minted once, at build: re-registering would mint a second identity and
    /// decode every image again.
    package_id: Option<materials::PackageId>,
    plan: Option<PackagePlan>,
    /// This package's pose-independent unpack, kept beside the content
    /// it feeds: `model::prepare`'s VIF decode of every attached `FPS` reads
    /// only the package bytes, so a per-tick rewrite that re-ran it was
    /// decoding the same records again for every picture. It is released with
    /// the rest of this build — a scene rebuild, or a slot whose package
    /// changed — and bounded by its own byte budget, which
    /// `lycoris_render::pose::PackageUnpack` enforces and reports. A build
    /// continued in another content shares the decoded records.
    unpack: lycoris_render::pose::PackageUnpack,

    colours: Vec<Vec<[u8; 4]>>,

    uv_shift_pairs: Vec<[Option<lycoris_render::uv_shift::ShiftPair>; 4]>,
    fresnel_ops: Vec<Option<lycoris_render::fresnel::Fresnel>>,
    /// The UVs one record is translated through, so the per-tick shift costs no
    /// allocation once the widest UV-shift record has been seen.
    uv_scratch: Vec<[f32; 2]>,
    /// Each instance's UV islands (`uv_islands`): membership is kept while
    /// its meshes stay the same; the boxes are measured again on every write,
    /// as a UV modifier moves the UVs in place.
    uv_islands: uv_islands::Retained,
    /// The shaded bytes of one record, for the same reason: `shade_block_into`
    /// clears and refills it, so the widest record in the package is allocated
    /// once and every later picture reuses it.
    colour_scratch: Vec<[u8; 4]>,
    /// Everything a **colour-lane-only** rewrite of this package needs, kept by
    /// the full write that produced the uploaded bytes.
    shade: ShadeInputs,
    positions: Vec<[f32; 3]>,
    vertex_bytes: Vec<u8>,

    reflect_records: Vec<ReflectRecord>,
    camera_scroll_records: Vec<CameraScrollRecord>,
    /// `vertex_base` and every triangle index are package-local; assembly adds
    /// this package's global base once. Rebuilt only when the plan is.
    items: Vec<SceneItem>,
    shadows: Vec<RetainedShadow>,
    sphere_centers: Vec<[f32; 3]>,
    /// One world sphere per paint item: the view-frustum culling scores the
    /// sorted-bucket depth from the object's placed sphere, not the authored
    /// FPS one, so each frame's node matrix moves it with the model.
    sort_spheres: Vec<Option<lycoris_render::paint::BoundingSphere>>,
    stats: SceneStats,
    bounds: Option<Bounds>,
    wave_filters: Vec<crate::wave_filter_pass::PreparedFilter>,
    block_filters: Vec<crate::wave_filter_pass::PreparedBlockFilter>,
}

#[derive(Default)]
struct ShadeInputs {
    /// Class 110 prepares its lights again after installing flatten*world.
    /// Hold the exact manager facts used by this kept picture.
    projected_lights: Option<Arc<materials::LightBindings>>,
    /// Class 110 replaces the colour rate's W before the light preparation's
    /// cap and VU FTOI.
    /// Keep the remaining renderer/manager factors separately from its bytes.
    projected_alpha: Vec<Option<ProjectedVertexAlpha>>,
    /// The posed normals the Lambert shader reduces against the light
    /// directions, in vertex order. Zero for a vertex whose record was not lit,
    /// which never reads them.
    normals: Vec<[f32; 3]>,

    stored: Vec<[u8; 4]>,
    /// Per item: the FSS node whose `NodePose` supplies the modifier scale, or
    /// `None` when this package has no live placement, the item's record has no
    /// FSS attachment, or the pose does not apply to its tree. This is exactly
    /// the `posed` argument the full write hands
    /// `materials::record_colours_posed`.
    pose_nodes: Vec<Option<usize>>,
    /// Per item: which assembled instance it came from, so its LIGHTSTATE is
    /// the one [`Self::objects`] names.
    instances: Vec<usize>,
    /// Per item: whether the full write actually shaded this record, or left it
    /// on its stored colour because its object had no LIGHTSTATE or its normals
    /// did not match its vertex count. Kept rather than re-derived so the
    /// shade-only path takes the same branch without the geometry that decided
    /// it.
    shaded: Vec<bool>,
    /// Per assembled instance: the light mask and world position
    /// `materials::LightBindings::object_state` assembles the object's
    /// LIGHTSTATE from, or `None` where the full write found no FSS node and
    /// said so. Both are pose-dependent and neither is light-dependent, so they
    /// stand for as long as the geometry half of the content key does.
    objects: Vec<Option<(u32, [f32; 3], Option<u32>, Option<usize>, Option<u8>)>>,
    /// Whether the full write that filled this had a light manager at all. A
    /// scene that gains or loses one changes which records shade, which
    /// [`Self::shaded`] cannot express, so the shade-only path refuses when it
    /// disagrees.
    lit_scene: bool,
    /// True once a full write has filled every vector above for the plan the
    /// build currently holds. A build that has never been written, or whose
    /// last write refused part-way, answers `false` and is rewritten whole.
    complete: bool,
}

impl ShadeInputs {
    fn clear(&mut self) {
        self.projected_lights = None;
        self.projected_alpha.clear();
        self.normals.clear();
        self.stored.clear();
        self.pose_nodes.clear();
        self.instances.clear();
        self.shaded.clear();
        self.objects.clear();
        self.lit_scene = false;
        self.complete = false;
    }

    fn clone_from_source(&mut self, source: &Self) {
        self.projected_lights.clone_from(&source.projected_lights);
        self.projected_alpha.clone_from(&source.projected_alpha);
        self.normals.clone_from(&source.normals);
        self.stored.clone_from(&source.stored);
        self.pose_nodes.clone_from(&source.pose_nodes);
        self.instances.clone_from(&source.instances);
        self.shaded.clone_from(&source.shaded);
        self.objects.clone_from(&source.objects);
        self.lit_scene = source.lit_scene;
        self.complete = source.complete;
    }
}

#[derive(Debug, Clone, Copy)]
struct ProjectedVertexAlpha {
    rate: [f32; 4],
    cap: bool,
    renderer: f32,
}

impl ProjectedVertexAlpha {
    fn prepare(bindings: &materials::LightBindings, rate: [f32; 4], cap: bool) -> io::Result<Self> {
        // The base colour is still validated: an unusable manager refuses here.
        lycoris_render::lighting::base_colour(rate, bindings.manager_340)?;
        Ok(Self {
            rate,
            cap,
            renderer: rate[3],
        })
    }
}

impl PackageBuild {
    fn new(package_id: Option<materials::PackageId>) -> Self {
        Self {
            bustup: None,
            bustup_node: None,
            package_id,
            plan: None,
            unpack: lycoris_render::pose::PackageUnpack::default(),
            colours: Vec::new(),
            uv_shift_pairs: Vec::new(),
            fresnel_ops: Vec::new(),
            uv_scratch: Vec::new(),
            uv_islands: Vec::new(),
            colour_scratch: Vec::new(),
            shade: ShadeInputs::default(),
            positions: Vec::new(),
            vertex_bytes: Vec::new(),
            reflect_records: Vec::new(),
            camera_scroll_records: Vec::new(),
            items: Vec::new(),
            shadows: Vec::new(),
            sphere_centers: Vec::new(),
            sort_spheres: Vec::new(),
            stats: SceneStats::default(),
            bounds: None,
            wave_filters: Vec::new(),
            block_filters: Vec::new(),
        }
    }

    /// The paint items this package submits, or nothing when it has no plan.
    fn paint(&self) -> &[DrawItem] {
        self.plan.as_ref().map_or(&[], |plan| plan.items.as_slice())
    }

    /// A copy of this build that another prepared content continues the same
    /// slot from. The decoded records are shared, and the UV island answers
    /// start empty because they were worked out from this build's own earlier
    /// writes. With `written`, the written content travels too, for a slot
    /// that may be taken whole or colour-patched; without it the copy keeps
    /// only what a whole write reuses: the plan, its items and their
    /// per-record shader inputs.
    fn continued(&self, written: bool) -> io::Result<Self> {
        let mut copy = Self {
            bustup: self.bustup,
            bustup_node: self.bustup_node,
            package_id: self.package_id,
            plan: self.plan.clone(),
            unpack: self.unpack.share()?,
            colours: Vec::new(),
            uv_shift_pairs: self.uv_shift_pairs.clone(),
            fresnel_ops: self.fresnel_ops.clone(),
            uv_scratch: Vec::new(),
            uv_islands: Vec::new(),
            colour_scratch: Vec::new(),
            shade: ShadeInputs::default(),
            positions: Vec::new(),
            vertex_bytes: Vec::new(),
            reflect_records: Vec::new(),
            camera_scroll_records: Vec::new(),
            items: self.items.clone(),
            shadows: Vec::new(),
            sphere_centers: Vec::new(),
            sort_spheres: Vec::new(),
            stats: SceneStats::default(),
            bounds: None,
            wave_filters: Vec::new(),
            block_filters: Vec::new(),
        };
        if written {
            copy.colours.clone_from(&self.colours);
            copy.shade.clone_from_source(&self.shade);
            copy.positions.clone_from(&self.positions);
            copy.vertex_bytes.clone_from(&self.vertex_bytes);
            copy.reflect_records.clone_from(&self.reflect_records);
            copy.camera_scroll_records
                .clone_from(&self.camera_scroll_records);
            copy.shadows.clone_from(&self.shadows);
            copy.sphere_centers.clone_from(&self.sphere_centers);
            copy.sort_spheres.clone_from(&self.sort_spheres);
            copy.stats.clone_from(&self.stats);
            copy.bounds = self.bounds;
            copy.wave_filters.clone_from(&self.wave_filters);
            copy.block_filters.clone_from(&self.block_filters);
        }
        Ok(copy)
    }

    /// The first output this build differs from `other` in, by name, for the
    /// continued-content check. Floats compare by bit pattern.
    #[allow(clippy::too_many_lines)]
    fn difference(&self, other: &Self) -> Option<&'static str> {
        let items = self.items.len() == other.items.len()
            && self.items.iter().zip(&other.items).all(|(left, right)| {
                left.node == right.node
                    && left.key == right.key
                    && left.material == right.material
                    && left.tex1_1 == right.tex1_1
                    && left.sphere_map == right.sphere_map
                    && left.multipass_target == right.multipass_target
                    && left.shadow == right.shadow
                    && left.vertex_base == right.vertex_base
                    && left.vertex_count == right.vertex_count
                    && left.triangles == right.triangles
                    && left.bustup == right.bustup
            });
        let bounds = |build: &Self| {
            build
                .bounds
                .map(|(low, high)| (low.map(f32::to_bits), high.map(f32::to_bits)))
        };
        let spheres = |build: &Self| {
            build
                .sort_spheres
                .iter()
                .map(|&sphere| {
                    sphere.map(|sphere| (sphere.center.map(f32::to_bits), sphere.radius.to_bits()))
                })
                .collect::<Vec<_>>()
        };
        let scrolls = self.camera_scroll_records.len() == other.camera_scroll_records.len()
            && self
                .camera_scroll_records
                .iter()
                .zip(&other.camera_scroll_records)
                .all(|(left, right)| {
                    left.item == right.item
                        && float_rows(left.world.as_slice()) == float_rows(right.world.as_slice())
                        && left.bustup == right.bustup
                        && left.screen_locked == right.screen_locked
                        && left.render_pass == right.render_pass
                        && left.clone_passes == right.clone_passes
                });
        let filters = self
            .wave_filters
            .iter()
            .map(|filter| &filter.instance)
            .eq(other.wave_filters.iter().map(|filter| &filter.instance))
            && self
                .block_filters
                .iter()
                .map(|filter| &filter.instance)
                .eq(other.block_filters.iter().map(|filter| &filter.instance));
        let checks = [
            ("vertex bytes", self.vertex_bytes == other.vertex_bytes),
            (
                "positions",
                float_rows(&self.positions) == float_rows(&other.positions),
            ),
            ("colours", self.colours == other.colours),
            ("items", items),
            ("plan", plans_match(self.plan.as_ref(), other.plan.as_ref())),
            ("shadows", shadows_match(&self.shadows, &other.shadows)),
            (
                "shadow centres",
                float_rows(&self.sphere_centers) == float_rows(&other.sphere_centers),
            ),
            ("sort spheres", spheres(self) == spheres(other)),
            ("bounds", bounds(self) == bounds(other)),
            ("portrait camera", self.bustup == other.bustup),
            (
                "portrait node",
                self.bustup_node
                    .map(|rows| rows.map(|row| row.map(f32::to_bits)))
                    == other
                        .bustup_node
                        .map(|rows| rows.map(|row| row.map(f32::to_bits))),
            ),
            (
                "shade inputs",
                shade_inputs_match(&self.shade, &other.shade),
            ),
            (
                "reflect records",
                reflect_records_match(&self.reflect_records, &other.reflect_records),
            ),
            ("camera scroll records", scrolls),
            ("fresnel", self.fresnel_ops == other.fresnel_ops),
            (
                "uv shift pairs",
                self.uv_shift_pairs == other.uv_shift_pairs,
            ),
            ("filters", filters),
            ("stats", self.stats == other.stats),
        ];
        checks
            .into_iter()
            .find(|&(_, same)| !same)
            .map(|(field, _)| field)
    }
}

/// Float rows as bit patterns, so a signed zero or a NaN payload compares.
fn float_rows<const N: usize>(values: &[[f32; N]]) -> Vec<[u32; N]> {
    values.iter().map(|value| value.map(f32::to_bits)).collect()
}

fn plans_match(left: Option<&PackagePlan>, right: Option<&PackagePlan>) -> bool {
    let (Some(left), Some(right)) = (left, right) else {
        return left.is_none() && right.is_none();
    };
    let draws = |plan: &PackagePlan| {
        plan.items
            .iter()
            .map(|item| format!("{item:?}"))
            .collect::<Vec<_>>()
    };
    left.model_camera_binding == right.model_camera_binding
        && left.paint == right.paint
        && left.renderer_constructor_flags_59d == right.renderer_constructor_flags_59d
        && left.constructor_persistence == right.constructor_persistence
        && left.morph == right.morph
        && left.morph_record_digest == right.morph_record_digest
        && left.texture_record_digest == right.texture_record_digest
        && left.static_texture_comparison == right.static_texture_comparison
        && left.bustup_slot == right.bustup_slot
        && draws(left) == draws(right)
        && left.sources == right.sources
        && left.submissions.len() == right.submissions.len()
        && left
            .submissions
            .iter()
            .zip(&right.submissions)
            .all(|(left, right)| {
                left.segment_index == right.segment_index
                    && left.mesh == right.mesh
                    && left.material == right.material
                    && left.address == right.address
                    && left.tex1_1 == right.tex1_1
                    && left.multipass_target == right.multipass_target
                    && left.animation == right.animation
                    && left.palette == right.palette
                    && left.key == right.key
                    && left.flags == right.flags
                    && left.tint == right.tint
            })
        && format!("{:?}", left.tints) == format!("{:?}", right.tints)
        && left.hidden_at_spawn == right.hidden_at_spawn
        && left.hidden_by_script_items == right.hidden_by_script_items
        && left.hidden_by_script_nodes == right.hidden_by_script_nodes
        && left.empty == right.empty
}

fn shadows_match(left: &[RetainedShadow], right: &[RetainedShadow]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(left, right)| {
            left.framebuffer_alpha_msb == right.framebuffer_alpha_msb
                && left.native == right.native
                && left.model_index == right.model_index
                && left.registration == right.registration
                && left.sorted_at_map_attach == right.sorted_at_map_attach
                && left.records == right.records
                && format!("{:?}", left.projected_parameters)
                    == format!("{:?}", right.projected_parameters)
                && left.attachment == right.attachment
                && left.mesh_segment == right.mesh_segment
                && left.flags == right.flags
                && format!("{:?}", left.parameters) == format!("{:?}", right.parameters)
                && float_rows(&left.vertices) == float_rows(&right.vertices)
                && left.shadow_position.map(f32::to_bits) == right.shadow_position.map(f32::to_bits)
                && left.caster_position.map(f32::to_bits) == right.caster_position.map(f32::to_bits)
                && left.caster_light_mask == right.caster_light_mask
                && left.probe_y_offset.to_bits() == right.probe_y_offset.to_bits()
                && left.root_local_y.to_bits() == right.root_local_y.to_bits()
                && left.programmable_colour_rate.map(f32::to_bits)
                    == right.programmable_colour_rate.map(f32::to_bits)
                && left.ordinal == right.ordinal
        })
}

fn shade_inputs_match(left: &ShadeInputs, right: &ShadeInputs) -> bool {
    let alpha = |inputs: &ShadeInputs| {
        inputs
            .projected_alpha
            .iter()
            .map(|&alpha| {
                alpha.map(|alpha| {
                    (
                        alpha.rate.map(f32::to_bits),
                        alpha.cap,
                        alpha.renderer.to_bits(),
                    )
                })
            })
            .collect::<Vec<_>>()
    };
    let objects = |inputs: &ShadeInputs| {
        inputs
            .objects
            .iter()
            .map(|&object| {
                object.map(|(mask, position, ordinal, node, flags)| {
                    (mask, position.map(f32::to_bits), ordinal, node, flags)
                })
            })
            .collect::<Vec<_>>()
    };
    let lights = |inputs: &ShadeInputs| {
        inputs
            .projected_lights
            .as_deref()
            .map(materials::LightBindings::shading_digest)
    };
    left.complete == right.complete
        && left.lit_scene == right.lit_scene
        && left.stored == right.stored
        && float_rows(&left.normals) == float_rows(&right.normals)
        && left.pose_nodes == right.pose_nodes
        && left.instances == right.instances
        && left.shaded == right.shaded
        && objects(left) == objects(right)
        && alpha(left) == alpha(right)
        && lights(left) == lights(right)
}

fn reflect_records_match(left: &[ReflectRecord], right: &[ReflectRecord]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(left, right)| {
            left.vertex_base == right.vertex_base
                && float_rows(&left.positions) == float_rows(&right.positions)
                && float_rows(&left.normals) == float_rows(&right.normals)
                && float_rows(left.world.as_slice()) == float_rows(right.world.as_slice())
                && left.blocks == right.blocks
                && left.fresnel == right.fresnel
                && left.bustup == right.bustup
                && left.screen_locked == right.screen_locked
                && left.render_pass == right.render_pass
                && left.clone_passes == right.clone_passes
        })
}

#[derive(Default)]
pub struct PreparedSceneContent {
    builds: Vec<PackageBuild>,
    keys: Vec<ContentKey>,
    /// Camera/fog identity used to classify finite-threshold object spheres.
    /// GPU-side replacement and rewrite use the same word when consuming this
    /// prepared content, so a camera crossing cannot key as unchanged.
    fog_key: u64,
    polygon_alpha_cap_enabled: bool,

    particles: ParticleBuild,
    /// The immutable particle source those quads' images are decoded from,
    /// pinned for as long as this content is uploaded.
    particle_sources: Vec<Arc<lycoris_engine::world::MapParticlePack>>,
    pub(crate) pins: Vec<crate::playback::ScenePlacement>,
    pub(crate) map_pin: Option<crate::playback::MapPlacement>,
    /// The map's published projectors for this picture (`MapPresentation::
    /// projectors`); `None` when it has none.
    pub(crate) projectors: Option<Arc<lycoris_engine::projector::ProjectorPresentation>>,
    pub(crate) diagnostics: Vec<String>,
    /// Unported engine behaviour met while preparing this picture. What
    /// raised it was left out like any other unpreparable package; the
    /// picture worker sends these to the accuracy report.
    pub(crate) unsupported: Vec<lycoris_engine::accuracy::UnsupportedBehavior>,
    stats: ContentRewrite,
    /// The slots this picture continued from the previous picture's content.
    seeded_slots: Vec<usize>,
    valid: bool,
}

impl std::fmt::Debug for PreparedSceneContent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedSceneContent")
            .field("packages", &self.builds.len())
            .field("valid", &self.valid)
            .finish()
    }
}

impl PreparedSceneContent {
    /// A geometry-free picture can still own particle or framebuffer-filter draws.
    /// An unfinished preparation cannot qualify for the clear-only fast path.
    pub(crate) fn has_non_geometry_draws(&self) -> bool {
        !self.valid
            || !self.particles.items.is_empty()
            || self
                .builds
                .iter()
                .any(|build| !build.wave_filters.is_empty() || !build.block_filters.is_empty())
    }

    /// Diagnostic view of the actual kept upload stream, without sampling
    /// animation again or substituting independently prepared vertices.
    pub(crate) fn morph_vertex_probe(&self, package: usize, node: usize) -> Option<String> {
        if !self.valid {
            return None;
        }
        let build = self.builds.get(package)?;
        let plan = build.plan.as_ref()?;
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut count = 0usize;
        let mut first = None;
        for (draw, item) in plan.items.iter().zip(&build.items) {
            if draw.node_index as usize != node {
                continue;
            }
            let begin = item.vertex_base.checked_mul(VERTEX_STRIDE as usize)?;
            let length = item.vertex_count.checked_mul(VERTEX_STRIDE as usize)?;
            let bytes = build.vertex_bytes.get(begin..begin.checked_add(length)?)?;
            for vertex in bytes.as_chunks::<VERTEX_STRIDE_BYTES>().0 {
                if first.is_none() {
                    first = Some([
                        f32::from_le_bytes(vertex[0..4].try_into().ok()?),
                        f32::from_le_bytes(vertex[4..8].try_into().ok()?),
                        f32::from_le_bytes(vertex[8..12].try_into().ok()?),
                    ]);
                }
                for byte in &vertex[..12] {
                    hash ^= u64::from(*byte);
                    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                }
                count += 1;
            }
        }
        Some(format!(
            "vertices={count} position_hash={hash:016x} first={first:?}"
        ))
    }

    /// Say that one package, or the particles, could not be prepared and is
    /// left out of this picture. Unported engine behaviour is also kept for
    /// the accuracy report.
    fn note_left_out(&mut self, what: &str, pronoun: &str, error: &io::Error) {
        if let Some(fault) = unsupported_behavior(error) {
            self.unsupported.push(fault.clone());
        }
        self.diagnostics.push(format!(
            "picture.package-left-out: {what} could not be prepared ({error}); the picture is \
             drawn without {pronoun}"
        ));
    }

    pub(crate) fn invalidate(&mut self) {
        self.valid = false;
        self.builds.clear();
        self.keys.clear();
        self.fog_key = 0;
        self.polygon_alpha_cap_enabled = false;
        self.particles.clear();
        self.particle_sources.clear();
    }

    /// The build of this content another picture's slot may continue from:
    /// the same package in the same role, with a plan that draws something,
    /// within the vertex budget left. An equal key is preferred, then the same
    /// index, then any build of the same slot.
    fn seed_source(&self, index: usize, key: &ContentKey, budget: usize) -> Option<usize> {
        if !self.valid {
            return None;
        }
        let usable = |source: usize| {
            self.keys
                .get(source)
                .is_some_and(|held| held.same_slot(key))
                && self.builds.get(source).is_some_and(|build| {
                    build.plan.as_ref().is_some_and(|plan| !plan.empty)
                        && build.positions.len() <= budget
                })
        };
        self.keys
            .iter()
            .position(|held| held == key)
            .filter(|&source| usable(source))
            .or_else(|| usable(index).then_some(index))
            .or_else(|| (0..self.keys.len()).find(|&source| usable(source)))
    }

    /// Put `seed`'s build of `key`'s package at `index` when it has one this
    /// slot may continue from, and say whether it did.
    fn seed_slot(
        &mut self,
        index: usize,
        package: &ScenePackage<'_>,
        key: &ContentKey,
        seed: Option<&Self>,
        budget: usize,
    ) -> bool {
        let Some(seed) = seed else {
            return false;
        };
        let Some(source) = seed.seed_source(index, key, budget) else {
            return false;
        };
        let (Some(build), Some(&held)) = (seed.builds.get(source), seed.keys.get(source)) else {
            return false;
        };
        // Only a slot without a live pose whose geometry did not move may be
        // taken whole or colour-patched; every other continued slot is
        // written whole and needs none of the written content.
        let written = !key.live && held.same_geometry(key);
        let mut copy = match build.continued(written) {
            Ok(copy) => copy,
            Err(error) => {
                self.diagnostics.push(format!(
                    "picture.seed: {} could not be continued from the previous picture \
                     ({error}); it is prepared from nothing",
                    package.label
                ));
                return false;
            }
        };
        // The portrait camera's parameters are not in the key, so this
        // picture's are taken, as a build from nothing takes them.
        copy.bustup = package.bustup;
        if self.builds.len() == index && self.keys.len() == index {
            self.builds.push(copy);
            self.keys.push(held);
        } else if let (Some(slot), Some(slot_key)) =
            (self.builds.get_mut(index), self.keys.get_mut(index))
        {
            *slot = copy;
            *slot_key = held;
        } else {
            return false;
        }
        self.stats.seeded += 1;
        self.seeded_slots.push(index);
        true
    }

    /// Packages this picture continued from the previous picture's content.
    pub(crate) fn seeded_packages(&self) -> usize {
        self.stats.seeded
    }

    /// The first continued package whose output differs from `cold`, the same
    /// picture prepared from nothing, as `label: field`; `None` when every
    /// continued package matches.
    pub(crate) fn seeded_difference(
        &self,
        cold: &Self,
        packages: &[ScenePackage<'_>],
    ) -> Option<String> {
        self.seeded_slots.iter().find_map(|&index| {
            let field = if self.keys.get(index) == cold.keys.get(index) {
                match (self.builds.get(index), cold.builds.get(index)) {
                    (Some(seeded), Some(fresh)) => seeded.difference(fresh),
                    _ => Some("build"),
                }
            } else {
                Some("key")
            };
            let label = packages
                .get(index)
                .map_or("?", |package| package.label.as_str());
            field.map(|field| format!("{label}: {field}"))
        })
    }

    /// Prepare this picture's content. `seed` is the content the previous
    /// picture prepared: a slot this content cannot continue from its own
    /// build continues from the seed's build of the same package.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_picture(
        &mut self,
        packages: &[ScenePackage<'_>],
        live: &[Option<LivePlacement<'_>>],
        lights: Option<&materials::LightBindings>,
        particles: Option<&SceneParticles>,
        options: SceneOptions,
        fog_camera: Option<&GameCamera>,
        seed: Option<&PreparedSceneContent>,
    ) -> io::Result<()> {
        let was_valid = self.valid;
        self.valid = false;
        self.diagnostics.clear();
        self.unsupported.clear();
        self.seeded_slots.clear();
        self.stats = ContentRewrite {
            placements: packages.len(),
            ..Default::default()
        };
        let fog_key = fog_content_key(options.fog, fog_camera);
        let mut context = ContentContext::for_picture(options, lights, fog_camera);
        // The manager list is an input to every stored colour, so it is part
        // of the content identity (`ContentKey::lights`).
        let light_digest = lights.map_or(0, materials::LightBindings::shading_digest);
        self.builds.truncate(packages.len());
        self.keys.truncate(packages.len());
        for (index, package) in packages.iter().enumerate() {
            let placement = live.get(index).and_then(Option::as_ref);
            let key = content_key_with_alpha(
                package,
                placement,
                light_digest,
                fog_key,
                options.polygon_alpha_cap_enabled,
            );
            // A slot this content cannot continue continues from the previous
            // picture's build of the same package, when it has one.
            let seeded = !self
                .keys
                .get(index)
                .is_some_and(|retained| retained.same_slot(&key))
                && self.seed_slot(index, package, &key, seed, context.budget);
            // A continued live slot is written whole: its UV island answers
            // and portrait camera come from this picture's pose, as they do in
            // a build from nothing. Without a live pose the content is a
            // function of the key, so it may be taken whole or colour-patched.
            let shortcut = if seeded { !key.live } else { was_valid };
            if shortcut && self.keys.get(index) == Some(&key) {
                if seeded {
                    // A build from nothing would have spent these vertices.
                    let vertices = self
                        .builds
                        .get(index)
                        .map_or(0, |build| build.positions.len());
                    context.budget = context.budget.saturating_sub(vertices);
                }
                self.stats.unchanged += 1;
                continue;
            }
            // Only the colour half moved: the geometry this build holds is the
            // geometry this picture draws, so the kernel is re-run and the
            // colour lane patched. See [`shade_only_content`].
            let shade_only = shortcut
                && context.colour_lane
                && self
                    .keys
                    .get(index)
                    .is_some_and(|retained| retained.same_geometry(&key))
                && self
                    .builds
                    .get(index)
                    .is_some_and(|build| build.shade.complete);
            if shade_only && let Some(build) = self.builds.get_mut(index) {
                match shade_only_content(placement, &context, package.colour_rate, build) {
                    Ok(()) => {
                        if seeded {
                            context.budget = context.budget.saturating_sub(build.positions.len());
                        }
                        self.stats.rewritten += 1;
                        self.stats.shaded_only += 1;
                        self.stats.colour_bytes += build.positions.len() * COLOUR_LANE_BYTES;
                        self.stats.vertex_bytes += build.vertex_bytes.len();
                        self.keys[index] = key;
                        continue;
                    }
                    Err(error) => {
                        if context.probe {
                            eprintln!("SHADEREFUSED {} {error}", package.label);
                        }
                        self.stats.shade_refused += 1;
                        self.diagnostics.push(format!(
                            "{}: colour-lane rewrite refused ({error}); the package is written \
                             whole instead",
                            package.label
                        ));
                    }
                }
            }
            if self.builds.len() == index {
                self.builds.push(PackageBuild::new(None));
                self.keys.push(key);
            } else if !self.keys[index].same_slot(&key) {
                self.builds[index] = PackageBuild::new(None);
            } else if !key.live && self.keys[index].position != key.position {
                // Island answers were worked out where the package stood; a
                // moved package works them out again, as a build from nothing.
                self.builds[index].uv_islands.clear();
            }
            let build = self
                .builds
                .get_mut(index)
                .ok_or_else(|| other("missing prepared package"))?;
            let replanned = match prepare_package_content(
                None,
                package,
                placement,
                &mut context,
                &mut self.diagnostics,
                build,
            ) {
                Ok(replanned) => replanned,
                Err(error) => {
                    // One model that cannot be prepared is left out of this
                    // picture instead of refusing the whole picture, which
                    // reads as a black screen (event 659/1): it takes the
                    // empty plan of a package that assembles to nothing. Its
                    // key is kept, so it is prepared again as soon as its
                    // content changes. Unported engine behaviour is left out
                    // the same way, and also goes to the accuracy report.
                    *build = PackageBuild::new(None);
                    build.plan = Some(PackagePlan::left_out(package));
                    build.shade.complete = true;
                    self.keys[index] = key;
                    self.note_left_out(&package.label, "it", &error);
                    continue;
                }
            };
            self.stats.rewritten += 1;
            self.stats.replanned += usize::from(replanned);
            self.stats.vertex_bytes += build.vertex_bytes.len();
            self.keys[index] = key;
        }
        self.stats.unpack_hits = context.unpack_hits;
        self.stats.unpack_misses = context.unpack_misses;
        self.stats.unpack_bytes = self
            .builds
            .iter()
            .map(|build| build.unpack.retained_bytes())
            .sum();
        match particles {
            Some(particles) => {
                if let Err(error) = build_particle_content(
                    particles,
                    context.options,
                    context.lights,
                    &mut self.diagnostics,
                    &mut self.particles,
                ) {
                    // As for a model: this picture's particles are left out
                    // rather than the whole picture.
                    self.particles.clear();
                    self.note_left_out("particles", "them", &error);
                }
                self.particle_sources.clear();
                self.particle_sources
                    .try_reserve(particles.sources.len())
                    .map_err(other)?;
                for source in &particles.sources {
                    self.particle_sources.push(Arc::clone(&source.pack));
                }
                self.diagnostics
                    .try_reserve(particles.notes.len())
                    .map_err(other)?;
                self.diagnostics.extend(particles.notes.iter().cloned());
                self.stats.particle_engines = self.particles.engines;
                self.stats.particle_quads = self.particles.quads;
                self.stats.vertex_bytes += self.particles.vertex_bytes.len();
            }
            None => {
                self.particles.clear();
                self.particle_sources.clear();
            }
        }
        // All named RGB equations have GS integer semantics: Alpha
        // reads the ordered destination, Add floors its source contribution,
        // and Subtract ceils the positive term before reverse subtraction.
        self.valid = true;
        self.fog_key = fog_key;
        self.polygon_alpha_cap_enabled = options.polygon_alpha_cap_enabled;
        Ok(())
    }
}

/// The unported engine behaviour an error carries, if it is one.
fn unsupported_behavior(
    error: &io::Error,
) -> Option<&lycoris_engine::accuracy::UnsupportedBehavior> {
    error.get_ref()?.downcast_ref()
}

/// Copy finished bytes and shadow geometry; resolve only changed paint plans.
/// Texture decoding and GPU allocation remain on the presentation thread.
fn mesh_palette_records(
    rows: &[lycoris_engine::session::NodePaletteMorphPresentation],
    mesh: Option<lycoris_engine::animation_colour::ColourObjectId>,
    segment_offset: usize,
) -> Vec<palette_morph::RecordLiveValue> {
    let Some(mesh) = mesh else {
        return Vec::new();
    };
    rows.iter()
        .filter(|row| row.mesh == mesh && row.segment_offset == segment_offset)
        .map(|row| palette_morph::RecordLiveValue::new(row.record_offset, row.value))
        .collect()
}

fn append_direct_palette_records(
    retained: &mut Vec<palette_morph::RecordLiveValue>,
    direct: impl IntoIterator<Item = palette_morph::RecordLiveValue>,
) {
    for write in direct {
        if !retained.iter().any(|held| held.offset == write.offset) {
            retained.push(write);
        }
    }
}

fn animated_material_owner_key(
    item: &DrawItem,
    index: usize,
    animation: Option<&lycoris_render::map_material::AnimatedBinding>,
) -> io::Result<u32> {
    if animation.is_some_and(|animation| {
        animation
            .scrolls
            .iter()
            .any(|scroll| scroll.record.mode == 2)
    }) {
        let index = u32::try_from(index).map_err(other)?;
        if index >= 0x8000_0000 {
            return Err(other("camera scroll draw index exceeds material key range"));
        }
        // The high bit keeps this per-draw identity disjoint from ordinary
        // FSS node IDs. Two posed instances of one node need separate images.
        Ok(index | 0x8000_0000)
    } else if item.node_index < 0x8000_0000 {
        Ok(item.node_index)
    } else {
        Err(other("ordinary node ID collides with camera material key"))
    }
}

/// The bind one planned record draws with under `address`: 0 for an
/// untextured record or one with no texture binding. `entries` caches each FPS
/// segment's texture list across the package's records.
#[allow(clippy::too_many_arguments)]
fn resolve_submission_material<'data>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    library: &mut MaterialLibrary,
    package: &ScenePackage<'data>,
    owner: materials::PackageId,
    segments: &[chain::Segment<'data>],
    entries: &mut BTreeMap<usize, Vec<texture::Entry<'data>>>,
    item: &DrawItem,
    index: usize,
    submission: &PlannedSubmission,
    address: materials::AddressMode,
) -> io::Result<usize> {
    let (true, Some(binding)) = (item.textured, item.texture) else {
        return Ok(0);
    };
    let segment = segments
        .get(submission.segment_index)
        .ok_or_else(|| other("prepared material names no FPS segment"))?;
    let entries = match entries.entry(submission.segment_index) {
        std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
        std::collections::btree_map::Entry::Vacant(slot) => {
            slot.insert(texture::entries(package.bytes, segment, 65536)?)
        }
    };
    library.resolve_animated(
        device,
        queue,
        package.bytes,
        materials::SlotRequest {
            package: owner,
            segment_index: submission.segment_index,
            segment,
            entries,
            slot: usize::from(item.second_pass),
            reference: binding.reference,
            address,
            palette_morph: package.palette_morph,
            palette_records: &submission.palette,
        },
        package.prepared_materials,
        animated_material_owner_key(item, index, submission.animation.as_ref())?,
        submission.animation.as_ref(),
    )
}

fn apply_prepared_package(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    library: &mut MaterialLibrary,
    package: &ScenePackage<'_>,
    source: &PackageBuild,
    target: &mut PackageBuild,
    shade_only: bool,
) -> io::Result<bool> {
    let source_plan = source
        .plan
        .as_ref()
        .ok_or_else(|| other("prepared package has no plan"))?;

    let (kept, texture_kept) = target.plan.as_ref().map_or((false, false), |plan| {
        let kept = plan.paint == source_plan.paint
            && plan.renderer_constructor_flags_59d == source_plan.renderer_constructor_flags_59d
            && plan.morph == source_plan.morph
            && plan.morph_record_digest == source_plan.morph_record_digest
            && plan.static_texture_comparison == source_plan.static_texture_comparison
            && plan.submissions.len() == source_plan.submissions.len()
            && target.items.len() == source.items.len();
        (
            kept,
            plan.texture_record_digest == source_plan.texture_record_digest,
        )
    });
    let mut replanned = !(kept && texture_kept);
    if kept && !texture_kept {
        replanned = rebind_prepared_textures(device, queue, library, package, source_plan, target)?;
    } else if replanned {
        let mut plan = source_plan.clone();
        let segments = chain::segments(package.bytes, 65536)?;
        let owner = target
            .package_id
            .ok_or_else(|| other("uploaded package has no material identity"))?;
        let mut entries = BTreeMap::new();
        let animated = plan
            .submissions
            .iter()
            .any(|submission| submission.animation.is_some());
        let mut resolve = |library: &mut MaterialLibrary| {
            for (index, (item, submission)) in
                plan.items.iter().zip(&mut plan.submissions).enumerate()
            {
                submission.material = resolve_submission_material(
                    device,
                    queue,
                    library,
                    package,
                    owner,
                    &segments,
                    &mut entries,
                    item,
                    index,
                    submission,
                    submission.address,
                )?;
            }
            Ok(())
        };
        if animated {
            library.transaction(resolve)?;
        } else {
            resolve(library)?;
        }
        target.items.clone_from(&source.items);
        for (item, submission) in target.items.iter_mut().zip(&plan.submissions) {
            item.material = submission.material;
        }
        target.colours.clone_from(&source.colours);
        target.plan = Some(plan);
    }
    // The bust-up context travels with the content it was prepared for: the
    // worker resolved the clone's `BustupBase` node in the same posed tree it
    // transformed the geometry by, and the camera is a function of that node.
    target.bustup = source.bustup;
    target.bustup_node = source.bustup_node;
    target.vertex_bytes.clone_from(&source.vertex_bytes);
    // Projected SPF reuses the current stored colours before its own alpha
    // rate/cap/FTOI, including a colour-only worker rewrite.
    target.colours.clone_from(&source.colours);
    // A colour-lane rewrite moved four bytes of each vertex and nothing else,
    // so the positions, the shadow corners, their centres, the bounds and the
    // wave filters this slot already holds are this picture's. Copying them
    // again would be copying them onto themselves.
    if !shade_only {
        target.positions.clone_from(&source.positions);
        target.shadows.clone_from(&source.shadows);
        target.sphere_centers.clone_from(&source.sphere_centers);
        target.sort_spheres.clone_from(&source.sort_spheres);
        target.bounds = source.bounds;
        target.wave_filters.clone_from(&source.wave_filters);
        target.block_filters.clone_from(&source.block_filters);
        target.stats.clone_from(&source.stats);
    } else {
        for (target, source) in target.shadows.iter_mut().zip(&source.shadows) {
            target.programmable_colour_rate = source.programmable_colour_rate;
        }
    }
    target.shade.clone_from_source(&source.shade);
    target
        .camera_scroll_records
        .clone_from(&source.camera_scroll_records);
    // These operations carry posed normals and source parameters. The worker
    // prepares them with this picture's geometry; retaining the old list here
    // would leave camera-dependent alpha/UVs on the previous pose.
    if !shade_only {
        target.reflect_records.clone_from(&source.reflect_records);
    }
    if replanned {
        target.fresnel_ops.clone_from(&source.fresnel_ops);
        target.uv_shift_pairs.clone_from(&source.uv_shift_pairs);
    }
    Ok(replanned)
}

/// Take a prepared plan whose texture rows alone moved: its paint list is the
/// held one, so only the draws in a material group with a moved animation are
/// resolved again. An animated resolve retires binds only within its own
/// group, so every other draw keeps its bind. Returns whether any draw's
/// material changed; nothing is written when resolving fails.
fn rebind_prepared_textures(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    library: &mut MaterialLibrary,
    package: &ScenePackage<'_>,
    source_plan: &PackagePlan,
    target: &mut PackageBuild,
) -> io::Result<bool> {
    let owner = target
        .package_id
        .ok_or_else(|| other("uploaded package has no material identity"))?;
    let plan = target
        .plan
        .as_mut()
        .ok_or_else(|| other("uploaded package has no plan"))?;
    let group =
        |index: usize, item: &DrawItem, submission: &PlannedSubmission| -> io::Result<Option<_>> {
            let (true, Some(binding)) = (item.textured, item.texture) else {
                return Ok(None);
            };
            Ok(Some((
                submission.segment_index,
                animated_material_owner_key(item, index, submission.animation.as_ref())?,
                binding.reference,
                submission.address,
            )))
        };
    let mut moved = Vec::new();
    for (index, (item, (held, incoming))) in plan
        .items
        .iter()
        .zip(plan.submissions.iter().zip(&source_plan.submissions))
        .enumerate()
    {
        // Palette rows are part of the plan key, so they are the held ones.
        let same = held.animation == incoming.animation
            && held.segment_index == incoming.segment_index
            && held.address == incoming.address;
        if !same && let Some(group) = group(index, item, incoming)? {
            moved.push(group);
        }
    }
    let mut materials = Vec::new();
    if !moved.is_empty() {
        let segments = chain::segments(package.bytes, 65536)?;
        let mut entries = BTreeMap::new();
        let animated = source_plan
            .submissions
            .iter()
            .any(|submission| submission.animation.is_some());
        let mut resolve = |library: &mut MaterialLibrary| {
            for (index, (item, incoming)) in
                plan.items.iter().zip(&source_plan.submissions).enumerate()
            {
                if !group(index, item, incoming)?.is_some_and(|group| moved.contains(&group)) {
                    continue;
                }
                let material = resolve_submission_material(
                    device,
                    queue,
                    library,
                    package,
                    owner,
                    &segments,
                    &mut entries,
                    item,
                    index,
                    incoming,
                    incoming.address,
                )?;
                materials.push((index, material));
            }
            Ok(())
        };
        if animated {
            library.transaction(resolve)?;
        } else {
            resolve(library)?;
        }
    }
    for (held, incoming) in plan.submissions.iter_mut().zip(&source_plan.submissions) {
        if held.animation != incoming.animation {
            held.animation.clone_from(&incoming.animation);
        }
        held.segment_index = incoming.segment_index;
        held.address = incoming.address;
    }
    plan.texture_record_digest = source_plan.texture_record_digest;
    let mut changed = false;
    for (index, material) in materials {
        if let Some(submission) = plan.submissions.get_mut(index) {
            changed |= submission.material != material;
            submission.material = material;
        }
        if let Some(item) = target.items.get_mut(index) {
            item.material = material;
        }
    }
    Ok(changed)
}

/// One placement a rewrite touched, and how.
#[derive(Debug, Clone, Copy)]
struct ChangedPackage {
    index: usize,
    /// Its paint plan was rebuilt, so its items and triangles move with it.
    replanned: bool,
    /// It was written by [`shade_only_content`]: colour bytes only.
    shade_only: bool,
}

/// Where one package's content sits in the flat buffers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PackageOffsets {
    vertex_base: usize,
    item_base: usize,
    shadow_base: usize,
}

/// Everything a package's content build reads that is not the package itself.
struct ContentContext<'a> {
    options: SceneOptions,
    lights: Option<&'a materials::LightBindings>,

    fog_camera: Option<&'a GameCamera>,
    /// Vertices left in the scene's budget, shared across its packages.
    budget: usize,
    /// Whether the fog-gate diagnostic has already been stated.
    reported_fog_gate: bool,
    /// Attachments served from a kept pose-independent unpack, and
    /// attachments that had to be unpacked, over this call.
    unpack_hits: u64,
    unpack_misses: u64,
    /// `LYCORIS_REWRITE_PROBE`: print each package's phase timings. A
    /// measurement switch, off unless the variable is set, so a before/after
    /// pair comes out of one build.
    probe: bool,
    /// `LYCORIS_COLOUR_LANE=off`: write every changed placement whole, even one
    /// whose geometry half is unchanged.
    ///
    /// Enables a comparison between full and colour-only writes in one binary.
    /// Both paths produce the same picture bytes; only their upload work differs.
    colour_lane: bool,
}

impl<'a> ContentContext<'a> {
    fn new(options: SceneOptions, lights: Option<&'a materials::LightBindings>) -> Self {
        Self::for_picture(options, lights, None)
    }

    fn for_picture(
        options: SceneOptions,
        lights: Option<&'a materials::LightBindings>,
        fog_camera: Option<&'a GameCamera>,
    ) -> Self {
        Self {
            options,
            lights,
            fog_camera,
            budget: VERTEX_BUDGET,
            reported_fog_gate: false,
            unpack_hits: 0,
            unpack_misses: 0,
            probe: std::env::var_os("LYCORIS_REWRITE_PROBE").is_some(),
            colour_lane: !std::env::var_os("LYCORIS_COLOUR_LANE")
                .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("off")),
        }
    }
}

/// The flat buffers a scene draws from, concatenated from its packages.
struct Assembled {
    positions: Vec<[f32; 3]>,
    /// How many bytes [`scene_vertex_sources`] yields for the same inputs.
    vertex_len: usize,
    items: Vec<SceneItem>,
    list: PaintList,
    shadows: Vec<RetainedShadow>,
    sphere_centers: Vec<[f32; 3]>,
    offsets: Vec<PackageOffsets>,
    /// Where the tick's particle content landed. It is concatenated **last**, so
    /// a live count that changes between pictures moves no package's base.
    particle_offset: PackageOffsets,
    receivers: Vec<u32>,
    stats: SceneStats,
    index_capacity: usize,
    scene_box: Bounds,
    receiver_box: Option<Bounds>,
    center: [f32; 3],
    extent: f32,
}

/// One package-local item at a global vertex base.
fn rebase_item(item: &SceneItem, base: usize) -> io::Result<SceneItem> {
    let delta = u32::try_from(base).map_err(other)?;
    let mut triangles = Vec::new();
    triangles
        .try_reserve_exact(item.triangles.len())
        .map_err(other)?;
    for triangle in &item.triangles {
        let mut mapped = [0u32; 3];
        for (out, index) in mapped.iter_mut().zip(triangle) {
            *out = delta
                .checked_add(*index)
                .ok_or_else(|| other("scene index overflow"))?;
        }
        triangles.push(mapped);
    }
    Ok(SceneItem {
        node: item.node,
        key: item.key,
        material: item.material,
        tex1_1: item.tex1_1.clone(),
        sphere_map: item.sphere_map,
        multipass_target: item.multipass_target,
        shadow: item.shadow,
        vertex_base: item
            .vertex_base
            .checked_add(base)
            .ok_or_else(|| other("scene vertex base overflow"))?,
        vertex_count: item.vertex_count,
        triangles,
        bustup: item.bustup,
    })
}

fn merge_bounds(slot: &mut Option<Bounds>, bounds: Bounds) {
    let (minimum, maximum) = slot.get_or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
    for axis in 0..3 {
        minimum[axis] = minimum[axis].min(bounds.0[axis]);
        maximum[axis] = maximum[axis].max(bounds.1[axis]);
    }
}

fn completed_empty_scene(builds: &[PackageBuild], packages: &[ScenePackage<'_>]) -> bool {
    packages.len() == builds.len()
        && builds
            .iter()
            .all(|build| build.plan.as_ref().is_some_and(|plan| plan.empty))
}

/// `(whole scene, focus packages, receiver packages)`.
///
/// The focus box is `None` when no package declares one, which is the caller's
/// signal to fit the whole scene instead.
fn package_boxes(
    builds: &[PackageBuild],
    packages: &[ScenePackage<'_>],
) -> (Option<Bounds>, Option<Bounds>, Option<Bounds>) {
    let any_focus = packages.iter().any(|package| package.focus);
    let mut scene = None;
    let mut focus = None;
    let mut receiver = None;
    for (index, build) in builds.iter().enumerate() {
        let Some(bounds) = build.bounds else {
            continue;
        };
        merge_bounds(&mut scene, bounds);
        let Some(package) = packages.get(index) else {
            continue;
        };
        if package.focus {
            merge_bounds(&mut focus, bounds);
        }
        if package.receiver {
            merge_bounds(&mut receiver, bounds);
        }
    }
    (scene, if any_focus { focus } else { None }, receiver)
}

/// The inspection orbit's fitted centre and extent for one box.
fn fitted_view(bounds: Option<Bounds>) -> io::Result<([f32; 3], f32)> {
    let (minimum, maximum) = bounds.ok_or_else(|| other("scene produced no bounds"))?;
    let center = std::array::from_fn::<_, 3, _>(|axis| minimum[axis] * 0.5 + maximum[axis] * 0.5);
    let extent = (0..3)
        .map(|axis| maximum[axis] - minimum[axis])
        .fold(0.0f32, f32::max)
        .max(0.001);
    if !extent.is_finite() || !center.iter().all(|value| value.is_finite()) {
        return Err(other("scene bounds overflow"));
    }
    Ok((center, extent))
}

/// Concatenate every package's content into the flat buffers the pass draws
/// from, recording where each one landed.
fn assemble(
    builds: &[PackageBuild],
    packages: &[ScenePackage<'_>],
    particles: &ParticleBuild,
    projectors: &ProjectorBuild,
) -> io::Result<Assembled> {
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut items: Vec<SceneItem> = Vec::new();
    let mut list = PaintList::default();
    let mut shadows: Vec<RetainedShadow> = Vec::new();
    let mut sphere_centers: Vec<[f32; 3]> = Vec::new();
    let mut offsets: Vec<PackageOffsets> = Vec::new();
    let mut receivers: Vec<u32> = Vec::new();
    let mut stats = SceneStats::default();
    offsets.try_reserve_exact(builds.len()).map_err(other)?;
    for (index, build) in builds.iter().enumerate() {
        let offset = PackageOffsets {
            vertex_base: positions.len(),
            item_base: items.len(),
            shadow_base: shadows.len(),
        };
        offsets.push(offset);
        if let Some(package) = packages.get(index)
            && package.receiver
            && !receivers.contains(&package.model_index)
        {
            receivers.try_reserve(1).map_err(other)?;
            receivers.push(package.model_index);
        }
        positions
            .try_reserve(build.positions.len())
            .map_err(other)?;
        positions.extend_from_slice(&build.positions);
        items.try_reserve(build.items.len()).map_err(other)?;
        for item in &build.items {
            items.push(rebase_item(item, offset.vertex_base)?);
        }
        let paint = build.paint();
        list.items.try_reserve(paint.len()).map_err(other)?;
        list.items.extend(paint.iter().cloned());
        if let Some(items) = list.items.get_mut(offset.item_base..) {
            place_sort_spheres(build, items);
        }
        shadows.try_reserve(build.shadows.len()).map_err(other)?;
        for object in &build.shadows {
            let mut object = object.clone();
            for record in &mut object.records {
                *record = record
                    .checked_add(offset.item_base)
                    .ok_or_else(|| other("shadow material record index overflow"))?;
            }
            shadows.push(object);
        }
        sphere_centers
            .try_reserve(build.sphere_centers.len())
            .map_err(other)?;
        sphere_centers.extend_from_slice(&build.sphere_centers);
        stats.accumulate(&build.stats);
    }
    apply_receiver_overrides(&mut items, &offsets, &projectors.overrides)?;
    // The projector passes, after every package and before the particles. An
    // empty block appends nothing, so every offset is what it was without it.
    append_projector_passes(
        projectors,
        &mut positions,
        &mut items,
        &mut list,
        &mut stats,
    )?;
    // A scene whose valid packages currently submit nothing is also a clear
    // picture. Keep malformed/incomplete builds refused; only completed empty
    // plans qualify. This drops the previous frame's geometry while hidden.
    let clear_only = completed_empty_scene(builds, packages);
    if positions.is_empty() && !clear_only {
        return Err(other("scene package has no stored triangles"));
    }
    let mesh_index_capacity: usize = items.iter().map(|item| item.triangles.len() * 3).sum();
    if mesh_index_capacity == 0 && !clear_only {
        return Err(other("scene package has no submittable triangles"));
    }
    // The tick's particles go last, and their world-space quads are excluded
    // from the scene box on purpose: the inspection orbit is fitted to that box
    // and a fit that moved with the live count would make the framing a
    // function of the simulation rather than of the scene.
    let particle_offset = PackageOffsets {
        vertex_base: positions.len(),
        item_base: items.len(),
        shadow_base: shadows.len(),
    };
    append_particles(
        particles,
        particle_offset,
        &mut positions,
        &mut items,
        &mut list,
        &mut stats,
    )?;
    let vertex_len = scene_vertex_len(scene_vertex_sources(builds, projectors, particles))?;
    let index_capacity: usize = mesh_index_capacity + particles.index_capacity();
    let (scene, focus, receiver_box) = package_boxes(builds, packages);
    let scene_box = scene
        .or_else(|| clear_only.then_some(([0.0; 3], [0.0; 3])))
        .ok_or_else(|| other("scene produced no bounds"))?;
    // The camera fits the focus packages; the whole-scene and receiver boxes
    // are kept so a caller can say where the receivers are relative to what
    // is framed.
    // No geometry means no fitted camera. A neutral inspection extent keeps
    // camera housekeeping finite; no vertex, bounds proxy or draw is invented.
    let (center, extent) = if clear_only {
        ([0.0; 3], 1.0)
    } else {
        fitted_view(focus.or(scene))?
    };
    Ok(Assembled {
        positions,
        vertex_len,
        items,
        list,
        shadows,
        sphere_centers,
        offsets,
        particle_offset,
        receivers,
        stats,
        index_capacity,
        scene_box,
        receiver_box,
        center,
        extent,
    })
}

/// The scene's vertex bytes in assembly order: every package, then the
/// projector passes, then the particles, each block only when it appends
/// submissions.
fn scene_vertex_sources<'a>(
    builds: &'a [PackageBuild],
    projectors: &'a ProjectorBuild,
    particles: &'a ParticleBuild,
) -> impl Iterator<Item = &'a [u8]> + Clone + 'a {
    builds
        .iter()
        .map(|build| build.vertex_bytes.as_slice())
        .chain((!projectors.items.is_empty()).then_some(projectors.vertex_bytes.as_slice()))
        .chain((!particles.items.is_empty()).then_some(particles.vertex_bytes.as_slice()))
}

fn scene_vertex_len<'a>(sources: impl Iterator<Item = &'a [u8]>) -> io::Result<usize> {
    let mut total: usize = 0;
    for bytes in sources {
        total = total
            .checked_add(bytes.len())
            .ok_or_else(|| other("scene vertex length overflow"))?;
    }
    Ok(total)
}

/// Upload the scene's vertex bytes to the start of `buffer` straight from
/// their sources, returning their length.
fn write_scene_vertices<'a>(
    queue: &wgpu::Queue,
    buffer: &wgpu::Buffer,
    sources: impl Iterator<Item = &'a [u8]> + Clone,
) -> io::Result<usize> {
    let total = scene_vertex_len(sources.clone())?;
    let Some(size) = wgpu::BufferSize::new(u64::try_from(total).map_err(other)?) else {
        // An empty write is still validated against the buffer.
        queue.write_buffer(buffer, 0, &[]);
        return Ok(0);
    };
    // A dropped view uploads its whole staging range, so every check comes
    // before it exists and it is filled completely before it drops. A
    // refused view has already reported its error, as a refused write does.
    let Some(mut view) = queue.write_buffer_with(buffer, 0, size) else {
        return Ok(total);
    };
    let mut at = 0;
    for bytes in sources {
        let end = at + bytes.len();
        view.slice(at..end).copy_from_slice(bytes);
        at = end;
    }
    drop(view);
    Ok(total)
}

fn append_particles(
    particles: &ParticleBuild,
    offset: PackageOffsets,
    positions: &mut Vec<[f32; 3]>,
    items: &mut Vec<SceneItem>,
    list: &mut PaintList,
    stats: &mut SceneStats,
) -> io::Result<()> {
    stats.particle_engines = particles.engines;
    stats.particle_quads = particles.quads;
    stats.particle_partial_spheres = particles.partial_spheres;
    if particles.items.is_empty() {
        return Ok(());
    }
    if particles.paint.len() != particles.items.len() {
        return Err(other("particle submission and paint item counts differ"));
    }
    positions
        .try_reserve(particles.positions.len())
        .map_err(other)?;
    positions.extend_from_slice(&particles.positions);
    items.try_reserve(particles.items.len()).map_err(other)?;
    for item in &particles.items {
        items.push(rebase_item(item, offset.vertex_base)?);
    }
    list.items
        .try_reserve(particles.paint.len())
        .map_err(other)?;
    list.items.extend(particles.paint.iter().cloned());
    stats.items += particles.items.len();
    stats.triangles += particles.quads * 2;
    Ok(())
}

/// The projector passes of one picture: their own vertices, submissions and
/// paint items, held apart from every package's kept content so no
/// package range, plan or item index moves; and the binds lit receivers draw
/// their own records with this picture.
#[derive(Default)]
struct ProjectorBuild {
    positions: Vec<[f32; 3]>,
    vertex_bytes: Vec<u8>,
    items: Vec<SceneItem>,
    paint: Vec<DrawItem>,
    overrides: Vec<ReceiverOverride>,
}

impl ProjectorBuild {
    /// No pass and no override: the assembled packages draw as planned.
    fn is_empty(&self) -> bool {
        self.items.is_empty() && self.overrides.is_empty()
    }
}

/// One record of a lit receiver whose projector byte changed its addressing,
/// and the bind it draws with this picture instead of its plan's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReceiverOverride {
    package: usize,
    /// The record's index in its package's plan.
    local: usize,
    material: usize,
}

/// Where a package's item sits in the assembled items, `None` past its
/// package's range. `items_len` ends the last package's range.
fn assembled_index(
    items_len: usize,
    offsets: &[PackageOffsets],
    package: usize,
    local: usize,
) -> Option<usize> {
    let offset = offsets.get(package)?;
    let end = offsets
        .get(package.saturating_add(1))
        .map_or(items_len, |next| next.item_base);
    offset
        .item_base
        .checked_add(local)
        .filter(|&index| index < end)
}

/// Point each overridden record at its bind for this picture. `items` holds
/// the packages' items alone; an override naming no item of its package is an
/// error. A record without an override keeps its plan's bind.
fn apply_receiver_overrides(
    items: &mut [SceneItem],
    offsets: &[PackageOffsets],
    overrides: &[ReceiverOverride],
) -> io::Result<()> {
    for entry in overrides {
        let item = assembled_index(items.len(), offsets, entry.package, entry.local)
            .and_then(|index| items.get_mut(index))
            .ok_or_else(|| other("a receiver override names no assembled item"))?;
        item.material = entry.material;
    }
    Ok(())
}

/// The bind a package's item draws this picture: its assembled item's, which
/// a lit receiver's override may have replaced.
fn drawn_material(
    items: &[SceneItem],
    offsets: &[PackageOffsets],
    package: usize,
    local: usize,
) -> io::Result<usize> {
    assembled_index(items.len(), offsets, package, local)
        .and_then(|index| items.get(index))
        .map(|item| item.material)
        .ok_or_else(|| other("camera scroll has no assembled item"))
}

fn append_projector_passes(
    projectors: &ProjectorBuild,
    positions: &mut Vec<[f32; 3]>,
    items: &mut Vec<SceneItem>,
    list: &mut PaintList,
    stats: &mut SceneStats,
) -> io::Result<()> {
    if projectors.items.is_empty() {
        return Ok(());
    }
    if projectors.paint.len() != projectors.items.len() {
        return Err(other("projector submission and paint item counts differ"));
    }
    let base = positions.len();
    positions
        .try_reserve(projectors.positions.len())
        .map_err(other)?;
    positions.extend_from_slice(&projectors.positions);
    items.try_reserve(projectors.items.len()).map_err(other)?;
    for item in &projectors.items {
        items.push(rebase_item(item, base)?);
    }
    list.items
        .try_reserve(projectors.paint.len())
        .map_err(other)?;
    list.items.extend(projectors.paint.iter().cloned());
    stats.items += projectors.items.len();
    stats.second_passes += projectors.items.len();
    Ok(())
}

fn report_projector_fault(message: &str) {
    crate::fault_log::report(
        "picture.projector-pass",
        &format!("picture.projector-pass: {message}; projection left out"),
    );
}

fn report_receiver_address_fault(message: &str) {
    crate::fault_log::report(
        "picture.projector-address",
        &format!("picture.projector-address: {message}; the record keeps its plan's addressing"),
    );
}

/// One receiving record's inputs to the projector pass, read from its
/// kept package content.
struct ProjectorReceiverRecord<'a> {
    words: &'a [[u8; VERTEX_STRIDE_BYTES]],
    header_tag_upper: u32,
}

/// One receiving object of a package: its node, what its projector choice is
/// given (the node `+0x10` mask and the object's placed bounding sphere), and
/// its records' plan indices.
struct ReceivingObject {
    node: (usize, u32),
    mask: u32,
    sphere: [f32; 4],
    records: Vec<usize>,
}

/// One package's receiving objects, and the records whose packets run the
/// projection shader.
#[derive(Default)]
struct PackageReceivers<'a> {
    objects: Vec<ReceivingObject>,
    passes: Vec<(usize, ProjectorReceiverRecord<'a>)>,
}

/// The receiving objects of one package's plan, in the order of each object's
/// first record, each with its records in plan order. A record is `(local,
/// node, shadow, receives)`: every non-shadow record of a receiving segment
/// belongs to its node's object, second passes included. A shadow record takes
/// none here: a volume never takes a projector, and a projected shadow is drawn
/// per light outside the scene list.
fn group_receivers(
    records: impl Iterator<Item = (usize, Option<(usize, u32)>, bool, bool)>,
) -> Vec<((usize, u32), Vec<usize>)> {
    let mut objects: Vec<((usize, u32), Vec<usize>)> = Vec::new();
    let mut slots: BTreeMap<(usize, u32), usize> = BTreeMap::new();
    for (local, node, shadow, receives) in records {
        let Some(node) = node.filter(|_| receives && !shadow) else {
            continue;
        };
        let slot = *slots.entry(node).or_insert_with(|| {
            objects.push((node, Vec::new()));
            objects.len() - 1
        });
        if let Some((_, locals)) = objects.get_mut(slot) {
            locals.push(local);
        }
    }
    objects
}

/// The records of a lit receiver whose addressing the object's projector byte
/// changes, each with the addressing it draws with.
fn receiver_address_changes(
    byte: u8,
    planned: impl Iterator<Item = (usize, materials::AddressMode)>,
) -> Vec<(usize, materials::AddressMode)> {
    planned
        .filter_map(|(local, address)| {
            let drawn = address.with_projector(byte);
            (drawn != address).then_some((local, drawn))
        })
        .collect()
}

/// The vertex words of a projector pass: the receiving record's words with
/// the pass colour, the projector flag word and the (s, t, q) in the normal
/// lanes. Position and UV lanes are the record's own.
fn projector_pass_words(
    words: &[[u8; VERTEX_STRIDE_BYTES]],
    pass: &crate::projector_pass::ProjectorPass,
    flags: u32,
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(words.len() * VERTEX_STRIDE_BYTES);
    for (word, vertex) in words.iter().zip(&pass.vertices) {
        let mut out = *word;
        out[COLOUR_LANE_OFFSET..COLOUR_LANE_OFFSET + 4].copy_from_slice(&vertex.colour);
        out[24..28].copy_from_slice(&flags.to_le_bytes());
        for (slot, value) in out[28..40]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(vertex.stq)
        {
            *slot = value.to_le_bytes();
        }
        bytes.extend_from_slice(&out);
    }
    bytes
}

/// The flag word of a projector pass: the pass key's own flags, the record's
/// alpha-test, fog and framebuffer-alpha bits, and [`FLAG_PROJECTOR`].
fn projector_pass_flags(key: PipelineKey, record_flags: u32) -> u32 {
    key.shader_flags(AlphaTestPolicy::Off)
        | (record_flags & (FLAG_ALPHA_TEST | FLAG_FOGGED | FLAG_FRAMEBUFFER_ALPHA))
        | FLAG_PROJECTOR
}

/// The projector receivers of one package. A receiving object is the
/// non-shadow records of one node whose FPS header `+0x54` has bit 1; it
/// chooses a projector once per picture, with the node `+0x10` mask and its
/// placed bounding sphere. A pass record is a first-pass record of a receiving
/// object with the projector flag set in the FPS record at `+0x120`.
/// The first record's GIFtag upper word is the projector texture's source.
fn projector_receivers<'a>(
    package: &ScenePackage<'_>,
    build: &'a PackageBuild,
) -> PackageReceivers<'a> {
    let mut out = PackageReceivers::default();
    let Some(plan) = &build.plan else {
        return out;
    };
    let Ok(segments) = chain::segments(package.bytes, 65536) else {
        return out;
    };
    let receives: Vec<bool> = segments
        .iter()
        .map(|segment| {
            segment.magic == *b"FPS\0" && crate::projector_pass::receives_projection(segment)
        })
        .collect();
    if !receives.contains(&true) {
        return out;
    }
    let receiving = |local: usize| {
        plan.submissions
            .get(local)
            .and_then(|submission| receives.get(submission.segment_index))
            .is_some_and(|&flag| flag)
    };
    let trees: Vec<_> = segments
        .iter()
        .filter(|segment| segment.magic == *b"FSS\0")
        .map(|segment| lycoris_formats::ssf::parse(segment, 65536, 65536).ok())
        .collect();
    // Shadow records draw outside the scene list and take no projector here.
    let objects = group_receivers(
        plan.items
            .iter()
            .zip(&build.items)
            .enumerate()
            .map(|(local, (_, item))| (local, item.node, item.shadow, receiving(local))),
    );
    for (node, records) in objects {
        let Some(mask) = trees
            .get(node.0)
            .and_then(Option::as_ref)
            .and_then(|tree| tree.nodes.get(node.1 as usize))
            .and_then(|node| node.light_mask().ok())
        else {
            continue;
        };
        let Some(sphere) = records
            .iter()
            .find_map(|&local| build.sort_spheres.get(local).copied().flatten())
        else {
            continue;
        };
        out.objects.push(ReceivingObject {
            node,
            mask,
            sphere: [
                sphere.center[0],
                sphere.center[1],
                sphere.center[2],
                sphere.radius,
            ],
            records,
        });
    }
    for (local, (draw, item)) in plan.items.iter().zip(&build.items).enumerate() {
        if draw.second_pass || item.shadow || !receiving(local) {
            continue;
        }
        if !item
            .node
            .is_some_and(|node| out.objects.iter().any(|object| object.node == node))
        {
            continue;
        }
        let (Some(submission), Some(&(_, record_index))) =
            (plan.submissions.get(local), plan.sources.get(local))
        else {
            continue;
        };
        let Some(segment) = segments.get(submission.segment_index) else {
            continue;
        };
        let Ok(records) = fps::records(segment, 65536) else {
            report_projector_fault("a receiving mesh's FPS records do not read");
            continue;
        };
        let word = |record: usize, offset: usize| {
            records
                .get(record)
                .and_then(|record| record.offset.checked_add(offset))
                .and_then(|at| segment.data.get(at..at.checked_add(4)?))
                .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        };
        // Each packet enables the projector shader independently.
        if word(record_index, 0x120).is_none_or(|flag| flag == 0) {
            continue;
        }
        let Some(header_tag_upper) = word(0, 0xa4) else {
            report_projector_fault("a receiving mesh has no first record GIFtag");
            continue;
        };
        let begin = item.vertex_base * VERTEX_STRIDE_BYTES;
        let Some(words) = begin
            .checked_add(item.vertex_count * VERTEX_STRIDE_BYTES)
            .and_then(|end| build.vertex_bytes.get(begin..end))
        else {
            report_projector_fault("a receiving record's vertices are outside its package");
            continue;
        };
        out.passes.push((
            local,
            ProjectorReceiverRecord {
                words: words.as_chunks::<VERTEX_STRIDE_BYTES>().0,
                header_tag_upper,
            },
        ));
    }
    out
}

/// One projector pass's submission, paint item and vertex words, given the
/// pass and the material it samples. `None` when the record's triangles do
/// not index its own vertices.
#[allow(clippy::too_many_arguments)]
fn projector_pass_submission(
    draw: &DrawItem,
    item: &SceneItem,
    placed_sphere: Option<lycoris_render::paint::BoundingSphere>,
    receiver: &ProjectorReceiverRecord<'_>,
    pass: &crate::projector_pass::ProjectorPass,
    material: usize,
    multipass_target: Option<u8>,
    vertex_base: usize,
) -> Option<(SceneItem, DrawItem, Vec<u8>)> {
    let key = PipelineKey {
        blend: pass.state.blend,
        textured: true,
        hardware_alpha: pass.state.blend == BlendMode::Alpha && fast_alpha(),
        ..item.key
    };
    let record_flags = receiver.words.first().map_or(0, |word| {
        u32::from_le_bytes([word[24], word[25], word[26], word[27]])
    });
    let flags = projector_pass_flags(key, record_flags);
    let delta = u32::try_from(vertex_base).ok()?;
    let original = u32::try_from(item.vertex_base).ok()?;
    let triangles: Vec<[u32; 3]> = item
        .triangles
        .iter()
        .map(|triangle| {
            let mut mapped = [0u32; 3];
            for (out, index) in mapped.iter_mut().zip(triangle) {
                let local = index.checked_sub(original)?;
                if local as usize >= receiver.words.len() {
                    return None;
                }
                *out = local.checked_add(delta)?;
            }
            Some(mapped)
        })
        .collect::<Option<_>>()?;
    let submission = SceneItem {
        node: item.node,
        key,
        material,
        tex1_1: item.tex1_1.clone(),
        sphere_map: false,
        multipass_target,
        shadow: false,
        vertex_base,
        vertex_count: receiver.words.len(),
        triangles,
        bustup: item.bustup,
    };
    let mut paint = draw.clone();
    if placed_sphere.is_some() {
        paint.sphere = placed_sphere;
    }
    paint.blend = pass.state.blend;
    paint.textured = true;
    paint.second_pass = true;
    paint.uv_source = UvSource::Stored;
    paint.name = paint.name.map(|name| format!("{name}p"));
    Some((
        submission,
        paint,
        projector_pass_words(receiver.words, pass, flags),
    ))
}

/// The projector choice of every receiving object of the picture, the
/// projector texture processing and pass of each of its pass records, and the
/// binds its own records draw with under its CLAMP_1 byte. Every fault is
/// reported through `fault_log` and leaves that pass or bind out; this never
/// fails the picture.
#[allow(clippy::too_many_arguments)]
fn build_projector_passes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    library: &mut MaterialLibrary,
    presentation: &lycoris_engine::projector::ProjectorPresentation,
    memory: &mut crate::projector_pass::ReceiverMemory,
    builds: &[PackageBuild],
    packages: &[ScenePackage<'_>],
) -> ProjectorBuild {
    let mut out = ProjectorBuild::default();
    let mut presentation = presentation.clone();
    // The map is package 0 (`presentation::compose_scene`); its first FSS
    // tree is the one the projector nodes belong to.
    let owner = packages
        .first()
        .zip(builds.first())
        .and_then(|(package, build)| {
            let segments = chain::segments(package.bytes, 65536).ok()?;
            let tree_segment = segments.iter().find(|segment| segment.magic == *b"FSS\0")?;
            let tree = lycoris_formats::ssf::parse(tree_segment, 65536, 65536).ok()?;
            presentation
                .manager
                .projectors
                .iter()
                .all(|projector| {
                    tree.nodes
                        .get(projector.node)
                        .is_some_and(lycoris_formats::ssf::Node::is_projector)
                })
                .then_some((package.bytes, build.package_id?))
        });
    if owner.is_none() {
        report_projector_fault("the projectors' tree is not the first package's");
    }
    for (package_index, (package, build)) in packages.iter().zip(builds).enumerate() {
        let Some(plan) = &build.plan else {
            continue;
        };
        let receivers = projector_receivers(package, build);
        // The byte is the choice's, whether or not a pass is built from it.
        let mut choices = BTreeMap::new();
        for object in &receivers.objects {
            let (tree, node) = object.node;
            if let Some(choice) = crate::projector_pass::choose(
                &mut presentation,
                memory,
                (package_index * 65536 + tree, node),
                object.mask,
                object.sphere,
            ) {
                choices.insert(object.node, choice);
            }
        }
        for (local, receiver) in &receivers.passes {
            let local = *local;
            let (Some(draw), Some(item)) = (plan.items.get(local), build.items.get(local)) else {
                continue;
            };
            let Some(choice) = item.node.and_then(|node| choices.get(&node)) else {
                continue;
            };
            let points: Vec<[f32; 3]> = receiver
                .words
                .iter()
                .map(|word| std::array::from_fn(|axis| lane_f32(word, axis * 4)))
                .collect();
            let normals: Vec<[f32; 3]> = receiver
                .words
                .iter()
                .map(|word| std::array::from_fn(|axis| lane_f32(word, 28 + axis * 4)))
                .collect();
            let colours: Vec<[u8; 4]> = receiver
                .words
                .iter()
                .map(|word| std::array::from_fn(|lane| word[COLOUR_LANE_OFFSET + lane]))
                .collect();
            let pass = match crate::projector_pass::build_pass(
                choice,
                receiver.header_tag_upper,
                &points,
                &normals,
                &colours,
            ) {
                Ok(pass) => pass,
                Err(message) => {
                    report_projector_fault(&message);
                    continue;
                }
            };
            let Some(projector) = presentation.manager.projectors.get(pass.projector) else {
                continue;
            };
            let address = match pass.state.address {
                lycoris_render::projector_draw::ProjectionAddress::Clamp => {
                    materials::AddressMode::Clamp
                }
                lycoris_render::projector_draw::ProjectionAddress::Repeat => {
                    materials::AddressMode::Repeat
                }
            };
            let (material, multipass_target) = if projector.multipass_2c2 != 0 {
                match library.multipass_bind(u32::from(projector.multipass_2c2), address) {
                    Some(index) => (index, Some(projector.multipass_2c2)),
                    None => {
                        report_projector_fault(
                            "the projector's multipass texture is not registered",
                        );
                        continue;
                    }
                }
            } else {
                let Some((bytes, owner)) = owner else {
                    continue;
                };
                let Some(pointer) = projector.texture_pointer_260 else {
                    report_projector_fault("the projector has no texture the port can find");
                    continue;
                };
                match library.resolve_projector(
                    device,
                    queue,
                    bytes,
                    owner,
                    pointer,
                    projector.clut_offset_2c1,
                    address,
                ) {
                    Ok(index) => (index, None),
                    Err(error) => {
                        report_projector_fault(&format!(
                            "the projector texture does not decode: {error}"
                        ));
                        continue;
                    }
                }
            };
            let Some((submission, paint, bytes)) = projector_pass_submission(
                draw,
                item,
                build.sort_spheres.get(local).copied().flatten(),
                receiver,
                &pass,
                material,
                multipass_target,
                out.positions.len(),
            ) else {
                report_projector_fault("a receiving record's triangles are outside its vertices");
                continue;
            };
            out.positions.extend_from_slice(&points);
            out.vertex_bytes.extend_from_slice(&bytes);
            out.items.push(submission);
            out.paint.push(paint);
        }
        receiver_overrides(
            device,
            queue,
            library,
            package_index,
            package,
            build,
            &receivers.objects,
            &choices,
            &mut out.overrides,
        );
    }
    out
}

/// The binds one package's lit receivers draw their own records with: every
/// record whose addressing the object's byte changes, first and second passes
/// alike, is resolved again under the addressing it draws with. A fault keeps
/// the plan's bind for that record.
#[allow(clippy::too_many_arguments)]
fn receiver_overrides(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    library: &mut MaterialLibrary,
    package_index: usize,
    package: &ScenePackage<'_>,
    build: &PackageBuild,
    objects: &[ReceivingObject],
    choices: &BTreeMap<(usize, u32), crate::projector_pass::ObjectProjection>,
    out: &mut Vec<ReceiverOverride>,
) {
    let Some(plan) = &build.plan else {
        return;
    };
    let mut changes = Vec::new();
    for object in objects {
        let Some(choice) = choices.get(&object.node) else {
            continue;
        };
        let planned = object
            .records
            .iter()
            .filter_map(|&local| Some((local, plan.submissions.get(local)?.address)));
        changes.extend(receiver_address_changes(choice.block.address_796, planned));
    }
    if changes.is_empty() {
        return;
    }
    let Some(owner) = build.package_id else {
        report_receiver_address_fault("a receiving package has no material identity");
        return;
    };
    let segments = match chain::segments(package.bytes, 65536) {
        Ok(segments) => segments,
        Err(error) => {
            report_receiver_address_fault(&format!("a receiving package does not read: {error}"));
            return;
        }
    };
    let mut entries = BTreeMap::new();
    for (local, address) in changes {
        let (Some(draw), Some(submission), Some(item)) = (
            plan.items.get(local),
            plan.submissions.get(local),
            build.items.get(local),
        ) else {
            continue;
        };
        match resolve_submission_material(
            device,
            queue,
            library,
            package,
            owner,
            &segments,
            &mut entries,
            draw,
            local,
            submission,
            address,
        ) {
            // Bind 0 is an image that did not resolve; the plan's texture stands.
            Ok(0) if item.material != 0 => {
                report_receiver_address_fault(
                    "receiver texture has no bind under projector addressing",
                );
            }
            Ok(material) if material != item.material => {
                out.push(ReceiverOverride {
                    package: package_index,
                    local,
                    material,
                });
            }
            Ok(_) => {}
            Err(error) => {
                report_receiver_address_fault(&format!(
                    "a receiving record's texture does not resolve: {error}"
                ));
            }
        }
    }
}

fn lane_f32(word: &[u8; VERTEX_STRIDE_BYTES], at: usize) -> f32 {
    f32::from_le_bytes([word[at], word[at + 1], word[at + 2], word[at + 3]])
}

/// The flat buffers a splice writes into, borrowed field by field.
///
/// One struct rather than five parameters: they are always the same five and
/// always come from the same scene, and passing them apart invited a caller to
/// mix two scenes' buffers.
struct SceneBuffers<'a> {
    positions: &'a mut [[f32; 3]],
    items: &'a mut [SceneItem],
    list: &'a mut PaintList,
    shadows: &'a mut [RetainedShadow],
    centers: &'a mut [[f32; 3]],
}

fn place_sort_spheres(build: &PackageBuild, items: &mut [DrawItem]) {
    for (item, sphere) in items.iter_mut().zip(&build.sort_spheres) {
        if sphere.is_some() {
            item.sphere = *sphere;
        }
    }
}

/// Write one re-prepared package back over the range it already occupies.
///
/// Every length is checked against the kept range rather than assumed: a
/// caller that reached here with a package whose shape moved would otherwise
/// silently draw another package's vertices. `items` is skipped when the plan
/// was reused, because then the submissions and their triangles are unchanged
/// — only the vertices they index moved.
fn splice_package(
    build: &PackageBuild,
    offset: PackageOffsets,
    items_changed: bool,
    flat: SceneBuffers<'_>,
) -> io::Result<()> {
    let SceneBuffers {
        positions,
        items,
        list,
        shadows,
        centers,
    } = flat;
    let end = offset
        .vertex_base
        .checked_add(build.positions.len())
        .ok_or_else(|| other("rewritten vertex range overflows"))?;
    positions
        .get_mut(offset.vertex_base..end)
        .ok_or_else(|| other("rewritten positions do not fit their range"))?
        .copy_from_slice(&build.positions);
    if items_changed {
        let paint = build.paint();
        for (index, item) in build.items.iter().enumerate() {
            let at = offset
                .item_base
                .checked_add(index)
                .ok_or_else(|| other("rewritten item range overflows"))?;
            *items
                .get_mut(at)
                .ok_or_else(|| other("rewritten item does not fit its range"))? =
                rebase_item(item, offset.vertex_base)?;
            *list
                .items
                .get_mut(at)
                .ok_or_else(|| other("rewritten paint item does not fit its range"))? = paint
                .get(index)
                .ok_or_else(|| other("rewritten package has no paint item for a submission"))?
                .clone();
        }
    }
    if let Some(items) = list.items.get_mut(offset.item_base..) {
        let count = build.items.len().min(items.len());
        place_sort_spheres(build, &mut items[..count]);
    }
    for (index, shadow) in build.shadows.iter().enumerate() {
        let mut shadow = shadow.clone();
        for record in &mut shadow.records {
            *record = record
                .checked_add(offset.item_base)
                .ok_or_else(|| other("rewritten shadow record index overflow"))?;
        }
        let at = offset
            .shadow_base
            .checked_add(index)
            .ok_or_else(|| other("rewritten shadow range overflows"))?;
        *shadows
            .get_mut(at)
            .ok_or_else(|| other("rewritten shadow does not fit its range"))? = shadow;
        *centers
            .get_mut(at)
            .ok_or_else(|| other("rewritten shadow centre does not fit its range"))? = *build
            .sphere_centers
            .get(index)
            .ok_or_else(|| other("rewritten package has no centre for a shadow"))?;
    }
    Ok(())
}

/// Build one package's [`PackagePlan`]: everything about its submissions that
/// does not move when the placement does.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
fn build_plan(
    mut gpu: Option<(&wgpu::Device, &wgpu::Queue, &mut MaterialLibrary)>,
    package_id: Option<materials::PackageId>,
    package: &ScenePackage<'_>,
    segments: &[lycoris_formats::chain::Segment<'_>],
    instances: &[lycoris_assets::assembly::Instance<'_>],
    placement: Option<&LivePlacement<'_>>,
    options: SceneOptions,
    _fogged: bool,
    paint: u64,
    diagnostics: &mut Vec<String>,
) -> io::Result<PackagePlan> {
    let animated = !package.static_texture_comparison
        && (texture_record_digest(package.texture_modifiers) != 0
            || placement.is_some_and(|placement| !placement.pose.texture_writes().is_empty()));
    let mut staged_library = gpu
        .as_ref()
        .filter(|_| animated)
        .map(|(_, _, library)| (**library).clone());
    let mut staged_gpu = gpu.as_mut().map(|(device, queue, library)| {
        (*device, *queue, staged_library.as_mut().unwrap_or(library))
    });
    let bytes = package.bytes;
    let build_options = scene::BuildOptions {
        include_shadow: options.include_shadow,
        include_effects: options.include_effects,
        limits: content_limits(),
        model_index: package.model_index,
        specified_camera: package.model_camera_binding.map(|_| false),
        specified_camera_sets_bucket: package
            .model_camera_binding
            .is_none_or(lycoris_engine::session::ModelCameraBinding::sets_screen_bucket),
        ..Default::default()
    };
    let mut preparation = match placement {
        Some(placement) => {
            scene::build_package_posed(bytes, segments, &build_options, placement.pose)?
        }
        None => scene::build_package(bytes, segments, &build_options)?,
    };
    for diagnostic in &preparation.diagnostics {
        diagnostics.push(format!(
            "scene build: {} node {:?} record {:?}: {}",
            package.label, diagnostic.node_index, diagnostic.record_index, diagnostic.message
        ));
    }
    let hidden_at_spawn = preparation.hidden_at_spawn.len();
    for (node, name) in &preparation.hidden_at_spawn {
        diagnostics.push(format!(
            "{}: node {node} ({}) is hidden at spawn and is not submitted",
            package.label,
            name.as_deref().unwrap_or("unnamed")
        ));
    }
    let mut plan = PackagePlan {
        model_camera_binding: package.model_camera_binding,
        paint,
        renderer_constructor_flags_59d: package.renderer_constructor_flags_59d,
        constructor_persistence: map_constructor_persistence_flags(
            package.renderer_constructor_flags_59d,
            segments,
        )?,
        morph: package.palette_morph,
        morph_record_digest: palette_record_digest(package.node_palette_morphs),
        texture_record_digest: texture_record_digest(package.texture_modifiers),
        static_texture_comparison: package.static_texture_comparison,
        bustup_slot: package.bustup.map(|bustup| bustup.slot),
        items: Vec::new(),
        sources: Vec::new(),
        submissions: Vec::new(),
        tints: Vec::new(),
        hidden_at_spawn,
        hidden_by_script_items: 0,
        hidden_by_script_nodes: 0,
        empty: false,
    };
    let sources = if preparation.list.is_empty()
        && !segments.iter().any(|segment| segment.magic == *b"FSS\0")
    {
        standalone_items(
            segments,
            instances,
            &mut preparation.list,
            diagnostics,
            package.model_index,
        )?
    } else {
        join_items(segments, instances, &preparation.list)?
    };
    if preparation.list.is_empty() {
        // A package that assembles to nothing draws nothing in the game either;
        // it is a fact about that package, not a reason to refuse the scene the
        // other packages make. Named so the run report can say which one it was.
        plan.empty = true;
        diagnostics.push(format!(
            "scene build: {} produced no paint items ({} segments, {} instances, {} hidden at \
             spawn) and is not submitted",
            package.label,
            segments.len(),
            instances.len(),
            preparation.hidden_at_spawn.len()
        ));
        return Ok(plan);
    }

    let sources = if package.hidden_nodes.is_empty() {
        sources
    } else {
        let trees: Vec<usize> = segments
            .iter()
            .enumerate()
            .filter(|(_, segment)| segment.magic == *b"FSS\0")
            .map(|(index, _)| index)
            .collect();
        let identities: Vec<(Option<usize>, u32)> = preparation
            .list
            .items
            .iter()
            .zip(&sources)
            .map(|(item, &(instance_index, _))| {
                let tree = instances
                    .get(instance_index)
                    .and_then(|instance| instance.attachment)
                    .and_then(|source| {
                        trees.iter().position(|index| *index == source.tree_segment)
                    });
                (tree, item.node_index)
            })
            .collect();
        let mask = hidden_item_mask(&identities, package.hidden_nodes);
        let mut dropped_nodes: std::collections::BTreeSet<(usize, u32)> =
            std::collections::BTreeSet::new();
        let mut kept_items = Vec::new();
        let mut kept_sources = Vec::new();
        kept_items
            .try_reserve(preparation.list.items.len())
            .map_err(other)?;
        kept_sources.try_reserve(sources.len()).map_err(other)?;
        for ((item, &source), (&hidden, &(tree, node))) in preparation
            .list
            .items
            .iter()
            .zip(&sources)
            .zip(mask.iter().zip(&identities))
        {
            if hidden {
                plan.hidden_by_script_items += 1;
                if let Some(tree) = tree {
                    dropped_nodes.insert((tree, node));
                }
                continue;
            }
            kept_items.push(item.clone());
            kept_sources.push(source);
        }
        plan.hidden_by_script_nodes += dropped_nodes.len();
        for (tree, node) in &dropped_nodes {
            diagnostics.push(format!(
                "{}: tree {tree} node {node} is hidden by the slot-2 entry script's set bg visibility and is not submitted",
                package.label
            ));
        }
        if kept_items.is_empty() {
            plan.empty = true;
            return Ok(plan);
        }
        preparation.list.items = kept_items;
        kept_sources
    };
    // `LYCORIS_SCENE_HIDE=label[:node],...` leaves the named packages or nodes
    // out of the picture, so an on-screen mesh can be bisected from one build.
    // A measurement switch, never a policy.
    let sources = match std::env::var("LYCORIS_SCENE_HIDE") {
        Ok(hide) if !hide.is_empty() => {
            let hidden = |node: u32| {
                hide.split(',').any(|entry| match entry.rsplit_once(':') {
                    Some((label, wanted)) => label == package.label && wanted.parse() == Ok(node),
                    None => entry == package.label,
                })
            };
            let mut kept_items = Vec::new();
            let mut kept_sources = Vec::new();
            for (item, source) in preparation.list.items.iter().zip(sources) {
                if !hidden(item.node_index) {
                    kept_items.push(item.clone());
                    kept_sources.push(source);
                }
            }
            if kept_items.is_empty() {
                plan.empty = true;
                return Ok(plan);
            }
            preparation.list.items = kept_items;
            kept_sources
        }
        _ => sources,
    };

    plan.tints = materials::rgba_tints(segments, diagnostics)?;
    // Local texture lists are parsed once per FPS segment, not per record.
    let mut entry_cache: BTreeMap<usize, Vec<texture::Entry<'_>>> = BTreeMap::new();
    // Record offsets too, for the few records whose texture is FilterTexture.
    let mut record_offset_cache: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    // Attached FSS trees, parsed once, for the node half of CLAMP_1.
    let mut tree_cache: BTreeMap<usize, lycoris_formats::ssf::Tree<'_>> = BTreeMap::new();
    plan.submissions
        .try_reserve_exact(preparation.list.items.len())
        .map_err(other)?;
    for (index, (item, &(instance_index, record_index))) in
        preparation.list.items.iter().zip(&sources).enumerate()
    {
        let instance = instances
            .get(instance_index)
            .ok_or_else(|| other("paint item names no assembled instance"))?;
        let segment_index = instance.segment_index;
        let segment = segments
            .get(segment_index)
            .ok_or_else(|| other("assembled instance names no segment"))?;
        let prepared_mesh = instance
            .prepared
            .meshes
            .get(record_index)
            .ok_or_else(|| other("paint item names no prepared material owner"))?;
        let tex1_1 = match prepared_mesh.material {
            Some(material) => instance
                .prepared
                .materials
                .get(material)
                .ok_or_else(|| other("paint item names no effective material packet"))
                .and_then(|draw| blend::draw_tex1_1(draw, item.second_pass)),
            None => Ok(None),
        }
        .map_err(|error| error.to_string());
        let entries = match entry_cache.entry(segment_index) {
            std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(texture::entries(bytes, segment, 65536)?)
            }
        };
        let tree = match instance.attachment {
            Some(source) => match tree_cache.entry(source.tree_segment) {
                std::collections::btree_map::Entry::Occupied(slot) => Some(&*slot.into_mut()),
                std::collections::btree_map::Entry::Vacant(slot) => {
                    let tree_segment = segments
                        .get(source.tree_segment)
                        .ok_or_else(|| other("instance attachment names no FSS segment"))?;
                    Some(&*slot.insert(lycoris_formats::ssf::parse(tree_segment, 65536, 65536)?))
                }
            },
            None => None,
        };
        let node = instance
            .attachment
            .and_then(|source| tree.and_then(|tree| tree.nodes.get(source.node)));
        let address = materials::address_mode(segment, node);
        let multipass_target = item
            .texture
            .map(|binding| materials::multipass_reference(entries, binding.reference))
            .transpose()?
            .flatten()
            .and_then(|index| {
                u8::try_from(index)
                    .ok()
                    .filter(|index| (1..=32).contains(index))
            });
        let mesh = instance.attachment.and_then(|source| {
            segments.get(source.tree_segment).map(|tree| {
                lycoris_engine::animation_colour::ColourObjectId {
                    tree_offset: tree.offset,
                    node: source.node,
                }
            })
        });
        let animation = submission_animation(
            package, segments, segment, entries, instance, item, mesh, placement,
        )?;
        let mut palette_records =
            mesh_palette_records(package.node_palette_morphs, mesh, segment.offset);
        if let Some(placement) = placement
            && instance.attachment.is_some_and(|attachment| {
                segments
                    .get(attachment.tree_segment)
                    .is_some_and(|tree| placement.pose.applies_to(tree.offset))
            })
        {
            append_direct_palette_records(
                &mut palette_records,
                lycoris_render::map_material::palette_records(
                    bytes,
                    segment,
                    entries,
                    item.node_index as usize,
                    placement.pose.palette_writes(),
                )?,
            );
        }
        let material = match (item.textured, item.texture, staged_gpu.as_mut()) {
            (true, Some(binding), Some((device, queue, library))) => {
                let request = materials::SlotRequest {
                    package: package_id
                        .ok_or_else(|| other("GPU content has no material identity"))?,
                    segment_index,
                    segment,
                    entries,
                    slot: usize::from(item.second_pass),
                    reference: binding.reference,
                    address,
                    palette_morph: package.palette_morph,
                    palette_records: &palette_records,
                };
                library.resolve_animated(
                    device,
                    queue,
                    bytes,
                    request,
                    package.prepared_materials,
                    animated_material_owner_key(item, index, animation.as_ref())?,
                    animation.as_ref(),
                )?
            }
            _ => 0,
        };
        // A textured record whose header bound no draw record has no reference
        // at all to resolve; it is drawn on the untextured 0..255 scale and
        // named here so the count is never invisible.
        let textured = item.textured && item.texture.is_some();
        if item.textured && item.texture.is_none() {
            diagnostics.push(format!(
                "node {} record {}: PRIM.TME set with no bound draw record; drawn untextured",
                item.node_index, item.record_index
            ));
        }
        // The texture search resolves the FilterTexture name to the filter
        // texture's own texture: the frame as painted before bucket 8. The
        // screen-UV shader (selector 40) samples it at the vertex's own
        // projected position, so the texel is that capture's pixel under the
        // fragment.
        let screen_capture = textured
            && !item.second_pass
            && item.texture.is_some_and(|binding| {
                materials::filter_texture_reference(entries, binding.reference)
            })
            && {
                let offsets = match record_offset_cache.entry(segment_index) {
                    std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
                    std::collections::btree_map::Entry::Vacant(slot) => slot.insert(
                        fps::records(segment, 65536)?
                            .iter()
                            .map(|record| record.offset)
                            .collect(),
                    ),
                };
                let offset = *offsets
                    .get(record_index)
                    .ok_or_else(|| other("paint item names no FPS record"))?;
                lycoris_render::uv_shift::record_uses_screen_uv(segment.data, offset)?
            };
        let mut key = PipelineKey::from_item(item, options.backface);
        key.textured = textured;
        // Node flag 0x400 sets the object's destination-alpha mode to 2, which
        // becomes DATE=1, DATM=1 for every record of the packet, second passes
        // included. Shadow records take their mode from their own shadow
        // object instead (projected: node `+0x90`).
        key.destination_alpha = !item.shadow && node_destination_alpha_test(node);
        // A DATE record reads the destination alpha byte: it stays exact.
        key.hardware_alpha &= !key.destination_alpha;
        let flags = submission_shader_flags(key, options.alpha_test, item.uv_source.sphere_map())
            | if screen_capture {
                FLAG_SCREEN_CAPTURE
            } else {
                0
            }
            | framebuffer_alpha_flag(
                object_persistence_flags(
                    placement,
                    attachment_pose_node(placement, instance.attachment, segments),
                )
                .or_else(|| {
                    instance.attachment.and_then(|source| {
                        plan.constructor_persistence
                            .get(&(source.tree_segment, source.node))
                            .copied()
                    })
                }),
            );
        plan.submissions.push(PlannedSubmission {
            segment_index,
            mesh,
            material,
            address,
            tex1_1,
            multipass_target,
            animation,
            palette: palette_records,
            key,
            flags,
            tint: plan
                .tints
                .iter()
                .position(|tint| tint.mesh_segment == segment_index),
        });
    }
    plan.items = std::mem::take(&mut preparation.list.items);
    plan.sources = sources;
    // `LYCORIS_SCENE_PACKAGE_PROBE` names every package a picture prepares and
    // its paint items, so a mesh seen on screen can be traced to its node.
    if std::env::var_os("LYCORIS_SCENE_PACKAGE_PROBE").is_some() {
        for item in &plan.items {
            eprintln!(
                "SCENEPACKAGE {} model {} node {} {:?} record {} bucket {} blend {:?} screen_locked {} triangles {} zmsk {:?} two_sided {} inherits {}",
                package.label,
                item.model_index,
                item.node_index,
                item.name,
                item.record_index,
                item.bucket,
                item.blend,
                item.screen_locked,
                item.triangles,
                item.zmsk,
                item.two_sided,
                item.inherits_state
            );
        }
    }
    if let (Some((_, _, library)), Some(staged)) = (gpu, staged_library) {
        *library = staged;
    }
    Ok(plan)
}

/// The texture animation one planned record draws with: its live texture
/// rows and attached camera scrolls, else the pose's own texture writes.
#[allow(clippy::too_many_arguments)]
fn submission_animation(
    package: &ScenePackage<'_>,
    segments: &[lycoris_formats::chain::Segment<'_>],
    segment: &lycoris_formats::chain::Segment<'_>,
    entries: &[texture::Entry<'_>],
    instance: &lycoris_assets::assembly::Instance<'_>,
    item: &DrawItem,
    mesh: Option<lycoris_engine::animation_colour::ColourObjectId>,
    placement: Option<&LivePlacement<'_>>,
) -> io::Result<Option<lycoris_render::map_material::AnimatedBinding>> {
    if package.static_texture_comparison {
        return Ok(None);
    }
    let Some(binding) = item.texture else {
        return Ok(None);
    };
    let mut live_texture = mesh_texture_records(package.texture_modifiers, mesh, segment.offset);
    // The texture tag runs for attached camera scrolls even when no SAF or script
    // has written their constructor-zero counters. Retain their exact FPS
    // record address so duplicate slots still bind independently.
    for record in texture_order::scroll_records(segment, 65536)?
        .into_iter()
        .filter(|record| record.mode == 2 && record.slot as u32 == binding.reference[0])
    {
        if !live_texture.iter().any(|row| row.offset == record.offset) {
            live_texture.push(lycoris_render::map_material::LiveTextureRecord {
                offset: record.offset,
                value: lycoris_render::map_material::LiveTextureValue::Scroll([0; 2]),
            });
        }
    }
    live_texture.sort_by_key(|row| row.offset);
    if !live_texture.is_empty() {
        return lycoris_render::map_material::binding_live(
            package.bytes,
            segment,
            entries,
            binding.reference[0],
            &live_texture,
        );
    }
    match placement {
        Some(placement)
            if instance.attachment.is_some_and(|attachment| {
                segments
                    .get(attachment.tree_segment)
                    .is_some_and(|tree| placement.pose.applies_to(tree.offset))
            }) =>
        {
            lycoris_render::map_material::binding(
                package.bytes,
                segment,
                entries,
                item.node_index as usize,
                binding.reference[0],
                placement.pose.texture_writes(),
            )
        }
        _ => Ok(None),
    }
}

/// Bring a plan up to new texture rows when nothing else in its key moved:
/// only each submission's animation, and with a GPU its material, follow the
/// rows, so the paint list and its pipeline states are kept.
fn rebind_plan_textures<'data>(
    gpu: Option<(&wgpu::Device, &wgpu::Queue, &mut MaterialLibrary)>,
    package_id: Option<materials::PackageId>,
    package: &ScenePackage<'data>,
    segments: &[chain::Segment<'data>],
    instances: &[lycoris_assets::assembly::Instance<'_>],
    placement: Option<&LivePlacement<'_>>,
    plan: &mut PackagePlan,
) -> io::Result<()> {
    let mut entries: BTreeMap<usize, Vec<texture::Entry<'data>>> = BTreeMap::new();
    let mut animations = Vec::new();
    animations
        .try_reserve_exact(plan.submissions.len())
        .map_err(other)?;
    for ((item, &(instance_index, _)), submission) in
        plan.items.iter().zip(&plan.sources).zip(&plan.submissions)
    {
        let instance = instances
            .get(instance_index)
            .ok_or_else(|| other("paint item names no assembled instance"))?;
        let segment = segments
            .get(submission.segment_index)
            .ok_or_else(|| other("assembled instance names no segment"))?;
        let entries = match entries.entry(submission.segment_index) {
            std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(texture::entries(package.bytes, segment, 65536)?)
            }
        };
        animations.push(submission_animation(
            package,
            segments,
            segment,
            entries,
            instance,
            item,
            submission.mesh,
            placement,
        )?);
    }
    let mut submissions = plan.submissions.clone();
    for (submission, animation) in submissions.iter_mut().zip(animations) {
        submission.animation = animation;
    }
    if let Some((device, queue, library)) = gpu {
        let owner = package_id.ok_or_else(|| other("GPU content has no material identity"))?;
        let animated = submissions
            .iter()
            .any(|submission| submission.animation.is_some());
        let mut resolve = |library: &mut MaterialLibrary| {
            for (index, (item, submission)) in plan.items.iter().zip(&mut submissions).enumerate() {
                submission.material = resolve_submission_material(
                    device,
                    queue,
                    library,
                    package,
                    owner,
                    segments,
                    &mut entries,
                    item,
                    index,
                    submission,
                    submission.address,
                )?;
            }
            Ok(())
        };
        if animated {
            library.transaction(resolve)?;
        } else {
            resolve(library)?;
        }
    }
    plan.submissions = submissions;
    plan.texture_record_digest = texture_record_digest(package.texture_modifiers);
    Ok(())
}

#[must_use]
fn clone_light_mask(bustup: bool, authored: u32) -> u32 {
    if bustup { 0 } else { authored }
}

fn bustup_light_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LYCORIS_BUSTUP_LIGHT").is_some_and(|v| v == "off"))
}

fn measured_map_billboard_probe(package: &ScenePackage<'_>) -> Option<(usize, [f32; 4])> {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let enabled = *ENABLED.get_or_init(|| {
        std::env::var_os("LYCORIS_MAP_BILLBOARD_PROBE").is_some_and(|value| value == "207:271")
    });
    let disk = package.label.split('/').next()?.parse::<u32>().ok()?;
    (enabled && disk == 207).then_some((
        271,
        [-0.052_411_918, -0.547_763_6, 0.037_116_49, 0.834_164_5],
    ))
}

/// The record, vertex and triangle ceilings every content build reads.
fn content_limits() -> model::Limits {
    model::Limits {
        records: 65536,
        vertices: 4 * 1024 * 1024,
        triangles: 4 * 1024 * 1024,
    }
}

/// Prepare one package's world-space geometry, shading and shadow casters into
/// `build`, reusing everything about it that has not moved.
///
/// This is the whole of what a per-tick content rewrite re-runs, and the whole
/// of what a scene build runs per package: the two paths cannot disagree,
/// because there is one of them. Nothing here creates a pipeline, a shader
/// module or a material library.
///
/// Returns whether the **submissions** changed — whether the plan had to be
/// rebuilt. `false` means the paint list, its triangles and its pipeline states
/// are exactly what they were and only the vertices they index moved, which is
/// the ordinary per-tick case and the one the caller's splice can skip work for.
fn prepare_package_content(
    gpu: Option<(&wgpu::Device, &wgpu::Queue, &mut MaterialLibrary)>,
    package: &ScenePackage<'_>,
    placement: Option<&LivePlacement<'_>>,
    context: &mut ContentContext<'_>,
    diagnostics: &mut Vec<String>,
    build: &mut PackageBuild,
) -> io::Result<bool> {
    let scene_lights = context.lights;
    #[cfg(feature = "step2-debug")]
    {
        context.lights = crate::debug_free_camera::lighting(package.model_index, scene_lights);
    }
    let result =
        prepare_package_content_inner(gpu, package, placement, context, diagnostics, build);
    // Restore on both success and decoder failure, before another package can
    // reuse this context. The marker's fallback must never shade its peers.
    context.lights = scene_lights;
    result
}

#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
fn prepare_package_content_inner(
    mut gpu: Option<(&wgpu::Device, &wgpu::Queue, &mut MaterialLibrary)>,
    package: &ScenePackage<'_>,
    placement: Option<&LivePlacement<'_>>,
    context: &mut ContentContext<'_>,
    diagnostics: &mut Vec<String>,
    build: &mut PackageBuild,
) -> io::Result<bool> {
    let started = std::time::Instant::now();
    let limits = content_limits();
    let options = context.options;
    let bytes = package.bytes;
    build.positions.clear();
    build.vertex_bytes.clear();
    build.reflect_records.clear();
    build.camera_scroll_records.clear();
    build.shadows.clear();
    build.sphere_centers.clear();
    build.sort_spheres.clear();
    // A full write reproduces every one of these; until it has, the build
    // cannot serve a colour-lane-only rewrite and says so. Whether the scene
    // has a light manager at all is recorded here rather than in the vertex
    // stage, because a package that submits nothing never reaches that stage
    // and would otherwise report a manager it did have as one it did not.
    build.shade.clear();
    build.shade.lit_scene = context.lights.is_some();
    build.bustup = package.bustup;
    build.bustup_node = None;

    let scene_lights = context.lights;
    if package.bustup.is_some() && bustup_light_disabled() {
        context.lights = None;
    }
    build.stats = SceneStats::default();
    build.bounds = None;
    let segments = chain::segments(bytes, 65536)?;
    let root = match placement {
        Some(placement) => placement.root,
        None => lycoris_assets::transform::translated_root(package.position)?,
    };
    let stored_probe_pose = lycoris_render::pose::ScenePose::stored();
    let measured_probe_pose = measured_map_billboard_probe(package)
        .map(|(node_index, rotation)| {
            let source = placement.map_or(&stored_probe_pose, |placement| placement.pose);
            let tree_segment = segments
                .iter()
                .find(|segment| {
                    segment.magic == *b"FSS\0" && source.applies_to(segment.offset)
                })
                .ok_or_else(|| other("measured billboard probe has no matching FSS tree"))?;
            let tree = lycoris_formats::ssf::parse(tree_segment, 65536, 65536)?;
            let node = tree
                .nodes
                .get(node_index)
                .ok_or_else(|| other("measured billboard probe node is outside the FSS tree"))?;
            let name = node
                .name
                .unwrap_or_default()
                .split(|byte| *byte == 0)
                .next()
                .unwrap_or_default();
            if name != b"WLD_moon01" || node.attributes()? != 0x34 {
                return Err(other(
                    "measured billboard probe selector does not identify WLD_moon01 attrs 0x34",
                ));
            }
            diagnostics.push(format!(
                "{}: LYCORIS_MAP_BILLBOARD_PROBE=207:271 applies the measured object rotation {:?} to FSS node {} ({}) for a transform-only diagnostic",
                package.label,
                rotation,
                node_index,
                String::from_utf8_lossy(name),
            ));
            source.with_measured_node_rotation(
                tree_segment.offset,
                tree.nodes.len(),
                node_index,
                rotation,
            )
        })
        .transpose()?;
    let measured_probe_placement = measured_probe_pose.as_ref().map(|pose| LivePlacement {
        root,
        pose,
        page: placement.map_or(0, |placement| placement.page),
        colour_page: placement.map_or(0, |placement| placement.colour_page),
        node_colour_rates: placement.map_or(&[], |placement| placement.node_colour_rates),
        shadow_colour_rate: placement.map_or(package.colour_rate, |placement| {
            placement.shadow_colour_rate
        }),
    });
    let placement = measured_probe_placement.as_ref().or(placement);

    let wave_filters = if segments.iter().any(|segment| segment.magic == *b"LFVW") {
        let authored_pose = lycoris_render::pose::ScenePose::stored();
        let instances = lycoris_render::wave_filter::instances_posed(
            bytes,
            placement.map_or(&authored_pose, |placement| placement.pose),
            root,
        )?;
        instances
            .into_iter()
            .filter(|instance| {
                let tree = segments
                    .iter()
                    .filter(|segment| segment.magic == *b"FSS\0")
                    .position(|segment| segment.offset == instance.tree_offset);

                !tree.is_some_and(|tree| {
                    package.hidden_nodes.contains(&(tree, instance.node as u32))
                })
            })
            .map(|instance| {
                let mesh = instance.filter.mesh()?;
                Ok(crate::wave_filter_pass::PreparedFilter { instance, mesh })
            })
            .collect::<io::Result<Vec<_>>>()?
    } else {
        Vec::new()
    };

    let block_filters = if segments.iter().any(|segment| segment.magic == *b"LFLB") {
        let authored_pose = lycoris_render::pose::ScenePose::stored();
        let instances = lycoris_render::block_filter::instances_posed(
            bytes,
            placement.map_or(&authored_pose, |placement| placement.pose),
            root,
        )?;
        instances
            .into_iter()
            .filter(|instance| {
                let tree = segments
                    .iter()
                    .filter(|segment| segment.magic == *b"FSS\0")
                    .position(|segment| segment.offset == instance.tree_offset);
                !tree.is_some_and(|tree| {
                    package.hidden_nodes.contains(&(tree, instance.node as u32))
                })
            })
            .map(|instance| {
                let mesh = instance.filter.mesh()?;
                Ok(crate::wave_filter_pass::PreparedBlockFilter { instance, mesh })
            })
            .collect::<io::Result<Vec<_>>>()?
    } else {
        Vec::new()
    };

    let scale_flags = match options.scale_flags {
        lycoris_render::map_scene::ScaleFlagPolicy::ForceInherit => {
            lycoris_assets::transform::ScaleFlagMode::ForceInherit
        }
        lycoris_render::map_scene::ScaleFlagPolicy::Archive => {
            lycoris_render::map_scene::package_scale_flag_mode(
                &segments,
                &lycoris_render::map_scene::MapSceneLimits::default(),
            )?
        }
    };
    if matches!(
        scale_flags,
        lycoris_assets::transform::ScaleFlagMode::Authored
    ) {
        build.stats.authored_scale_flag_packages += 1;
    }

    // A character's fog bit is set after its tree is created, from the attach
    // flags, so it replaces whatever the package's own fog record chose: on
    // for attached characters and their clones, off for talk bust-up clones.
    let attached_fog = if package.bustup.is_some() {
        Some(false)
    } else {
        package.model_camera_binding.map(|_| true)
    };
    let package_fog = match attached_fog {
        Some(enabled) => enabled,
        None => match lycoris_render::fog::package_enables_fog(&segments, 65536, 65536)? {
            Some(enabled) => enabled,
            None => {
                if options.fog.is_some_and(|fog| fog.enabled) {
                    diagnostics.push(format!(
                    "{}: no FSS opcode-4 record and no character attach set its fog bit; it is kept on",
                    package.label
                ));
                }
                true
            }
        },
    };
    let package_fogged = match options.fog {
        None => false,
        Some(fog) if !fog.enabled || !package_fog => false,
        Some(_) => true,
    };
    if package_fogged {
        build.stats.fogged_packages += 1;
    }
    let posed = std::time::Instant::now();
    let (unpack_hits, unpack_misses) = (build.unpack.hits(), build.unpack.misses());
    let instances = match placement {
        // Stage one is kept: `PackageUnpack` answers the VIF unpack of each
        // attached `FPS` from the bytes it already decoded, and stage two — the
        // posed hierarchy, the physique palette, the skinning and the
        // per-vertex world transform — runs over it exactly as it always did.
        Some(placement) => lycoris_render::pose::prepare_posed_geometry_retained(
            &segments,
            root,
            scale_flags,
            limits,
            placement.pose,
            &mut build.unpack,
        )?,
        // A package with no live placement is prepared once, at build, and its
        // `ContentKey` never moves; there is nothing for a cache to serve.
        None => lycoris_assets::assembly::prepare(&segments, root, scale_flags, limits)?,
    };
    context.unpack_hits = context
        .unpack_hits
        .saturating_add(build.unpack.hits().saturating_sub(unpack_hits));
    context.unpack_misses = context
        .unpack_misses
        .saturating_add(build.unpack.misses().saturating_sub(unpack_misses));
    // The plan is keyed by branch outcomes a paint list depends on, so a tick
    // that only moves geometry or changes vertex-colour values keeps it: no
    // `build_package_posed`, `join_items` or material resolution. The vertex
    // writer below still evaluates every live colour value.
    let paint = placement
        .map(|placement| placement.pose.paint_identity_with_visibility(&segments))
        .transpose()?
        .unwrap_or(0);
    let planned = std::time::Instant::now();

    let texture_digest = texture_record_digest(package.texture_modifiers);
    let (kept, texture_kept) = build.plan.as_ref().map_or((false, false), |plan| {
        let kept = plan.model_camera_binding == package.model_camera_binding
            && plan.paint == paint
            && plan.renderer_constructor_flags_59d == package.renderer_constructor_flags_59d
            && plan.morph == package.palette_morph
            && plan.morph_record_digest == palette_record_digest(package.node_palette_morphs)
            && plan.static_texture_comparison == package.static_texture_comparison
            && plan.bustup_slot == package.bustup.map(|bustup| bustup.slot);
        (kept, plan.texture_record_digest == texture_digest)
    });
    let replanned = !(kept && texture_kept);
    if replanned {
        build.items.clear();
        // New texture rows alone move only the submissions' animations and
        // materials; the rest of the plan is a function of the other keys.
        // The submissions still changed, so everything after this treats the
        // package as replanned.
        let rebound = match build.plan.as_mut() {
            Some(plan) if kept => {
                rebind_plan_textures(
                    gpu.take(),
                    build.package_id,
                    package,
                    &segments,
                    &instances,
                    placement,
                    plan,
                )?;
                true
            }
            _ => false,
        };
        if !rebound {
            build.plan = Some(build_plan(
                gpu.take(),
                build.package_id,
                package,
                &segments,
                &instances,
                placement,
                options,
                package_fogged,
                paint,
                diagnostics,
            )?);
        }
    }
    // The plan and the kept stored colours are moved out of the build for
    // the shading stage, which borrows the rest of it mutably, and are put back
    // on every exit — including a failing one, so a refused rewrite leaves the
    // kept content exactly as it found it.
    let plan = build
        .plan
        .take()
        .ok_or_else(|| other("package content has no plan"))?;
    build.stats.hidden_at_spawn += plan.hidden_at_spawn;
    build.stats.hidden_by_script_items += plan.hidden_by_script_items;
    build.stats.hidden_by_script_nodes += plan.hidden_by_script_nodes;
    if plan.empty {
        build.stats.empty_packages += 1;
        build.items.clear();
        build.colours.clear();
        // An empty package writes nothing and has nothing to re-shade, which a
        // colour-lane rewrite reproduces exactly by doing nothing.
        build.shade.complete = true;
        build.plan = Some(plan);
        build.wave_filters = wave_filters;
        build.block_filters = block_filters;
        context.lights = scene_lights;
        return Ok(replanned);
    }

    // Stage two: everything that *is* a function of the pose and the placement
    // — the posed node matrices, this object's LIGHTSTATE, the shading and the
    // vertex bytes. It borrows the build mutably, which is why the plan is out
    // of it.
    let staged = write_posed_content(
        &PosedStage {
            plan: &plan,
            instances: &instances,
            segments: &segments,
            package,
            placement,
            root,
            scale_flags,
            package_fogged,
            replanned,
        },
        context,
        diagnostics,
        build,
    );
    build.plan = Some(plan);
    let shaded = staged?;
    // The instances are finished with: their geometry buffers go back to the
    // kept unpack, which refills them from the kept records next tick
    // instead of allocating.
    if placement.is_some() {
        build.unpack.recycle(instances);
    }
    let plan = build
        .plan
        .as_ref()
        .ok_or_else(|| other("package content has no plan"))?;
    if build.items.len() != plan.items.len() {
        return Err(other("package submission and paint plan lengths differ"));
    }
    // The full write has now filled every kept shade input for this plan,
    // so a later picture whose geometry half is unchanged may patch the colour
    // lane instead of repeating all of the above.
    build.shade.complete = build.shade.shaded.len() == plan.items.len()
        && build.shade.pose_nodes.len() == plan.items.len()
        && build.shade.instances.len() == plan.items.len()
        && build.shade.stored.len() == build.positions.len()
        && build.shade.normals.len() == build.positions.len();
    if context.probe {
        let finished = std::time::Instant::now();
        eprintln!(
            "REWRITEPROBE {} header {:.3} prepare_posed {:.3} plan+lighting {:.3} \
             vertices {:.3} total {:.3} replanned {replanned} unpack_hit {} unpack_miss {}",
            package.label,
            (posed - started).as_secs_f64() * 1000.0,
            (planned - posed).as_secs_f64() * 1000.0,
            (shaded - planned).as_secs_f64() * 1000.0,
            (finished - shaded).as_secs_f64() * 1000.0,
            (finished - started).as_secs_f64() * 1000.0,
            build.unpack.hits().saturating_sub(unpack_hits),
            build.unpack.misses().saturating_sub(unpack_misses),
        );
    }
    build.wave_filters = wave_filters;
    build.block_filters = block_filters;
    context.lights = scene_lights;
    Ok(replanned)
}

fn object_colour_rate(
    placement: Option<&LivePlacement<'_>>,
    ordinal: Option<u32>,
    fallback: [f32; 4],
) -> [f32; 4] {
    placement
        .and_then(|placement| {
            let ordinal = ordinal?;
            placement
                .node_colour_rates
                .iter()
                .find(|rate| rate.node == ordinal)
                .map(|rate| rate.value)
        })
        .unwrap_or(fallback)
}

/// A shadow object's programmable rate, each slot taken once. The auto-rate
/// manager's handler walk admits shadow objects, so a character's fade fades
/// its shadow with it. A posed node already holds the actor's or its own named
/// alpha, which is not applied again, and a named object rate replaces the
/// actor rate for that object.
fn shadow_programmable_rate(
    placement: Option<&LivePlacement<'_>>,
    ordinal: Option<u32>,
    pose_node: Option<usize>,
    fallback: [f32; 4],
) -> [f32; 4] {
    let Some(live) = placement else {
        return fallback;
    };
    lighting_colour_rate(placement, ordinal, pose_node, live.shadow_colour_rate)
}

/// A pose uses local indices in one actual FSS tree. Concatenated ordinals
/// select actor colour rates, but cannot select this renderer's persistence flags.
fn attachment_pose_node(
    placement: Option<&LivePlacement<'_>>,
    attachment: Option<lycoris_assets::assembly::AttachmentSource>,
    segments: &[lycoris_formats::chain::Segment<'_>],
) -> Option<usize> {
    let placement = placement?;
    let attachment = attachment?;
    let tree = segments.get(attachment.tree_segment)?;
    (tree.magic == *b"FSS\0" && placement.pose.applies_to(tree.offset)).then_some(attachment.node)
}

fn object_persistence_flags(
    placement: Option<&LivePlacement<'_>>,
    pose_node: Option<usize>,
) -> Option<u8> {
    placement
        .zip(pose_node)
        .and_then(|(placement, node)| placement.pose.node(node).persistence_flags_59d)
}

/// Attaching a map clears every persistence flag after each tree is created.
/// A map need not have an animation or a LivePlacement:
/// the renderer's birth flags belong to its resource, not its sampled pose.
fn map_constructor_persistence_flags(
    constructor: Option<u8>,
    segments: &[lycoris_formats::chain::Segment<'_>],
) -> io::Result<BTreeMap<(usize, usize), u8>> {
    let mut flags = BTreeMap::new();
    let Some(constructor) = constructor else {
        return Ok(flags);
    };
    for (tree_index, segment) in segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
    {
        let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
        for (node_index, node) in tree.nodes.iter().enumerate() {
            if !matches!(node.category(), 0 | 2) || !matches!(node.node_type(), 1 | 8) {
                continue;
            }
            let class = lycoris_engine::animation_shadow::shadow_class(
                node.node_type(),
                node.shadow_flags()?,
                false,
            );
            flags.insert(
                (tree_index, node_index),
                lycoris_engine::animation_colour::persistence_flags_for_class(
                    constructor,
                    false,
                    class,
                ),
            );
        }
    }
    Ok(flags)
}

fn lighting_colour_rate(
    placement: Option<&LivePlacement<'_>>,
    ordinal: Option<u32>,
    pose_node: Option<usize>,
    fallback: [f32; 4],
) -> [f32; 4] {
    let extra = object_colour_rate(placement, ordinal, fallback);
    let Some(posed) = placement
        .zip(pose_node)
        .map(|(placement, node)| placement.pose.node(node))
        .filter(|node| node.colour_rate_written)
    else {
        return extra;
    };
    let mut rate = posed.effective_colour_rate();
    for channel in 0..3 {
        rate[channel] *= extra[channel];
    }
    if !posed.extra_alpha_applied {
        rate[3] *= extra[3];
    }
    rate
}

/// Light preparation already folds the renderer rate into LIGHTSTATE. Keep the
/// RGBA modifier and the other pose lanes, but let only the selected shader
/// apply that rate. Unshaded records still need the posed-unpack colour path.
fn colour_pose_before_lightstate(
    mut pose: Option<lycoris_render::pose::NodePose>,
    shaded: bool,
) -> Option<lycoris_render::pose::NodePose> {
    if shaded && let Some(pose) = pose.as_mut() {
        pose.colour_rate_written = false;
    }
    pose
}

/// The RGBA modifier's lanes come from the object that owns the modifier, not
/// from whichever node draws its mesh. An RGBA channel binds to the type-6
/// modifier in the target object's own modifier list, and writes nothing when
/// there is none. An attachment instance of the mesh (map 249's Lhana02..07,
/// drawing WLD_Lhana01's FPS) owns no modifier, so its own RGBA tracks are
/// dead and the shared modifier keeps the owner's value. The instance keeps its
/// own object colour rate, which is not a modifier lane.
fn modifier_owner_pose(
    placement: Option<&LivePlacement<'_>>,
    posed: Option<lycoris_render::pose::NodePose>,
    tint: Option<&materials::RgbaTint>,
) -> Option<lycoris_render::pose::NodePose> {
    let (Some(posed), Some(tint), Some(placement)) = (posed, tint, placement) else {
        return posed;
    };
    let owner = placement
        .pose
        .applies_to(tint.owner_tree_offset)
        .then(|| placement.pose.node(tint.owner_node));
    Some(with_modifier_lanes(posed, owner))
}

/// `posed` with its RGBA modifier lanes replaced by the owner's; an owner
/// outside the sampled tree holds no animated lane.
fn with_modifier_lanes(
    mut posed: lycoris_render::pose::NodePose,
    owner: Option<lycoris_render::pose::NodePose>,
) -> lycoris_render::pose::NodePose {
    posed.rgba_colour = owner.and_then(|owner| owner.rgba_colour);
    posed.rgba_alpha = owner.and_then(|owner| owner.rgba_alpha);
    posed.rgba_components = owner.map_or([None; 4], |owner| owner.rgba_components);
    posed
}

fn shade_only_content(
    placement: Option<&LivePlacement<'_>>,
    context: &ContentContext<'_>,
    colour_rate: [f32; 4],
    build: &mut PackageBuild,
) -> io::Result<()> {
    let started = std::time::Instant::now();
    let plan = build
        .plan
        .take()
        .ok_or_else(|| other("colour-lane rewrite has no plan"))?;
    let mut colours = std::mem::take(&mut build.colours);
    let mut scratch = std::mem::take(&mut build.colour_scratch);
    let written = shade_only_rows(
        &plan,
        placement,
        context,
        colour_rate,
        build,
        &mut colours,
        &mut scratch,
    );
    build.colours = colours;
    build.colour_scratch = scratch;
    build.plan = Some(plan);
    written?;
    // A shadow takes the rate a full write gives it, so a faded shadow node
    // stays faded.
    for shadow in &mut build.shadows {
        let node = shadow
            .records
            .first()
            .and_then(|record| build.shade.pose_nodes.get(*record).copied().flatten());
        shadow.programmable_colour_rate =
            shadow_programmable_rate(placement, shadow.ordinal, node, colour_rate);
        if let Some(flags) = object_persistence_flags(placement, node) {
            shadow.framebuffer_alpha_msb = flags & 2 != 0;
        }
    }
    if context.probe {
        eprintln!(
            "SHADEPROBE items {} vertices {} total {:.3}",
            build.items.len(),
            build.positions.len(),
            started.elapsed().as_secs_f64() * 1000.0,
        );
    }
    Ok(())
}

/// [`shade_only_content`]'s body, with the plan and the two kept buffers
/// lent to it.
#[allow(clippy::too_many_lines)]
fn shade_only_rows(
    plan: &PackagePlan,
    placement: Option<&LivePlacement<'_>>,
    context: &ContentContext<'_>,
    colour_rate: [f32; 4],
    build: &mut PackageBuild,
    colours: &mut [Vec<[u8; 4]>],
    scratch: &mut Vec<[u8; 4]>,
) -> io::Result<()> {
    let lights = context.lights;
    #[cfg(feature = "step2-debug")]
    let lights = crate::debug_free_camera::lighting(
        plan.items.first().map_or(0, |item| item.model_index),
        lights,
    );
    // Every one of these is a property the full write established. A build that
    // cannot answer for all of them is rewritten whole rather than patched: a
    // wrong offset here would paint one record's colours onto another's
    // vertices, which is worse than the cost this path exists to avoid.
    if !build.shade.complete {
        return Err(other("colour-lane rewrite before package's full write"));
    }
    if build.shade.lit_scene != lights.is_some() {
        return Err(other("colour-lane rewrite across light manager change"));
    }
    let items = plan.items.len();
    if build.items.len() != items
        || colours.len() != items
        || build.shade.shaded.len() != items
        || build.shade.pose_nodes.len() != items
        || build.shade.instances.len() != items
        || plan.sources.len() != items
        || plan.submissions.len() != items
    {
        return Err(other("colour-lane rewrite disagrees with paint plan"));
    }
    let vertices = build.positions.len();
    if build.shade.stored.len() != vertices
        || build.shade.normals.len() != vertices
        || build.vertex_bytes.len() != vertices * VERTEX_STRIDE as usize
    {
        return Err(other("colour-lane rewrite disagrees with vertex bytes"));
    }
    // One LIGHTSTATE per object, before any record is shaded, exactly where the
    // full write assembles it - from the same mask and the same world position,
    // which the geometry half of the key says have not moved.
    let mut object_states: Vec<Option<materials::ObjectLightState>> = Vec::new();
    build.shade.projected_alpha.clear();
    // The light rows in reach move with the lights, so they are counted again.
    build.stats.shaded_objects = 0;
    build.stats.light_rows = 0;
    if build.shade.projected_lights.is_some() {
        build.shade.projected_lights = lights.map(|bindings| Arc::new(bindings.clone()));
    }
    if let Some(bindings) = lights {
        object_states
            .try_reserve_exact(build.shade.objects.len())
            .map_err(other)?;
        for identity in &build.shade.objects {
            match *identity {
                Some((mask, position, ordinal, pose_node, constructor_flags)) => {
                    let rate = lighting_colour_rate(placement, ordinal, pose_node, colour_rate);
                    build
                        .shade
                        .projected_alpha
                        .push(Some(ProjectedVertexAlpha::prepare(
                            bindings,
                            rate,
                            context.options.polygon_alpha_cap_enabled,
                        )?));
                    let state = bindings.object_state_with_persistence(
                        mask,
                        position,
                        rate,
                        context.options.polygon_alpha_cap_enabled,
                        object_persistence_flags(placement, pose_node).or(constructor_flags),
                    )?;
                    build.stats.shaded_objects += 1;
                    build.stats.light_rows += state.rows.len();
                    object_states.push(Some(state));
                }
                None => {
                    build.shade.projected_alpha.push(None);
                    object_states.push(None);
                }
            }
        }
    }
    for (index, item) in plan.items.iter().enumerate() {
        let submitted = build
            .items
            .get(index)
            .ok_or_else(|| other("colour-lane rewrite names no submission"))?;
        let (base, count) = (submitted.vertex_base, submitted.vertex_count);
        let end = base
            .checked_add(count)
            .ok_or_else(|| other("a colour-lane rewrite's vertex range overflows"))?;
        let record_index = plan
            .sources
            .get(index)
            .ok_or_else(|| other("a colour-lane rewrite names no source record"))?
            .1;
        let tint = plan
            .submissions
            .get(index)
            .and_then(|submission| submission.tint)
            .and_then(|tint| plan.tints.get(tint));
        // The modifier scale is the one lane of the pose this path reads, and
        // it reads it from **this** picture's pose through the node the full
        // write resolved.
        let pose_node = build
            .shade
            .pose_nodes
            .get(index)
            .copied()
            .ok_or_else(|| other("a colour-lane rewrite names no pose node"))?;
        let shade = build
            .shade
            .shaded
            .get(index)
            .copied()
            .ok_or_else(|| other("a colour-lane rewrite names no shading outcome"))?;
        let posed = colour_pose_before_lightstate(
            modifier_owner_pose(
                placement,
                placement
                    .zip(pose_node)
                    .map(|(placement, node)| placement.pose.node(node)),
                tint,
            ),
            shade,
        );
        let scale = materials::modifier_scale(record_index, tint, posed)?;
        let stored = build
            .shade
            .stored
            .get(base..end)
            .ok_or_else(|| other("a colour-lane rewrite's stored colours do not fit"))?;
        let target = colours
            .get_mut(index)
            .ok_or_else(|| other("colour-lane rewrite has no colour buffer"))?;
        target.clear();
        target.try_reserve_exact(count).map_err(other)?;
        match (scale, posed.is_some_and(|pose| pose.colour_rate_written)) {
            // The uncovered case is the identity on a stored byte, exactly as
            // `materials::record_colours_posed_into` takes it, so it is the same
            // copy here.
            (None, false) => target.extend_from_slice(stored),
            _ => {
                for bytes in stored {
                    target.push(materials::quantise_posed_colour(*bytes, scale, posed));
                }
            }
        }
        let painted: &[[u8; 4]] =
            if shade {
                let instance =
                    build.shade.instances.get(index).copied().ok_or_else(|| {
                        other("a colour-lane rewrite names no assembled instance")
                    })?;
                let object = object_states
                    .get(instance)
                    .and_then(Option::as_ref)
                    .ok_or_else(|| {
                        other("a colour-lane rewrite's record has no LIGHTSTATE this picture")
                    })?;
                let normals: &[[f32; 3]] = if item.lit {
                    build
                        .shade
                        .normals
                        .get(base..end)
                        .ok_or_else(|| other("a colour-lane rewrite's normals do not fit"))?
                } else {
                    &[]
                };
                object
                    .state
                    .shade_block_into(item.lit, normals, target, scratch)?;
                scratch
            } else {
                target
            };
        if painted.len() != count {
            return Err(other(
                "a colour-lane rewrite produced the wrong colour count",
            ));
        }
        // The strided store. Only bytes 20..24 of each vertex move; the
        // position, UV, flag word and world normal are the ones already uploaded.
        for (vertex, colour) in painted.iter().enumerate() {
            let at = base
                .checked_add(vertex)
                .and_then(|vertex| vertex.checked_mul(VERTEX_STRIDE as usize))
                .and_then(|at| at.checked_add(COLOUR_LANE_OFFSET))
                .ok_or_else(|| other("a colour-lane rewrite's byte offset overflows"))?;
            build
                .vertex_bytes
                .get_mut(at..at + 4)
                .ok_or_else(|| other("a colour-lane rewrite's byte range does not fit"))?
                .copy_from_slice(colour);
        }
    }
    Ok(())
}

/// Everything the **pose-dependent** stage of [`prepare_package_content`]
/// reads. It is one struct so the stage keeps one mutable borrow of the build
/// and one immutable borrow of everything else.
struct PosedStage<'a, 'data> {
    plan: &'a PackagePlan,
    instances: &'a [lycoris_assets::assembly::Instance<'data>],
    segments: &'a [lycoris_formats::chain::Segment<'data>],
    package: &'a ScenePackage<'data>,
    placement: Option<&'a LivePlacement<'a>>,
    root: lycoris_assets::transform::NodeMatrices,
    scale_flags: lycoris_assets::transform::ScaleFlagMode,
    package_fogged: bool,
    /// Whether the plan was rebuilt for this call, in which case this stage
    /// mints the package's [`SceneItem`] list; otherwise it checks the kept
    /// one against the geometry it is about to write.
    replanned: bool,
}

#[allow(clippy::too_many_lines)]
fn write_posed_content(
    stage: &PosedStage<'_, '_>,
    context: &mut ContentContext<'_>,
    diagnostics: &mut Vec<String>,
    build: &mut PackageBuild,
) -> io::Result<std::time::Instant> {
    let &PosedStage {
        plan,
        instances,
        segments,
        package,
        placement,
        root,
        scale_flags,
        package_fogged,
        replanned,
    } = stage;
    // Node world matrices and light masks, evaluated exactly as
    // `assembly::prepare` evaluates them, so a shaded object's position is the
    // same one its geometry was transformed by.
    let mut node_world: BTreeMap<(usize, usize), [f32; 3]> = BTreeMap::new();
    let mut node_ordinal: BTreeMap<(usize, usize), u32> = BTreeMap::new();
    let mut next_node_ordinal = 0u32;
    let mut node_mask: BTreeMap<(usize, usize), u32> = BTreeMap::new();

    let mut node_tree_fog: BTreeMap<(usize, usize), bool> = BTreeMap::new();
    // The whole world matrix, kept only for the shadow objects' authored
    // bounding-sphere centre, which the object matrix transforms.
    let mut node_matrix: BTreeMap<(usize, usize), lycoris_assets::skin::MatrixRows> =
        BTreeMap::new();
    for (tree_segment, segment) in segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
    {
        let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
        let worlds = match placement {
            Some(placement) => lycoris_render::pose::evaluate_tree_posed(
                &tree,
                segment.offset,
                root,
                scale_flags,
                65536,
                placement.pose,
            )?,
            None => lycoris_assets::transform::evaluate_tree(&tree, root, scale_flags, 65536)?,
        };
        for (node_index, node) in tree.nodes.iter().enumerate() {
            node_ordinal.insert(
                (tree_segment, node_index),
                next_node_ordinal.saturating_add(node_index as u32),
            );
            node_tree_fog.insert((tree_segment, node_index), !node.suppresses_tree_fog()?);
            if let Some(matrices) = worlds.get(node_index).copied().flatten() {
                node_world.insert(
                    (tree_segment, node_index),
                    [
                        matrices.world[0][3],
                        matrices.world[1][3],
                        matrices.world[2][3],
                    ],
                );
                node_matrix.insert((tree_segment, node_index), matrices.world);
            }

            let mask = clone_light_mask(package.bustup.is_some(), node.light_mask()?);
            node_mask.insert((tree_segment, node_index), mask);

            if package.bustup.is_some()
                && node.name.is_some_and(|name| {
                    name.split(|byte| *byte == 0).next()
                        == Some(lycoris_engine::message::bustup::CAMERA_NODE)
                })
                && let Some(world) = node_matrix.get(&(tree_segment, node_index))
            {
                build.bustup_node = Some(*world);
            }
        }
        next_node_ordinal = next_node_ordinal.saturating_add(tree.nodes.len() as u32);
    }
    if package.bustup.is_some()
        && build.bustup_node.is_none()
        && std::env::var_os("LYCORIS_BUSTUP_PROBE").is_some()
    {
        let mut names: Vec<String> = Vec::new();
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            if let Ok(tree) = lycoris_formats::ssf::parse(segment, 65536, 65536) {
                for node in &tree.nodes {
                    if let Some(name) = node.name {
                        names.push(
                            String::from_utf8_lossy(name.split(|b| *b == 0).next().unwrap_or(name))
                                .into_owned(),
                        );
                    }
                }
            }
        }
        eprintln!(
            "BUSTUPPROBE no BustupBase; {} named node(s): {:?}",
            names.len(),
            &names[..names.len().min(40)]
        );
    }
    if package.bustup.is_some() && build.bustup_node.is_none() {
        // The clone's default parameters fall back to its root object.
        build.bustup_node = Some(root.world);
    }

    let mut object_states: Vec<Option<materials::ObjectLightState>> = Vec::new();
    if let Some(bindings) = context.lights {
        object_states
            .try_reserve_exact(instances.len())
            .map_err(other)?;
        for (index, instance) in instances.iter().enumerate() {
            // EE floats have no NaN: an authored exponent-255 node position
            // (battle map 367 `Box279`, 0x7FFFFFEB) is near 2^129 there, so
            // that object is never on screen and is not lit here either.
            let identity = instance
                .attachment
                .and_then(|source| {
                    let key = (source.tree_segment, source.node);
                    node_world
                        .get(&key)
                        .copied()
                        .zip(node_mask.get(&key).copied())
                })
                .filter(|(position, _)| position.iter().all(|value| value.is_finite()));
            build.shade.objects.try_reserve(1).map_err(other)?;
            let ordinal = instance.attachment.and_then(|source| {
                node_ordinal
                    .get(&(source.tree_segment, source.node))
                    .copied()
            });
            let pose_node = attachment_pose_node(placement, instance.attachment, segments);
            let constructor_flags = instance.attachment.and_then(|source| {
                plan.constructor_persistence
                    .get(&(source.tree_segment, source.node))
                    .copied()
            });
            build.shade.objects.push(
                identity.map(|(position, mask)| {
                    (mask, position, ordinal, pose_node, constructor_flags)
                }),
            );
            match identity {
                Some((position, mask)) => {
                    let rate =
                        lighting_colour_rate(placement, ordinal, pose_node, package.colour_rate);
                    build
                        .shade
                        .projected_alpha
                        .push(Some(ProjectedVertexAlpha::prepare(
                            bindings,
                            rate,
                            context.options.polygon_alpha_cap_enabled,
                        )?));
                    let state = bindings.object_state_with_persistence(
                        mask,
                        position,
                        rate,
                        context.options.polygon_alpha_cap_enabled,
                        object_persistence_flags(placement, pose_node).or(constructor_flags),
                    )?;
                    build.stats.shaded_objects += 1;
                    build.stats.light_rows += state.rows.len();
                    object_states.push(Some(state));
                }
                None => {
                    build.shade.projected_alpha.push(None);
                    diagnostics.push(format!(
                        "{}: instance {index} has no FSS node, so no LIGHTSTATE was assembled and \
                         its records keep their stored colour",
                        package.label
                    ));
                    object_states.push(None);
                }
            }
        }
    }

    {
        build.colours.truncate(plan.sources.len());
        build
            .colours
            .try_reserve(plan.sources.len().saturating_sub(build.colours.len()))
            .map_err(other)?;
        build
            .shade
            .pose_nodes
            .try_reserve_exact(plan.sources.len())
            .map_err(other)?;
        build
            .shade
            .instances
            .try_reserve_exact(plan.sources.len())
            .map_err(other)?;
        for (index, &(instance_index, record_index)) in plan.sources.iter().enumerate() {
            let submission = plan
                .submissions
                .get(index)
                .ok_or_else(|| other("paint item has no planned submission"))?;
            let mesh = instances
                .get(instance_index)
                .and_then(|instance| instance.prepared.meshes.get(record_index))
                .ok_or_else(|| other("paint item names no prepared mesh"))?;
            let tint = submission.tint.and_then(|index| plan.tints.get(index));
            // The one FSS node whose `NodePose` the modifier scale comes from,
            // resolved once and kept: a colour-lane rewrite reads the same
            // node of the **new** pose and needs no segment walk to find it.
            let pose_node = attachment_pose_node(
                placement,
                instances
                    .get(instance_index)
                    .and_then(|instance| instance.attachment),
                segments,
            );
            let posed = modifier_owner_pose(
                placement,
                placement
                    .zip(pose_node)
                    .map(|(placement, node)| placement.pose.node(node)),
                tint,
            );
            build.shade.pose_nodes.push(pose_node);
            build.shade.instances.push(instance_index);
            // The VIF-unpacked stored bytes, before the modifier multiply and
            // the clamp: `record_colours_posed`'s own first step, kept so the
            // colour-lane rewrite can redo the other two without the geometry.
            let count = mesh.geometry.positions.len();
            let packet = mesh
                .geometry
                .colours
                .as_ref()
                .filter(|values| values.len() == count);
            build.shade.stored.try_reserve(count).map_err(other)?;
            match packet {
                Some(values) => build.shade.stored.extend_from_slice(values),
                None => build.shade.stored.resize(
                    build.shade.stored.len() + count,
                    [materials::STORED_COLOUR_ONE; 4],
                ),
            }
            let item = plan
                .items
                .get(index)
                .ok_or_else(|| other("paint source has no planned item"))?;
            // Match write_item_rows' actual shader choice, including the unlit
            // colour-rate shader and its missing-normal Lambert fallback.
            let shade = object_states
                .get(instance_index)
                .and_then(Option::as_ref)
                .is_some()
                && (!item.lit || mesh.geometry.normals.as_deref().unwrap_or(&[]).len() == count);
            let posed = colour_pose_before_lightstate(posed, shade);
            match build.colours.get_mut(index) {
                Some(slot) => materials::record_colours_posed_into(
                    &mesh.geometry,
                    record_index,
                    tint,
                    posed,
                    slot,
                )?,
                None => build.colours.push(materials::record_colours_posed(
                    &mesh.geometry,
                    record_index,
                    tint,
                    posed,
                )?),
            }
        }
    }
    if replanned {
        // Which shift pair each record's UV-shift shader reads. Its
        // selector and its parameter quad are stored bytes, so this is a
        // property of the plan and not of the tick.
        build.uv_shift_pairs.clear();
        build.fresnel_ops.clear();
        build
            .uv_shift_pairs
            .try_reserve_exact(plan.sources.len())
            .map_err(other)?;
        build
            .fresnel_ops
            .try_reserve_exact(plan.sources.len())
            .map_err(other)?;
        for &(instance_index, record_index) in &plan.sources {
            let source = instances.get(instance_index).and_then(|instance| {
                let mesh = instance.prepared.meshes.get(record_index)?;
                let segment = segments.get(instance.segment_index)?;
                Some((segment.data, mesh.geometry.record_offset))
            });
            let pair = match source {
                Some((data, offset)) => lycoris_render::uv_shift::record_shift_pairs(data, offset)?,
                None => [None; 4],
            };
            build.uv_shift_pairs.push(pair);
            build.fresnel_ops.push(match source {
                Some((data, offset)) => lycoris_render::fresnel::record_fresnel(data, offset)?,
                None => None,
            });
        }
    }
    if build.uv_shift_pairs.len() != plan.items.len() {
        return Err(other("package UV-shift slot and paint plan lengths differ"));
    }
    if build.fresnel_ops.len() != plan.items.len() {
        return Err(other(
            "a package's Fresnel operations and paint plan differ in length",
        ));
    }
    if build.colours.len() != plan.items.len() {
        return Err(other("package stored colour and paint plan lengths differ"));
    }
    // Taken out of the build for the loop, which borrows the rest of it
    // mutably, and put back on every exit below.
    let stored_colours = std::mem::take(&mut build.colours);
    let shaded = std::time::Instant::now();
    let written = write_items(
        &WriteItems {
            plan,
            instances,
            stored_colours: &stored_colours,
            object_states: &object_states,
            node_world: &node_world,
            node_ordinal: &node_ordinal,
            node_mask: &node_mask,
            node_tree_fog: &node_tree_fog,
            node_matrix: &node_matrix,
            segments,
            package,
            placement,
            root: root.world,
            package_fogged,
            replanned,
        },
        context,
        diagnostics,
        build,
    );
    build.colours = stored_colours;
    written?;
    Ok(shaded)
}

/// The item loop's own inputs, split out so the kept stored colours can be
/// held by reference while the build is written into.
struct WriteItems<'a, 'data> {
    plan: &'a PackagePlan,
    instances: &'a [lycoris_assets::assembly::Instance<'data>],
    /// Parallel to `plan.items`: the pose-independent stored colour bytes.
    stored_colours: &'a [Vec<[u8; 4]>],
    object_states: &'a [Option<materials::ObjectLightState>],
    node_world: &'a BTreeMap<(usize, usize), [f32; 3]>,
    /// Each FSS node's concatenated ordinal across the package's trees.
    node_ordinal: &'a BTreeMap<(usize, usize), u32>,
    node_mask: &'a BTreeMap<(usize, usize), u32>,

    node_tree_fog: &'a BTreeMap<(usize, usize), bool>,
    node_matrix: &'a BTreeMap<(usize, usize), lycoris_assets::skin::MatrixRows>,
    segments: &'a [lycoris_formats::chain::Segment<'data>],
    package: &'a ScenePackage<'data>,
    placement: Option<&'a LivePlacement<'a>>,
    root: lycoris_assets::skin::MatrixRows,
    package_fogged: bool,
    replanned: bool,
}

/// Shade each planned submission and write its vertex bytes, its kept
/// shadow corners and its bounds.
fn write_items(
    input: &WriteItems<'_, '_>,
    context: &mut ContentContext<'_>,
    diagnostics: &mut Vec<String>,
    build: &mut PackageBuild,
) -> io::Result<()> {
    // One shading buffer for the whole package: `shade_block_into` clears and
    // refills it per record, so it is refilled and never reallocated. It is
    // kept with the build for the same reason the UV scratch is, and put
    // back on every exit below.
    let mut shaded: Vec<[u8; 4]> = std::mem::take(&mut build.colour_scratch);
    // The UV-shift scratch, taken out of the build for the loop and put back on
    // every exit, exactly as the stored colours are.
    let mut uv_scratch = std::mem::take(&mut build.uv_scratch);
    let mut islands = std::mem::take(&mut build.uv_islands);
    uv_islands::begin_write(&mut islands);
    let shifted = if context.probe {
        write_item_rows::<true>(
            input,
            context,
            diagnostics,
            build,
            &mut shaded,
            &mut uv_scratch,
            &mut islands,
        )
    } else {
        write_item_rows::<false>(
            input,
            context,
            diagnostics,
            build,
            &mut shaded,
            &mut uv_scratch,
            &mut islands,
        )
    };
    build.uv_scratch = uv_scratch;
    build.uv_islands = islands;
    build.colour_scratch = shaded;
    shifted
}

/// Apply the game's finite fog comparison to one object's authored sphere
/// after its live node matrix has placed and scaled it. This is kept outside
/// the vertex loop so the threshold equality and the exact flag written by the
/// loop can be tested together without reconstructing an FPS package.
fn finite_object_fogged(
    culling: &lycoris_assets::camera::PreparedFogCulling,
    camera: &lycoris_assets::camera::PreparedFrustumCamera,
    sphere: lycoris_render::paint::BoundingSphere,
    world: &lycoris_assets::skin::MatrixRows,
) -> io::Result<bool> {
    let center = std::array::from_fn(|axis| {
        let row = world[axis];
        ((row[0] * sphere.center[0] + row[1] * sphere.center[1]) + row[2] * sphere.center[2])
            + row[3]
    });
    let radius = sphere.radius * lycoris_assets::transform::bounding_radius_scale(world)?;
    let prepared = camera.prepare_sphere(center, radius)?;
    Ok(culling.sphere_update(&prepared)?.unwrap_or(false))
}

#[must_use]
fn resolved_vertex_flags(submission_flags: u32, object_fogged: bool) -> u32 {
    submission_flags | if object_fogged { FLAG_FOGGED } else { 0 }
}

/// [`write_items`]' body, with the two per-package scratch buffers lent to it.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
fn write_item_rows<const PROBE: bool>(
    input: &WriteItems<'_, '_>,
    context: &mut ContentContext<'_>,
    diagnostics: &mut Vec<String>,
    build: &mut PackageBuild,
    shaded: &mut Vec<[u8; 4]>,
    uv_scratch: &mut Vec<[f32; 2]>,
    islands: &mut uv_islands::Retained,
) -> io::Result<()> {
    let &WriteItems {
        plan,
        instances,
        stored_colours,
        object_states,
        node_world,
        node_ordinal,
        node_mask,
        node_tree_fog,
        node_matrix,
        segments,
        package,
        placement,
        root,
        package_fogged,
        replanned,
    } = input;
    let shadow_admissions = shadow_objects::admissions(segments, placement)?;
    if shadow_admissions
        .values()
        .any(|object| object.class == lycoris_engine::animation_shadow::ShadowClass::Projected)
    {
        build.shade.projected_lights = context.lights.map(|bindings| Arc::new(bindings.clone()));
    }
    let detail_started = PROBE.then(std::time::Instant::now);
    let mut shade_time = std::time::Duration::ZERO;
    let mut retention_time = std::time::Duration::ZERO;
    let mut uv_time = std::time::Duration::ZERO;
    let mut pack_time = std::time::Duration::ZERO;
    let mut shadow_time = std::time::Duration::ZERO;
    let fog = context.options.fog.filter(|fog| fog.enabled);
    let fog_culling = fog
        .map(|fog| lycoris_assets::camera::PreparedFogCulling::from_threshold(fog.threshold))
        .transpose()?;
    let has_reflect = lycoris_render::reflect::package_has_reflect(segments)?;
    let fog_camera = match (fog, context.fog_camera) {
        (Some(fog), None) if package_fogged && !fog.always => {
            if !context.reported_fog_gate {
                context.reported_fog_gate = true;
                diagnostics
                    .push("fog: fog-sphere gate has no game camera; objects left unfogged".into());
            }
            None
        }
        (Some(fog), Some(camera)) if package_fogged && !fog.always => {
            Some(camera.prepare_frustum()?)
        }
        _ => None,
    };
    // Island edges matter only to a filtered tap; nearest sampling reads the
    // texel a coordinate lands in, which is always the island's own.
    let filtered = context.options.texture_filter == materials::TextureFilter::Bilinear;
    for (index, (item, &(instance_index, record_index))) in
        plan.items.iter().zip(&plan.sources).enumerate()
    {
        let submission = plan
            .submissions
            .get(index)
            .ok_or_else(|| other("paint item has no planned submission"))?;
        let instance = instances
            .get(instance_index)
            .ok_or_else(|| other("paint item names no assembled instance"))?;
        let mesh = instance
            .prepared
            .meshes
            .get(record_index)
            .ok_or_else(|| other("paint item names no prepared mesh"))?;
        // A transient nonfinite node matrix (an effect billboard) keeps the
        // authored sphere, as the fog test does, instead of failing the picture.
        let sort_sphere = item.sphere.and_then(|sphere| {
            let world = instance
                .attachment
                .and_then(|source| node_matrix.get(&(source.tree_segment, source.node)))
                .unwrap_or(&root);
            let center: [f32; 3] = std::array::from_fn(|axis| {
                let row = world[axis];
                ((row[0] * sphere.center[0] + row[1] * sphere.center[1])
                    + row[2] * sphere.center[2])
                    + row[3]
            });
            let radius =
                sphere.radius * lycoris_assets::transform::bounding_radius_scale(world).ok()?;
            (center.iter().all(|value| value.is_finite()) && radius.is_finite())
                .then_some(lycoris_render::paint::BoundingSphere { center, radius })
        });
        build.sort_spheres.try_reserve(1).map_err(other)?;
        build.sort_spheres.push(sort_sphere);
        let tree_fog_enabled = instance.attachment.is_none_or(|source| {
            node_tree_fog
                .get(&(source.tree_segment, source.node))
                .copied()
                .unwrap_or(true)
        });
        let object_fogged = if !package_fogged || !tree_fog_enabled {
            false
        } else if fog.is_some_and(|fog| fog.always) {
            true
        } else if let (Some(culling), Some(camera), Some(sphere)) =
            (fog_culling.as_ref(), fog_camera.as_ref(), item.sphere)
        {
            let world = instance
                .attachment
                .and_then(|source| node_matrix.get(&(source.tree_segment, source.node)))
                .unwrap_or(&root);
            finite_object_fogged(culling, camera, sphere, world)?
        } else {
            false
        };
        let stored = stored_colours
            .get(index)
            .ok_or_else(|| other("paint item has no stored colours"))?;
        let count = mesh.geometry.positions.len();
        if stored.len() != count {
            return Err(other("record colour count disagrees with its positions"));
        }
        if item.lit {
            build.stats.lit_records += 1;
        }

        let normals = mesh.geometry.normals.as_deref().unwrap_or(&[]);
        if item.uv_source.sphere_map() && normals.len() != count {
            return Err(other(
                "sphere-map second pass has no complete posed world-normal stream",
            ));
        }
        if let UvSource::Block(block) = &item.uv_source
            && block.len() != count
        {
            return Err(other("second UV block length differs from the record"));
        }
        let shade_started = detail_started.map(|_| std::time::Instant::now());
        let shade = match object_states.get(instance_index).and_then(Option::as_ref) {
            Some(object) => {
                if item.lit && normals.len() != count {
                    diagnostics.push(format!(
                        "node {} record {}: FPS +0x4E plus active draw-header q8.y opt into \
                         Lambert lighting but the record carries {} normals for {count} vertices, \
                         so it keeps its stored colour",
                        item.node_index,
                        item.record_index,
                        normals.len()
                    ));
                    build.stats.unshaded_records += 1;
                    false
                } else {
                    build.stats.shaded_records += 1;
                    // Into the loop's own buffer: one allocation for the whole
                    // package instead of one per record per picture.
                    object
                        .state
                        .shade_block_into(item.lit, normals, stored, shaded)?;
                    true
                }
            }
            None => {
                build.stats.unshaded_records += 1;
                false
            }
        };
        if let Some(start) = shade_started {
            shade_time += start.elapsed();
        }
        // The kernel's own inputs, kept beside the bytes it produced. A record
        // that is not lit never reads a normal, so its lane stays zero rather
        // than retaining a stream the shade-only path would ignore.
        let retention_started = detail_started.map(|_| std::time::Instant::now());
        build.shade.shaded.try_reserve(1).map_err(other)?;
        build.shade.shaded.push(shade);
        build.shade.normals.try_reserve(count).map_err(other)?;
        if item.lit && shade {
            // Lighting above accepts this branch only with exactly count normals.
            build.shade.normals.extend_from_slice(normals);
        } else {
            build
                .shade
                .normals
                .resize(build.shade.normals.len() + count, [0.0; 3]);
        }
        if let Some(start) = retention_started {
            retention_time += start.elapsed();
        }
        let colours: &[[u8; 4]] = if shade { shaded } else { stored };

        let uv_started = detail_started.map(|_| std::time::Instant::now());
        let shift = build.uv_shift_pairs.get(index).copied().and_then(|pairs| {
            let placement = placement?;
            let node = instance.attachment?.node;
            let lanes = placement.pose.node(node).texture_shift;
            if lanes.iter().all(Option::is_none) {
                return None;
            }
            let segment = segments.get(instance.segment_index)?;
            let published = lycoris_render::uv_shift::UvShift::published(
                lycoris_render::uv_shift::special_texture_flags(segment.data),
                [
                    lanes[0].unwrap_or_default(),
                    lanes[1].unwrap_or_default(),
                    lanes[2].unwrap_or_default(),
                    lanes[3].unwrap_or_default(),
                ],
            )?;
            pairs
                .iter()
                .flatten()
                .any(|pair| !published.is_identity(*pair))
                .then_some((published, pairs))
        });
        if let Some((published, pairs)) = shift {
            uv_scratch.clear();
            uv_scratch.try_reserve(count).map_err(other)?;
            let stored_uvs = mesh.geometry.uvs.as_deref().unwrap_or(&[]);
            for vertex in 0..count {
                uv_scratch.push(stored_uvs.get(vertex).copied().unwrap_or([0.0; 2]));
            }
            let mut moved = 0;
            for pair in pairs.into_iter().flatten() {
                moved = moved.max(published.apply_span(pair, uv_scratch, 0, count));
            }
            build.stats.uv_shift_records += 1;
            build.stats.uv_shift_vertices += moved;
        } else {
            uv_scratch.clear();
        }
        if let Some(start) = uv_started {
            uv_time += start.elapsed();
        }
        // Temporary map-731 cloud probe. Keep this behind an explicit
        // environment opt-in and a process-wide cap so ordinary rendering has
        // no output and a long playback cannot flood stderr. This observes the
        // already-resolved submission and vertex inputs; it changes no state.
        if map_cloud_probe_enabled()
            && package.label.contains("937/3~0")
            && matches!(item.node_index, 11 | 14 | 16)
        {
            static CLOUD_PROBE_ROWS: std::sync::atomic::AtomicUsize =
                std::sync::atomic::AtomicUsize::new(0);
            let row = CLOUD_PROBE_ROWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if row < 4096 {
                let position_min: [f32; 3] = std::array::from_fn(|axis| {
                    mesh.geometry
                        .positions
                        .iter()
                        .map(|point| point[axis])
                        .fold(f32::INFINITY, f32::min)
                });
                let position_max: [f32; 3] = std::array::from_fn(|axis| {
                    mesh.geometry
                        .positions
                        .iter()
                        .map(|point| point[axis])
                        .fold(f32::NEG_INFINITY, f32::max)
                });
                let alpha_min = colours.iter().map(|colour| colour[3]).min();
                let alpha_max = colours.iter().map(|colour| colour[3]).max();
                let colour_first = colours.first().copied();
                let attachment = instance.attachment.map(|source| source.node);
                let pair = build.uv_shift_pairs.get(index).copied();
                let lanes = attachment.and_then(|node| {
                    placement.map(|placement| placement.pose.node(node).texture_shift)
                });
                let stored_uv = mesh
                    .geometry
                    .uvs
                    .as_ref()
                    .and_then(|uvs| uvs.first())
                    .copied();
                let shifted_uv = uv_scratch.first().copied().or(stored_uv);
                let world = instance
                    .attachment
                    .and_then(|source| node_matrix.get(&(source.tree_segment, source.node)))
                    .unwrap_or(&root);
                let fog_sphere = item.sphere.and_then(|sphere| {
                    let center: [f32; 3] = std::array::from_fn(|axis| {
                        let row = world[axis];
                        ((row[0] * sphere.center[0] + row[1] * sphere.center[1])
                            + row[2] * sphere.center[2])
                            + row[3]
                    });
                    let radius = sphere.radius
                        * lycoris_assets::transform::bounding_radius_scale(world).ok()?;
                    let camera = fog_camera.as_ref()?;
                    let prepared = camera.prepare_sphere(center, radius).ok()?;
                    Some((sphere, center, radius, prepared.class, prepared.far_depth))
                });
                let camera_eye = context.fog_camera.map(|camera| {
                    let world = camera.world();
                    [world[0][3], world[1][3], world[2][3]]
                });
                eprintln!(
                    "MAPCLOUDPROBE row={row} package={} node={} record={} attachment={attachment:?} \
                     segment={} bucket={} blend={:?} textured={} material={} tint={:?} \
                     object_fogged={} flags={:#x} vertices={} pos_min={position_min:?} \
                     pos_max={position_max:?} colour0={colour_first:?} alpha_min={alpha_min:?} \
                     alpha_max={alpha_max:?} fog_threshold={:?} fog_sphere={fog_sphere:?} \
                     camera_eye={camera_eye:?} \
                     special_flags={:#x} shift_pair={pair:?} lanes={lanes:?} \
                     uv0_stored={stored_uv:?} uv0_shifted={shifted_uv:?}",
                    package.label,
                    item.node_index,
                    item.record_index,
                    instance.segment_index,
                    item.bucket,
                    item.blend,
                    item.textured,
                    submission.material,
                    submission.tint,
                    object_fogged,
                    resolved_vertex_flags(submission.flags, object_fogged),
                    count,
                    fog_culling.as_ref().and_then(|culling| culling.threshold()),
                    lycoris_render::uv_shift::special_texture_flags(
                        segments
                            .get(instance.segment_index)
                            .map_or(&[], |segment| segment.data)
                    ),
                );
            }
        }
        let pack_started = detail_started.map(|_| std::time::Instant::now());
        context.budget = context
            .budget
            .checked_sub(count)
            .ok_or_else(|| other("scene vertex budget exceeded"))?;
        let vertex_base = build.positions.len();
        if submission.animation.as_ref().is_some_and(|animation| {
            animation
                .scrolls
                .iter()
                .any(|scroll| scroll.record.mode == 2)
        }) {
            let world = instance
                .attachment
                .and_then(|source| node_matrix.get(&(source.tree_segment, source.node)))
                .unwrap_or(&root);
            build.camera_scroll_records.push(CameraScrollRecord {
                item: index,
                world: *world,
                bustup: package.bustup.is_some(),
                screen_locked: item.screen_locked,
                render_pass: item.render_pass,
                clone_passes: item.clone_passes,
            });
        }
        let fresnel = build.fresnel_ops.get(index).copied().flatten();
        if has_reflect || fresnel.is_some() {
            let blocks = if has_reflect && let Some(attachment) = instance.attachment {
                lycoris_render::reflect::record_blocks(segments, attachment, record_index)?
            } else {
                Vec::new()
            };
            if !blocks.is_empty() || fresnel.is_some() {
                if normals.len() != count {
                    return Err(other(
                        "camera material operation requires a complete posed normal stream",
                    ));
                }
                let world = instance
                    .attachment
                    .and_then(|source| node_matrix.get(&(source.tree_segment, source.node)))
                    .unwrap_or(&root);
                build.reflect_records.push(ReflectRecord {
                    vertex_base,
                    positions: mesh.geometry.positions.clone(),
                    normals: normals.to_vec(),
                    world: *world,
                    blocks,
                    fresnel,
                    bustup: package.bustup.is_some(),
                    screen_locked: item.screen_locked,
                    render_pass: item.render_pass,
                    clone_passes: item.clone_passes,
                });
            }
        }
        build.positions.try_reserve(count).map_err(other)?;
        build
            .vertex_bytes
            .try_reserve(count * VERTEX_STRIDE as usize)
            .map_err(other)?;
        // One vertex assembled in a fixed-size array and appended once. The
        // posed world normal follows the pre-existing position, UV, colour and
        // flag lanes; only a sphere-map second pass reads it.
        // The package's world-space box, folded into the same pass: the same
        // `min`/`max` over the same points in the same order, without a second
        // walk of the positions just written.
        let (mut minimum, mut maximum) = build
            .bounds
            .unwrap_or(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
        let mut vertex_flags = resolved_vertex_flags(submission.flags, object_fogged);
        // The second-UV shader's block replaces the coordinates pass A drew.
        let block = match &item.uv_source {
            UvSource::Block(block) => Some(block),
            _ => None,
        };
        // The object-eye sphere map reflects the direction to the eye from the
        // origin of the matrix the record is drawn with.
        let object_origin = if matches!(item.uv_source, UvSource::SphereObjectEye) {
            let world = instance
                .attachment
                .and_then(|source| node_matrix.get(&(source.tree_segment, source.node)))
                .unwrap_or(&root);
            Some([world[0][3], world[1][3], world[2][3], 1.0])
        } else {
            None
        };
        // Stored UVs only: sphere-map, projector and screen-capture taps take
        // their coordinates elsewhere, and a texture shift or a second UV
        // block may move part of a record's UVs off the ones its island boxes
        // measure.
        let island = if filtered
            && uv_scratch.is_empty()
            && block.is_none()
            && vertex_flags & FLAG_TEXTURED != 0
            && vertex_flags & (FLAG_SPHERE_MAP | FLAG_PROJECTOR | FLAG_SCREEN_CAPTURE) == 0
        {
            Some(uv_islands::current(
                islands,
                instance_index,
                &instance.prepared.meshes,
            ))
        } else {
            None
        };
        if island.is_some() {
            vertex_flags |= FLAG_UV_ISLAND;
        }
        for (vertex, point) in mesh.geometry.positions.iter().enumerate() {
            build.positions.push(*point);
            for axis in 0..3 {
                minimum[axis] = minimum[axis].min(point[axis]);
                maximum[axis] = maximum[axis].max(point[axis]);
            }
            let uv = match uv_scratch.get(vertex) {
                Some(shifted) => *shifted,
                None => mesh
                    .geometry
                    .uvs
                    .as_ref()
                    .and_then(|uvs| uvs.get(vertex))
                    .copied()
                    .unwrap_or([0.0; 2]),
            };
            let uv = block
                .and_then(|block| block.get(vertex).copied())
                .unwrap_or(uv);
            let colour = colours
                .get(vertex)
                .ok_or_else(|| other("record colour index out of range"))?;
            let mut word = [0u8; VERTEX_STRIDE as usize];
            for (slot, value) in word
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(point.iter().chain(&uv))
            {
                *slot = value.to_le_bytes();
            }
            word[COLOUR_LANE_OFFSET..COLOUR_LANE_OFFSET + 4].copy_from_slice(colour);
            word[24..28].copy_from_slice(&vertex_flags.to_le_bytes());
            let normal = normals.get(vertex).copied().unwrap_or([0.0; 3]);
            for (slot, value) in word[28..40].as_chunks_mut::<4>().0.iter_mut().zip(normal) {
                *slot = value.to_le_bytes();
            }
            let lanes = island
                .and_then(|island| island.bounds(record_index, vertex))
                .or(object_origin);
            if let Some(bounds) = lanes {
                for (slot, value) in word[ISLAND_LANE_OFFSET..ISLAND_LANE_OFFSET + 16]
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(bounds)
                {
                    *slot = value.to_le_bytes();
                }
            }
            build.vertex_bytes.extend_from_slice(&word);
        }
        build.bounds = Some((minimum, maximum));
        if let Some(start) = pack_started {
            pack_time += start.elapsed();
        }
        if replanned {
            let base = u32::try_from(vertex_base).map_err(other)?;
            let mut triangles = Vec::new();
            triangles
                .try_reserve_exact(mesh.geometry.triangles.len())
                .map_err(other)?;
            for triangle in &mesh.geometry.triangles {
                let mut mapped = [0u32; 3];
                for (out, index) in mapped.iter_mut().zip(triangle) {
                    if *index as usize >= count {
                        return Err(other("record triangle index out of range"));
                    }
                    *out = base
                        .checked_add(*index)
                        .ok_or_else(|| other("scene index overflow"))?;
                }
                triangles.push(mapped);
            }
            build.items.try_reserve(1).map_err(other)?;
            build.items.push(SceneItem {
                node: instance.attachment.and_then(|source| {
                    segments
                        .iter()
                        .enumerate()
                        .filter(|(_, segment)| segment.magic == *b"FSS\0")
                        .position(|(index, _)| index == source.tree_segment)
                        .map(|tree| (tree, item.node_index))
                }),
                key: submission.key,
                material: submission.material,
                tex1_1: submission.tex1_1.clone(),
                sphere_map: item.uv_source.sphere_map(),
                multipass_target: submission.multipass_target,
                shadow: item.shadow,
                vertex_base,
                vertex_count: count,
                triangles,

                bustup: package.bustup.map(|bustup| bustup.slot),
            });
        } else {
            // The plan is the one this package's submissions were built under,
            // so its triangles and their bases are unchanged. That is checked,
            // not assumed: a mismatch would draw one record's vertices through
            // another's indices.
            let retained = build
                .items
                .get(index)
                .ok_or_else(|| other("reused plan has no submission"))?;
            if retained.vertex_base != vertex_base || retained.vertex_count != count {
                return Err(other("reused paint plan disagrees with geometry"));
            }
        }
        let submitted = build
            .items
            .get(index)
            .ok_or_else(|| other("prepared submission vanished"))?;
        let triangle_count = submitted.triangles.len();
        build.stats.items += 1;
        if item.second_pass {
            build.stats.second_passes += 1;
        } else {
            build.stats.triangles += triangle_count;
        }
        if item.inherits_state {
            build.stats.inherited_state += 1;
            if item.zmsk.is_none() {
                build.stats.unknown_zmsk += 1;
            }
        }
        if !item.two_sided {
            build.stats.single_sided += 1;
        }
        if submission.key.depth_write && !item.shadow {
            build.stats.depth_writing += 1;
        }
        if object_fogged {
            build.stats.fogged_records += 1;
        }
        if item.shadow {
            build.stats.shadow_items += 1;
        }
        let shadow_started = detail_started.map(|_| std::time::Instant::now());
        if item.shadow
            && !placement
                .and_then(|live| live.pose.shadow_publication())
                .is_some_and(|publication| {
                    let Some(source) = instance.attachment else {
                        return false;
                    };
                    let Some(caster) = instance
                        .shadow_parameters
                        .and_then(|params| usize::try_from(params.caster_node).ok())
                    else {
                        return false;
                    };
                    node_ordinal
                        .get(&(source.tree_segment, caster))
                        .is_some_and(|node| {
                            publication.rejected_sources.binary_search(node).is_ok()
                        })
                })
            && (!item.second_pass
                || instance
                    .attachment
                    .and_then(|source| shadow_admissions.get(&(source.tree_segment, source.node)))
                    .is_some_and(|object| {
                        object.class == lycoris_engine::animation_shadow::ShadowClass::Projected
                    }))
        {
            if !item.second_pass {
                build.stats.shadow_triangles += triangle_count;
            }
            let mut corners = Vec::new();
            corners
                .try_reserve_exact(triangle_count * 3)
                .map_err(other)?;
            for triangle in submitted.triangles.iter().filter(|_| !item.second_pass) {
                for index in triangle {
                    corners.push(
                        *build
                            .positions
                            .get(*index as usize)
                            .ok_or_else(|| other("shadow vertex index out of range"))?,
                    );
                }
            }
            let node = instance.attachment.map(|source| source.node);
            let tree = instance.attachment.map(|source| source.tree_segment);
            // A negative authored caster index names no node; the shadow keeps
            // its own position rather than wrapping.
            let caster_key = tree.zip(
                instance
                    .shadow_parameters
                    .and_then(|parameters| usize::try_from(parameters.caster_node).ok()),
            );
            let shadow_key = tree.zip(node);
            let shadow_ordinal = shadow_key.and_then(|key| node_ordinal.get(&key).copied());
            let shadow_position = shadow_key
                .and_then(|key| node_world.get(&key).copied())
                .unwrap_or([0.0; 3]);
            let mesh = segments
                .get(instance.segment_index)
                .ok_or_else(|| other("shadow mesh segment out of range"))?;

            let stored_center = lycoris_formats::fps::bounding_center(mesh)?;
            let sphere_center = match shadow_key.and_then(|key| node_matrix.get(&key)) {
                Some(world) => std::array::from_fn(|axis| {
                    let row = world[axis];
                    ((row[0] * stored_center[0] + row[1] * stored_center[1])
                        + row[2] * stored_center[2])
                        + row[3]
                }),
                None => {
                    diagnostics.push(format!(
                        "{}: shadow node {node:?} has no evaluated world matrix, so its \
                         bounding-sphere centre is its own world translation",
                        package.label
                    ));
                    shadow_position
                }
            };
            shadow_objects::retain_record(
                &mut build.shadows,
                &mut build.sphere_centers,
                RetainedShadow {
                    framebuffer_alpha_msb: object_persistence_flags(
                        placement,
                        attachment_pose_node(placement, instance.attachment, segments),
                    )
                    .or_else(|| {
                        instance.attachment.and_then(|source| {
                            plan.constructor_persistence
                                .get(&(source.tree_segment, source.node))
                                .copied()
                        })
                    })
                    .unwrap_or(0x0b)
                        & 2
                        != 0,
                    native: shadow_key
                        .and_then(|key| shadow_admissions.get(&key).copied())
                        .ok_or_else(|| other("shadow record has no native object"))?,
                    model_index: package.model_index,
                    registration: placement
                        .and_then(|live| live.pose.shadow_publication())
                        .map_or(0, |publication| publication.registration),
                    sorted_at_map_attach: placement
                        .and_then(|live| live.pose.shadow_publication())
                        .is_some_and(|publication| publication.sorted_at_map_attach),
                    records: vec![index],
                    projected_parameters: shadow_key
                        .map(|(tree, node)| {
                            let tree =
                                lycoris_formats::ssf::parse(&segments[tree], 65_536, 65_536)?;
                            crate::shadow_pass::ProjectedShadowParameters::from_node(
                                &tree.nodes[node],
                            )
                        })
                        .transpose()?,
                    attachment: instance.attachment,
                    mesh_segment: instance.segment_index,
                    flags: instance.shadow_flags,
                    parameters: instance.shadow_parameters,
                    vertices: corners,
                    shadow_position,
                    caster_position: caster_key
                        .and_then(|key| node_world.get(&key).copied())
                        .unwrap_or([0.0; 3]),
                    caster_light_mask: caster_key
                        .and_then(|key| node_mask.get(&key).copied())
                        .unwrap_or(0),
                    probe_y_offset: lycoris_formats::fps::shadow_probe_y_offset(mesh)?,

                    root_local_y: placement
                        .map_or(package.position[1], |live| live.root.world[1][3]),
                    programmable_colour_rate: shadow_programmable_rate(
                        placement,
                        shadow_ordinal,
                        attachment_pose_node(placement, instance.attachment, segments),
                        package.colour_rate,
                    ),
                    ordinal: shadow_ordinal,
                },
                sphere_center,
                content_limits().triangles,
            )?;
        }
        if let Some(start) = shadow_started {
            shadow_time += start.elapsed();
        }
    }
    if let Some(start) = detail_started {
        let total = start.elapsed();
        let measured = shade_time + retention_time + uv_time + pack_time + shadow_time;
        let other_time = total.saturating_sub(measured);
        eprintln!(
            "VERTEXPROBE {} shade {:.3} retention {:.3} uv {:.3} pack {:.3} shadow {:.3} \
             other {:.3} total {:.3} replanned {replanned}",
            package.label,
            shade_time.as_secs_f64() * 1000.0,
            retention_time.as_secs_f64() * 1000.0,
            uv_time.as_secs_f64() * 1000.0,
            pack_time.as_secs_f64() * 1000.0,
            shadow_time.as_secs_f64() * 1000.0,
            other_time.as_secs_f64() * 1000.0,
            total.as_secs_f64() * 1000.0,
        );
    }
    Ok(())
}

/// One measured colour case: what the GS integer rule gives and what the pass
/// actually wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColourCase {
    pub name: &'static str,

    pub expected: [u8; 3],
    /// What the pipeline wrote, read back from the colour attachment.
    pub observed: [u8; 3],
    /// True when the float pipeline is expected to reproduce the integer rule
    /// exactly. A non-zero deviation on one of these is a failure, not a note.
    pub exact: bool,
}

impl ColourCase {
    #[must_use]
    pub fn deviation(&self) -> u8 {
        self.expected
            .iter()
            .zip(self.observed)
            .map(|(expected, observed)| expected.abs_diff(observed))
            .max()
            .unwrap_or(0)
    }
}

/// One case [`check_colour_arithmetic`] measures.
struct ColourProbe {
    name: &'static str,
    /// GS bytes the destination triangle writes first.
    destination: [u8; 4],
    /// GS bytes the source triangle carries, alpha included.
    source: [u8; 4],
    blend: BlendMode,
    /// Material bind index when the case is textured.
    bind: Option<usize>,
    /// `(A, FOGCOL)` when the source triangle is fogged. `B` is zero and the
    /// clip `w` is 1.0, so `A` **is** the fog byte the whole triangle carries.
    fog: Option<(f32, [u8; 3])>,
    exact: bool,
    framebuffer_alpha: bool,
}

#[must_use]
pub fn gs_blend(a: i32, b: i32, c: i32, d: i32) -> u8 {
    let value = (((a - b) * c) >> 7) + d;
    value.clamp(0, 255) as u8
}

/// Measure the scene shader's colour arithmetic against the integer GS rule on
/// full-coverage test triangles.
///
/// Every case draws a known destination with an opaque untextured triangle —
/// which case `untextured.0..255` proves is exact — and then one source
/// triangle with the state under test, and reads the centre texel back. The
/// expectation is computed from [`gs_blend`] in integer arithmetic, never from
/// the shader, so this measures a disagreement rather than restating one side.
pub fn check_colour_arithmetic(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> io::Result<Vec<ColourCase>> {
    check_colour_arithmetic_on(device, queue, 1, None)
}

/// [`check_colour_arithmetic`] on a `samples`-sample target, with Alpha drawn
/// through `fetch`'s framebuffer-fetch entry instead of a destination
/// snapshot when it is given. A multisampled target is resolved for
/// readback; the full-coverage triangles give every sample the same bytes.
pub(crate) fn check_colour_arithmetic_on(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    samples: u32,
    fetch: Option<&wgpu::ShaderModule>,
) -> io::Result<Vec<ColourCase>> {
    const SIZE: u32 = 64;
    let mut library = MaterialLibrary::new(device, queue, 4096)?;
    let texel = |rgba: [u8; 4]| lycoris_formats::fis::RgbaImage {
        dimensions: [1, 1],
        pixels: vec![rgba],
        alpha: lycoris_formats::fis::AlphaScale::GsStored,
    };
    // A texel that is not the GS identity, so the MODULATE case measures a
    // multiply rather than a copy.
    let modulate = library.upload(
        device,
        queue,
        &texel([64, 128, 255, 128]),
        materials::AddressMode::Repeat,
    )?;
    let saturating = library.upload(
        device,
        queue,
        &texel([200, 200, 200, 128]),
        materials::AddressMode::Repeat,
    )?;

    let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("colour check camera"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    // Identity clip rows with z pinned mid-volume: the triangles below are
    // written directly in clip space, so `clip.w` is 1.0 at every vertex and
    // `A + B/w` is `A + B` — which is how a fog case pins one exact `F`.
    let mut camera = [0u8; CAMERA_UNIFORM_BYTES as usize];
    for (index, value) in [
        (0usize, 1.0f32),
        (5, 1.0),
        (11, 0.5),
        (15, 1.0),
        (16, 1.0),
        (21, 1.0),
        (26, 1.0),
        (31, 1.0),
    ] {
        let at = index * 4;
        camera
            .get_mut(at..at + 4)
            .ok_or_else(|| other("camera uniform overflow"))?
            .copy_from_slice(&value.to_le_bytes());
    }
    let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("colour check camera"),
        size: CAMERA_UNIFORM_BYTES,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    // The fog pair, rewritten per case: word 32 is A, 33 is B, 34 the enable,
    // 36..38 FOGCOL.
    let write_fog = |fog: Option<(f32, [u8; 3])>| {
        let mut tail = [0u8; 32];
        if let Some((f, colour)) = fog {
            for (word, value) in [
                (0usize, f),
                (1, 0.0),
                (2, 1.0),
                (4, f32::from(colour[0])),
                (5, f32::from(colour[1])),
                (6, f32::from(colour[2])),
            ] {
                let at = word * 4;
                tail[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
        queue.write_buffer(&camera_buffer, 128, &tail);
    };
    queue.write_buffer(&camera_buffer, 0, &camera);
    let camera_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("colour check camera"),
        layout: &camera_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: camera_buffer.as_entire_binding(),
        }],
    });
    let feedback_layout = scene_feedback::layout(device, samples);
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("colour check"),
        bind_group_layouts: &[
            Some(&camera_layout),
            Some(library.layout()),
            Some(&feedback_layout),
        ],
        ..Default::default()
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("scene pass"),
        source: wgpu::ShaderSource::Wgsl(scene_shader_source(samples)),
    });
    let mut pipelines: BTreeMap<PipelineKey, wgpu::RenderPipeline> = BTreeMap::new();
    let fetched = |key: PipelineKey| fetch.filter(|_| key.exact_alpha());
    let make = |key: PipelineKey| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("colour check"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: VERTEX_STRIDE,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x3, 1 => Float32x2, 2 => Uint8x4, 3 => Uint32,
                        4 => Float32x3, 5 => Float32x4
                    ],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: fetched(key).unwrap_or(&shader),
                entry_point: Some(if fetched(key).is_some() {
                    FETCH_ENTRY
                } else {
                    key.fragment_entry()
                }),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOUR_FORMAT,
                    blend: key.blend_state(),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        })
    };

    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("colour check target"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: COLOUR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | if samples == 1 {
                wgpu::TextureUsages::COPY_SRC
            } else {
                wgpu::TextureUsages::empty()
            },
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let resolved = (samples > 1).then(|| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("colour check resolve"),
            size: target.size(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOUR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    });
    let resolved_view = resolved
        .as_ref()
        .map(|texture| texture.create_view(&Default::default()));
    let snapshot = GsBlendSnapshot::new(device, &feedback_layout, [SIZE; 2], samples)?;
    let snapshot_source = snapshot.source_bind(device, &view)?;

    let mut cases = vec![
        ColourProbe {
            name: "untextured.0..255",
            destination: [0, 0, 0, 128],
            source: [10, 128, 255, 128],
            blend: BlendMode::Opaque,
            bind: None,
            fog: None,
            exact: true,
            framebuffer_alpha: false,
        },
        ColourProbe {
            name: "textured.modulate",
            destination: [0, 0, 0, 128],
            source: [128, 64, 128, 128],
            blend: BlendMode::Opaque,
            bind: Some(modulate),
            fog: None,
            exact: true,
            framebuffer_alpha: false,
        },
        ColourProbe {
            name: "textured.modulate.saturates",
            destination: [0, 0, 0, 128],
            source: [200, 200, 200, 128],
            blend: BlendMode::Opaque,
            bind: Some(saturating),
            fog: None,
            exact: true,
            framebuffer_alpha: false,
        },
        // Source alpha 1 of 128: the GS truncates (255*1)>>7 to 1, the float
        // pipeline rounds 1.992 at framebuffer write.
        ColourProbe {
            name: "alpha.rounding",
            destination: [0, 0, 0, 128],
            source: [255, 255, 255, 1],
            blend: BlendMode::Alpha,
            bind: None,
            fog: None,
            exact: true,
            framebuffer_alpha: false,
        },
        ColourProbe {
            name: "alpha.zero-preserves-destination",
            destination: [37, 91, 143, 128],
            source: [255, 8, 64, 0],
            blend: BlendMode::Alpha,
            bind: None,
            fog: None,
            exact: true,
            framebuffer_alpha: false,
        },
        // Source alpha 255 is 1.992 on the GS scale, so the destination term
        // (1 - As) is negative. A UNORM target clamps the blend factor at 1.0.
        ColourProbe {
            name: "alpha.overbright-source",
            destination: [200, 200, 200, 128],
            source: [100, 100, 100, 255],
            blend: BlendMode::Alpha,
            bind: None,
            fog: None,
            exact: true,
            framebuffer_alpha: false,
        },
        ColourProbe {
            name: "subtract",
            destination: [200, 220, 240, 128],
            source: [100, 50, 25, 128],
            blend: BlendMode::Subtract,
            bind: None,
            fog: None,
            exact: true,
            framebuffer_alpha: false,
        },
        // Fog. F = 255 is the GS's own "no fog" byte and is **not** the
        // identity: (C*255 + FC*0) >> 8 loses the top LSB, which is why the
        // game leaves PRIM.FGE clear on an unfogged record rather than
        // writing 255 into an enabled one.
        ColourProbe {
            name: "fog.f255",
            destination: [0, 0, 0, 128],
            source: [255, 128, 10, 128],
            blend: BlendMode::Opaque,
            bind: None,
            fog: Some((255.0, [0, 0, 0])),
            exact: true,
            framebuffer_alpha: false,
        },
        ColourProbe {
            name: "fog.f0",
            destination: [0, 0, 0, 128],
            source: [255, 128, 10, 128],
            blend: BlendMode::Opaque,
            bind: None,
            fog: Some((0.0, [148, 188, 205])),
            exact: true,
            framebuffer_alpha: false,
        },
        // Map 312's own FOGCOL at map 312's own far-plane fog byte.
        ColourProbe {
            name: "fog.mid",
            destination: [0, 0, 0, 128],
            source: [200, 100, 40, 128],
            blend: BlendMode::Opaque,
            bind: None,
            fog: Some((120.0, [148, 188, 205])),
            exact: true,
            framebuffer_alpha: false,
        },
        // The fogged colour is what the alpha blend then reads: fogging sits
        // before the pixel tests and before blending in the GS pixel pipeline.
        ColourProbe {
            name: "fog.before-alpha-blend",
            destination: [40, 60, 80, 128],
            source: [200, 100, 40, 64],
            blend: BlendMode::Alpha,
            bind: None,
            fog: Some((120.0, [148, 188, 205])),
            exact: true,
            framebuffer_alpha: false,
        },
        // MODULATE first, then fog: the texture function is the stage the fog
        // stage consumes.
        ColourProbe {
            name: "fog.after-modulate",
            destination: [0, 0, 0, 128],
            source: [128, 64, 128, 128],
            blend: BlendMode::Opaque,
            bind: Some(modulate),
            fog: Some((200.0, [148, 188, 205])),
            exact: true,
            framebuffer_alpha: false,
        },
    ];
    // Add's GS equation truncates the source contribution before adding the
    // destination. Alpha 1 puts 255/128 directly across the rounding boundary
    // that the ordinary float path gets wrong.
    cases.push(ColourProbe {
        name: "add.integer-premultiply",
        destination: [13, 41, 7, 128],
        source: [255, 65, 128, 1],
        blend: BlendMode::Add,
        bind: None,
        fog: None,
        exact: true,
        framebuffer_alpha: false,
    });
    // Exercise the same rule after TFX=MODULATE has produced both Cs and the
    // effective As: texel [64,128,255,128] times this Cf yields
    // Cs=[64,64,255], As=3 before the additive source truncation.
    cases.push(ColourProbe {
        name: "add.integer-premultiply.textured",
        destination: [13, 41, 7, 128],
        source: [128, 64, 128, 3],
        blend: BlendMode::Add,
        bind: Some(modulate),
        fog: None,
        exact: true,
        framebuffer_alpha: false,
    });

    for (name, alpha) in [
        ("destination_add.zero", 0),
        ("destination_add.half", 64),
        ("destination_add.one", 128),
        ("destination_add.high", 193),
    ] {
        cases.push(ColourProbe {
            name,
            destination: [80, 81, 213, 101],
            source: [16, 200, 0, alpha],
            blend: BlendMode::DestinationAdd,
            bind: None,
            fog: None,
            exact: true,
            framebuffer_alpha: false,
        });
    }

    // FBA affects the stored byte after RGB blending. As64 must keep its
    // half-strength RGB coefficient while producing framebuffer alpha192;
    // As0 with TEST disabled writes128 without making the RGB opaque.
    for (name, blend, alpha, bind) in [
        ("fba.opaque.zero", BlendMode::Opaque, 0, None),
        ("fba.alpha.half", BlendMode::Alpha, 64, None),
        ("fba.add.low-bits", BlendMode::Add, 1, None),
        ("fba.subtract.high-bit", BlendMode::Subtract, 129, None),
        (
            "fba.textured.modulated-alpha",
            BlendMode::Alpha,
            16,
            Some(modulate),
        ),
    ] {
        cases.push(ColourProbe {
            name,
            destination: [111, 151, 191, 213],
            source: [37, 83, 127, alpha],
            blend,
            bind,
            fog: None,
            exact: true,
            framebuffer_alpha: true,
        });
    }

    let mut results = Vec::new();
    results.try_reserve_exact(cases.len()).map_err(other)?;
    for ColourProbe {
        name,
        destination,
        source,
        blend,
        bind,
        fog,
        exact,
        framebuffer_alpha,
    } in cases
    {
        write_fog(fog);
        let mut bytes = Vec::new();
        for (colour, flags) in [
            (
                destination,
                PipelineKey {
                    blend: BlendMode::Opaque,
                    depth_write: false,
                    cull: Cull::None,
                    textured: false,
                    destination_alpha: false,
                    hardware_alpha: false,
                    depth_always: false,
                    alpha_masked: false,
                }
                .shader_flags(AlphaTestPolicy::Off),
            ),
            (
                source,
                PipelineKey {
                    blend,
                    depth_write: false,
                    cull: Cull::None,
                    textured: bind.is_some(),
                    destination_alpha: false,
                    hardware_alpha: false,
                    depth_always: false,
                    alpha_masked: false,
                }
                .shader_flags(AlphaTestPolicy::Off)
                    | if fog.is_some() { FLAG_FOGGED } else { 0 }
                    | if framebuffer_alpha {
                        FLAG_FRAMEBUFFER_ALPHA
                    } else {
                        0
                    },
            ),
        ] {
            for point in [[-3.0f32, -1.0], [3.0, -1.0], [0.0, 3.0]] {
                for value in [point[0], point[1], 0.0] {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
                bytes.extend_from_slice(&0.5f32.to_le_bytes());
                bytes.extend_from_slice(&0.5f32.to_le_bytes());
                bytes.extend_from_slice(&colour);
                bytes.extend_from_slice(&flags.to_le_bytes());
                bytes.extend_from_slice(&[0u8; VERTEX_STRIDE_BYTES - 28]);
            }
        }
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("colour check vertices"),
            contents: &bytes,
            usage: wgpu::BufferUsages::VERTEX,
        });
        let opaque = PipelineKey {
            blend: BlendMode::Opaque,
            depth_write: false,
            cull: Cull::None,
            textured: false,
            destination_alpha: false,
            hardware_alpha: false,
            depth_always: false,
            alpha_masked: false,
        };
        let key = PipelineKey {
            blend,
            depth_write: false,
            cull: Cull::None,
            textured: bind.is_some(),
            destination_alpha: false,
            hardware_alpha: false,
            depth_always: false,
            alpha_masked: false,
        };
        for wanted in [opaque, key] {
            pipelines.entry(wanted).or_insert_with(|| make(wanted));
        }
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("colour check"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_bind_group(0, &camera_bind, &[]);
            pass.set_bind_group(2, snapshot.feedback_bind(), &[]);
            pass.set_vertex_buffer(0, vertices.slice(..));
            let neutral = library
                .bind(0)
                .ok_or_else(|| other("neutral material missing"))?;
            pass.set_pipeline(
                pipelines
                    .get(&opaque)
                    .ok_or_else(|| other("colour check pipeline missing"))?,
            );
            pass.set_bind_group(1, neutral, &[]);
            pass.draw(0..3, 0..1);
        }
        // Read the stored destination left by the opaque triangle, just as
        // the live scene does at each Alpha primitive boundary.
        if key.exact_alpha() && fetch.is_none() {
            snapshot.capture(&mut encoder, &snapshot_source, None)?;
        }
        {
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("colour check source"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: resolved_view.as_ref(),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_bind_group(0, &camera_bind, &[]);
            pass.set_bind_group(2, snapshot.feedback_bind(), &[]);
            pass.set_vertex_buffer(0, vertices.slice(..));
            let material = library
                .bind(bind.unwrap_or(0))
                .ok_or_else(|| other("test material missing"))?;
            pass.set_pipeline(
                pipelines
                    .get(&key)
                    .ok_or_else(|| other("colour check pipeline missing"))?,
            );
            pass.set_bind_group(1, material, &[]);
            pass.draw(3..6, 0..1);
        }
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("colour check readback"),
            size: u64::from(SIZE) * u64::from(SIZE) * 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            resolved.as_ref().unwrap_or(&target).as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(SIZE * 4),
                    rows_per_image: None,
                },
            },
            target.size(),
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(other)?;
        receiver.recv().map_err(other)?.map_err(other)?;
        let mapped = readback.slice(..).get_mapped_range().map_err(other)?;
        let centre = (SIZE as usize / 2) * (SIZE as usize) * 4 + (SIZE as usize / 2) * 4;
        let observed: [u8; 3] = mapped
            .get(centre..centre + 3)
            .and_then(|slice| <[u8; 3]>::try_from(slice).ok())
            .ok_or_else(|| other("colour check readback is short"))?;
        let observed_alpha = *mapped
            .get(centre + 3)
            .ok_or_else(|| other("colour check alpha readback is short"))?;
        drop(mapped);
        readback.unmap();

        // The GS expectation, in integer arithmetic.
        let texel = match bind {
            Some(index) if index == modulate => [64i32, 128, 255, 128],
            Some(_) => [200i32, 200, 200, 128],
            None => [0i32; 4],
        };
        let mut expected = [0u8; 3];
        for channel in 0..3 {
            let cf = i32::from(source[channel]);
            // MODULATE for a textured record, the plain 0..255 scale otherwise.
            let mut cs = match bind {
                Some(_) => ((texel[channel] * cf) >> 7).min(255),
                None => cf.min(255),
            };
            // Then the fog stage, before the pixel tests and the blend.
            if let Some((f, colour)) = fog {
                cs = i32::from(lycoris_render::fog::blend_channel(
                    cs.clamp(0, 255) as u8,
                    colour[channel],
                    f as u8,
                ));
            }
            let cd = i32::from(destination[channel]);
            let alpha = match bind {
                Some(_) => ((texel[3] * i32::from(source[3])) >> 7).min(255),
                None => i32::from(source[3]),
            };
            expected[channel] = match blend {
                BlendMode::Opaque => cs.clamp(0, 255) as u8,
                // (Cs - Cd) * As >> 7 + Cd
                BlendMode::Alpha => gs_blend(cs, cd, alpha, cd),
                BlendMode::DestinationAdd => gs_blend(cd, 0, alpha, cd),
                // (Cs - 0) * As >> 7 + Cd
                BlendMode::Add => gs_blend(cs, 0, alpha, cd),
                // (0 - Cs) * As >> 7 + Cd
                BlendMode::Subtract => gs_blend(0, cs, alpha, cd),
                // (Cs - 0) * As >> 7 + 0
                BlendMode::Source => gs_blend(cs, 0, alpha, 0),
            };
        }
        let alpha = match bind {
            Some(_) => ((texel[3] * i32::from(source[3])) >> 7).min(255) as u8,
            None => source[3],
        };
        let expected_alpha = alpha | if framebuffer_alpha { 128 } else { 0 };
        if observed_alpha != expected_alpha {
            return Err(other(format!(
                "{name}: framebuffer alpha {observed_alpha} differs from native byte {expected_alpha}"
            )));
        }
        results.push(ColourCase {
            name,
            expected,
            observed,
            exact,
        });
    }
    Ok(results)
}

/// The inspection volume's near plane in view-depth units.
///
/// `inspection_camera` builds `clip.z = 0.5 * (view_row2 . p) + 0.5`, so the
/// wgpu near plane `clip.z >= 0` is `view_row2 . p >= -1`.
pub const NEAR_Z: f32 = -1.0;

#[must_use]
pub fn clip_policy(camera: Option<&GameCamera>) -> ClipPolicy {
    match camera {
        Some(camera) => camera.clip_policy(),
        None => ClipPolicy::EngineFrustum {
            near_z: NEAR_Z,
            screen_scales: None,
            scissor_depth: None,
        },
    }
}

#[must_use]
pub fn camera_eye(camera: &GameCamera) -> [f32; 3] {
    let world = camera.world();
    [world[0][3], world[1][3], world[2][3]]
}

/// A finite eye for the orthographic Models inspection orbit.
///
/// The orbit has a direction and fitted extent but no perspective origin. This
/// places an eye far behind the fitted centre along its current view direction,
/// so both the established depth key and the sphere-map reflection respond to each
/// orbit rotation without inventing a package-space camera.
fn inspection_eye(center: [f32; 3], view_rows: &[[f32; 4]; 4]) -> io::Result<[f32; 3]> {
    let row = view_rows.get(2).ok_or_else(|| other("view has no row 2"))?;
    let scale = (row[0] * row[0] + row[1] * row[1] + row[2] * row[2]).sqrt();
    if !scale.is_finite() || scale <= 0.0 {
        return Err(other("view row 2 is degenerate"));
    }
    let distance = 1000.0 / scale;
    Ok(std::array::from_fn(|axis| {
        center[axis] - row[axis] / scale * distance
    }))
}

/// The bust-up context's camera for one published slot and one anchor node.
///
/// Free rather than a method so it can be pinned against reference words
/// with no GPU: see
/// `crate::scene_pass::bustup_tests::the_bustup_camera_reproduces_the_captured_screen_matrix`.
fn bustup_camera(
    builds: &[PackageBuild],
    slot: u8,
) -> io::Result<Option<(GameCamera, BustupDraw)>> {
    let Some(build) = builds
        .iter()
        .find(|build| build.bustup.is_some_and(|draw| draw.slot == slot))
    else {
        return Ok(None);
    };
    let Some(draw) = build.bustup else {
        return Ok(None);
    };
    let node = build.bustup_node.unwrap_or([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]);
    Ok(Some((bustup_game_camera(&draw, &node)?, draw)))
}

/// `node` is the anchor's whole world matrix: the camera position parents the
/// slot's hierarchical object to it, so a posed anchor rotation turns the
/// camera with it.
pub fn bustup_game_camera(
    draw: &BustupDraw,
    node: &lycoris_assets::skin::MatrixRows,
) -> io::Result<GameCamera> {
    let (width, height) = lycoris_engine::message::bustup::DISPLAY_BUFFER;
    let configured =
        lycoris_engine::message::bustup::BustupCamera::configure(width, height, draw.widescreen);

    let mut state =
        lycoris_assets::camera::CameraProjectionState::background_defaults(width, height);
    state.angle_260 = configured.field_of_view;
    state.ratio_27c = configured.aspect;
    let placement = lycoris_render::view::ScreenPlacement {
        centre_284: lycoris_engine::message::bustup::PROJECTION_CENTRE,
        centre_288: lycoris_engine::message::bustup::PROJECTION_CENTRE,

        shake_3f0: draw.nudge[0],
        shake_3f4: draw.nudge[1],
        #[expect(
            clippy::cast_precision_loss,
            reason = "the two GS depths are 24-bit integers"
        )]
        depth_3cc: configured.gs_z_min as f32,
        #[expect(
            clippy::cast_precision_loss,
            reason = "the two GS depths are 24-bit integers"
        )]
        depth_3d0: configured.gs_z_max as f32,
    };

    // Hierarchical object at (0, -offset.y, 0) in the anchor's frame, turned
    // by the offset record's rotation (Euler angles to a quaternion); camera
    // at (0, 0, offset.z) in that object's, with the constructor's yaw pi. The
    // character offset zeroes the rotation unless offset flag +0x10 bit 4
    // (variant bit 6) is set; slot 1 negates its y.
    let [x, y, z] = draw.rotation;
    let rotation = if draw.slot == 1 {
        [x, -y, z]
    } else {
        [x, y, z]
    };
    let posture = if rotation == [0.0; 3] {
        [0.0, 0.0, 0.0, 1.0]
    } else {
        lycoris_engine::particles::frame::euler_quaternion(rotation)?
    };
    let hierarchical = lycoris_assets::transform::multiply_rows(
        node,
        &lycoris_assets::transform::quaternion_translation_rows(
            posture,
            [0.0, -draw.offset[1], 0.0],
        ),
    );
    let world = lycoris_assets::transform::multiply_rows(
        &hierarchical,
        &[
            [-1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, -1.0, draw.offset[2]],
            [0.0, 0.0, 0.0, 1.0],
        ],
    );
    GameCamera::new(&state, placement, &world)
}

/// `clip` with a restricted presentation viewport folded into it, so a pass
/// that has no viewport of its own lands on the same pixels.
///
/// This is the viewport transform written in NDC, not a projection change:
/// `set_viewport([x, y, w, h])` maps `pixel_x = (ndc_x*0.5 + 0.5)*w + x`, whose
/// whole-target NDC is `ndc_x * (w/width) + (w + 2x - width)/width` (y alike,
/// with the row flip on both sides). Rows 0 and 1 pick up that scale and
/// offset against row 3; with the viewport equal to the target this is the
/// identity. The shadow counter pass needs it: it sets a scissor per volume
/// but no viewport, so a letterboxed frame would otherwise stretch every
/// volume across the full target.
pub fn letterbox_clip(
    clip: &lycoris_assets::skin::MatrixRows,
    viewport: Option<[u32; 4]>,
    target: [u32; 2],
) -> io::Result<lycoris_assets::skin::MatrixRows> {
    let Some([x, y, width, height]) = viewport else {
        return Ok(*clip);
    };
    let [full_width, full_height] = target;
    if width == 0 || height == 0 || full_width == 0 || full_height == 0 {
        return Err(other("empty letterbox rectangle"));
    }
    if viewport == Some([0, 0, full_width, full_height]) {
        return Ok(*clip);
    }
    let axis = |span: u32, offset: u32, full: u32, flip: bool| {
        let (span, offset, full) = (span as f32, offset as f32, full as f32);
        let shift = if flip {
            (full - span - 2.0 * offset) / full
        } else {
            (span + 2.0 * offset - full) / full
        };
        (span / full, shift)
    };
    let (scale_x, shift_x) = axis(width, x, full_width, false);
    let (scale_y, shift_y) = axis(height, y, full_height, true);
    let row = |source: &[f32; 4], scale: f32, shift: f32| -> [f32; 4] {
        std::array::from_fn(|column| source[column] * scale + clip[3][column] * shift)
    };
    let result = [
        row(&clip[0], scale_x, shift_x),
        row(&clip[1], scale_y, shift_y),
        clip[2],
        clip[3],
    ];
    if !result.iter().flatten().all(|value| value.is_finite()) {
        return Err(other("letterbox clip overflow"));
    }
    Ok(result)
}

/// Alpha pipelines that blend through framebuffer fetch, when this device
/// passed its check for `samples` (`fetch`); otherwise Alpha keeps its snapshot
/// paths.
#[cfg_attr(not(target_vendor = "apple"), allow(unused_variables))]
fn fetch_pipelines(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    admission: Option<&ordered_alpha_admission::Owner>,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    samples: u32,
    extra: &[PipelineKey],
) -> Option<BTreeMap<PipelineKey, wgpu::RenderPipeline>> {
    #[cfg(target_vendor = "apple")]
    {
        let module = admission?.fetch_module(samples, || fetch::qualify(device, queue, samples))?;
        Some(
            pipeline_keys()
                .chain(extra.iter().copied())
                .filter(|key| key.exact_alpha())
                .map(|key| {
                    let pipeline = build_pipeline_with(
                        device,
                        layout,
                        shader,
                        (&module, FETCH_ENTRY),
                        key,
                        samples,
                        wgpu::StencilState::default(),
                    );
                    (key, pipeline)
                })
                .collect(),
        )
    }
    #[cfg(not(target_vendor = "apple"))]
    None
}

/// Ask for the device feature framebuffer fetch needs (Metal only).
pub(crate) fn request_framebuffer_fetch(setup: &mut egui_wgpu::WgpuSetupCreateNew) {
    if !cfg!(target_vendor = "apple") {
        return;
    }
    let ordinary = std::sync::Arc::clone(&setup.device_descriptor);
    setup.device_descriptor = std::sync::Arc::new(move |adapter| {
        let mut descriptor = ordinary(adapter);
        if adapter.get_info().backend == wgpu::Backend::Metal
            && adapter
                .features()
                .contains(wgpu::Features::PASSTHROUGH_SHADERS)
        {
            descriptor.required_features |= wgpu::Features::PASSTHROUGH_SHADERS;
        }
        descriptor
    });
}

/// Front-face winding in the framebuffer's downward-pointing Y axis.
/// [`blend::SCREEN_FRONT_FACE`] uses the same coordinate convention, so its
/// winding needs no inversion. `LYCORIS_SCENE_FRONT_FACE=legacy` enables the
/// opposite winding for diagnostic comparisons.
fn front_face() -> wgpu::FrontFace {
    if std::env::var_os("LYCORIS_SCENE_FRONT_FACE").is_some_and(|value| value == "legacy") {
        return wgpu::FrontFace::Cw;
    }
    match blend::SCREEN_FRONT_FACE {
        blend::ScreenWinding::CounterClockwise => wgpu::FrontFace::Ccw,
        blend::ScreenWinding::Clockwise => wgpu::FrontFace::Cw,
    }
}

fn build_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    key: PipelineKey,
    sample_count: u32,
) -> wgpu::RenderPipeline {
    if key.hardware_alpha_blend() && dual_source_blending(device) {
        let dual = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene pass dual-source Alpha"),
            source: wgpu::ShaderSource::Wgsl(dual_alpha_shader_source(sample_count).into()),
        });
        return build_pipeline_with(
            device,
            layout,
            shader,
            (&dual, "fs_dual_alpha"),
            key,
            sample_count,
            wgpu::StencilState::default(),
        );
    }
    build_pipeline_with(
        device,
        layout,
        shader,
        (shader, key.fragment_entry()),
        key,
        sample_count,
        wgpu::StencilState::default(),
    )
}

/// The two pipelines a multisampled Alpha layer draws with: once per pixel
/// where the destination's samples agree, marking the samples it writes with
/// the layer's stencil reference, then per sample on the samples left.
fn build_alpha_stage_pipelines(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    key: PipelineKey,
    sample_count: u32,
) -> [wgpu::RenderPipeline; 2] {
    let stencil = |compare, pass_op, write_mask| {
        let face = wgpu::StencilFaceState {
            compare,
            fail_op: wgpu::StencilOperation::Keep,
            depth_fail_op: wgpu::StencilOperation::Keep,
            pass_op,
        };
        wgpu::StencilState {
            front: face,
            back: face,
            read_mask: 0xFF,
            write_mask,
        }
    };
    let mark = stencil(
        wgpu::CompareFunction::Always,
        wgpu::StencilOperation::Replace,
        0xFF,
    );
    let unmarked = stencil(
        wgpu::CompareFunction::NotEqual,
        wgpu::StencilOperation::Keep,
        0,
    );
    [
        build_pipeline_with(
            device,
            layout,
            shader,
            (shader, "fs_feedback_pixel"),
            key,
            sample_count,
            mark,
        ),
        build_pipeline_with(
            device,
            layout,
            shader,
            (shader, key.fragment_entry()),
            key,
            sample_count,
            unmarked,
        ),
    ]
}

/// Which pipeline [`ScenePass::encode_draws`] binds for an Alpha key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AlphaStage {
    /// The key's own pipeline.
    Whole,
    /// Once per pixel where the destination samples agree.
    Pixel,
    /// Per sample, on the samples the pixel stage did not mark.
    Edges,
}

/// [`build_pipeline`] with another fragment stage and stencil state.
fn build_pipeline_with(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fragment: (&wgpu::ShaderModule, &str),
    key: PipelineKey,
    sample_count: u32,
    stencil: wgpu::StencilState,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("scene record"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: VERTEX_STRIDE,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3, 1 => Float32x2, 2 => Uint8x4, 3 => Uint32,
                    4 => Float32x3, 5 => Float32x4
                ],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: fragment.0,
            entry_point: Some(fragment.1),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: COLOUR_FORMAT,
                blend: if key.hardware_alpha_blend() && !dual_source_blending(device) {
                    // One source: its alpha is the coefficient, so the frame
                    // keeps its alpha byte.
                    Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    })
                } else {
                    key.blend_state()
                },
                write_mask: if key.alpha_masked {
                    wgpu::ColorWrites::COLOR
                } else {
                    wgpu::ColorWrites::ALL
                },
            })],
        }),
        primitive: wgpu::PrimitiveState {
            cull_mode: match key.cull {
                Cull::None => None,
                Cull::Back => Some(wgpu::Face::Back),
            },
            front_face: front_face(),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(key.depth_write),
            // The dominant savestate TEST_1 is ZTST = GEQUAL, which passes on
            // equality; with a forward depth that is LessEqual, and a coplanar
            // second pass depends on it.
            // Diagnostic only: map-only 731 has no other additive objects,
            // allowing cloud fragment survival to be isolated without changing
            // geometry, blending, textures or the authored no-write mask.
            depth_compare: Some(if key.depth_always {
                wgpu::CompareFunction::Always
            } else if key.blend == BlendMode::Add
                && !key.depth_write
                && std::env::var_os("LYCORIS_ADDITIVE_DEPTH_ALWAYS_PROBE").is_some()
            {
                wgpu::CompareFunction::Always
            } else {
                wgpu::CompareFunction::LessEqual
            }),
            stencil,
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: sample_count,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

/// Which paint items a package's [`ScenePackage::hidden_nodes`] removes.
///
/// `identities` is one `(FSS tree ordinal, node index)` per item in submission
/// order, the tree being `None` for an item `join_items` could not attribute to
/// a tree (a standalone FPS package). An item with no tree is never hidden: a
/// hide names a tree, and dropping an item on the node index alone would remove
/// the same-numbered node of a *different* tree.
///
/// Pure, so the rule is testable without a device.
fn hidden_item_mask(identities: &[(Option<usize>, u32)], hidden: &[(usize, u32)]) -> Vec<bool> {
    identities
        .iter()
        .map(|(tree, node)| tree.is_some_and(|tree| hidden.contains(&(tree, *node))))
        .collect()
}

/// Pair every paint item with the assembled instance and mesh it came from.
///
/// `scene::build_package` visits FSS segments in package order and, inside
/// each, nodes in ascending index; `assembly::prepare` walks the same trees in
/// the same order and stamps each instance with its own `(tree segment, node)`.
/// The paint list carries the node index but not the tree, so the tree is
/// recovered by advancing whenever the node index falls, and **every** pairing
/// is then verified against the mesh's own triangle count. A pairing that does
/// not verify is an error, never a guess.
fn join_items(
    segments: &[chain::Segment<'_>],
    instances: &[lycoris_assets::assembly::Instance<'_>],
    list: &PaintList,
) -> io::Result<Vec<(usize, usize)>> {
    let trees: Vec<usize> = segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
        .map(|(index, _)| index)
        .collect();
    let mut by_attachment: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for (index, instance) in instances.iter().enumerate() {
        if let Some(source) = instance.attachment {
            by_attachment.insert((source.tree_segment, source.node), index);
        }
    }
    let mut output = Vec::new();
    output.try_reserve_exact(list.items.len()).map_err(other)?;
    let mut cursor = 0usize;
    let mut previous: Option<u32> = None;
    for item in &list.items {
        if previous.is_some_and(|node| item.node_index < node) {
            cursor += 1;
        }
        previous = Some(item.node_index);
        let node = usize::try_from(item.node_index).map_err(other)?;
        let record = usize::try_from(item.record_index).map_err(other)?;
        let mut found = None;
        let mut candidate = cursor;
        while candidate < trees.len() {
            let Some(&tree) = trees.get(candidate) else {
                break;
            };
            if let Some(&index) = by_attachment.get(&(tree, node))
                && instances
                    .get(index)
                    .and_then(|instance| instance.prepared.meshes.get(record))
                    .is_some_and(|mesh| {
                        mesh.geometry.triangles.len() as u64 == u64::from(item.triangles)
                    })
            {
                cursor = candidate;
                found = Some(index);
                break;
            }
            candidate += 1;
        }
        let index = found.ok_or_else(|| {
            other(format!(
                "paint item node {node} record {record} matched no assembled mesh with {} triangles",
                item.triangles
            ))
        })?;
        output.push((index, record));
    }
    Ok(output)
}

fn standalone_items(
    segments: &[chain::Segment<'_>],
    instances: &[lycoris_assets::assembly::Instance<'_>],
    list: &mut PaintList,
    diagnostics: &mut Vec<String>,
    model_index: u32,
) -> io::Result<Vec<(usize, usize)>> {
    diagnostics.push("package has no FSS tree; records submitted in FPS file order".to_owned());
    let mut output = Vec::new();
    for (index, instance) in instances.iter().enumerate() {
        let segment = segments
            .get(instance.segment_index)
            .ok_or_else(|| other("standalone instance names no segment"))?;
        let records = fps::records(segment, 65536)?;
        let states = blend::mesh_states(
            segment.data,
            &records,
            lycoris_render::blend::UnnamedAlphaPolicy::default(),
        )?;
        let header = fps::transparency_header(segment).ok();
        let partitioned =
            header.is_some_and(|h| h.kind_3c == 0 && (h.field_04 != 0 || h.flags_54 & 1 != 0));
        let paint_bucket = bucket::assign(bucket::BucketInputs {
            header,
            ..Default::default()
        })?;
        let scissoring = segment
            .data
            .get(scene::SCISSORING)
            .is_some_and(|value| *value != 0);
        for (record_index, mesh) in instance.prepared.meshes.iter().enumerate() {
            let state = states.get(record_index).copied().flatten();
            let textured = state.is_none_or(|state| state.textured);
            let texture = if textured {
                mesh.material
                    .and_then(|slot| instance.prepared.materials.get(slot))
                    .map(|record| lycoris_render::paint::TextureBinding {
                        reference: record.texture,
                        local_entry: None,
                    })
            } else {
                None
            };
            list.items.try_reserve(1).map_err(other)?;
            list.items.push(DrawItem {
                name: None,
                model_index,
                node_index: 0,
                record_index: u32::try_from(record_index).map_err(other)?,
                render_pass: 0,
                clone_passes: 0,
                bucket: paint_bucket,
                blend: state.map_or(BlendMode::Opaque, |state| state.blend),
                texture,
                triangles: u32::try_from(mesh.geometry.triangles.len()).map_err(other)?,
                inherits_state: state.is_none(),
                textured,
                two_sided: state.is_none_or(|state| state.two_sided),
                zmsk: state.map(|state| state.zmsk),
                lit: false,
                scissoring,
                second_pass: false,
                uv_source: UvSource::Stored,
                shadow: false,
                screen_locked: false,
                colour_sum: 0.0,
                sphere: None,
                forced_sort_depth: None,
                transparent_tail: partitioned
                    && mesh
                        .material
                        .and_then(|slot| instance.prepared.materials.get(slot))
                        .is_some_and(|m| m.raw[0x66] & 0x20 != 0),
            });
            output.try_reserve(1).map_err(other)?;
            output.push((index, record_index));
        }
    }
    Ok(output)
}

#[cfg(test)]
#[path = "../tests/unit/scene_pass/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/scene_pass/bustup_tests.rs"]
mod bustup_tests;

#[cfg(test)]
include!("../tests/unit/scene_pass/helpers.rs");
