//! Per-pixel depth of field driven by the game's camera optics.
//!
//! Full-resolution depth determines each pixel's circle of confusion. A disc
//! gather at a working resolution (half, or a quarter from 1440p) separates
//! foreground coverage from background colour, then composites in linear
//! light. The game's camera focus, aperture and per-side blur limits are used
//! unchanged.
//!
//! Resources are built when the scene is prepared and reused for every filtered frame.
use crate::dof_pass::FrameFocus;
use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu;
use std::sync::Arc;

/// `Lens`'s size in bytes: nine `vec4<f32>`.
const UNIFORM_BYTES: usize = 9 * 16;

/// Working texels per tile side; `TILE` in the shader.
const TILE: u32 = 16;

/// Working texels per side of the tile maximum's first step; `TILE_STEP` in
/// the shader.
const TILE_STEP: u32 = 4;

/// Lines of the shortest target that gathers at a quarter of its resolution.
/// The blur is a fraction of the frame's width, so at half of 1440p the
/// gather has four times 720p's texels and twice its radius, which makes it
/// several times slower.
const QUARTER_FROM_LINES: u32 = 1440;

/// Full-resolution pixels per working texel for a target `height` lines
/// high: 2, or 4 from [`QUARTER_FROM_LINES`].
#[must_use]
pub(crate) fn work_scale(height: u32) -> u32 {
    if height >= QUARTER_FROM_LINES { 4 } else { 2 }
}

const WORK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Each pixel's distance, kept at full precision so every reader sees the
/// value the depth samples give.
const DISTANCE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

/// The standard filter's Gaussian `exp(-1.625 i^2 / r^2)` has sigma ≈ 0.555 r;
/// a disc of radius R has per-axis sigma R/2. This is the disc that blurs as much.
pub(crate) const DISC_PER_GAUSSIAN_RADIUS: f32 = 1.11;

/// The optics express a radius in 128ths of the frame's width.
const OPTICS_UNITS_PER_WIDTH: f32 = 128.0;

/// Defocus below this many native (576-wide) pixels is treated as in focus.
/// The standard filter renders such a blur as a faint overlay that keeps
/// detail; a true disc of that size visibly softens a subject the shot treats
/// as in focus. `LYCORIS_DOF_FOCUS_TOLERANCE` overrides it, in the same units.
pub(crate) const FOCUS_TOLERANCE_CONSOLE_PIXELS: f32 = 1.5;

/// How much stronger than the bare optics the near side's blur is drawn,
/// still capped at the plan's widest radius. The bare optics match how soft
/// the console leaves faces and props in front of the focus. Behind the
/// focus every pixel blurs at the behind layer's radius and `far_opacity`
/// fades it in by depth, as the game's behind layer does.
/// `LYCORIS_DOF_STRENGTH` overrides it.
pub(crate) const STRENGTH: f32 = 1.0;

fn strength() -> f32 {
    std::env::var("LYCORIS_DOF_STRENGTH")
        .ok()
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(STRENGTH)
}

fn focus_tolerance() -> f32 {
    std::env::var("LYCORIS_DOF_FOCUS_TOLERANCE")
        .ok()
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(FOCUS_TOLERANCE_CONSOLE_PIXELS)
}

/// The tolerance in full-resolution pixels for a scene `rect_width` wide.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "console widths are small whole pixels"
)]
pub(crate) fn tolerance_pixels(focus: &FrameFocus, rect_width: f32, console_pixels: f32) -> f32 {
    console_pixels * rect_width / focus.console_frame.0.max(1) as f32
}

/// Whether the blur mixes linear light. On by default;
/// `LYCORIS_DOF_LINEAR=0` restores gamma-space mixing for A/B comparison.
fn linear_light() -> bool {
    !matches!(
        std::env::var("LYCORIS_DOF_LINEAR").ok().as_deref(),
        Some("0" | "off" | "false")
    )
}

/// The per-frame uniform `dof_enhanced.wgsl` reads.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Lens {
    pub rect: [f32; 4],
    pub half: [f32; 4],
    pub law: [f32; 4],
    pub screen: [f32; 4],
    pub optics: [f32; 4],
    pub coc: [f32; 4],
    pub misc: [f32; 4],
    pub covered: [f32; 4],
    pub far: [f32; 4],
}

