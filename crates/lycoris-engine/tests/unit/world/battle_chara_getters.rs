//! Authored USA CharaPara26/62/66 through the actual interpreter and WorldHost.
//! The retail PMF startup and virtuals are the rule authority, not DEBUG names.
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

fn fixture() -> World {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.application.installed = true;
    world.application.records[0] = application::ProcessTask {
        number: 4,
        status: 7,
        task_present: true,
        task_ready_byte: 1,
        ..application::ProcessTask::default()
    };
    world.battle.managers_present = true;
    world
}

fn character(
    world: &mut World,
    number: u32,
    instance: u32,
    enemy_variant: u8,
) -> io::Result<ActorId> {
    let CreateOutcome::Created(actor) = world.actors.create(number, instance, None, 0)? else {
        return Err(io::Error::other("fixture battle actor was not created"));
    };
    world.battle.characters.push(BattleCharacter::new(
        actor,
        BattleOrder {
            character: number,
            instance,
            stand: 0,
            placement_a: 0,
            placement_b: 3,
            placement_c: 0,
            flags: OrderFlags(1 | (u32::from(enemy_variant) << 16)),
        },
        CharacterParameters::default(),
        ActionState::new(false, [0, 1, 2, 3, 4], 4),
    )?);
    let mut plugin = battle_actors::BattlePlugins::default();
    plugin.ids[3] = 0x401;
    plugin.cached_ids[3].push(0x401);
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

fn battle_words(world: &World) -> Vec<u32> {
    let mut words = Vec::new();
    world.battle.fold_digest(&mut |word| words.push(word));
    words
}

fn run(world: &mut World, number: u16, instance: u16, commands: &[u32]) -> io::Result<Interpreter> {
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
    let start = interpreter.set_prepared_script_number(
        &mut WorldHost {
            world,
            assets: &mut NoAssets,
        },
        payload.into(),
        1,
        8,
        number,
        instance,
        0.0,
    )?;
    assert!(start.slot.is_some());
    interpreter.run(&mut WorldHost {
        world,
        assets: &mut NoAssets,
    })?;
    assert_eq!(interpreter.random, random);
    assert_eq!(interpreter.command_14_counts().gapped, 0);
    assert!(world.accuracy_fault.is_none());
    assert!(
        !world.diagnostics().iter().any(|event| {
            event.code == "script.condition.base_unimplemented"
                || event.code == "script.command.submode_unimplemented"
        }),
        "the concrete getters must not require continuation assumptions"
    );
    Ok(interpreter)
}

#[test]
fn authored_identity26_resolves_caller_and_packed_local_without_an_actor() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    assert_eq!(world.application.task_readiness(4), 0);
    assert_eq!(world.actors.iter().count(), 0);
    // Jack e1#7.20/2/8+B48: local1000 <- CharaPara26(current caller).
    // Read that packed local through abstraction9953 in the next command.
    let interpreter = run(
        &mut world,
        1,
        17,
        &[
            0x8000_0314,
            0x0000_0210,
            0x0000_03e8,
            0x1a00_0000,
            0x8000_0314,
            0x0000_0210,
            34,
            0x1a00_26e1,
            0x8000_0314,
            0x0000_0210,
            35,
            0x1a05_05fa,
            0,
        ],
    )?;
    assert_eq!(interpreter.values.global[34], 1 | (17 << 16));
    assert_eq!(interpreter.values.global[35], 1530 | (5 << 16));
    assert_eq!(interpreter.command_14_counts().source[2], 3);
    // The leaf itself performs no common-character lookup or sixteen-bit mask.
    assert_eq!(
        parameter(&mut world, 9900, 4, 26, None),
        Some(9900 | (4 << 16))
    );
    assert_eq!(parameter(&mut world, 0x10001, 2, 26, None), Some(0x30001));
    let before = battle_words(&world);
    assert_eq!(parameter(&mut world, 1, 17, 26, Some(u32::MAX)), Some(0));
    assert_eq!(battle_words(&world), before);
    assert_eq!(world.stats.character_parameter_writes, 0);
    Ok(())
}

