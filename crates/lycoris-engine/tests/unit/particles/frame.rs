use super::*;

fn local() -> TransformChannels {
    TransformChannels {
        position: [3.0, -7.0, 11.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [2.0, 3.0, 4.0],
    }
}

fn same_rotation(actual: [f32; 4], expected: [f32; 4]) {
    let dot: f32 = actual.into_iter().zip(expected).map(|(a, b)| a * b).sum();
    assert!(
        (dot.abs() - 1.0).abs() < 3.0e-5,
        "{actual:?} != {expected:?}; dot={dot}"
    );
}

#[test]
fn camera_position_changes_local_xz_and_preserves_local_y_and_scale() -> io::Result<()> {
    let mut value = local();
    apply(
        &mut value,
        POSITION_XZ,
        Some(CameraFrame {
            position: [100.0, 200.0, 300.0],
            euler: [0.5; 3],
        }),
    )?;
    assert_eq!(value.position, [100.0, -7.0, 300.0]);
    assert_eq!(value.rotation, [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(value.scale, [2.0, 3.0, 4.0]);
    Ok(())
}

#[test]
fn all_authored_axes_use_camera_pitch_yaw_roll_with_native_signs() -> io::Result<()> {
    let camera = [0.2, -0.4, 0.3];
    let actual = camera_rotation([0.1, 0.2, 0.3, 0.4], camera, PITCH | YAW | ROLL)?;
    // The independent ordinary root conversion has the same source Euler
    // convention. This checks signs and the 180-degree facing reversal.
    same_rotation(
        actual,
        crate::dynamics::root_quaternion([-0.2, PI - 0.4, -0.3]),
    );
    Ok(())
}

#[test]
fn native_vu_zero_basis_and_zero_quaternion_stay_finite() -> io::Result<()> {
    let world = [
        [0.0, -0.0, 0.0, 7.0],
        [-0.0, 0.0, -0.0, 8.0],
        [0.0, 0.0, 0.0, 9.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let camera = CameraFrame::from_world(&world);
    assert_eq!(camera.position, [7.0, 8.0, 9.0]);
    assert!(camera.euler.iter().all(|value| value.is_finite()));
    let mut value = local();
    apply(&mut value, PITCH | YAW | ROLL, Some(camera))?;
    assert!(value.rotation.iter().all(|value| value.is_finite()));
    let q = [0.0, -0.0, -0.0, 0.0];
    assert_eq!(normalize(q).map(f32::to_bits), q.map(f32::to_bits));
    Ok(())
}

#[test]
fn clip_out_grace_runs_culled_then_freezes_engine_and_emitters() {
    use crate::particles::clip_out::EngineClipOut;
    let mut gate = EngineClipOut {
        freeze: true,
        grace: 0.5,
        culled: true,
        ..EngineClipOut::default()
    };
    assert!(gate.admits_run(0.25));
    assert!(!gate.holds_emission());
    assert!(gate.admits_run(0.25));
    assert!(gate.holds_emission());
    assert!(!gate.admits_run(0.25));
    gate.culled = false;
    assert!(!gate.holds_emission());
    assert!(gate.admits_run(0.25));
}

#[test]
fn facing_gate_rejects_away_fades_near_edge_and_reads_the_parent() {
    use crate::particles::clip_out::{EngineClipOut, facing_view};
    let view = facing_view(&crate::particles::math::IDENTITY);
    // Column layout: local +Z in column 2, the origin 10 ahead in column 3.
    let engine = |z: [f32; 3]| -> crate::particles::Matrix {
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [z[0], z[1], z[2], 0.0],
            [0.0, 0.0, 10.0, 1.0],
        ]
    };
    let mut gate = EngineClipOut::default();
    assert_eq!(
        gate.facing(0x2, &engine([0.0, 0.0, 1.0]), &view),
        Some(false)
    );
    // Coefficient -9/41, inside the 0.25 fade range: rate 4 * 9/41.
    assert_eq!(
        gate.facing(0x802, &engine([0.0, 40.0, -9.0]), &view),
        Some(true)
    );
    let rate = gate.auto_transparent.unwrap();
    assert!((rate - 36.0 / 41.0).abs() < 1.0e-6, "{rate}");
    gate.parent_world = Some(engine([0.0, 0.0, 1.0]));
    assert_eq!(
        gate.facing(0x4002, &engine([0.0, 0.0, -1.0]), &view),
        Some(false)
    );
    assert_eq!(
        gate.facing(0x2, &engine([0.0, 0.0, -1.0]), &view),
        Some(true)
    );
}
