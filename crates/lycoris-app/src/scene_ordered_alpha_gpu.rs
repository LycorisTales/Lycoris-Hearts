//! Bounded ordered Alpha storage/mask engine. No scene scheduling or GPU waits.
use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu::{self, util::DeviceExt};
use std::{
    io,
    sync::{Arc, Mutex, PoisonError},
};

/// Acceptance mask render targets per batch. Each RGBA16Float target holds
/// four exact 11-bit lanes; four targets are WebGPU's guaranteed 32 bytes of
/// colour attachments per sample.
pub(crate) const MASK_TARGETS: usize = 4;
pub(crate) const PRIMITIVES_PER_TARGET: usize = 44;
pub(crate) const MAX_PRIMITIVES: usize = PRIMITIVES_PER_TARGET * MASK_TARGETS;
// The collector's output struct and the replay's texture bindings name each
// target; keep them in step with this count.
const _: () = assert!(MASK_TARGETS == 4);
/// The projected collector's per-primitive flatten rows: the largest uniform.
pub(crate) const PROJECTED_UNIFORM_BYTES: usize = MAX_PRIMITIVES * 64;
pub(crate) const SOURCE_BYTES: u64 = 64 * 1024 * 1024;
/// One stored source pixel: four 16-bit lanes. `shade_fragment` floors every
/// lane and caps it at 255, so each is a whole number that a 16-bit lane holds
/// exactly; four f32 lanes (16 bytes) halved how many primitives one arena fill
/// could take, and each extra batch repeats the mask clear and replay. The
/// collector shades once per pixel, as an ordinary multisampled draw does, so
/// a pixel holds one record at any sample count; the masks stay per sample.
/// Every sample of a pixel then replays the same sources, and a sample whose
/// masks and starting colour repeat the previous sample's takes its result.
pub(crate) const SOURCE_RECORD_BYTES: u64 = 8;

/// The source-arena bytes one primitive's footprint fills: one record per
/// pixel at any sample count. `None` when the size overflows.
pub(crate) fn footprint_source_bytes(rect: [u32; 4]) -> Option<u64> {
    u64::from(rect[2])
        .checked_mul(u64::from(rect[3]))?
        .checked_mul(SOURCE_RECORD_BYTES)
}

