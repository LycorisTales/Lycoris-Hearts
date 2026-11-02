use egui_wgpu::wgpu;
use wgpu::util::DeviceExt;

/// The shared shadow-counter WGSL prelude.
pub const SHADOW_COUNTER_WGSL: &str = include_str!("shadow_counter.wgsl");

/// `prime_stencil` reading its sample of the attachment (`shadow_fetch`).
pub const PRIME_FETCH_ENTRY: &str = "prime_fetch";
/// `shadow_colour` reading its sample of the attachment (`shadow_fetch`).
pub const COLOUR_FETCH_ENTRY: &str = "colour_fetch";

pub struct ShadowResolve {
    layout: wgpu::BindGroupLayout,
    copy: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    prime: wgpu::RenderPipeline,
    counter_alpha: wgpu::RenderPipeline,
    clear_alpha: wgpu::RenderPipeline,
    samples: u32,
    /// The WGSL module, whose vertex and stencil-only stages the single-pass
    /// pipelines share.
    shader: wgpu::ShaderModule,
    /// Every batch of a scene in one pass, reading colour through framebuffer
    /// fetch, when this device qualified it (`shadow_fetch`).
    fetch: Option<Fetch>,
}

/// The single-pass pipelines. None binds a colour texture, since the colour
/// they read is the pass's own attachment.
struct Fetch {
    layout: wgpu::BindGroupLayout,
    prime: wgpu::RenderPipeline,
    counter_alpha: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    fill: wgpu::RenderPipeline,
}

/// The passthrough modules for [`PRIME_FETCH_ENTRY`] and
/// [`COLOUR_FETCH_ENTRY`].
#[derive(Clone)]
pub struct FetchModules {
    pub prime: wgpu::ShaderModule,
    pub colour: wgpu::ShaderModule,
}

