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
fn original_magic_motion_reads_active_charge_and_next_parked_index_and_kind() -> io::Result<()> {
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
    let cursors = world.actors.get(actor).unwrap().anim.cursors();
    let mut interpreter = interpreter();
    run(&mut world, &mut interpreter, 33, 0, &authored_reads())?;
    assert_eq!(interpreter.values.global[34..37], [42, 13, 5]);
    assert_eq!(interpreter.command_14_counts().source[2], 3);
    assert_eq!(world.actors.get(actor).unwrap().anim.cursors(), cursors);
    assert_eq!(
        world
            .actors
            .get(actor)
            .unwrap()
            .anim
            .running()
            .unwrap()
            .index,
        21
    );
    assert_eq!(
        world
            .actors
            .get(actor)
            .unwrap()
            .anim
            .running()
            .unwrap()
            .slot,
        1
    );
    assert_eq!(world.stats.character_parameter_writes, 0);
    Ok(())
}

#[test]
fn charge51_uses_current_action_virtual_and_native_physical_search_and_task_gate() -> io::Result<()>
{
    let mut world = world();
    ready_battle(&mut world);
    let first = magic_actor(&mut world, 33, 0x123)?;
    let second = magic_actor(&mut world, 33, 0x24)?;
    world
        .battle
        .character_mut(first)
        .unwrap()
        .action
        .charge_elapsed = 42.75;
    world
        .battle
        .character_mut(second)
        .unwrap()
        .action
        .charge_elapsed = 99.0;
    world.battle.characters.reverse();
    assert_eq!(parameter(&mut world, 33, 0x23, 51, None), Some(42));
    assert_eq!(parameter(&mut world, 33, 0x24, 51, None), Some(99));
    assert_eq!(
        parameter(&mut world, u32::MAX, u32::MAX, 51, None),
        Some(42)
    );
    assert_eq!(parameter(&mut world, 33, 0x123, 51, None), Some(0));
    assert_eq!(parameter(&mut world, 34, 0, 51, None), Some(0));
    for (state, prayer) in [(0, false), (2, false), (5, true)] {
        let action = &mut world.battle.character_mut(first).unwrap().action;
        action.charge_state = state;
        action.prayer = prayer;
        assert_eq!(parameter(&mut world, 33, 0x23, 51, None), Some(42));
    }
    world.battle.plugins.get_mut(&first).unwrap().ids[3] = 0x400;
    assert_eq!(parameter(&mut world, 33, 0x23, 51, None), Some(42));
    world.battle.plugins.get_mut(&first).unwrap().ids[2] = 0x300;
    assert!(world.battle.plugins[&first].cached_ids[2].contains(&0x301));
    assert_eq!(parameter(&mut world, 33, 0x23, 51, None), Some(0));
    world.battle.plugins.get_mut(&first).unwrap().ids[2] = 0x301;
    world
        .battle
        .character_mut(first)
        .unwrap()
        .action
        .charge_elapsed = -1.75;
    assert_eq!(
        parameter(&mut world, 33, 0x23, 51, None),
        Some((-1_i32) as u32)
    );
    for (status, ready) in [(0, 1), (6, 1), (7, 0), (8, 1)] {
        world.application.records[0].status = status;
        world.application.records[0].task_ready_byte = ready;
        assert_ne!(world.application.task_readiness(4), 4);
        // The readiness gate precedes even common-number resolution.
        assert_eq!(parameter(&mut world, 9901, 0, 51, None), Some(0));
        assert_eq!(parameter(&mut world, 9901, 0, 51, Some(99)), Some(0));
    }
    Ok(())
}

#[test]
fn parked52_and53_do_not_read_current_motion_or_require_a_battle_task() -> io::Result<()> {
    let mut world = world();
    let actor = field_actor(&mut world, 33, 0x123)?;
    assert_eq!(world.application.task_readiness(4), 0);
    assert!(!world.actors.get(actor).unwrap().data_attached);
    assert_eq!(parameter(&mut world, 33, 0x23, 52, None), Some(0));
    assert_eq!(parameter(&mut world, 33, 0x23, 53, None), Some(0));
    queue_after_running(&mut world, actor)?;
    assert_eq!(parameter(&mut world, 33, 0x123, 52, None), Some(13));
    assert_eq!(parameter(&mut world, 33, 0x123, 53, None), Some(5));
    assert_eq!(parameter(&mut world, 34, 0, 52, None), Some(0));
    assert_eq!(parameter(&mut world, 34, 0, 53, None), Some(0));
    world.actors.get_mut(actor).unwrap().anim.refuse_parked();
    assert_eq!(parameter(&mut world, 33, 0x23, 52, None), Some(26));
    assert_eq!(parameter(&mut world, 33, 0x23, 53, None), Some(2));
    world.actors.get_mut(actor).unwrap().anim.refuse_parked();
    assert!(world.actors.get(actor).unwrap().anim.running().is_some());
    assert_eq!(parameter(&mut world, 33, 0x23, 52, None), Some(0));
    assert_eq!(parameter(&mut world, 33, 0x23, 53, None), Some(0));
    {
        let actor = world.actors.get_mut(actor).unwrap();
        actor.set_animation_slot(8, 0xfc01);
        actor.anim.set_animation(AnimationRequest {
            index: 1031,
            slot: 8,
            ..Default::default()
        })?;
    }
    assert_eq!(parameter(&mut world, 33, 0x23, 52, None), Some(7));
    assert_eq!(parameter(&mut world, 33, 0x23, 53, None), Some(0));
    world.actors.get_mut(actor).unwrap().anim.refuse_parked();
    world
        .actors
        .get_mut(actor)
        .unwrap()
        .anim
        .set_animation(AnimationRequest {
            index: 15,
            slot: 2,
            ..Default::default()
        })?;
    assert_eq!(parameter(&mut world, 33, 0x23, 52, None), Some(15));
    assert_eq!(parameter(&mut world, 33, 0x23, 53, None), Some(0));
    Ok(())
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
