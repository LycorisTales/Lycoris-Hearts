// Savestate readings quoted digit for digit (f32 words).
#![allow(clippy::excessive_precision)]
use super::*;
use lycoris_engine::depth_of_field::FocusDepthState;

#[test]
fn submission_coalescing_is_an_exact_opt_in() {
    use std::ffi::OsStr;

    assert!(!coalesce_submit_value(None));
    assert!(!coalesce_submit_value(Some(OsStr::new("0"))));
    assert!(!coalesce_submit_value(Some(OsStr::new("true"))));
    assert!(coalesce_submit_value(Some(OsStr::new("1"))));
}

/// Test the production WGSL stages, not a second copy of their arithmetic.
/// The impulses distinguish rescale/filter order, sampled alpha, DATE
/// before magnification, and the engine's final slot order.
#[test]
#[ignore = "requires DX12 GPU; production DoF shader sampling and composition"]
fn gpu_stages_preserve_discrete_resampling_and_alpha_order()
-> Result<(), Box<dyn std::error::Error>> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let black = probe_texture(&device, &queue, |_| [0, 0, 0, 255]);
    let black_view = black.create_view(&Default::default());
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("DoF probe depth"),
        size: black.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth.create_view(&Default::default());
    let dof = DofPass::new(
        &device,
        crate::scene_pass::COLOUR_FORMAT,
        64,
        64,
        1,
        &black_view,
        &depth_view,
    )?;
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let probe = GpuProbe {
        device: &device,
        queue: &queue,
        dof: &dof,
        sampler: &sampler,
    };
    let opaque = probe_texture(&device, &queue, |_| [0, 128, 0, 255]);
    let opaque_view = opaque.create_view(&Default::default());
    let impulse = probe_texture(&device, &queue, |x| {
        [if x == 2 { 255 } else { 0 }, 0, 0, 255]
    });
    let impulse_view = impulse.create_view(&Default::default());
    let copied = probe_texture(&device, &queue, |_| [0; 4]);
    let copied_view = copied.create_view(&Default::default());
    let output = probe_texture(&device, &queue, |_| [0; 4]);
    let output_view = output.create_view(&Default::default());
    let mut uniform = Uniform {
        rect: [0., 0., 64., 64.],
        steps: [64., 64., 8192., 65536.],
        region: [3., 1., 0., 1.],
        reduced: [6., 1., 3., 1.],
        sizes_w: [3.; 4],
        sizes_h: [1.; 4],
        masks_w: [3.; 4],
        masks_h: [1.; 4],
        ..Default::default()
    };
    probe.draw(ProbeDraw {
        pipeline: &dof.layer_reduce_pipeline,
        source: &impulse_view,
        mask: &opaque_view,
        target: &copied_view,
        uniform,
        keep: false,
        second: None,
    })?;
    let mut weights = vec![0; KERNELS * KERNEL_FLOATS * 4];
    weights[0..4].copy_from_slice(&1.0f32.to_le_bytes());
    weights[4..8].copy_from_slice(&1.25f32.to_le_bytes());
    queue.write_buffer(&dof.weights, 0, &weights);
    uniform.blur = [1., 1., 0., 0.];
    probe.draw(ProbeDraw {
        pipeline: &dof.blur_pipeline,
        source: &copied_view,
        mask: &opaque_view,
        target: &output_view,
        uniform,
        keep: false,
        second: None,
    })?;
    let pixels = probe_read(&device, &queue, &output)?;
    // Explicit 2:1 copy gives [0,127,0]; the fractional tap reads 95.25.
    // Folding the copy into the original source fetch would read zero.
    assert!(
        (94..=96).contains(&pixels[0]),
        "rescale then filter: {}",
        pixels[0]
    );

    let alpha_step = probe_texture(&device, &queue, |x| {
        [
            if x == 0 { 0 } else { 255 },
            0,
            0,
            if x < 2 { 0 } else { 128 },
        ]
    });
    let alpha_view = alpha_step.create_view(&Default::default());
    uniform.region = [4., 1., 0., 1.];
    probe.draw(ProbeDraw {
        pipeline: &dof.blur_pipeline,
        source: &alpha_view,
        mask: &opaque_view,
        target: &output_view,
        uniform,
        keep: false,
        second: None,
    })?;
    let pixels = probe_read(&device, &queue, &output)?;
    // The tap at 1.75 reads alpha 32/128, not point-gated zero or one.
    assert!(
        (63..=65).contains(&pixels[0]),
        "bilinear stamped alpha: {}",
        pixels[0]
    );
    assert_eq!(pixels[3], 0, "the Gaussian must preserve its base alpha");

    let mask_step = probe_texture(&device, &queue, |x| {
        [if x == 0 { 0 } else { 128 }, 0, 0, 255]
    });
    let mask_view = mask_step.create_view(&Default::default());
    let stamped = probe_texture(&device, &queue, |_| [255, 0, 0, 0]);
    let stamped_view = stamped.create_view(&Default::default());
    uniform.region = [2., 1., 0., 1.];
    uniform.blur = [0., 0., 0., 2.];
    uniform.sizes_w = [2.; 4];
    uniform.masks_w = [2.; 4];
    uniform.mask_gain = [128.; 4];
    probe.draw(ProbeDraw {
        pipeline: &dof.alpha_pipeline,
        source: &black_view,
        mask: &mask_view,
        target: &stamped_view,
        uniform,
        keep: true,
        second: None,
    })?;
    let pixels = probe_read(&device, &queue, &stamped)?;
    assert_eq!(
        &pixels[..8],
        &[255, 0, 0, 0, 255, 0, 0, 128],
        "alpha-only DATE stamp preserves RGB"
    );
    uniform.rect = [0., 0., 4., 1.];
    uniform.region = [4., 1., 0., 1.];
    uniform.depth[3] = 2.;
    uniform.outer = [1., 1., 0., 0.];
    let second = probe.layers(&black_view, &black_view, &stamped_view, &depth_view);
    probe.draw(ProbeDraw {
        pipeline: &dof.composite_pipeline,
        source: &black_view,
        mask: &opaque_view,
        target: &output_view,
        uniform,
        keep: false,
        second: Some(&second),
    })?;
    let pixels = probe_read(&device, &queue, &output)?;
    assert!(
        (63..=65).contains(&pixels[4]),
        "saturate before magnifying: {}",
        pixels[4]
    );

    let inner = probe_texture(&device, &queue, |_| [255, 0, 0, 64]);
    let outer = probe_texture(&device, &queue, |_| [0, 0, 255, 64]);
    let inner_view = inner.create_view(&Default::default());
    let outer_view = outer.create_view(&Default::default());
    uniform.inner = [1., 1., 0., 0.];
    let second = probe.layers(&black_view, &inner_view, &outer_view, &depth_view);
    probe.draw(ProbeDraw {
        pipeline: &dof.composite_pipeline,
        source: &black_view,
        mask: &opaque_view,
        target: &output_view,
        uniform,
        keep: false,
        second: Some(&second),
    })?;
    let pixels = probe_read(&device, &queue, &output)?;
    assert!(
        (127..=129).contains(&pixels[0]) && (63..=65).contains(&pixels[2]),
        "outer then inner: {:?}",
        &pixels[..4]
    );

    // Actual quarter-branch sampling of a moving high-frequency pattern:
    // every four source pixels must average to the same127 byte. Using
    // only one half before the rescale leaves a phase-dependent pattern.
    let stripes = probe_texture(&device, &queue, |x| {
        [if x % 4 < 2 { 0 } else { 255 }, 0, 0, 255]
    });
    let stripes_view = stripes.create_view(&Default::default());
    uniform.rect = [0., 0., 64., 64.];
    uniform.grid = [64., 64., 1., 4.];
    uniform.reduced = [12., 12., 16., 16.];
    uniform.region = [12., 12., 0., 1.];
    probe.draw(ProbeDraw {
        pipeline: &dof.reduce_pipeline,
        source: &stripes_view,
        mask: &opaque_view,
        target: &output_view,
        uniform,
        keep: false,
        second: None,
    })?;
    let pixels = probe_read(&device, &queue, &output)?;
    for x in 0..12 {
        assert_eq!(pixels[x * 4], 127, "two halving stages, x{x}");
    }
    probe_msaa_continuation(&device, &queue)?;
    Ok(())
}