/// Where a batch's prime and resolve read the colour the previous batch left.
#[derive(Clone, Copy)]
pub enum Source<'a> {
    /// The other ping-pong slot, as a texture ([`ShadowResolve::bind_fba`]).
    Texture(&'a wgpu::BindGroup),
    /// The pass's own attachment ([`ShadowResolve::bind_fetched`]).
    Fetched(&'a wgpu::BindGroup),
}

/// Stencil Always, keep, writing nothing.
fn always_state() -> wgpu::DepthStencilState {
    let mut always = crate::shadow_stencil::resolve_state();
    always.stencil.front.compare = wgpu::CompareFunction::Always;
    always.stencil.back.compare = wgpu::CompareFunction::Always;
    always
}

/// The publish: one nibble's reference, bit 4 included.
fn matched_state() -> wgpu::DepthStencilState {
    let mut matched = always_state();
    matched.stencil.front.compare = wgpu::CompareFunction::Equal;
    matched.stencil.back.compare = wgpu::CompareFunction::Equal;
    matched.stencil.read_mask = 31;
    matched
}

/// Replace the stencil's low five bits with the reference.
fn prime_state() -> wgpu::DepthStencilState {
    let mut always = always_state();
    always.stencil.front.pass_op = wgpu::StencilOperation::Replace;
    always.stencil.back.pass_op = wgpu::StencilOperation::Replace;
    always.stencil.write_mask = 31;
    always
}

/// Replace the whole stencil byte with the reference, as a clear writes it.
fn fill_state() -> wgpu::DepthStencilState {
    let mut fill = prime_state();
    fill.stencil.write_mask = 0xFF;
    fill
}

impl ShadowResolve {
    /// The sample count every pipeline here declares. Callers pass the sample
    /// count of the colour targets they will bind; a mismatch is a wgpu
    /// validation failure rather than something silently reduced.
    pub fn new(device: &wgpu::Device, samples: u32) -> Self {
        let multisampled = samples > 1;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow colour input"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(16),
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow colour"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow colour"),
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "{}\n{}",
                    SHADOW_COUNTER_WGSL,
                    sample_frequency_source(include_str!("shadow_resolve.wgsl"), samples)
                )
                .into(),
            ),
        });
        let pipeline = |entry, depth_stencil, prime, write_mask| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(if prime { "prime_vertex" } else { "fullscreen" }),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: Some(depth_stencil),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let always = always_state();
        let copy = pipeline("copy_colour", always.clone(), false, wgpu::ColorWrites::ALL);
        let clear_alpha = {
            let empty_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("native stencil clear"),
                bind_group_layouts: &[],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("native stencil clear alpha128"),
                layout: Some(&empty_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("clear_alpha128"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALPHA,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: Some(always.clone()),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let counter_alpha = pipeline(
            "counter_alpha",
            matched_state(),
            true,
            wgpu::ColorWrites::ALPHA,
        );
        let prime = pipeline(
            "prime_stencil",
            prime_state(),
            true,
            wgpu::ColorWrites::empty(),
        );
        let resolve = pipeline(
            "shadow_colour",
            crate::shadow_stencil::resolve_state(),
            false,
            wgpu::ColorWrites::ALL,
        );
        Self {
            layout,
            copy,
            resolve,
            prime,
            counter_alpha,
            clear_alpha,
            samples,
            shader,
            fetch: None,
        }
    }

    /// These pipelines, plus the single-pass ones whose prime and resolve
    /// read colour through framebuffer fetch from `modules` (`shadow_fetch`).
    #[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
    pub(crate) fn with_fetch(mut self, device: &wgpu::Device, modules: &FetchModules) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fetched shadow colour parameters"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(16),
                },
                count: None,
            }],
        });
        let parameters = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fetched shadow colour"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let empty = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow stencil fill"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let pipeline = |label,
                        layout: &wgpu::PipelineLayout,
                        vertex,
                        (module, entry): (&wgpu::ShaderModule, &str),
                        depth_stencil,
                        write_mask| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: Some(depth_stencil),
                multisample: wgpu::MultisampleState {
                    count: self.samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let fetch = Fetch {
            prime: pipeline(
                "fetched prime_stencil",
                &parameters,
                "prime_vertex",
                (&modules.prime, PRIME_FETCH_ENTRY),
                prime_state(),
                wgpu::ColorWrites::empty(),
            ),
            counter_alpha: pipeline(
                "fetched counter_alpha",
                &parameters,
                "prime_vertex",
                (&self.shader, "counter_alpha"),
                matched_state(),
                wgpu::ColorWrites::ALPHA,
            ),
            resolve: pipeline(
                "fetched shadow_colour",
                &parameters,
                "fullscreen",
                (&modules.colour, COLOUR_FETCH_ENTRY),
                crate::shadow_stencil::resolve_state(),
                wgpu::ColorWrites::ALL,
            ),
            fill: pipeline(
                "shadow stencil fill",
                &empty,
                "fullscreen",
                (&self.shader, "fill_stencil"),
                fill_state(),
                wgpu::ColorWrites::empty(),
            ),
            layout,
        };
        self.fetch = Some(fetch);
        self
    }

    /// Whether [`Self::with_fetch`] gave this pass its single-pass pipelines.
    #[must_use]
    pub fn fetches(&self) -> bool {
        self.fetch.is_some()
    }

    /// Sample count this pass's pipelines and bind-group layout were built for.
    #[must_use]
    pub fn samples(&self) -> u32 {
        self.samples
    }

    /// An immutable binding per submission avoids later queue writes changing
    /// the colour of earlier draws recorded in the same command buffer.
    pub fn bind(
        &self,
        device: &wgpu::Device,
        destination: &wgpu::TextureView,
        rgb: [u8; 3],
        alpha: u8,
    ) -> std::io::Result<wgpu::BindGroup> {
        self.bind_fba(device, destination, rgb, alpha, false)
    }

    pub fn bind_fba(
        &self,
        device: &wgpu::Device,
        destination: &wgpu::TextureView,
        rgb: [u8; 3],
        alpha: u8,
        framebuffer_alpha_msb: bool,
    ) -> std::io::Result<wgpu::BindGroup> {
        let uniform = parameters(device, rgb, alpha, framebuffer_alpha_msb)?;
        Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow colour submission"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(destination),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: uniform.as_entire_binding(),
                },
            ],
        }))
    }

    pub fn copy(&self, pass: &mut wgpu::RenderPass<'_>, binding: &wgpu::BindGroup) {
        pass.set_pipeline(&self.copy);
        pass.set_bind_group(0, binding, &[]);
        pass.draw(0..3, 0..1);
    }

    /// A batch's parameters for the single-pass pipelines, which bind no
    /// colour texture. Only a pass [`Self::with_fetch`] built has them.
    pub fn bind_fetched(
        &self,
        device: &wgpu::Device,
        rgb: [u8; 3],
        alpha: u8,
        framebuffer_alpha_msb: bool,
    ) -> std::io::Result<wgpu::BindGroup> {
        let fetch = self
            .fetch
            .as_ref()
            .ok_or_else(|| std::io::Error::other("this shadow pass has no fetched pipelines"))?;
        let uniform = parameters(device, rgb, alpha, framebuffer_alpha_msb)?;
        Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fetched shadow colour submission"),
            layout: &fetch.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 1,
                resource: uniform.as_entire_binding(),
            }],
        }))
    }

    /// The pipeline `source` reads through, and its binding. A fetched source
    /// is only ever bound by a pass that has the fetched pipelines.
    fn select<'a>(
        &'a self,
        source: Source<'a>,
        texture: &'a wgpu::RenderPipeline,
        fetched: impl FnOnce(&'a Fetch) -> &'a wgpu::RenderPipeline,
    ) -> Option<(&'a wgpu::RenderPipeline, &'a wgpu::BindGroup)> {
        match source {
            Source::Texture(binding) => Some((texture, binding)),
            Source::Fetched(binding) => self.fetch.as_ref().map(|fetch| (fetched(fetch), binding)),
        }
    }

    pub fn prime(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        binding: &wgpu::BindGroup,
        setup: lycoris_assets::shadow::CounterSetup,
    ) {
        self.prime_from(pass, Source::Texture(binding), setup);
    }

    pub fn prime_from(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        source: Source<'_>,
        setup: lycoris_assets::shadow::CounterSetup,
    ) {
        let Some((pipeline, binding)) = self.select(source, &self.prime, |fetch| &fetch.prime)
        else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, binding, &[]);
        let flags =
            u32::from(setup.destination_alpha_test) * 512 + u32::from(setup.prime_seven) * 1024;
        for value in 0..32 {
            pass.set_stencil_reference(value);
            pass.draw(0..3, (flags + value)..(flags + value + 1));
        }
    }

    /// MakeTag22DA58 masks RGB in the current FRAME. Counter triangles update
    /// that framebuffer's alpha, which later native draws and CPP consume.
    pub fn publish_counter_alpha(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        binding: &wgpu::BindGroup,
    ) {
        self.publish_counter_alpha_where(pass, binding, |_| true);
    }

    /// [`Self::publish_counter_alpha`]'s draws for the nibbles `wanted` keeps.
    /// A sample matches at most one nibble's reference, so the sixteen draws
    /// can be split between scissors without changing a byte.
    pub fn publish_counter_alpha_where(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        binding: &wgpu::BindGroup,
        wanted: impl Fn(u32) -> bool,
    ) {
        self.publish_counter_alpha_from(pass, Source::Texture(binding), wanted);
    }

    pub fn publish_counter_alpha_from(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        source: Source<'_>,
        wanted: impl Fn(u32) -> bool,
    ) {
        let Some((pipeline, binding)) =
            self.select(source, &self.counter_alpha, |fetch| &fetch.counter_alpha)
        else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, binding, &[]);
        for nibble in (0..16).filter(|&nibble| wanted(nibble)) {
            pass.set_stencil_reference(16 | nibble);
            pass.draw(0..3, nibble..nibble + 1);
        }
    }

    /// CStencilClearObject313478..570 writes raw alpha128 with RGB masked.
    /// Its manager position is after the shadows and before actor geometry.
    pub fn clear_alpha128(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.clear_alpha);
        pass.draw(0..3, 0..1);
    }

    pub fn resolve(&self, pass: &mut wgpu::RenderPass<'_>, binding: &wgpu::BindGroup) {
        self.resolve_from(pass, Source::Texture(binding));
    }

    pub fn resolve_from(&self, pass: &mut wgpu::RenderPass<'_>, source: Source<'_>) {
        let Some((pipeline, binding)) = self.select(source, &self.resolve, |fetch| &fetch.resolve)
        else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, binding, &[]);
        pass.set_stencil_reference(8);
        pass.draw(0..3, 0..1);
    }

    /// Write `value` as the whole stencil byte under the current scissor, as
    /// a batch's stencil clear does (single pass only).
    pub fn fill_stencil(&self, pass: &mut wgpu::RenderPass<'_>, value: u32) {
        let Some(fetch) = &self.fetch else {
            return;
        };
        pass.set_pipeline(&fetch.fill);
        pass.set_stencil_reference(value);
        pass.draw(0..3, 0..1);
    }
}

