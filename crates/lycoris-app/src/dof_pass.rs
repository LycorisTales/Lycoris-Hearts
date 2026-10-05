use egui_wgpu::wgpu;
use lycoris_render::depth_of_field::{DofLayerPlan, DofPlan, FocusOptics, slide_table};
use std::{io, time::Instant};

const MAX_TAPS: usize = 64;

/// The three layer slots: behind, front inner, front outer.
const SLOTS: usize = 3;

/// Mask build/H/V, layer copy with alpha stamp/H/V, final alpha-only stamp.
const DRAWS_PER_SLOT: usize = 7;
const PALETTE_BYTES: usize = SLOTS * 256 * 16;

/// Kernels in the shared slide table: one per layer plus one per mask.
const KERNELS: usize = SLOTS * 2;

/// Floats per kernel: `MAX_TAPS` records of `{alpha, offset}`.
const KERNEL_FLOATS: usize = MAX_TAPS * 2;

/// `Dof`'s size in bytes: twenty-one `vec4<f32>`.
const UNIFORM_BYTES: usize = 21 * 16;

const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;

const CONSOLE_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

/// The environment override the offscreen paths use for the option the GUI
/// exposes as a toggle: `LYCORIS_DEPTH_OF_FIELD=off` (also `0`/`false`)
/// leaves every frame exactly as the colour pass resolved it.
///
/// It exists so `--console-compare` can measure the same build with and
/// without the filter, which is what the wave's before/after numbers are;
/// anything else leaves the console's own behaviour in place.
#[must_use]
pub(crate) fn enabled_by_environment() -> bool {
    match std::env::var("LYCORIS_DEPTH_OF_FIELD") {
        Ok(value) => !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        ),
        Err(_) => true,
    }
}

/// Whether the scene command buffer should share DoF's queue submission.
///
/// This remains opt-in while the same binary measures the driver's submission
/// cost. The command buffers stay separate and ordered; only the queue call is
/// shared.
#[must_use]
pub(crate) fn coalesce_submit_by_environment() -> bool {
    coalesce_submit_value(std::env::var_os("LYCORIS_DOF_COALESCE_SUBMIT").as_deref())
}

fn coalesce_submit_value(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|value| value == "1")
}

/// The uniform block `dof_pass.wgsl` reads.
#[derive(Debug, Clone, Copy, Default)]
struct Uniform {
    rect: [f32; 4],
    optics: [f32; 4],
    depth: [f32; 4],
    steps: [f32; 4],
    console: [f32; 4],
    blur: [f32; 4],
    region: [f32; 4],
    behind: [f32; 4],
    behind_knots: [f32; 4],
    inner: [f32; 4],
    inner_knots: [f32; 4],
    outer: [f32; 4],
    outer_knots: [f32; 4],
    sizes_w: [f32; 4],
    sizes_h: [f32; 4],
    gates: [f32; 4],
    masks_w: [f32; 4],
    masks_h: [f32; 4],
    mask_gain: [f32; 4],
    reduced: [f32; 4],
    grid: [f32; 4],
}

impl Uniform {
    fn to_bytes(self) -> [u8; UNIFORM_BYTES] {
        let mut out = [0u8; UNIFORM_BYTES];
        let mut cursor = 0;
        for lane in [
            self.rect,
            self.optics,
            self.depth,
            self.steps,
            self.console,
            self.blur,
            self.region,
            self.behind,
            self.behind_knots,
            self.inner,
            self.inner_knots,
            self.outer,
            self.outer_knots,
            self.sizes_w,
            self.sizes_h,
            self.gates,
            self.masks_w,
            self.masks_h,
            self.mask_gain,
            self.reduced,
            self.grid,
        ] {
            for value in lane {
                out[cursor..cursor + 4].copy_from_slice(&value.to_le_bytes());
                cursor += 4;
            }
        }
        out
    }
}

/// The depth-of-field parameters one frame needs, already resolved against
/// that frame's projection.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FrameFocus {
    /// `filter+0x5EC`, the focal length in the filter's units.
    pub focal: f32,
    /// `L * (1 + filter+0x5F4)`, the focus plane's image distance.
    pub focused: f32,

    pub gain: f32,

    pub screen_offset: f32,

    pub screen_scale: f32,
    /// True only when FrameRequest supplies the native GameCamera projection.
    /// Generic inspection perspective keeps its own inverse-depth law.
    pub native_gs_depth: bool,

    pub focus_distance: f32,

    pub console_offset: f32,
    /// The `b` of the same.
    pub console_scale: f32,

    pub near_z: f32,

    pub far_z: f32,

    pub behind: bool,

    pub front: bool,
    /// How many render pixels the console's own draw-target pixel is worth.
    pub pixel_scale: f32,
    /// `filter+0x6BC` x `+0x6C0`, the reduced back-frame every layer is drawn
    /// into.
    pub reduced_frame: (u32, u32),

    pub halved_frame: (f32, f32),
    /// Number of source pixels per pre-rescale texel: two or four.
    pub reduction_factor: f32,

    pub console_frame: (u32, u32),

    pub plan: DofPlan,
}

