use super::*;
use lycoris_formats::fps::Geometry;

fn mesh(points: &[[f32; 3]], uvs: &[[f32; 2]], material: Option<usize>) -> Mesh {
    Mesh {
        geometry: Geometry {
            record_offset: 0,
            positions: points.to_vec(),
            triangles: vec![[0, 1, 2], [1, 3, 2]],
            colours: None,
            normals: None,
            uvs: Some(uvs.to_vec()),
        },
        material,
    }
}

/// A face mirrored across two records: both halves map to the same half of
/// the texture, meeting at u = 0.6377 on the shared centre line, so the
/// island's highest u is the seam. The same corner on another material is a
/// different island.
#[test]
fn a_mirrored_seam_is_its_island_s_highest_u() {
    const SEAM: f32 = 0.637_695_3;
    let left = mesh(
        &[[-1., 0., 0.], [0., 0., 0.], [-1., 1., 0.], [0., 1., 0.]],
        &[[0.2, 0.3], [SEAM, 0.3], [0.2, 0.5], [SEAM, 0.5]],
        Some(0),
    );
    let right = mesh(
        &[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., 1., 0.]],
        &[[SEAM, 0.3], [0.2, 0.3], [SEAM, 0.5], [0.4, 0.6]],
        Some(0),
    );
    let other = mesh(
        &[[0., 0., 0.], [5., 0., 0.], [0., 5., 0.], [5., 5., 0.]],
        &[[SEAM, 0.3], [0.9, 0.3], [SEAM, 0.9], [0.9, 0.9]],
        Some(1),
    );
    let distances = offsets(&[left, right, other]);
    // The left half's seam corner: on the highest u, the lowest v, and 0.3
    // below the highest v, which the right half's last corner raised to 0.6.
    let seam = distances[0][1];
    assert_eq!(seam[1], 0.0);
    assert_eq!(seam[2], 0.0);
    assert!((seam[0] - (SEAM - 0.2)).abs() < 1e-6);
    assert!((seam[3] - 0.3).abs() < 1e-6);
    // The other material's corner keeps its own island: 0.9 is its highest u.
    assert!((distances[2][0][1] - (0.9 - SEAM)).abs() < 1e-6);
    assert_eq!(distances[2][0][0], 0.0);
}
