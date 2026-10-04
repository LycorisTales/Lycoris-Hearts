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
fn null_camera_and_unselected_fields_preserve_the_entire_local() -> io::Result<()> {
    let mut value = local();
    let before = value;
    apply(&mut value, CAMERA_FIELDS, None)?;
    assert_eq!(value, before);
    apply(
        &mut value,
        0,
        Some(CameraFrame {
            position: [10.0; 3],
            euler: [0.5; 3],
        }),
    )?;
    assert_eq!(value, before);
    Ok(())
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
fn unselected_yaw_is_retained_and_gets_pi_on_every_run() -> io::Result<()> {
    let authored = crate::dynamics::root_quaternion([0.2, 0.4, 0.3]);
    let first = camera_rotation(authored, [0.1, 0.9, 0.8], PITCH)?;
    let second = camera_rotation(first, [0.1, 0.9, 0.8], PITCH)?;
    let third = camera_rotation(second, [0.1, 0.9, 0.8], PITCH)?;
    same_rotation(
        first,
        crate::dynamics::root_quaternion([-0.1, PI + 0.4, 0.3]),
    );
    same_rotation(second, crate::dynamics::root_quaternion([-0.1, 0.4, 0.3]));
    same_rotation(third, first);
    Ok(())
}

#[test]
fn quaternion_to_euler_uses_original_unit_matrix_input_after_the_temporary_normalize() {
    // The original USA call at1EA3A8 passes s1, rather than the normalized
    // stack copy. zz=1-2*(.25*.25)=.875, not the normalized quaternion's .6.
    let euler = quaternion_to_euler([0.0, 0.25, 0.0, 0.5]);
    assert!((euler[1] + 0.505_360_5).abs() < 2.0e-5, "{euler:?}");
    assert!((euler[1] + 0.927_295_2).abs() > 0.3);
}

#[test]
fn camera_world_refresh_uses_the_captured_basis_and_ignores_translation_in_euler() {
    let world = [
        [0.944_952_55, -0.094_545_47, -0.313_250_48, 172.0],
        [0.0, 0.957_345_2, -0.288_946_57, -115.0],
        [0.327_207_45, 0.273_040_77, 0.904_645_8, -371.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let actual = CameraFrame::from_world(&world);
    assert_eq!(actual.position, [172.0, -115.0, -371.0]);
    for (actual, expected) in actual
        .euler
        .into_iter()
        .zip([0.293_126_29, -0.333_346_75, 0.0])
    {
        assert!((actual - expected).abs() < 7.0e-4, "{actual} != {expected}");
    }
}

#[test]
fn native_acos_saturates_and_uses_the_original_initialization_words() {
    assert_eq!(fast_acos(1.0).to_bits(), 0);
    assert_eq!(fast_acos(2.0).to_bits(), 0);
    assert_eq!(fast_acos(-1.0).to_bits(), 0x4049_0fdb);
    assert_eq!(fast_acos(-2.0).to_bits(), 0x4049_0fdb);
    assert_eq!(fast_acos(0.0).to_bits(), 0x3fc9_0fdb);
    assert!((fast_acos(0.5) - 1.047_197_6).abs() < 4.0e-7);
    assert!((fast_acos(-0.5) - 2.094_395_2).abs() < 4.0e-7);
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
fn native_vu_underflowed_squared_length_uses_finite_q_for_camera_and_local_normalization() {
    let tiny = f32::from_bits(0x1000_0000);
    assert_ne!(tiny, 0.0);
    assert_eq!(mul(tiny, tiny), 0.0);
    assert_eq!(normalization_reciprocal(f32::from_bits(1)), f32::MAX);
    let q = normalize([tiny, -tiny, 0.0, -0.0]);
    assert_eq!(q, [mul(tiny, f32::MAX), mul(-tiny, f32::MAX), 0.0, -0.0]);
    assert!(q.iter().all(|lane| lane.is_finite()));
    let camera = CameraFrame::from_world(&[
        [tiny, 0.0, 0.0, 1.0],
        [0.0, -tiny, 0.0, 2.0],
        [0.0, 0.0, tiny, 3.0],
        [0.0, 0.0, 0.0, 1.0],
    ]);
    assert_eq!(camera.position, [1.0, 2.0, 3.0]);
    assert!(camera.euler.iter().all(|lane| lane.is_finite()));
}
