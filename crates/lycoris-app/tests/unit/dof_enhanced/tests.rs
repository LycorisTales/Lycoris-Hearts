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

#[test]
fn a_camera_without_front_layers_casts_no_near_blur() {
    let mut state = fade_in_state();
    state.front = false;
    let focus = FrameFocus::resolve(&state, 576.0, &perspective(38.4, 16_770_000.0))
        .expect("the far side is still on");
    assert_eq!(side_caps(&focus).1, 0.0);
    assert_eq!(coc_pixels(&focus, 576.0, 40.0), 0.0);
}

// ---------------------------------------------------------------- GPU probes
