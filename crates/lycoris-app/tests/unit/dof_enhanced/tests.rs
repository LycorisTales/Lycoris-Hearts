// Savestate readings quoted digit for digit (f32 words).
#![allow(clippy::excessive_precision)]
use super::*;
use lycoris_engine::depth_of_field::FocusDepthState;

/// The fade-in savestate's camera, as `dof_pass`'s own tests read it.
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

fn perspective(near: f32, far: f32) -> lycoris_assets::skin::MatrixRows {
    let a = far / (far - near);
    let b = -near * far / (far - near);
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, a, b],
        [0.0, 0.0, 1.0, 0.0],
    ]
}

fn fade_in(width: f32) -> FrameFocus {
    FrameFocus::resolve(&fade_in_state(), width, &perspective(38.4, 16_770_000.0))
        .expect("the fade-in camera has depth of field on")
}

#[test]
fn the_focus_plane_is_sharp_and_each_side_has_its_sign() {
    let focus = fade_in(576.0);
    let d = focus.focus_distance;
    assert_eq!(coc_pixels(&focus, 576.0, d), 0.0);
    assert!(
        coc_pixels(&focus, 576.0, d * 0.25) < 0.0,
        "nearer is negative"
    );
    assert!(
        coc_pixels(&focus, 576.0, d * 40.0) > 0.0,
        "farther is positive"
    );
}

#[test]
fn blur_grows_monotonically_away_from_focus_on_both_sides() {
    let focus = fade_in(1280.0);
    let d = focus.focus_distance;
    let mut previous = 0.0f32;
    for step in 1..60 {
        let distance = d * (1.0 + step as f32 * 0.5);
        let coc = coc_pixels(&focus, 1280.0, distance);
        assert!(
            coc >= previous,
            "far CoC fell from {previous} to {coc} at {distance}"
        );
        previous = coc;
    }
    let mut previous = 0.0f32;
    for step in 1..60 {
        let distance = d * (1.0 - step as f32 / 64.0);
        let coc = -coc_pixels(&focus, 1280.0, distance);
        assert!(
            coc >= previous,
            "near CoC fell from {previous} to {coc} at {distance}"
        );
        previous = coc;
    }
}

/// The caps are the plan's own: the behind layer's radius and the near
/// radius the console's palette saturates to, scaled by the disc factor.
#[test]
fn each_side_stops_at_the_console_plan_s_cap() {
    let focus = fade_in(576.0);
    let scale = pixels_per_unit(576.0);
    let far = coc_pixels(&focus, 576.0, 1.0e7);
    let near = coc_pixels(&focus, 576.0, 40.0);
    let (far_cap, near_cap) = side_caps(&focus);
    assert!((far - far_cap * scale).abs() < 1e-3, "far {far}");
    assert!((near + near_cap * scale).abs() < 1e-3, "near {near}");
    // The fixture's plan: behind radius 0.672, near radius 5.399.
    assert!((far_cap - 0.672_245_6).abs() < 1e-3, "far cap {far_cap}");
    assert!((near_cap - 5.399_26).abs() < 5e-3, "near cap {near_cap}");
}

/// Defocus under the tolerance is in focus; just past it the blur starts
/// from zero rather than jumping to the tolerance's size.
#[test]
fn defocus_within_the_tolerance_reads_as_in_focus() {
    let focus = fade_in(1280.0);
    let tolerance = tolerance_pixels(&focus, 1280.0, FOCUS_TOLERANCE_CONSOLE_PIXELS);
    assert!(
        (tolerance - 1.5 * 1280.0 / 576.0).abs() < 1e-4,
        "{tolerance}"
    );
    let d = focus.focus_distance;
    let mut crossed = false;
    for step in 1..400 {
        let distance = d * (1.0 - step as f32 / 1000.0);
        let coc = -coc_pixels(&focus, 1280.0, distance);
        if coc > 0.0 {
            assert!(coc < 1.0, "the blur jumped in at {coc} px");
            crossed = true;
            break;
        }
    }
    assert!(crossed, "the near side never left the tolerance");
}

