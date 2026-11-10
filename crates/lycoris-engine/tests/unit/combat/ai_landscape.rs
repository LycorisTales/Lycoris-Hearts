use super::*;

fn line(start: [f32; 2], end: [f32; 2]) -> LandscapeLine {
    LandscapeLine {
        start,
        end,
        w: [1.0, 1.0],
        attribute: None,
    }
}

#[test]
fn calc_nearest_point_projects_inward_and_clamps_to_endpoints() {
    // CalcNearestPoint 3CE180: D = (10, 0, 0), normal D x up = (0, 0, 1).
    let edge = [line([0.0, 0.0], [10.0, 0.0])];
    let inside = nearest_landscape_point(&edge, [5.0, 2.0, 3.0])
        .unwrap()
        .unwrap();
    assert_eq!(inside.point, [5.0, 2.0, 0.0]);
    assert_eq!(inside.distance, 3.0);
    assert_eq!(inside.normal, [0.0, 0.0, 1.0]);
    // Behind the start plane: the start with the point's y, sqrt.s(16 + 9).
    let before = nearest_landscape_point(&edge, [-4.0, 1.0, 3.0])
        .unwrap()
        .unwrap();
    assert_eq!(before.point, [0.0, 1.0, 0.0]);
    assert_eq!(before.distance, 5.0);
    // The outward side (signed < 0) is skipped.
    assert!(
        nearest_landscape_point(&edge, [5.0, 0.0, -3.0])
            .unwrap()
            .is_none()
    );
}

#[test]
fn calc_nearest_point_divides_a_zero_length_edge_instead_of_skipping_it() {
    // 1 / sqrt.s(0) is +Fmax, the zero normal stays zero: signed 0, the
    // candidate is the point itself, and nothing later beats 0 strictly.
    let edges = [line([2.0, 2.0], [2.0, 2.0]), line([0.0, 0.0], [10.0, 0.0])];
    let nearest = nearest_landscape_point(&edges, [7.0, 1.0, 9.0])
        .unwrap()
        .unwrap();
    assert_eq!(nearest.line_index, 0);
    assert_eq!(nearest.point, [7.0, 1.0, 9.0]);
    assert_eq!(nearest.distance, 0.0);
}

#[test]
fn calc_nearest_point_endpoint_distance_counts_the_vertex_w_lane() {
    // 3CE654..3CE6E4: the start candidate keeps the vertex w; the point's w is
    // 1, so a w of 0 adds 1 to the four-lane square: sqrt.s(16 + 9 + 1).
    let edge = [LandscapeLine {
        start: [0.0, 0.0],
        end: [10.0, 0.0],
        w: [0.0, 0.0],
        attribute: None,
    }];
    let before = nearest_landscape_point(&edge, [-4.0, 1.0, 3.0])
        .unwrap()
        .unwrap();
    assert_eq!(before.distance, crate::fall_control::ee::sqrt(26.0));
}