/// A later portrait pass loads the filtered MSAA color, then resolves it.
/// Empty continuation isolates preservation from portrait drawing itself.
fn probe_msaa_continuation(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> Result<(), Box<dyn std::error::Error>> {
    let resolved = probe_texture(device, queue, |_| [0; 4]);
    let resolved_view = resolved.create_view(&Default::default());
    let msaa = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("DoF continuation MSAA"),
        size: resolved.size(),
        mip_level_count: 1,
        sample_count: 4,
        dimension: wgpu::TextureDimension::D2,
        format: crate::scene_pass::COLOUR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let msaa_view = msaa.create_view(&Default::default());
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("DoF continuation depth"),
        size: resolved.size(),
        mip_level_count: 1,
        sample_count: 4,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let depth_view = depth.create_view(&Default::default());
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("DoF continuation scene"),
        source: wgpu::ShaderSource::Wgsl(
            r"
@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position)vec4<f32>{
let p=array<vec2<f32>,3>(vec2(-1.,-1.),vec2(3.,-1.),vec2(-1.,3.));return vec4(p[i],0.5,1.);}
@fragment fn fs(@builtin(position) p:vec4<f32>)->@location(0)vec4<f32>{
return select(vec4(0.,0.,1.,1.),vec4(1.,0.,0.,1.),p.x<32.);}
"
            .into(),
        ),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("DoF continuation scene"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(crate::scene_pass::COLOUR_FORMAT.into())],
        }),
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: 4,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    });
    let record_scene = || {
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &msaa_view,
                    depth_slice: None,
                    resolve_target: Some(&resolved_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.5),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.draw(0..3, 0..1);
        }
        encoder.finish()
    };
    queue.submit([record_scene()]);
    let before = probe_read(device, queue, &resolved)?;
    let dof = DofPass::new(
        device,
        crate::scene_pass::COLOUR_FORMAT,
        64,
        64,
        4,
        &resolved_view,
        &depth_view,
    )?;
    let clip = perspective(38.4, 16_770_000.0);
    let mut focus = FrameFocus::resolve(&fade_in_state(), 48., &clip)
        .ok_or_else(|| io::Error::other("active DoF probe camera"))?;
    focus.console_frame = (48, 48);
    focus.reduced_frame = (16, 16);
    focus.halved_frame = (24., 24.);
    focus.reduction_factor = 2.;
    dof.run(
        device,
        queue,
        &resolved,
        [8, 8, 48, 48],
        &focus,
        Some(&msaa_view),
        None,
    )?;
    let separate = probe_read(device, queue, &resolved)?;
    assert_ne!(
        separate, before,
        "continuation probe must actually blur the scene"
    );
    // Run the same scene and DoF command buffers in one submission. The
    // scene writes both the sampled resolved color and depth, then DoF
    // writes the continuation. If their order is reversed, the final
    // resolve is the sharp scene rather than `separate`.
    dof.run(
        device,
        queue,
        &resolved,
        [8, 8, 48, 48],
        &focus,
        Some(&msaa_view),
        Some(record_scene()),
    )?;
    let coalesced = probe_read(device, queue, &resolved)?;
    assert_eq!(
        coalesced, separate,
        "one submission must preserve scene then DoF execution"
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &msaa_view,
                depth_slice: None,
                resolve_target: Some(&resolved_view),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }
    queue.submit([encoder.finish()]);
    let continued = probe_read(device, queue, &resolved)?;
    assert_eq!(
        continued, coalesced,
        "a later MSAA load/resolve must retain filtered color"
    );
    for y in 0..64usize {
        for x in 0..64usize {
            if !(8..56).contains(&x) || !(8..56).contains(&y) {
                let at = (y * 64 + x) * 4;
                assert_eq!(
                    &continued[at..at + 4],
                    &before[at..at + 4],
                    "outside DoF rect ({x},{y})"
                );
            }
        }
    }
    // A refused zero-sized DoF still owns the preceding command buffer and
    // must submit it rather than silently dropping the scene.
    dof.run(
        device,
        queue,
        &resolved,
        [8, 8, 0, 48],
        &focus,
        Some(&msaa_view),
        Some(record_scene()),
    )?;
    assert_eq!(
        probe_read(device, queue, &resolved)?,
        before,
        "zero-sized DoF must still submit its preceding scene"
    );
    Ok(())
}

