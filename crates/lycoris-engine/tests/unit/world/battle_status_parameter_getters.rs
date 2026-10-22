//! USA CharaPara0/1/12: current Param virtuals and direct field life.
//! Original e1089 HP fraction, e4060 KO branch and Goblin SetHp operands
//! exercise the production interpreter rather than the legacy profile table.
use super::*;
use crate::{
    accuracy::AccuracyPolicy,
    actors::CreateOutcome,
    checkpoint::WorldState,
    combat::{
        action::ActionState,
        assets::BattleSourceTables,
        character::{BattleCharacter, CharacterParameters},
        parameters::BattleParameters,
        setup::{BattleOrder, OrderFlags},
    },
    flags::EventFlags,
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    interpreter::{Interpreter, ScriptHost},
    rng::EngineRandom,
};
use std::sync::Arc;

fn fixture() -> io::Result<World> {
    let items: Arc<[u8]> = vec![0; ITEM_PARAMETER_BYTES].into();
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "native-status-virtual-fixture".into(),
        items.clone(),
    )?;
    let ready = seed.ready_mut().unwrap();
    for number in [1, 2, 202] {
        let prefix = ready.state.people.get_mut(number).unwrap().prefix_mut();
        for (at, value) in [(0, 75_i32), (4, 150), (8, 50), (12, 1000)] {
            prefix[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        prefix[0x24] = 41;
        prefix[0x25] = 77;
        prefix[0x54] = 6;
    }
    // Declared native enemy table addressing for the original e1089 witness.
    let mut enemies = vec![0; 90 * 0x6c];
    let row = &mut enemies[89 * 0x6c..90 * 0x6c];
    for (at, value) in [(0, 75_i32), (4, 200), (8, 0), (12, 9999)] {
        row[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    row[0x25] = 77;
    row[0x26..0x28].copy_from_slice(&1089_u16.to_le_bytes());
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy: AccuracyPolicy::Strict,
            ..PlaybackPolicy::default()
        },
    );
    world.install_session_seed(ready.clone());
    world.battle.tables = Some(Arc::new(BattleSourceTables {
        item_parameters: items,
        enemy_parameters: enemies.into(),
        ..Default::default()
    }));
    world.application.installed = true;
    world.application.records[0] = application::ProcessTask {
        number: 4,
        status: 7,
        task_present: true,
        task_ready_byte: 1,
        ..Default::default()
    };
    world.battle.managers_present = true;
    Ok(world)
}

fn standard(world: &mut World, number: u32, instance: u32) -> io::Result<ActorId> {
    let CreateOutcome::Created(actor) = world.actors.create(number, instance, None, 0)? else {
        return Err(io::Error::other(
            "status getter fixture actor was not created",
        ));
    };
    let order = BattleOrder {
        character: number,
        instance,
        stand: 0,
        placement_a: 0,
        placement_b: 3,
        placement_c: 0,
        flags: OrderFlags(1),
    };
    let parameter = BattleParameters::initialize(
        order,
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(number),
        world.battle.tables.as_ref().unwrap(),
    )?;
    world.battle.characters.push(BattleCharacter::new(
        actor,
        order,
        CharacterParameters {
            hp: parameter.hp(),
            hp_max: parameter.hp_max(),
            damage: parameter.damage_stats(),
            volty: parameter.volty(),
            ailment: parameter.ailment(),
        },
        ActionState::new(false, [0, 1, 2, 3, 4], 4),
    )?);
    let mut plugin = battle_actors::BattlePlugins::default();
    plugin.ids[3] = 0x401;
    plugin.cached_ids[3].push(0x401);
    world.battle.plugins.insert(actor, plugin);
    world.battle.parameters.insert(actor, parameter);
    Ok(actor)
}

fn shot(world: &mut World, number: u32, owner: ActorId) -> io::Result<ActorId> {
    let CreateOutcome::Created(actor) = world.actors.create(number, 0, None, 0)? else {
        return Err(io::Error::other(
            "status getter fixture shot was not created",
        ));
    };
    let mut parameter = world.battle_status_parameters(owner).unwrap().clone();
    parameter.persistent_person = None;
    let ailment = if world.battle.character(owner).unwrap().ailment == 2 {
        2
    } else {
        0
    };
    let mut character = BattleCharacter::new(
        actor,
        BattleOrder {
            character: number,
            instance: 0,
            stand: 0,
            placement_a: 0,
            placement_b: 3,
            placement_c: 0,
            flags: OrderFlags(1),
        },
        CharacterParameters {
            hp: 1,
            hp_max: 1,
            damage: parameter.damage_stats(),
            volty: 0,
            // Fresh Shot inherits only q2, independently of captured status.
            ailment,
        },
        ActionState::new(false, [0, 1, 2, 3, 4], 4),
    )?;
    character.hp_writable = false;
    character.owner = Some(owner);
    character.status_reference = Some(owner);
    world.battle.characters.push(character);
    let mut plugin = battle_actors::BattlePlugins::default();
    plugin.ids[3] = 0x402;
    plugin.cached_ids[3].push(0x402);
    plugin.parameter_alias = Some(owner);
    world.battle.plugins.insert(actor, plugin);
    world.battle.parameters.insert(actor, parameter);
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
    caller: u16,
    instance: u16,
    commands: &[u32],
) -> io::Result<usize> {
    let payload = [0x0144_5645, 0, 0]
        .into_iter()
        .chain(commands.iter().copied())
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    let random = interpreter.random.clone();
    let slot = interpreter
        .set_prepared_script_number(
            &mut WorldHost {
                world,
                assets: &mut NoAssets,
            },
            payload.into(),
            1,
            8,
            caller,
            instance,
            0.0,
        )?
        .slot
        .expect("native status witness must receive a script slot");
    interpreter.run(&mut WorldHost {
        world,
        assets: &mut NoAssets,
    })?;
    assert_eq!(interpreter.random, random, "status virtuals draw no RNG");
    assert_eq!(interpreter.command_14_counts().gapped, 0);
    assert!(world.accuracy_fault.is_none());
    assert!(!world.diagnostics().iter().any(|event| {
        event.code == "script.condition.base_unimplemented"
            || event.code == "script.command.submode_unimplemented"
    }));
    Ok(slot)
}

fn digest(world: &World, interpreter: &Interpreter) -> io::Result<String> {
    let snapshot =
        crate::session::battle_digest_publication_tests::snapshot_for(world, interpreter)?;
    Ok(interpreter.signal_digest(world.seeded_digest(snapshot.digest())))
}

#[test]
fn standard_hp_script_stores_preserve_zero_dead_and_signed_clamp_without_damage_sideeffects()
-> io::Result<()> {
    for (initial_hp, request, expected_hp, writes) in [
        (75, 0, 75, 0),
        (75, (-1_i32) as u32, 0, 1),
        (75, 9999, 200, 1),
        (0, 100, 0, 0),
    ] {
        let mut world = fixture()?;
        let actor = standard(&mut world, 202, 0)?;
        let character = world.battle.character_mut(actor).unwrap();
        character.hp = initial_hp;
        character.investigator_mut().finish.flags = 0x20;
        character.damage_times_for_script = 9;
        character.attack_hit_times = 11;
        character.action.dying_stage = 3;
        let mut expected = character.clone();
        expected.hp = expected_hp;
        let pending = world.battle.progression.pending_effects.clone();
        let mut scripts = interpreter();
        run(
            &mut world,
            &mut scripts,
            202,
            0,
            &[0x8000_0314, 0x0000_0f20, 202, request, 0],
        )?;
        assert_eq!(world.battle.character(actor).unwrap(), &expected);
        assert_eq!(world.battle.progression.pending_effects, pending);
        assert_eq!(world.stats.character_parameter_writes, writes);
        // A negative SetHp can produce HP0 without invoking damage/q10.
        assert_eq!(parameter(&mut world, 202, 0, 12, None), Some(6));
    }
    let mut world = fixture()?;
    let actor = standard(&mut world, 202, 0)?;
    let mut scripts = interpreter();
    run(
        &mut world,
        &mut scripts,
        202,
        0,
        &[
            0x8000_0314,
            0x0000_0f10,
            1000,
            202,
            // Original e202/e216/e247#3.2/39 +C8: HP <- max(9953).
            0x8000_0314,
            0x0000_0220,
            0x0000_26e1,
            0x0100_26e1,
            0,
        ],
    )?;
    assert_eq!(world.battle.character(actor).unwrap().hp, 200);
    assert_eq!(world.battle.character(actor).unwrap().ailment, 6);
    assert_eq!(world.stats.character_parameter_writes, 1);
    Ok(())
}

#[test]
fn standard_hp_script_store_publishes_canonical_person_and_shot_alias_then_replays_checkpoint()
-> io::Result<()> {
    let mut world = fixture()?;
    let actor = standard(&mut world, 1, 0)?;
    world.battle.character_mut(actor).unwrap().ailment = 2;
    let shot = shot(&mut world, 4060, actor)?;
    world.battle.character_mut(actor).unwrap().ailment = 6;
    world.battle_publish_effect_parameters();
    world.battle_sync_parameter_aliases()?;
    let checkpoint = WorldState::capture(&world);
    let mut scripts = interpreter();
    let saved_scripts = scripts.clone();
    let before = digest(&world, &scripts)?;
    let commands = [
        0x8000_0314,
        0x0000_0f20,
        1,
        99,
        0x8000_0314,
        0x0000_0210,
        34,
        0,
        0,
    ];
    let mut expected = world.battle.character(actor).unwrap().clone();
    expected.hp = 99;
    let expected_shot = world.battle.character(shot).unwrap().clone();
    run(&mut world, &mut scripts, 1, 0, &commands)?;
    assert_eq!(scripts.values.global[34], 99);
    assert_eq!(world.battle.character(actor).unwrap(), &expected);
    assert_eq!(world.battle.character(shot).unwrap(), &expected_shot);
    assert_eq!(world.battle_status_parameters(actor).unwrap().hp(), 99);
    assert_eq!(world.battle.parameters[&shot].hp(), 99);
    assert_eq!(parameter(&mut world, 4060, 0, 0, None), Some(1));
    assert_eq!(parameter(&mut world, 4060, 0, 1, None), Some(1));
    assert_eq!(parameter(&mut world, 4060, 0, 12, None), Some(2));
    let person = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap();
    assert_eq!(
        i32::from_le_bytes(person.prefix()[..4].try_into().unwrap()),
        99
    );
    assert_eq!(person.prefix()[0x54], 6);
    assert_eq!(world.stats.character_parameter_writes, 1);
    let after = digest(&world, &scripts)?;
    let expected_scripts = scripts.clone();
    assert_eq!(parameter(&mut world, 1, 0, 0, Some(135)), Some(0));
    assert_ne!(digest(&world, &scripts)?, after);
    checkpoint.restore(&mut world)?;
    scripts = saved_scripts;
    assert_eq!(digest(&world, &scripts)?, before);
    run(&mut world, &mut scripts, 1, 0, &commands)?;
    assert_eq!(scripts.values.global, expected_scripts.values.global);
    assert_eq!(scripts.random, expected_scripts.random);
    assert_eq!(digest(&world, &scripts)?, after);
    Ok(())
}
