#[test]
fn centered_bounds_and_y_down_rotation() -> std::io::Result<()> {
    let camera = crate::geometry_view::Camera {
        yaw: 0.,
        pitch: 0.,
        zoom: 1.,
    };
    let (clip, view) = super::matrices(camera, [10., 20., 30.], 2.)?;
    let apply = |matrix: [[f32; 4]; 4], point: [f32; 3]| {
        matrix.map(|r| r[0] * point[0] + r[1] * point[1] + r[2] * point[2] + r[3])
    };
    assert_eq!(apply(view, [10., 22., 30.]), [0., -1., 0., 1.]);
    assert_eq!(apply(clip, [10., 20., 30.]), [0., 0., 0.5, 1.]);
    assert!(super::matrices(camera, [0.; 3], 0.).is_err());
    Ok(())
}