fn probe_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pixel: impl Fn(u32) -> [u8; 4],
) -> wgpu::Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("DoF synthetic pixels"),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: crate::scene_pass::COLOUR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let bytes: Vec<u8> = (0..64).flat_map(|_| (0..64).flat_map(&pixel)).collect();
    queue.write_texture(
        texture.as_image_copy(),
        &bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(256),
            rows_per_image: None,
        },
        texture.size(),
    );
    texture
}

struct GpuProbe<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    dof: &'a DofPass,
    sampler: &'a wgpu::Sampler,
}
struct ProbeDraw<'a> {
    pipeline: &'a wgpu::RenderPipeline,
    source: &'a wgpu::TextureView,
    mask: &'a wgpu::TextureView,
    target: &'a wgpu::TextureView,
    uniform: Uniform,
    keep: bool,
    second: Option<&'a wgpu::BindGroup>,
}
impl GpuProbe<'_> {
    fn draw(&self, draw: ProbeDraw<'_>) -> Result<(), Box<dyn std::error::Error>> {
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        self.queue
            .write_buffer(&self.dof.uniforms[0], 0, &draw.uniform.to_bytes());
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("DoF production shader probe"),
            layout: &draw.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(draw.source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.dof.uniforms[0].as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.dof.weights.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(draw.mask),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: self.dof.palettes.as_entire_binding(),
                },
            ],
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: draw.target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if draw.keep {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(draw.pipeline);
            pass.set_bind_group(0, &group, &[]);
            if let Some(second) = draw.second {
                pass.set_bind_group(1, second, &[]);
            }
            pass.set_viewport(
                0.,
                0.,
                draw.uniform.region[0],
                draw.uniform.region[1],
                0.,
                1.,
            );
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(io::Error::other(error.to_string()).into());
        }
        Ok(())
    }

    fn layers(
        &self,
        behind: &wgpu::TextureView,
        inner: &wgpu::TextureView,
        outer: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("DoF composite probe layers"),
            layout: &self.dof.composite_pipeline.get_bind_group_layout(1),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(behind),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(inner),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(outer),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(behind),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(inner),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(outer),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&self.dof.console_depth),
                },
            ],
        })
    }
}

