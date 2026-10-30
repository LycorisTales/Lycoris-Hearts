use super::*;

#[test]
fn half_period_steps_and_terminal_vector_follow_the_native_manager_lifetime() {
    let vector = VibrationVector::from_script_words(
        0x139,
        1,
        [VIBRATION_PERIOD_HALF, 0.25, 10.0, -1.0, 0.0, 0.0],
    );
    let mut list = vec![vector];
    let mut noise = VibrationNoise(0);
    let mut diagnostics = Vec::new();
    run_vibration_list(&mut list, 1.0, &mut noise, &mut diagnostics);
    assert_eq!(list[0].life.to_bits(), 1);
    assert_eq!(list[0].amplitude, 10.0);
    let terminal = run_vibration_list(&mut list, 1.0, &mut noise, &mut diagnostics);
    assert_eq!(terminal, [0.0; 4]);
    assert_eq!(list.len(), 1, "the terminal update still returns true");
    assert_eq!(list[0].life.to_bits(), 0);
    assert_eq!(list[0].frequency, VIBRATION_PERIOD_HALF + 0.25);
    assert_eq!(list[0].amplitude, 9.0);
    run_vibration_list(&mut list, 1.0, &mut noise, &mut diagnostics);
    assert!(list.is_empty());
}

#[test]
fn manager_order_rotated_pivot_and_clear_match_camera_process() -> io::Result<()> {
    let mut system = CameraSystem::new();
    system.camera.position = [10.0, -20.0, 30.0];
    system.camera.basis = Some([[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]]);
    system.target.position = [0.0, 0.0, 100.0];
    let vector = VibrationVector::from_script_words(0x281, 0, [0.0, 0.0, 4.0, 0.0, 1.0, 1.0]);
    system.push_vibration(vector, false);
    system.push_vibration(vector, true);
    let mut expected_noise = VibrationNoise(0);
    let mut camera = vector;
    let mut target = vector;
    camera.run(1.0, &mut expected_noise, &mut Vec::new());
    target.run(1.0, &mut expected_noise, &mut Vec::new());
    let frame = system.run(&TickInput::default())?;
    assert_eq!(system.camera.pivot, camera.output);
    assert_eq!(system.target.pivot, target.output);
    assert_eq!(frame.eye, [10.0, -20.0, 30.0 - camera.output[0]]);
    assert_eq!(frame.target, [target.output[0], 0.0, 100.0]);
    assert_eq!(system.noise_seed(), expected_noise.0);
    system.clear_vibration(true, false);
    assert_eq!(system.camera.pivot, [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(system.target.pivot, target.output);
    assert!(system.camera_vibration.is_empty());
    assert_eq!(system.target_vibration.len(), 1);
    system.clear_vibration(false, true);
    assert_eq!(system.target.pivot, [0.0, 0.0, 0.0, 1.0]);
    assert!(system.target_vibration.is_empty());
    assert!(
        !system
            .diagnostics
            .contains(&CameraDiagnostic::PivotCompositionUnverified)
    );
    Ok(())
}

#[test]
fn select_camera_ends_a_running_zoom_and_roll_like_native_select() -> io::Result<()> {
    // SelectCamera27A2B8..27A2F8 deletes the +24/+28 rate controllers after
    // resetting scale and roll; an event's 300-frame zoom must not resume.
    let mut system = CameraSystem::new();
    system.move_camera_etc2(MoveKind::Scale254, MoveFlags(0), -1.0, 3.0, 300.0);
    system.move_camera_etc2(MoveKind::Roll, MoveFlags(0), -1.0, 0.5, 300.0);
    let input = TickInput {
        sync_count: 1.0,
        ..TickInput::default()
    };
    system.run(&input)?;
    assert!(system.lens().scale_254 > 1.0);
    system.select_camera(None, None);
    system.run(&input)?;
    assert_eq!(system.lens().scale_254, 1.0);
    assert_eq!(system.lens().roll_214, 0.0);
    Ok(())
}
