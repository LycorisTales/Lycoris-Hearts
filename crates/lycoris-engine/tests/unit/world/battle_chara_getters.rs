//! Authored battle character parameters through the actual interpreter and
//! WorldHost. The PMF startup and its callbacks decide the expected values.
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

#[test]
fn gerald_formation_query_reads_the_members_team_leader() -> io::Result<()> {
    use crate::combat::{
        effects::EffectActor,
        formation::{FormationManager, FormationState},
    };
    let mut world = fixture();
    let leader = character(&mut world, 1, 0, 0)?;
    let member = character(&mut world, 20, 0, 0)?;
    world.battle.character_mut(leader).unwrap().leader = true;
    world.battle.character_mut(member).unwrap().leader = false;
    for actor in [leader, member] {
        world.battle.character_mut(actor).unwrap().team = 0;
        world
            .battle
            .character_mut(actor)
            .unwrap()
            .action
            .formation_active = true;
        world.battle.plugins.get_mut(&actor).unwrap().ids[2] = 0x301;
    }
    let leader_identity = EffectActor {
        actor: leader,
        character: 1,
        instance: 0,
    };
    world.battle.formations.managers.push(FormationManager {
        id: 2,
        leader: leader_identity,
        members: [Some(leader_identity), None, None, None],
        previous_controls: [None; 4],
        state: FormationState::Active,
        summon_count: 0,
        started: true,
        broken: false,
        pause_active: false,
        elapsed: 0.0,
        carry: 0.0,
        seen: [0.0; 4],
        leader_start_yaw: 0.0,
        wave_moving: false,
        rush_active: false,
        spin_active: false,
        wave_effects: [false; 4],
        circle_ready: [false; 4],
        circle_was_ready: false,
        circle_cure_timer: 0.0,
        circle_effect_timer: 0.0,
        surround_besiege: false,
        surround_window: false,
        surround_area: None,
        line_shockwave: false,
        line_attack_mask: 0,
        guard_barrier: false,
        guard_original_radius: None,
        actions: Default::default(),
    });
    assert_eq!(parameter(&mut world, 20, 0, 71, None), Some(2));
    assert_eq!(parameter(&mut world, 1, 0, 71, None), Some(2));
    assert_eq!(parameter(&mut world, 20, 0, 71, Some(9)), Some(0));
    assert_eq!(parameter(&mut world, 20, 0, 71, None), Some(2));
    world.battle.character_mut(leader).unwrap().team = 0xf;
    world.battle.character_mut(member).unwrap().team = 0xf;
    assert_eq!(parameter(&mut world, 1, 0, 71, None), Some(2));
    assert_eq!(parameter(&mut world, 20, 0, 71, None), Some(0));
    world.battle.character_mut(leader).unwrap().team = 0;
    world.battle.character_mut(member).unwrap().team = 1;
    assert_eq!(parameter(&mut world, 20, 0, 71, None), Some(0));
    world.battle.character_mut(member).unwrap().team = 0;
    world
        .battle
        .character_mut(member)
        .unwrap()
        .action
        .formation_active = false;
    assert_eq!(parameter(&mut world, 20, 0, 71, None), Some(0));
    world
        .battle
        .character_mut(member)
        .unwrap()
        .action
        .formation_active = true;
    world.battle.plugins.get_mut(&leader).unwrap().ids[2] = 0x300;
    assert_eq!(parameter(&mut world, 20, 0, 71, None), Some(0));
    Ok(())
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
fn tutorial_counters_reset_through_evd_and_obey_active_param_and_task() -> io::Result<()> {
    let mut world = fixture();
    let ganz = character(&mut world, 2, 0, 0)?;
    let tree = character(&mut world, 1139, 100, 0)?;
    world
        .battle
        .character_mut(ganz)
        .unwrap()
        .damage_times_for_script = 4;
    world
        .battle
        .character_mut(tree)
        .unwrap()
        .damage_times_for_script = 5;
    world
        .battle
        .character_mut(tree)
        .unwrap()
        .guard_times_for_script = 3;
    run(
        &mut world,
        1,
        0,
        &[
            0x8000_0314,
            0x0000_0f20,
            0x0b00_0002,
            0,
            0x8000_0314,
            0x0000_0f20,
            0x0b64_0473,
            0,
            0x8000_0314,
            0x0000_0f20,
            0x0a64_0473,
            0,
            0,
        ],
    )?;
    assert_eq!(parameter(&mut world, 2, 0, 11, None), Some(0));
    for code in [10, 11] {
        assert_eq!(parameter(&mut world, 1139, 100, code, None), Some(0));
        assert_eq!(
            parameter(&mut world, 1139, 100, code, Some(u32::MAX)),
            Some(0)
        );
        assert_eq!(parameter(&mut world, 1139, 100, code, None), Some(u32::MAX));
        for selected in [0x400, 0x402] {
            world.battle.plugins.get_mut(&tree).unwrap().ids[3] = selected;
            assert_eq!(parameter(&mut world, 1139, 100, code, None), Some(0));
            assert_eq!(parameter(&mut world, 1139, 100, code, Some(6)), Some(0));
        }
        world.battle.plugins.get_mut(&tree).unwrap().ids[3] = 0x401;
        assert_eq!(parameter(&mut world, 1139, 100, code, None), Some(u32::MAX));
    }
    world.application.records[0].task_ready_byte = 0;
    let before = battle_words(&world);
    for code in [10, 11, 70, 71] {
        assert_eq!(parameter(&mut world, 1139, 100, code, None), Some(0));
        assert_eq!(parameter(&mut world, 1139, 100, code, Some(0)), Some(0));
    }
    assert_eq!(battle_words(&world), before);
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
    // Verbatim item 8 bytes 0x940..0x95F: local 1000 <- character parameter
    // 24; local &= 2048.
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
    // character, even though the pre-end step locked normal plugin activation.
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

#[test]
fn status_reads_keep_falling_turning_and_connection_bits() -> io::Result<()> {
    let mut world = fixture();
    let id = character(&mut world, 1, 0, 0)?;
    let actor = world.actors.get_mut(id).unwrap();
    actor.status_bit1 = true;
    actor.fall_character_bits = 0xc21;
    actor.kick_contact = true;
    assert_eq!(parameter(&mut world, 1, 0, 24, None), Some(0xc27));
    world.actors.get_mut(id).unwrap().set_fall_flags_0c(0);
    assert_eq!(parameter(&mut world, 1, 0, 24, None), Some(0xc06));
    assert_eq!(parameter(&mut world, 1, 0, 24, Some(0)), Some(0));
    assert_eq!(parameter(&mut world, 1, 0, 24, None), Some(0xc06));
    Ok(())
}
