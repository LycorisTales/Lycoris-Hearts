use egui_wgpu::wgpu;
use wgpu::util::DeviceExt;

/// The shared shadow-counter WGSL prelude.
pub const SHADOW_COUNTER_WGSL: &str = include_str!("shadow_counter.wgsl");

pub struct ShadowResolve {
    layout: wgpu::BindGroupLayout,
    copy: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    prime: wgpu::RenderPipeline,
    counter_alpha: wgpu::RenderPipeline,
    clear_alpha: wgpu::RenderPipeline,
    samples: u32,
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
        let mut always = crate::shadow_stencil::resolve_state();
        always.stencil.front.compare = wgpu::CompareFunction::Always;
        always.stencil.back.compare = wgpu::CompareFunction::Always;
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
        let mut matched = always.clone();
        matched.stencil.front.compare = wgpu::CompareFunction::Equal;
        matched.stencil.back.compare = wgpu::CompareFunction::Equal;
        matched.stencil.read_mask = 31;
        let counter_alpha = pipeline("counter_alpha", matched, true, wgpu::ColorWrites::ALPHA);
        always.stencil.front.pass_op = wgpu::StencilOperation::Replace;
        always.stencil.back.pass_op = wgpu::StencilOperation::Replace;
        always.stencil.write_mask = 31;
        let prime = pipeline("prime_stencil", always, true, wgpu::ColorWrites::empty());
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
        }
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
        lycoris_assets::shadow::resolve_rgb(rgb, [0; 3], alpha)?;
        let bytes: Vec<u8> = rgb
            .into_iter()
            .map(u32::from)
            .chain([u32::from(alpha) | (u32::from(framebuffer_alpha_msb) << 8)])
            .flat_map(u32::to_le_bytes)
            .collect();
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("shadow colour parameters"),
            contents: &bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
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

    pub fn prime(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        binding: &wgpu::BindGroup,
        setup: lycoris_assets::shadow::CounterSetup,
    ) {
        pass.set_pipeline(&self.prime);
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
        pass.set_pipeline(&self.counter_alpha);
        pass.set_bind_group(0, binding, &[]);
        for nibble in 0..16 {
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
        pass.set_pipeline(&self.resolve);
        pass.set_bind_group(0, binding, &[]);
        pass.set_stencil_reference(8);
        pass.draw(0..3, 0..1);
    }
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
