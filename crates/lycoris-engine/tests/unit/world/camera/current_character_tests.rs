use super::{resolve_capture_character, resolve_capture_target};
use crate::{
    actors::CreateOutcome,
    camera_runtime::CameraMode,
    commands::{DecodedCommand, request::RequestOrigin},
    flags::EventFlags,
    interpreter::Interpreter,
    placement::Vector3,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use lycoris_core::GameBuild;
use std::io;

#[test]
fn capture_target_resolves_current_character_and_preserves_literals() {
    assert_eq!(resolve_capture_character(0x26AC, 1), 1);
    assert_eq!(resolve_capture_character(280, 1), 280);
    assert_eq!(resolve_capture_target((0, 0), (280, 3), 1), (280, 3));
    assert_eq!(resolve_capture_target((0, 0), (0x26AC, 0), 1), (1, 0));
    assert_eq!(resolve_capture_target((1146, 2), (280, 3), 1), (1146, 2));
}

struct NoScene;
impl EventAssets for NoScene {}

fn capture(world: &mut World, argument: u8, operands: &[u32]) -> io::Result<()> {
    world.camera_command(
        &mut NoScene,
        RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 3,
            script: 1,
        },
        &DecodedCommand {
            offset: 0,
            header: 0,
            opcode: 0x55,
            argument,
            keep_going: false,
            operand_count: operands.len() as u8,
            operands: operands.to_vec(),
        },
    )
}

#[test]
fn capture_request_uses_script_defaults_and_zero_coefficient_clears_source() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.slot_defaults = (0x26AC, 0);
    // Source sand fall form: no explicit character, indefinite life and offset.
    capture(&mut world, 0, &[6, (-1.0f32).to_bits(), 0, 0, 0])?;
    assert_eq!(world.camera_system.capture_character, Some((1, 0)));
    assert!(world.camera_system.wants_capture_source());
    world.slot_defaults = (280, 3);
    capture(&mut world, 1, &[0, (-1.0f32).to_bits(), 0])?;
    assert_eq!(world.camera_system.capture_character, Some((280, 3)));
    capture(&mut world, 1, &[0, (-1.0f32).to_bits(), 0x0002_047a])?;
    assert_eq!(world.camera_system.capture_character, Some((1146, 2)));
    capture(&mut world, 0, &[0, 0])?;
    assert_eq!(world.camera_system.capture_character, None);
    assert_eq!(world.camera_system.system.capture().life_0c, 0.0);
    assert!(!world.camera_system.wants_capture_source());
    // Capture clearing does not change the separately selected camera mode.
    assert_eq!(world.camera_system.system.mode(), CameraMode::None);
    Ok(())
}

fn run_script_capture(
    world: &mut World,
    defaults: (u16, u16),
    subject: u32,
    commands: &[u32],
) -> io::Result<()> {
    let payload = [0x0144_5645, 0, 0]
        .into_iter()
        .chain(commands.iter().copied())
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    interpreter.context.build = GameBuild::Usa;
    let random = interpreter.random.clone();
    let outcome = interpreter.set_prepared_script_number(
        &mut WorldHost {
            world,
            assets: &mut NoScene,
        },
        payload.into(),
        1,
        1,
        defaults.0,
        defaults.1,
        0.0,
    )?;
    // USA State_ProvisionalStart3D1C18/+20 publishes the subject into
    // battle-script1 local0; this is the prerequisite for its9953 operands.
    interpreter
        .slot_mut(outcome.slot.unwrap())
        .unwrap()
        .values
        .local[0] = subject;
    interpreter.run(&mut WorldHost {
        world,
        assets: &mut NoScene,
    })?;
    assert_eq!(interpreter.random, random);
    assert!(world.accuracy_fault.is_none());
    Ok(())
}

#[test]
fn authored_battle_capture_follows_the_local_subject_and_keeps_fighters_in_frame() -> io::Result<()>
{
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(jack) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("camera fixture actor was not created"));
    };
    // Native GetWorldMatrix requires the character's attached model. The
    // root-only fixture has no node asset, but must represent a live model.
    world.actors.get_mut(jack).unwrap().data_attached = true;
    let jack_position = [587.0, 0.0, 79.0];
    let ant_position = [563.24414, -54.697517, 111.18168];
    world.actors.get_mut(jack).unwrap().placement.position =
        Vector3::new(jack_position[0], jack_position[1], jack_position[2]);
    // The published GPU04 battle camera and factual fighter positions.
    // With capture unresolved, both centres lie outside its native window.
    world
        .camera_system
        .system
        .set_camera_position([-6.847057, -600.0, -1304.576]);
    world
        .camera_system
        .system
        .set_target_position([-6.869095, -100.0, 3.0936127]);
    world.camera_system.system.lens_mut().angle_260 = 0.63257223;
    world.run_camera(&mut NoScene, 1.0)?;
    let before = world.camera_system.frame.unwrap();
    for position in [jack_position, ant_position] {
        let screen = crate::world::battle_conversation::project_native_point(
            &before,
            position,
            [576.0, 416.0],
        )?;
        assert!(screen[0].abs() > 320.0);
    }
    run_script_capture(
        &mut world,
        (0, 0),
        1,
        &[
            // Exact USA global8001/1+03CC SC55 and subsequent SC51/SC52.
            0x8001_0955,
            0x32,
            0xbf80_0000,
            0x26e1,
            0,
            0xc2c8_0000,
            0,
            0x001e_0028,
            0xc348_0000,
            0,
            0x8031_0051,
            0x8002_0252,
            3,
            0x4049_0fdb,
            0,
        ],
    )?;
    assert_eq!(world.camera_system.capture_character, Some((1, 0)));
    assert_eq!(world.camera_system.system.mode(), CameraMode::Rlh);
    for _ in 0..48 {
        world.run_camera(&mut NoScene, 1.0)?;
    }
    let followed = world.camera_system.frame.unwrap();
    assert!(world.camera_system.stats.capture_resolutions >= 48);
    assert!((followed.target[0] - jack_position[0]).abs() < 0.01);
    assert!((followed.target[2] - jack_position[2]).abs() < 0.01);
    assert_eq!(followed.target[1], -100.0);
    assert!(followed.eye[0] > 580.0);
    for position in [jack_position, ant_position] {
        let screen = crate::world::battle_conversation::project_native_point(
            &followed,
            position,
            [576.0, 416.0],
        )?;
        assert!(screen[0].abs() < 320.0 && screen[1].abs() < 240.0);
    }
    world.actors.get_mut(jack).unwrap().placement.position.x += 120.0;
    world.run_camera(&mut NoScene, 1.0)?;
    let moved = world.camera_system.frame.unwrap();
    assert!(moved.target[0] > followed.target[0] + 40.0);
    assert!(moved.eye[0] > followed.eye[0] + 40.0);
    Ok(())
}

#[test]
fn script_capture_keeps_the_packed_local_variant_and_does_not_reapply_defaults() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let words = [0x8001_0355, 0, 0xbf80_0000, 0x26e1, 0];
    run_script_capture(&mut world, (280, 3), 1 | (17 << 16), &words)?;
    assert_eq!(world.camera_system.capture_character, Some((1, 17)));
    run_script_capture(&mut world, (280, 3), 0, &words)?;
    assert_eq!(world.camera_system.capture_character, None);
    run_script_capture(&mut world, (280, 3), 9900 | (17 << 16), &words)?;
    assert_eq!(world.camera_system.capture_character, Some((1, 17)));
    Ok(())
}
