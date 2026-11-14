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
        layer_base_3d4: 1,
        shift_3d8: 3,
        mode_3d9: 1,
        depth_3cc: 0.0,
        depth_3d0: 15_728_639.0,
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
/// radius the layer palette saturates to, scaled by the disc factor.
/// The near side ramps by the strength up to its cap; past the focus
/// tolerance the far side blurs at the behind layer's whole radius, as the
/// game's behind layer does before its opacity fades it in.
#[test]
fn each_side_stops_at_the_plan_s_cap() {
    let focus = fade_in(576.0);
    let scale = pixels_per_unit(576.0);
    let far = coc_pixels(&focus, 576.0, 1.0e7);
    let near = coc_pixels(&focus, 576.0, 40.0);
    let (far_cap, near_cap) = side_caps(&focus);
    assert!(
        (far - far_cap * scale).abs() < 1e-3,
        "far {far} against the layer's {}",
        far_cap * scale
    );
    // Just behind the focus, inside the tolerance, nothing blurs.
    assert_eq!(
        coc_pixels(&focus, 576.0, focus.focus_distance * 1.0001),
        0.0
    );
    let tolerance = tolerance_pixels(&focus, 576.0, FOCUS_TOLERANCE_CONSOLE_PIXELS);
    let expected_near = ((near_cap * scale - tolerance) * STRENGTH).min(near_cap * scale);
    assert!((near + expected_near).abs() < 1e-3, "near {near}");
    // The fixture's plan: behind radius 0.672, near radius 5.399.
    assert!((far_cap - 0.672_245_6).abs() < 1e-3, "far cap {far_cap}");
    assert!((near_cap - 5.399_26).abs() < 5e-3, "near cap {near_cap}");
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

/// The far blur shows by the game layer's own opacity: not at all under
/// the palette's alpha floor, and at most the layer's alpha, which the
/// fixture's 0.672 radius (under 1.2) holds at r / 1.2.
#[test]
fn the_far_blur_shows_by_the_layer_opacity() {
    let focus = fade_in(1280.0);
    let layer = focus
        .plan
        .behind
        .as_ref()
        .expect("the fixture blurs behind");
    let ceiling = f32::from(layer.blur.alpha) / 128.0;
    assert!(ceiling < 1.0, "layer alpha {ceiling}");
    assert_eq!(far_opacity(&focus, focus.focus_distance * 1.001), 0.0);
    let far = far_opacity(&focus, 1.0e7);
    assert!((far - ceiling).abs() < 1e-6, "far {far} against {ceiling}");
}

// ---------------------------------------------------------------- GPU probes

#[test]
fn taps_under_shown_black_bars_lie_outside_the_picture() {
    let mut focus = fade_in(1280.0);
    let rect = |height| [0, 0, 1280, height];
    assert_eq!(
        bar_rows(&focus, rect(720), 360, 2),
        [0.0, 0.0, 360.0, 360.0]
    );
    // 52 of the 416 native rows are 90 of 720, 45 working rows at half
    // and 22.5 at a quarter.
    focus.covered_rows = 52.0;
    assert_eq!(
        bar_rows(&focus, rect(720), 360, 2),
        [0.0, 45.0, 315.0, 360.0]
    );
    assert_eq!(
        bar_rows(&focus, rect(1440), 360, 4),
        [0.0, 45.0, 315.0, 360.0]
    );
    assert_eq!(
        bar_rows(&focus, rect(720), 180, 4),
        [0.0, 22.5, 157.5, 180.0]
    );
}

/// Fit to window: a Hor+ canvas blurs by its composed frame's width, and a
/// Vert+ canvas's bars are as tall as the composed frame's.
#[test]
fn fit_to_window_measures_against_the_composed_frame() {
    let mut focus = fade_in(1280.0);
    focus.composed = Some([320, 0, 1280, 720]);
    let wide = lens(&focus, [0, 0, 1920, 720], (960, 360), (60, 23), 1, 2);
    assert_eq!(wide.coc[0], pixels_per_unit(1280.0));
    focus.composed = Some([0, 90, 960, 540]);
    let tall = [0, 0, 960, 720];
    assert_eq!(bar_rows(&focus, tall, 360, 2), [0.0, 0.0, 360.0, 360.0]);
}

/// A 4:3 canvas around a 960x540 16:9 frame: 52 of 416 rows
/// are 67.5 of 540, 33.75 working rows. The bars sit at the window's top and
/// bottom, so the 90 rows the canvas adds above and below the frame are
/// picture the gather reaches; kept framed, the bars move in to the frame's
/// edges and the rows beyond them are picture still.
#[test]
fn a_taller_canvas_covers_only_the_bars_own_rows() {
    let mut focus = fade_in(1280.0);
    focus.composed = Some([0, 90, 960, 540]);
    focus.covered_rows = 52.0;
    let tall = [0, 0, 960, 720];
    assert_eq!(bar_rows(&focus, tall, 360, 2), [0.0, 33.75, 326.25, 360.0]);
    focus.bars_framed = true;
    assert_eq!(bar_rows(&focus, tall, 360, 2), [45.0, 78.75, 281.25, 315.0]);
    // Without a canvas the frame is the picture, framed or not.
    focus.composed = None;
    assert_eq!(
        bar_rows(&focus, [0, 0, 1280, 720], 360, 2),
        [0.0, 45.0, 315.0, 360.0]
    );
}

#[test]
fn the_gather_drops_to_a_quarter_resolution_from_1440p() {
    for (height, scale) in [(448, 2), (720, 2), (1080, 2), (1440, 4), (2160, 4)] {
        assert_eq!(work_scale(height), scale, "{height} lines");
    }
}

#[test]
fn every_shader_variant_validates_and_translates_to_metal() {
    use egui_wgpu::wgpu::naga;
    for depth in ["texture_depth_2d", "texture_depth_multisampled_2d"] {
        for scale in [2, 4] {
            let source = include_str!("../../../src/dof_enhanced.wgsl")
                .replace("DEPTH_TEXTURE_TYPE", depth)
                .replace("WORK_SCALE", &scale.to_string());
            let module = naga::front::wgsl::parse_str(&source)
                .unwrap_or_else(|error| panic!("{}", error.emit_to_string("dof_enhanced.wgsl")));
            let info = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap_or_else(|error| panic!("{depth} x{scale}: {error:?}"));
            naga::back::msl::write_string(
                &module,
                &info,
                &naga::back::msl::Options::default(),
                &naga::back::msl::PipelineOptions::default(),
            )
            .unwrap_or_else(|error| panic!("{depth} x{scale} to Metal: {error:?}"));
        }
    }
}

fn gpu() -> Result<(wgpu::Device, wgpu::Queue), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    Ok(pollster::block_on(
        adapter.request_device(&Default::default()),
    )?)
}

