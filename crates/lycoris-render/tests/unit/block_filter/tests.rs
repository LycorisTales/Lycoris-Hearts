use super::*;

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.0001, "{actual} != {expected}");
}

#[test]
fn grid_reuses_previous_upper_vertices_and_alternates_displacements() {
    let filter = BlockFilter {
        columns: 3,
        rows: 3,
        depth_always: false,
        blend_index: 2,
        first_wave: [1., 0., std::f32::consts::FRAC_PI_2],
        second_wave: [2., 0., std::f32::consts::FRAC_PI_2],
        half_extent: [3., 2.],
        colour: [1, 2, 3, 4],
        texture_scale: [1.; 2],
    };
    let mesh = filter.mesh().unwrap();
    assert_eq!(mesh.vertices.len(), 18);
    assert_eq!(mesh.triangles.len(), 12);
    assert_eq!(mesh.vertices[0].source, [-3., -2., 0.]);
    close(mesh.vertices[0].destination[0], -2.);
    close(mesh.vertices[0].destination[1], -4.);
    assert_eq!(mesh.vertices[1].source, [-3., 0., 0.]);
    close(mesh.vertices[1].destination[1], 2.);
    close(mesh.vertices[2].destination[0], -1.);
    assert_eq!(mesh.vertices[6], mesh.vertices[1]);
    close(mesh.vertices[7].destination[1], 4.);
    assert_eq!(mesh.vertices[12], mesh.vertices[7]);
    close(mesh.vertices[13].destination[1], 2.);
    assert_eq!(mesh.triangles[0], [0, 1, 2]);
    assert_eq!(mesh.triangles[1], [1, 2, 3]);
}