#[test]
fn the_scale_follows_the_rect_width_not_the_console_s() {
    let narrow = fade_in(576.0);
    let wide = fade_in(1280.0);
    let distance = narrow.focus_distance * 0.4;
    let ratio = coc_pixels(&wide, 1280.0, distance) / coc_pixels(&narrow, 576.0, distance);
    assert!((ratio - 1280.0 / 576.0).abs() < 1e-3, "{ratio}");
}

#[test]
fn a_camera_without_front_layers_casts_no_near_blur() {
    let mut state = fade_in_state();
    state.front = false;
    let focus = FrameFocus::resolve(&state, 576.0, &perspective(38.4, 16_770_000.0))
        .expect("the far side is still on");
    assert_eq!(side_caps(&focus).1, 0.0);
    assert_eq!(coc_pixels(&focus, 576.0, 40.0), 0.0);
}

#[test]
fn the_lens_uniform_packs_seven_lanes_in_order() {
    let lens = Lens {
        rect: [1.0, 2.0, 3.0, 4.0],
        misc: [5.0, 6.0, 7.0, 8.0],
        ..Lens::default()
    };
    let bytes = lens.to_bytes();
    assert_eq!(bytes.len(), 7 * 16);
    assert_eq!(f32::from_le_bytes(bytes[4..8].try_into().unwrap()), 2.0);
    assert_eq!(
        f32::from_le_bytes(bytes[6 * 16..6 * 16 + 4].try_into().unwrap()),
        5.0
    );
}

// ---------------------------------------------------------------- GPU probes

const SIZE: u32 = 128;

struct Probe {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

fn probe() -> Result<Probe, Box<dyn std::error::Error>> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: match std::env::var("LYCORIS_DOF_TEST_BACKEND").as_deref() {
            Ok("dx12") => wgpu::Backends::DX12,
            Ok("vulkan") | Err(_) => wgpu::Backends::VULKAN,
            value => panic!("unsupported DoF test backend: {value:?}"),
        },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    eprintln!("DoF GPU probe: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    Ok(Probe { device, queue })
}

/// Run the production shader over a 1-pixel checkerboard whose depth is one
/// flat value at `distance`, and return the output's RGB bytes.
fn filtered_checkerboard(
    probe: &Probe,
    focus: &FrameFocus,
    distance: f32,
) -> Result<Vec<[u8; 3]>, Box<dyn std::error::Error>> {
    filtered(
        probe,
        focus,
        |x, y| if (x + y) % 2 == 0 { 230 } else { 30 },
        distance,
        None,
    )
}

/// Run the production shader over grey levels `shade(x, y)` at `distance`,
/// with columns `x >= split.0` at distance `split.1` instead.
fn filtered(
    probe: &Probe,
    focus: &FrameFocus,
    shade: impl Fn(u32, u32) -> u8,
    distance: f32,
    split: Option<(u32, f32)>,
) -> Result<Vec<[u8; 3]>, Box<dyn std::error::Error>> {
    let Probe { device, queue } = probe;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let format = crate::scene_pass::COLOUR_FORMAT;
    let colour = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("probe colour"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let mut pixels = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let v = shade(x, y);
            pixels.extend_from_slice(&[v, v, v, 255]);
        }
    }
    queue.write_texture(
        colour.as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(SIZE * 4),
            rows_per_image: None,
        },
        colour.size(),
    );
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("probe depth"),
        size: colour.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: crate::scene_pass::DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let depth_attachment = depth.create_view(&Default::default());
    let depth_sample = depth.create_view(&wgpu::TextureViewDescriptor {
        aspect: wgpu::TextureAspect::DepthOnly,
        ..Default::default()
    });
    let colour_view = colour.create_view(&Default::default());
    let pass =
        crate::dof_pass::DofPass::new(device, format, SIZE, SIZE, 1, &colour_view, &depth_sample)?;
    let mut encoder = device.create_command_encoder(&Default::default());
    // Exercise both the game's GS depth carrier and the inspection camera law.
    let depth_at = |distance| {
        let value = if focus.native_gs_depth {
            1.0 - (focus.console_offset + focus.console_scale / distance) / 16_777_215.0
        } else {
            focus.screen_offset + focus.screen_scale / distance
        };
        assert!(
            (0.0..=1.0).contains(&value),
            "probe depth must not be clipped: {value}"
        );
        value
    };
    let clear = depth_at(distance);
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("probe depth clear"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &depth_attachment,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(clear),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(0),
                store: wgpu::StoreOp::Store,
            }),
        }),
        ..Default::default()
    });
    if let Some((column, far)) = split {
        draw_depth(
            device,
            &mut encoder,
            &depth_attachment,
            column,
            depth_at(far),
        );
    }
    pass.run(
        device,
        queue,
        &colour,
        [0, 0, SIZE, SIZE],
        focus,
        None,
        Some(encoder.finish()),
    )?;
    let mut encoder = device.create_command_encoder(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("probe readback"),
        size: u64::from(SIZE * SIZE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        colour.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: None,
            },
        },
        colour.size(),
    );
    queue.submit([encoder.finish()]);
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("enhanced DoF failed validation: {error}").into());
    }
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely())?;
    let bytes = slice.get_mapped_range()?.to_vec();
    Ok(bytes.chunks_exact(4).map(|p| [p[0], p[1], p[2]]).collect())
}