impl FrameFocus {
    #[expect(
        clippy::cast_precision_loss,
        reason = "console target axes are small whole pixels"
    )]
    pub(crate) fn resolve(
        state: &lycoris_engine::depth_of_field::FocusDepthState,
        width: f32,
        clip: &lycoris_assets::skin::MatrixRows,
    ) -> Option<Self> {
        if !state.active() {
            return None;
        }

        let (console_offset, console_scale) = state.console_screen_transform()?;

        let focus_distance = state.clamped_focus();
        let optics = FocusOptics::new(
            state.scale_x,
            state.window_width,
            state.window_width,
            state.f_value,
            focus_distance,
        );
        let pixel_scale = width / state.window_width;
        if !pixel_scale.is_finite() || pixel_scale <= 0.0 {
            return None;
        }
        let (offset, scale) = screen_transfer_terms(clip)?;
        let focused = optics.focal * (1.0 + optics.reciprocal);
        let gain = optics.aperture_gain();
        if ![optics.focal, focused, gain].iter().all(|v| v.is_finite()) {
            return None;
        }
        // `filter+0x4B0` and the shift ladder, from the console's own z.
        let focus_scaled = (console_offset + console_scale / focus_distance) / 65536.0;
        if !focus_scaled.is_finite() || focus_scaled <= 0.0 {
            return None;
        }
        let shift = lycoris_render::depth_of_field::clut_shift(
            focus_scaled,
            lycoris_engine::depth_of_field::SHIFT_CEILING_3D8,
        );
        let plan = DofPlan::new(
            &optics,
            |z| console_scale / (z - console_offset),
            state.layers_behind(),
            state.layers_front(),
            shift,
            focus_scaled,
        );
        if plan.peak_radius() <= 0.0 || !plan.peak_radius().is_finite() {
            return None;
        }
        let reduction_factor = if console_axis(state.window_width) / 2 < 257 {
            2
        } else {
            4
        };
        Some(Self {
            focal: optics.focal,
            focused,
            gain,
            screen_offset: offset,
            screen_scale: scale,
            native_gs_depth: false,
            focus_distance,
            console_offset,
            console_scale,
            near_z: state.near_z,
            far_z: state.far_z,
            behind: state.behind,
            front: state.front,
            pixel_scale: pixel_scale.max(f32::MIN_POSITIVE),
            reduced_frame: state.reduced_frame(),
            halved_frame: (
                ((console_axis(state.window_width) / reduction_factor).max(1)) as f32,
                ((console_axis(state.window_height) / reduction_factor).max(1)) as f32,
            ),
            reduction_factor: reduction_factor as f32,
            console_frame: (
                console_axis(state.window_width),
                console_axis(state.window_height),
            ),
            plan,
        })
    }

    /// Stable binding order. The final draw composites 0, 2, 1.
    fn slots(&self) -> [Option<&DofLayerPlan>; SLOTS] {
        [
            self.plan.behind.as_ref(),
            self.plan.front_inner.as_ref(),
            self.plan.front_outer.as_ref(),
        ]
    }

    pub(crate) fn layer_size(&self, layer: &DofLayerPlan) -> (u32, u32) {
        let (reduced_w, reduced_h) = self.reduced_frame;
        let width = u32::from(layer.blur.scale);
        let height = (width * reduced_h).checked_div(reduced_w).unwrap_or(width);
        (width.max(1), height.max(1))
    }

    fn palette_bytes(&self) -> Vec<u8> {
        let mut bytes = vec![0; PALETTE_BYTES];
        for (slot, layer) in self.slots().into_iter().enumerate() {
            let Some(layer) = layer else { continue };
            let step = if slot == 0 {
                self.plan.behind_step
            } else {
                self.plan.front_step
            };
            for index in 0..256u16 {
                let i = f32::from(index);
                let distance = self.console_scale / (i * step - self.console_offset);
                let raw = (distance * self.focal / (distance - self.focal) - self.focused).abs()
                    * self.gain;
                let radius = if slot == 0 && i < self.plan.behind_reference_index {
                    layer.radius
                } else if slot != 0 && i > self.plan.far_knot {
                    self.plan.near_radius
                } else if slot != 0 {
                    raw.min(self.plan.front_ceiling)
                } else {
                    raw
                };
                if let Some(g) = lycoris_render::depth_of_field::clut_g(layer, i, radius) {
                    let alpha: f32 = if lycoris_render::depth_of_field::clut_alpha(layer, g) {
                        128.0 / 255.0
                    } else {
                        0.0
                    };
                    let g = f32::from(u8::try_from(g).unwrap_or(0)) / 255.0;
                    let at = (slot * 256 + usize::from(index)) * 16;
                    bytes[at..at + 4].copy_from_slice(&g.to_le_bytes());
                    bytes[at + 4..at + 8].copy_from_slice(&alpha.to_le_bytes());
                }
            }
        }
        bytes
    }

    /// One layer's Gaussian radius, in its own buffer's pixels. `layer+0x24`
    /// is already expressed there, so nothing scales it.
    pub(crate) fn layer_radius(layer: &DofLayerPlan) -> f32 {
        layer.blur.radius
    }

    pub(crate) fn mask_size(&self, layer: &DofLayerPlan) -> (u32, u32) {
        let (reduced_w, reduced_h) = self.reduced_frame;
        let width = u32::from(layer.mask_scale);
        let height = (width * reduced_h).checked_div(reduced_w).unwrap_or(width);
        (width.max(1), height.max(1))
    }

    fn layer_lane(layer: Option<&DofLayerPlan>) -> [f32; 4] {
        match layer {
            None => [0.0, 0.0, 0.0, 0.0],
            Some(layer) => [
                1.0,
                f32::from(layer.blur.alpha) / 128.0,
                layer.knot_radius,
                f32::from(i16::try_from(layer.alpha_threshold).unwrap_or(i16::MAX)),
            ],
        }
    }

    fn gates_lane(slots: [Option<&DofLayerPlan>; SLOTS]) -> [f32; 4] {
        [
            slots[0].and_then(|layer| layer.z_test).unwrap_or(f32::MAX),
            0.0,
            0.0,
            0.0,
        ]
    }

    /// The band lane: knots `+0x04`, `+0x0C`, `+0x10`, `+0x14`.
    fn knot_lane(layer: Option<&DofLayerPlan>) -> [f32; 4] {
        layer.map_or([0.0; 4], |layer| {
            [
                layer.knots[0],
                layer.knots[2],
                layer.knots[3],
                layer.knots[4],
            ]
        })
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a GS draw-target axis is a small positive whole number"
)]
fn console_axis(value: f32) -> u32 {
    if !value.is_finite() || value < 1.0 {
        return 1;
    }
    (value.round() as u32).max(1)
}

