use super::{CameraDiagnostic, CameraLook, CameraSystem, CapturedObject, MatrixRows, TickInput};
use std::io;

/// A quarter turn about y at `translation`: local +z lies along world -x.
fn quarter_turn(translation: [f32; 3]) -> MatrixRows {
    [
        [0.0, 0.0, 1.0, translation[0]],
        [0.0, 1.0, 0.0, translation[1]],
        [-1.0, 0.0, 0.0, translation[2]],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn unturned(translation: [f32; 3]) -> MatrixRows {
    let mut world = crate::dynamics::IDENTITY;
    for (row, value) in translation.into_iter().enumerate() {
        world[row][3] = value;
    }
    world
}

fn captured(world: MatrixRows) -> TickInput {
    TickInput {
        capture_source: Some(CapturedObject {
            world,
            ground_height: None,
        }),
        ..TickInput::default()
    }
}

fn near(actual: [f32; 3], expected: [f32; 3], what: &str) -> io::Result<()> {
    if actual
        .into_iter()
        .zip(expected)
        .all(|(actual, expected)| (actual - expected).abs() <= 1e-5)
    {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{what}: {actual:?} against {expected:?}"
        )))
    }
}

/// CameraProcess_CharaPos 278960: the camera takes the capture's +0x10
/// (source translation plus the unrotated offset) and FromMatrix of its +0x50
/// source matrix, with +0x210 and +0x208 zeroed. A quarter turn about y is
/// the quaternion (0, -sin 45, 0, cos 45), whose +z column is (1, 0, 0), so
/// the view looks one unit along +x from the eye. The second Run has no rate
/// to run down: the camera is on the new capture at once.
#[test]
fn chara_pos_puts_the_camera_on_the_capture_with_its_matrix_posture() -> io::Result<()> {
    let mut system = CameraSystem::new();
    system.bind_camera_target(true)?;
    system.arm_capture(-1.0);
    system.set_capture_offset([10.0, 20.0, 30.0], false);
    system.set_character_position_mode();

    let first = system.run(&captured(quarter_turn([100.0, 0.0, 200.0])))?;
    assert_eq!(first.eye, [110.0, 20.0, 230.0]);
    near(first.target, [111.0, 20.0, 230.0], "first target")?;
    let rows = [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]];
    for (row, expected) in rows.into_iter().enumerate() {
        let [x, y, z, w] = first.world[row];
        near([x, y, z], expected, "first basis row")?;
        assert_eq!(w, first.eye[row]);
    }
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let Some(posture) = system.camera().posture else {
        return Err(io::Error::other("the camera has no posture"));
    };
    near(
        [posture[0], posture[1], posture[2]],
        [0.0, -half, 0.0],
        "posture xyz",
    )?;
    assert!((posture[3] - half).abs() <= 1e-6);
    assert_eq!(system.camera_look(), CameraLook::Posture);
    assert!(!system.camera_has_parent());
    assert!(
        !system
            .diagnostics()
            .contains(&CameraDiagnostic::CharacterPositionModeUnported)
    );

    let second = system.run(&captured(unturned([150.0, -5.0, 260.0])))?;
    assert_eq!(second.eye, [160.0, 15.0, 290.0]);
    assert_eq!(second.target, [160.0, 15.0, 291.0]);
    assert_eq!(system.camera().posture, Some([0.0, 0.0, 0.0, 1.0]));
    Ok(())
}

/// Capture 291904 returns before Capture_sub once +0x0C has run out, leaving
/// +0x10 and +0x50 as they were; CharaPos still reads both every Run.
#[test]
fn chara_pos_holds_the_last_capture_once_its_life_ran_out() -> io::Result<()> {
    let mut system = CameraSystem::new();
    system.arm_capture(1.0);
    system.set_capture_offset([0.0; 3], false);
    system.set_character_position_mode();
    let first = system.run(&captured(quarter_turn([1.0, 2.0, 3.0])))?;
    assert_eq!(first.eye, [1.0, 2.0, 3.0]);
    assert_eq!(system.capture().life_0c, 0.0);
    let second = system.run(&captured(unturned([50.0, 60.0, 70.0])))?;
    assert_eq!(second.eye, [1.0, 2.0, 3.0]);
    assert_eq!(second.world, first.world);
    Ok(())
}

/// Command_55's Initialize 291A40 and SetTargetCharacter 2911BC make +0x50
/// the unit matrix and leave +0x10; with no position enabled Calculate
/// 29161C skips +0x10, while Capture_sub still copies the matrix.
#[test]
fn rearming_the_capture_keeps_its_position_and_takes_the_new_matrix() -> io::Result<()> {
    let mut system = CameraSystem::new();
    system.arm_capture(-1.0);
    system.set_capture_offset([10.0, 20.0, 30.0], false);
    system.set_character_position_mode();
    system.run(&captured(unturned([100.0, 0.0, 200.0])))?;

    system.arm_capture(-1.0);
    assert_eq!(system.capture().position_10, [110.0, 20.0, 230.0, 0.0]);
    assert_eq!(system.capture().matrix_50, crate::dynamics::IDENTITY);
    let frame = system.run(&captured(quarter_turn([7.0, 8.0, 9.0])))?;
    assert_eq!(frame.eye, [110.0, 20.0, 230.0]);
    near(frame.target, [111.0, 20.0, 230.0], "re-armed target")?;
    Ok(())
}

/// Capture 2919C0..2919DC: when Capture_sub finds no character (returns -1)
/// +0x50 becomes the unit matrix and +0x10/+0x30 are zeroed (+0x3C = 1.0);
/// Calculate 291600 then still adds the offset lanes to the unit matrix's
/// zero translation, and the life still counts down (2919E8..291A08).
/// CharaPos therefore puts the camera on the bare offset with a unit posture.
#[test]
fn chara_pos_without_a_character_stands_on_the_bare_offset() -> io::Result<()> {
    let mut system = CameraSystem::new();
    system.arm_capture(2.0);
    system.set_capture_offset([10.0, 20.0, 30.0], false);
    system.set_character_position_mode();
    let first = system.run(&TickInput {
        sync_count: 1.0,
        ..captured(quarter_turn([100.0, 0.0, 200.0]))
    })?;
    assert_eq!(first.eye, [110.0, 20.0, 230.0]);

    let missing = TickInput {
        sync_count: 1.0,
        capture_source: None,
        ..TickInput::default()
    };
    let second = system.run(&missing)?;
    assert_eq!(second.eye, [10.0, 20.0, 30.0]);
    assert_eq!(second.target, [10.0, 20.0, 31.0]);
    assert_eq!(system.capture().matrix_50, crate::dynamics::IDENTITY);
    assert_eq!(system.capture().posture_30, [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(system.capture().life_0c, 0.0);
    assert_eq!(system.capture().flags_05 & 0x10, 0);
    assert_eq!(system.camera().posture, Some([0.0, 0.0, 0.0, 1.0]));
    Ok(())
}