fn view(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    (width, height): (u32, u32),
    samples: u32,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("dof fixture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

/// A new size keeps the compiled programs while it keeps their working
/// scale, and one across 1440 lines builds its own.
#[test]
fn a_resize_keeps_the_programs_while_the_working_scale_holds()
-> Result<(), Box<dyn std::error::Error>> {
    let (device, _queue) = gpu()?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let colour = view(&device, format, (8, 8), 1);
    let depth = view(&device, wgpu::TextureFormat::Depth32Float, (8, 8), 1);
    let pass = EnhancedPass::new(&device, format, 1280, 720, 1, &colour, &depth);
    let narrower = pass.resized(&device, 1152, 720, &colour, &depth);
    assert!(Arc::ptr_eq(&pass.programs, &narrower.programs));
    assert_eq!(narrower.half, (576, 360));
    let taller = pass.resized(&device, 2560, 1440, &colour, &depth);
    assert!(!Arc::ptr_eq(&pass.programs, &taller.programs));
    assert_eq!((taller.programs.scale, taller.half), (4, (640, 360)));
    Ok(())
}

/// Every pass of a frame, a multisampled continuation included, is accepted
/// as built and encoded.
#[test]
fn a_frame_encodes_without_validation_errors() -> Result<(), Box<dyn std::error::Error>> {
    let (device, queue) = gpu()?;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let focus = fade_in(64.0);
    for samples in [1, 4] {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let size = (64, 48);
        let colour = view(&device, format, size, 1);
        let depth = view(&device, wgpu::TextureFormat::Depth32Float, size, samples);
        let composite = view(&device, format, size, 1);
        let continuation = (samples > 1).then(|| view(&device, format, size, samples));
        let pass = EnhancedPass::new(&device, format, size.0, size.1, samples, &colour, &depth);
        let mut encoder = device.create_command_encoder(&Default::default());
        for rect in [[0, 0, 64, 48], [0, 6, 64, 36]] {
            pass.encode(
                &queue,
                &mut encoder,
                rect,
                &focus,
                continuation.as_ref().unwrap_or(&composite),
                continuation.as_ref().map(|_| &composite),
            );
        }
        queue.submit([encoder.finish()]);
        if let Some(error) = pollster::block_on(scope.pop()) {
            panic!("{samples} samples: {error}");
        }
    }
    Ok(())
}
