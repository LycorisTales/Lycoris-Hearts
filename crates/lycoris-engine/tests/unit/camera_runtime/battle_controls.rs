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
