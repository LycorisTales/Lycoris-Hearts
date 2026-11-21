use super::{CONSOLE_DRAW_TARGET, CONSOLE_SAMPLE_COUNT, CaptureTarget, SAMPLE_COUNT};

/// The native draw target is 576x416 at 1x and nothing else. Every other
/// picture is a 16:9 size, 64-pixel aligned, at 1, 2, 4 or 8 samples (the
/// Anti-Aliasing and Resolution settings); the shadow volume, counter,
/// stencil and resolve pipelines are built for the count the view was created
/// with, so anything else is refused here rather than reaching a pipeline.
#[test]
fn only_the_gate_and_the_native_sample_counts_are_accepted() {
    let gate = CaptureTarget::default();
    assert_eq!(
        (gate.width, gate.height, gate.sample_count),
        (1280, 720, SAMPLE_COUNT)
    );
    assert!(gate.validate().is_ok());
    assert!(!gate.is_console_draw_target());

    let console = CaptureTarget::console_draw_target();
    assert_eq!(
        (console.width, console.height, console.sample_count),
        (CONSOLE_DRAW_TARGET.0, CONSOLE_DRAW_TARGET.1, 1)
    );
    assert_eq!(CONSOLE_SAMPLE_COUNT, 1);
    assert!(console.validate().is_ok());
    assert!(console.is_console_draw_target());

    for (width, height, samples) in [
        (1280, 720, 1),
        (1280, 720, 2),
        (1280, 720, 8),
        (1920, 1080, 4),
        (1000, 720, 4),
        (2581, 1080, 1),
        (1080, 1080, 2),
        (720, 1561, 1),
    ] {
        let target = CaptureTarget {
            width,
            height,
            sample_count: samples,
        };
        assert!(target.validate().is_ok(), "{width}x{height} at {samples}x");
    }
    // The native size only travels at 1x, and no other count is drawn.
    for (width, height, samples) in [
        (CONSOLE_DRAW_TARGET.0, CONSOLE_DRAW_TARGET.1, SAMPLE_COUNT),
        (CONSOLE_DRAW_TARGET.0, CONSOLE_DRAW_TARGET.1, 2),
        (1280, 720, 3),
        (1280, 720, 16),
        (16385, 720, 1),
    ] {
        let target = CaptureTarget {
            width,
            height,
            sample_count: samples,
        };
        assert!(
            target.validate().is_err(),
            "{width}x{height} at {samples}x must be refused, not reduced"
        );
        assert!(!target.is_console_draw_target());
    }
}

#[test]
fn readback_rows_are_padded_to_the_copy_alignment() {
    let pitch = |width| {
        CaptureTarget {
            width,
            height: 720,
            sample_count: 1,
        }
        .readback_row_pitch()
    };
    assert_eq!(pitch(1280), 5120);
    assert_eq!(pitch(1000), 4096);
    assert_eq!(pitch(65), 512);
}

#[test]
fn light_filter_events_split_spans_before_their_draw_and_wait_at_span_ends() {
    use super::{LightEffect, light_flush, light_segments};
    let mut events = vec![(4, LightEffect::Prepare), (9, LightEffect::Prepare)];
    // A span ending exactly at an event leaves it for the next span.
    let first = light_segments(&mut events, 0..4);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].0, 0..4);
    assert!(first[0].1.is_empty());
    // The next span draws it before draw 4, then splits again at 9.
    let second = light_segments(&mut events, 4..12);
    assert_eq!(
        second
            .iter()
            .map(|(range, before)| (range.clone(), before.len()))
            .collect::<Vec<_>>(),
        vec![(4..9, 1), (9..12, 1)]
    );
    assert!(events.is_empty());
    let mut late = vec![(20, LightEffect::Prepare)];
    assert!(light_flush(&mut late, 19).is_empty());
    assert_eq!(light_flush(&mut late, usize::MAX).len(), 1);
}

/// A glare prepare joins the span after it only when it is the last effect
/// before that span and the span draws something.
#[test]
fn only_a_trailing_prepare_before_a_drawing_span_joins_it() {
    use super::{LightEffect, take_trailing_prepare};
    let mut before = vec![LightEffect::DepthOfField, LightEffect::Prepare];
    assert!(take_trailing_prepare(&mut before, &(4..9)));
    assert!(matches!(before.as_slice(), [LightEffect::DepthOfField]));
    let mut before = vec![LightEffect::Prepare, LightEffect::LensFlares];
    assert!(!take_trailing_prepare(&mut before, &(4..9)));
    assert_eq!(before.len(), 2);
    let mut before = vec![LightEffect::Prepare];
    assert!(!take_trailing_prepare(&mut before, &(9..9)));
    assert_eq!(before.len(), 1);
}