fn probe_read(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 64 * 64 * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: None,
            },
        },
        texture.size(),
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
    Ok(buffer.slice(..).get_mapped_range()?.to_vec())
}

fn perspective(near: f32, far: f32) -> lycoris_assets::skin::MatrixRows {
    // A plain wgpu perspective z row over an identity view: z_ndc =
    // far/(far - near) - near*far/((far - near) * d).
    let a = far / (far - near);
    let b = -near * far / (far - near);
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, a, b],
        [0.0, 0.0, 1.0, 0.0],
    ]
}

#[test]
fn screen_transfer_terms_invert_a_perspective_z_row() {
    let clip = perspective(38.4, 16_770_000.0);
    let Some((offset, scale)) = screen_transfer_terms(&clip) else {
        panic!("a perspective z row must yield UnScreenTransfer's two terms");
    };

    for distance in [100.0f32, 485.472_47, 5000.0] {
        let z = offset + scale / distance;
        let back = scale / (z - offset);
        assert!(
            (back - distance).abs() < distance * 1e-3,
            "{back} vs {distance}"
        );
    }
}

#[test]
fn an_orthographic_z_row_is_refused_rather_than_approximated() {
    let clip = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 0.5, 0.5],
        [0.0, 0.0, 0.0, 1.0],
    ];
    assert!(screen_transfer_terms(&clip).is_none());
}

