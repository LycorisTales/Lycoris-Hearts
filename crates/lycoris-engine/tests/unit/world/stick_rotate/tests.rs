use super::*;

const PI: f32 = f32::from_bits(0x4049_0fdb);

fn near(actual: Option<f32>, expected: f32) -> bool {
    actual.is_some_and(|actual| (actual - expected).abs() < 1.0e-5)
}

#[test]
fn stick_polar_is_atan2_and_a_radius_clamped_to_90() {
    // 2BE190..2BE1B8: sqrt(3*3 + 4*4) = 5; 2BE228: atan2f(4, 3).
    let (angle, radius) = stick_polar([3.0, 4.0]);
    assert_eq!(radius, 5.0);
    assert!((angle - 0.927_295_2).abs() < 1.0e-5, "{angle}");
    // sqrt(90*90 + 90*90) = 127.3 is not under 90.
    let (angle, radius) = stick_polar([90.0, 90.0]);
    assert_eq!(radius, 90.0);
    assert!((angle - 0.785_398_2).abs() < 1.0e-5, "{angle}");
}

#[test]
fn target_is_left_alone_under_a_radius_of_ten() {
    // 29EE58..29EE68: c.lt.s radius, 10.0.
    assert_eq!(target_yaw(0.0, 1.0, [9.0, 0.0], true), None);
    assert_eq!(target_yaw(0.0, 1.0, [6.0, 7.9], true), None);
    // sqrt(6*6 + 8*8) is exactly 10, which is not under it.
    assert!(target_yaw(0.0, 1.0, [6.0, 8.0], true).is_some());
    // 29EE34..29EE44: without the analog byte the radius reads 0.
    assert_eq!(target_yaw(0.0, 1.0, [90.0, 0.0], false), None);
}

#[test]
fn camera_along_z_turns_the_stick_by_a_quarter() {
    // atan2f(1, 0) is libm's 0x3FC90FDA, so 3pi/2 - it is 0x40490FDB and the
    // camera term 0x40490FDB - 0x3FC90FDB is 0x3FC90FDB exactly. Stick right
    // (angle 0) faces +X.
    assert_eq!(target_yaw(0.0, 1.0, [90.0, 0.0], true), Some(HALF_PI));
    // Up is negative Y: angle -pi/2, facing the camera's own +Z.
    assert!(near(target_yaw(0.0, 1.0, [0.0, -90.0], true), 0.0));
    // Down faces back at the camera.
    assert!(near(target_yaw(0.0, 1.0, [0.0, 90.0], true), PI));
}

#[test]
fn camera_heading_follows_the_look_vector() {
    // Looking along +X: atan2f(0, 1) = 0, camera term 3pi/2 - pi/2 = pi; up
    // (-pi/2) faces +X, yaw pi/2.
    assert!(near(target_yaw(1.0, 0.0, [0.0, -90.0], true), HALF_PI));
    // Looking along (-1, -1): atan2f is -3pi/4 and 3pi/2 + 3pi/4 = 9pi/4
    // passes fmodf's 2pi (29EECC), leaving pi/4; stick right is pi/4 - pi/2.
    assert!(near(
        target_yaw(-1.0, -1.0, [90.0, 0.0], true),
        -0.785_398_2
    ));
}