/// Both alpha clears that open a scene span draw in a pass with the scene's
/// depth attachment, at every sample count, and change only alpha.
#[test]
fn span_alpha_clears_draw_in_a_scene_pass_and_keep_the_colour()
-> Result<(), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    for samples in [4, 1] {
        let flare = crate::light_flare_pass::LightFlarePass::new(
            &device,
            &crate::scene_feedback::layout(&device, samples),
            samples,
        );
        let shadow = crate::shadow_resolve::ShadowResolve::new(&device, samples);
        let draws: [(&dyn Fn(&mut wgpu::RenderPass<'_>), u8); 2] = [
            (&|pass| shadow.clear_alpha128(pass), 128),
            (&|pass| flare.draw_prepare_in_scene(pass), 0),
        ];
        for (draw, alpha) in draws {
            let size = wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            };
            let texture = |format, samples, usage| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size,
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
            };
            let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
            let colour = texture(
                wgpu::TextureFormat::Rgba8Unorm,
                samples,
                attachment | wgpu::TextureUsages::COPY_SRC,
            );
            let resolved = texture(
                wgpu::TextureFormat::Rgba8Unorm,
                1,
                attachment | wgpu::TextureUsages::COPY_SRC,
            );
            let depth = texture(crate::scene_pass::DEPTH_FORMAT, samples, attachment);
            let colour_view = colour.create_view(&Default::default());
            let resolved_view = resolved.create_view(&Default::default());
            let depth_view = depth.create_view(&Default::default());
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &colour_view,
                        depth_slice: None,
                        resolve_target: (samples > 1).then_some(&resolved_view),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 102.0 / 255.0,
                                g: 153.0 / 255.0,
                                b: 204.0 / 255.0,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    // An ordinary span's pass: depth loaded and stored, stencil
                    // read only.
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
                draw(&mut pass);
            }
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 256 * 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                if samples > 1 { &resolved } else { &colour }.as_image_copy(),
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
            for row in 0..4 {
                for pixel in bytes[row * 256..row * 256 + 16].chunks_exact(4) {
                    assert_eq!(pixel, [102, 153, 204, alpha], "{samples}x");
                }
            }
        }
    }
    Ok(())
}

/// Fit to window's base: a window nearer 4:3 composes in
/// 4:3 and one nearer 16:9 in 16:9. A narrow band at their geometric mean
/// (about 1.54:1) keeps the current base while a window is dragged across.
#[test]
fn fit_picks_the_base_the_window_suits() {
    use lycoris_render::view::DisplayMode::{FourThree, SixteenNine};
    // The reported 1105x796 window, 4:3 itself and a portrait phone.
    assert_eq!(super::fit_base_for(1105.0 / 796.0, None), FourThree);
    assert_eq!(super::fit_base_for(4.0 / 3.0, None), FourThree);
    assert_eq!(super::fit_base_for(9.0 / 16.0, None), FourThree);
    assert_eq!(super::fit_base_for(16.0 / 9.0, None), SixteenNine);
    assert_eq!(super::fit_base_for(2560.0 / 1080.0, None), SixteenNine);
    let line = (4.0f32 / 3.0 * 16.0 / 9.0).sqrt();
    assert_eq!(super::fit_base_for(line * 1.01, Some(FourThree)), FourThree);
    assert_eq!(
        super::fit_base_for(line * 0.99, Some(SixteenNine)),
        SixteenNine
    );
    assert_eq!(
        super::fit_base_for(line * 1.02, Some(FourThree)),
        SixteenNine
    );
    assert_eq!(
        super::fit_base_for(line * 0.98, Some(SixteenNine)),
        FourThree
    );
}

/// The picture keeps the window's shape around either base; an exact 4:3
/// window is the picture 4:3 mode draws.
#[test]
fn fit_picture_size_follows_the_window_around_either_base() {
    use lycoris_render::view::DisplayMode::{FourThree, SixteenNine};
    assert_eq!(
        super::fit_picture_size(1080, 4.0 / 3.0, FourThree),
        [1440, 1080]
    );
    assert_eq!(
        super::fit_picture_size(1080, 16.0 / 9.0, SixteenNine),
        [1920, 1080]
    );
    assert_eq!(
        super::fit_picture_size(796, 1105.0 / 796.0, FourThree),
        [1105, 796]
    );
    // Capped at twice the composed frame: a 4:1 window around 4:3 shows 8:3.
    assert_eq!(super::fit_picture_size(900, 4.0, FourThree), [2400, 900]);
}