/// Per-primitive flatten rows of the projected collector, by its instance
/// ordinal. A grouped draw's primitives share one record and thus one light.
pub(crate) const PROJECTED_ROWS: &str = "ordered_projected.rows[instance_ordinal]";
const PROJECTED: &str = r#"
struct OrderedProjected { rows: array<array<vec4<f32>, 4>, ORDERED_PRIMITIVES> }
@group(3) @binding(3) var<uniform> ordered_projected: OrderedProjected;
"#;
const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Encoded in primitive.data.z for the integer replay shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Equation {
    Alpha = 0,
    Add = 1,
    DestinationAdd = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Footprint {
    pub rect: [u32; 4],
    pub fba: bool,
    pub equation: Equation,
    /// TEST_1 DATE=1, DATM=1: the replay skips this primitive where the
    /// destination alpha byte it meets is below 128.
    pub date: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct BatchPlan {
    pub first: usize,
    pub footprints: Vec<Footprint>,
    pub bases: Vec<u32>,
    pub region: [u32; 4],
    pub source_bytes: u64,
}

fn error(message: impl std::fmt::Display) -> io::Error {
    io::Error::other(message.to_string())
}

pub(crate) fn union(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let low = [a[0].min(b[0]), a[1].min(b[1])];
    let high = [
        (a[0] + a[2]).max(b[0] + b[2]),
        (a[1] + a[3]).max(b[1] + b[3]),
    ];
    [low[0], low[1], high[0] - low[0], high[1] - low[1]]
}

pub(crate) fn validate_rect(rect: [u32; 4], size: [u32; 2]) -> io::Result<()> {
    if rect[2] == 0
        || rect[3] == 0
        || rect[0].checked_add(rect[2]).is_none_or(|end| end > size[0])
        || rect[1].checked_add(rect[3]).is_none_or(|end| end > size[1])
    {
        return Err(error(
            "ordered Alpha rectangle is empty, overflowing, or outside its target",
        ));
    }
    Ok(())
}

/// Preflight every allocation/address before a capture can mutate real depth.
/// An oversized input returns an error; it is never dropped or truncated.
pub(crate) fn plan_batches(
    size: [u32; 2],
    samples: u32,
    footprints: &[Footprint],
    budget: u64,
) -> io::Result<Vec<BatchPlan>> {
    if !matches!(samples, 1 | 2 | 4 | 8)
        || size.contains(&0)
        || budget == 0
        || budget > SOURCE_BYTES
    {
        return Err(error("ordered Alpha target/sample/budget is invalid"));
    }
    let mut result: Vec<BatchPlan> = Vec::new();
    for (index, &footprint) in footprints.iter().enumerate() {
        validate_rect(footprint.rect, size)?;
        let bytes = footprint_source_bytes(footprint.rect)
            .ok_or_else(|| error("ordered Alpha source size overflow"))?;
        if bytes > budget {
            return Err(error(
                "one ordered Alpha primitive exceeds the preflight source arena",
            ));
        }
        let append = result.last().is_some_and(|batch| {
            batch.footprints.len() < MAX_PRIMITIVES
                && batch
                    .source_bytes
                    .checked_add(bytes)
                    .is_some_and(|n| n <= budget)
        });
        if !append {
            result.push(BatchPlan {
                first: index,
                footprints: Vec::new(),
                bases: Vec::new(),
                region: footprint.rect,
                source_bytes: 0,
            });
        }
        let batch = result.last_mut().expect("just created or existing batch");
        batch
            .bases
            .push(u32::try_from(batch.source_bytes / SOURCE_RECORD_BYTES).map_err(error)?);
        batch.region = union(batch.region, footprint.rect);
        batch.footprints.push(footprint);
        batch.source_bytes += bytes;
    }
    Ok(result)
}

fn specialize(source: &str, samples: u32) -> String {
    let (texture, parameter, index) = if samples > 1 {
        (
            "texture_multisampled_2d<f32>",
            ", @builtin(sample_index) gs_sample: u32",
            "i32(gs_sample)",
        )
    } else {
        ("texture_2d<f32>", "", "0")
    };
    primitive_count(source)
        .replace("GS_DESTINATION_TEXTURE", texture)
        .replace("GS_SAMPLE_PARAM", parameter)
        .replace("GS_SAMPLE_INDEX", index)
        .replace("GS_SAMPLE_COUNT", &format!("{}u", samples.max(1)))
}

fn primitive_count(source: &str) -> String {
    source.replace("ORDERED_PRIMITIVES", &MAX_PRIMITIVES.to_string())
}

pub(crate) fn collector_source(scene: &str, samples: u32) -> io::Result<String> {
    let anchors = [
        "    @location(5) view_depth: f32,",
        "fn vs_main(\n",
        "    output.flags = flags;",
    ];
    for anchor in anchors {
        if scene.matches(anchor).count() != 1 {
            return Err(error("ordered Alpha production shader anchor changed"));
        }
    }
    let source = scene
        .replace(
            anchors[0],
            &format!(
                "{}\n    @location(6) @interpolate(flat) ordinal: u32,",
                anchors[0]
            ),
        )
        .replace(
            anchors[1],
            "fn vs_main(\n    @builtin(instance_index) instance_ordinal: u32,\n",
        )
        .replace(
            anchors[2],
            &format!("{}\n    output.ordinal = instance_ordinal;", anchors[2]),
        );
    Ok(specialize(&(source + COLLECT), samples))
}

/// Use the optional builtin only on a device created with PRIMITIVE_INDEX.
/// The ordinary source remains the reference for devices without the feature.
fn grouped_collector_source(scene: &str, samples: u32) -> io::Result<String> {
    let source = collector_source(scene, samples)?;
    let entry = "fn fs_ordered_collect(input: VertexOutput";
    let ordinal = "let ordinal = input.ordinal;";
    if source.matches(entry).count() != 1 || source.matches(ordinal).count() != 1 {
        return Err(error("ordered Alpha grouped shader anchor changed"));
    }
    Ok("enable primitive_index;\n".to_owned()
        + &source
            .replace(entry, "fn fs_ordered_collect(input: VertexOutput, @builtin(primitive_index) primitive_index: u32")
            .replace(ordinal, "let ordinal = input.ordinal + primitive_index;"))
}

const PARAMS: &str = r#"
struct Primitive { rect: vec4<u32>, data: vec4<u32> }
struct Batch { size: vec4<u32>, region: vec4<u32>, primitives: array<Primitive, ORDERED_PRIMITIVES> }
"#;
const COLLECT: &str = r#"
struct OrderedPrimitive { rect: vec4<u32>, data: vec4<u32> }
struct OrderedBatch { size: vec4<u32>, region: vec4<u32>, primitives: array<OrderedPrimitive, ORDERED_PRIMITIVES> }
struct OrderedMask {
    @location(0) target0: vec4<f32>,
    @location(1) target1: vec4<f32>,
    @location(2) target2: vec4<f32>,
    @location(3) target3: vec4<f32>,
}
@group(3) @binding(0) var<storage, read_write> ordered_sources: array<vec2<u32>>;
@group(3) @binding(1) var<uniform> ordered_batch: OrderedBatch;
// Pixels this batch shaded; the replay skips the rest of its region.
@group(3) @binding(2) var<storage, read_write> ordered_hits: array<u32>;
@fragment fn fs_ordered_collect(input: VertexOutput) -> OrderedMask {
    let source = shade_fragment(input);
    // A smooth cut-out's edge: the collector keeps whole pixels, at the
    // threshold (half coverage).
    if cutout_coverage <= 0.5 {
        discard;
    }
    let pixel = vec2<u32>(input.clip.xy);
    ordered_hits[pixel.y * ordered_batch.size.x + pixel.x] = 1u;
    let ordinal = input.ordinal;
    let primitive = ordered_batch.primitives[ordinal];
    let relative = pixel - primitive.rect.xy;
    let address = primitive.data.x + relative.y * primitive.rect.z + relative.x;
    // Whole-number lanes (floor/min in shade_fragment): 16 bits hold them.
    let lanes = bitcast<vec4<u32>>(clamp(vec4<i32>(source), vec4(-32768), vec4(32767)))
        & vec4(0xFFFFu);
    ordered_sources[address] = vec2(lanes.x | (lanes.y << 16u), lanes.z | (lanes.w << 16u));
    // Ordinal = target * 44 + lane * 11 + bit. Every other target adds zero.
    let slot = ordinal / 44u;
    let local = ordinal % 44u;
    let lane = local / 11u;
    let bit = f32(1u << (local % 11u));
    let value = vec4(select(0.0, bit, lane == 0u), select(0.0, bit, lane == 1u),
                     select(0.0, bit, lane == 2u), select(0.0, bit, lane == 3u));
    var mask: OrderedMask;
    mask.target0 = select(vec4(0.0), value, slot == 0u);
    mask.target1 = select(vec4(0.0), value, slot == 1u);
    mask.target2 = select(vec4(0.0), value, slot == 2u);
    mask.target3 = select(vec4(0.0), value, slot == 3u);
    return mask;
}
"#;
const INIT: &str = r#"
@group(0) @binding(0) var initial: GS_DESTINATION_TEXTURE;
@group(0) @binding(1) var<storage, read_write> colours: array<u32>;
@group(0) @binding(2) var<storage, read_write> touched: array<u32>;
@group(0) @binding(3) var<uniform> batch: Batch;
@group(0) @binding(4) var<storage, read_write> hits: array<u32>;
@compute @workgroup_size(8, 8)
fn initialize(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= batch.region.zw) { return; }
    let pixel = id.xy + batch.region.xy;
    let address = pixel.y * batch.size.x + pixel.x;
    touched[address] = 0u;
    hits[address] = 0u;
    for (var gs_sample = 0u; gs_sample < batch.size.z; gs_sample++) {
        colours[address * batch.size.z + gs_sample] =
            pack4x8unorm(textureLoad(initial, vec2<i32>(pixel), GS_SAMPLE_INDEX));
    }
}
"#;
const BLEND: &str = r#"
@group(0) @binding(0) var accepted0: GS_DESTINATION_TEXTURE;
@group(0) @binding(1) var accepted1: GS_DESTINATION_TEXTURE;
@group(0) @binding(2) var accepted2: GS_DESTINATION_TEXTURE;
@group(0) @binding(3) var accepted3: GS_DESTINATION_TEXTURE;
@group(0) @binding(4) var<storage, read> sources: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read_write> colours: array<u32>;
@group(0) @binding(6) var<storage, read_write> touched: array<u32>;
@group(0) @binding(7) var<uniform> batch: Batch;
@group(0) @binding(8) var<storage, read_write> hits: array<u32>;
@compute @workgroup_size(8, 8)
fn blend(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= batch.region.zw) { return; }
    let pixel = id.xy + batch.region.xy;
    let pixel_address = pixel.y * batch.size.x + pixel.x;
    // No collector fragment here: every mask is zero. Clear for the next batch.
    if hits[pixel_address] == 0u { return; }
    hits[pixel_address] = 0u;
    var written = touched[pixel_address];
    // Targets past the batch's last ordinal hold only the capture's zeros.
    let used = (batch.size.w + 43u) / 44u;
    // One invocation owns this pixel and all stored samples; no touch-bit race.
    // The sources are per pixel, so equal masks over an equal start give the
    // previous sample's result.
    var repeat = false;
    var repeat_masks = array<vec4<u32>, 4>();
    var repeat_start = 0u;
    var repeat_result = 0u;
    for (var gs_sample = 0u; gs_sample < batch.size.z; gs_sample++) {
        var masks = array<vec4<u32>, 4>();
        masks[0] = vec4<u32>(textureLoad(accepted0, vec2<i32>(pixel), GS_SAMPLE_INDEX));
        if used > 1u {
            masks[1] = vec4<u32>(textureLoad(accepted1, vec2<i32>(pixel), GS_SAMPLE_INDEX));
        }
        if used > 2u {
            masks[2] = vec4<u32>(textureLoad(accepted2, vec2<i32>(pixel), GS_SAMPLE_INDEX));
        }
        if used > 3u {
            masks[3] = vec4<u32>(textureLoad(accepted3, vec2<i32>(pixel), GS_SAMPLE_INDEX));
        }
        if all((masks[0] | masks[1] | masks[2] | masks[3]) == vec4<u32>(0u)) { continue; }
        let address = pixel_address * batch.size.z + gs_sample;
        let start = colours[address];
        written |= 1u << gs_sample;
        if repeat && start == repeat_start && all(masks[0] == repeat_masks[0])
            && all(masks[1] == repeat_masks[1]) && all(masks[2] == repeat_masks[2])
            && all(masks[3] == repeat_masks[3]) {
            colours[address] = repeat_result;
            continue;
        }
        var previous = unpack4x8unorm(start);
        // Ascending ordinals: target, then lane, then bit.
        for (var lane = 0u; lane < 16u; lane++) {
            var bits = masks[lane / 4u][lane % 4u];
            while bits != 0u {
                let ordinal = (lane / 4u) * 44u + (lane % 4u) * 11u + firstTrailingBit(bits);
                bits &= bits - 1u;
                let primitive = batch.primitives[ordinal];
                // DATE/DATM1, decided before any write as date_test_passes does.
                if primitive.data.w != 0u && round(previous.a * 255.0) < 128.0 { continue; }
                let relative = pixel - primitive.rect.xy;
                let source_address = primitive.data.x + relative.y * primitive.rect.z + relative.x;
                // Sign-extend the collector's four 16-bit lanes.
                let packed = sources[source_address];
                let source = vec4(bitcast<i32>(packed.x << 16u), bitcast<i32>(packed.x),
                                  bitcast<i32>(packed.y << 16u), bitcast<i32>(packed.y))
                    >> vec4(16u);
                let cs = source.rgb;
                let cd = vec3<i32>(round(previous.rgb * 255.0));
                let alpha = source.a;
                var rgb: vec3<i32>;
                if primitive.data.z == 1u {
                    // The hardware Add path: the truncated source term is a
                    // unorm output (clamped to 0..255) before ONE+ONE.
                    let term = clamp((cs * vec3<i32>(alpha)) >> vec3<u32>(7u),
                                     vec3<i32>(0), vec3<i32>(255));
                    rgb = min(term + cd, vec3<i32>(255));
                } else {
                    // Destination addition uses the result of the preceding primitive
                    // at this sample. Truncate and saturate before the next write.
                    let difference = select(cs - cd, cd, primitive.data.z == 2u);
                    let product = difference * vec3<i32>(alpha);
                    rgb = clamp((product >> vec3<u32>(7u)) + cd, vec3<i32>(0), vec3<i32>(255));
                }
                var alpha_byte = u32(max(alpha, 0));
                if primitive.data.y != 0u { alpha_byte |= 128u; }
                previous = vec4(vec3<f32>(rgb) / 255.0, f32(alpha_byte) / 255.0);
            }
        }
        let result = pack4x8unorm(previous);
        colours[address] = result;
        repeat = true;
        repeat_masks = masks;
        repeat_start = start;
        repeat_result = result;
    }
    touched[pixel_address] = written;
}
"#;
const COMMIT: &str = r#"
@group(0) @binding(0) var<storage, read> colours: array<u32>;
@group(0) @binding(1) var<storage, read> touched: array<u32>;
@group(0) @binding(2) var<uniform> batch: Batch;
@vertex fn fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let points = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(points[index], 0., 1.);
}
@fragment fn commit(@builtin(position) position: vec4<f32> GS_SAMPLE_PARAM) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(position.xy);
    let address = pixel.y * batch.size.x + pixel.x;
    if (touched[address] & (1u << u32(GS_SAMPLE_INDEX))) == 0u { discard; }
    return unpack4x8unorm(colours[address * batch.size.z + u32(GS_SAMPLE_INDEX)]);
}
"#;

