use crate::camera_runtime::{CameraSystem, TickInput, orbit::OrbitCamera};
use std::io;

fn scalar_system() -> CameraSystem {
    let mut system = CameraSystem::new();
    system.set_camera_position([0.0, 0.0, 0.0]);
    system.set_target_position([0.0, 0.0, 100.0]);
    system
}

fn close(actual: f32, expected: f32, tolerance: f32, what: &str) -> io::Result<()> {
    if (actual - expected).abs() <= tolerance * expected.abs().max(1.0) {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{what}: {actual} against {expected}"
        )))
    }
}

#[test]
fn reversing_manual_orbit_cancels_old_velocity_before_applying_acceleration() {
    let mut orbit = OrbitCamera {
        velocity: 0.04,
        limits: [0.1, -0.1, 0.002],
        ..OrbitCamera::default()
    };
    orbit.add_acceleration_reset_direction(-0.01);
    assert_eq!(orbit.velocity, -0.01);
    orbit.add_acceleration_reset_direction(-0.01);
    assert_eq!(orbit.velocity, -0.02);
}

#[test]
fn timed_capture_offset_uses_native_hermite_and_survives_pause_and_clone() -> io::Result<()> {
    let mut system = scalar_system();
    system.arm_capture(-1.0);
    system.set_capture_offset([4.0, 6.0, 0.0], false);
    system.set_capture_offset_over_time([4.0, 6.0, 100.0], 4.0, true)?;
    system.run(&TickInput::default())?;
    close(
        system.capture.offset_20[2],
        15.625,
        1e-6,
        "first capture step",
    )?;
    system.set_suspended(true);
    system.run(&TickInput {
        sync_count: 10.0,
        ..TickInput::default()
    })?;
    close(
        system.capture.offset_20[2],
        15.625,
        1e-6,
        "suspended capture",
    )?;
    system.set_suspended(false);
    system.run(&TickInput::default())?;
    close(system.capture.offset_20[2], 50.0, 1e-6, "capture midpoint")?;
    let mut saved = system.clone();
    for _ in 0..3 {
        system.run(&TickInput::default())?;
        saved.run(&TickInput::default())?;
        assert_eq!(saved.capture.offset_20, system.capture.offset_20);
    }
    assert_eq!(system.capture.offset_20, [4.0, 6.0, 100.0, 0.0]);
    Ok(())
}

#[test]
fn zero_friction_approach_divides_as_the_ee_does() {
    // CRLHCamera::Run 2C0E50: 0/0 is +Fmax steps and 0 * Fmax a zero stopping
    // distance, so a resting camera accelerates toward its target.
    let mut orbit = OrbitCamera {
        limits: [0.1, -0.1, 0.0],
        ..OrbitCamera::default()
    };
    orbit.set_rotate(1.0, 0.01);
    orbit.advance(1.0);
    assert_eq!((orbit.velocity, orbit.yaw), (0.01, 0.01));
    assert!(orbit.approaching);
    // A moving one stops: 0.05/0 is Fmax steps, a stopping distance past any arc.
    let mut orbit = OrbitCamera {
        velocity: 0.05,
        limits: [0.1, -0.1, 0.0],
        ..OrbitCamera::default()
    };
    orbit.set_rotate(1.0, 0.01);
    orbit.advance(1.0);
    assert_eq!((orbit.velocity, orbit.yaw), (0.0, 0.0));
    assert!(!orbit.approaching);
}

#[test]
fn zero_radius_collision_height_is_fmax_not_nan() -> io::Result<()> {
    // CRLHCamera::Run 2C150C: 0/0 is +Fmax, and 2C1510..2C151C scale the
    // height past Fmax, which the eye holds as f32::MAX.
    let orbit = OrbitCamera {
        flags: 2,
        radius: 0.0,
        ..OrbitCamera::default()
    };
    let eye = orbit.pose([1.0, 2.0, 3.0], |_, target, _| Ok((0.0, Some(target))))?;
    assert_eq!(eye, [1.0, f32::MAX, 3.0]);
    Ok(())
}

#[test]
fn zero_length_orbit_distance_scale_keeps_zero_lanes() {
    // Command_52 2D72D8: 500/0 is +Fmax and 0 * Fmax is 0 (2D72E4, 2D7334).
    let mut orbit = OrbitCamera {
        radius: 0.0,
        height: 0.0,
        ..OrbitCamera::default()
    };
    orbit.set_dimensions(None, None, Some(500.0), 0);
    assert_eq!((orbit.radius, orbit.height), (0.0, 0.0));
}