impl Lens {
    fn to_bytes(self) -> [u8; UNIFORM_BYTES] {
        let mut out = [0u8; UNIFORM_BYTES];
        for (lane, values) in [
            self.rect,
            self.half,
            self.law,
            self.screen,
            self.optics,
            self.coc,
            self.misc,
            self.covered,
            self.far,
        ]
        .iter()
        .enumerate()
        {
            for (index, value) in values.iter().enumerate() {
                let at = (lane * 4 + index) * 4;
                out[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
        out
    }
}

/// Full-resolution pixels per optics unit for a scene `rect_width` wide.
#[must_use]
pub(crate) fn pixels_per_unit(rect_width: f32) -> f32 {
    DISC_PER_GAUSSIAN_RADIUS * rect_width / OPTICS_UNITS_PER_WIDTH
}

/// The per-side caps, in optics units. The far side stops at the behind
/// layer's own radius and the near side at the radius the standard palette
/// saturates to past the far knot; a side the camera leaves off is zero.
#[must_use]
pub(crate) fn side_caps(focus: &FrameFocus) -> (f32, f32) {
    let far = focus.plan.behind.as_ref().map_or(0.0, |layer| layer.radius);
    let near = if focus.plan.front_inner.is_some() || focus.plan.front_outer.is_some() {
        focus.plan.near_radius
    } else {
        0.0
    };
    (far.max(0.0), near.max(0.0))
}

/// The signed circle of confusion the shader computes, in full-resolution
/// pixels, for a point `distance` away. Positive behind the focus plane.
#[cfg(test)]
#[must_use]
fn coc_pixels(focus: &FrameFocus, rect_width: f32, distance: f32) -> f32 {
    let (far_cap, near_cap) = side_caps(focus);
    let image = distance * focus.focal / (distance - focus.focal).max(1e-6);
    let raw = (image - focus.focused).abs() * focus.gain;
    let (cap, side) = if distance >= focus.focus_distance {
        (far_cap, 1.0)
    } else {
        (near_cap, -1.0)
    };
    let scale = pixels_per_unit(rect_width);
    let tolerance = tolerance_pixels(focus, rect_width, FOCUS_TOLERANCE_CONSOLE_PIXELS);
    let optics = raw.min(cap) * scale;
    let pixels = if side > 0.0 {
        if optics <= tolerance {
            0.0
        } else {
            cap * scale
        }
    } else {
        ((optics - tolerance).max(0.0) * STRENGTH).min(cap * scale)
    };
    if pixels < 0.5 { 0.0 } else { side * pixels }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "target axes and sample counts this path never brings near 2^24"
)]
fn lens(
    focus: &FrameFocus,
    rect: [u32; 4],
    half: (u32, u32),
    tiles: (u32, u32),
    samples: u32,
    work_scale: u32,
) -> Lens {
    let [x, y, width, height] = rect;
    // Radii and the tolerance follow the composed frame's width; the filter
    // still covers the whole `rect` (Fit to window's canvas).
    let frame_width = focus.optics_frame(rect)[2] as f32;
    let scale = pixels_per_unit(frame_width);
    let (far_cap, near_cap) = side_caps(focus);
    // Largest CoC on either side, in working pixels.
    let widest = far_cap.max(near_cap) * scale / work_scale as f32;
    let reach = (widest / TILE as f32).ceil() + 1.0;
    Lens {
        rect: [x as f32, y as f32, width as f32, height as f32],
        half: [half.0 as f32, half.1 as f32, tiles.0 as f32, tiles.1 as f32],
        law: [
            f32::from(u8::from(focus.native_gs_depth)),
            focus.console_offset,
            focus.console_scale,
            samples as f32,
        ],
        screen: [
            focus.screen_offset,
            focus.screen_scale,
            focus.near_z,
            focus.far_z,
        ],
        optics: [focus.focal, focus.focused, focus.gain, focus.focus_distance],
        coc: [scale, far_cap, near_cap, reach],
        misc: [
            f32::from(u8::from(linear_light())),
            widest,
            tolerance_pixels(focus, frame_width, focus_tolerance()),
            strength(),
        ],
        covered: bar_rows(focus, rect, half.1, work_scale),
        far: far_layer(focus),
    }
}

/// The behind layer's knot radius, alpha, mask gain and palette alpha
/// floor, from which the shader's `far_opacity` weighs each far pixel's
/// blur against the picture; zeros without a behind layer.
fn far_layer(focus: &FrameFocus) -> [f32; 4] {
    focus.plan.behind.as_ref().map_or([0.0; 4], |layer| {
        #[expect(
            clippy::cast_precision_loss,
            reason = "the palette's alpha floor is a small byte value"
        )]
        let floor = layer.alpha_threshold as f32;
        [
            layer.knot_radius,
            f32::from(layer.blur.alpha),
            f32::from(layer.mask_gain),
            floor,
        ]
    })
}