fn make_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    resources: &[wgpu::BindingResource<'_>],
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ordered Alpha immutable bindings"),
        layout,
        entries: &resources
            .iter()
            .enumerate()
            .map(|(binding, resource)| wgpu::BindGroupEntry {
                binding: binding as u32,
                resource: resource.clone(),
            })
            .collect::<Vec<_>>(),
    })
}
fn shader(device: &wgpu::Device, source: String) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ordered Alpha"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}
fn compute(
    device: &wgpu::Device,
    source: &str,
    samples: u32,
    entry: &str,
) -> wgpu::ComputePipeline {
    let shader = shader(device, specialize(&(PARAMS.to_string() + source), samples));
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("ordered Alpha compute"),
        layout: None,
        module: &shader,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

fn collector(
    device: &wgpu::Device,
    layouts: &[wgpu::BindGroupLayout; 3],
    samples: u32,
    front_face: wgpu::FrontFace,
    source: String,
    projected: bool,
) -> Collector {
    let buffer = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let mut entries = vec![
        buffer(
            0,
            wgpu::ShaderStages::FRAGMENT,
            wgpu::BufferBindingType::Storage { read_only: false },
        ),
        buffer(
            1,
            wgpu::ShaderStages::FRAGMENT,
            wgpu::BufferBindingType::Uniform,
        ),
        buffer(
            2,
            wgpu::ShaderStages::FRAGMENT,
            wgpu::BufferBindingType::Storage { read_only: false },
        ),
    ];
    if projected {
        entries.push(buffer(
            3,
            wgpu::ShaderStages::VERTEX,
            wgpu::BufferBindingType::Uniform,
        ));
    }
    let gather_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ordered Alpha source and immutable batch"),
        entries: &entries,
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ordered Alpha collector"),
        bind_group_layouts: &[
            Some(&layouts[0]),
            Some(&layouts[1]),
            Some(&layouts[2]),
            Some(&gather_layout),
        ],
        ..Default::default()
    });
    let module = shader(device, source);
    let addition = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    // One variant per mask target: an ordinal's bit lands in its own target
    // only, and the shader's zeros for the other three would add nothing, so
    // their writes are masked off rather than blended (a read and a write of
    // 8 bytes per target per sample, the capture's main cost).
    let targets = |slot: usize| -> Vec<_> {
        (0..MASK_TARGETS)
            .map(|target| {
                Some(wgpu::ColorTargetState {
                    format: MASK_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: addition,
                        alpha: addition,
                    }),
                    write_mask: if target == slot {
                        wgpu::ColorWrites::ALL
                    } else {
                        wgpu::ColorWrites::empty()
                    },
                })
            })
            .collect()
    };
    let pipelines = (0..4 * MASK_TARGETS).map(|variant| (variant % 4, targets(variant / 4))).map(|(key, targets)| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ordered Alpha hardware acceptance"), layout: Some(&layout),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_main"), compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout { array_stride: super::super::VERTEX_STRIDE, step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Uint8x4, 3 => Uint32, 4 => Float32x3, 5 => Float32x4] })] },
        fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs_ordered_collect"), compilation_options: Default::default(),
            targets: &targets }),
        primitive: wgpu::PrimitiveState { cull_mode: (key & 2 != 0).then_some(wgpu::Face::Back), front_face, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState { format: wgpu::TextureFormat::Depth24PlusStencil8,
            depth_write_enabled: Some(key & 1 != 0), depth_compare: Some(wgpu::CompareFunction::LessEqual), stencil: Default::default(), bias: Default::default() }),
        multisample: wgpu::MultisampleState { count: samples, mask: !0, alpha_to_coverage_enabled: false }, multiview_mask: None, cache: None,
    })).collect();
    Collector {
        gather_layout,
        pipelines,
    }
}

