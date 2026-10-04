fn native_effect_parameter(
    world: &mut World,
    character: u32,
    variant: u32,
    code: u32,
    store: Option<u32>,
) -> Option<u32> {
    use crate::interpreter::ScriptHost;
    WorldHost {
        world,
        assets: &mut NoAssets,
    }
    .character_parameter(character, variant, code, store)
}

#[test]
fn personal_item_count43_counts_bank_prefixes_without_actor_or_battle_readiness() {
    use crate::{checkpoint::WorldState, inventory::ItemInfo};
    let mut world = world();
    let inventory = &mut world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(261)
        .unwrap()
        .inventory;
    inventory.first[0] = ItemInfo([1, 0, 99, 1]);
    inventory.first[1] = ItemInfo([2, 0, 0, 255]);
    inventory.first[3] = ItemInfo([3, 0, 1, 0]);
    inventory.second[0] = ItemInfo([4, 0, 40, 0]);
    inventory.second[1] = ItemInfo([5, 0, 20, 0]);
    inventory.second[3] = ItemInfo([6, 0, 99, 0]);
    assert_eq!(world.actors.iter().count(), 0);
    assert_eq!(world.application.task_readiness(4), 0);
    for variant in [0, 1, u32::MAX] {
        assert_eq!(
            native_effect_parameter(&mut world, 261, variant, 43, None),
            Some(4)
        );
    }
    let digest = world.seeded_digest("native personal count43".into());
    for character in [305, 9900, u32::MAX] {
        assert_eq!(
            native_effect_parameter(&mut world, character, 0, 43, None),
            Some(0)
        );
    }
    assert_eq!(
        native_effect_parameter(&mut world, 261, 0, 43, Some(99)),
        Some(0)
    );
    assert_eq!(
        world.seeded_digest("native personal count43".into()),
        digest
    );
    let saved = WorldState::capture(&world);
    let inventory = &mut world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(261)
        .unwrap()
        .inventory;
    inventory.first.fill(ItemInfo([1, 0, 0, 0]));
    inventory.second.fill(ItemInfo([2, 0, 99, 0]));
    assert_eq!(
        native_effect_parameter(&mut world, 261, 0, 43, None),
        Some(110)
    );
    saved.restore(&mut world).unwrap();
    assert_eq!(
        world.seeded_digest("native personal count43".into()),
        digest
    );
    assert_eq!(
        native_effect_parameter(&mut world, 261, 0, 43, None),
        Some(4)
    );
    world.session_seed = None;
    assert_eq!(
        native_effect_parameter(&mut world, 261, 0, 43, None),
        Some(0)
    );
}

#[test]
fn authored_story_return_count43_reads_the_persistent_inventory_through_sc14() {
    use crate::{
        flags::EventFlags, interpreter::Interpreter, inventory::ItemInfo, rng::EngineRandom,
    };
    let mut world = world();
    let person = world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(261)
        .unwrap();
    person.inventory.first[0] = ItemInfo([1, 0, 99, 1]);
    person.inventory.second[0] = ItemInfo([2, 0, 50, 0]);
    person.inventory.second[1] = ItemInfo([3, 0, 0, 0]);
    let personal = person.to_bytes();
    // Actual Event500/Script1 field-return operands at the retail failure:
    // local1001 <- CharaPara43(261/0), control210/source2B000105.
    let commands = [
        0x8000_0314,
        0x0000_0210,
        0x0000_03e9,
        0x2b00_0105,
        0x8000_0314,
        0x0000_0110,
        34,
        0x0000_03e9,
        0x8000_0314,
        0x0000_0f20,
        0x2b00_0105,
        99,
        0x8000_0314,
        0x0000_0210,
        35,
        0x2b00_0105,
        0,
    ];
    let bytes = [0x0144_5645, 0, 0]
        .into_iter()
        .chain(commands)
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    interpreter.context.build = GameBuild::Usa;
    let random = interpreter.random.clone();
    assert!(
        interpreter
            .set_prepared_script_number(
                &mut WorldHost {
                    world: &mut world,
                    assets: &mut NoAssets
                },
                bytes.into(),
                1,
                1,
                261,
                0,
                0.0,
            )
            .unwrap()
            .slot
            .is_some()
    );
    interpreter
        .run(&mut WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        })
        .unwrap();
    assert_eq!(interpreter.values.global[34], 3);
    assert_eq!(interpreter.values.global[35], 3);
    assert_eq!(interpreter.random, random);
    assert_eq!(interpreter.command_14_counts().gapped, 0);
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(261)
            .unwrap()
            .to_bytes(),
        personal
    );
    assert_eq!(world.stats.character_parameter_writes, 0);
    assert!(world.accuracy_fault.is_none());
    assert!(
        !world
            .diagnostics()
            .iter()
            .any(|event| event.code == "script.command.submode_unimplemented")
    );
}

