//! The light flare, a full-screen bright-pass bloom drawn after the transparent
//! list and before the filter-texture pass; the light glare, an alpha-masked
//! blur; and the glare prepare pass, the masked mode's alpha clear. Both
//! filters share one set of mip textures.
use crate::pass_timing::{TimedPass, TimedPasses};
use egui_wgpu::wgpu;
use lycoris_engine::world::background_environment::LightState;
use lycoris_engine::world::global_visual::{DRAW_HEIGHT, DRAW_WIDTH};
use lycoris_render::view::{CanvasExtent, FIT_EXTENSION_MAX};
use std::io;

/// Level k is (256 >> k)^2.
const LEVEL_SIZES: [u32; 5] = [256, 128, 64, 32, 16];

/// Console pixels per level-0 texel: the 576x416 draw buffer squashed to 256².
/// The shaders hold the same values.
const NATIVE_PER_TEXEL: [f32; 2] = [
    DRAW_WIDTH as f32 / LEVEL_SIZES[0] as f32,
    DRAW_HEIGHT as f32 / LEVEL_SIZES[0] as f32,
];

/// The texel grid `[width, height]` level 0 spreads over the picture; level
/// k is this shifted right by k. The 576x416 window squashes into 256²; a Fit
/// to window canvas `extent` times the composed frame gets 256 * extent texels
/// on that axis, so a texel covers the same part of the picture and the glow
/// keeps its shape and reach rather than stretching with the canvas. Whole
/// 16-texel blocks keep the four halvings exact; held to [`level_room`].
/// 256x256 without a canvas.
pub(crate) fn level_grid(canvas: CanvasExtent) -> [u32; 2] {
    let base = LEVEL_SIZES[0];
    let blocks = (level_room() / 16) as f32;
    let axis = |extent: f32| {
        if !(extent > 1.0) {
            return base;
        }
        let texels = (base as f32 * extent / 16.0).round().min(blocks) as u32 * 16;
        texels.max(base)
    };
    [axis(canvas.x), axis(canvas.y)]
}

/// Level 0's allocated side: the widest grid [`FIT_EXTENSION_MAX`] allows,
/// in whole 16-texel blocks. Every pass draws and reads only the frame's
/// [`level_grid`], so 4:3 and 16:9 see exactly 256².
fn level_room() -> u32 {
    let blocks = (LEVEL_SIZES[0] as f32 * FIT_EXTENSION_MAX.max(1.0) / 16.0).ceil();
    (blocks.min(256.0) as u32 * 16).max(LEVEL_SIZES[0])
}
/// Level count by preset N.
const BRIGHT_THRESHOLD: u32 = 4;
/// Layer table by preset N.
const LAYERS: [&[usize]; 4] = [&[2], &[2, 3], &[2, 3, 4], &[1, 2, 3, 4]];
const PARAM_STRIDE: u64 = 256;
const GLARE_UNIFORM_BYTES: usize = 128;
const MAX_STAGES: u64 = 16;

/// The live light settings (strength, falloff, colour and the four control
/// bytes), reduced to what the packet uses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FlareSettings {
    strength: f32,
    bias: f32,
    colour: u32,
    preset: usize,
    masked: bool,
}

impl FlareSettings {
    /// Nothing draws while the enable byte is clear.
    /// N = 0 reads the byte before each table; it is refused, not guessed.
    pub(crate) fn from_state(state: LightState) -> Option<Self> {
        let [preset, _sixteen_bit, masked, enabled] = state.bytes_ac_af;
        if enabled == 0 || !(1..=4).contains(&preset) {
            return None;
        }
        Some(Self {
            strength: f32::from_bits(state.strength_a0),
            bias: f32::from_bits(state.falloff_a4),
            colour: state.colour_a8,
            preset: usize::from(preset),
            masked: masked != 0,
        })
    }

    pub(crate) fn masked(self) -> bool {
        self.masked
    }

    /// Chain gain: k = 0x80 + max(0, (max(R,G,B) - 200) / 3).
    pub(crate) fn chain_gain(self) -> u32 {
        let [r, g, b, _] = self.colour.to_le_bytes();
        let peak = i32::from(r.max(g).max(b));
        (0x80 + ((peak - 200) / 3).max(0)) as u32
    }

    /// Layer weights `trunc(128 (1 + falloff)^i / (N + 1))` in table order. The
    /// unclamped word can carry above 255 into the next RGBAQ byte; this clamps.
    pub(crate) fn layer_weights(self) -> Vec<(usize, u32)> {
        let layers = LAYERS[self.preset - 1];
        let mut factor = 1.0f32;
        layers
            .iter()
            .map(|&level| {
                let weight = (128.0 * factor / (self.preset as f32 + 1.0)).max(0.0) as u32;
                factor *= 1.0 + self.bias;
                (level, weight.min(255))
            })
            .collect()
    }

    /// RGBAQ alpha of the composite, `trunc(128 * strength)`.
    pub(crate) fn composite_alpha(self) -> u32 {
        (128.0 * self.strength).clamp(0.0, 255.0) as u32
    }