fn pipeline_variant(depth_write: bool, cull_back: bool, ordinal: usize) -> usize {
    (ordinal / PRIMITIVES_PER_TARGET) * 4
        + (usize::from(depth_write) | (usize::from(cull_back) << 1))
}

struct Target {
    size: [u32; 2],
    samples: u32,
    masks: Vec<wgpu::TextureView>,
    sources: wgpu::Buffer,
    colours: wgpu::Buffer,
    touched: wgpu::Buffer,
    hits: wgpu::Buffer,
}
pub(crate) struct PreparedBatch {
    gather: wgpu::BindGroup,
    blend: wgpu::BindGroup,
    region: [u32; 4],
    /// Mask targets this batch's ordinals use; the rest are neither written
    /// (masked collectors) nor read (the replay skips them).
    targets: usize,
}
pub(crate) struct PreparedSpan {
    masks: Vec<wgpu::TextureView>,
    init: wgpu::BindGroup,
    commit: wgpu::BindGroup,
    region: [u32; 4],
    batches: Vec<PreparedBatch>,
}
/// Hardware-acceptance pipelines, by mask target, depth write and back
/// culling, and their group-3 layout.
struct Collector {
    gather_layout: wgpu::BindGroupLayout,
    pipelines: Vec<wgpu::RenderPipeline>,
}
pub(crate) struct Gpu {
    device: wgpu::Device,
    samples: u32,
    primitive_index: bool,
    front_face: wgpu::FrontFace,
    layouts: [wgpu::BindGroupLayout; 3],
    scene_source: String,
    scene: Collector,
    projected: Option<Collector>,
    init: wgpu::ComputePipeline,
    blend: wgpu::ComputePipeline,
    commit: wgpu::RenderPipeline,
    shared: SharedTargets,
    target: Option<Arc<Target>>,
}

