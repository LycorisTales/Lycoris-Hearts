//! USA ACT300 source reads movement progress before declaring an NPC fight.
use super::*;
use crate::{
    accuracy::AccuracyPolicy,
    actors::CreateOutcome,
    checkpoint::WorldState,
    fall_control::FallController,
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost},
    movement::TickInput,
    rng::EngineRandom,
};

fn world() -> World {
    World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Strict,
            ..PlaybackPolicy::default()
        },
    )
}

fn actor(world: &mut World) -> io::Result<ActorId> {
    let CreateOutcome::Created(id) = world.actors.create(14, 0, None, 0)? else {
        return Err(io::Error::other(
            "ACT300 getter fixture actor was not created",
        ));
    };
    Ok(id)
}

fn parameter(world: &mut World, number: u32, variant: u32, store: Option<u32>) -> Option<u32> {
    WorldHost {
        world,
        assets: &mut NoAssets,
    }
    .character_parameter(number, variant, 61, store)
}

fn input(z: f32) -> TickInput {
    TickInput {
        sync_count: 1.0,
        position: [0.0, 0.0, z],
        posture_yaw: 0.0,
        root_delta: [0.0; 3],
        collision_attribute: 0,
        idle_request: None,
        motion_switch_present: false,
    }
}

fn path(world: &mut World, id: ActorId) -> io::Result<()> {
    let actor = world.actors.get_mut(id).unwrap();
    actor.fall = Some(FallController::fresh());
    actor.movement.alloc_buffer(2, 0)?;
    actor
        .movement
        .set_point_data(0, Some([0.0, 0.0, 0.0]), 0, 0, 1.0, 0)?;
    actor
        .movement
        .set_point_data(1, Some([0.0, 0.0, 100.0]), 0, 0, 1.0, 0)?;
    assert_eq!(actor.movement.move_start(0x100, 0.0, &input(0.0)).result, 0);
    Ok(())
}

fn interpreter() -> Interpreter {
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    interpreter.context.build = GameBuild::Usa;
    interpreter
}

fn authored_read(world: &mut World, interpreter: &mut Interpreter) -> io::Result<()> {
    // Original e14#7.1/2/300 +2C; equivalent witnesses e18/e20/e22/e24.
    // Keep requester default0 and EventValue74 exactly as authored.
    let bytes = [
        0x0144_5645,
        0,
        0,
        0x8000_0314,
        0x0000_0210,
        0x0000_004a,
        0x3d00_0000,
        0x0000_0005,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect::<Vec<_>>();
    let random = interpreter.random.clone();
    let installed = interpreter.set_prepared_script_number(
        &mut WorldHost {
            world,
            assets: &mut NoAssets,
        },
        bytes.into(),
        2,
        300,
        14,
        0,
        0.0,
    )?;
    assert!(installed.slot.is_some());
    interpreter.run(&mut WorldHost {
        world,
        assets: &mut NoAssets,
    })?;
    assert_eq!(
        interpreter.random, random,
        "native progress read draws no RNG"
    );
    assert_eq!(interpreter.command_14_counts().gapped, 0);
    assert!(world.accuracy_fault.is_none());
    Ok(())
}

fn digest(world: &World, interpreter: &Interpreter) -> io::Result<String> {
    let snapshot =
        crate::session::battle_digest_publication_tests::snapshot_for(world, interpreter)?;
    Ok(interpreter.signal_digest(world.seeded_digest(snapshot.digest())))
}

#[test]
fn progress61_reads_only_native_move_class_without_task_or_attachment_gate() -> io::Result<()> {
    let mut world = world();
    let id = actor(&mut world)?;
    assert_eq!(parameter(&mut world, 14, 0, None), Some(0));
    world.actors.get_mut(id).unwrap().fall = Some(FallController::fresh());
    assert_eq!(parameter(&mut world, 14, 0, None), Some(100));
    path(&mut world, id)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .run(&input(34.75));
    assert!(!world.actors.get(id).unwrap().data_attached);
    assert_ne!(world.application.task_readiness(4), 4);
    assert_eq!(parameter(&mut world, 14, 0, None), Some(34));
    assert_eq!(parameter(&mut world, 14, 1, None), Some(0));
    assert_eq!(parameter(&mut world, 15, 0, None), Some(0));
    let before = world.actors.get(id).unwrap().movement.clone();
    assert_eq!(parameter(&mut world, 14, 0, Some(0)), Some(0));
    assert_eq!(world.actors.get(id).unwrap().movement, before);
    world.actors.get_mut(id).unwrap().fall = None;
    assert_eq!(
        parameter(&mut world, 14, 0, None),
        Some(0),
        "retained compatibility points do not recreate a released Move class"
    );
    Ok(())
}

#[test]
fn original_act300_progress_read_resolves_requester_and_truncates_fraction() -> io::Result<()> {
    let mut world = world();
    let id = actor(&mut world)?;
    path(&mut world, id)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .movement
        .run(&input(64.875));
    let mut interpreter = interpreter();
    authored_read(&mut world, &mut interpreter)?;
    assert_eq!(interpreter.values.global[74], 64);
    assert!(
        world
            .diagnostics()
            .iter()
            .all(|event| event.code != "script.command.submode_unimplemented")
    );
    Ok(())
}

#[test]
fn encounter_progress_source_and_native_move_lifetime_replay_checkpoint() -> io::Result<()> {
    let mut world = world();
    let id = actor(&mut world)?;
    path(&mut world, id)?;
    let mut interpreter = interpreter();
    let saved_interpreter = interpreter.clone();
    let checkpoint = WorldState::capture(&world);
    let baseline = digest(&world, &interpreter)?;
    world.actors.get_mut(id).unwrap().movement.run(&input(25.5));
    assert_ne!(digest(&world, &interpreter)?, baseline);
    authored_read(&mut world, &mut interpreter)?;
    let first_digest = digest(&world, &interpreter)?;
    let first_random = interpreter.random.clone();
    assert_eq!(interpreter.values.global[74], 25);
    world.actors.get_mut(id).unwrap().fall = None;
    assert_eq!(parameter(&mut world, 14, 0, None), Some(0));
    checkpoint.restore(&mut world)?;
    interpreter = saved_interpreter;
    assert_eq!(digest(&world, &interpreter)?, baseline);
    assert!(world.actors.get(id).unwrap().fall.is_some());
    world.actors.get_mut(id).unwrap().movement.run(&input(25.5));
    authored_read(&mut world, &mut interpreter)?;
    assert_eq!(interpreter.values.global[74], 25);
    assert_eq!(interpreter.random, first_random);
    assert_eq!(digest(&world, &interpreter)?, first_digest);
    Ok(())
}