/// The shader's `far_opacity`: how much of the far blur shows at `distance`.
#[cfg(test)]
#[must_use]
fn far_opacity(focus: &FrameFocus, distance: f32) -> f32 {
    use lycoris_render::depth_of_field::{CLUT_OPAQUE, mask_weight};
    let Some(layer) = focus
        .plan
        .behind
        .as_ref()
        .filter(|layer| layer.knot_radius > 0.0)
    else {
        return 1.0;
    };
    let image = distance * focus.focal / (distance - focus.focal).max(1e-6);
    let raw = (image - focus.focused).abs() * focus.gain;
    let g = (0.5 + CLUT_OPAQUE * raw / layer.knot_radius)
        .floor()
        .min(CLUT_OPAQUE);
    #[expect(clippy::cast_precision_loss, reason = "a small byte value")]
    if g < layer.alpha_threshold as f32 {
        return 0.0;
    }
    mask_weight(layer, g)
}

/// The working rows of `rect` the shown black bars cover: the top bar's
/// `[start, end)`, then the bottom bar's; empty spans without them. Each bar
/// is as tall as its rows of the composed frame. Under Fit to window a
/// taller canvas has them at its own top and bottom, or at the composed
/// frame's when events are kept framed; the picture beyond a bar is still
/// picture.
#[expect(
    clippy::cast_precision_loss,
    reason = "target axes this path never brings near 2^24"
)]
fn bar_rows(focus: &FrameFocus, rect: [u32; 4], half: u32, work_scale: u32) -> [f32; 4] {
    let frame = focus.optics_frame(rect);
    let band = focus.covered_rows.max(0.0) * frame[3] as f32 / focus.console_frame.1.max(1) as f32;
    let (above, below) = if focus.bars_framed {
        (
            frame[1].saturating_sub(rect[1]) as f32,
            (rect[1] + rect[3]).saturating_sub(frame[1] + frame[3]) as f32,
        )
    } else {
        (0.0, 0.0)
    };
    let limit = half as f32 / 2.0;
    let rows = |rows: f32| (rows / work_scale as f32).min(limit);
    let half = half as f32;
    [
        rows(above),
        rows(above + band),
        half - rows(below + band),
        half - rows(below),
    ]
}

/// The shader's layout, sampler and pipelines for one output format, sample
/// count and working scale; every target size with that scale shares them.
struct EnhancedPrograms {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    distance_pipeline: wgpu::RenderPipeline,
    prefilter_pipeline: wgpu::RenderPipeline,
    reduce_pipeline: wgpu::RenderPipeline,
    tile_reduce_pipeline: wgpu::RenderPipeline,
    tile_pipeline: wgpu::RenderPipeline,
    dilate_h_pipeline: wgpu::RenderPipeline,
    dilate_v_pipeline: wgpu::RenderPipeline,
    near_rows_pipeline: wgpu::RenderPipeline,
    near_columns_pipeline: wgpu::RenderPipeline,
    gather_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    composite_msaa_pipeline: Option<wgpu::RenderPipeline>,
    format: wgpu::TextureFormat,
    /// Full-resolution pixels per working texel ([`work_scale`]).
    scale: u32,
    samples: u32,
}