fn effect_field_actors(world: &mut World) {
    use crate::actors::CreateOutcome;
    for (index, number) in [2001, 1, 2, 3].into_iter().enumerate() {
        let CreateOutcome::Created(actor) = world.actors.create(number, 0, None, 0).unwrap() else {
            panic!("field actor fixture did not allocate its physical slot");
        };
        assert_eq!(actor, id(index as u16));
        world.actors.get_mut(actor).unwrap().modelling_selector = Some(0);
    }
}

fn effect_ready_battle(world: &mut World, ready: bool) {
    world.application.records[0] = super::super::application::ProcessTask {
        status: 7,
        number: 4,
        task_present: true,
        task_ready_byte: u8::from(ready),
        flags: 0,
    };
}

#[test]
fn walking_effect_condition_reads_physical_distance_and_store_clears_regardless_of_value() {
    use crate::interpreter::{ConditionSlots, ScriptHost};
    let mut world = world();
    effect_field_actors(&mut world);
    world.actors.get_mut(id(1)).unwrap().walking_distance = 1000.875;
    world.actors.get_mut(id(2)).unwrap().walking_distance = -12.875;
    assert_eq!(
        native_effect_parameter(&mut world, 1, 0, 8, None),
        Some(1000)
    );
    assert_eq!(
        native_effect_parameter(&mut world, 2, 0x100, 8, None),
        Some(-12i32 as u32)
    );
    assert_eq!(
        native_effect_parameter(&mut world, 999, 0, 8, None),
        Some(0)
    );
    let slots = ConditionSlots::new(&[], 0);
    let read_condition = |world: &mut World| {
        WorldHost {
            world,
            assets: &mut NoAssets,
        }
        .condition_base_with_values(7, 0x4008_0001, 1000, &slots, &mut |_| None)
        .unwrap()
    };
    let before = read_condition(&mut world);
    assert_eq!((before.left, before.right), (1000, 1000));
    assert_eq!(
        native_effect_parameter(&mut world, 1, 0, 8, Some(u32::MAX)),
        Some(0)
    );
    assert_eq!(
        world.actors.get(id(1)).unwrap().walking_distance.to_bits(),
        0
    );
    assert_eq!(read_condition(&mut world).left, 0);
    assert_eq!(world.actors.get(id(2)).unwrap().walking_distance, -12.875);
    world.actors.get_mut(id(1)).unwrap().walking_distance = f32::NAN;
    assert_eq!(native_effect_parameter(&mut world, 1, 0, 8, None), None);
    // The native store branch never converts the invalid old float.
    assert_eq!(
        native_effect_parameter(&mut world, 1, 0, 8, Some(123)),
        Some(0)
    );
}

