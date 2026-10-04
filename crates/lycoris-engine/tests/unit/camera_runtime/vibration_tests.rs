use super::*;

fn run(vector: &mut VibrationVector) -> bool {
    let mut diagnostics = Vec::new();
    let alive = vector.run(1.0, &mut VibrationNoise(0), &mut diagnostics);
    assert!(diagnostics.is_empty());
    alive
}

#[test]
fn script_overloads_retain_integer_life_control_and_absolute_parameters() {
    let vector =
        VibrationVector::from_script_words(0xc0ab_fd8f, 5, [-2.0, -3.0, -4.0, -5.0, -6.0, -7.0]);
    assert_eq!(
        (
            vector.attribute,
            vector.mode,
            vector.reserved_06,
            vector.control
        ),
        (0x8f, 0xfd, 0xab, 0xc0)
    );
    assert_eq!(vector.life.to_bits(), 5);
    assert_eq!((vector.frequency, vector.frequency_delta), (2.0, -3.0));
    assert_eq!((vector.amplitude, vector.amplitude_delta), (-4.0, -5.0));
    assert_eq!((vector.noise_amplitude, vector.noise_threshold), (6.0, 7.0));
    for mode in [2, 3, 0xfe, 0xff] {
        let mut latched = VibrationVector::from_script_words(mode << 8 | 1, 0, [0.0; 6]);
        assert_eq!(latched.life.to_bits(), 1);
        assert!(run(&mut latched));
        assert_eq!(latched.life.to_bits(), 1);
    }
    let mut signed_dead = VibrationVector::from_script_words(0x101, 0x8000_0001, [1.0; 6]);
    assert!(!run(&mut signed_dead));
    assert_eq!(signed_dead.output, [0.0; 4]);
}

#[test]
fn flee_ball_source_cycle_life_wraps_only_after_the_period() {
    // USA effect4136#7.1 / Event2 / script1 +58, Command57 arg3.
    let mut vector = VibrationVector::from_script_words(
        0x102,
        5,
        [f32::from_bits(0x3fc9_0fdb), 0.0, 50.0, 0.0, 0.0, 0.0],
    );
    for _ in 0..4 {
        assert!(run(&mut vector));
        assert_eq!(vector.life.to_bits(), 5);
    }
    assert_eq!(vector.phase, VIBRATION_PERIOD_FULL);
    assert!(run(&mut vector));
    assert_eq!(vector.life.to_bits(), 4);
    assert!((vector.output[1] - 50.0).abs() < 0.001);
    assert_eq!(
        [vector.output[0], vector.output[2], vector.output[3]],
        [0.0; 3]
    );
}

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
fn frozen_oscillator_keeps_life_but_consumes_alternating_noise() {
    let mut vector = VibrationVector::from_script_words(
        0x4000_0081,
        4.0f32.to_bits(),
        [3.0, 2.0, 10.0, 4.0, 2.0, 1.0],
    );
    let base = crate::particles::math::fast_sincos(0.0)[0];
    let mut noise = VibrationNoise(0);
    let mut diagnostics = Vec::new();
    assert!(vector.run(1.0, &mut noise, &mut diagnostics));
    assert!(vector.output[0] > base * 10.0);
    assert_eq!(noise.0, 0x4750_2932);
    assert_eq!(vector.control, 0xc0);
    assert!(vector.run(1.0, &mut noise, &mut diagnostics));
    assert!(vector.output[0] < base * 10.0);
    assert_eq!(noise.0, 0xaaf9_5334);
    assert_eq!(vector.control, 0x40);
    assert_eq!(
        (
            vector.life,
            vector.phase,
            vector.frequency,
            vector.amplitude
        ),
        (4.0, 0.0, 3.0, 10.0)
    );
    assert!(diagnostics.is_empty());
}

#[test]
fn amplitude_sign_crossing_ends_before_noise_and_uses_the_previous_amplitude() {
    let mut vector = VibrationVector::from_script_words(0x2c1, 0, [0.0, 0.0, 1.0, -0.75, 1.0, 1.0]);
    let mut noise = VibrationNoise(0);
    let mut diagnostics = Vec::new();
    vector.run(1.0, &mut noise, &mut diagnostics);
    assert!(
        vector.output[0] > 1.0,
        "uses amplitude1, before the -0.75 step"
    );
    let seed = noise.0;
    assert!(vector.run(1.0, &mut noise, &mut diagnostics));
    assert_eq!(vector.life.to_bits(), 0);
    assert_eq!(vector.output, [0.0; 4]);
    assert_eq!(noise.0, seed);
    assert!(!vector.run(1.0, &mut noise, &mut diagnostics));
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