    /// RGBAQ = colour | 0x80000000: threshold RGB bytes and alpha byte.
    pub(crate) fn threshold(self) -> [f32; 4] {
        let [r, g, b, a] = self.colour.to_le_bytes();
        [
            f32::from(r),
            f32::from(g),
            f32::from(b),
            f32::from(a | 0x80),
        ]
    }
}

/// Glare level count by preset N.
const GLARE_LEVEL_COUNTS: [usize; 5] = [3, 4, 4, 5, 5];
/// Glare layer table by preset N.
const GLARE_LAYERS: [&[usize]; 5] = [&[2], &[2, 3], &[1, 2, 3], &[1, 2, 3, 4], &[0, 1, 2, 3, 4]];

/// The live light-glare settings, reduced to what the packet uses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GlareSettings {
    strength: f32,
    bias: f32,
    colour: u32,
    preset: usize,
    masked: bool,
}

impl GlareSettings {
    /// Nothing draws while the enable byte is clear; N = 0 would divide by zero.
    pub(crate) fn from_state(state: LightState) -> Option<Self> {
        let [preset, _sixteen_bit, masked, enabled] = state.bytes_ac_af;
        if enabled == 0 || !(1..=5).contains(&preset) {
            return None;
        }
        Some(Self {
            strength: f32::from_bits(state.strength_a0),
            bias: f32::from_bits(state.falloff_a4),
            colour: state.colour_a8,
            preset: usize::from(preset),
            masked: masked != 0,
        })
    }

    pub(crate) fn masked(self) -> bool {
        self.masked
    }