#[test]
fn target_effect_getter_distinguishes_selected_parameter_virtuals_and_field_hero_fallback() {
    let mut world = world();
    effect_field_actors(&mut world);
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_current_character(2);
    world.battle.character_mut(id(1)).unwrap().target = Some(id(3));
    let target = world.battle.character_mut(id(3)).unwrap();
    target.order.character = 1008;
    target.order.instance = 0x102;
    // An unready task selects the configured field hero, ignoring the query.
    assert_eq!(
        native_effect_parameter(&mut world, u32::MAX, u32::MAX, 50, None),
        Some(2)
    );
    effect_ready_battle(&mut world, false);
    assert_eq!(native_effect_parameter(&mut world, 1, 0, 50, None), Some(2));
    effect_ready_battle(&mut world, true);
    for selected in [0x401, 0x402] {
        world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = selected;
        assert_eq!(
            native_effect_parameter(&mut world, 1, 0, 50, None),
            Some(0x0002_03f0)
        );
        assert_eq!(
            native_effect_parameter(&mut world, 1, 0, 50, Some(999)),
            Some(0)
        );
        assert_eq!(world.battle.character(id(1)).unwrap().target, Some(id(3)));
    }
    world.battle.plugins.get_mut(&id(1)).unwrap().cached_ids[3].push(0x401);
    world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = 0x400;
    assert_eq!(native_effect_parameter(&mut world, 1, 0, 50, None), Some(0));
    world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = 0x401;
    world.battle.character_mut(id(1)).unwrap().target = None;
    assert_eq!(native_effect_parameter(&mut world, 1, 0, 50, None), Some(0));
    effect_ready_battle(&mut world, false);
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_current_character(9);
    assert_eq!(native_effect_parameter(&mut world, 1, 0, 50, None), Some(0));
}

#[test]
fn creator_effect_getter_follows_native_number_threshold_and_preserves_instance_low_byte() {
    let mut world = world();
    let a = world.battle.character_mut(id(1)).unwrap();
    a.order.character = 4042;
    a.owner = Some(id(2));
    let b = world.battle.character_mut(id(2)).unwrap();
    b.order.character = 4135;
    b.owner = Some(id(3));
    b.effect = false; // the source uses the order number, not this classification
    let c = world.battle.character_mut(id(3)).unwrap();
    c.order.character = 1008;
    c.order.instance = 0x101;
    c.effect = true;
    c.owner = Some(id(1)); // below2000 terminates before following this pointer
    assert_eq!(
        native_effect_parameter(&mut world, 4042, 0, 55, None),
        Some(0)
    );
    effect_ready_battle(&mut world, true);
    assert_eq!(
        native_effect_parameter(&mut world, 4042, 0, 55, None),
        Some(0x0001_03f0)
    );
    assert_eq!(
        native_effect_parameter(&mut world, 4042, 0, 55, Some(7)),
        Some(0)
    );
    assert_eq!(world.battle.character(id(1)).unwrap().owner, Some(id(2)));
    world.battle.character_mut(id(2)).unwrap().order.character = 1999;
    assert_eq!(
        native_effect_parameter(&mut world, 4042, 0, 55, None),
        Some(1999)
    );
    world.battle.character_mut(id(2)).unwrap().order.character = 2000;
    world.battle.character_mut(id(2)).unwrap().owner = None;
    assert_eq!(
        native_effect_parameter(&mut world, 4042, 0, 55, None),
        Some(0)
    );
    world.battle.character_mut(id(2)).unwrap().owner = Some(id(1));
    assert!(
        world
            .battle_effect_script_parameter(4042, 0, 55, None)
            .is_err()
    );
}