/// `6 - 500_13 Fade in`'s live camera.
fn fade_in_state() -> FocusDepthState {
    FocusDepthState {
        behind: true,
        front: true,
        focus_distance: 485.472_47,
        f_value: 0.720_000_98,
        scale_x: 614.4,
        window_width: 576.0,
        near_z: 38.4,
        far_z: 16_770_000.0,
        window_height: 416.0,
        ratio_27c: 1.031_745_9,
    }
}

/// The resolved frame parameters must be the live filter's own: the focus
/// plane's `+0x4B0`, the behind layer's `128/128, r 0.93612, alpha 72` and
/// the outer front layer's `64/128, r 2.69963`.
#[test]
fn fade_in_frame_focus_matches_the_savestate() {
    let clip = perspective(38.4, 16_770_000.0);
    let Some(focus) = FrameFocus::resolve(&fade_in_state(), 576.0, &clip) else {
        panic!("the fade-in camera has depth of field on");
    };
    assert!((focus.focal - 3.733_333_3).abs() < 1e-5);
    assert!(focus.behind && focus.front);
    assert!((focus.pixel_scale - 1.0).abs() < f32::EPSILON);
    // `filter+0x4B0 = 18.98306` and `+0x6DC = 151.8645`.
    assert!(
        (focus.plan.focus_scaled - 18.983_06).abs() < 5e-3,
        "+0x4B0 {}",
        focus.plan.focus_scaled
    );
    assert!(
        (focus.plan.focus_index - 151.864_5).abs() < 5e-2,
        "+0x6DC {}",
        focus.plan.focus_index
    );
    let Some(behind) = focus.plan.behind.as_ref() else {
        panic!("filter+0x4C8 = 2");
    };
    assert_eq!(behind.blur.scale, 128);
    assert_eq!(behind.blur.alpha, 72);
    assert!((behind.blur.radius - 0.936_12).abs() < 1e-3);
    let Some(outer) = focus.plan.front_outer.as_ref() else {
        panic!("filter+0x4CC = 2");
    };
    assert_eq!(outer.blur.scale, 64, "layer 0x578 +0x18");
    assert!(
        (outer.blur.radius - 2.699_63).abs() < 1e-2,
        "layer 0x578 +0x24 {}",
        outer.blur.radius
    );
    // The frame's blur is the near side's, not the far side's.
    assert!(focus.plan.peak_radius() > 5.0 * behind.radius);
}

#[test]
fn a_wider_render_magnifies_the_same_layer_buffer() {
    let clip = perspective(38.4, 16_770_000.0);
    let Some(narrow) = FrameFocus::resolve(&fade_in_state(), 576.0, &clip) else {
        panic!("the fade-in camera has depth of field on");
    };
    let Some(wide) = FrameFocus::resolve(&fade_in_state(), 1280.0, &clip) else {
        panic!("the fade-in camera has depth of field on");
    };
    let ratio = 1280.0 / 576.0;
    assert!((wide.pixel_scale - ratio).abs() < 1e-5);
    assert_eq!(narrow.reduced_frame, (128, 89));
    assert_eq!(wide.reduced_frame, (128, 89));
    let Some(outer) = wide.plan.front_outer.as_ref() else {
        panic!("filter+0x4CC = 2");
    };
    // `layer+0x18 = 64` gives a 64 x 44 buffer, and its 2.69963-pixel
    // radius covers 2.69963 * 576/64 = 24.3 console pixels.
    assert_eq!(wide.layer_size(outer), (64, 44));
    assert!((FrameFocus::layer_radius(outer) - 2.699_63).abs() < 1e-2);
    let console_pixels = FrameFocus::layer_radius(outer) * 576.0 / 64.0;
    let render_pixels = FrameFocus::layer_radius(outer) * 1280.0 / 64.0;
    assert!((console_pixels - 24.30).abs() < 0.1, "{console_pixels}");
    assert!(
        (render_pixels / console_pixels - ratio).abs() < 1e-4,
        "{render_pixels} against {console_pixels}"
    );
    let Some(behind) = wide.plan.behind.as_ref() else {
        panic!("filter+0x4C8 = 2");
    };
    assert_eq!(wide.layer_size(behind), (128, 89));
}

