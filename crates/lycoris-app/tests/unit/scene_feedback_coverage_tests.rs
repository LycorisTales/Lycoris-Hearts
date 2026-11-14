//! Coverage independence is geometric; neither an actor nor an alpha value
//! can admit a primitive to a shared framebuffer snapshot.
use super::*;

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];
const FRAME: PassViewport = PassViewport {
    target: [128, 128],
    viewport: [8, 8, 112, 112],
};

fn coverage(points: [[f32; 3]; 3]) -> TriangleCoverage {
    triangle_coverage(&[0, 1, 2], &points, &IDENTITY, FRAME).expect("finite triangle")
}

fn rectangle() -> (TriangleCoverage, TriangleCoverage) {
    (
        coverage([[-0.5, -0.5, 0.5], [0.5, -0.5, 0.5], [-0.5, 0.5, 0.5]]),
        coverage([[0.5, -0.5, 0.5], [0.5, 0.5, 0.5], [-0.5, 0.5, 0.5]]),
    )
}

#[test]
fn feedback_layers_preserve_all_dependencies_across_windows_and_unknowns() -> io::Result<()> {
    let footprints: Vec<Option<u8>> = (0..193)
        .map(|i| {
            if i == 70 {
                None
            } else {
                Some(((i * 37 + i / 7) % 16) as u8)
            }
        })
        .collect();
    let (layers, stats) = layer_disjoint_footprints(
        0,
        3 * footprints.len() as u32,
        |i| footprints[(i / 3) as usize],
        |bits| bits == 0,
        |a, b| a & b != 0,
    )?;
    let mut assigned = vec![None; footprints.len()];
    for (layer, ranges) in layers.iter().enumerate() {
        for index in ranges.iter().flat_map(|range| range.clone().step_by(3)) {
            assert!(assigned[(index / 3) as usize].replace(layer).is_none());
        }
    }
    for (i, &left) in footprints.iter().enumerate() {
        assert_eq!(assigned[i].is_none(), left == Some(0));
        for j in i + 1..footprints.len() {
            let right = footprints[j];
            if left == Some(0) || right == Some(0) {
                continue;
            }
            if left.zip(right).is_none_or(|(a, b)| a & b != 0) {
                assert!(
                    assigned[i].unwrap() < assigned[j].unwrap(),
                    "dependency {i} -> {j}"
                );
            }
        }
    }
    assert_eq!(stats.uncertain_triangles, 1);
    assert!(layer_disjoint_footprints(0, 2, |_| Some(1), |_| false, |_, _| false).is_err());
    assert!(
        layer_disjoint_footprints(u32::MAX - 1, 3, |_| Some(1), |_| false, |_, _| false).is_err()
    );
    Ok(())
}

#[test]
fn shared_edge_proof_refuses_near_matches_degeneracy_and_clipping() {
    let (left, _) = rectangle();
    let almost = coverage([
        [0.5 + f32::EPSILON, -0.5, 0.5],
        [0.5, 0.5, 0.5],
        [-0.5, 0.5, 0.5],
    ]);
    assert!(
        left.overlaps(almost),
        "both endpoints must be bit-identical"
    );
    let collapsed = coverage([[0.5, -0.5, 0.5], [0.0, 0.0, 0.5], [-0.5, 0.5, 0.5]]);
    assert!(
        left.overlaps(collapsed),
        "raster guard includes degenerate tip"
    );
    // Past the viewport's side, inside the guard band, a corner keeps its
    // position and the shared edge still separates the two.
    let beside = coverage([[0.5, -0.5, 0.5], [1.1, 0.5, 0.5], [-0.5, 0.5, 0.5]]);
    assert!(beside.corners.is_some());
    assert!(
        !left.overlaps(beside),
        "a corner past the viewport's side keeps the shared-edge proof"
    );
    for clipped in [
        [[0.5, -0.5, 0.5], [200.0, 0.5, 0.5], [-0.5, 0.5, 0.5]],
        [[0.5, -0.5, 0.5], [0.5, 0.5, 0.0], [-0.5, 0.5, 0.5]],
        [[0.5, -0.5, 0.5], [0.5, 0.5, 1.0], [-0.5, 0.5, 0.5]],
    ] {
        let clipped = coverage(clipped);
        assert!(clipped.corners.is_none());
        assert!(
            left.overlaps(clipped),
            "clip plane retains the bounds-only fallback"
        );
    }
}

#[test]
fn homogeneous_clip_planes_prove_empty_coverage_without_dividing_by_w() {
    let points = [[-0.5, -0.5, 0.5], [0.5, -0.5, 0.5], [-0.5, 0.5, 0.5]];
    for (axis, translation) in [
        (0, -3.0),
        (0, 3.0),
        (1, -3.0),
        (1, 3.0),
        (2, -3.0),
        (2, 3.0),
        (3, -1.0),
    ] {
        let mut clip = IDENTITY;
        clip[axis][3] = translation;
        assert!(
            triangle_coverage(&[0, 1, 2], &points, &clip, FRAME)
                .unwrap()
                .is_empty()
        );
    }
    let mut mixed = IDENTITY;
    mixed[3] = [1.0, 0.0, 0.0, 0.0];
    assert!(
        triangle_coverage(&[0, 1, 2], &points, &mixed, FRAME).is_none(),
        "a crossing needs the conservative fallback"
    );
    assert!(!coverage(points).is_empty());
    let invalid = [[f32::NAN, 0.0, 0.5]; 3];
    assert!(triangle_coverage(&[0, 1, 2], &invalid, &IDENTITY, FRAME).is_none());
}