#[test]
fn authored_variant62_inverted_branch_compares_the_enemy_status_variant() -> io::Result<()> {
    for (enemy_variant, expected) in [(0, 111), (1, 222), (31, 222)] {
        let mut world = fixture();
        character(&mut world, 1127, 0x123, enemy_variant)?;
        // e1127#7.20/2/2+C is exactly this inverted comparison and +9-word
        // branch. Matching instance23 is distinct from enemy variant and model3.
        let interpreter = run(
            &mut world,
            1127,
            0x23,
            &[
                0x8000_0302,
                0x8700_0009,
                0x003e_0000,
                0,
                0x8000_0314,
                0x0000_0f10,
                34,
                111,
                0,
                0,
                0,
                0,
                0,
                0x8000_0314,
                0x0000_0f10,
                34,
                222,
                0,
            ],
        )?;
        assert_eq!(interpreter.values.global[34], expected);
        assert_eq!(world.stats.condition_bases_answered, 1);
    }
    Ok(())
}

#[test]
fn battle_variant62_preserves_the_task_search_and_inert_store_contract() -> io::Result<()> {
    let mut world = fixture();
    let first = character(&mut world, 1127, 0x123, 6)?;
    character(&mut world, 1127, 0x24, 19)?;
    world.battle.characters.reverse();
    assert_eq!(parameter(&mut world, 1127, 0x23, 62, None), Some(6));
    assert_eq!(parameter(&mut world, 1127, 0x24, 62, None), Some(19));
    assert_eq!(parameter(&mut world, u32::MAX, u32::MAX, 62, None), Some(6));
    assert_eq!(parameter(&mut world, 1127, 0x123, 62, None), Some(0));
    assert_eq!(parameter(&mut world, 1008, 0, 62, None), Some(0));
    // This getter belongs to the character, regardless of its active plugin.
    world.battle.plugins.get_mut(&first).unwrap().ids[3] = 0x400;
    let before = battle_words(&world);
    assert_eq!(parameter(&mut world, 1127, 0x23, 62, Some(31)), Some(0));
    assert_eq!(battle_words(&world), before);
    assert_eq!(parameter(&mut world, 1127, 0x23, 62, None), Some(6));
    for (status, task_ready_byte) in [(0, 1), (6, 1), (7, 0), (8, 1)] {
        world.application.records[0].status = status;
        world.application.records[0].task_ready_byte = task_ready_byte;
        assert_ne!(world.application.task_readiness(4), 4);
        assert_eq!(parameter(&mut world, 1127, 0x23, 62, None), Some(0));
    }
    assert_eq!(world.stats.character_parameter_writes, 0);
    Ok(())
}

#[test]
fn authored_theft66_reads_the_first_active_standard_record_and_restores() -> io::Result<()> {
    let mut world = fixture();
    let jack = character(&mut world, 1, 0, 0)?;
    world
        .battle
        .progression
        .last_stolen_items
        .insert(jack, vec![866, 867]);
    // Jack e1#7.20/4+7C4: global34 <- CharaPara66(current caller).
    let interpreter = run(
        &mut world,
        1,
        0,
        &[
            0x8000_0314,
            0x0000_0210,
            0x0000_0022,
            0x4200_0000,
            // Its native store arm is inert even when the source is owned.
            0x8000_0314,
            0x0000_0f20,
            0x4200_0000,
            99,
            0x8000_0314,
            0x0000_0210,
            35,
            0x4200_0000,
            0,
        ],
    )?;
    assert_eq!(
        interpreter.values.global[34], 866,
        "GetLastStealItemID reads+BC"
    );
    assert_eq!(interpreter.values.global[35], 866);
    assert_eq!(interpreter.command_14_counts().source[2], 2);
    assert_eq!(parameter(&mut world, 1, 0, 66, None), Some(866));
    assert_eq!(parameter(&mut world, 1, 1, 66, None), Some(0));
    assert_eq!(parameter(&mut world, 1008, 0, 66, None), Some(0));
    let before = battle_words(&world);
    assert_eq!(parameter(&mut world, 1, 0, 66, Some(99)), Some(0));
    assert_eq!(battle_words(&world), before);
    let saved = WorldState::capture(&world);
    world
        .battle
        .progression
        .last_stolen_items
        .insert(jack, vec![900]);
    assert_ne!(
        battle_words(&world),
        before,
        "the history participates in replay digest"
    );
    assert_eq!(parameter(&mut world, 1, 0, 66, None), Some(900));
    for parameter_plugin in [0x400, 0x402] {
        world.battle.plugins.get_mut(&jack).unwrap().ids[3] = parameter_plugin;
        assert!(world.battle.plugins[&jack].cached_ids[3].contains(&0x401));
        assert_eq!(parameter(&mut world, 1, 0, 66, None), Some(0));
    }
    saved.restore(&mut world)?;
    assert_eq!(battle_words(&world), before);
    assert_eq!(parameter(&mut world, 1, 0, 66, None), Some(866));
    world.application.records[0].task_ready_byte = 0;
    assert_eq!(world.application.task_readiness(4), 5);
    assert_eq!(parameter(&mut world, 1, 0, 66, None), Some(0));
    world.application.records[0].task_ready_byte = 1;
    world.battle.progression.last_stolen_items.remove(&jack);
    assert_eq!(parameter(&mut world, 1, 0, 66, None), Some(0));
    assert_eq!(world.stats.character_parameter_writes, 0);
    Ok(())
}