fn screen_transfer_terms(clip: &lycoris_assets::skin::MatrixRows) -> Option<(f32, f32)> {
    let (numerator, denominator) =
        clip[2]
            .iter()
            .zip(clip[3])
            .take(3)
            .fold((0.0f32, 0.0f32), |best, (top, bottom)| {
                if bottom.abs() > best.1.abs() {
                    (*top, bottom)
                } else {
                    best
                }
            });
    if denominator == 0.0 {
        return None;
    }
    let offset = numerator / denominator;
    let scale = clip[2][3] - offset * clip[3][3];
    // The identity must hold on every lane, not just the one it was solved
    // on; otherwise the projection is not the form the console inverts.
    for (top, bottom) in clip[2].iter().zip(clip[3]).take(3) {
        let predicted = offset * bottom;
        if (predicted - top).abs() > 1e-3 * top.abs().max(1.0) {
            return None;
        }
    }
    (offset.is_finite() && scale.is_finite() && scale != 0.0).then_some((offset, scale))
}

/// The textures, pipelines and buffers one target size needs.
pub(crate) struct DofPass {
    gpu_timing: std::cell::RefCell<crate::geometry_view::gpu_timing::GpuTiming>,
    width: u32,
    height: u32,
    samples: u32,
    format: wgpu::TextureFormat,
    ping: wgpu::TextureView,

    reduced: wgpu::TextureView,
    /// The console's own z buffer, rebuilt at `filter+0x714` x `+0x718` with
    /// one sample per pixel.
    console_depth: wgpu::TextureView,
    composite_texture: wgpu::Texture,
    composite_view: wgpu::TextureView,
    uniforms: Vec<wgpu::Buffer>,
    weights: wgpu::Buffer,
    palettes: wgpu::Buffer,
    /// Depth resolve, color reduction, seven draws per slot, then composite.
    scene_groups: Vec<wgpu::BindGroup>,
    layer_group: wgpu::BindGroup,
    depth_group: wgpu::BindGroup,
    console_group: wgpu::BindGroup,
    console_depth_pipeline: wgpu::RenderPipeline,
    reduce_pipeline: wgpu::RenderPipeline,
    layer_reduce_pipeline: wgpu::RenderPipeline,
    blur_pipeline: wgpu::RenderPipeline,
    alpha_pipeline: wgpu::RenderPipeline,
    mask_pipeline: wgpu::RenderPipeline,
    mask_blur_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    composite_msaa_pipeline: Option<wgpu::RenderPipeline>,
    layer_views: Vec<wgpu::TextureView>,
    mask_views: Vec<wgpu::TextureView>,
    mask_ping: wgpu::TextureView,
}

/// The draw index of the console z-buffer rebuild. It runs before everything
/// else, exactly as the GS's own z buffer exists before the filter reads it.
const CONSOLE_DEPTH_DRAW: usize = 0;

const REDUCE_DRAW: usize = 1;

/// The first per-slot draw.
const SLOT_BASE: usize = 2;

/// The draw index of the composite.
const COMPOSITE_DRAW: usize = SLOT_BASE + SLOTS * DRAWS_PER_SLOT;

/// Uniform buffers and scene bind groups this pass needs.
const DRAWS: usize = COMPOSITE_DRAW + 1;