impl EnhancedPrograms {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32, scale: u32) -> Self {
        let depth_kind = if samples > 1 {
            "texture_depth_multisampled_2d"
        } else {
            "texture_depth_2d"
        };
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("enhanced depth of field"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("dof_enhanced.wgsl")
                    .replace("DEPTH_TEXTURE_TYPE", depth_kind)
                    .replace("WORK_SCALE", &scale.to_string())
                    .into(),
            ),
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("enhanced dof linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let float_texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("enhanced dof"),
            entries: &[
                float_texture(0),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(UNIFORM_BYTES as u64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                float_texture(3),
                float_texture(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: samples > 1,
                    },
                    count: None,
                },
                float_texture(6),
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("enhanced dof"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |label, entry, targets: &[Option<wgpu::ColorTargetState>], count| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState {
                    count,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let work = [Some(wgpu::ColorTargetState {
            format: WORK_FORMAT,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let output = [Some(wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let distances = [Some(wgpu::ColorTargetState {
            format: DISTANCE_FORMAT,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        Self {
            distance_pipeline: pipeline("enhanced dof distance", "distance", &distances, 1),
            prefilter_pipeline: pipeline("enhanced dof prefilter", "prefilter", &work, 1),
            reduce_pipeline: pipeline("enhanced dof reduce", "reduce", &work, 1),
            tile_reduce_pipeline: pipeline("enhanced dof tile reduce", "tile_reduce", &work, 1),
            tile_pipeline: pipeline("enhanced dof tile max", "tile_max", &work, 1),
            dilate_h_pipeline: pipeline("enhanced dof dilate h", "dilate_h", &work, 1),
            dilate_v_pipeline: pipeline("enhanced dof dilate v", "dilate_v", &work, 1),
            near_rows_pipeline: pipeline("enhanced dof near rows", "near_rows", &work, 1),
            near_columns_pipeline: pipeline("enhanced dof near columns", "near_columns", &work, 1),
            gather_pipeline: pipeline(
                "enhanced dof gather",
                "gather",
                &[work[0].clone(), work[0].clone()],
                1,
            ),
            composite_pipeline: pipeline("enhanced dof composite", "composite", &output, 1),
            composite_msaa_pipeline: (samples > 1).then(|| {
                pipeline(
                    "enhanced dof multisampled composite",
                    "composite",
                    &output,
                    samples,
                )
            }),
            layout,
            sampler,
            format,
            scale,
            samples,
        }
    }
}

/// Textures and bind groups for one target size, drawn by shared programs.
pub(crate) struct EnhancedPass {
    programs: Arc<EnhancedPrograms>,
    uniform: wgpu::Buffer,
    /// Every full-resolution pixel's distance, made once per filter.
    distances: wgpu::TextureView,
    #[cfg(test)]
    distance_texture: wgpu::Texture,
    /// The prefilter's half-resolution output, then at a quarter scale the
    /// reduced working texture the gather reads.
    prefiltered: Vec<wgpu::TextureView>,
    tile_steps: wgpu::TextureView,
    tiles: wgpu::TextureView,
    tile_ping: wgpu::TextureView,
    dilated: wgpu::TextureView,
    /// The widest near CoC around each working texel, along rows, then
    /// along rows and columns.
    near_rows: wgpu::TextureView,
    near_around: wgpu::TextureView,
    background: wgpu::TextureView,
    foreground: wgpu::TextureView,
    groups: Groups,
    /// Allocated working size, for the whole target.
    half: (u32, u32),
    /// Allocated full-resolution size, the whole target.
    size: (u32, u32),
}

struct Groups {
    distance: wgpu::BindGroup,
    prefilter: wgpu::BindGroup,
    reduce: wgpu::BindGroup,
    tile_reduce: wgpu::BindGroup,
    tile: wgpu::BindGroup,
    dilate_h: wgpu::BindGroup,
    dilate_v: wgpu::BindGroup,
    near_rows: wgpu::BindGroup,
    near_columns: wgpu::BindGroup,
    gather: wgpu::BindGroup,
    composite: wgpu::BindGroup,
}

impl EnhancedPass {
    /// Build for one target. `source` is the resolved colour view and `depth`
    /// the scene's depth-only attachment view.
    pub(crate) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        samples: u32,
        source: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> Self {
        let programs = EnhancedPrograms::new(device, format, samples, work_scale(height));
        Self::with_programs(device, Arc::new(programs), width, height, source, depth)
    }

    /// The same filter for a new target size and views: the programs are
    /// kept when the size keeps their working scale, else built afresh.
    pub(crate) fn resized(
        &self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        source: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> Self {
        if self.programs.scale == work_scale(height) {
            Self::with_programs(
                device,
                Arc::clone(&self.programs),
                width,
                height,
                source,
                depth,
            )
        } else {
            Self::new(
                device,
                self.programs.format,
                width,
                height,
                self.programs.samples,
                source,
                depth,
            )
        }
    }

    /// The working textures and bind groups for a `width` x `height` target.
    fn with_programs(
        device: &wgpu::Device,
        programs: Arc<EnhancedPrograms>,
        width: u32,
        height: u32,
        source: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> Self {
        let scale = programs.scale;
        let half = (width.div_ceil(scale).max(1), height.div_ceil(scale).max(1));
        let step_grid = (
            half.0.div_ceil(TILE_STEP).max(1),
            half.1.div_ceil(TILE_STEP).max(1),
        );
        let tile_grid = (half.0.div_ceil(TILE).max(1), half.1.div_ceil(TILE).max(1));
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let make = |label, (w, h): (u32, u32)| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: WORK_FORMAT,
                    usage,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let mut prefiltered = vec![make(
            "enhanced dof prefilter",
            (width.div_ceil(2).max(1), height.div_ceil(2).max(1)),
        )];
        if scale > 2 {
            prefiltered.push(make("enhanced dof reduce", half));
        }
        let working = &prefiltered[prefiltered.len() - 1];
        let background = make("enhanced dof background", half);
        let foreground = make("enhanced dof foreground", half);
        let near_rows = make("enhanced dof near rows", half);
        let near_around = make("enhanced dof near around", half);
        let tile_steps = make("enhanced dof tile steps", step_grid);
        let tiles = make("enhanced dof tiles", tile_grid);
        let tile_ping = make("enhanced dof tile ping", tile_grid);
        let dilated = make("enhanced dof dilated tiles", tile_grid);
        let placeholder = make("enhanced dof placeholder", (1, 1));
        let distances = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("enhanced dof distances"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DISTANCE_FORMAT,
            usage: if cfg!(test) {
                usage | wgpu::TextureUsages::COPY_SRC
            } else {
                usage
            },
            view_formats: &[],
        });
        let distances_view = distances.create_view(&Default::default());
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("enhanced dof lens"),
            size: UNIFORM_BYTES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // No group names the texture its own draw writes.
        let group = |label,
                     first: &wgpu::TextureView,
                     second: &wgpu::TextureView,
                     third: &wgpu::TextureView,
                     pixel_distances: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &programs.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&programs.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(first),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(second),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(third),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::TextureView(pixel_distances),
                    },
                ],
            })
        };
        let none = &placeholder;
        let d = &distances_view;
        let groups = Groups {
            distance: group("enhanced dof distance", none, none, none, none),
            prefilter: group("enhanced dof prefilter", none, none, none, d),
            reduce: group("enhanced dof reduce", &prefiltered[0], none, none, d),
            tile_reduce: group("enhanced dof tile reduce", working, none, none, d),
            tile: group("enhanced dof tile max", &tile_steps, none, none, d),
            dilate_h: group("enhanced dof dilate h", &tiles, none, none, d),
            dilate_v: group("enhanced dof dilate v", &tile_ping, none, none, d),
            near_rows: group("enhanced dof near rows", working, none, none, d),
            near_columns: group("enhanced dof near columns", &near_rows, none, none, d),
            gather: group("enhanced dof gather", working, &dilated, none, d),
            composite: group(
                "enhanced dof composite",
                &background,
                &foreground,
                &near_around,
                d,
            ),
        };
        Self {
            programs,
            uniform,
            distances: distances_view,
            #[cfg(test)]
            distance_texture: distances,
            prefiltered,
            tile_steps,
            tiles,
            tile_ping,
            dilated,
            near_rows,
            near_around,
            background,
            foreground,
            groups,
            half,
            size: (width.max(1), height.max(1)),
        }
    }

    /// Encode the whole filter for `rect`. The composite writes `output`,
    /// resolving into `resolve` when `output` is a multisampled continuation.
    #[expect(
        clippy::too_many_arguments,
        reason = "explicit queue, encoder, frame and composite targets"
    )]
    pub(crate) fn encode(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        rect: [u32; 4],
        focus: &FrameFocus,
        output: &wgpu::TextureView,
        resolve: Option<&wgpu::TextureView>,
    ) {
        let [x, y, width, height] = rect;
        let half = (
            width.div_ceil(self.programs.scale).clamp(1, self.half.0),
            height.div_ceil(self.programs.scale).clamp(1, self.half.1),
        );
        let tiles = (half.0.div_ceil(TILE).max(1), half.1.div_ceil(TILE).max(1));
        queue.write_buffer(
            &self.uniform,
            0,
            &lens(
                focus,
                rect,
                half,
                tiles,
                self.programs.samples,
                self.programs.scale,
            )
            .to_bytes(),
        );
        {
            // Every reader addresses pixels by their place in the target, so
            // the distances are drawn over the rect itself.
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("enhanced dof distance"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.distances,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            #[expect(clippy::cast_precision_loss, reason = "small whole pixel axes")]
            pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
            pass.set_scissor_rect(x, y, width, height);
            pass.set_pipeline(&self.programs.distance_pipeline);
            pass.set_bind_group(0, &self.groups.distance, &[]);
            pass.draw(0..3, 0..1);
        }
        let mut draw = |label,
                        targets: &[&wgpu::TextureView],
                        pipeline: &wgpu::RenderPipeline,
                        group: &wgpu::BindGroup,
                        (w, h): (u32, u32)| {
            let attachments: Vec<_> = targets
                .iter()
                .map(|view| {
                    Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })
                })
                .collect();
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &attachments,
                depth_stencil_attachment: None,
                ..Default::default()
            });
            #[expect(clippy::cast_precision_loss, reason = "small whole pixel axes")]
            pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
            pass.set_scissor_rect(0, 0, w, h);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        };
        draw(
            "enhanced dof prefilter",
            &[&self.prefiltered[0]],
            &self.programs.prefilter_pipeline,
            &self.groups.prefilter,
            (width.div_ceil(2).max(1), height.div_ceil(2).max(1)),
        );
        if let Some(working) = self.prefiltered.get(1) {
            draw(
                "enhanced dof reduce",
                &[working],
                &self.programs.reduce_pipeline,
                &self.groups.reduce,
                half,
            );
        }
        // A zero front cap cannot produce a negative circle of confusion.
        // The gather and composite guard the matching reads, including the
        // first far-only frame after a frame with foreground blur.
        if side_caps(focus).1 > 0.0 {
            draw(
                "enhanced dof tile reduce",
                &[&self.tile_steps],
                &self.programs.tile_reduce_pipeline,
                &self.groups.tile_reduce,
                (
                    half.0.div_ceil(TILE_STEP).max(1),
                    half.1.div_ceil(TILE_STEP).max(1),
                ),
            );
            draw(
                "enhanced dof tile max",
                &[&self.tiles],
                &self.programs.tile_pipeline,
                &self.groups.tile,
                tiles,
            );
            draw(
                "enhanced dof dilate h",
                &[&self.tile_ping],
                &self.programs.dilate_h_pipeline,
                &self.groups.dilate_h,
                tiles,
            );
            draw(
                "enhanced dof dilate v",
                &[&self.dilated],
                &self.programs.dilate_v_pipeline,
                &self.groups.dilate_v,
                tiles,
            );
            draw(
                "enhanced dof near rows",
                &[&self.near_rows],
                &self.programs.near_rows_pipeline,
                &self.groups.near_rows,
                half,
            );
            draw(
                "enhanced dof near columns",
                &[&self.near_around],
                &self.programs.near_columns_pipeline,
                &self.groups.near_columns,
                half,
            );
        }
        draw(
            "enhanced dof gather",
            &[&self.background, &self.foreground],
            &self.programs.gather_pipeline,
            &self.groups.gather,
            half,
        );
        // A multisampled continuation keeps what lies outside the rect; a
        // rect over the whole target writes every sample itself.
        let covers = x == 0 && y == 0 && width >= self.size.0 && height >= self.size.1;
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("enhanced dof composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                depth_slice: None,
                resolve_target: resolve,
                ops: wgpu::Operations {
                    load: if resolve.is_some() && !covers {
                        wgpu::LoadOp::Load
                    } else {
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        #[expect(clippy::cast_precision_loss, reason = "small whole pixel axes")]
        pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, width, height);
        pass.set_pipeline(if resolve.is_some() {
            self.programs
                .composite_msaa_pipeline
                .as_ref()
                .unwrap_or(&self.programs.composite_pipeline)
        } else {
            &self.programs.composite_pipeline
        });
        pass.set_bind_group(0, &self.groups.composite, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
#[path = "../tests/unit/dof_enhanced/tests.rs"]
mod tests;