#[test]
fn escape_property24_drives_authored_item_success_branch_and_survives_fall_and_restore()
-> io::Result<()> {
    let mut world = fixture();
    // Battle deletion runs the effect-owner cleanup even when no effects are
    // active. Admit the same empty, valid item owner as the grab fixture;
    // this test exercises flags and teardown, with no item lookup or RNG.
    world.battle.tables = Some(std::sync::Arc::new(
        crate::combat::assets::BattleSourceTables {
            item_parameters: std::sync::Arc::from(vec![0; 28]),
            ..Default::default()
        },
    ));
    let jack = character(&mut world, 1, 0, 0)?;
    world.actors.get_mut(jack).unwrap().reaction_disabled = true;
    // Verbatim item8+0x940..0x95F: local1000 <- CharaPara24; local &=2048.
    // The final copy only makes that authored branch operand observable.
    let read_success = |world: &mut World| -> io::Result<u32> {
        let interpreter = run(
            world,
            1,
            0,
            &[
                0x8000_0314,
                0x0000_0210,
                0x0000_03e8,
                0x1800_0000,
                0x8000_0314,
                0x0000_0f16,
                0x0000_03e8,
                0x0000_0800,
                0x8000_0314,
                0x0000_0110,
                34,
                1000,
                0,
            ],
        )?;
        Ok(interpreter.values.global[34])
    };
    assert_eq!(read_success(&mut world)?, 0);
    world.battle_activate_plugin(&mut NoAssets, None, jack, 0x103, 0)?;
    assert_eq!(read_success(&mut world)?, 0x800);
    assert_eq!(parameter(&mut world, 1, 0, 24, None), Some(0x810));
    assert_eq!(parameter(&mut world, 1, 0, 24, Some(0)), Some(0));
    assert_eq!(
        read_success(&mut world)?,
        0x800,
        "native property24 has no store arm"
    );
    let actor = world.actors.get_mut(jack).unwrap();
    actor.set_fall_flags_0c(0x21);
    actor.attach_move_collision_classes()?;
    actor.detach_move_collision_option_classes()?;
    assert_eq!(
        read_success(&mut world)?,
        0x800,
        "unrelated Fall updates/destructors must preserve escape bit11"
    );
    let saved = WorldState::capture(&world);
    world.battle_activate_plugin(&mut NoAssets, None, jack, 0x100, 0)?;
    assert_eq!(read_success(&mut world)?, 0);
    assert_eq!(parameter(&mut world, 1, 0, 24, None), Some(0x10));
    saved.restore(&mut world)?;
    assert_eq!(
        read_success(&mut world)?,
        0x800,
        "restored successful Flee must take the same source branch"
    );
    // Battle teardown also deactivates Escape before returning a field
    // character, even though PreEnd locked normal plugin activation.
    world
        .battle
        .plugins
        .get_mut(&jack)
        .unwrap()
        .activation_locked = true;
    world.battle_delete_character(&mut NoAssets, None, jack, true)?;
    assert!(world.actors.get(jack).is_some());
    assert_eq!(read_success(&mut world)?, 0);
    assert_eq!(parameter(&mut world, 1, 0, 24, None), Some(0x10));
    Ok(())
}