/// A batch's immutable shadow colour, alpha and FBA bit, as the resolve reads
/// them.
fn parameters(
    device: &wgpu::Device,
    rgb: [u8; 3],
    alpha: u8,
    framebuffer_alpha_msb: bool,
) -> std::io::Result<wgpu::Buffer> {
    lycoris_assets::shadow::resolve_rgb(rgb, [0; 3], alpha)?;
    let bytes: Vec<u8> = rgb
        .into_iter()
        .map(u32::from)
        .chain([u32::from(alpha) | (u32::from(framebuffer_alpha_msb) << 8)])
        .flat_map(u32::to_le_bytes)
        .collect();
    Ok(
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("shadow colour parameters"),
            contents: &bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        }),
    )
}

/// The low stencil nibble [`ShadowResolve::prime`] would write everywhere, when
/// that setup's priming does not read the destination alpha at all.
///
/// `LYCORIS_SHADOW_PRIME = draw` is frozen (`render-evidence-decisions.md` §3)
/// because *engine priming derives the initial nibble from destination alpha*,
/// and `shadows.md` records that a blanket clear to seven would lose that. This
/// is not a blanket clear: it asks `CounterSetup::prime` itself, over **all 256
/// input alphas**, whether this particular setup can produce more than one
/// nibble. A setup that can gets the sixteen draws, unchanged. The scene pass's
/// own setup — no destination alpha test, prime seven — cannot: `prime` assigns
/// `0x70` on every input, so the sixteen fullscreen draws write the constant 7
/// that a stencil clear writes for nothing. The clear is derived from the
/// reference, never asserted beside it.
#[must_use]
pub fn constant_prime(setup: lycoris_assets::shadow::CounterSetup) -> Option<u32> {
    // There are exactly four boolean setups. Keep the exhaustive proof, but
    // perform it once instead of rescanning 256 alphas per shadow batch.
    static PRIMES: std::sync::OnceLock<[Option<u32>; 4]> = std::sync::OnceLock::new();
    let primes = PRIMES.get_or_init(|| {
        std::array::from_fn(|index| {
            let setup = lycoris_assets::shadow::CounterSetup {
                destination_alpha_test: index & 1 != 0,
                prime_seven: index & 2 != 0,
            };
            let first = setup.prime(0) >> 4;
            (1..=u8::MAX)
                .all(|alpha| setup.prime(alpha) >> 4 == first)
                .then_some(u32::from(first))
        })
    });
    primes[usize::from(setup.destination_alpha_test) | (usize::from(setup.prime_seven) << 1)]
}