#[test]
fn rcad_weight_getter_store_borrows_clone_source_and_preserves_overlapping_sound_flags() {
    use crate::actors::{AttributeFacts, CloneOutcome};
    let mut world = world();
    effect_field_actors(&mut world);
    let source = world.actors.get_mut(id(1)).unwrap();
    source.data_attached = true;
    source.attributes = Some(AttributeFacts {
        weight_index: 5,
        ground_sound_flags: 0xbd,
        effect_root_sync: true,
        face_morph: true,
        expressions: 0xa120,
        ..Default::default()
    });
    let CloneOutcome::Created(clone) = world.actors.create_clone(id(1), 0, 1, 0).unwrap() else {
        panic!("native field clone was not created");
    };
    world
        .actors
        .get_mut(clone)
        .unwrap()
        .attributes
        .as_mut()
        .unwrap()
        .weight_index = 12;
    world.actors.get_mut(id(1)).unwrap().walking_distance = 99.875;
    world.actors.get_mut(clone).unwrap().walking_distance = 11.875;
    assert_eq!(native_effect_parameter(&mut world, 1, 1, 58, None), Some(5));
    assert_eq!(native_effect_parameter(&mut world, 1, 1, 8, None), Some(11));
    let actors = world.actors.clone();
    let before = world.seeded_digest("effect-script-checkpoint".into());
    assert_eq!(
        native_effect_parameter(&mut world, 1, 0x101, 58, Some(u32::MAX)),
        Some(0)
    );
    for actor in [id(1), clone] {
        let attributes = world.actors.get(actor).unwrap().attributes.unwrap();
        assert_eq!(attributes.weight_index, 15);
        assert_eq!(attributes.ground_sound_flags, 0xbf);
        assert!(attributes.effect_root_sync && attributes.face_morph);
        assert_eq!(attributes.expressions, 0xa120);
    }
    assert_ne!(
        world.seeded_digest("effect-script-checkpoint".into()),
        before
    );
    assert_eq!(world.actors.get(id(1)).unwrap().walking_distance, 99.875);
    world.actors = actors;
    assert_eq!(
        world.seeded_digest("effect-script-checkpoint".into()),
        before
    );
    assert_eq!(native_effect_parameter(&mut world, 1, 1, 58, None), Some(5));
    // A selected clone's missing source RCAD does not fall back to its copy.
    world.actors.get_mut(id(1)).unwrap().attributes = None;
    assert_eq!(native_effect_parameter(&mut world, 1, 1, 58, None), Some(0));
    assert_eq!(
        native_effect_parameter(&mut world, 1, 1, 58, Some(9)),
        Some(0)
    );
}

