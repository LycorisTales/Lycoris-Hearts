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