/// The stencil value [`ShadowResolve::prime`] leaves on a sample whose alpha
/// is `alpha`: the primed counter nibble, and bit 4 when the prime wrote the
/// alpha (`prime_stencil` in `shadow_resolve.wgsl`).
#[must_use]
pub fn primed_stencil(setup: lycoris_assets::shadow::CounterSetup, alpha: u8) -> u32 {
    let date = setup.destination_alpha_test;
    let seven = setup.prime_seven;
    let written = (date && alpha & 0x80 == 0) || (seven && (!date || alpha & 0x80 != 0));
    u32::from(setup.prime(alpha) >> 4) | if written { 16 } else { 0 }
}

/// Bind the three sample-count tokens `shadow_resolve.wgsl` leaves open.
///
/// At more than one sample the substitution reproduces the multisampled source
/// character for character, so the 4x pipelines compile exactly the shader they
/// did before this became a parameter.
#[must_use]
pub fn sample_frequency_source(source: &str, samples: u32) -> String {
    let (texture, parameter, index) = if samples > 1 {
        (
            "texture_multisampled_2d<f32>",
            ", @builtin(sample_index) sample: u32",
            "i32(sample)",
        )
    } else {
        ("texture_2d<f32>", "", "0")
    };
    source
        .replace("SHADOW_DESTINATION_TEXTURE", texture)
        .replace("SHADOW_SAMPLE_PARAM", parameter)
        .replace("SHADOW_SAMPLE_INDEX", index)
}

#[cfg(test)]
#[path = "../tests/unit/shadow_resolve/tests.rs"]
mod tests;
