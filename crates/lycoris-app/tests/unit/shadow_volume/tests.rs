use super::*;

#[test]
fn wholly_clipped_volumes_have_empty_scissors_but_crossing_boxes_stay() {
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    for center in [
        [2.0, 0.0, 0.5],
        [-2.0, 0.0, 0.5],
        [0.0, 2.0, 0.5],
        [0.0, -2.0, 0.5],
        [0.0, 0.0, -2.0],
        [0.0, 0.0, 2.0],
    ] {
        let points = [
            center,
            [center[0] + 0.1, center[1], center[2]],
            [center[0], center[1] + 0.1, center[2]],
        ];
        assert!(outside_clip_volume(&points, &identity), "{center:?}");
        assert_eq!(ndc_bounds(&points, &identity), Some([0.0; 4]));
        assert_eq!(scissor_rect([0.0; 4], 1280, 720), Some([640, 360, 0, 0]));
    }
    let crossing = [[0.0, 0.0, 0.5], [2.0, 0.0, 0.5], [0.0, 2.0, 0.5]];
    assert!(!outside_clip_volume(&crossing, &identity));
    let mut behind = identity;
    behind[3][3] = -1.0;
    assert!(outside_clip_volume(
        &[[-10.0, -10.0, 0.0], [10.0, 10.0, 0.0]],
        &behind
    ));
    // A near-W crossing still takes the old whole-target fallback.
    let mut perspective = identity;
    perspective[3] = [0.0, 0.0, 1.0, 0.0];
    let straddling = [[-0.25, -0.25, -1.0], [0.25, -0.25, 1.0], [0.0, 0.25, 1.0]];
    assert!(!outside_clip_volume(&straddling, &perspective));
    assert_eq!(ndc_bounds(&straddling, &perspective), None);
}

#[test]
fn clip_rejection_keeps_arithmetic_uncertainty_and_nonfinite_inputs() {
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let edge = f32::from_bits(1.0f32.to_bits() + 1);
    assert!(
        !outside_clip_volume(&[[edge, 0.0, 0.5]; 3], &identity),
        "a one-ulp separation is inside the arithmetic margin"
    );
    assert!(!outside_clip_volume(&[[f32::NAN, 0.0, 0.5]; 3], &identity));
    let mut overflow = identity;
    overflow[0][0] = f32::MAX;
    assert!(!outside_clip_volume(&[[2.0, 0.0, 0.5]; 3], &overflow));
    let mut cancellation = identity;
    cancellation[0] = [1.0e10, 0.0, 0.0, -1.0e10];
    assert!(!outside_clip_volume(&[[1.0, 0.0, 0.5]; 3], &cancellation));
}

/// A vertex behind the camera has no projected rectangle, so the counter
/// pass covers the whole target instead of a wrong one.
#[test]
fn projection_bounds_keep_uncertain_w_and_reject_wholly_behind() {
    let orthographic = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    assert_eq!(
        ndc_bounds(&[[-0.5, -0.25, 0.], [0.5, 0.75, 0.]], &orthographic),
        Some([-0.5, -0.25, 0.5, 0.75])
    );
    // Clipped to the target, never extrapolated past it.
    assert_eq!(
        ndc_bounds(&[[-4., -4., 0.], [4., 4., 0.]], &orthographic),
        Some([-1., -1., 1., 1.])
    );
    let perspective = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 1., 0.],
    ];
    assert_eq!(ndc_bounds(&[[0., 0., -1.]], &perspective), Some([0.0; 4]));
    assert_eq!(ndc_bounds(&[[0., 0., 0.]], &perspective), None);
    assert_eq!(
        ndc_bounds(&[[0.5, 0.5, 1.]], &perspective),
        Some([0.5, 0.5, 0.5, 0.5])
    );
}

/// A volume that straddles the near plane is bounded by what survives it.
///
/// `z_clip = z - 0.5` and `w = z`, the shape a real projection has: the near
/// plane is at `z = 0.5`, where `w` is still positive. The triangle runs
/// from `z = -0.2`, behind the eye, to `z = 2.0` in front of it, so a
/// straight projection of its own vertices is undefined; the extent must not
/// fall back to the whole target. What the rasteriser actually draws is the
/// part beyond the near plane, and the extent has to contain exactly that.
#[test]
fn a_volume_straddling_the_near_plane_is_bounded_by_what_survives_it() {
    let projection = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., -0.5],
        [0., 0., 1., 0.],
    ];
    let straddling = [[0.02, 0.02, -0.2], [0.6, 0.0, 2.0], [0.0, 0.6, 2.0]];
    let Some(bounds) = ndc_bounds(&straddling, &projection) else {
        panic!("a near-plane-crossing volume must get a near-clipped extent, not the target")
    };
    // The two clipped edge points land on `z = 0.5`, projecting to
    // (0.40909, 0.02727) and (0.02727, 0.40909); the two unclipped vertices
    // project to (0.3, 0) and (0, 0.3).
    for (value, expected) in bounds.iter().zip([0.0, 0.0, 0.409_09, 0.409_09]) {
        assert!(
            (value - expected).abs() < 1e-4,
            "the extent must be the near-clipped one, not the whole target: {bounds:?}"
        );
    }
    // Wholly behind the near plane is wholly undrawn.
    let behind = [[0.02, 0.02, 0.1], [0.06, 0.0, 0.2], [0.0, 0.06, 0.3]];
    assert_eq!(ndc_bounds(&behind, &projection), Some([0.0; 4]));
    // Not a triangle list: the whole target, because there is nothing to
    // clip edge by edge and a wrong rectangle would drop coverage.
    assert_eq!(
        ndc_bounds(&[[0.02, 0.02, -0.2], [0.6, 0.0, 2.0]], &projection),
        None
    );
    // The measurement switch's reading is the old one.
    assert!(
        !crate::shadow_pass::probe().legacy_bounds,
        "these tests run with LYCORIS_SHADOW_PROBE unset"
    );
}