#[test]
fn every_mask_target_is_the_console_s_own_64_by_44() {
    let clip = perspective(38.4, 16_770_000.0);
    for width in [576.0f32, 1280.0] {
        let Some(focus) = FrameFocus::resolve(&fade_in_state(), width, &clip) else {
            panic!("the fade-in camera has depth of field on");
        };
        for layer in focus.slots().into_iter().flatten() {
            assert_eq!(
                focus.mask_size(layer),
                (64, 44),
                "layer+0x1A {} at width {width}",
                layer.mask_scale
            );
        }
        let Some(behind) = focus.plan.behind.as_ref() else {
            panic!("filter+0x4C8 = 2");
        };
        assert_eq!(behind.mask_gain, 200, "layer 0x540 +0x1D");
        assert!((behind.mask_radius - 2.3).abs() < 1e-6, "layer 0x540 +0x28");
        let Some(outer) = focus.plan.front_outer.as_ref() else {
            panic!("filter+0x4CC = 2");
        };
        assert_eq!(outer.mask_gain, 182, "layer 0x578 +0x1D");
        assert!((outer.mask_radius - 5.2).abs() < 1e-6, "layer 0x578 +0x28");
    }
}

#[test]
fn every_stage_keeps_the_console_s_absolute_size() {
    let clip = perspective(38.4, 16_770_000.0);
    let mut sizes = Vec::new();
    for width in [576.0f32, 960.0, 1280.0, 1920.0] {
        let Some(focus) = FrameFocus::resolve(&fade_in_state(), width, &clip) else {
            panic!("the fade-in camera has depth of field on");
        };
        assert_eq!(focus.reduced_frame, (128, 89), "filter+0x6BC x +0x6C0");
        let mut row = Vec::new();
        for layer in focus.slots().into_iter().flatten() {
            row.push((focus.layer_size(layer), focus.mask_size(layer)));
            for radius in [FrameFocus::layer_radius(layer), layer.mask_radius] {
                assert!(
                    slide_table(radius).len() <= MAX_TAPS,
                    "r {radius} needs {} records",
                    slide_table(radius).len()
                );
            }
        }
        sizes.push(row);
    }
    assert!(
        sizes.windows(2).all(|pair| pair[0] == pair[1]),
        "the stages must not follow the picture: {sizes:?}"
    );
    assert_eq!(
        sizes[0],
        vec![
            ((128, 89), (64, 44)),
            ((128, 89), (64, 44)),
            ((64, 44), (64, 44))
        ],
        "0x540 / 0x5B0 / 0x578"
    );
}

#[test]
fn layer_width_is_absolute_when_the_back_frame_width_changes() {
    let clip = perspective(38.4, 16_770_000.0);
    let Some(mut focus) = FrameFocus::resolve(&fade_in_state(), 576., &clip) else {
        panic!("active camera");
    };
    focus.reduced_frame = (96, 128);
    let Some(layer) = focus.plan.behind.as_ref() else {
        panic!("behind layer")
    };
    assert_eq!(focus.layer_size(layer), (128, 170));
}

#[test]
fn wide_console_targets_take_two_halvings_before_final_rescale() {
    let clip = perspective(38.4, 16_770_000.0);
    for (width, expected) in [
        (512., (256., 208.)),
        (514., (128., 104.)),
        (576., (144., 104.)),
    ] {
        let mut state = fade_in_state();
        state.window_width = width;
        let Some(focus) = FrameFocus::resolve(&state, width, &clip) else {
            panic!("active camera")
        };
        assert_eq!(focus.halved_frame, expected);
    }
}

/// The packed slide table has room for every kernel the pass uploads, and
/// the uniform block is the size `dof_pass.wgsl` declares.
#[test]
fn the_packed_tables_match_the_shader() {
    assert_eq!(UNIFORM_BYTES, 21 * 16);
    assert_eq!(KERNELS * KERNEL_FLOATS, 6 * 128);
    // `array<vec4<f32>, 192>` in the shader.
    assert_eq!(KERNELS * KERNEL_FLOATS / 4, 192);
    assert_eq!(DRAWS, 2 + SLOTS * DRAWS_PER_SLOT + 1);
    assert_eq!(COMPOSITE_DRAW, DRAWS - 1);
    assert_eq!(CONSOLE_DEPTH_DRAW, 0);
    assert_eq!(REDUCE_DRAW, 1);
    assert_eq!(SLOT_BASE, 2);
}

