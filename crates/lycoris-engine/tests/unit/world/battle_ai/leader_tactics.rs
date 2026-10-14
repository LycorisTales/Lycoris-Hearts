use super::*;
use crate::{
    actors::CreateOutcome,
    combat::{
        action::{ActionState, PendingTactic},
        assets::BattleSourceTables,
        character::CharacterParameters,
        parameters::BattleParameters,
        setup::{BattleOrder, OrderFlags},
    },
    flags::EventFlags,
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
};
use lycoris_core::GameBuild;
use lycoris_formats::bcb::{BcbFile, BcbLimits};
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

#[test]
fn usa_can_tactics_waits_for_other_issuers_on_either_team() -> io::Result<()> {
    let (mut world, [jack, ganz, _, _], mut interpreter) = party(TacticsSource::new().finish())?;
    let random = interpreter.random.clone();
    for team in [0, 1] {
        world.battle.character_mut(ganz).unwrap().team = team;
        world.battle.character_mut(ganz).unwrap().action.tactic = Some(PendingTactic {
            id: 21,
            recipient: None,
            target: None,
            remaining: 120.0,
        });
        assert!(!can_tactics(&mut world, &mut interpreter, jack)?);
        world.battle.character_mut(ganz).unwrap().action.tactic = None;
        assert!(can_tactics(&mut world, &mut interpreter, jack)?);
    }
    world
        .battle
        .character_mut(jack)
        .unwrap()
        .action
        .sequencer_running = true;
    assert!(!can_tactics(&mut world, &mut interpreter, jack)?);
    world
        .battle
        .character_mut(jack)
        .unwrap()
        .action
        .sequencer_running = false;
    world
        .battle
        .character_mut(jack)
        .unwrap()
        .action
        .formation_active = true;
    assert!(!can_tactics(&mut world, &mut interpreter, jack)?);
    assert_eq!(interpreter.random, random);
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_ganz_sender_reaches_commands_and_circle_song_with_authored_gates() -> io::Result<()> {
    use lycoris_formats::{
        kods::Kods,
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::Vfs,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let mut bytes = files.read(&"1208#8.1~0".parse()?)?;
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&bytes),
        "f8714fe5ea2d314c93a0eb9922bc6e53d86b005c540d7307e5b752553cabbf82"
    );
    // Execute just Ganz's original eligibility/timer gate and sender, without
    // unrelated navigation/attacks: enter at6E6C and return at6F04. The gate,
    // sender subroutine, operands and branch targets stay byte-for-byte retail.
    bytes[0x6f04..0x6f08].fill(0);
    let mut script = BcbFile::parse(&bytes, BcbLimits::default())?;
    script.root.every_frame = Some(0x6e6c);
    assert_eq!(script.events[6], Some(0x8f0));
    let directory = files.read(&"5/25".parse()?)?;
    let disk = lycoris_core::DiskIndex(206);
    let span = Kods::parse(&directory, 0)?
        .external_span(2, source.size(disk)?)?
        .unwrap();
    let other = source.read_range(disk, span.start, span.end - span.start)?;
    let tactics = files.read_prepared(&"0/1~0".parse()?, other)?;
    let script = Arc::new(script);
    for (leader, frames, hp, volty, enemies, expected) in [
        (false, 600.0, 70, 100.0, false, None),
        (true, 599.0, 70, 100.0, false, None),
        (true, 600.0, 71, 100.0, false, None),
        (true, 600.0, 70, 0.0, false, None),
        (true, 600.0, 70, 100.0, false, Some(21)),
        (true, 600.0, 100, 100.0, true, Some(1)),
    ] {
        let (mut world, [jack, ganz, ridley, clive], mut interpreter) = party(script.clone())?;
        Arc::make_mut(world.battle.tables.as_mut().unwrap()).tactics = Arc::from(tactics.clone());
        if leader {
            world.battle_change_leader_with_scripts(
                &mut NoAssets,
                Some(&mut interpreter),
                ganz,
                true,
            )?;
        }
        world.battle_add_volty(ganz, volty - 100.0)?;
        world.battle.elapsed = frames;
        for character in &mut world.battle.characters {
            character.hp = hp;
        }
        if enemies {
            // The ordinary attack-order branch needs two opponents and an
            // eligible ally. Reuse two fixture actors as opposing-team actors.
            world.battle.character_mut(jack).unwrap().team = 1;
            world.battle.character_mut(ridley).unwrap().team = 1;
        }
        world.with_battle_ai(
            &mut NoAssets,
            ganz,
            &mut interpreter,
            |engine, host, shared| {
                let report = engine.select(host, shared, AiBudget::default())?;
                assert!(report.diagnostics.is_empty());
                Ok(())
            },
        )?;
        let pending = world.battle.character(ganz).unwrap().action.tactic;
        assert_eq!(
            pending.map(|tactic| tactic.id),
            expected,
            "leader={leader} frames={frames} hp={hp} volty={volty} enemies={enemies}"
        );
        if let Some(id) = expected {
            assert_eq!(pending.unwrap().recipient, (id == 1).then_some(clive));
            assert_eq!(pending.unwrap().target, None);
            assert!(
                world
                    .battle
                    .conversation
                    .search(Some(ganz), Some(u16::from(id)))
                    .is_some()
            );
        }
    }
    Ok(())
}