#[test]
fn escape_effect_retains_live_interpreter_for_party_follower_exit_and_native_random_order() {
    use crate::{
        combat::{
            ai::ComThinkEngine, finish::FinishCondition, movement::MovementRequest,
            runtime::BattleRuntime, setup::BattleSetup,
        },
        flags::EventFlags,
    };
    use lycoris_formats::bcb::{BcbFile, BcbLimits};
    fn exit_algorithm() -> Arc<BcbFile> {
        let mut bytes = vec![0; 0x100];
        bytes[..4].copy_from_slice(b"1bcb");
        bytes[4..8].copy_from_slice(&0x11600u32.to_le_bytes());
        bytes[10..12].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x40..0x42].copy_from_slice(&7u16.to_le_bytes());
        bytes[0x42..0x44].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x44..0x48].copy_from_slice(&0x50u32.to_le_bytes());
        bytes[0x50..0x52].copy_from_slice(&9u16.to_le_bytes());
        bytes[0x52..0x54].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x54..0x58].copy_from_slice(&0x64u32.to_le_bytes());
        bytes[0x60..0x64].copy_from_slice(&0x100u32.to_le_bytes());
        // Real state OnExit: Random(0,50000); L0=R0; End.
        for (opcode, operands) in [
            (0x0006u16, vec![0, 50_000]),
            (
                0x1000,
                vec![
                    u32::from_le_bytes([0, 0, 255, 0]),
                    u32::from_le_bytes([5, 0, 255, 0]),
                ],
            ),
            (0, vec![]),
        ] {
            bytes.extend_from_slice(&opcode.to_le_bytes());
            bytes.extend_from_slice(&[operands.len() as u8, 0]);
            for word in operands {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
        }
        Arc::new(BcbFile::parse(&bytes, BcbLimits::default()).unwrap())
    }
    for (seed, succeeds) in [(123, true), (12, false)] {
        let mut world = world();
        effect_field_actors(&mut world);
        let hero = world.battle.character_mut(id(1)).unwrap();
        hero.controlled_hero = true;
        hero.leader = true;
        hero.party_slot = Some(0);
        hero.damage_stats.level = 1;
        let follower = world.battle.character_mut(id(2)).unwrap();
        follower.party_slot = Some(1);
        follower.damage_stats.level = 1;
        follower.action.kind = 1;
        follower.action.base_status = 1;
        let enemy = world.battle.character_mut(id(3)).unwrap();
        enemy.team = 1;
        enemy.damage_stats.level = 1;
        world.battle.plugins.get_mut(&id(1)).unwrap().ids[0] = 0x101;
        let plugin = world.battle.plugins.get_mut(&id(2)).unwrap();
        plugin.ids[0] = 0x102;
        plugin.cached_ids[0].push(0x102);
        plugin.ai = Some(ComThinkEngine::new(exit_algorithm(), 2));
        plugin.ai_aux.stage = 2;
        let mut setup = BattleSetup::default();
        setup.settings.finish[0] = FinishCondition::new(6, 0);
        world.battle.runtime = Some(BattleRuntime::test_with_initialized_finish(setup, true));
        let mut interpreter = Interpreter::new(
            EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(seed),
        );
        world
            .battle_ai_attach(&mut NoAssets, id(2), &mut interpreter)
            .unwrap();
        world
            .battle_ai_run(&mut NoAssets, id(2), 1.0, &mut interpreter)
            .unwrap();
        assert_eq!(
            world.battle.plugins[&id(2)].ai.as_ref().unwrap().flow(),
            (0, 0, 0)
        );
        world.battle.character_mut(id(2)).unwrap().target = Some(id(3));
        world
            .battle_start_movement(
                id(2),
                MovementRequest::Direction {
                    mode: -1,
                    magnitude: 1.0,
                    yaw: 0.0,
                    flags: 1,
                },
            )
            .unwrap();
        assert!(world.battle.plugins[&id(2)].movement.is_moving());
        let mut expected = interpreter.random.clone();
        assert_eq!(expected.draw_modulo(100) < 90, succeeds);
        let expected_exit = if succeeds {
            // Native3D8560 calls CloseProcess twice before clearing flow.
            expected.draw_modulo(50_000);
            expected.draw_modulo(50_000)
        } else {
            0
        };
        world
            .battle
            .progression
            .pending_effects
            .push(EffectCommand::Escape { target: id(1) });
        world
            .battle_flush_effects_with_scripts(&mut NoAssets, &mut interpreter)
            .unwrap();
        assert_eq!(interpreter.random, expected);
        assert_eq!(world.battle.plugins[&id(3)].ids[0], 0x100);
        let follower = &world.battle.plugins[&id(2)];
        let engine = follower.ai.as_ref().unwrap();
        assert_eq!(engine.register_l(0).unwrap().bits, expected_exit);
        if succeeds {
            assert_eq!(world.battle.plugins[&id(1)].ids[0], 0x103);
            assert_eq!(follower.ids[0], 0x103);
            assert!(follower.escape.is_some());
            assert!(follower.cached_ids[0].contains(&0x102));
            assert_eq!(engine.flow(), (u16::MAX, u16::MAX, u16::MAX));
            assert_eq!(world.battle.character(id(2)).unwrap().target, None);
            assert!(!follower.movement.is_moving());
        } else {
            assert_eq!(world.battle.plugins[&id(1)].ids[0], 0x101);
            assert_eq!(follower.ids[0], 0x102);
            assert_eq!(engine.flow(), (0, 0, 0));
            assert_eq!(world.battle.character(id(2)).unwrap().target, Some(id(3)));
            assert!(follower.movement.is_moving());
        }
    }
}