#[test]
fn the_console_z_grid_is_the_console_s_own_draw_target() {
    let clip = perspective(38.4, 16_770_000.0);
    let mut grids = Vec::new();
    for width in [576.0f32, 960.0, 1280.0, 1920.0] {
        let Some(focus) = FrameFocus::resolve(&fade_in_state(), width, &clip) else {
            panic!("the fade-in camera has depth of field on");
        };
        grids.push(focus.console_frame);
    }
    assert!(
        grids.iter().all(|grid| *grid == (576, 416)),
        "filter+0x714 x +0x718 must not follow the picture: {grids:?}"
    );
    // One z probe per 4.5 console pixels: filter+0x6BC = 128 over 576.
    let Some(focus) = FrameFocus::resolve(&fade_in_state(), 960.0, &clip) else {
        panic!("the fade-in camera has depth of field on");
    };
    assert_eq!(focus.reduced_frame, (128, 89));
    assert_eq!(
        lycoris_render::depth_of_field::z_probe_pixel(0, 128, 576),
        2
    );
    assert_eq!(
        lycoris_render::depth_of_field::z_probe_pixel(127, 128, 576),
        573
    );
}

/// A camera whose draw target the projection could not state falls back to
/// one pixel rather than to the render's own size, so a bad frame cannot
/// silently make the mask resolution-dependent again.
#[test]
fn a_draw_target_axis_is_always_a_whole_positive_pixel() {
    assert_eq!(console_axis(576.0), 576);
    assert_eq!(console_axis(415.6), 416);
    assert_eq!(console_axis(0.0), 1);
    assert_eq!(console_axis(-3.0), 1);
    assert_eq!(console_axis(f32::NAN), 1);
}

/// A field camera publishes no depth of field, so the pass is not executed
/// and the picture is byte-identical to one taken without it.
#[test]
fn field_camera_resolves_to_no_pass() {
    let clip = perspective(60.0, 16_770_000.0);
    let mut state = fade_in_state();
    state.behind = false;
    state.front = false;
    assert!(FrameFocus::resolve(&state, 576.0, &clip).is_none());
}

#[test]
fn the_radius_is_zero_at_the_focus_plane() {
    let optics = FocusOptics::new(614.4, 576.0, 576.0, 0.720_000_98, 485.472_47);
    assert!(optics.blur_radius(485.472_47).abs() < 1e-5);
    assert!(optics.blur_radius(200.0) > 0.0);
    assert!(optics.blur_radius(5000.0) > 0.0);
}

