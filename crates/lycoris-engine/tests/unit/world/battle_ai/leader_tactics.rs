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
fn usa_can_tactics_follows_promotion_and_demotion_without_rewriting_spawn_orders() -> io::Result<()>
{
    let (mut world, [jack, ganz, _, _], mut interpreter) = party(TacticsSource::new().finish())?;
    assert!(can_tactics(&mut world, &mut interpreter, jack)?);
    assert!(!can_tactics(&mut world, &mut interpreter, ganz)?);

    // ChangeLeader389F60 updates live Character+10. GetStatusParam3DB2D0
    // reads that same byte, including for an originally unranked party member.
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
