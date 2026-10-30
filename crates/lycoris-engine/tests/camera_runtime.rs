use lycoris_engine::camera_runtime::{
    self as camera, CameraDiagnostic, CameraMode, CameraSystem, CapturedObject, ControlPoint,
    Controller, MoveFlags, MoveKind, MoveRecord, TickInput, VibrationVector,
};
use lycoris_engine::commands::DecodedCommand;
use lycoris_engine::movement::AutoRate;
use std::io;

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn close(actual: f32, expected: f32, tolerance: f32, what: &str) -> io::Result<()> {
    let difference = (actual - expected).abs();
    let scale = expected.abs().max(1.0);
    if difference / scale <= tolerance {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "{what}: {actual} against {expected}, relative error {}",
        difference / scale
    )))
}

fn command(opcode: u8, argument: u8, operands: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: u32::from(opcode)
            | (u32::from(operands.len() as u8) << 8)
            | (u32::from(argument) << 16),
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands: operands.to_vec(),
    }
}

fn scalar_system() -> CameraSystem {
    let mut system = CameraSystem::new();
    system.set_camera_position([0.0, 0.0, 0.0]);
    system.set_target_position([0.0, 0.0, 100.0]);
    system
}

// ---------------------------------------------------------------------------
// 1. The curve
// ---------------------------------------------------------------------------

#[test]
fn camera_hermite_agrees_with_the_movement_transcription() -> io::Result<()> {
    let controller = Controller::new(
        false,
        1,
        vec![
            ControlPoint::new(0.0, [1077.0, 0.0, 0.0]),
            ControlPoint::new(240.0, [1851.0, 0.0, 0.0]),
        ],
    )?;
    let mut reference = AutoRate::set_param(0x100, 240.0, 1077.0, 1851.0);
    for _ in 0..240 {
        reference.run(1.0);
        let t = reference.time();
        let ours = controller.value(t)[0];
        if ours.to_bits() != reference.value().to_bits() {
            return Err(io::Error::other(format!(
                "t {t}: camera {ours} against movement {}",
                reference.value()
            )));
        }
    }
    Ok(())
}

#[test]
fn a_point_to_point_move_runs_n_plus_one_ticks() -> io::Result<()> {
    let mut system = scalar_system();
    system.move_camera_etc(
        MoveKind::CameraPosition,
        MoveFlags(0),
        &[MoveRecord::position([0, 240, 0], 4)],
    );
    if system.mode() != CameraMode::PointToPoint || system.moving() != 1 {
        return Err(io::Error::other("the move did not arm PtoP"));
    }
    let input = TickInput::default();
    let mut seen = Vec::new();
    for _ in 0..4 {
        system.run(&input)?;
        seen.push(system.camera().position[1]);
    }
    if system.slot(MoveKind::CameraPosition).is_none() {
        return Err(io::Error::other("the slot died a tick early"));
    }
    // t = 1..4, with key 0 at frame 0 carrying the captured 0.0.
    for (index, value) in seen.iter().enumerate() {
        let s = (index as f32 + 1.0) / 4.0;
        close(
            *value,
            240.0 * ((3.0 * s * s) - (2.0 * s * s * s)),
            1e-6,
            "sample",
        )?;
    }
    close(seen[3], 240.0, 1e-6, "final sample")?;
    system.run(&input)?;
    if system.slot(MoveKind::CameraPosition).is_some() {
        return Err(io::Error::other("the slot outlived tick N + 1"));
    }
    if system.mode() != CameraMode::None || system.moving() != 0 {
        return Err(io::Error::other("the mode did not fall back to 0"));
    }
    close(
        system.camera().position[1],
        240.0,
        1e-6,
        "the release tick re-writes the final sample",
    )?;
    Ok(())
}