/// Overwrite depth for columns `x >= column` with `value`.
fn draw_depth(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    column: u32,
    value: f32,
) {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("probe depth region"),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{
                    let p = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
                    return vec4(p[i], {value:.9}, 1.);
                }}"
            )
            .into(),
        ),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("probe depth region"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: crate::scene_pass::DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: None,
        multiview_mask: None,
        cache: None,
    });
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("probe depth region"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    });
    pass.set_scissor_rect(column, 0, SIZE - column, SIZE);
    pass.set_pipeline(&pipeline);
    pass.draw(0..3, 0..1);
}

/// Mean absolute difference between horizontal neighbours, away from edges.
fn contrast(pixels: &[[u8; 3]]) -> f32 {
    let mut total = 0.0;
    let mut count = 0.0;
    for y in 16..SIZE - 16 {
        for x in 16..SIZE - 17 {
            let a = pixels[(y * SIZE + x) as usize][1];
            let b = pixels[(y * SIZE + x + 1) as usize][1];
            total += f32::from(a.abs_diff(b));
            count += 1.0;
        }
    }
    total / count
}

#[test]
#[ignore = "requires GPU; production enhanced DoF shader"]
fn gpu_the_focus_plane_passes_through_untouched() -> Result<(), Box<dyn std::error::Error>> {
    let probe = probe()?;
    let mut focus = fade_in(SIZE as f32);
    for native in [false, true] {
        focus.native_gs_depth = native;
        let out = filtered_checkerboard(&probe, &focus, focus.focus_distance)?;
        for (index, pixel) in out.iter().enumerate() {
            let expected: u8 = if ((index as u32 % SIZE) + (index as u32 / SIZE)) % 2 == 0 {
                230
            } else {
                30
            };
            assert!(
                pixel[1].abs_diff(expected) <= 1,
                "pixel {index} is {pixel:?}, the sharp frame is {expected}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires GPU; production enhanced DoF shader"]
fn gpu_the_near_field_dissolves_detail() -> Result<(), Box<dyn std::error::Error>> {
    let probe = probe()?;
    let mut focus = fade_in(SIZE as f32);
    for native in [false, true] {
        focus.native_gs_depth = native;
        let sharp = 200.0;
        let out = filtered_checkerboard(&probe, &focus, 45.0)?;
        let left = contrast(&out);
        assert!(left < sharp * 0.05, "near-field contrast {left} of {sharp}");
        // Linear light: an even black/white mix lands above the gamma midpoint.
        let mean: f32 = out.iter().map(|p| f32::from(p[1])).sum::<f32>() / out.len() as f32;
        assert!(mean > 140.0, "linear-light mean {mean}");
    }
    Ok(())
}

/// The fade-in camera at a tenth of its f-value: ten times the aperture
/// gain, so the far side blurs enough to show bleeding if any exists. (At
/// its own f-value the far CoC tends to ≈ 0.7 units however far a point is.)
fn strong_far(width: f32) -> FrameFocus {
    let mut state = fade_in_state();
    state.f_value /= 10.0;
    let mut focus = FrameFocus::resolve(&state, width, &perspective(38.4, 16_770_000.0))
        .expect("the camera has depth of field on");
    focus.native_gs_depth = false;
    focus
}

/// Twenty times the focus distance: far behind it, yet a depth below 1.0 so
/// the probe's depth draw is not clipped.
fn background(focus: &FrameFocus) -> f32 {
    focus.focus_distance * 20.0
}

/// The console filter's halo: a sharp subject's colour smeared onto the
/// blurred background beside it. Enhanced must not do this.
#[test]
#[ignore = "requires GPU; production enhanced DoF shader"]
fn gpu_a_sharp_subject_does_not_bleed_onto_the_background() -> Result<(), Box<dyn std::error::Error>>
{
    let probe = probe()?;
    let mut focus = strong_far(SIZE as f32);
    for native in [false, true] {
        focus.native_gs_depth = native;
        // Both alignments matter: an odd edge shares a 2x2 prefilter texel.
        for edge in [SIZE / 2, SIZE / 2 + 1] {
            // Left: a white subject at the focus plane. Right: a dark 1-pixel
            // checkerboard far behind, so its own blur is measurable.
            let out = filtered(
                &probe,
                &focus,
                |x, y| match (x < edge, (x + y) % 2) {
                    (true, _) => 240,
                    (false, 0) => 40,
                    (false, _) => 0,
                },
                focus.focus_distance,
                Some((edge, background(&focus))),
            )?;
            let row = SIZE / 2;
            // The background really is blurred: its checkerboard is gone.
            let far_texture: f32 = (edge + 20..SIZE - 20)
                .map(|x| {
                    let a = out[(row * SIZE + x) as usize][1];
                    let b = out[(row * SIZE + x + 1) as usize][1];
                    f32::from(a.abs_diff(b))
                })
                .sum::<f32>()
                / (SIZE - edge - 40) as f32;
            assert!(
                far_texture < 6.0,
                "background still textured: {far_texture} of 40"
            );
            // A linear-light mix of 40 and 0 settles near 29. The pixel touching the
            // subject may sit a few levels above it (≈ 3 % of the 211-level step);
            // a leak is far more. A filtered gather put 56-74 here before it
            // switched to point reads.
            for x in edge..edge + 12 {
                let v = out[(row * SIZE + x) as usize][1];
                assert!(v <= 36, "background at x={x} picked up the subject: {v}");
            }
            for x in edge - 6..edge {
                let v = out[(row * SIZE + x) as usize][1];
                assert!(v >= 238, "subject at x={x} was softened: {v}");
            }
        }
    }
    Ok(())
}

/// What a lens does and the console filter's crisp outline did not: an
/// out-of-focus foreground spreads over the in-focus subject behind it.
#[test]
#[ignore = "requires GPU; production enhanced DoF shader"]
fn gpu_a_near_silhouette_spreads_past_its_outline() -> Result<(), Box<dyn std::error::Error>> {
    let probe = probe()?;
    let mut focus = fade_in(SIZE as f32);
    for native in [false, true] {
        focus.native_gs_depth = native;
        let edge = SIZE / 2;
        // Left: a white object close to the lens. Right: black subject in focus.
        let out = filtered(
            &probe,
            &focus,
            |x, _| if x < edge { 240 } else { 10 },
            45.0,
            Some((edge, focus.focus_distance)),
        )?;
        let row = SIZE / 2;
        let just_outside = out[(row * SIZE + edge + 1) as usize][1];
        assert!(
            just_outside > 60,
            "the near object's blur stops at its outline: {just_outside}"
        );
        let far_outside = out[(row * SIZE + edge + 24) as usize][1];
        assert!(
            far_outside <= 14,
            "subject well clear of the edge: {far_outside}"
        );
        let profile: Vec<u8> = (edge - 12..edge + 12)
            .map(|x| out[(row * SIZE + x) as usize][1])
            .collect();
        // One ramp across the outline, as a defocused edge is: no hard step where
        // the object ends. An opaque interior over a soft outer skirt reads as a
        // glow; that build stepped ≈ 20 levels at once from 72 to 91 in-game.
        let steepest = profile
            .windows(2)
            .map(|pair| pair[0].abs_diff(pair[1]))
            .max()
            .unwrap_or(0);
        assert!(steepest < 40, "hard step of {steepest} across {profile:?}");
        // Just inside, the object is already partly see-through.
        let just_inside = out[(row * SIZE + edge - 1) as usize][1];
        assert!(just_inside < 200, "opaque to its outline: {profile:?}");
    }
    Ok(())
}
