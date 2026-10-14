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

/// The same filter runs on both supported backends; select one for the probe
/// with LYCORIS_DOF_TEST_BACKEND=vulkan or dx12.
fn probe_backend() -> wgpu::Backends {
    match std::env::var("LYCORIS_DOF_TEST_BACKEND").as_deref() {
        Ok("dx12") => wgpu::Backends::DX12,
        Ok("vulkan") | Err(_) => wgpu::Backends::VULKAN,
        value => panic!("unsupported DoF test backend: {value:?}"),
    }
}

#[test]
#[ignore = "requires GPU; enhanced DoF viewport, MSAA and ordered submission"]
fn gpu_msaa_continuation_preserves_filtered_viewport() -> Result<(), Box<dyn std::error::Error>> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: probe_backend(),
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    eprintln!("DoF GPU probe: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for native in [false, true] {
        probe_msaa_continuation(&device, &queue, native)?;
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("DoF continuation validation: {error}").into());
    }
    Ok(())
}

/// A later portrait pass loads the filtered MSAA color, then resolves it.
/// Empty continuation isolates preservation from portrait drawing itself.
fn probe_msaa_continuation(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    native: bool,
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
        format: crate::scene_pass::DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let depth_view = depth.create_view(&Default::default());
    let depth_sample = depth.create_view(&wgpu::TextureViewDescriptor {
        aspect: wgpu::TextureAspect::DepthOnly,
        ..Default::default()
    });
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
            format: crate::scene_pass::DEPTH_FORMAT,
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
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Store,
                    }),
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
        &depth_sample,
    )?;
    let clip = perspective(38.4, 16_770_000.0);
    let mut focus = FrameFocus::resolve(&fade_in_state(), 49., &clip)
        .ok_or_else(|| io::Error::other("active DoF probe camera"))?;
    focus.native_gs_depth = native;
    dof.run(
        device,
        queue,
        &resolved,
        [7, 9, 49, 47],
        &focus,
        Some(&msaa_view),
        None,
    )?;
    let separate = probe_read(device, queue, &resolved)?;
    assert_ne!(
        separate, before,
        "continuation probe must actually blur the scene"
    );
    let edge = (32 * 64 + 31) * 4;
    assert!(
        separate[edge] < 250 && separate[edge + 2] > 30,
        "red/blue edge must soften, not merely change through dithering: {:?}, native={native}",
        &separate[edge..edge + 4],
    );
    // Run the same scene and DoF command buffers in one submission. The
    // scene writes both the sampled resolved color and depth, then DoF
    // writes the continuation. If their order is reversed, the final
    // resolve is the sharp scene rather than `separate`.
    dof.run(
        device,
        queue,
        &resolved,
        [7, 9, 49, 47],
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
            if !(7..56).contains(&x) || !(9..56).contains(&y) {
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
        [7, 9, 0, 47],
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
