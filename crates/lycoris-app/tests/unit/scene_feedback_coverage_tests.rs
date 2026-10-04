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