#[test]
#[ignore = "requires DX12 GPU; production DoF native shared GS depth carrier"]
fn gpu_native_gs_depth_preserves_clear_main_and_subcamera_samples()
-> Result<(), Box<dyn std::error::Error>> {
    const GS_MAX: f32 = 16_777_215.0;
    const MAIN_NEAR_GS: f32 = 15_728_639.0;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let colour = probe_texture(&device, &queue, |_| [0, 0, 0, 255]);
    let colour_view = colour.create_view(&Default::default());
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("native common-depth DoF source"),
        size: colour.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth.create_view(&Default::default());

    // Native ScreenPlacement ranges: main0..EFFFFF, SubFFFF9B..FFFFFF.
    // Each rebuilt cell samples two source pixels. This checks max GS depth
    // for mixed owners, and that two cleared host1 pixels rebuild native GS0.
    let gs_samples = [
        0.0,
        0.0,
        MAIN_NEAR_GS,
        0.0,
        GS_MAX - 50.0,
        GS_MAX - 100.0,
        0.0,
        GS_MAX,
    ];
    let host_samples = gs_samples.map(|gs| (GS_MAX - gs) / GS_MAX);
    let source_bytes: Vec<u8> = host_samples
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let source_uniform = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("source-derived common GS depth words"),
        size: 32,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&source_uniform, 0, &source_bytes);
    let fill_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("DoF depth fixture writer"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
struct Source { values: array<vec4<f32>, 2>, }
@group(0) @binding(0) var<uniform> source: Source;
@vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let points = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(points[i], 0., 1.);
}
@fragment fn fragment(@builtin(position) point: vec4<f32>) -> @builtin(frag_depth) f32 {
    let x = u32(point.x);
    if x >= 8u { return 1.0; }
    return source.values[x / 4u][x % 4u];
}
"#
            .into(),
        ),
    });
    let fill_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("native common-depth fixture writer"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &fill_shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &fill_shader,
            entry_point: Some("fragment"),
            compilation_options: Default::default(),
            targets: &[],
        }),
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let fill_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("source GS depth fixture words"),
        layout: &fill_pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: source_uniform.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&fill_pipeline);
        pass.set_bind_group(0, &fill_group, &[]);
        pass.draw(0..3, 0..1);
    }
    queue.submit([encoder.finish()]);
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(io::Error::other(error.to_string()).into());
    }

    let dof = DofPass::new(
        &device,
        crate::scene_pass::COLOUR_FORMAT,
        64,
        64,
        1,
        &colour_view,
        &depth_view,
    )?;
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let probe = GpuProbe {
        device: &device,
        queue: &queue,
        dof: &dof,
        sampler: &sampler,
    };
    let rebuilt = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("readable production DoF native Z carrier"),
        size: colour.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: CONSOLE_DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let rebuilt_view = rebuilt.create_view(&Default::default());
    let mut uniform = Uniform {
        rect: [0., 0., 8., 1.],
        region: [4., 1., 0., 1.],
        grid: [4., 1., 1., 0.],
        depth: [1800. / 1700., -180000. / 1700., 0., 4.],
        console: [0., 0., 100., 1800.],
        ..Default::default()
    };
    probe.draw(ProbeDraw {
        pipeline: &dof.console_depth_pipeline,
        source: &colour_view,
        mask: &colour_view,
        target: &rebuilt_view,
        uniform,
        keep: false,
        second: Some(&dof.depth_group),
    })?;
    let bytes = probe_read(&device, &queue, &rebuilt)?;
    let values: Vec<f32> = bytes
        .chunks_exact(4)
        .take(4)
        .map(|word| f32::from_le_bytes([word[0], word[1], word[2], word[3]]))
        .collect();
    assert_eq!(values, [0., MAIN_NEAR_GS, GS_MAX - 50., GS_MAX]);

    // The generic projection owner retains its existing stored-distance law.
    // The same sampled depth values must not silently take the native path
    // when no GameCamera receipt was supplied.
    uniform.depth[3] = 0.;
    probe.draw(ProbeDraw {
        pipeline: &dof.console_depth_pipeline,
        source: &colour_view,
        mask: &colour_view,
        target: &rebuilt_view,
        uniform,
        keep: false,
        second: Some(&dof.depth_group),
    })?;
    let bytes = probe_read(&device, &queue, &rebuilt)?;
    let values: Vec<f32> = bytes
        .chunks_exact(4)
        .take(4)
        .map(|word| f32::from_le_bytes([word[0], word[1], word[2], word[3]]))
        .collect();
    // The rounded generic coefficients decode z=1 below 1800, so the far
    // clamp does not fire. WGSL division permits 2.5 ULP; at this result's
    // exponent one f32 ULP is 2^-13 (WGSL section 15.7.4.1).
    let expected_clear = f64::from(uniform.depth[1]) / (1.0 - f64::from(uniform.depth[0]));
    let clear_ulp = 2.0_f64.powi(-13);
    assert!(
        (f64::from(values[0]) - expected_clear).abs() <= 2.5 * clear_ulp,
        "generic clear follows its rounded projection coefficients"
    );
    assert!((100.0..200.0).contains(&values[1]));
    assert!((100.0..100.01).contains(&values[2]));
    assert!((99.99..100.01).contains(&values[3]));
    Ok(())
}
