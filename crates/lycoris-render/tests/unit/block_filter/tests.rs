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

#[test]
fn lflb_parse_and_saf_control_retain_rgb() {
    let mut payload = [0u8; 0x3c];
    payload[0] = 3;
    payload[1] = 3;
    payload[3] = 2;
    for (offset, value) in [
        (0x1c, 3.),
        (0x20, 2.),
        (0x24, 0.5),
        (0x28, 0.25),
        (0x2c, 0.125),
        (0x30, 0.75),
        (0x34, 2.),
        (0x38, 3.),
    ] {
        payload[offset..offset + 4].copy_from_slice(&f32::to_le_bytes(value));
    }
    let mut filter = BlockFilter::parse(&payload, 1).unwrap();
    assert_eq!((filter.columns, filter.rows, filter.blend_index), (3, 3, 2));
    assert!(filter.depth_always);
    assert_eq!(filter.colour, [64, 32, 16, 96]);
    assert_eq!(filter.texture_scale, [2., 3.]);
    filter
        .apply(Control {
            first_wave: Some([4., 2., 0.25]),
            second_wave: Some([4., 2., 0.25]),
            alpha: Some(0.5),
        })
        .unwrap();
    close(filter.first_wave[2], std::f32::consts::FRAC_PI_2);
    assert_eq!(filter.colour, [64, 32, 16, 64]);
}