#[test]
fn roll_kind_rotates_the_basis_about_the_view_axis() -> io::Result<()> {
    let mut system = scalar_system();
    let straight = system.run(&TickInput::default())?;
    system.move_camera_etc(
        MoveKind::Roll,
        MoveFlags(0),
        &[MoveRecord::scalar(std::f32::consts::FRAC_PI_2, 0)],
    );
    let rolled = system.run(&TickInput::default())?;
    for lane in 0..3 {
        close(
            rolled.world[lane][2],
            straight.world[lane][2],
            1e-6,
            "forward column",
        )?;
    }
    // MakeLookAtMatrix's [[c, s], [-s, c]]: a quarter turn takes right onto
    // -down and down onto right.
    for lane in 0..3 {
        close(
            rolled.world[lane][0],
            -straight.world[lane][1],
            1e-6,
            "right becomes minus down",
        )?;
        close(
            rolled.world[lane][1],
            straight.world[lane][0],
            1e-6,
            "down becomes right",
        )?;
    }
    Ok(())
}

#[test]
fn capture_offset_is_rotated_only_with_the_flag() -> io::Result<()> {
    // A quarter turn about Y: (x, y, z) -> (z, y, -x) under this row form.
    let rotation = [
        [0.0, 0.0, 1.0, 100.0],
        [0.0, 1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0, 200.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let source = Some(CapturedObject {
        world: rotation,
        ground_height: None,
    });

    let mut raw = scalar_system();
    raw.arm_capture(-1.0);
    raw.set_capture_offset([0.0, -120.0, 30.0], false);
    raw.set_camera_target_coefficient(1.0, 0.0);
    raw.run(&TickInput {
        capture_source: source,
        ..TickInput::default()
    })?;
    close(raw.target().position[0], 100.0, 1e-6, "raw x")?;
    close(raw.target().position[1], -120.0, 1e-6, "raw y")?;
    close(raw.target().position[2], 230.0, 1e-6, "raw z")?;

    let mut rotated = scalar_system();
    rotated.arm_capture(-1.0);
    rotated.set_capture_offset([0.0, -120.0, 30.0], true);
    rotated.set_camera_target_coefficient(1.0, 0.0);
    rotated.run(&TickInput {
        capture_source: source,
        ..TickInput::default()
    })?;
    // The offset quad's w lane is zero, so the matrix translation does not
    // enter the rotated offset; only the row's xyz do.
    close(rotated.target().position[0], 130.0, 1e-6, "rotated x")?;
    close(rotated.target().position[1], -120.0, 1e-6, "rotated y")?;
    close(rotated.target().position[2], 200.0, 1e-6, "rotated z")?;
    Ok(())
}

#[test]
fn a_target_move_cancels_the_capture() -> io::Result<()> {
    let mut system = scalar_system();
    system.arm_capture(-1.0);
    system.set_capture_offset([0.0, 0.0, 0.0], false);
    system.set_camera_target_coefficient(0.0, 0.0);
    system.move_camera_etc(
        MoveKind::TargetPosition,
        MoveFlags(0),
        &[MoveRecord::position([0, 0, 400], 4)],
    );
    if system.capture().life_0c != 0.0 {
        return Err(io::Error::other("the capture survived a target move"));
    }
    close(system.target_coefficient(), 0.0, 0.0, "+0xF0 reset")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 5. Shake
// ---------------------------------------------------------------------------

#[test]
fn the_shake_reaches_the_camera_pose_and_clears() -> io::Result<()> {
    let mut system = scalar_system();
    system.push_vibration(
        VibrationVector {
            attribute: 0x01,
            life: 10.0,
            frequency: 1.0,
            amplitude: 4.0,
            ..VibrationVector::default()
        },
        false,
    );
    let frame = system.run(&TickInput::default())?;
    let expected = 1.0f32.sin() * 4.0;
    close(system.camera().pivot[0], expected, 1e-6, "pivot")?;
    close(frame.eye[0], expected, 1e-6, "eye")?;
    if system
        .diagnostics()
        .contains(&CameraDiagnostic::PivotCompositionUnverified)
    {
        return Err(io::Error::other(
            "qualified pivot composition was reported unverified",
        ));
    }
    system.clear_vibration(true, false);
    let cleared = system.run(&TickInput::default())?;
    close(cleared.eye[0], 0.0, 0.0, "cleared eye")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 7. Command decode
// ---------------------------------------------------------------------------

#[test]
fn camera_command_decode() -> io::Result<()> {
    let mut diagnostics = Vec::new();
    // 0x5A arg 0x03 is 3,355 of the 5,644 shipped uses; bit 3 is set in 135
    // and the handler never reads it.
    let flags = camera::decode_camera_command(&command(0x5a, 0x0b, &[]), &mut diagnostics)?;
    if flags
        != vec![camera::CameraRequest::Flags {
            bit0: true,
            bit1: true,
            bit2: false,
        }]
    {
        return Err(io::Error::other("0x5A decode"));
    }
    // 0x50: the two halfwords, 0xFFFF skipping each.
    let select =
        camera::decode_camera_command(&command(0x50, 0x00, &[0x0001_0001]), &mut diagnostics)?;
    if select.len() != 3 {
        return Err(io::Error::other("0x50 decode"));
    }
    let skipped =
        camera::decode_camera_command(&command(0x50, 0x00, &[0xffff_ffff]), &mut diagnostics)?;
    if skipped.len() != 1 {
        return Err(io::Error::other("0x50 0xFFFF skip"));
    }
    // 0x59 mode 2 with arg bit 3 clear: the first float is -1.0.
    let animate = camera::decode_camera_command(
        &command(0x59, 0x20, &[0x3f4c_cccd, 0x0000_0000]),
        &mut diagnostics,
    )?;
    let Some(camera::CameraRequest::Animate {
        kind,
        first,
        frames,
        ..
    }) = animate.first()
    else {
        return Err(io::Error::other("0x59 decode"));
    };
    if *kind != MoveKind::ZoomBase {
        return Err(io::Error::other("0x59 kind"));
    }
    close(*first, -1.0, 0.0, "0x59 first")?;
    close(*frames, 0.0, 0.0, "0x59 frames")?;
    // 0x56 hands the operand words straight through as RCM_MVINFO records.
    let current = camera::decode_camera_command(
        &command(0x56, 0x00, &[0x0014_000a, 0x003c_001e]),
        &mut diagnostics,
    )?;
    let Some(camera::CameraRequest::MoveCurrent { records, .. }) = current.first() else {
        return Err(io::Error::other("0x56 decode"));
    };
    if records.len() != 1 || records[0].position != [10, 20, 30] || records[0].frames != 60 {
        return Err(io::Error::other("0x56 record layout"));
    }
    // 0x58's two bits.
    let clear = camera::decode_camera_command(&command(0x58, 0x03, &[]), &mut diagnostics)?;
    if clear
        != vec![camera::CameraRequest::VibrationClear {
            camera: true,
            target: true,
        }]
    {
        return Err(io::Error::other("0x58 decode"));
    }
    // 0x51 modes 2 and 4 raise SetError 0x5D.
    let mut refusals = Vec::new();
    let refused = camera::decode_camera_command(&command(0x51, 0x02, &[]), &mut refusals)?;
    if !refusals.contains(&CameraDiagnostic::SetModeRefused(2)) {
        return Err(io::Error::other("0x51 mode 2 was not refused"));
    }
    // ...and return before SetInstantMode (USA 2D76C0).
    if !refused.is_empty() {
        return Err(io::Error::other("0x51 mode 2 still cuts"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The widescreen option, as the console's own value
// ---------------------------------------------------------------------------

/// A session's option is the byte, and `PlaybackPolicy::widescreen` is the same
/// value seen as one bit: both paths must produce the same `TickInput`.
#[test]
fn session_display_option_agrees_with_the_policy_bit() -> io::Result<()> {
    use lycoris_engine::world::camera::{DisplayOption, SessionCamera};
    let session = SessionCamera::default();
    for (byte, widescreen) in [(0x01_u8, false), (0x03, true), (0xf0, false), (0xf2, true)] {
        let option = DisplayOption::from_config_byte(byte);
        if option.widescreen() != widescreen {
            return Err(io::Error::other(format!(
                "{byte:#04X} reads as widescreen {}",
                option.widescreen()
            )));
        }
        let from_option = session.tick_input_for_option(1.0, option, None, None, None);
        let from_policy = session.tick_input(1.0, widescreen, None, None, None);
        if from_option.display_mode != from_policy.display_mode {
            return Err(io::Error::other(format!(
                "{byte:#04X}: option gives {:?}, the policy bit gives {:?}",
                from_option.display_mode, from_policy.display_mode
            )));
        }
        if option.overlay_horizontal_scale().to_bits()
            != option.display_mode().overlay_horizontal_scale().to_bits()
        {
            return Err(io::Error::other("the option's overlay scale drifted"));
        }
    }
    // The default is the byte ten of the eleven software-renderer savestates
    // hold, not a zeroed one.
    if DisplayOption::default().config_byte != 0x01 {
        return Err(io::Error::other("the default option byte is not 0x01"));
    }
    if DisplayOption::from_policy(true).config_byte != 0x03 {
        return Err(io::Error::other("from_policy(true) is not 0x03"));
    }
    if DisplayOption::default().with_wide_display(true).config_byte != 0x03 {
        return Err(io::Error::other("with_wide_display(true) is not 0x03"));
    }
    Ok(())
}

#[test]
fn orbit_command_cursor_and_cut_semantics() -> io::Result<()> {
    use camera::{CameraRequest as R, decode_camera_command};
    let mut diagnostics = Vec::new();
    let operands = [
        0x000a001f,
        0.5f32.to_bits(),
        20f32.to_bits(),
        30f32.to_bits(),
        40f32.to_bits(),
        1f32.to_bits(),
        2f32.to_bits(),
        3f32.to_bits(),
        0.75f32.to_bits(),
        0.02f32.to_bits(),
        (-0.02f32).to_bits(),
        (-0.001f32).to_bits(),
    ];
    let requests = decode_camera_command(&command(0x52, 0x1e, &operands), &mut diagnostics)?;
    assert!(diagnostics.is_empty());
    assert!(matches!(
        requests[0],
        R::OrbitTransform {
            frames: 10,
            relative: true,
            yaw: Some(0.5),
            radius: Some(20.0),
            height: Some(30.0),
            distance: Some(40.0)
        }
    ));
    assert_eq!(requests[1], R::SetTargetPosition([1.0, 2.0, 3.0]));
    assert_eq!(requests[2], R::OrbitCollisionHeight(0.75));
    assert_eq!(requests[3], R::OrbitLimits([0.02, -0.02, 0.001]));
    assert_eq!(requests[4], R::HardCut);
    let acceleration = decode_camera_command(
        &command(0x52, 2, &[0xffff0001, 0.01f32.to_bits()]),
        &mut diagnostics,
    )?;
    assert!(!acceleration.contains(&R::HardCut));
    Ok(())
}

#[test]
fn command55_retains_authored_battle_posture_operand_and_coefficients() -> io::Result<()> {
    let decoded = camera::decode_camera_command(
        &command(
            0x55,
            1,
            &[
                0x3e,
                1.0f32.to_bits(),
                9953,
                0,
                (-100.0f32).to_bits(),
                0,
                0,
                0.5f32.to_bits(),
                0,
                100,
                (-f32::MAX).to_bits(),
                f32::MAX.to_bits(),
            ],
        ),
        &mut Vec::new(),
    )?;
    assert!(decoded.iter().any(|request| matches!(request, camera::CameraRequest::CapturePosture { euler, alternate_product: false } if *euler == [0.0, 0.5, 0.0])));
    assert!(decoded.iter().any(|request| matches!(
        request,
        camera::CameraRequest::CaptureCoefficient {
            coefficient: 1.0,
            duration: 0.0
        }
    )));
    Ok(())
}
