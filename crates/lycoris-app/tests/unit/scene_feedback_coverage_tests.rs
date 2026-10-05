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
fn feedback_layers_pack_independent_triangles_across_overlapping_ones() -> io::Result<()> {
    let footprints = [1u8, 1, 2, 3, 4, 2];
    let (layers, stats) = layer_disjoint_footprints(
        12,
        18,
        |i| Some(footprints[((i - 12) / 3) as usize]),
        |bits| bits == 0,
        |a, b| a & b != 0,
    )?;
    assert_eq!(
        layers,
        vec![
            vec![12..15, 18..21, 24..27],
            vec![15..18],
            vec![21..24],
            vec![27..30]
        ]
    );
    assert_eq!(stats.max_group, 3);
    assert_eq!(stats.saved_passes, 2);
    Ok(())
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
fn uploaded_particle_corners_bound_snapshots_and_share_only_disjoint_samples() -> io::Result<()> {
    let points = [
        [-0.5f32, -0.5, 0.5],
        [0.5, -0.5, 0.5],
        [-0.5, 0.5, 0.5],
        [0.5, 0.5, 0.5],
    ];
    let mut bytes = vec![0u8; 4 * VERTEX_STRIDE_BYTES];
    for (vertex, point) in bytes.chunks_exact_mut(VERTEX_STRIDE_BYTES).zip(points) {
        for (axis, value) in point.iter().enumerate() {
            vertex[axis * 4..axis * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    let left = particle_triangle_coverage(&[40, 41, 42], &bytes, 40, &IDENTITY, FRAME).unwrap();
    let right = particle_triangle_coverage(&[41, 42, 43], &bytes, 40, &IDENTITY, FRAME).unwrap();
    assert_eq!(left.bounds, rectangle().0.bounds);
    assert!(!left.overlaps(right));
    assert!(left.overlaps(left));
    let (ranges, _) = group_disjoint_footprints(
        0,
        12,
        |i| Some(if i % 6 == 0 { left } else { right }),
        TriangleCoverage::is_empty,
        TriangleCoverage::overlaps,
    )?;
    assert_eq!(ranges, [0..6, 6..12]);
    assert!(particle_triangle_coverage(&[39, 40, 41], &bytes, 40, &IDENTITY, FRAME).is_none());
    assert!(particle_triangle_coverage(&[40, 41, 44], &bytes, 40, &IDENTITY, FRAME).is_none());
    bytes[24..28].copy_from_slice(&128u32.to_le_bytes());
    assert!(particle_triangle_coverage(&[40, 41, 42], &bytes, 40, &IDENTITY, FRAME).is_none());
    Ok(())
}

#[test]
fn shared_edge_merges_duplicate_vertices_without_merging_overlap() -> io::Result<()> {
    let (left, right) = rectangle();
    assert!(left.bounds.overlaps(right.bounds));
    assert!(
        !left.overlaps(right),
        "shared-edge sample belongs to one side"
    );
    assert!(!right.overlaps(left));
    let (ranges, stats) = group_disjoint_footprints(
        12,
        12,
        |index| Some(if (index - 12) % 6 == 0 { left } else { right }),
        TriangleCoverage::is_empty,
        TriangleCoverage::overlaps,
    )?;
    assert_eq!(ranges, [12..18, 18..24]);
    assert_eq!(stats.saved_passes, 2);
    assert!(left.overlaps(left), "same primitive must capture again");
    let folded = coverage([[0.5, -0.5, 0.5], [-0.5, 0.5, 0.5], [-0.4, -0.4, 0.5]]);
    assert!(
        left.overlaps(folded),
        "matching edge on the same side overlaps"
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
    for clipped in [
        [[0.5, -0.5, 0.5], [1.1, 0.5, 0.5], [-0.5, 0.5, 0.5]],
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
fn shared_edge_orientation_is_stable_with_perspective_and_viewport_offset() {
    let points = [
        [-0.5, -0.5, 0.5],
        [0.5, -0.5, 0.5],
        [-0.5, 0.5, 0.5],
        [0.5, 0.5, 0.5],
    ];
    let clip = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 0.5, 0.2],
        [0.25, 0.125, 0.0, 1.0],
    ];
    let left = triangle_coverage(&[0, 1, 2], &points, &clip, FRAME).expect("left triangle");
    let right = triangle_coverage(&[2, 3, 1], &points, &clip, FRAME).expect("right triangle");
    assert!(!left.overlaps(right));
}

#[test]
fn separating_edges_reject_only_proven_gaps_between_diagonal_triangles() {
    let left = coverage([[-0.8, -0.8, 0.5], [0.6, -0.8, 0.5], [-0.8, 0.6, 0.5]]);
    let right = coverage([[0.8, 0.8, 0.5], [0.8, -0.6, 0.5], [-0.6, 0.8, 0.5]]);
    assert!(left.bounds.overlaps(right.bounds));
    assert!(!left.has_disjoint_shared_edge(right));
    assert!(!left.overlaps(right));
    assert!(!right.overlaps(left));
    let crossing = coverage([[0.8, 0.8, 0.5], [0.8, -0.9, 0.5], [-0.9, 0.8, 0.5]]);
    assert!(left.overlaps(crossing));
    assert!(crossing.overlaps(left));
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

#[test]
fn feedback_culling_uses_the_pipeline_winding_and_keeps_uncertain_edges() {
    let front = coverage([[-0.5, -0.5, 0.5], [0.5, -0.5, 0.5], [-0.5, 0.5, 0.5]]);
    let back = coverage([[-0.5, -0.5, 0.5], [-0.5, 0.5, 0.5], [0.5, -0.5, 0.5]]);
    assert!(!front.with_cull(Cull::Back, wgpu::FrontFace::Ccw).is_empty());
    assert!(back.with_cull(Cull::Back, wgpu::FrontFace::Ccw).is_empty());
    assert!(front.with_cull(Cull::Back, wgpu::FrontFace::Cw).is_empty());
    assert!(!back.with_cull(Cull::Back, wgpu::FrontFace::Cw).is_empty());
    assert!(!back.with_cull(Cull::None, wgpu::FrontFace::Ccw).is_empty());
    let edge = coverage([[-0.5, 0.0, 0.5], [0.5, 0.0, 0.5], [0.0, 0.0001, 0.5]]);
    assert!(!edge.with_cull(Cull::Back, wgpu::FrontFace::Ccw).is_empty());
    let clipped = coverage([[-0.5, -0.5, 0.5], [-0.5, 0.5, 0.5], [1.1, -0.5, 0.5]]);
    assert!(
        !clipped
            .with_cull(Cull::Back, wgpu::FrontFace::Ccw)
            .is_empty()
    );
}

fn boxed_coverage(minimum: [f64; 2], maximum: [f64; 2]) -> TriangleCoverage {
    TriangleCoverage {
        bounds: PixelBounds { minimum, maximum },
        corners: None,
        projection_rows: IDENTITY.map(|row| row.map(f32::to_bits)),
        projection_viewport: FRAME.viewport,
    }
}

fn assert_spatial_dependencies(footprints: &[Option<TriangleCoverage>]) -> io::Result<()> {
    let (layers, _) = layer_spatial_feedback_footprints(12, 3 * footprints.len() as u32, |i| {
        footprints[((i - 12) / 3) as usize]
    })?;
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
fn spatial_feedback_combines_independent_regions_beyond_the_old_window() -> io::Result<()> {
    let footprints: Vec<_> = (0..256)
        .map(|i| {
            let [x, y] = [((i % 16) * 64) as f64, ((i / 16) * 64) as f64];
            boxed_coverage([x + 2.0, y + 2.0], [x + 10.0, y + 10.0])
        })
        .collect();
    let (old, _) = layer_disjoint_footprints(
        0,
        768,
        |i| Some(footprints[(i / 3) as usize]),
        TriangleCoverage::is_empty,
        TriangleCoverage::overlaps,
    )?;
    let (new, stats) =
        layer_spatial_feedback_footprints(0, 768, |i| Some(footprints[(i / 3) as usize]))?;
    assert_eq!(old.len(), 4);
    assert_eq!(new, vec![vec![0..768]]);
    assert_eq!(stats.max_group, 256);
    assert_eq!(stats.saved_passes, 255);
    Ok(())
}

#[test]
fn spatial_feedback_preserves_tile_edges_bridges_and_unknown_barriers() -> io::Result<()> {
    let footprints = [
        Some(boxed_coverage([1.0, 1.0], [2.0, 2.0])),
        Some(boxed_coverage([65.0, 1.0], [66.0, 2.0])),
        Some(boxed_coverage([1.0, 1.0], [66.0, 2.0])),
        Some(boxed_coverage([64.5, 1.0], [65.5, 2.0])),
        Some(boxed_coverage([130.0, 1.0], [131.0, 2.0])),
        None,
        Some(boxed_coverage([0.0, 0.0], [0.0, 0.0])),
        Some(boxed_coverage([63.5, 63.5], [64.5, 64.5])),
        Some(boxed_coverage([64.0, 64.0], [65.0, 65.0])),
    ];
    assert_spatial_dependencies(&footprints)?;
    let left = FeedbackTiles::covering(boxed_coverage([0.0, 0.0], [64.0, 64.0]).bounds).unwrap();
    let right = FeedbackTiles::covering(boxed_coverage([64.0, 0.0], [128.0, 64.0]).bounds).unwrap();
    assert_eq!(left.keys().collect::<Vec<_>>(), vec![(0, 0)]);
    assert_eq!(right.keys().collect::<Vec<_>>(), vec![(1, 0)]);
    let crossing = FeedbackTiles::covering(footprints[7].unwrap().bounds).unwrap();
    assert_eq!(
        crossing.keys().collect::<Vec<_>>(),
        vec![(0, 0), (1, 0), (0, 1), (1, 1)]
    );
    assert!(layer_spatial_feedback_footprints(0, 2, |_| None).is_err());
    assert!(layer_spatial_feedback_footprints(u32::MAX - 1, 3, |_| None).is_err());
    Ok(())
}

#[test]
fn spatial_feedback_keeps_dense_and_wide_fallbacks_ordered() -> io::Result<()> {
    let same = boxed_coverage([2.0, 2.0], [10.0, 10.0]);
    let footprints = vec![Some(same); 193];
    assert_spatial_dependencies(&footprints)?;
    let (layers, _) = layer_spatial_feedback_footprints(0, 579, |_| Some(same))?;
    assert_eq!(layers.len(), 193);
    let wide = boxed_coverage([0.0, 0.0], [64.0 * 257.0, 8.0]);
    let invalid = boxed_coverage([0.0, 0.0], [f64::INFINITY, 8.0]);
    assert!(FeedbackTiles::covering(wide.bounds).is_none());
    assert!(FeedbackTiles::covering(invalid.bounds).is_none());
    let footprints = [
        Some(same),
        Some(wide),
        Some(same),
        Some(invalid),
        Some(same),
    ];
    let (layers, _) = layer_spatial_feedback_footprints(0, 15, |i| footprints[(i / 3) as usize])?;
    assert_eq!(
        layers,
        vec![
            vec![0..3],
            vec![3..6],
            vec![6..9],
            vec![9..12],
            vec![12..15]
        ]
    );
    // The normal 1280x720 target needs only240 tiles even for a full-screen
    // primitive, so the footprint cap does not force that common case out.
    assert_eq!(
        FeedbackTiles::covering(boxed_coverage([0.0, 0.0], [1280.0, 720.0]).bounds)
            .unwrap()
            .len(),
        240
    );
    Ok(())
}

#[test]
fn spatial_feedback_bounds_total_window_and_tile_memberships() -> io::Result<()> {
    let count = MAX_FEEDBACK_WINDOW_TRIANGLES + 1;
    let (layers, stats) = layer_spatial_feedback_footprints(0, 3 * count as u32, |i| {
        let x = f64::from(i / 3) * 64.0;
        Some(boxed_coverage([x, 0.0], [x + 2.0, 2.0]))
    })?;
    assert_eq!(layers.len(), 2);
    assert_eq!(stats.max_group, MAX_FEEDBACK_WINDOW_TRIANGLES);
    let members_per_triangle = MAX_FEEDBACK_FOOTPRINT_TILES;
    let count = MAX_FEEDBACK_WINDOW_MEMBERSHIPS / members_per_triangle + 1;
    let (layers, stats) = layer_spatial_feedback_footprints(0, 3 * count as u32, |i| {
        let x = f64::from(i / 3) * 64.0 * members_per_triangle as f64;
        Some(boxed_coverage(
            [x, 0.0],
            [x + 64.0 * members_per_triangle as f64, 2.0],
        ))
    })?;
    assert_eq!(layers.len(), 2);
    assert_eq!(
        stats.max_group,
        MAX_FEEDBACK_WINDOW_MEMBERSHIPS / members_per_triangle
    );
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