fn boxed_coverage(minimum: [f64; 2], maximum: [f64; 2]) -> TriangleCoverage {
    TriangleCoverage {
        bounds: PixelBounds { minimum, maximum },
        corners: None,
        projection_rows: IDENTITY.map(|row| row.map(f32::to_bits)),
        projection_viewport: FRAME.viewport,
        source_rows: [[0; 4]; 4],
    }
}

#[test]
fn feedback_tiles_grow_with_the_target_so_screen_wide_triangles_share_a_layer() -> io::Result<()> {
    assert_eq!(feedback_tile_pixels([1280, 720]), 64.0);
    assert_eq!(feedback_tile_pixels([1920, 1080]), 128.0);
    assert_eq!(feedback_tile_pixels([3840, 2160]), 256.0);
    // The upper and lower halves of a 2160-line picture do not overlap: one
    // layer, where 64-pixel tiles made each a barrier with its own layer.
    let halves = [
        boxed_coverage([0.0, 0.0], [3840.0, 1080.0]),
        boxed_coverage([0.0, 1080.0], [3840.0, 2160.0]),
    ];
    let tile = feedback_tile_pixels([3840, 2160]);
    let (layers, _) =
        layer_spatial_feedback_footprints(0, 6, tile, |i| Some(halves[(i / 3) as usize]))?;
    assert_eq!(layers.len(), 1);
    let (layers, _) = layer_spatial_feedback_footprints(0, 6, FEEDBACK_TILE_PIXELS, |i| {
        Some(halves[(i / 3) as usize])
    })?;
    assert_eq!(layers.len(), 2);
    Ok(())
}

fn assert_spatial_dependencies(footprints: &[Option<TriangleCoverage>]) -> io::Result<()> {
    let (layers, _) = layer_spatial_feedback_footprints(
        12,
        3 * footprints.len() as u32,
        FEEDBACK_TILE_PIXELS,
        |i| footprints[((i - 12) / 3) as usize],
    )?;
    let mut assigned = vec![None; footprints.len()];
    for (layer, ranges) in layers.iter().enumerate() {
        for index in ranges.iter().flat_map(|range| range.clone().step_by(3)) {
            let index = ((index - 12) / 3) as usize;
            assert!(
                assigned[index].replace(layer).is_none(),
                "duplicate {index}"
            );
        }
    }
    for (i, &left) in footprints.iter().enumerate() {
        assert_eq!(
            assigned[i].is_none(),
            left.is_some_and(TriangleCoverage::is_empty)
        );
        for (j, &right) in footprints.iter().enumerate().skip(i + 1) {
            if left.is_some_and(TriangleCoverage::is_empty)
                || right.is_some_and(TriangleCoverage::is_empty)
            {
                continue;
            }
            if left.zip(right).is_none_or(|(a, b)| a.overlaps(b)) {
                assert!(
                    assigned[i].unwrap() < assigned[j].unwrap(),
                    "dependency {i} -> {j}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn spatial_feedback_matches_all_pair_dependencies_on_adversarial_rectangles() -> io::Result<()> {
    let mut state = 0x419a_0195u32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    let footprints: Vec<_> = (0..1025)
        .map(|i| {
            let x = f64::from(next() % 1280);
            let y = f64::from(next() % 720);
            let width = f64::from(next() % 258);
            let height = f64::from(next() % 130);
            if i % 193 == 0 {
                None
            } else {
                Some(boxed_coverage([x, y], [x + width, y + height]))
            }
        })
        .collect();
    assert_spatial_dependencies(&footprints)
}

#[test]
fn shared_world_endpoints_under_different_cameras_cannot_prove_a_shared_raster_edge() {
    let a = [-0.5, 0.0, 0.5];
    let b = [0.5, 0.0, 0.5];
    let left = triangle_coverage(&[0, 1, 2], &[a, b, [-0.5, -0.5, 0.5]], &IDENTITY, FRAME).unwrap();
    let mut shifted = IDENTITY;
    shifted[1][3] = -0.25;
    let right = triangle_coverage(&[0, 1, 2], &[a, b, [-0.5, 0.5, 0.5]], &shifted, FRAME).unwrap();
    assert!(left.bounds.overlaps(right.bounds));
    assert!(!left.has_disjoint_shared_edge(right));
    assert!(!left.has_separating_edge(right));
    assert!(left.overlaps(right));
    let mut changed_viewport = FRAME;
    changed_viewport.viewport[1] += 14;
    let right_viewport = triangle_coverage(
        &[0, 1, 2],
        &[a, b, [-0.5, 0.5, 0.5]],
        &IDENTITY,
        changed_viewport,
    )
    .unwrap();
    assert!(!left.has_disjoint_shared_edge(right_viewport));
    assert!(left.overlaps(right_viewport));
}
