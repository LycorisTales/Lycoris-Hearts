// Savestate readings quoted digit for digit (f32 words).
#![allow(clippy::excessive_precision)]
use super::*;
use lycoris_engine::depth_of_field::FocusDepthState;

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
        layer_base_3d4: 1,
        shift_3d8: 3,
        mode_3d9: 1,
        depth_3cc: 0.0,
        depth_3d0: 15_728_639.0,
    }
}

/// The resolved frame parameters must be the live filter's own: the focus
/// plane's scaled depth, the behind layer's `128/128, r 0.93612, alpha 72`
/// and the outer front layer's `64/128, r 2.69963`.
#[test]
fn fade_in_frame_focus_matches_the_savestate() {
    let clip = perspective(38.4, 16_770_000.0);
    let Some(focus) = FrameFocus::resolve(&fade_in_state(), 576.0, &clip) else {
        panic!("the fade-in camera has depth of field on");
    };
    assert!((focus.focal - 3.733_333_3).abs() < 1e-5);
    // Scaled focus 18.98306 and focus index 151.8645.
    assert!(
        (focus.plan.focus_scaled - 18.983_06).abs() < 5e-3,
        "focus scaled {}",
        focus.plan.focus_scaled
    );
    assert!(
        (focus.plan.focus_index - 151.864_5).abs() < 5e-2,
        "focus index {}",
        focus.plan.focus_index
    );
    let Some(behind) = focus.plan.behind.as_ref() else {
        panic!("the behind layer is on");
    };
    assert_eq!(behind.blur.scale, 128);
    assert_eq!(behind.blur.alpha, 72);
    assert!((behind.blur.radius - 0.936_12).abs() < 1e-3);
    let Some(outer) = focus.plan.front_outer.as_ref() else {
        panic!("the outer front layer is on");
    };
    assert_eq!(outer.blur.scale, 64, "outer front blur scale");
    assert!(
        (outer.blur.radius - 2.699_63).abs() < 1e-2,
        "outer front blur radius {}",
        outer.blur.radius
    );
    // The frame's blur is the near side's, not the far side's.
    assert!(focus.plan.peak_radius() > 5.0 * behind.radius);
}
