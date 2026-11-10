use super::*;
use crate::world::auto_focus::{
    ScreenProjection, focus_blocks, gs_depth, request_depth, screen_depth_terms,
};

const DRAW: [i32; 2] = [576, 416];

/// A camera at the origin looking down +z with the retail depth words.
fn projection() -> ScreenProjection {
    let (near, far) = (10.0, 100_000.0);
    let terms = screen_depth_terms(
        near,
        far,
        crate::depth_of_field::Z_AT_FAR_3CC,
        crate::depth_of_field::Z_AT_NEAR_3D0,
    )
    .unwrap_or((0.0, 1.0));
    ScreenProjection {
        eye: [0.0, 0.0, 0.0],
        axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        centre: [2048.0, 2048.0],
        scale: [500.0, 500.0],
        near,
        far,
        terms,
    }
}

/// One camera-facing sprite at `z` covering the centre block, as the query
/// builds it when the engine writes depth.
fn sprite_surface(z: f32, alpha: f32, masked: bool) -> Surface {
    let projection = projection();
    let blocks = focus_blocks(&projection, DRAW, 1);
    let mut surface = Surface::default();
    if !masked {
        let corners = sprite_corners(
            [0.0, 0.0, z],
            [0.0, 1.0, 1.0],
            [
                [-100.0, -100.0],
                [100.0, -100.0],
                [-100.0, 100.0],
                [100.0, 100.0],
            ],
            projection.axes[0],
            projection.axes[1],
        );
        push_quad(
            corners,
            [[0.0; 2]; 4],
            [alpha; 4],
            None,
            &blocks,
            &mut surface,
        );
    }
    surface
}

#[test]
fn a_depth_writing_particle_in_front_is_hit_and_a_masked_one_is_not() {
    let projection = projection();
    let wall = {
        let corners = sprite_corners(
            [0.0, 0.0, 990.0],
            [0.0, 1.0, 1.0],
            [
                [-1000.0, -1000.0],
                [1000.0, -1000.0],
                [-1000.0, 1000.0],
                [1000.0, 1000.0],
            ],
            projection.axes[0],
            projection.axes[1],
        );
        let mut surface = Surface::default();
        push_quad(
            corners,
            [[0.0; 2]; 4],
            [128.0; 4],
            None,
            &focus_blocks(&projection, DRAW, 1),
            &mut surface,
        );
        surface
    };
    let behind = request_depth(&projection, DRAW, 1, std::slice::from_ref(&wall)).unwrap();
    // Blend index 0 and no element: VU 0x0F.y | VU 0x61.w is 0 (ZMSK 0).
    let writes = !depth_write_masked(None, false, 0);
    assert!(writes);
    let near = request_depth(
        &projection,
        DRAW,
        1,
        &[sprite_surface(480.0, 128.0, !writes), wall.clone()],
    )
    .unwrap();
    assert!(
        near.abs_diff(gs_depth(projection.terms, 480.0)) <= 1,
        "{near}"
    );
    assert!(near > behind);
    // A non-zero blend index sets state +0x2C; an element's +0x0C bytes set
    // packet +0x104: either masks the engine's depth.
    let element = ElementBytes {
        any_pass: true,
        any_of_four: true,
    };
    for masked in [
        depth_write_masked(None, false, 2),
        depth_write_masked(Some(element), false, 0),
    ] {
        assert!(masked);
        let z = request_depth(
            &projection,
            DRAW,
            1,
            &[sprite_surface(480.0, 128.0, masked), wall.clone()],
        );
        assert_eq!(z, Some(behind));
    }
    // An element alpha of 0 fails ATST GREATER 0 and writes no Z.
    let z = request_depth(
        &projection,
        DRAW,
        1,
        &[sprite_surface(480.0, 0.0, false), wall],
    );
    assert_eq!(z, Some(behind));
}

#[test]
fn only_buckets_before_the_store_are_painted_before_it() {
    // IsTransparent 202260..202328.
    assert_eq!(bucket(false, 3, true, 0), 1);
    assert_eq!(bucket(false, 3, true, 1), 5);
    assert_eq!(bucket(false, 3, false, 1), 0);
    assert_eq!(bucket(true, 3, true, 1), 7);
    assert_eq!(bucket(false, 5, true, 1), 8);
    assert_eq!(bucket(false, 3, true, 9), 0);
    assert!(bucket(false, 5, true, 0) >= FIRST_LIST_AFTER_STORE);
}
