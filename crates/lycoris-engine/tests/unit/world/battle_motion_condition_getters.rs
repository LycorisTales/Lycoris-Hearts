//! Actual USA private-motion/battle conditions for CharaPara54 and64.
//! Code54 is active Action.vt108; code64 is CCharacter byte8.
use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    combat::{
        action::ActionState,
        character::{BattleCharacter, CharacterParameters},
        setup::{BattleOrder, OrderFlags},
    },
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

fn actor(world: &mut World, number: u32, instance: u32) -> io::Result<ActorId> {
    let CreateOutcome::Created(actor) = world.actors.create(number, instance, None, 0)? else {
        return Err(io::Error::other(
            "native getter fixture actor was not created",
        ));
    };
    Ok(actor)
}

fn magic_actor(world: &mut World, number: u32, instance: u32) -> io::Result<ActorId> {
    let actor = actor(world, number, instance)?;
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
                    assets: &mut NoAssets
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
    assert_eq!(
        interpreter.random, random,
        "these native getter branches draw no RNG"
    );
    assert_eq!(interpreter.command_14_counts().gapped, 0);
    assert!(world.accuracy_fault.is_none());
    assert!(
        !world
            .diagnostics()
            .iter()
            .any(|event| event.code == "script.condition.base_unimplemented"
                || event.code == "script.command.submode_unimplemented")
    );
    Ok(())
}

fn source_branch(control: u32, source: u32, expected: u32) -> Vec<u32> {
    // Preserve the retail signed-24-bit word displacement, including the
    // 0x106-word jump in e36#3.1/29+C8. Both paths record which arm ran.
    let displacement = ((control << 8) as i32 >> 8) as usize;
    let mut commands = vec![
        0x8000_0302,
        control,
        source,
        expected,
        0x8000_0314,
        0x0000_0f10,
        34,
        111,
        0,
    ];
    commands.resize(4 + displacement, 0);
    commands.extend([0x8000_0314, 0x0000_0f10, 34, 222, 0]);
    commands
}

fn snapshot_digest(world: &World, interpreter: &Interpreter) -> io::Result<String> {
    // The World digest extends the actual published Snapshot. A constant
    // label would omit the model-selector ownership that Snapshot supplies.
    let snapshot =
        crate::session::battle_digest_publication_tests::snapshot_for(world, interpreter)?;
    Ok(interpreter.signal_digest(world.seeded_digest(snapshot.digest())))
}

#[test]
fn authored_magic54_branch_reads_charge_and_excludes_prayer() -> io::Result<()> {
    // Original e36#3.1/29+C8: SC02 87000106 / 00360000 / 00000001.
    let commands = source_branch(0x8700_0106, 0x0036_0000, 1);
    for (charge, prayer, level, expected) in [
        (0, false, 7, 222),
        (1, false, 1, 111),
        (2, false, 1, 111),
        (4, false, 2, 222),
        (5, false, 1, 111),
        (2, true, 1, 222),
    ] {
        let mut world = world();
        ready_battle(&mut world);
        let actor = magic_actor(&mut world, 36, 0)?;
        let action = &mut world.battle.character_mut(actor).unwrap().action;
        action.charge_state = charge;
        action.prayer = prayer;
        action.magic_level = level;
        let mut interpreter = interpreter();
        run(&mut world, &mut interpreter, 36, 0, &commands)?;
        assert_eq!(
            interpreter.values.global[34], expected,
            "charge={charge}, prayer={prayer}, level={level}"
        );
        assert_eq!(world.stats.condition_bases_answered, 1);
    }
    Ok(())
}

#[test]
fn magic54_preserves_readiness_current_virtual_and_physical_search() -> io::Result<()> {
    let mut world = world();
    ready_battle(&mut world);
    let first = magic_actor(&mut world, 36, 0x123)?;
    let second = magic_actor(&mut world, 36, 0x24)?;
    for (actor, level) in [(first, 2), (second, 3)] {
        let action = &mut world.battle.character_mut(actor).unwrap().action;
        action.charge_state = 2;
        action.magic_level = level;
    }
    world.battle.characters.reverse();
    assert_eq!(parameter(&mut world, 36, 0x23, 54, None), Some(2));
    assert_eq!(parameter(&mut world, 36, 0x24, 54, None), Some(3));
    assert_eq!(parameter(&mut world, u32::MAX, u32::MAX, 54, None), Some(2));
    assert_eq!(parameter(&mut world, 36, 0x123, 54, None), Some(0));
    assert_eq!(parameter(&mut world, 37, 0, 54, None), Some(0));
    // Param400 does not govern Action's virtual. Cached Action301 must not
    // leak its magic state through the active Base300 stub39F410.
    world.battle.plugins.get_mut(&first).unwrap().ids[3] = 0x400;
    assert_eq!(parameter(&mut world, 36, 0x23, 54, None), Some(2));
    world.battle.plugins.get_mut(&first).unwrap().ids[2] = 0x300;
    assert_eq!(parameter(&mut world, 36, 0x23, 54, None), Some(0));
    assert!(world.battle.plugins[&first].cached_ids[2].contains(&0x301));
    let digest = world.seeded_digest("native-magic54".into());
    assert_eq!(parameter(&mut world, 36, 0x23, 54, Some(99)), Some(0));
    assert_eq!(world.seeded_digest("native-magic54".into()), digest);
    for (status, ready) in [(0, 1), (6, 1), (7, 0), (8, 1)] {
        world.application.records[0].status = status;
        world.application.records[0].task_ready_byte = ready;
        assert_ne!(world.application.task_readiness(4), 4);
        // The native fallback is1 before search/common-number resolution,
        // including an absent literal and an unresolvable party abstraction.
        assert_eq!(parameter(&mut world, 37, 0, 54, None), Some(1));
        assert_eq!(parameter(&mut world, 9901, 0, 54, None), Some(1));
        assert_eq!(parameter(&mut world, 9901, 0, 54, Some(3)), Some(0));
    }
    assert_eq!(world.stats.character_parameter_writes, 0);
    Ok(())
}

