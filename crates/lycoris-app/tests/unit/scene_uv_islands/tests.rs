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
    let islands = Islands::of(&[left, right, other]);
    // Every corner of both halves carries the halves' one box: u from 0.2 to
    // the seam, v from 0.3 to the right half's 0.6.
    for record in 0..2 {
        for vertex in 0..4 {
            assert_eq!(islands.bounds(record, vertex), Some([0.2, SEAM, 0.3, 0.6]));
        }
    }
    // The other material's corners keep their own island.
    for vertex in 0..4 {
        assert_eq!(islands.bounds(2, vertex), Some([SEAM, 0.9, 0.3, 0.9]));
    }
}

/// A UV modifier moves the UVs in place, in the same buffers, so the meshes
/// keep their key. The next write measures the boxes again from the moved UVs.
#[test]
fn a_write_measures_the_boxes_of_moved_uvs() {
    let mut meshes = vec![mesh(
        &[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., 1., 0.]],
        &[[0.25, 0.5], [0.5, 0.5], [0.25, 0.75], [0.5, 0.75]],
        Some(0),
    )];
    let mut retained = Retained::new();
    begin_write(&mut retained);
    assert_eq!(
        current(&mut retained, 0, &meshes).bounds(0, 3),
        Some([0.25, 0.5, 0.5, 0.75])
    );
    if let Some(uvs) = meshes[0].geometry.uvs.as_mut() {
        for uv in uvs {
            uv[0] += 0.125;
        }
    }
    begin_write(&mut retained);
    assert_eq!(
        current(&mut retained, 0, &meshes).bounds(0, 3),
        Some([0.375, 0.625, 0.5, 0.75])
    );
}
