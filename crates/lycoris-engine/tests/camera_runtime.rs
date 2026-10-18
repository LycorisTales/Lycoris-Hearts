use lycoris_engine::camera_runtime::{
    self as camera, CameraDiagnostic, CameraLens, CameraMode, CameraSystem, CapturedObject,
    ControlPoint, Controller, DisplayMode, MoveFlags, MoveKind, MoveRecord, TickInput,
    VibrationNoise, VibrationVector,
};
use lycoris_engine::commands::DecodedCommand;
use lycoris_engine::movement::AutoRate;
use std::io;
use std::path::PathBuf;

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

/// Hand-derived from `hermite_coefficients`: with both tangents zero the
/// coefficients collapse to `3s^2 - 2s^3`, so a 1077 -> 1851 ramp over 240
/// frames passes through `1077 + 774 * (3s^2 - 2s^3)`.
#[test]
fn two_key_hermite_is_smoothstep() -> io::Result<()> {
    let controller = Controller::new(
        false,
        1,
        vec![
            ControlPoint::new(0.0, [1077.0, 0.0, 0.0]),
            ControlPoint::new(240.0, [1851.0, 0.0, 0.0]),
        ],
    )?;
    for frame in [1.0f32, 57.0, 141.0, 239.0] {
        let s = frame / 240.0;
        let expected = 1077.0 + 774.0 * ((3.0 * s * s) - (2.0 * s * s * s));
        close(controller.value(frame)[0], expected, 1e-6, "smoothstep")?;
    }

    close(controller.value(0.0)[0], 1077.0, 0.0, "start")?;
    close(controller.value(240.0)[0], 1851.0, 0.0, "end")?;
    close(controller.value(9999.0)[0], 1851.0, 0.0, "hold")?;
    Ok(())
}

/// The linear pool (flags bit 1) is a different curve, which is what makes the
/// bit worth modelling: at the quarter point the two differ by 63 units on the
/// same ramp.
#[test]
fn linear_pool_is_not_smoothstep() -> io::Result<()> {
    let points = vec![
        ControlPoint::new(0.0, [1077.0, 0.0, 0.0]),
        ControlPoint::new(240.0, [1851.0, 0.0, 0.0]),
    ];
    let linear = Controller::new(true, 1, points.clone())?;
    let hermite = Controller::new(false, 1, points)?;
    close(linear.value(60.0)[0], 1077.0 + 774.0 * 0.25, 1e-6, "linear")?;
    let difference = (linear.value(60.0)[0] - hermite.value(60.0)[0]).abs();
    if difference < 60.0 {
        return Err(io::Error::other(format!(
            "linear and hermite differ by only {difference}"
        )));
    }
    Ok(())
}

#[test]
fn calc_tangent_scalar_interior_key() -> io::Result<()> {
    let mut points = vec![
        ControlPoint::new(0.0, [0.0, 0.0, 0.0]),
        ControlPoint::new(10.0, [10.0, 0.0, 0.0]),
        ControlPoint::new(20.0, [40.0, 0.0, 0.0]),
    ];
    camera::calc_tangent_scalar(&mut points, false, false);
    close(points[1].tangent_in[0], 25.0, 0.0, "tangent in")?;
    close(points[1].tangent_out[0], 25.0, 0.0, "tangent out")?;
    close(points[0].tangent_out[0], 0.0, 0.0, "first zeroed")?;
    close(points[2].tangent_in[0], 0.0, 0.0, "last zeroed")?;

    let mut flat = vec![
        ControlPoint::new(0.0, [5.0, 0.0, 0.0]),
        ControlPoint::new(10.0, [5.0, 0.0, 0.0]),
        ControlPoint::new(20.0, [9.0, 0.0, 0.0]),
    ];
    camera::calc_tangent_scalar(&mut flat, false, false);
    close(flat[1].tangent_in[0], 0.0, 0.0, "flat tangent")?;
    Ok(())
}

#[test]
fn calc_tangent_vector_interior_key() -> io::Result<()> {
    let mut points = vec![
        ControlPoint::new(0.0, [0.0, 0.0, 0.0]),
        ControlPoint::new(10.0, [10.0, 0.0, 0.0]),
        ControlPoint::new(20.0, [10.0, 30.0, 0.0]),
    ];
    camera::calc_tangent_vector(&mut points, false, false);
    close(points[1].tangent_in[0], 7.5, 1e-6, "x")?;
    close(points[1].tangent_in[1], 7.5, 1e-6, "y")?;
    close(points[1].tangent_in[2], 0.0, 0.0, "z")?;
    Ok(())
}