    /// c = strength/N, w = c and w = w/(1 - w) N times; each layer draws with
    /// trunc(128 w), then w *= (1 + falloff)(1 - strength/N).
    pub(crate) fn layer_alphas(self) -> Vec<(usize, u32)> {
        let n = self.preset as f32;
        let share = self.strength / n;
        let mut weight = share;
        for _ in 0..self.preset {
            weight /= 1.0 - weight;
        }
        GLARE_LAYERS[self.preset - 1]
            .iter()
            .map(|&level| {
                let alpha = (128.0 * weight).clamp(0.0, 255.0) as u32;
                weight *= (1.0 + self.bias) * (1.0 - share);
                (level, alpha)
            })
            .collect()
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Params {
    scale: [f32; 2],
    bias: [f32; 2],
    origin: [f32; 2],
    limit: [f32; 2],
    modulate: f32,
    alpha: f32,
    masked: u32,
    pad: u32,
    threshold: [f32; 4],
}

impl Params {
    fn bytes(&self) -> [u8; 64] {
        let mut out = [0u8; 64];
        let words: [u32; 16] = [
            self.scale[0].to_bits(),
            self.scale[1].to_bits(),
            self.bias[0].to_bits(),
            self.bias[1].to_bits(),
            self.origin[0].to_bits(),
            self.origin[1].to_bits(),
            self.limit[0].to_bits(),
            self.limit[1].to_bits(),
            self.modulate.to_bits(),
            self.alpha.to_bits(),
            self.masked,
            self.pad,
            self.threshold[0].to_bits(),
            self.threshold[1].to_bits(),
            self.threshold[2].to_bits(),
            self.threshold[3].to_bits(),
        ];
        for (chunk, word) in out.chunks_exact_mut(4).zip(words) {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        out
    }
}

struct Level {
    view: wgpu::TextureView,
    source: wgpu::BindGroup,
}

pub(crate) struct LightFlarePass {
    levels: Vec<Level>,
    accumulator: Level,
    frame: wgpu::RenderPipeline,
    level: wgpu::RenderPipeline,
    accumulate: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    params: wgpu::Buffer,
    params_bind: wgpu::BindGroup,
    glare_params: wgpu::Buffer,
    glare_params_bind: wgpu::BindGroup,
    glare_uniform: wgpu::Buffer,
    glare_uniform_bind: wgpu::BindGroup,
    glare_levels_bind: wgpu::BindGroup,
    glare_composite: wgpu::RenderPipeline,
    prepare: wgpu::RenderPipeline,
    /// [`Self::prepare`] for a pass with the scene's depth attachment.
    prepare_in_scene: wgpu::RenderPipeline,
    /// Alpha only, to the blend constant's alpha.
    alpha_fill: wgpu::RenderPipeline,
    samples: u32,
}

impl LightFlarePass {
    pub(crate) fn new(
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        samples: u32,
    ) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("light flare linear sampling"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("light flare level"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("light flare stage registers"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(64),
                },
                count: None,
            }],
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("light flare stage registers"),
            size: PARAM_STRIDE * MAX_STAGES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let params_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("light flare stage registers"),
            layout: &params_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &params,
                    offset: 0,
                    size: wgpu::BufferSize::new(64),
                }),
            }],
        });
        let glare_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("light glare stage registers"),
            size: PARAM_STRIDE * MAX_STAGES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let glare_params_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("light glare stage registers"),
            layout: &params_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &glare_params,
                    offset: 0,
                    size: wgpu::BufferSize::new(64),
                }),
            }],
        });
        let make_level = |size: u32, label: &str| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let source = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &texture_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            });
            Level { view, source }
        };
        // Allocated for the widest Fit to window grid; a frame uses its own.
        let room = level_room();
        let levels: Vec<Level> = (0..LEVEL_SIZES.len())
            .map(|level| make_level(room >> level, "light flare mip level"))
            .collect();
        let accumulator = make_level(room, "light flare level 0 after the bright pass");

        let (texture_type, samples_text, sample_argument) = if samples > 1 {
            (
                "texture_multisampled_2d<f32>",
                samples.to_string(),
                "sample",
            )
        } else {
            ("texture_2d<f32>", "1".to_owned(), "0")
        };
        let frame_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("light flare level 0"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("light_flare_frame.wgsl")
                    .replace("FRAME_TEXTURE", texture_type)
                    .replace("FRAME_SAMPLES", &samples_text)
                    .replace("FRAME_SAMPLE_ARGUMENT", sample_argument)
                    .into(),
            ),
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("light flare passes"),
            source: wgpu::ShaderSource::Wgsl(include_str!("light_flare_pass.wgsl").into()),
        });
        let pipeline = |module: &wgpu::ShaderModule,
                        layout: &wgpu::BindGroupLayout,
                        entry: &str,
                        blend: Option<wgpu::BlendState>,
                        writes: wgpu::ColorWrites,
                        sample_count: u32| {
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(entry),
                bind_group_layouts: &[Some(layout), Some(&params_layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend,
                        write_mask: writes,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("light glare composite registers"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(GLARE_UNIFORM_BYTES as u64),
                },
                count: None,
            }],
        });
        let glare_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("light glare composite registers"),
            size: GLARE_UNIFORM_BYTES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let glare_uniform_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("light glare composite registers"),
            layout: &uniform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: glare_uniform.as_entire_binding(),
            }],
        });
        let levels_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("light glare layers"),
            entries: &std::array::from_fn::<_, 6, _>(|binding| wgpu::BindGroupLayoutEntry {
                binding: binding as u32,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: if binding == 5 {
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)
                } else {
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    }
                },
                count: None,
            }),
        });
        let glare_levels_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("light glare layers"),
            layout: &levels_layout,
            entries: &std::array::from_fn::<_, 6, _>(|binding| wgpu::BindGroupEntry {
                binding: binding as u32,
                resource: if binding == 5 {
                    wgpu::BindingResource::Sampler(&sampler)
                } else {
                    wgpu::BindingResource::TextureView(&levels[binding].view)
                },
            }),
        });
        let glare_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("light glare composite and prepare"),
            source: wgpu::ShaderSource::Wgsl(
                crate::scene_feedback::sample_frequency_source(
                    include_str!("light_glare.wgsl"),
                    samples,
                )
                .into(),
            ),
        });
        let screen_pipeline = |entry: &str,
                               layouts: &[Option<&wgpu::BindGroupLayout>],
                               writes: wgpu::ColorWrites| {
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(entry),
                bind_group_layouts: layouts,
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &glare_shader,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &glare_shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask: writes,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let glare_composite = screen_pipeline(
            "composite",
            &[
                Some(frame_layout),
                Some(&uniform_layout),
                Some(&levels_layout),
            ],
            wgpu::ColorWrites::ALL,
        );
        let prepare = screen_pipeline("prepare", &[], wgpu::ColorWrites::ALPHA);
        let prepare_in_scene = prepare_in_scene(device, &glare_shader, samples);
        let alpha_fill = alpha_fill(device, &glare_shader, samples);
        // ALPHA48 into level 0 with FBMSK 0xFF000000: add RGB, keep alpha.
        let add_rgb = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        };
        // ALPHA48 onto the frame: add RGB; the GS writes As as the new alpha.
        let add_replace_alpha = wgpu::BlendState {
            color: add_rgb.color,
            alpha: wgpu::BlendComponent::REPLACE,
        };
        Self {
            frame: pipeline(
                &frame_shader,
                frame_layout,
                "frame_level",
                None,
                wgpu::ColorWrites::ALL,
                1,
            ),
            level: pipeline(
                &shader,
                &texture_layout,
                "level",
                None,
                wgpu::ColorWrites::ALL,
                1,
            ),
            accumulate: pipeline(
                &shader,
                &texture_layout,
                "accumulate",
                Some(add_rgb),
                wgpu::ColorWrites::COLOR,
                1,
            ),
            composite: pipeline(
                &shader,
                &texture_layout,
                "composite",
                Some(add_replace_alpha),
                wgpu::ColorWrites::ALL,
                samples,
            ),
            levels,
            accumulator,
            params,
            params_bind,
            glare_params,
            glare_params_bind,
            glare_uniform,
            glare_uniform_bind,
            glare_levels_bind,
            glare_composite,
            prepare,
            prepare_in_scene,
            alpha_fill,
            samples,
        }
    }

    /// The glare prepare pass: FRAME with FBMSK 0x00FFFFFF and RGBAQ 0 over the
    /// whole screen in 64-pixel strips, so later draws alone carry alpha.
    pub(crate) fn encode_prepare(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        resolve: Option<&wgpu::TextureView>,
        viewport: [u32; 4],
    ) {
        let [x, y, width, height] = viewport;
        if width == 0 || height == 0 {
            return;
        }
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("light glare prepare alpha clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
        pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, width, height);
        pass.set_pipeline(&self.prepare);
        pass.draw(0..3, 0..1);
    }

    /// A glare prepare and then, with nothing drawn between, a masked flare.
    /// Every level-0 texel then reads alpha 0 and is the black prefill, so
    /// the bright pass, levels and layers carry RGB 0 and alpha 128, and the
    /// composite adds nothing to the colour and writes its alpha byte As over
    /// the picture (or discards where As is 0, leaving the prepare's 0). This
    /// draws that result alone.
    pub(crate) fn encode_prepare_and_masked_flare(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        resolve: Option<&wgpu::TextureView>,
        viewport: [u32; 4],
        settings: FlareSettings,
    ) -> io::Result<()> {
        let [x, y, width, height] = viewport;
        if width == 0 || height == 0 {
            return Ok(());
        }
        let extent = target.texture().size();
        if !rect_inside(viewport, [extent.width, extent.height]) {
            return Err(io::Error::other(
                "the light flare viewport lies outside its target",
            ));
        }
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("light flare over a cleared alpha"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
        pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, width, height);
        pass.set_pipeline(&self.alpha_fill);
        pass.set_blend_constant(wgpu::Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: f64::from(settings.composite_alpha()) / 255.0,
        });
        pass.draw(0..3, 0..1);
        Ok(())
    }

    /// The glare prepare as the first draw of a scene pass, which has already
    /// set the picture's viewport and scissor.
    pub(crate) fn draw_prepare_in_scene(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.prepare_in_scene);
        pass.draw(0..3, 0..1);
    }

    /// The light glare: the same 256-to-16 chain without a bright pass or gain,
    /// then the layers lerped over the frame (ALPHA44). `frame` is one fresh
    /// destination snapshot; it is both the chain's source and the lerp's Cd.
    /// `canvas` is the picture's Fit to window canvas ([`level_grid`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_glare(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        resolve: Option<&wgpu::TextureView>,
        viewport: [u32; 4],
        settings: GlareSettings,
        canvas: CanvasExtent,
    ) -> io::Result<()> {
        let [x, y, width, height] = viewport;
        if width == 0 || height == 0 {
            return Ok(());
        }
        let grid = level_grid(canvas);
        let size = |level: usize| [grid[0] >> level, grid[1] >> level];
        let count = GLARE_LEVEL_COUNTS[settings.preset - 1];
        let mut stages = vec![Params {
            scale: [
                width as f32 / grid[0] as f32,
                height as f32 / grid[1] as f32,
            ],
            bias: [0.5, 0.5],
            origin: [x as f32, y as f32],
            limit: [(width - 1) as f32, (height - 1) as f32],
            modulate: 128.0,
            masked: u32::from(settings.masked),
            // White prefill when masked; FBA_1 0 when not.
            pad: if settings.masked { 1 } else { 2 },
            ..Default::default()
        }];
        for level in 1..count {
            let [columns, rows] = size(level - 1);
            stages.push(Params {
                scale: [2.0, 2.0],
                bias: [1.0, 1.0],
                limit: [columns as f32 - 1.0, rows as f32 - 1.0],
                modulate: 128.0,
                ..Default::default()
            });
        }
        let mut registers = vec![0u8; (PARAM_STRIDE * MAX_STAGES) as usize];
        for (index, stage) in stages.iter().enumerate() {
            let at = index * PARAM_STRIDE as usize;
            registers[at..at + 64].copy_from_slice(&stage.bytes());
        }
        queue.write_buffer(&self.glare_params, 0, &registers);
        queue.write_buffer(
            &self.glare_uniform,
            0,
            &glare_uniform(
                settings,
                [x as f32, y as f32],
                [width as f32, height as f32],
                grid,
            ),
        );
        for (stage, level) in (0..count).enumerate() {
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("light glare level"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.levels[level].view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if level == 0 {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            let [columns, rows] = size(level);
            pass.set_viewport(0.0, 0.0, columns as f32, rows as f32, 0.0, 1.0);
            pass.set_scissor_rect(0, 0, columns, rows);
            if level == 0 {
                pass.set_pipeline(&self.frame);
                pass.set_bind_group(0, frame, &[]);
            } else {
                pass.set_pipeline(&self.level);
                pass.set_bind_group(0, &self.levels[level - 1].source, &[]);
            }
            pass.set_bind_group(
                1,
                &self.glare_params_bind,
                &[(stage as u64 * PARAM_STRIDE) as u32],
            );
            pass.draw(0..3, 0..1);
        }
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("light glare composite (ALPHA44)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
        pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, width, height);
        pass.set_pipeline(&self.glare_composite);
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(1, &self.glare_uniform_bind, &[]);
        pass.set_bind_group(2, &self.glare_levels_bind, &[]);
        pass.draw(0..3, 0..1);
        Ok(())
    }

    pub(crate) fn samples(&self) -> u32 {
        self.samples
    }

    /// Draw the whole effect. `frame` binds the target's colour as it stands
    /// after the transparent list: level 0 reads it only inside `viewport`,
    /// before the composite writes the target, so it needs no snapshot.
    /// `viewport` is the game picture rectangle (the CDB W×H the packet
    /// derives everything from). `canvas` is the picture's Fit to window
    /// canvas ([`level_grid`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        resolve: Option<&wgpu::TextureView>,
        viewport: [u32; 4],
        settings: FlareSettings,
        canvas: CanvasExtent,
    ) -> io::Result<()> {
        let [x, y, width, height] = viewport;
        if width == 0 || height == 0 {
            return Ok(());
        }
        let extent = target.texture().size();
        if !rect_inside(viewport, [extent.width, extent.height]) {
            return Err(io::Error::other(
                "the light flare viewport lies outside its target",
            ));
        }
        let grid = level_grid(canvas);
        let size = |level: usize| [grid[0] >> level, grid[1] >> level];
        if settings.composite_alpha() == 0 {
            if !settings.masked {
                self.encode_prepare(encoder, target, resolve, viewport);
            } else if resolve.is_some() {
                // All fragments discard. An earlier writer may still need this resolve.
                let _resolve = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("resolve before masked flare"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        resolve_target: resolve,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
            }
            return Ok(());
        }
        let mut weights = settings.layer_weights();
        weights.retain(|&(_, weight)| weight != 0);
        let count = weights
            .iter()
            .map(|&(level, _)| level + 1)
            .max()
            .unwrap_or(1);
        let gain = settings.chain_gain() as f32;
        let masked = u32::from(settings.masked);
        let mut stages = Vec::new();
        // Level 0 from the frame: UV (0.5,0.5)..(W+0.5,H+0.5) in console
        // pixels over 256², each console pixel read at its centre.
        stages.push(Params {
            scale: [
                width as f32 / grid[0] as f32,
                height as f32 / grid[1] as f32,
            ],
            bias: [0.5, 0.5],
            origin: [x as f32, y as f32],
            limit: [(width - 1) as f32, (height - 1) as f32],
            modulate: 128.0,
            masked,
            pad: BRIGHT_THRESHOLD,
            threshold: settings.threshold(),
            ..Default::default()
        });
        // Levels 1.. from the thresholded level 0, then each previous one:
        // UV (1,1)..(prev+1,prev+1), gain k.
        for level in 1..count {
            let [columns, rows] = size(level - 1);
            stages.push(Params {
                scale: [2.0, 2.0],
                bias: [1.0, 1.0],
                limit: [columns as f32 - 1.0, rows as f32 - 1.0],
                modulate: gain,
                ..Default::default()
            });
        }
        // The chosen layers, each stretched over 256² with UV 0..size.
        for &(level, weight) in &weights {
            let [columns, rows] = size(level).map(|texels| texels as f32);
            stages.push(Params {
                scale: [columns / grid[0] as f32, rows / grid[1] as f32],
                limit: [columns - 1.0, rows - 1.0],
                modulate: weight as f32,
                ..Default::default()
            });
        }
        // Level 0 stretched over the picture with UV 0..256. The GS evaluates
        // UV at a console pixel's integer coordinate, half a console pixel
        // before the picture pixel's centre.
        let scale = [
            grid[0] as f32 / width as f32,
            grid[1] as f32 / height as f32,
        ];
        stages.push(Params {
            scale,
            bias: [0, 1].map(|axis| 0.5 * scale[axis] - 0.5 / NATIVE_PER_TEXEL[axis]),
            origin: [x as f32, y as f32],
            limit: [grid[0] as f32 - 1.0, grid[1] as f32 - 1.0],
            alpha: settings.composite_alpha() as f32,
            masked,
            ..Default::default()
        });
        if stages.len() as u64 > MAX_STAGES {
            return Err(io::Error::other(
                "light flare stage count exceeds its register buffer",
            ));
        }
        let mut registers = vec![0u8; (PARAM_STRIDE * MAX_STAGES) as usize];
        for (index, stage) in stages.iter().enumerate() {
            let at = index * PARAM_STRIDE as usize;
            registers[at..at + 64].copy_from_slice(&stage.bytes());
        }
        queue.write_buffer(&self.params, 0, &registers);
        let offset = |stage: usize| (stage as u64 * PARAM_STRIDE) as u32;

        let mut stage = 0;
        let draw = |pass: &mut TimedPass<'_>,
                    pipeline: &wgpu::RenderPipeline,
                    source: &wgpu::BindGroup,
                    stage: usize| {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, source, &[]);
            pass.set_bind_group(1, &self.params_bind, &[offset(stage)]);
            pass.draw(0..3, 0..1);
        };
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        // Threshold the integer result directly, before writing the first level.
        draw(
            &mut level_pass(encoder, &self.accumulator.view, grid, clear),
            &self.frame,
            frame,
            stage,
        );
        stage += 1;
        for level in 1..count {
            let source = if level == 1 {
                &self.accumulator.source
            } else {
                &self.levels[level - 1].source
            };
            draw(
                &mut level_pass(
                    encoder,
                    &self.levels[level].view,
                    size(level),
                    wgpu::LoadOp::Load,
                ),
                &self.level,
                source,
                stage,
            );
            stage += 1;
        }
        // The layers add onto the bright pass in table order, in one pass.
        let mut layers = level_pass(encoder, &self.accumulator.view, grid, wgpu::LoadOp::Load);
        for &(level, _) in &weights {
            draw(
                &mut layers,
                &self.accumulate,
                &self.levels[level].source,
                stage,
            );
            stage += 1;
        }
        drop(layers);
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("light flare composite (ALPHA48)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
        pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, width, height);
        pass.set_pipeline(&self.composite);
        pass.set_bind_group(0, &self.accumulator.source, &[]);
        pass.set_bind_group(1, &self.params_bind, &[offset(stage)]);
        pass.draw(0..3, 0..1);
        Ok(())
    }
}