impl DofPass {
    /// Build the pass for one target. `source` is the resolved colour view,
    /// `depth` the scene's depth attachment view.
    pub(crate) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        samples: u32,
        source: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> io::Result<Self> {
        let probe = std::env::var_os("LYCORIS_UPLOAD_PROBE")
            .is_some_and(|value| value == "1")
            .then(Instant::now);
        if width == 0 || height == 0 {
            return Err(io::Error::other("depth of field needs a non-empty target"));
        }
        let depth_kind = if samples > 1 {
            "texture_depth_multisampled_2d"
        } else {
            "texture_depth_2d"
        };
        let source_text = include_str!("dof_pass.wgsl").replace("DEPTH_TEXTURE_TYPE", depth_kind);
        // A shader or pipeline this pass cannot build must be an error, not a
        // silently dropped submission: wgpu's default handler only logs, and
        // an invalid pipeline makes the whole encoder invalid, which looks
        // exactly like the filter being off.
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("depth of field"),
            source: wgpu::ShaderSource::Wgsl(source_text.into()),
        });
        let make_texture = |label, usage, texture_format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: texture_format,
                usage,
                view_formats: &[],
            })
        };
        let blur_usage =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let ping = make_texture("depth of field ping", blur_usage, format);
        let reduced_texture = make_texture("depth of field back frame", blur_usage, format);
        let layers: Vec<wgpu::Texture> = (0..SLOTS)
            .map(|_| make_texture("depth of field layer", blur_usage, format))
            .collect();
        let masks: Vec<wgpu::Texture> = (0..SLOTS)
            .map(|_| make_texture("depth of field mask", blur_usage, MASK_FORMAT))
            .collect();
        let mask_ping_texture = make_texture("depth of field mask ping", blur_usage, MASK_FORMAT);
        let console_depth_texture =
            make_texture("depth of field console z", blur_usage, CONSOLE_DEPTH_FORMAT);
        // Binding 4 must never name the texture a draw is writing, or the
        // render pass's usage scope conflicts. The draws that build a mask do
        // not read one, so they bind this instead.
        let mask_placeholder = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth of field mask placeholder"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: MASK_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let composite_texture = make_texture(
            "depth of field composite",
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            format,
        );
        let ping_view = ping.create_view(&Default::default());
        let reduced_view = reduced_texture.create_view(&Default::default());
        let layer_views: Vec<wgpu::TextureView> = layers
            .iter()
            .map(|texture| texture.create_view(&Default::default()))
            .collect();
        let mask_views: Vec<wgpu::TextureView> = masks
            .iter()
            .map(|texture| texture.create_view(&Default::default()))
            .collect();
        let mask_ping = mask_ping_texture.create_view(&Default::default());
        let console_depth = console_depth_texture.create_view(&Default::default());
        let placeholder = mask_placeholder.create_view(&Default::default());
        let composite_view = composite_texture.create_view(&Default::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("depth of field linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let scene_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("depth of field scene"),
            entries: &[
                texture_entry(0, false),
                uniform_entry(1, UNIFORM_BYTES as u64),
                uniform_entry(2, (KERNELS * KERNEL_FLOATS * 4) as u64),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_entry(4, false),
                uniform_entry(5, PALETTE_BYTES as u64),
            ],
        });
        let layer_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("depth of field layers"),
            entries: &[
                texture_entry(0, false),
                texture_entry(1, false),
                texture_entry(2, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: samples > 1,
                    },
                    count: None,
                },
                texture_entry(4, false),
                texture_entry(5, false),
                texture_entry(6, false),
                console_depth_entry(7),
            ],
        });
        // `console_depth_resolve` writes the rebuilt z buffer, so its group 1
        // carries the scene's own depth attachment alone.
        let depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("depth of field depth"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: samples > 1,
                },
                count: None,
            }],
        });
        let depth_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("depth of field depth"),
            layout: &depth_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(depth),
            }],
        });
        // `mask_build` writes one of the mask textures, so its group 1 must not
        // bind them: it carries the rebuilt console z buffer alone.
        let console_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("depth of field console z"),
            entries: &[console_depth_entry(7)],
        });
        let console_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("depth of field console z"),
            layout: &console_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&console_depth),
            }],
        });
        // Depth/color reductions, seven draws per slot, then the composite.
        let uniforms: Vec<wgpu::Buffer> = (0..DRAWS)
            .map(|_| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("depth of field uniform"),
                    size: UNIFORM_BYTES as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        let weights = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("depth of field kernel"),
            size: (KERNELS * KERNEL_FLOATS * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let palettes = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("depth of field byte palettes"),
            size: PALETTE_BYTES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let resources_done = probe.map(|_| Instant::now());
        // Binding 4 is the mask used by the two alpha stamps. Gaussian draws
        // sample the already stamped layer RGBA; mask-writing draws bind a
        // placeholder here to avoid a read/write usage conflict.
        let scene_group = |label,
                           texture: &wgpu::TextureView,
                           uniform: &wgpu::Buffer,
                           mask: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &scene_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(texture),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: weights.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(mask),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: palettes.as_entire_binding(),
                    },
                ],
            })
        };
        let mut scene_groups = Vec::with_capacity(DRAWS);
        // The rebuilt console z buffer. Binding 0 is unused by that entry
        // point but the shared layout needs it.
        scene_groups.push(scene_group(
            "depth of field console z",
            source,
            &uniforms[CONSOLE_DEPTH_DRAW],
            &placeholder,
        ));
        scene_groups.push(scene_group(
            "depth of field back frame",
            source,
            &uniforms[REDUCE_DRAW],
            &placeholder,
        ));
        for (slot, mask_view) in mask_views.iter().enumerate() {
            let base = SLOT_BASE + slot * DRAWS_PER_SLOT;
            // The mask build reads only the depth attachment and the uniform;
            // binding 0 is unused by that entry point but the layout needs it.
            scene_groups.push(scene_group(
                "depth of field mask",
                source,
                &uniforms[base],
                &placeholder,
            ));
            scene_groups.push(scene_group(
                "depth of field mask blur h",
                mask_view,
                &uniforms[base + 1],
                &placeholder,
            ));
            scene_groups.push(scene_group(
                "depth of field mask blur v",
                &mask_ping,
                &uniforms[base + 2],
                &placeholder,
            ));
            scene_groups.push(scene_group(
                "depth of field layer rescale",
                &reduced_view,
                &uniforms[base + 3],
                mask_view,
            ));
            scene_groups.push(scene_group(
                "depth of field layer blur h",
                &layer_views[slot],
                &uniforms[base + 4],
                &placeholder,
            ));
            scene_groups.push(scene_group(
                "depth of field layer blur v",
                &ping_view,
                &uniforms[base + 5],
                &placeholder,
            ));
            scene_groups.push(scene_group(
                "depth of field final alpha stamp",
                source,
                &uniforms[base + 6],
                mask_view,
            ));
        }
        scene_groups.push(scene_group(
            "depth of field composite",
            source,
            &uniforms[COMPOSITE_DRAW],
            &placeholder,
        ));
        let layer_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("depth of field layers"),
            layout: &layer_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&layer_views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&layer_views[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&layer_views[2]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&mask_views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&mask_views[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&mask_views[2]),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&console_depth),
                },
            ],
        });
        let blur_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("depth of field blur"),
            bind_group_layouts: &[Some(&scene_layout)],
            immediate_size: 0,
        });
        let composite_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("depth of field composite"),
            bind_group_layouts: &[Some(&scene_layout), Some(&layer_layout)],
            immediate_size: 0,
        });
        let resolve_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("depth of field console z"),
            bind_group_layouts: &[Some(&scene_layout), Some(&depth_layout)],
            immediate_size: 0,
        });
        let mask_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("depth of field mask"),
            bind_group_layouts: &[Some(&scene_layout), Some(&console_layout)],
            immediate_size: 0,
        });
        let groups_done = probe.map(|_| Instant::now());
        let make_pipeline =
            |label, layout: &wgpu::PipelineLayout, entry, target: wgpu::TextureFormat, count| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(layout),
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
                        targets: &[Some(wgpu::ColorTargetState {
                            format: target,
                            blend: None,
                            write_mask: if entry == "layer_alpha_stamp" {
                                wgpu::ColorWrites::ALPHA
                            } else {
                                wgpu::ColorWrites::ALL
                            },
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let composite_msaa_pipeline = (samples > 1).then(|| {
            make_pipeline(
                "depth of field multisampled composite",
                &composite_layout,
                "composite",
                format,
                samples,
            )
        });
        let pipeline = |label, layout: &wgpu::PipelineLayout, entry, target| {
            make_pipeline(label, layout, entry, target, 1)
        };
        let pass = Self {
            gpu_timing: Default::default(),
            width,
            height,
            samples,
            format,
            ping: ping_view,
            reduced: reduced_view,
            console_depth,
            composite_texture,
            composite_view,
            uniforms,
            weights,
            palettes,
            scene_groups,
            layer_group,
            depth_group,
            console_group,
            console_depth_pipeline: pipeline(
                "depth of field console z",
                &resolve_layout,
                "console_depth_resolve",
                CONSOLE_DEPTH_FORMAT,
            ),
            reduce_pipeline: pipeline("depth of field reduce", &blur_layout, "reduce", format),
            layer_reduce_pipeline: pipeline(
                "depth of field layer rescale",
                &blur_layout,
                "layer_reduce",
                format,
            ),
            blur_pipeline: pipeline(
                "depth of field layer blur",
                &blur_layout,
                "layer_blur",
                format,
            ),
            alpha_pipeline: pipeline(
                "depth of field alpha stamp",
                &blur_layout,
                "layer_alpha_stamp",
                format,
            ),
            mask_pipeline: pipeline(
                "depth of field mask",
                &mask_layout,
                "mask_build",
                MASK_FORMAT,
            ),
            mask_blur_pipeline: pipeline(
                "depth of field mask blur",
                &blur_layout,
                "mask_blur",
                MASK_FORMAT,
            ),
            composite_pipeline: pipeline(
                "depth of field composite",
                &composite_layout,
                "composite",
                format,
            ),
            composite_msaa_pipeline,
            layer_views,
            mask_views,
            mask_ping,
        };
        let pipelines_done = probe.map(|_| Instant::now());
        if let Some(error) = pollster::block_on(validation.pop()) {
            return Err(io::Error::other(format!(
                "depth of field could not be built: {error}"
            )));
        }
        if let (Some(start), Some(resources), Some(groups), Some(pipelines)) =
            (probe, resources_done, groups_done, pipelines_done)
        {
            let done = Instant::now();
            eprintln!(
                "DOFTIMING new width={} height={} samples={} resources_ms={:.6} groups_ms={:.6} pipelines_ms={:.6} validation_ms={:.6} total_ms={:.6}",
                width,
                height,
                samples,
                resources.duration_since(start).as_secs_f64() * 1000.0,
                groups.duration_since(resources).as_secs_f64() * 1000.0,
                pipelines.duration_since(groups).as_secs_f64() * 1000.0,
                done.duration_since(pipelines).as_secs_f64() * 1000.0,
                done.duration_since(start).as_secs_f64() * 1000.0,
            );
        }
        Ok(pass)
    }

    /// Whether this pass still matches the target it was built for.
    pub(crate) fn matches(
        &self,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        samples: u32,
    ) -> bool {
        self.format == format
            && self.width == width
            && self.height == height
            && self.samples == samples
    }

    /// Blur, composite and copy the answer back over `target`.
    ///
    /// `rect` is the letterboxed rectangle the scene occupies; everything
    /// outside it is left exactly as the colour pass left it, because only
    /// that rectangle is copied back. A multisampled `continuation` retains
    /// the filtered color for the following portrait pass; it is loaded and
    /// resolved into the private output to avoid sampling/resolve aliasing.
    /// When supplied, `preceding` is submitted ahead of this pass in the same
    /// queue call; it remains a separate command buffer so ordering is explicit.
    #[expect(
        clippy::cast_precision_loss,
        reason = "viewport and tap counts this path never brings near 2^24"
    )]
    #[expect(
        clippy::too_many_arguments,
        reason = "explicit device, target, focus and ordered submission inputs"
    )]
    pub(crate) fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::Texture,
        rect: [u32; 4],
        focus: &FrameFocus,
        continuation: Option<&wgpu::TextureView>,
        preceding: Option<wgpu::CommandBuffer>,
    ) -> io::Result<()> {
        let probe = std::env::var_os("LYCORIS_UPLOAD_PROBE")
            .is_some_and(|value| value == "1")
            .then(Instant::now);
        let [x, y, width, height] = rect;
        if width == 0 || height == 0 {
            if let Some(command) = preceding {
                queue.submit([command]);
            }
            return Ok(());
        }
        let slots = focus.slots();
        let continuation = continuation.filter(|_| self.samples > 1);
        // The console's own draw target. Every stage but the composite works at
        // an absolute console size, and the rebuilt z buffer is no different —
        // it only has to fit the texture this pass allocated.
        let grid = (
            focus.console_frame.0.min(self.width),
            focus.console_frame.1.min(self.height),
        );
        let rect_lane = [x as f32, y as f32, width as f32, height as f32];
        let flags = f32::from(u8::from(focus.behind))
            + 2.0 * f32::from(u8::from(focus.front))
            + 4.0 * f32::from(u8::from(focus.native_gs_depth));
        let base = Uniform {
            rect: rect_lane,
            optics: [
                focus.focal,
                focus.focused,
                focus.gain,
                focus.plan.front_ceiling,
            ],
            depth: [
                focus.screen_offset,
                focus.screen_scale,
                focus.focus_distance,
                flags,
            ],
            steps: [
                self.width as f32,
                self.height as f32,
                focus.plan.behind_step,
                focus.plan.front_step,
            ],
            console: [
                focus.console_offset,
                focus.console_scale,
                focus.near_z,
                focus.far_z,
            ],
            blur: [0.0; 4],
            region: [0.0; 4],
            behind: FrameFocus::layer_lane(slots[0]),
            behind_knots: FrameFocus::knot_lane(slots[0]),
            inner: FrameFocus::layer_lane(slots[1]),
            inner_knots: FrameFocus::knot_lane(slots[1]),
            outer: FrameFocus::layer_lane(slots[2]),
            outer_knots: FrameFocus::knot_lane(slots[2]),
            sizes_w: [0.0; 4],
            sizes_h: [0.0; 4],
            gates: FrameFocus::gates_lane(slots),
            masks_w: [0.0; 4],
            masks_h: [0.0; 4],
            mask_gain: [0.0; 4],
            reduced: [
                focus.reduced_frame.0 as f32,
                focus.reduced_frame.1 as f32,
                focus.halved_frame.0,
                focus.halved_frame.1,
            ],
            grid: [
                grid.0 as f32,
                grid.1 as f32,
                self.samples as f32,
                focus.reduction_factor,
            ],
        };

        let mut kernel_bytes = vec![0u8; KERNELS * KERNEL_FLOATS * 4];
        let mut taps = [0usize; SLOTS];
        let mut mask_taps = [0usize; SLOTS];
        let mut regions = [[1u32; 2]; SLOTS];
        let mut mask_regions = [[1u32; 2]; SLOTS];
        let mut mask_gain = [0.0f32; SLOTS];
        let mut pack = |kernel: usize, radius: f32| -> usize {
            let table = slide_table(radius);
            let count = table.len().min(MAX_TAPS);
            for (index, record) in table[..count].iter().enumerate() {
                let at = (kernel * KERNEL_FLOATS + index * 2) * 4;
                kernel_bytes[at..at + 4].copy_from_slice(&record.alpha.to_le_bytes());
                kernel_bytes[at + 4..at + 8].copy_from_slice(&record.offset.to_le_bytes());
            }
            count
        };
        for (slot, layer) in slots.iter().enumerate() {
            let Some(layer) = layer else { continue };
            taps[slot] = pack(slot, FrameFocus::layer_radius(layer));
            mask_taps[slot] = pack(SLOTS + slot, layer.mask_radius);
            let (w, h) = focus.layer_size(layer);
            regions[slot] = [w.min(self.width), h.min(self.height)];
            let (mw, mh) = focus.mask_size(layer);
            mask_regions[slot] = [mw.min(self.width), mh.min(self.height)];
            // The byte modulation factor; WGSL truncates before doubling.
            mask_gain[slot] = f32::from(layer.mask_gain);
        }
        queue.write_buffer(&self.weights, 0, &kernel_bytes);
        queue.write_buffer(&self.palettes, 0, &focus.palette_bytes());
        let sizes = Uniform {
            sizes_w: [
                regions[0][0] as f32,
                regions[1][0] as f32,
                regions[2][0] as f32,
                0.0,
            ],
            sizes_h: [
                regions[0][1] as f32,
                regions[1][1] as f32,
                regions[2][1] as f32,
                0.0,
            ],
            masks_w: [
                mask_regions[0][0] as f32,
                mask_regions[1][0] as f32,
                mask_regions[2][0] as f32,
                0.0,
            ],
            masks_h: [
                mask_regions[0][1] as f32,
                mask_regions[1][1] as f32,
                mask_regions[2][1] as f32,
                0.0,
            ],
            mask_gain: [mask_gain[0], mask_gain[1], mask_gain[2], 0.0],
            ..base
        };
        for (slot, layer) in slots.iter().enumerate() {
            if layer.is_none() {
                continue;
            }
            let at = SLOT_BASE + slot * DRAWS_PER_SLOT;
            let region = [regions[slot][0] as f32, regions[slot][1] as f32];
            let mask = [mask_regions[slot][0] as f32, mask_regions[slot][1] as f32];
            let weight_base = (slot * KERNEL_FLOATS) as f32;
            let mask_base = ((SLOTS + slot) * KERNEL_FLOATS) as f32;
            let which = slot as f32;
            let draws = [
                Uniform {
                    blur: [0.0, 0.0, 0.0, which],
                    region: [mask[0], mask[1], mask_base, focus.pixel_scale],
                    ..sizes
                },
                Uniform {
                    blur: [mask_taps[slot] as f32, 1.0, 0.0, which],
                    region: [mask[0], mask[1], mask_base, focus.pixel_scale],
                    ..sizes
                },
                Uniform {
                    blur: [mask_taps[slot] as f32, 0.0, 1.0, which],
                    region: [mask[0], mask[1], mask_base, focus.pixel_scale],
                    ..sizes
                },
                Uniform {
                    blur: [0.0, 0.0, 0.0, which],
                    region: [region[0], region[1], weight_base, focus.pixel_scale],
                    ..sizes
                },
                Uniform {
                    blur: [taps[slot] as f32, 1.0, 0.0, which],
                    region: [region[0], region[1], weight_base, focus.pixel_scale],
                    ..sizes
                },
                Uniform {
                    blur: [taps[slot] as f32, 0.0, 1.0, which],
                    region: [region[0], region[1], weight_base, focus.pixel_scale],
                    ..sizes
                },
                Uniform {
                    blur: [0.0, 0.0, 0.0, which],
                    region: [region[0], region[1], weight_base, focus.pixel_scale],
                    ..sizes
                },
            ];
            for (index, draw) in draws.iter().enumerate() {
                queue.write_buffer(&self.uniforms[at + index], 0, &draw.to_bytes());
            }
        }
        queue.write_buffer(&self.uniforms[COMPOSITE_DRAW], 0, &sizes.to_bytes());

        let reduce = Uniform {
            blur: [0.0; 4],
            region: [
                focus.reduced_frame.0 as f32,
                focus.reduced_frame.1 as f32,
                0.0,
                focus.pixel_scale,
            ],
            ..sizes
        };
        queue.write_buffer(&self.uniforms[REDUCE_DRAW], 0, &reduce.to_bytes());
        // The console's own z buffer, rebuilt at filter+0x714 x +0x718.
        let console_depth = Uniform {
            blur: [0.0; 4],
            region: [grid.0 as f32, grid.1 as f32, 0.0, focus.pixel_scale],
            ..sizes
        };
        queue.write_buffer(
            &self.uniforms[CONSOLE_DEPTH_DRAW],
            0,
            &console_depth.to_bytes(),
        );
        let upload_done = probe.map(|_| Instant::now());
        if std::env::var("LYCORIS_DOF_TRACE").is_ok() {
            eprintln!(
                "dof: rect {rect:?} reduced {:?} L {} focused {} gain {} D {} screen({}, {}) console({}, {}) steps({}, {}) slots {:?} taps {taps:?} regions {regions:?}",
                focus.reduced_frame,
                focus.focal,
                focus.focused,
                focus.gain,
                focus.focus_distance,
                focus.screen_offset,
                focus.screen_scale,
                focus.console_offset,
                focus.console_scale,
                focus.plan.behind_step,
                focus.plan.front_step,
                slots.map(|layer| layer.map(|layer| (
                    layer.radius,
                    layer.blur.scale,
                    layer.blur.radius,
                    layer.blur.alpha,
                    layer.knots
                ))),
            );
        }
        let trace = std::env::var("LYCORIS_DOF_TRACE").is_ok();
        let validation = trace.then(|| device.push_error_scope(wgpu::ErrorFilter::Validation));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("depth of field"),
        });
        let gpu_sample = self.gpu_timing.borrow_mut().begin(
            device,
            queue,
            &mut encoder,
            "depth_of_field",
            None,
            [self.width, self.height, self.samples],
        );
        let offscreen = |encoder: &mut wgpu::CommandEncoder,
                         view: &wgpu::TextureView,
                         pipeline: &wgpu::RenderPipeline,
                         group: usize,
                         (vw, vh): (u32, u32),
                         second: Option<&wgpu::BindGroup>| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("depth of field layer"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if group >= SLOT_BASE && (group - SLOT_BASE) % DRAWS_PER_SLOT == 6 {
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
            pass.set_viewport(0.0, 0.0, vw as f32, vh as f32, 0.0, 1.0);
            pass.set_scissor_rect(0, 0, vw, vh);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.scene_groups[group], &[]);
            if let Some(second) = second {
                pass.set_bind_group(1, second, &[]);
            }
            pass.draw(0..3, 0..1);
        };

        offscreen(
            &mut encoder,
            &self.console_depth,
            &self.console_depth_pipeline,
            CONSOLE_DEPTH_DRAW,
            grid,
            Some(&self.depth_group),
        );

        let back_frame = (
            focus.reduced_frame.0.min(self.width),
            focus.reduced_frame.1.min(self.height),
        );
        offscreen(
            &mut encoder,
            &self.reduced,
            &self.reduce_pipeline,
            REDUCE_DRAW,
            back_frame,
            None,
        );
        for slot in [0, 2, 1] {
            if slots[slot].is_none() {
                continue;
            }
            let [rw, rh] = regions[slot];
            let [mw, mh] = mask_regions[slot];

            let steps: [(&wgpu::TextureView, &wgpu::RenderPipeline, u32, u32); DRAWS_PER_SLOT] = [
                (&self.mask_views[slot], &self.mask_pipeline, mw, mh),
                (&self.mask_ping, &self.mask_blur_pipeline, mw, mh),
                (&self.mask_views[slot], &self.mask_blur_pipeline, mw, mh),
                (&self.layer_views[slot], &self.layer_reduce_pipeline, rw, rh),
                (&self.ping, &self.blur_pipeline, rw, rh),
                (&self.layer_views[slot], &self.blur_pipeline, rw, rh),
                (&self.layer_views[slot], &self.alpha_pipeline, rw, rh),
            ];
            for (index, (view, pipeline, vw, vh)) in steps.into_iter().enumerate() {
                offscreen(
                    &mut encoder,
                    view,
                    pipeline,
                    SLOT_BASE + slot * DRAWS_PER_SLOT + index,
                    (vw, vh),
                    (index == 0).then_some(&self.console_group),
                );
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("depth of field composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: continuation.unwrap_or(&self.composite_view),
                    depth_slice: None,
                    resolve_target: continuation.map(|_| &self.composite_view),
                    ops: wgpu::Operations {
                        load: if continuation.is_some() {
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
            pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
            pass.set_scissor_rect(x, y, width, height);
            pass.set_pipeline(if continuation.is_some() {
                self.composite_msaa_pipeline
                    .as_ref()
                    .unwrap_or(&self.composite_pipeline)
            } else {
                &self.composite_pipeline
            });
            pass.set_bind_group(0, &self.scene_groups[COMPOSITE_DRAW], &[]);
            pass.set_bind_group(1, &self.layer_group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.composite_texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: target,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let encode_done = probe.map(|_| Instant::now());
        self.gpu_timing.borrow_mut().end(&mut encoder, gpu_sample);
        let command = encoder.finish();
        if let Some(preceding) = preceding {
            // Submission order is execution order. DoF therefore observes the
            // resolved scene exactly as it did with two queue calls. The
            // uploads above name only this pass's private buffers, so moving
            // them before the scene command buffer cannot alias a scene read.
            queue.submit([preceding, command]);
        } else {
            queue.submit([command]);
        }
        let submit_done = probe.map(|_| Instant::now());
        if let Some(error) = validation.and_then(|scope| pollster::block_on(scope.pop())) {
            eprintln!("dof: submission refused: {error}");
        }
        if let (Some(start), Some(upload), Some(encode), Some(submit)) =
            (probe, upload_done, encode_done, submit_done)
        {
            let done = Instant::now();
            eprintln!(
                "DOFTIMING run width={} height={} upload_ms={:.6} encode_ms={:.6} submit_ms={:.6} validation_ms={:.6} total_ms={:.6}",
                width,
                height,
                upload.duration_since(start).as_secs_f64() * 1000.0,
                encode.duration_since(upload).as_secs_f64() * 1000.0,
                submit.duration_since(encode).as_secs_f64() * 1000.0,
                done.duration_since(submit).as_secs_f64() * 1000.0,
                done.duration_since(start).as_secs_f64() * 1000.0,
            );
        }
        Ok(())
    }
}

fn texture_entry(binding: u32, multisampled: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled,
        },
        count: None,
    }
}

fn console_depth_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn uniform_entry(binding: u32, size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: std::num::NonZeroU64::new(size),
        },
        count: None,
    }
}

#[cfg(test)]
#[path = "../tests/unit/dof_pass/tests.rs"]
mod tests;