/// Targets kept per device, newest first: one per picture size in use (a
/// resolution change adds one).
const SHARED_TARGETS: usize = 2;

/// The masks and accumulators of one target size, about 210 MB at 1440p,
/// shared by every scene on the device. Each span initializes its region
/// before reading it, and the queue orders spans, so a new map's first Alpha
/// span reuses the title's. Allocated per scene, they cost a Mac 45 ms of CPU
/// and two stalled GPU frames when a field's first bust-up faded.
#[derive(Clone, Default)]
pub(crate) struct SharedTargets(Arc<Mutex<Vec<Arc<Target>>>>);

impl Gpu {
    pub(crate) fn new(
        device: &wgpu::Device,
        camera: &wgpu::BindGroupLayout,
        material: &wgpu::BindGroupLayout,
        feedback: &wgpu::BindGroupLayout,
        samples: u32,
        front_face: wgpu::FrontFace,
        scene_source: &str,
        shared: SharedTargets,
    ) -> io::Result<Self> {
        if !matches!(samples, 1 | 2 | 4 | 8)
            || !matches!(
                device.adapter_info().backend,
                wgpu::Backend::Dx12 | wgpu::Backend::Vulkan | wgpu::Backend::Metal
            )
        {
            return Err(error(
                "ordered Alpha needs DX12/Vulkan/Metal at 1x/2x/4x/8x",
            ));
        }
        let limits = device.limits();
        if u64::from(limits.max_storage_buffer_binding_size) < SOURCE_BYTES
            || limits.max_buffer_size < SOURCE_BYTES
            || limits.max_bind_groups < 4
            || limits.max_storage_buffers_per_shader_stage < 3
            || (limits.max_color_attachments as usize) < MASK_TARGETS
            || (limits.max_color_attachment_bytes_per_sample as usize) < 8 * MASK_TARGETS
            || (limits.max_sampled_textures_per_shader_stage as usize) < MASK_TARGETS
            || (limits.max_uniform_buffer_binding_size as usize) < PROJECTED_UNIFORM_BYTES
        {
            return Err(error(
                "ordered Alpha prototype device limits cannot hold its bounded arena",
            ));
        }
        let primitive_index = device.features().contains(wgpu::Features::PRIMITIVE_INDEX);
        let layouts = [camera.clone(), material.clone(), feedback.clone()];
        let source = if primitive_index {
            grouped_collector_source(scene_source, samples)?
        } else {
            collector_source(scene_source, samples)?
        };
        let scene = collector(device, &layouts, samples, front_face, source, false);
        let commit_module = shader(device, specialize(&(PARAMS.to_string() + COMMIT), samples));
        let commit = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ordered Alpha final stored-sample commit"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &commit_module,
                entry_point: Some("fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &commit_module,
                entry_point: Some("commit"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        Ok(Self {
            device: device.clone(),
            samples,
            primitive_index,
            front_face,
            layouts,
            scene_source: scene_source.to_owned(),
            scene,
            projected: None,
            init: compute(device, INIT, samples, "initialize"),
            blend: compute(device, BLEND, samples, "blend"),
            commit,
            shared,
            target: None,
        })
    }

    pub(crate) fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub(crate) fn supports_target(&self, size: [u32; 2]) -> bool {
        let limits = self.device.limits();
        let binding_limit =
            u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
        let pixels = u64::from(size[0]).checked_mul(u64::from(size[1]));
        !size.contains(&0)
            && size.into_iter().all(|n| {
                n <= limits.max_texture_dimension_2d
                    && n.div_ceil(8) <= limits.max_compute_workgroups_per_dimension
            })
            && pixels
                .and_then(|n| n.checked_mul(u64::from(self.samples) * 4))
                .is_some_and(|bytes| bytes <= binding_limit && bytes / 4 <= u64::from(u32::MAX))
            && pixels
                .and_then(|n| n.checked_mul(4))
                .is_some_and(|bytes| bytes <= binding_limit)
    }

    fn ensure_target(&mut self, size: [u32; 2]) -> io::Result<()> {
        if !self.supports_target(size) {
            return Err(error(
                "ordered Alpha target exceeds texture/accumulator binding limits",
            ));
        }
        let fits = |target: &Target| target.size == size && target.samples == self.samples;
        if self.target.as_deref().is_some_and(fits) {
            return Ok(());
        }
        let shared = Arc::clone(&self.shared.0);
        let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = shared.iter().position(|target| fits(target)) {
            let target = shared.remove(index);
            shared.insert(0, Arc::clone(&target));
            self.target = Some(target);
            return Ok(());
        }
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        let mask = || {
            self.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("ordered Alpha exact 44-bit hardware mask target"),
                    size: wgpu::Extent3d {
                        width: size[0],
                        height: size[1],
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: self.samples,
                    dimension: wgpu::TextureDimension::D2,
                    format: MASK_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let masks = (0..MASK_TARGETS).map(|_| mask()).collect();
        let create = |label, size| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            })
        };
        let target = Arc::new(Target {
            size,
            samples: self.samples,
            masks,
            sources: create("ordered Alpha bounded source arena", SOURCE_BYTES),
            colours: create(
                "ordered Alpha persistent stored colours",
                pixels * u64::from(self.samples) * 4,
            ),
            touched: create("ordered Alpha touched sample bits", pixels * 4),
            hits: create("ordered Alpha collected pixels", pixels * 4),
        });
        shared.insert(0, Arc::clone(&target));
        shared.truncate(SHARED_TARGETS);
        self.target = Some(target);
        Ok(())
    }

    fn params(&self, size: [u32; 2], region: [u32; 4], plan: Option<&BatchPlan>) -> wgpu::Buffer {
        let mut words = Vec::with_capacity(8 + MAX_PRIMITIVES * 8);
        words.extend([
            size[0],
            size[1],
            self.samples,
            plan.map_or(0, |p| p.footprints.len() as u32),
        ]);
        words.extend(region);
        for index in 0..MAX_PRIMITIVES {
            if let Some(plan) = plan.filter(|p| index < p.footprints.len()) {
                words.extend(plan.footprints[index].rect);
                words.extend([
                    plan.bases[index],
                    u32::from(plan.footprints[index].fba),
                    plan.footprints[index].equation as u32,
                    u32::from(plan.footprints[index].date),
                ]);
            } else {
                words.extend([0; 8]);
            }
        }
        let bytes: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
        self.device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("ordered Alpha immutable descriptor"),
                contents: &bytes,
                usage: wgpu::BufferUsages::UNIFORM,
            })
    }

    pub(crate) fn prepare(
        &mut self,
        colour: &wgpu::TextureView,
        plans: &[BatchPlan],
    ) -> io::Result<PreparedSpan> {
        self.prepare_span(colour, plans, None)
    }

    /// Class110 collectors: the scene collector source after `transform`,
    /// which flattens each vertex by `PROJECTED_ROWS`. Built once, on demand.
    pub(crate) fn ensure_projected(
        &mut self,
        transform: impl FnOnce(String) -> io::Result<String>,
    ) -> io::Result<()> {
        if self.projected.is_some() {
            return Ok(());
        }
        let source = if self.primitive_index {
            grouped_collector_source(&self.scene_source, self.samples)?
        } else {
            collector_source(&self.scene_source, self.samples)?
        };
        self.projected = Some(collector(
            &self.device,
            &self.layouts,
            self.samples,
            self.front_face,
            transform(source + &primitive_count(PROJECTED))?,
            true,
        ));
        Ok(())
    }

    /// `rows` holds each batch's per-primitive flatten rows, in ordinal order.
    pub(crate) fn prepare_projected(
        &mut self,
        colour: &wgpu::TextureView,
        plans: &[BatchPlan],
        rows: &[Vec<[[f32; 4]; 4]>],
    ) -> io::Result<PreparedSpan> {
        if self.projected.is_none()
            || rows.len() != plans.len()
            || rows
                .iter()
                .zip(plans)
                .any(|(rows, plan)| rows.len() != plan.footprints.len())
        {
            return Err(error(
                "ordered Alpha projected rows do not match their batches",
            ));
        }
        self.prepare_span(colour, plans, Some(rows))
    }

    fn prepare_span(
        &mut self,
        colour: &wgpu::TextureView,
        plans: &[BatchPlan],
        rows: Option<&[Vec<[[f32; 4]; 4]>]>,
    ) -> io::Result<PreparedSpan> {
        let texture = colour.texture();
        let extent = texture.size();
        let size = [extent.width, extent.height];
        if plans.is_empty()
            || texture.format() != wgpu::TextureFormat::Rgba8Unorm
            || texture.sample_count() != self.samples
        {
            return Err(error("ordered Alpha span/target is incompatible"));
        }
        self.ensure_target(size)?;
        let target = self.target.as_ref().expect("just prepared");
        let region = plans
            .iter()
            .map(|p| p.region)
            .reduce(union)
            .expect("nonempty plans");
        let params = self.params(size, region, None);
        let init = make_bind(
            &self.device,
            &self.init.get_bind_group_layout(0),
            &[
                wgpu::BindingResource::TextureView(colour),
                target.colours.as_entire_binding(),
                target.touched.as_entire_binding(),
                params.as_entire_binding(),
                target.hits.as_entire_binding(),
            ],
        );
        let commit = make_bind(
            &self.device,
            &self.commit.get_bind_group_layout(0),
            &[
                target.colours.as_entire_binding(),
                target.touched.as_entire_binding(),
                params.as_entire_binding(),
            ],
        );
        let gather_layout = match (rows, &self.projected) {
            (Some(_), Some(projected)) => &projected.gather_layout,
            _ => &self.scene.gather_layout,
        };
        let batches = plans
            .iter()
            .enumerate()
            .map(|(index, plan)| {
                let params = self.params(size, plan.region, Some(plan));
                let flatten = rows.map(|rows| {
                    let mut bytes = vec![0; PROJECTED_UNIFORM_BYTES];
                    for (bytes, lane) in bytes
                        .chunks_exact_mut(4)
                        .zip(rows[index].iter().flatten().flatten())
                    {
                        bytes.copy_from_slice(&lane.to_le_bytes());
                    }
                    self.device
                        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("ordered Alpha projected flatten rows"),
                            contents: &bytes,
                            usage: wgpu::BufferUsages::UNIFORM,
                        })
                });
                let mut gather = vec![
                    target.sources.as_entire_binding(),
                    params.as_entire_binding(),
                    target.hits.as_entire_binding(),
                ];
                gather.extend(flatten.as_ref().map(wgpu::Buffer::as_entire_binding));
                PreparedBatch {
                    region: plan.region,
                    targets: plan.footprints.len().div_ceil(PRIMITIVES_PER_TARGET),
                    gather: make_bind(&self.device, gather_layout, &gather),
                    blend: make_bind(
                        &self.device,
                        &self.blend.get_bind_group_layout(0),
                        &[
                            wgpu::BindingResource::TextureView(&target.masks[0]),
                            wgpu::BindingResource::TextureView(&target.masks[1]),
                            wgpu::BindingResource::TextureView(&target.masks[2]),
                            wgpu::BindingResource::TextureView(&target.masks[3]),
                            target.sources.as_entire_binding(),
                            target.colours.as_entire_binding(),
                            target.touched.as_entire_binding(),
                            params.as_entire_binding(),
                            target.hits.as_entire_binding(),
                        ],
                    ),
                }
            })
            .collect();
        Ok(PreparedSpan {
            masks: target.masks.clone(),
            init,
            commit,
            region,
            batches,
        })
    }

    pub(crate) fn uses_primitive_index(&self) -> bool {
        self.primitive_index
    }

    /// The collector for batch-local `ordinal`, which writes only that
    /// ordinal's mask target.
    pub(crate) fn pipeline(
        &self,
        depth_write: bool,
        cull_back: bool,
        ordinal: usize,
    ) -> &wgpu::RenderPipeline {
        &self.scene.pipelines[pipeline_variant(depth_write, cull_back, ordinal)]
    }

    pub(crate) fn projected_pipeline(
        &self,
        depth_write: bool,
        cull_back: bool,
        ordinal: usize,
    ) -> Option<&wgpu::RenderPipeline> {
        self.projected.as_ref().map(|projected| {
            &projected.pipelines[pipeline_variant(depth_write, cull_back, ordinal)]
        })
    }

    /// Entire span completes on this encoder. A callback records only the original
    /// draw/material/camera sequence, while this engine owns all attachment handoffs.
    pub(crate) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        colour: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        resolve: Option<&wgpu::TextureView>,
        viewport: Option<[u32; 4]>,
        prepared: &PreparedSpan,
        mut draws: impl FnMut(&mut wgpu::RenderPass<'_>, usize, &Self) -> io::Result<()>,
    ) -> io::Result<()> {
        {
            let mut pass = encoder.timed_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ordered Alpha span initialize"),
                ..Default::default()
            });
            pass.set_pipeline(&self.init);
            pass.set_bind_group(0, &prepared.init, &[]);
            pass.dispatch_workgroups(
                prepared.region[2].div_ceil(8),
                prepared.region[3].div_ceil(8),
                1,
            );
        }
        for (index, batch) in prepared.batches.iter().enumerate() {
            // A full multisampled clear of a target costs as much as the replay's read
            // of it, so clear only the targets this batch uses; an unused one
            // keeps stale bits that no collector writes and no replay reads.
            let masks: Vec<_> = prepared
                .masks
                .iter()
                .enumerate()
                .map(|(target, view)| {
                    Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: if target < batch.targets {
                                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    })
                })
                .collect();
            {
                let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ordered Alpha hardware survivor capture"),
                    color_attachments: &masks,
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                if let Some([x, y, width, height]) = viewport {
                    pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0., 1.);
                }
                let [x, y, width, height] = batch.region;
                pass.set_scissor_rect(x, y, width, height);
                pass.set_bind_group(3, &batch.gather, &[]);
                draws(&mut pass, index, self)?;
            }
            {
                let mut pass = encoder.timed_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("ordered Alpha integer replay"),
                    ..Default::default()
                });
                pass.set_pipeline(&self.blend);
                pass.set_bind_group(0, &batch.blend, &[]);
                pass.dispatch_workgroups(
                    batch.region[2].div_ceil(8),
                    batch.region[3].div_ceil(8),
                    1,
                );
            }
        }
        {
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ordered Alpha span commit"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: colour,
                    depth_slice: None,
                    resolve_target: resolve,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            // Full-target viewport maps the commit triangle to the original pixel coordinates.
            // The preflight region is already intersected with the scene's actual scissor.
            let [x, y, width, height] = prepared.region;
            pass.set_scissor_rect(x, y, width, height);
            pass.set_pipeline(&self.commit);
            pass.set_bind_group(0, &prepared.commit, &[]);
            pass.draw(0..3, 0..1);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "scene_ordered_alpha_planner_tests.rs"]
mod tests;
