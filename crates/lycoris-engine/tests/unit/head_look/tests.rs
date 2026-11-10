use super::quaternion_from_matrix;

// CQuaternion::FromMatrix 1E8720. Every expected lane below is worked by hand
// from the disassembly; the operands are chosen so each step is exact.

/// angAxisToMatrix 29C580 about +Y: rows `[c, 0, s]`, `[0, 1, 0]`, `[-s, 0, c]`.
fn about_y(c: f32, s: f32) -> [[f32; 3]; 3] {
    [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]]
}

#[test]
fn from_matrix_trace_branch_holds_120_degrees_about_y() {
    // trace = ((-0.5 + 1) + -0.5) + 1 = 1.0: `c.lt.s trace, 1.0` (1E8744) is
    // false, so 120 degrees is still the trace branch. factor = 2 * sqrt(1),
    // w = 0.25 * 2, y = (1 / 2) * (m20 - m02) = 0.5 * (-s - s) = -s.
    let sine = f32::from_bits(0x3f5d_b3d7);
    let q = quaternion_from_matrix(about_y(-0.5, sine)).unwrap();
    assert_eq!(q, [0.0, -sine, 0.0, 0.5]);
}

#[test]
fn from_matrix_largest_diagonal_solves_180_degrees_about_y() {
    // trace = 0 < 1. m00 <= m11 picks lane 1 and m22 <= m11 keeps it; j = 2,
    // k = 0. factor = 2 * sqrt(1 + ((1 - -1) - -1)) = 4, y = 0.25 * 4, and
    // every other lane is 0.25 times a zero sum or difference.
    let q = quaternion_from_matrix(about_y(-1.0, 0.0)).unwrap();
    assert_eq!(q, [0.0, 1.0, 0.0, 0.0]);
}

#[test]
fn from_matrix_largest_diagonal_lane_order_and_operands() {
    // Off-diagonal words that tell every sum, difference and lane apart.
    // Each diagonal gives 1 + ((m[i][i] - m[j][j]) - m[k][k]) = 4, so the
    // factor is 4, lane `i` is 1.0 and the shared reciprocal is 0.25.
    let matrix = |diagonal: [f32; 3]| {
        [
            [diagonal[0], 0.5, 2.0],
            [0.25, diagonal[1], 4.0],
            [1.0, 3.0, diagonal[2]],
        ]
    };
    // i = 0 (m00 > m11, m22 <= m00), j = 1, k = 2:
    // y = 0.25 * (m01 + m10), z = 0.25 * (m02 + m20), w = 0.25 * (m12 - m21).
    assert_eq!(
        quaternion_from_matrix(matrix([1.0, -1.0, -1.0])).unwrap(),
        [1.0, 0.1875, 0.75, 0.25]
    );
    // i = 1 on the m00 == m11 tie (m22 <= m11), j = 2, k = 0:
    // z = 0.25 * (m12 + m21), x = 0.25 * (m10 + m01), w = 0.25 * (m20 - m02).
    assert_eq!(
        quaternion_from_matrix(matrix([1.0, 1.0, -3.0])).unwrap(),
        [0.1875, 1.0, 1.75, -0.25]
    );
    // i = 2 (m22 > m11), j = 0, k = 1:
    // x = 0.25 * (m20 + m02), y = 0.25 * (m21 + m12), w = 0.25 * (m01 - m10).
    assert_eq!(
        quaternion_from_matrix(matrix([-1.0, -1.0, 1.0])).unwrap(),
        [0.75, 1.75, 1.0, 0.0625]
    );
}
