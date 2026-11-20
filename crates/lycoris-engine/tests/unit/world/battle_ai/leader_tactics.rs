use super::*;
use crate::{
    actors::CreateOutcome,
    combat::{
        action::ActionState,
        assets::BattleSourceTables,
        character::CharacterParameters,
        parameters::BattleParameters,
        setup::{BattleOrder, OrderFlags},
    },
    flags::EventFlags,
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
};
use lycoris_core::GameBuild;
use lycoris_formats::bcb::BcbFile;
use std::sync::Arc;

fn party(source: Arc<BcbFile>) -> io::Result<(World, [ActorId; 4], Interpreter)> {
    let items: Arc<[u8]> = Arc::from(vec![0; ITEM_PARAMETER_BYTES]);
    let mut seed = SessionSeed::blank(GameBuild::Usa, "leader-tactics".into(), items.clone())?;
    let ready = seed.ready_mut().unwrap();
    let tables = BattleSourceTables {
        item_parameters: items,
        ..Default::default()
    };
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    let mut actors = Vec::new();
    for number in [1, 2, 3, 68] {
        let CreateOutcome::Created(actor) = world.actors.create(number, 0, None, 0)? else {
            unreachable!()
        };
        world.actors.get_mut(actor).unwrap().modelling_selector = Some(3);
        let person = ready.state.people.get_mut(number).unwrap();
        for at in [0, 4, 12] {
            person.prefix_mut()[at..at + 4].copy_from_slice(&100i32.to_le_bytes());
        }
        person.prefix_mut()[0x24] = 100;
        let order = BattleOrder {
            character: number,
            instance: 0,
            stand: 0,
            placement_a: 0,
            placement_b: 0,
            placement_c: 3,
            flags: OrderFlags(if number == 1 { 0x10 } else { 0 }),
        };
        let parameters = BattleParameters::initialize(order, Some(person), &tables)?;
        let mut action = ActionState::new(false, [0, 1, 2, 3, 4], 4);
        action.base_status = 1;
        let mut character = BattleCharacter::new(
            actor,
            order,
            CharacterParameters {
                hp: 100,
                hp_max: 100,
                volty: 100,
                ..Default::default()
            },
            action,
        )?;
        character.attach_status = 4;
        let mut plugin = super::super::super::battle_actors::BattlePlugins::default();
        plugin.ids[0] = 0x102;
        plugin.ids[2] = 0x301;
        plugin.ids[3] = 0x401;
        plugin.attached = true;
        plugin.ai_aux.stage = 4;
        if number == 2 {
            plugin.ai = Some(ComThinkEngine::new(source.clone(), number));
        }
        world.battle.characters.push(character);
        world.battle.parameters.insert(actor, parameters);
        world.battle.plugins.insert(actor, plugin);
        actors.push(actor);
    }
    world.battle.tables = Some(Arc::new(tables));
    world.install_session_seed(ready.clone());
    let interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(321),
    );
    Ok((world, actors.try_into().unwrap(), interpreter))
}

fn can_tactics(
    world: &mut World,
    interpreter: &mut Interpreter,
    actor: ActorId,
) -> io::Result<bool> {
    let thinker = world.battle.characters[1].actor;
    let character = handle(world.battle.character(actor).unwrap());
    let mut allowed = false;
    world.with_battle_ai(&mut NoAssets, thinker, interpreter, |_, host, _| {
        allowed = host.query(
            2,
            AiHostQuery::StatusParam {
                character,
                param: AiStatusParam::CanTactics,
                context: AiStatusContext {
                    sender_timer: -1.0,
                    combo_branch_taken: false,
                    formation_damage_chains: None,
                    formation_guard_chains: None,
                    navigator_active: false,
                },
            },
        )? == AiHostAnswer::Status([1, 0]);
        Ok(())
    })?;
    Ok(allowed)
}

#[test]
fn character_deleted_skips_the_deleted_slots_own_comthink() -> io::Result<()> {
    let source = TacticsSource::new().finish();
    let (mut world, [jack, ganz, _, _], _) = party(source)?;
    // Deleting a battle character skips the deleted slot (`beq s2, s5`), so
    // its own AI think (which would need the shared RNG) is never called.
    world.battle_ai_character_deleted_for(&mut NoAssets, ganz, ganz, None)?;
    assert!(
        world
            .battle_ai_character_deleted_for(&mut NoAssets, ganz, jack, None)
            .is_err()
    );
    Ok(())
}