/// The glare prepare for a scene pass: the same alpha clear, with the scene's
/// depth attachment, whose depth and stencil it neither tests nor writes.
fn prepare_in_scene(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    samples: u32,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("prepare in scene"),
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("prepare in scene"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("prepare"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALPHA,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: crate::scene_pass::DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

/// Alpha only, set to the pass's blend-constant alpha; colour kept.
fn alpha_fill(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    samples: u32,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("alpha fill"),
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    let constant = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Constant,
        dst_factor: wgpu::BlendFactor::Zero,
        operation: wgpu::BlendOperation::Add,
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("alpha fill"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("alpha_fill"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: Some(wgpu::BlendState {
                    color: constant,
                    alpha: constant,
                }),
                write_mask: wgpu::ColorWrites::ALPHA,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

/// A pass drawing only the `texels` corner of a level target, the part this
/// frame's grid uses.
fn level_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    texels: [u32; 2],
    load: wgpu::LoadOp<wgpu::Color>,
) -> TimedPass<'e> {
    let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("light flare level"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        ..Default::default()
    });
    let [columns, rows] = texels;
    pass.set_viewport(0.0, 0.0, columns as f32, rows as f32, 0.0, 1.0);
    pass.set_scissor_rect(0, 0, columns, rows);
    pass
}

/// Whether `[x, y, width, height]` lies within a `size` target.
fn rect_inside([x, y, width, height]: [u32; 4], size: [u32; 2]) -> bool {
    x.checked_add(width).is_some_and(|end| end <= size[0])
        && y.checked_add(height).is_some_and(|end| end <= size[1])
}

/// `light_glare.wgsl` `GlareParams`: origin, size, colour, five layers
/// (index, alpha, and the level's width and height in this frame's `grid`),
/// count, masked.
fn glare_uniform(
    settings: GlareSettings,
    origin: [f32; 2],
    size: [f32; 2],
    grid: [u32; 2],
) -> Vec<u8> {
    let mut words = vec![0u32; GLARE_UNIFORM_BYTES / 4];
    words[0] = origin[0].to_bits();
    words[1] = origin[1].to_bits();
    words[2] = size[0].to_bits();
    words[3] = size[1].to_bits();
    let [r, g, b, _] = settings.colour.to_le_bytes();
    for (lane, byte) in [r, g, b].into_iter().enumerate() {
        words[4 + lane] = f32::from(byte).to_bits();
    }
    let layers = settings.layer_alphas();
    for (index, &(level, alpha)) in layers.iter().enumerate() {
        let at = 8 + index * 4;
        words[at] = (level as f32).to_bits();
        words[at + 1] = (alpha as f32).to_bits();
        words[at + 2] = ((grid[0] >> level) as f32).to_bits();
        words[at + 3] = ((grid[1] >> level) as f32).to_bits();
    }
    words[28] = layers.len() as u32;
    words[29] = u32::from(settings.masked);
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_240_flare_registers_follow_the_captured_packet() {
        // Captured values: strength 0.3, threshold 0x8C8C8C, N 4.
        let state = LightState {
            strength_a0: 0.3f32.to_bits(),
            falloff_a4: 0,
            colour_a8: 0x008c_8c8c,
            bytes_ac_af: [4, 0, 0, 1],
        };
        let flare = FlareSettings::from_state(state).unwrap_or_else(|| unreachable!());
        assert_eq!(flare.chain_gain(), 0x80, "max 0x8C < 200 keeps k = 0x80");
        assert_eq!(flare.composite_alpha(), 38);
        assert_eq!(flare.threshold(), [140.0, 140.0, 140.0, 128.0]);
        // N 4: layers 1..4, each trunc(128/5) with falloff 0.
        assert_eq!(
            flare.layer_weights(),
            vec![(1, 25), (2, 25), (3, 25), (4, 25)]
        );
        let bright = FlareSettings::from_state(LightState {
            colour_a8: 0x00f0_f0ff,
            ..state
        })
        .unwrap_or_else(|| unreachable!());
        assert_eq!(bright.chain_gain(), 0x80 + 18, "(255 - 200) / 3");
        let biased = FlareSettings::from_state(LightState {
            falloff_a4: 1.0f32.to_bits(),
            bytes_ac_af: [2, 0, 0, 1],
            ..state
        })
        .unwrap_or_else(|| unreachable!());
        assert_eq!(biased.layer_weights(), vec![(2, 42), (3, 85)]);
        // A clear enable byte or N outside 1..4 draws nothing.
        assert!(
            FlareSettings::from_state(LightState {
                bytes_ac_af: [4, 0, 0, 0],
                ..state
            })
            .is_none()
        );
        assert!(
            FlareSettings::from_state(LightState {
                bytes_ac_af: [0, 0, 0, 1],
                ..state
            })
            .is_none()
        );
        // Glare constructor defaults (strength 0.5, falloff 0, N 3): c = 1/6, three
        // w/(1-w) steps give 1/3, then each layer scales by 5/6.
        let glare = GlareSettings::from_state(LightState {
            strength_a0: 0.5f32.to_bits(),
            falloff_a4: 0,
            colour_a8: 0x8080_8080,
            bytes_ac_af: [3, 0, 0, 1],
        })
        .unwrap_or_else(|| unreachable!());
        assert_eq!(glare.layer_alphas(), vec![(1, 42), (2, 35), (3, 29)]);
        let uniform = glare_uniform(glare, [0.0, 0.0], [640.0, 448.0], [256, 256]);
        assert_eq!(uniform.len(), GLARE_UNIFORM_BYTES);
        assert_eq!(uniform[112], 3, "layer count");
        // Fit to window: 256 texels per composed span, in 16-texel blocks.
        assert_eq!(level_grid(CanvasExtent::NONE), [256, 256]);
        assert_eq!(
            level_grid(CanvasExtent {
                x: 4.0 / 3.0,
                y: 1.0
            }),
            [336, 256]
        );
        assert_eq!(
            level_grid(CanvasExtent { x: 1.0, y: 2.0 }),
            [256, level_room()]
        );
    }

    /// A masked flare straight after the prepare leaves the same picture as
    /// the one alpha fill that stands for the pair, inside and outside the
    /// viewport, at 4 samples and at 1, for a composite alpha of 38 and of 0.
    #[test]
    fn a_masked_flare_after_the_prepare_is_its_alpha_fill() -> Result<(), Box<dyn std::error::Error>>
    {
        let adapter =
            pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let (width, height) = (64u32, 48u32);
        let viewport = [8, 4, 40, 32];
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let picture: Vec<u8> = (0..width * height * 4)
            .map(|index| (index.wrapping_mul(37) ^ (index >> 3)) as u8)
            .collect();
        for samples in [4, 1] {
            let layout = crate::scene_feedback::layout(&device, samples);
            let pass = LightFlarePass::new(&device, &layout, samples);
            for strength in [0.3f32, 0.0] {
                let settings = FlareSettings::from_state(LightState {
                    strength_a0: strength.to_bits(),
                    falloff_a4: 0,
                    colour_a8: 0x0010_2030,
                    bytes_ac_af: [4, 0, 1, 1],
                })
                .unwrap_or_else(|| unreachable!());
                assert!(settings.masked());
                let mut results = Vec::new();
                for fused in [false, true] {
                    let texture = |samples, usage| {
                        device.create_texture(&wgpu::TextureDescriptor {
                            label: None,
                            size,
                            mip_level_count: 1,
                            sample_count: samples,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            usage,
                            view_formats: &[],
                        })
                    };
                    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_SRC
                        | wgpu::TextureUsages::COPY_DST;
                    let target = texture(samples, usage);
                    let resolved = (samples > 1).then(|| texture(1, usage));
                    let target_view = target.create_view(&Default::default());
                    let resolved_view = resolved
                        .as_ref()
                        .map(|texture| texture.create_view(&Default::default()));
                    let mut encoder = device.create_command_encoder(&Default::default());
                    if samples > 1 {
                        // A multisampled picture: a clear, then the alpha
                        // varied by a half-covering prepare.
                        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: None,
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &target_view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color {
                                        r: 0.4,
                                        g: 0.6,
                                        b: 0.8,
                                        a: 0.5,
                                    }),
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            ..Default::default()
                        }));
                        pass.encode_prepare(&mut encoder, &target_view, None, [0, 0, 20, 48]);
                    } else {
                        queue.write_texture(
                            target.as_image_copy(),
                            &picture,
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(width * 4),
                                rows_per_image: None,
                            },
                            size,
                        );
                    }
                    if fused {
                        pass.encode_prepare_and_masked_flare(
                            &mut encoder,
                            &target_view,
                            resolved_view.as_ref(),
                            viewport,
                            settings,
                        )?;
                    } else {
                        let frame = device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: None,
                            layout: &layout,
                            entries: &[wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&target_view),
                            }],
                        });
                        pass.encode_prepare(
                            &mut encoder,
                            &target_view,
                            resolved_view.as_ref(),
                            viewport,
                        );
                        pass.encode(
                            &queue,
                            &mut encoder,
                            &frame,
                            &target_view,
                            resolved_view.as_ref(),
                            viewport,
                            settings,
                            CanvasExtent::NONE,
                        )?;
                    }
                    let readback = device.create_buffer(&wgpu::BufferDescriptor {
                        label: None,
                        size: u64::from(width * 4 * height),
                        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                        mapped_at_creation: false,
                    });
                    encoder.copy_texture_to_buffer(
                        resolved.as_ref().unwrap_or(&target).as_image_copy(),
                        wgpu::TexelCopyBufferInfo {
                            buffer: &readback,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(width * 4),
                                rows_per_image: None,
                            },
                        },
                        size,
                    );
                    queue.submit([encoder.finish()]);
                    let (tx, rx) = std::sync::mpsc::channel();
                    readback
                        .slice(..)
                        .map_async(wgpu::MapMode::Read, move |value| {
                            let _ = tx.send(value);
                        });
                    device.poll(wgpu::PollType::wait_indefinitely())?;
                    rx.recv()??;
                    results.push(readback.slice(..).get_mapped_range()?.to_vec());
                }
                let alpha = settings.composite_alpha() as u8;
                assert_eq!(results[0], results[1], "{samples}x, alpha {alpha}");
                // The viewport took the composite alpha; nothing else moved.
                let pixel = |x: u32, y: u32| {
                    let at = ((y * width + x) * 4) as usize;
                    results[1][at..at + 4].to_vec()
                };
                assert_eq!(pixel(10, 6)[3], alpha, "{samples}x");
                if samples == 1 {
                    let at = ((6 * width + 10) * 4) as usize;
                    assert_eq!(pixel(10, 6)[..3], picture[at..at + 3]);
                    assert_eq!(pixel(2, 2), picture[(2 * width + 2) as usize * 4..][..4]);
                }
            }
        }
        Ok(())
    }

    /// The flare reads its frame only inside a viewport within the target.
    #[test]
    fn the_flare_frame_must_lie_inside_the_target() {
        assert!(rect_inside([160, 0, 1600, 1080], [1920, 1080]));
        assert!(rect_inside([0, 0, 1920, 1080], [1920, 1080]));
        assert!(!rect_inside([320, 0, 1601, 1080], [1920, 1080]));
        assert!(!rect_inside([0, 1, 1920, 1080], [1920, 1080]));
        assert!(!rect_inside([u32::MAX, 0, 1, 1], [1920, 1080]));
    }

    /// ALPHA 0x42 is ((0 - Cs) * As >> 7) + Cd with an arithmetic shift, so
    /// the bright pass takes off ceil(threshold * As / 128): 3 * 0x81 / 128
    /// removes 4, and 100 becomes 96, doubled 192.
    #[test]
    fn the_bright_pass_subtracts_the_rounded_up_threshold() -> Result<(), Box<dyn std::error::Error>>
    {
        let adapter =
            pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let pass = LightFlarePass::new(&device, &crate::scene_feedback::layout(&device, 1), 1);
        let size = wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        };
        let texture = |usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage,
                view_formats: &[],
            })
        };
        let source = texture(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        let target =
            texture(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
        queue.write_texture(
            source.as_image_copy(),
            &[100, 100, 100, 0x80],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: None,
            },
            size,
        );
        let source_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pass.frame.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(
                    &source.create_view(&Default::default()),
                ),
            }],
        });
        let params = Params {
            scale: [1.0; 2],
            bias: [0.0; 2],
            origin: [0.0; 2],
            limit: [0.0; 2],
            modulate: 128.0,
            alpha: 128.0,
            masked: 0,
            pad: BRIGHT_THRESHOLD,
            threshold: FlareSettings::from_state(LightState {
                strength_a0: 0.3f32.to_bits(),
                falloff_a4: 0,
                colour_a8: 0x0103_0303,
                bytes_ac_af: [4, 0, 0, 1],
            })
            .unwrap_or_else(|| unreachable!())
            .threshold(),
        };
        assert_eq!(params.threshold, [3.0, 3.0, 3.0, 129.0]);
        queue.write_buffer(&pass.params, 0, &params.bytes());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let view = target.create_view(&Default::default());
            let mut render = level_pass(
                &mut encoder,
                &view,
                [1, 1],
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
            render.set_pipeline(&pass.frame);
            render.set_bind_group(0, &source_bind, &[]);
            render.set_bind_group(1, &pass.params_bind, &[0]);
            render.draw(0..3, 0..1);
        }
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: None,
                },
            },
            size,
        );
        queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |value| {
                let _ = tx.send(value);
            });
        device.poll(wgpu::PollType::wait_indefinitely())?;
        rx.recv()??;
        let bytes = readback.slice(..).get_mapped_range()?;
        assert_eq!(&bytes[..4], &[192, 192, 192, 128]);
        Ok(())
    }
}