#[test]
fn a_zero_frame_single_record_snaps() -> io::Result<()> {
    let mut system = scalar_system();
    system.move_camera_etc(
        MoveKind::CameraPosition,
        MoveFlags(0),
        &[MoveRecord::position([10, -20, 30], 0)],
    );
    if system.slot(MoveKind::CameraPosition).is_some() {
        return Err(io::Error::other("the snap path armed a slot"));
    }
    if system.mode() != CameraMode::None {
        return Err(io::Error::other("the snap path armed PtoP"));
    }
    close(system.camera().position[0], 10.0, 0.0, "x")?;
    close(system.camera().position[1], -20.0, 0.0, "y")?;
    close(system.camera().position[2], 30.0, 0.0, "z")?;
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
fn an_empty_record_list_cancels() -> io::Result<()> {
    let mut system = scalar_system();
    system.move_camera_etc(MoveKind::Fov, MoveFlags(0), &[MoveRecord::scalar(1.0, 30)]);
    system.move_camera_etc(MoveKind::Fov, MoveFlags(0), &[]);
    if system.slot(MoveKind::Fov).is_some() {
        return Err(io::Error::other("the cancel left a slot"));
    }
    Ok(())
}

#[test]
fn move_camera_etc2_record_shapes() -> io::Result<()> {
    let mut system = scalar_system();
    // One record: the captured value stays key 0 because info[0].frames != 0.
    system.move_camera_etc2(MoveKind::ZoomBase, MoveFlags(0), -1.0, 0.8, 10.0);
    let Some(rate) = system.slot(MoveKind::ZoomBase) else {
        return Err(io::Error::other("one-record form armed nothing"));
    };
    if rate.controller().points().len() != 2 {
        return Err(io::Error::other("one-record form did not prepend key 0"));
    }
    close(rate.end(), 10.0, 0.0, "end")?;
    // Two records: an explicit start, so still two keys but key 0 is the
    // authored value rather than the captured one.
    system.move_camera_etc2(MoveKind::ZoomBase, MoveFlags(0), 0.5, 0.8, 10.0);
    let Some(rate) = system.slot(MoveKind::ZoomBase) else {
        return Err(io::Error::other("two-record form armed nothing"));
    };
    close(rate.controller().points()[0].value[0], 0.5, 0.0, "key 0")?;
    // Cancel.
    system.move_camera_etc2(MoveKind::ZoomBase, MoveFlags(0), 0.5, 0.8, -1.0);
    if system.slot(MoveKind::ZoomBase).is_some() {
        return Err(io::Error::other("negative frames did not cancel"));
    }
    Ok(())
}

#[test]
fn zoom_kind_writes_the_base_and_the_camera_field() -> io::Result<()> {
    let mut system = scalar_system();
    system.move_camera_etc(
        MoveKind::ZoomBase,
        MoveFlags(0),
        &[MoveRecord::scalar(0.8, 0)],
    );
    close(system.zoom_base(), 0.8, 0.0, "zoom base")?;
    close(system.lens().scale_258, 0.8, 0.0, "+0x258")?;
    let frame = system.run(&TickInput::default())?;
    close(frame.scale_258, 0.8, 0.0, "after CalcSystemCameraZoom")?;
    Ok(())
}

#[test]
fn field_250_is_clamped_but_the_system_field_is_not() -> io::Result<()> {
    let mut system = scalar_system();
    system.move_camera_etc(
        MoveKind::Field250,
        MoveFlags(0),
        &[MoveRecord::scalar(0.25, 0)],
    );
    close(system.lens().field_250, 0.5, 0.0, "floor")?;
    system.move_camera_etc(
        MoveKind::Field250,
        MoveFlags(0),
        &[MoveRecord::scalar(100.0, 0)],
    );
    close(system.lens().field_250, 44.0, 0.0, "ceiling")?;
    // And through the slot loop, where the same two constants appear again.
    system.move_camera_etc(
        MoveKind::Field250,
        MoveFlags(2),
        &[MoveRecord::scalar(100.0, 1)],
    );
    system.run(&TickInput::default())?;
    close(system.lens().field_250, 44.0, 0.0, "loop ceiling")?;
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

/// Event 502/14's settled camera, read from the console savestate: the script
/// rolls `+0x214` to 0.6981317 and `CTargetObject::MakeMatrix` leaves this
/// world matrix at `+0x90`. The opposite roll sense tilts the view 80 degrees
/// away and brings a BigTree01 polygon inside the clip volume.
#[test]
fn a_rolled_look_at_matches_the_console_camera() -> io::Result<()> {
    let eye = [-2644.0, -542.0, -275.0];
    let forward = [0.956_783_35, 0.224_246_1, 0.185_146_78];
    let target = std::array::from_fn(|i| eye[i] + 1000.0 * forward[i]);
    let world = camera::look_at_world(eye, target, f32::from_bits(0x3f32_b8c4))?;
    let console = [
        [0.287_054_42, -0.046_533_62, 0.956_783_35, -2644.0],
        [-0.626_417_4, 0.746_535_1, 0.224_246_1, -542.0],
        [-0.724_707_3, -0.663_716_55, 0.185_146_78, -275.0],
    ];
    for (row, expected) in world.iter().zip(console.iter()) {
        for (value, expected) in row.iter().zip(expected.iter()) {
            close(*value, *expected, 1e-4, "console 502/14 camera")?;
        }
    }
    Ok(())
}

#[test]
fn look_at_basis_and_translation() -> io::Result<()> {
    let world = camera::look_at_world([1.0, 2.0, 3.0], [1.0, 2.0, 103.0], 0.0)?;
    let expected = [
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 2.0],
        [0.0, 0.0, 1.0, 3.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    for (row, expected_row) in world.iter().zip(expected.iter()) {
        for (value, expected_value) in row.iter().zip(expected_row.iter()) {
            close(*value, *expected_value, 1e-6, "look-at")?;
        }
    }

    let down = camera::look_at_world([0.0, 0.0, 0.0], [0.0, 100.0, 0.0], 0.0)?;
    close(down[1][2], 1.0, 1e-6, "forward is +Y")?;
    if camera::look_at_world([0.0; 3], [0.0; 3], 0.0).is_ok() {
        return Err(io::Error::other("a degenerate look-at was accepted"));
    }
    Ok(())
}

fn translation_matrix(position: [f32; 3]) -> camera::MatrixRows {
    [
        [1.0, 0.0, 0.0, position[0]],
        [0.0, 1.0, 0.0, position[1]],
        [0.0, 0.0, 1.0, position[2]],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

#[test]
fn the_shipped_capture_form_moves_nothing() -> io::Result<()> {
    let mut system = scalar_system();
    system.arm_capture(-1.0);
    system.set_camera_target_coefficient(1.0, 0.0);
    let input = TickInput {
        capture_source: Some(CapturedObject {
            world: translation_matrix([500.0, 500.0, 500.0]),
            ground_height: None,
        }),
        ..TickInput::default()
    };
    system.run(&input)?;
    close(system.target().position[2], 100.0, 0.0, "target held")?;
    Ok(())
}

#[test]
fn capture_coefficient_sense() -> io::Result<()> {
    let source = Some(CapturedObject {
        world: translation_matrix([10.0, 20.0, 30.0]),
        ground_height: None,
    });
    let mut snap = scalar_system();
    snap.arm_capture(-1.0);
    snap.set_capture_offset([0.0, 0.0, 0.0], false);
    // coefficient 1.0 -> +0xF0 = 0.
    snap.set_camera_target_coefficient(1.0, 0.0);
    close(snap.target_coefficient(), 0.0, 0.0, "+0xF0")?;
    snap.run(&TickInput {
        capture_source: source,
        ..TickInput::default()
    })?;
    close(snap.target().position[0], 10.0, 1e-6, "snapped x")?;
    close(snap.target().position[2], 30.0, 1e-6, "snapped z")?;

    let mut hold = scalar_system();
    hold.arm_capture(-1.0);
    hold.set_capture_offset([0.0, 0.0, 0.0], false);
    hold.set_camera_target_coefficient(0.0, 0.0);
    close(hold.target_coefficient(), 1.0, 0.0, "+0xF0")?;
    hold.run(&TickInput {
        capture_source: source,
        ..TickInput::default()
    })?;
    close(hold.target().position[2], 100.0, 1e-6, "held z")?;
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
fn target_y_clamp_runs_even_without_a_capture() -> io::Result<()> {
    let mut system = scalar_system();
    system.set_target_position([0.0, 500.0, 100.0]);
    system.set_target_y_clamp(-50.0, 50.0);
    system.run(&TickInput::default())?;
    close(system.target().position[1], 50.0, 0.0, "clamped high")?;
    system.set_target_position([0.0, -500.0, 100.0]);
    system.run(&TickInput::default())?;
    close(system.target().position[1], -50.0, 0.0, "clamped low")?;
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

/// A capture with no source reports rather than inventing a position.
#[test]
fn a_missing_capture_source_reports() -> io::Result<()> {
    let mut system = scalar_system();
    system.arm_capture(-1.0);
    system.run(&TickInput::default())?;
    if !system
        .diagnostics()
        .contains(&CameraDiagnostic::CaptureSourceUnavailable)
    {
        return Err(io::Error::other(
            "a missing capture source was not reported",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 4. Zoom and widescreen
// ---------------------------------------------------------------------------

#[test]
fn four_three_zoom_state() -> io::Result<()> {
    let mut system = scalar_system();
    system.move_camera_etc(
        MoveKind::ZoomBase,
        MoveFlags(0),
        &[MoveRecord::scalar(0.8, 0)],
    );
    let frame = system.run(&TickInput::default())?;
    close(frame.scale_258, 0.8, 0.0, "+0x258")?;
    close(
        frame.ratio_27c,
        camera::system_aspect(576, 416),
        0.0,
        "+0x27C",
    )?;
    Ok(())
}

#[test]
fn sixteen_nine_zoom_state() -> io::Result<()> {
    let mut system = scalar_system();
    system.lens_mut().angle_260 = f32::from_bits(0x3f30_e3b3);
    let input = TickInput {
        display_mode: DisplayMode::SixteenNine,
        ..TickInput::default()
    };
    let frame = system.run(&input)?;
    let half = system.lens().angle_260 / 2.0;
    let wide = (camera::WIDESCREEN_ANGLE_GAIN * half) / camera::ASPECT_FOUR_THIRDS;
    close(
        frame.scale_258,
        1.0 * (half.tan() / wide.tan()),
        1e-6,
        "+0x258",
    )?;
    close(
        frame.ratio_27c,
        camera::system_aspect(576, 416) * camera::WIDESCREEN_ASPECT_GAIN,
        1e-6,
        "+0x27C",
    )?;
    // The gain really is a different word from the one the aspect is built
    // with; if it were not, this module would be hiding a real difference.
    if camera::WIDESCREEN_ASPECT_GAIN.to_bits() == camera::ASPECT_FOUR_THIRDS.to_bits() {
        return Err(io::Error::other("the widescreen gain lost its ULP"));
    }
    Ok(())
}

#[test]
fn display_mode_reads_bit_one() -> io::Result<()> {
    if DisplayMode::from_config_byte(0x01) != DisplayMode::FourThree {
        return Err(io::Error::other("0x01 is not 4:3"));
    }
    if DisplayMode::from_config_byte(0x03) != DisplayMode::SixteenNine {
        return Err(io::Error::other("0x03 is not 16:9"));
    }
    if DisplayMode::from_config_byte(0xf0) != DisplayMode::FourThree {
        return Err(io::Error::other("0xF0 is not 4:3"));
    }
    Ok(())
}

#[test]
fn near_selection_follows_the_flag() -> io::Result<()> {
    let mut system = scalar_system();
    let auto = system.run(&TickInput::default())?;
    close(auto.near_z, auto.scale_x / 16.0, 1e-6, "auto near")?;
    close(auto.viewport_290[2], auto.near_z, 0.0, "resolved in place")?;
    system.lens_mut().flag_3dd = 0;
    system.lens_mut().viewport_290[2] = 77.0;
    let authored = system.run(&TickInput::default())?;
    close(authored.near_z, 77.0, 0.0, "authored near")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 5. Shake
// ---------------------------------------------------------------------------

#[test]
fn one_vibration_vector_drives_the_pivot() -> io::Result<()> {
    let mut vector = VibrationVector {
        attribute: 0x02,
        life: 3.0,
        frequency: 1.0,
        amplitude: 10.0,
        ..VibrationVector::default()
    };
    let mut noise = VibrationNoise(0);
    let mut diagnostics = Vec::new();
    if !vector.run(1.0, &mut noise, &mut diagnostics) {
        return Err(io::Error::other("a live vector reported dead"));
    }
    close(vector.phase, 1.0, 0.0, "phase")?;
    close(vector.life, 2.0, 0.0, "life")?;
    close(vector.output[0], 0.0, 0.0, "x untouched")?;
    close(vector.output[1], 8.414_71, 1e-6, "native polynomial y")?;
    close(vector.output[2], 0.0, 0.0, "z untouched")?;
    if !diagnostics.is_empty() {
        return Err(io::Error::other(
            "native vibration emitted an approximation diagnostic",
        ));
    }
    // The life reaches zero and the manager drops it.
    vector.run(1.0, &mut noise, &mut diagnostics);
    vector.run(1.0, &mut noise, &mut diagnostics);
    if vector.run(1.0, &mut noise, &mut diagnostics) {
        return Err(io::Error::other("a dead vector reported live"));
    }
    Ok(())
}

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

#[test]
fn the_screen_shake_fields_stay_zero() -> io::Result<()> {
    let mut system = scalar_system();
    system.push_vibration(
        VibrationVector {
            attribute: 0x07,
            life: 10.0,
            frequency: 1.0,
            amplitude: 4.0,
            ..VibrationVector::default()
        },
        false,
    );
    let frame = system.run(&TickInput::default())?;
    close(frame.shake_3f0, 0.0, 0.0, "+0x3F0")?;
    close(frame.shake_3f4, 0.0, 0.0, "+0x3F4")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 6. Mode dispatch and diagnostics
// ---------------------------------------------------------------------------

#[test]
fn unported_modes_report_instead_of_posing() -> io::Result<()> {
    let mut system = scalar_system();
    system.move_camera_rail(true, 0.0).unwrap();
    if system.mode() != CameraMode::Rail {
        return Err(io::Error::other("MoveCameraRail did not arm mode 3"));
    }
    system.run(&TickInput::default())?;
    if !system
        .diagnostics()
        .contains(&CameraDiagnostic::RailPoseUnavailable)
    {
        return Err(io::Error::other("a rail tick without a pose was silent"));
    }
    let mut chara = scalar_system();
    chara.set_character_position_mode();
    chara.run(&TickInput::default())?;
    if !chara
        .diagnostics()
        .contains(&CameraDiagnostic::CharacterPositionModeUnported)
    {
        return Err(io::Error::other("mode 5 was silent"));
    }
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
    camera::decode_camera_command(&command(0x51, 0x02, &[]), &mut refusals)?;
    if !refusals.contains(&CameraDiagnostic::SetModeRefused(2)) {
        return Err(io::Error::other("0x51 mode 2 was not refused"));
    }
    Ok(())
}

#[test]
fn the_shipped_capture_command_decodes() -> io::Result<()> {
    let mut diagnostics = Vec::new();
    let requests = camera::decode_camera_command(
        &command(0x55, 0x01, &[0x0000_0000, 0xbf80_0000, 0x0000_26ac]),
        &mut diagnostics,
    )?;
    if requests
        != vec![camera::CameraRequest::CaptureTarget {
            coefficient: -1.0,
            character: 0x26ac,
            variant: 0,
        }]
    {
        return Err(io::Error::other("0x55 decode"));
    }
    // The single outlier, file 811 script 2: flags 0x06 adds the offset with
    // the rotate bit.
    let outlier = camera::decode_camera_command(
        &command(
            0x55,
            0x01,
            &[
                0x0000_0006,
                0xbf80_0000,
                0x0000_26ac,
                0x0000_0000,
                0xc2f0_0000,
                0x41f0_0000,
            ],
        ),
        &mut diagnostics,
    )?;
    if outlier.len() != 2 {
        return Err(io::Error::other("0x55 flags 0x06 word count"));
    }
    let Some(camera::CameraRequest::CaptureOffset { offset, rotate }) = outlier.get(1) else {
        return Err(io::Error::other("0x55 offset"));
    };
    if *offset != [0.0, -120.0, 30.0] || !*rotate {
        return Err(io::Error::other("0x55 offset payload"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 8. Engine evidence: the extracted savestates
// ---------------------------------------------------------------------------

/// EE physical RAM, which `eeMemory.bin` is a straight image of.
const EE_RAM_BYTES: usize = 32 * 1024 * 1024;

const DEBUG_CAMERA_CTOR: (u32, u32) = (0x001c_74c0, 0x27bd_ffd0);

const CAMERA_MANAGER_POINTER: u32 = 0x003b_0ce8;

const BACKGROUND_POINTER: u32 = 0x003b_2ce8;

const CDB_POINTER: u32 = 0x003b_0d38;

const CONFIG_POINTER: u32 = 0x003b_2664;

struct Memory(Vec<u8>);

impl Memory {
    fn open(path: &std::path::Path) -> io::Result<Self> {
        let bytes = std::fs::read(path)?;
        if bytes.len() != EE_RAM_BYTES {
            return Err(io::Error::other(format!(
                "{} is {} bytes, not a 32 MiB EE image",
                path.display(),
                bytes.len()
            )));
        }
        Ok(Self(bytes))
    }

    fn slice(&self, address: u32, length: usize) -> io::Result<&[u8]> {
        let start = address as usize;
        self.0
            .get(start..start + length)
            .ok_or_else(|| io::Error::other(format!("{address:#010X} is outside EE RAM")))
    }

    fn u32_at(&self, address: u32) -> io::Result<u32> {
        let bytes = self.slice(address, 4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn i16_at(&self, address: u32) -> io::Result<i16> {
        let bytes = self.slice(address, 2)?;
        Ok(i16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u8_at(&self, address: u32) -> io::Result<u8> {
        Ok(self.slice(address, 1)?[0])
    }

    fn f32_at(&self, address: u32) -> io::Result<f32> {
        Ok(f32::from_bits(self.u32_at(address)?))
    }

    fn floats(&self, address: u32, count: usize) -> io::Result<Vec<f32>> {
        (0..count)
            .map(|index| self.f32_at(address + (index as u32) * 4))
            .collect()
    }

    fn vector3(&self, address: u32) -> io::Result<[f32; 3]> {
        Ok([
            self.f32_at(address)?,
            self.f32_at(address + 4)?,
            self.f32_at(address + 8)?,
        ])
    }

    fn quad(&self, address: u32) -> io::Result<[f32; 4]> {
        Ok([
            self.f32_at(address)?,
            self.f32_at(address + 4)?,
            self.f32_at(address + 8)?,
            self.f32_at(address + 12)?,
        ])
    }
}

fn savestate(stem: &str) -> io::Result<PathBuf> {
    crate::common::references::path(&format!("{stem}/eeMemory.bin"))
}

fn inverse_rotate(world: &camera::MatrixRows) -> camera::MatrixRows {
    let mut out = [[0.0f32; 4]; 4];
    for row in 0..3 {
        for column in 0..3 {
            out[row][column] = world[column][row];
        }
        out[row][3] = -(world[0][row] * world[0][3]
            + world[1][row] * world[1][3]
            + world[2][row] * world[2][3]);
    }
    out[3] = [0.0, 0.0, 0.0, 1.0];
    out
}

fn check_savestate(stem: &str, expected_mode: CameraMode) -> io::Result<()> {
    let path = savestate(stem)?;
    let memory = Memory::open(&path)?;
    if memory.u32_at(DEBUG_CAMERA_CTOR.0)? != DEBUG_CAMERA_CTOR.1 {
        println!(
            "skipping {stem}: the code at {:#010X} is not the debug build's camera constructor",
            DEBUG_CAMERA_CTOR.0
        );
        return Ok(());
    }
    let background = memory.u32_at(BACKGROUND_POINTER)?;
    let system_address = memory.u32_at(background + 0x1514)?;
    let manager = memory.u32_at(CAMERA_MANAGER_POINTER)?;
    let camera_address = memory.u32_at(manager + 0x94)?;
    let target_address = memory.u32_at(system_address + 0x14)?;
    let cdb = memory.u32_at(CDB_POINTER)?;
    let screen = [memory.i16_at(cdb + 0x3c6c)?, memory.i16_at(cdb + 0x3c6e)?];
    let config = memory.u8_at(memory.u32_at(CONFIG_POINTER)?)?;

    let mut system = CameraSystem::new();
    system.set_camera_position(memory.vector3(camera_address + 0x20)?);
    system.set_target_position(memory.vector3(target_address + 0x20)?);
    // The pivot translation is the position-vibration accumulator; both lists
    // are empty in every extracted state, so it stays what the state carries.
    let mode_byte = memory.u8_at(system_address)?;
    let Some(mode) = CameraMode::from_byte(mode_byte) else {
        return Err(io::Error::other(format!(
            "{stem}: mode byte {mode_byte} is outside the dispatch table"
        )));
    };
    if mode != expected_mode {
        return Err(io::Error::other(format!(
            "{stem}: mode byte is {mode:?}, not the expected {expected_mode:?}"
        )));
    }
    let lens = CameraLens {
        roll_214: memory.f32_at(camera_address + 0x214)?,
        distance_244: memory.f32_at(camera_address + 0x244)?,
        field_250: memory.f32_at(camera_address + 0x250)?,
        scale_254: memory.f32_at(camera_address + 0x254)?,
        scale_258: memory.f32_at(camera_address + 0x258)?,
        angle_260: memory.f32_at(camera_address + 0x260)?,
        field_274: memory.f32_at(camera_address + 0x274)?,
        ratio_27c: memory.f32_at(camera_address + 0x27c)?,
        viewport_290: memory.quad(camera_address + 0x290)?,
        viewport_2a0: memory.quad(camera_address + 0x2a0)?,
        flag_3dd: memory.u8_at(camera_address + 0x3dd)?,
        track_3de: memory.u8_at(camera_address + 0x3de)? != 0,
        manager_3e0: memory.u8_at(camera_address + 0x3e0)? != 0,
        manager_3e1: memory.u8_at(camera_address + 0x3e1)? != 0,
    };
    *system.lens_mut() = lens;

    system.move_camera_etc(
        MoveKind::ZoomBase,
        MoveFlags(0),
        &[MoveRecord::scalar(memory.f32_at(system_address + 0x04)?, 0)],
    );
    if mode == CameraMode::Rail {
        system.move_camera_rail(true, 0.0).unwrap();
    }

    let frame = system.run(&TickInput {
        sync_count: 1.0,
        screen,
        display_mode: DisplayMode::from_config_byte(config),
        capture_source: None,
        rail: None,
        animation: None,
    })?;

    if mode == CameraMode::Rail
        && !system
            .diagnostics()
            .contains(&CameraDiagnostic::RailPoseUnavailable)
    {
        return Err(io::Error::other(format!(
            "{stem}: a rail state ran without reporting the missing pose"
        )));
    }

    // +0x278 / +0x27C / +0x298 / +0x258.
    close(
        frame.scale_x,
        memory.f32_at(camera_address + 0x278)?,
        1e-6,
        &format!("{stem} +0x278"),
    )?;
    close(
        frame.ratio_27c,
        memory.f32_at(camera_address + 0x27c)?,
        1e-6,
        &format!("{stem} +0x27C"),
    )?;
    close(
        frame.scale_y,
        memory.f32_at(camera_address + 0x27c)? * memory.f32_at(camera_address + 0x278)?,
        1e-6,
        &format!("{stem} sy"),
    )?;
    close(
        frame.near_z,
        memory.f32_at(camera_address + 0x298)?,
        1e-6,
        &format!("{stem} +0x298"),
    )?;
    close(
        frame.scale_258,
        memory.f32_at(camera_address + 0x258)?,
        1e-6,
        &format!("{stem} +0x258"),
    )?;

    close(
        system.lens().distance_244,
        memory.f32_at(camera_address + 0x244)?,
        1e-6,
        &format!("{stem} +0x244"),
    )?;

    // +0x90 and +0x2C0.
    let recorded_world = memory.floats(camera_address + 0x90, 16)?;
    for (index, value) in frame.world.iter().flatten().enumerate() {
        close(
            *value,
            recorded_world[index],
            1e-6,
            &format!("{stem} +0x90[{index}]"),
        )?;
    }
    let view = inverse_rotate(&frame.world);
    let recorded_view = memory.floats(camera_address + 0x2c0, 16)?;
    for (index, value) in view.iter().flatten().enumerate() {
        close(
            *value,
            recorded_view[index],
            1e-6,
            &format!("{stem} +0x2C0[{index}]"),
        )?;
    }
    println!(
        "{stem}: mode {mode:?}, config byte {config:#04X}, sx {} near {} aspect {}",
        frame.scale_x, frame.near_z, frame.ratio_27c
    );
    Ok(())
}

/// State 4: map 312 in 4:3, mode 3 (rail), configuration byte `0x01`.
#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn savestate_map312_four_three() -> io::Result<()> {
    check_savestate("rail-camera", CameraMode::Rail)
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn savestate_map312_sixteen_nine() -> io::Result<()> {
    check_savestate("rail-camera-wide", CameraMode::Rail)
}

/// State 5: `EventNum(500,13)` mid-scene on map 6, mode 0, `zoom_base = 0.8`
/// and a settled `+0x254` of 1.19999504 — a cutscene lens, not a field one.
#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn savestate_cutscene_mid_scene() -> io::Result<()> {
    check_savestate("scripted-camera", CameraMode::None)
}

// ---------------------------------------------------------------------------
// The widescreen option, as the console's own value
// ---------------------------------------------------------------------------

#[test]
fn set_config_wide_display_writes_one_bit() -> io::Result<()> {
    let cases = [
        (0x01_u8, false, 0x01_u8),
        (0x01, true, 0x03),
        (0x03, false, 0x01),
        (0x03, true, 0x03),
        (0xf0, true, 0xf2),
        (0xff, false, 0xfd),
    ];
    for (base, on, expected) in cases {
        let mode = if on {
            DisplayMode::SixteenNine
        } else {
            DisplayMode::FourThree
        };
        let written = mode.config_byte(base);
        if written != expected {
            return Err(io::Error::other(format!(
                "set config wide display({on}) on {base:#04X} gives {written:#04X}, not {expected:#04X}"
            )));
        }
        if DisplayMode::from_config_byte(written) != mode {
            return Err(io::Error::other(format!(
                "{written:#04X} does not read back as {mode:?}"
            )));
        }
    }
    Ok(())
}

#[test]
fn overlay_scale_and_attribute_follow_the_option() -> io::Result<()> {
    if DisplayMode::FourThree.overlay_horizontal_scale().to_bits() != 1.0_f32.to_bits() {
        return Err(io::Error::other(
            "4:3 must leave gpCPrimGrp+0x118 at primitive group initialize's 1.0",
        ));
    }
    if DisplayMode::SixteenNine
        .overlay_horizontal_scale()
        .to_bits()
        != 0x3f3f_d9a1
    {
        return Err(io::Error::other("16:9 must install 0x3F3FD9A1"));
    }
    // The word is close to 3/4 and is not 3/4: it is the engine's own literal.
    if camera::OVERLAY_WIDE_SCALE == 0.75 {
        return Err(io::Error::other("0x3F3FD9A1 is not 3/4"));
    }

    for (base, wide) in [
        (0x4000_0000_u32, 0x4800_0000_u32),
        (0x5000_0000, 0x5800_0000),
    ] {
        if DisplayMode::FourThree.overlay_attribute(base) != base {
            return Err(io::Error::other("4:3 must not set the wide attribute bit"));
        }
        if DisplayMode::SixteenNine.overlay_attribute(base) != wide {
            return Err(io::Error::other(format!(
                "16:9 must OR {:#010X} into {base:#010X}",
                camera::OVERLAY_WIDE_ATTRIBUTE
            )));
        }
    }
    Ok(())
}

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

/// The projection difference the option makes, on the savestates' own lens:
/// only `+0x258` and `+0x27C` move, and the window `+0x290`/`+0x2A0` — the GS
/// `XYOFFSET` and `SCISSOR` — does not.
#[test]
fn the_option_moves_the_lens_and_not_the_window() -> io::Result<()> {
    let mut system = scalar_system();
    let four_three = system.run(&TickInput {
        display_mode: DisplayMode::FourThree,
        ..TickInput::default()
    })?;
    let wide = system.run(&TickInput {
        display_mode: DisplayMode::SixteenNine,
        ..TickInput::default()
    })?;
    if wide.viewport_290[0] != four_three.viewport_290[0]
        || wide.viewport_290[1] != four_three.viewport_290[1]
        || wide.viewport_2a0[0] != four_three.viewport_2a0[0]
        || wide.viewport_2a0[1] != four_three.viewport_2a0[1]
    {
        return Err(io::Error::other(
            "the GS window moved; no CDB function reads the widescreen bit",
        ));
    }
    if wide.angle_260 != four_three.angle_260 {
        return Err(io::Error::other("the option must not touch +0x260"));
    }
    close(
        wide.ratio_27c,
        four_three.ratio_27c * camera::WIDESCREEN_ASPECT_GAIN,
        1e-6,
        "+0x27C gain",
    )?;
    // The zoom shrinks the horizontal scale, because the half-angle widened.
    if wide.scale_x >= four_three.scale_x {
        return Err(io::Error::other(
            "the widescreen zoom must reduce sx: the half-angle is (16/9)/(4/3) times wider",
        ));
    }
    // sy = ratio * sx, so the vertical scale is the product of the two changes.
    close(
        wide.scale_y,
        wide.ratio_27c * wide.scale_x,
        1e-6,
        "sy = ratio * sx",
    )?;
    Ok(())
}

#[test]
fn orbit_acceleration_fractional_steps_and_fixed_height() -> io::Result<()> {
    let mut camera = CameraSystem::new();
    camera.set_camera_position([0.0, -80.0, 100.0]);
    camera.set_target_position([0.0, -147.0, 0.0]);
    camera.orbit.limits = [0.02, -0.02, 0.001];
    camera.set_orbit_mode(1, false);
    camera.orbit.set_yaw(0.01, u16::MAX);
    let mut input = TickInput {
        sync_count: 0.5,
        ..Default::default()
    };
    let initial = camera.orbit.yaw;
    camera.run(&input)?;
    assert_eq!(camera.orbit.yaw, initial);
    camera.run(&input)?;
    assert_eq!(
        camera.orbit.yaw,
        camera::orbit::wrap(camera::r5900::add(initial, 0.01))
    );
    assert_eq!(
        camera.orbit.velocity, 0.01,
        "acceleration suppresses friction for one whole step"
    );
    input.sync_count = 1.0;
    let frame = camera.run_with_orbit_scene(&input, |_, _, _| Ok((25.0, None)))?;
    assert_eq!(
        frame.eye[1], -55.0,
        "flag 1 offsets local eye height from Root, not target"
    );
    assert_eq!(camera.orbit.velocity, camera::r5900::sub(0.01, 0.001));
    let saved = camera.clone();
    let frame = camera.run(&input)?;
    let mut restored = saved;
    assert_eq!(restored.run(&input)?, frame);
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
fn orbit_dimensions_and_collision_follow_native_paths() -> io::Result<()> {
    let mut orbit = camera::orbit::OrbitCamera::default();
    orbit.flags = 3;
    orbit.yaw = 0.0;
    orbit.radius = 100.0;
    orbit.height = -20.0;
    orbit.set_dimensions(Some(200.0), Some(-40.0), None, 4);
    orbit.advance(2.0);
    assert_eq!(orbit.radius, 150.0);
    assert_eq!(orbit.height, -30.0);
    let eye = orbit.pose([0.0, -100.0, 0.0], |flags, _, _| {
        assert_eq!(flags, 3);
        Ok((10.0, Some([0.0, 0.0, 75.0])))
    })?;
    assert_eq!(eye, [0.0, -5.0, 75.0]);
    orbit.set_dimensions(None, None, Some(100.0), 0);
    assert!((orbit.radius.hypot(orbit.height) - 100.0).abs() < 0.0001);
    Ok(())
}

#[test]
fn orbit_target_rotation_brakes_across_angle_wrap() {
    let mut orbit = camera::orbit::OrbitCamera::default();
    orbit.yaw = 6.2;
    orbit.limits = [0.05, -0.05, 0.002];
    orbit.set_yaw(0.2, 30);
    let mut moved = false;
    for _ in 0..120 {
        let previous = orbit.yaw;
        orbit.advance(1.0);
        moved |= previous != orbit.yaw;
    }
    assert!(moved);
    assert!((camera::orbit::wrap(orbit.yaw) - 0.2).abs() < 0.000001);
    assert_eq!(orbit.velocity, 0.0);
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
