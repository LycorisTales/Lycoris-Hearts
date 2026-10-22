//! USA CharaPara51/52/53 as used by original e33#3.1/27 magic motion.
//! The latter two read the parked ring at +A0/+2F0, not running +C0.
use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    combat::{
        action::ActionState,
        character::{BattleCharacter, CharacterParameters},
        setup::{BattleOrder, OrderFlags},
    },
    complement::{AnimationRequest, ClipFacts, SwitchArm},
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost},
    rng::EngineRandom,
};

fn world() -> World {
    World::new(GameBuild::Usa, PlaybackPolicy::default())
}

fn ready_battle(world: &mut World) {
    world.application.installed = true;
    world.application.records[0] = application::ProcessTask {
        number: 4,
        status: 7,
        task_present: true,
        task_ready_byte: 1,
        ..application::ProcessTask::default()
    };
    world.battle.managers_present = true;
}

fn field_actor(world: &mut World, number: u32, instance: u32) -> io::Result<ActorId> {
    let CreateOutcome::Created(actor) = world.actors.create(number, instance, None, 0)? else {
        return Err(io::Error::other(
            "magic getter fixture actor was not created",
        ));
    };
    Ok(actor)
}

fn magic_actor(world: &mut World, number: u32, instance: u32) -> io::Result<ActorId> {
    let actor = field_actor(world, number, instance)?;
    world.battle.characters.push(BattleCharacter::new(
        actor,
        BattleOrder {
            character: number,
            instance,
            stand: 0,
            placement_a: 0,
            placement_b: 3,
            placement_c: 0,
            flags: OrderFlags(1),
        },
        CharacterParameters::default(),
        ActionState::new(false, [0, 1, 2, 3, 4], 4),
    )?);
    let mut plugin = battle_actors::BattlePlugins::default();
    plugin.ids[2] = 0x301;
    plugin.cached_ids[2].push(0x301);
    world.battle.plugins.insert(actor, plugin);
    Ok(actor)
}

fn parameter(
    world: &mut World,
    number: u32,
    instance: u32,
    code: u32,
    store: Option<u32>,
) -> Option<u32> {
    WorldHost {
        world,
        assets: &mut NoAssets,
    }
    .character_parameter(number, instance, code, store)
}

fn queue_after_running(world: &mut World, actor: ActorId) -> io::Result<()> {
    let actor = world.actors.get_mut(actor).unwrap();
    actor.set_animation_slot(1, 0x0801);
    actor.anim.set_animation(AnimationRequest {
        index: 21,
        slot: 1,
        ..Default::default()
    })?;
    actor.anim.switch(
        SwitchArm::NothingRunning,
        &ClipFacts {
            length: 100.0,
            ..Default::default()
        },
        1.0,
    )?;
    // AttachData stores only a halfword: this selects kind5 despite the
    // independent high word. The running clip and active controller differ.
    actor.set_animation_slot(3, 0xabcd_1401);
    actor.animation.motion_active_slot = 7;
    actor.anim.set_animation(AnimationRequest {
        index: 0x00ab_c40d,
        slot: 3,
        ..Default::default()
    })?;
    actor.anim.set_animation(AnimationRequest {
        index: 26,
        slot: 1,
        ..Default::default()
    })?;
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

fn run(
    world: &mut World,
    interpreter: &mut Interpreter,
    number: u16,
    instance: u16,
    commands: &[u32],
) -> io::Result<()> {
    let bytes = [0x0144_5645, 0, 0]
        .into_iter()
        .chain(commands.iter().copied())
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    let random = interpreter.random.clone();
    assert!(
        interpreter
            .set_prepared_script_number(
                &mut WorldHost {
                    world,
                    assets: &mut NoAssets,
                },
                bytes.into(),
                1,
                8,
                number,
                instance,
                0.0,
            )?
            .slot
            .is_some()
    );
    interpreter.run(&mut WorldHost {
        world,
        assets: &mut NoAssets,
    })?;
    assert_eq!(interpreter.random, random, "native getters draw no RNG");
    assert_eq!(interpreter.command_14_counts().gapped, 0);
    assert!(world.accuracy_fault.is_none());
    assert!(!world.diagnostics().iter().any(|event| {
        event.code == "script.condition.base_unimplemented"
            || event.code == "script.command.submode_unimplemented"
    }));
    Ok(())
}

fn authored_reads() -> Vec<u32> {
    // Original 33 kind3/list1 FAS motion13, EVD member27:
    // +100 [210,3F0,33000000], +314 [210,1,34000000],
    // +334 [210,1,35000000]. Copies retain each result before reuse.
    vec![
        0x8000_0314,
        0x0000_0210,
        1008,
        0x3300_0000,
        0x8000_0314,
        0x0000_0110,
        34,
        1008,
        0x8000_0314,
        0x0000_0210,
        1,
        0x3400_0000,
        0x8000_0314,
        0x0000_0110,
        35,
        1,
        0x8000_0314,
        0x0000_0210,
        1,
        0x3500_0000,
        0x8000_0314,
        0x0000_0110,
        36,
        1,
        0,
    ]
}

fn snapshot_digest(world: &World, interpreter: &Interpreter) -> io::Result<String> {
    let snapshot =
        crate::session::battle_digest_publication_tests::snapshot_for(world, interpreter)?;
    Ok(interpreter.signal_digest(world.seeded_digest(snapshot.digest())))
}

#[test]
fn magic_getter_stores_are_inert_and_queued_charge_checkpoint_replays_exactly() -> io::Result<()> {
    let mut world = world();
    ready_battle(&mut world);
    let actor = magic_actor(&mut world, 33, 0)?;
    world
        .battle
        .character_mut(actor)
        .unwrap()
        .action
        .charge_elapsed = 42.75;
    queue_after_running(&mut world, actor)?;
    let checkpoint = WorldState::capture(&world);
    let mut interpreter = interpreter();
    let before = snapshot_digest(&world, &interpreter)?;
    let saved_interpreter = interpreter.clone();
    for code in 51..=53 {
        assert_eq!(parameter(&mut world, 33, 0, code, Some(99)), Some(0));
        assert_eq!(parameter(&mut world, 9901, 0, code, Some(99)), Some(0));
    }
    assert_eq!(snapshot_digest(&world, &interpreter)?, before);
    let mut commands = Vec::new();
    for code in 51..=53 {
        commands.extend([0x8000_0314, 0x0000_0f20, code << 24, 99]);
    }
    commands.extend(authored_reads());
    run(&mut world, &mut interpreter, 33, 0, &commands)?;
    let after = snapshot_digest(&world, &interpreter)?;
    let expected = interpreter.clone();
    world
        .battle
        .character_mut(actor)
        .unwrap()
        .action
        .charge_elapsed = 120.0;
    world.actors.get_mut(actor).unwrap().anim.refuse_parked();
    assert_eq!(parameter(&mut world, 33, 0, 51, None), Some(120));
    assert_eq!(parameter(&mut world, 33, 0, 52, None), Some(26));
    assert_eq!(parameter(&mut world, 33, 0, 53, None), Some(2));
    assert_ne!(snapshot_digest(&world, &interpreter)?, after);
    checkpoint.restore(&mut world)?;
    interpreter = saved_interpreter;
    assert_eq!(snapshot_digest(&world, &interpreter)?, before);
    run(&mut world, &mut interpreter, 33, 0, &commands)?;
    assert_eq!(interpreter.values.global, expected.values.global);
    assert_eq!(interpreter.random, expected.random);
    assert_eq!(snapshot_digest(&world, &interpreter)?, after);
    Ok(())
}