#[test]
fn can_tactics_follows_promotion_and_demotion_without_rewriting_spawn_orders() -> io::Result<()> {
    let (mut world, [jack, ganz, _, _], mut interpreter) = party(TacticsSource::new().finish())?;
    assert!(can_tactics(&mut world, &mut interpreter, jack)?);
    assert!(!can_tactics(&mut world, &mut interpreter, ganz)?);

    // Changing the leader updates the live leader byte, and the status
    // parameter getter reads that same byte, including for an originally
    // unranked party member.
    world.battle_change_leader_with_scripts(&mut NoAssets, Some(&mut interpreter), ganz, true)?;
    assert_eq!(world.battle.character(ganz).unwrap().order.flags.role(), 0);
    assert_eq!(world.battle.character(jack).unwrap().order.flags.role(), 1);
    assert!(can_tactics(&mut world, &mut interpreter, ganz)?);
    assert!(!can_tactics(&mut world, &mut interpreter, jack)?);

    world.battle_change_leader_with_scripts(&mut NoAssets, Some(&mut interpreter), jack, true)?;
    assert!(can_tactics(&mut world, &mut interpreter, jack)?);
    assert!(!can_tactics(&mut world, &mut interpreter, ganz)?);
    Ok(())
}

#[test]
fn the_tactics_history_reads_the_live_role_not_the_spawn_order() -> io::Result<()> {
    let (mut world, [jack, ganz, _, _], mut interpreter) = party(TacticsSource::new().finish())?;
    assert_eq!(world.battle_tactics_actor(jack).unwrap().role, 1);
    assert_eq!(world.battle_tactics_actor(ganz).unwrap().role, 0);

    // A demoted leader keeps its spawn order's role, but its live role is
    // gone, so its breach work runs again.
    world.battle_change_leader_with_scripts(&mut NoAssets, Some(&mut interpreter), ganz, true)?;
    assert_eq!(world.battle.character(jack).unwrap().order.flags.role(), 1);
    assert_eq!(world.battle_tactics_actor(jack).unwrap().role, 0);
    assert_eq!(world.battle_tactics_actor(ganz).unwrap().role, 1);
    Ok(())
}

#[test]
fn deletion_draws_the_comthink_repick_before_the_drop_roll() -> io::Result<()> {
    // Deleting a battle character runs (A) the other slots' deletion handlers
    // (the AI think re-picks its cure target with Random(count)) before (C) the
    // acquisition's deletion handler (the normal drop's Random(100)).
    let source = TacticsSource::new().finish();
    let (mut world, [_, ganz, deleted, other], _) = party(source)?;
    {
        let character = world.battle.character_mut(deleted).unwrap();
        character.order.character = 1000;
        character.team = 1;
        character.hp_writable = true;
        character.hp = 0;
    }
    world.battle.character_mut(other).unwrap().team = 1;
    {
        let parameter = world.battle.parameters.get_mut(&deleted).unwrap();
        parameter.is_enemy = true;
        parameter.life[0x54..0x58].copy_from_slice(&[1, 0, 1, 2]);
        parameter.life[0x58..0x5c].fill(0);
        parameter.life[0x68] = 50;
    }
    let deleted_handle = handle(world.battle.character(deleted).unwrap());
    world
        .battle
        .plugins
        .get_mut(&ganz)
        .unwrap()
        .ai
        .as_mut()
        .unwrap()
        .set_cure_target(Some(deleted_handle));
    // First word 99 (the re-pick, Random(1)), second 0 (the drop roll,
    // 0 < 50 drops). The reverse order would roll 99 and drop nothing.
    let mut table = [0; crate::rng::TABLE_WORDS];
    table[2] = 99;
    table[3] = 0;
    let mut random = EngineRandom::from_state(table, 1)?;
    world.battle_delete_character_with_random(
        &mut NoAssets,
        None,
        deleted,
        true,
        Some(&mut random),
    )?;
    assert_eq!(world.battle.acquisition.drops.len(), 1);
    assert_eq!(
        world.battle.plugins[&ganz]
            .ai
            .as_ref()
            .unwrap()
            .cure_target(),
        Some(handle(world.battle.character(other).unwrap()))
    );
    Ok(())
}
