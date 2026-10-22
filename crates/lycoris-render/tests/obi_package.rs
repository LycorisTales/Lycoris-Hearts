use lycoris_render::{obi_mesh, overlay};

/// The obi camera reproduces `gp2DCamera`'s own numbers.
#[test]
fn the_obi_camera_projects_one_authored_unit_to_one_display_line() {
    let distance = obi_mesh::camera::screen_distance();
    assert!(
        (distance - 288.0).abs() < 1e-6,
        "screen distance {distance}"
    );
    let aspect = obi_mesh::camera::aspect();
    assert!((aspect - 1.031_746).abs() < 1e-5, "aspect {aspect}");
    let [x, y] = obi_mesh::camera::draw_scale();
    // 0.9 columns and 13/14 rows of the 576x416 draw target per authored unit.
    assert!((x - 0.9).abs() < 1e-6, "columns per unit {x}");
    assert!((y - 13.0 / 14.0).abs() < 1e-6, "rows per unit {y}");
    let [half_x, half_y] = obi_mesh::camera::half_extent();
    assert!((half_x - 320.0).abs() < 1e-4, "half width {half_x}");
    assert!((half_y - 224.0).abs() < 1e-4, "half height {half_y}");
    assert!((half_y - overlay::OBI_CAMERA_HALF_HEIGHT).abs() < 1e-4);
    // In plane units x is one to one and y is the engine's own 15/14.
    let [plane_x, plane_y] = obi_mesh::camera::plane_scale();
    assert!((plane_x - 1.0).abs() < 1e-6, "plane columns {plane_x}");
    assert!((plane_y - 15.0 / 14.0).abs() < 1e-6, "plane rows {plane_y}");
    // The obi's GS Z sits one band above the whole 3-D world.
    const { assert!(obi_mesh::camera::GS_Z > obi_mesh::camera::WORLD_GS_Z_NEAR) };
}