#[test]
fn authored_model64_branch_reads_retained_byte_without_battle_or_model_admission() -> io::Result<()>
{
    // Original e45#7.20/4+24: SC02 87000006 / 00400000 / 00000001.
    let commands = source_branch(0x8700_0006, 0x0040_0000, 1);
    let mut world = world();
    let actor = actor(&mut world, 45, 0x123)?;
    assert_eq!(world.application.task_readiness(4), 0);
    assert!(!world.field_active);
    assert!(world.battle.characters.is_empty());
    assert!(!world.actors.get(actor).unwrap().data_attached);
    assert_eq!(parameter(&mut world, 45, 0x23, 64, None), Some(0));
    for (selector, expected) in [(None, 222), (Some(1), 111), (Some(255), 222), (None, 222)] {
        world.actors.get_mut(actor).unwrap().modelling_selector = selector;
        let mut interpreter = interpreter();
        run(&mut world, &mut interpreter, 45, 0x23, &commands)?;
        assert_eq!(interpreter.values.global[34], expected);
        assert_eq!(
            parameter(&mut world, 45, 0x23, 64, None),
            Some(u32::from(selector.unwrap_or(0)))
        );
    }
    world.actors.get_mut(actor).unwrap().modelling_selector = Some(255);
    let digest = world.seeded_digest("native-model64".into());
    assert_eq!(
        parameter(&mut world, 45, 0x123, 64, None),
        Some(255),
        "GetCharacterClass2 masks instance to low8"
    );
    assert_eq!(parameter(&mut world, 45, 0x23, 64, Some(0)), Some(0));
    assert_eq!(world.seeded_digest("native-model64".into()), digest);
    assert_eq!(parameter(&mut world, 46, 0, 64, None), Some(0));
    assert_eq!(world.stats.character_parameter_writes, 0);
    Ok(())
}

#[test]
fn magic_and_model_getters_replay_checkpoint_with_inert_stores_and_shared_rng() -> io::Result<()> {
    let mut world = world();
    ready_battle(&mut world);
    let actor = magic_actor(&mut world, 36, 0)?;
    world.actors.get_mut(actor).unwrap().modelling_selector = Some(1);
    let action = &mut world.battle.character_mut(actor).unwrap().action;
    action.charge_state = 2;
    action.magic_level = 1;
    let checkpoint = WorldState::capture(&world);
    let mut interpreter = interpreter();
    let digest = snapshot_digest(&world, &interpreter)?;
    let saved_interpreter = interpreter.clone();
    let commands = [
        0x8000_0314,
        0x0000_0f20,
        0x3600_0000,
        99,
        0x8000_0314,
        0x0000_0f20,
        0x4000_0000,
        99,
        0x8000_0314,
        0x0000_0210,
        34,
        0x3600_0000,
        0x8000_0314,
        0x0000_0210,
        35,
        0x4000_0000,
        0,
    ];
    run(&mut world, &mut interpreter, 36, 0, &commands)?;
    assert_eq!(interpreter.values.global[34..36], [1, 1]);
    assert_eq!(interpreter.command_14_counts().source[2], 2);
    let after = snapshot_digest(&world, &interpreter)?;
    let expected = interpreter.clone();
    world.actors.get_mut(actor).unwrap().modelling_selector = Some(2);
    world
        .battle
        .character_mut(actor)
        .unwrap()
        .action
        .magic_level = 3;
    assert_eq!(parameter(&mut world, 36, 0, 54, None), Some(3));
    assert_eq!(parameter(&mut world, 36, 0, 64, None), Some(2));
    assert_ne!(snapshot_digest(&world, &interpreter)?, after);
    checkpoint.restore(&mut world)?;
    interpreter = saved_interpreter;
    assert_eq!(parameter(&mut world, 36, 0, 54, None), Some(1));
    assert_eq!(parameter(&mut world, 36, 0, 64, None), Some(1));
    assert_eq!(snapshot_digest(&world, &interpreter)?, digest);
    run(&mut world, &mut interpreter, 36, 0, &commands)?;
    assert_eq!(interpreter.values.global, expected.values.global);
    assert_eq!(interpreter.random, expected.random);
    assert_eq!(snapshot_digest(&world, &interpreter)?, after);
    Ok(())
}
