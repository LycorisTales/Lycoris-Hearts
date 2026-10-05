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

#[test]
fn flee_ball_boss_permission_refusal_preserves_control_movement_and_rng() {
    use crate::{
        combat::{
            finish::FinishCondition, movement::MovementRequest, runtime::BattleRuntime,
            setup::BattleSetup,
        },
        flags::EventFlags,
    };
    let mut world = world();
    effect_field_actors(&mut world);
    world.battle.character_mut(id(1)).unwrap().team = 0;
    world.battle.plugins.get_mut(&id(1)).unwrap().ids[0] = 0x101;
    world.battle.plugins.get_mut(&id(2)).unwrap().ids[0] = 0x102;
    world
        .battle_start_movement(
            id(1),
            MovementRequest::Direction {
                mode: -1,
                magnitude: 1.0,
                yaw: 2.0,
                flags: 1,
            },
        )
        .unwrap();
    let movement = world.battle.plugins[&id(1)].movement.clone();
    // Actual USA event416/25 (map733/EtherealQueen): code12 only.
    // Native3BFD78 adds teamFE dead/escaped; +40 for team0 stays zero.
    let mut setup = BattleSetup::default();
    setup.settings.finish = [
        FinishCondition::new(12, 0),
        FinishCondition::default(),
        FinishCondition::default(),
    ];
    world.battle.runtime = Some(BattleRuntime::test_with_initialized_finish(setup, true));
    assert_eq!(
        world
            .battle
            .runtime
            .as_ref()
            .unwrap()
            .finish()
            .unwrap()
            .escape_enabled(),
        [false, true, true, true]
    );
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(123),
    );
    let random = interpreter.random.clone();
    world
        .battle
        .progression
        .pending_effects
        .push(EffectCommand::Escape { target: id(1) });
    world
        .battle_flush_effects_with_scripts(&mut NoAssets, &mut interpreter)
        .unwrap();
    assert_eq!(interpreter.random, random);
    assert_eq!(world.battle.plugins[&id(1)].ids[0], 0x101);
    assert_eq!(world.battle.plugins[&id(2)].ids[0], 0x102);
    assert_eq!(world.battle.plugins[&id(1)].movement, movement);
    assert!(
        world
            .battle
            .plugins
            .values()
            .all(|plugin| plugin.escape.is_none())
    );
    assert!(
        world
            .battle
            .characters
            .iter()
            .all(|character| !character.escaped)
    );
}

mod captured_volty_hit {
    use super::*;
    use crate::combat::{
        collision::{HitFacts, HitRequest, resolve_hit},
        damage::{DamageAttack, DamageStats},
    };
    fn actor(index: u16) -> ActorId {
        ActorId {
            index,
            generation: 1,
        }
    }
    fn character(index: u16, number: u32, team: u8) -> BattleCharacter {
        let mut result = BattleCharacter::new(
            actor(index),
            BattleOrder {
                character: number,
                instance: 0,
                stand: 0,
                placement_a: 0,
                placement_b: 0,
                placement_c: 0,
                flags: OrderFlags(0),
            },
            CharacterParameters {
                hp: 1000,
                hp_max: 1000,
                damage: DamageStats {
                    level: 10,
                    attack: 100,
                    defence: 100,
                    ..DamageStats::default()
                },
                volty: 0,
                ailment: 0,
            },
            ActionState::new(false, [0, 1, 2, 3, 4], 4),
        )
        .unwrap();
        result.team = team;
        result.attach_status = 4;
        result.collision.on_ground = true;
        result.collision.hurt_enabled = true;
        result
    }
    fn words(draws: &[u32]) -> EngineRandom {
        let mut table = [0; crate::rng::TABLE_WORDS];
        table[2..2 + draws.len()].copy_from_slice(draws);
        EngineRandom::from_state(table, 1).unwrap()
    }
    struct ObservedHitEffects<'a> {
        inner: BattleHitEffectHost<'a>,
        seen: Vec<(u32, Option<ActorId>, ActorId, ActorId)>,
    }
    impl HitEffects for ObservedHitEffects<'_> {
        fn execute(
            &mut self,
            request: HitEffectRequest,
            characters: &mut [BattleCharacter],
            random: &mut EngineRandom,
        ) -> io::Result<u32> {
            self.seen.push((
                request.effect.id,
                request.owner,
                request.attacker,
                request.victim,
            ));
            self.inner.execute(request, characters, random)
        }
    }
    #[test]
    fn captured_4256_hit_with_zero_defence_completes_volty_gain_after_enemy_ko() -> io::Result<()> {
        // S1 diagnostic tick 898: shot 4256/1 -> enemy 1020/2, power 0.6, flags 128,
        // Status2 defence 0 at victim reward. This isolated test uses the captured
        // attack/stats and the already-produced zero-defence state; it does not
        // reconstruct the earlier effect/RNG history of the recorded battle.
        for (revision, gauge, carry_bits) in [(0, 100, 0), (50, 0, 0x4e7f_fffe), (-100, 50, 0)] {
            let mut effect_world = world();
            let template = effect_world.battle.parameters.get(&id(1)).unwrap().clone();
            let mut owner = character(1, 238, 0);
            owner.actor.generation = 3;
            owner.volty.set(50);
            owner.owned_volty = owner.volty;
            let mut shot = character(4, 4256, 0);
            shot.actor.generation = 5;
            shot.order.instance = 1;
            shot.order.placement_a = -2;
            shot.order.placement_c = 1;
            shot.owner = Some(owner.actor);
            shot.status_reference = Some(owner.actor);
            shot.volty_reference = Some(owner.actor);
            shot.hp = 1;
            shot.hp_max = 1;
            shot.hp_writable = false;
            shot.damage_stats = DamageStats {
                level: 77,
                luck: 355,
                avoidance: 288,
                attack: 323,
                defence: 476,
                dexterous: 45,
                equipment_element: 0,
                defence_element: 0,
            };
            owner.damage_stats = shot.damage_stats;
            shot.position = [399.89655, -129.24222, -381.11572];
            let mut victim = character(5, 1020, 1);
            victim.actor.generation = 3;
            victim.order.instance = 2;
            victim.order.stand = 161;
            victim.order.placement_b = 20;
            victim.order.flags = OrderFlags(1);
            victim.hp = 29;
            victim.hp_max = 29;
            victim.damage_stats = DamageStats {
                level: 2,
                luck: 42,
                avoidance: 32,
                attack: 27,
                defence: 0,
                dexterous: 5,
                equipment_element: 0,
                defence_element: 0,
            };
            victim.position = [407.02515, -84.333275, -339.6179];
            victim.volty.set(50);
            victim.owned_volty = victim.volty;
            victim.revisions.volty_up = revision;
            let hit = HitRequest {
                attacker: shot.actor,
                victim: victim.actor,
                attack: RuntimeAttack {
                    damage: DamageAttack {
                        power: 0.6,
                        damage_type: 1,
                        flags: 128,
                        element: 0,
                        attack_class: 0,
                    },
                    collision_attribute: 4,
                    target_filter: 3,
                    stop_range: 550.0,
                    reach: 0.1,
                    launch_angle: -0.5235988,
                    attack_angle: 0.0,
                    knockback: 20.0,
                    rehit_lock: f32::MAX,
                    hit_stop: 3.0,
                    hit_sound: 64,
                    hit_effect_character: 4001,
                    hit_effect_number: 1,
                    script: 0,
                    runtime_set_flag: 0,
                    add_effects: vec![
                        ApcAddEffect {
                            id: 5,
                            value: 2.0f32.to_bits(),
                        },
                        ApcAddEffect {
                            id: 9,
                            value: 3.0f32.to_bits(),
                        },
                    ],
                },
                point: [402.00812, -123.461105, -368.8236],
                volty_index: None,
                equipment_effects: Vec::new(),
            };
            let mut rows = vec![owner, shot, victim];
            // Supply the same production effect manager/parameter owner used by
            // collision. The all-zero unit RNG legitimately rejects both ailment
            // attempts (shot luck 44 minus victim resistance 5 < 91); it does not
            // reconstruct the recorded battle's earlier zero-defence producer.
            effect_world.battle.parameters.clear();
            let mut revision_stage = EffectRevisionStage::default();
            for row in &rows {
                let mut parameter = template.clone();
                parameter.persistent_person = None;
                parameter.is_enemy = row.order.character >= 1000;
                parameter.life[0x25] = row.damage_stats.level;
                for (at, value) in [(0, row.hp), (4, row.hp_max), (12, row.hp_max)] {
                    parameter.life[at..at + 4].copy_from_slice(&(value as i32).to_le_bytes());
                }
                parameter.core = CoreStats {
                    attack: row.damage_stats.attack,
                    defence: row.damage_stats.defence,
                    avoidance: row.damage_stats.avoidance,
                    luck: row.damage_stats.luck,
                };
                parameter.status2 = Status2::calculate(
                    parameter.core,
                    parameter.equipment_stats,
                    row.damage_stats.defence == 0,
                );
                effect_world.battle.parameters.insert(row.actor, parameter);
                effect_world.battle.progression.attached.insert(row.actor);
                let reference = row.status_reference.unwrap_or(row.actor);
                revision_stage.references.insert(row.actor, reference);
                revision_stage.values.insert(reference, row.revisions);
            }
            let tables = effect_world.battle.tables.clone().unwrap();
            let item_table = ItemParameters::parse(&tables.item_parameters, 1024)?;
            let mut effects = ObservedHitEffects {
                inner: BattleHitEffectHost {
                    manager: &mut effect_world.battle.effects,
                    parameters: &mut effect_world.battle.parameters,
                    acquisition: &mut effect_world.battle.acquisition,
                    progression: &mut effect_world.battle.progression,
                    seed: &mut effect_world.session_seed,
                    frame: EffectFrame {
                        battle_clock: 898.0,
                        world_clock: 0,
                        in_battle: true,
                        battle_running: true,
                        during_setup: false,
                    },
                    battle_lookup_ready: true,
                    personal_effects_owned: false,
                    hero: 1,
                    item_table: &item_table,
                    revision_stage: &mut revision_stage,
                },
                seen: Vec::new(),
            };
            let result = resolve_hit(
                &mut rows,
                &hit,
                HitFacts::default(),
                &mut words(&[0; 12]),
                &mut effects,
            )?;
            assert_eq!(
                effects.seen,
                [5, 9].map(|effect| (effect, Some(rows[0].actor), hit.attacker, hit.victim))
            );
            assert_eq!(result.effect_flags & 8, 0);
            assert!(result.damage > 29);
            assert!(result.died);
            assert_eq!((rows[2].hp, rows[2].ailment), (0, 10));
            assert_eq!(rows[2].damage_stats.defence, 0);
            assert_eq!(rows[2].volty.value, gauge);
            assert_eq!(rows[2].volty.carry.to_bits(), carry_bits);
            assert_eq!(rows[1].volty, rows[0].volty);
            assert!(rows[0].volty.value > 50);
            assert_eq!(rows[2].last_damage.unwrap().other, hit.attacker);
        }
        Ok(())
    }
}

mod absorb_hp_hit {
    use super::*;
    use crate::combat::{
        collision::{HitFacts, HitRequest, resolve_hit},
        damage::DamageStats,
    };

    struct ObservedEffects<'a> {
        inner: BattleHitEffectHost<'a>,
        seen: Vec<(HitEffectRequest, u32)>,
    }
    impl HitEffects for ObservedEffects<'_> {
        fn execute(
            &mut self,
            request: HitEffectRequest,
            characters: &mut [BattleCharacter],
            random: &mut EngineRandom,
        ) -> io::Result<u32> {
            self.seen
                .push((request, find_character(characters, request.victim)?.hp));
            self.inner.execute(request, characters, random)
        }
    }

    fn run_case(
        shot: bool,
        revision: i16,
        damage: u32,
        owner_hp: u32,
        owner_max: u32,
        victim_hp: u32,
        volty: bool,
    ) -> io::Result<(
        Vec<BattleCharacter>,
        Vec<(HitEffectRequest, u32)>,
        Vec<EffectCommand>,
    )> {
        let mut effect_world = world();
        let mut rows = std::mem::take(&mut effect_world.battle.characters);
        for (index, row) in rows.iter_mut().enumerate() {
            row.order.character = [238, 4256, 1020][index];
            row.team = u8::from(index == 2);
            row.hp = [owner_hp, 1, victim_hp][index];
            row.hp_max = [owner_max, 1, victim_hp][index];
            row.hp_writable = index != 1;
            row.collision.on_ground = true;
            row.collision.hurt_enabled = true;
            row.damage_stats = DamageStats {
                level: 10,
                attack: 100,
                defence: 100,
                ..DamageStats::default()
            };
            row.revisions.steal_hp = if index == 2 { 0 } else { revision };
            let parameter = effect_world.battle.parameters.get_mut(&row.actor).unwrap();
            parameter.persistent_person = None;
            parameter.is_enemy = index == 2;
            parameter.life[0x25] = 10;
            for (offset, value) in [(0, row.hp), (4, row.hp_max), (12, row.hp_max)] {
                parameter.life[offset..offset + 4].copy_from_slice(&(value as i32).to_le_bytes());
            }
            effect_world.battle.progression.attached.insert(row.actor);
        }
        rows[1].owner = Some(rows[0].actor);
        rows[1].status_reference = Some(rows[0].actor);
        rows[1].volty_reference = Some(rows[0].actor);
        let mut revision_stage = EffectRevisionStage::default();
        for row in &rows {
            let reference = row.status_reference.unwrap_or(row.actor);
            revision_stage.references.insert(row.actor, reference);
            revision_stage.values.insert(reference, row.revisions);
        }
        let mut attack = RuntimeAttack::native_dummy();
        attack.damage.damage_type = 4;
        attack.damage.power = damage as f32;
        // This flag excludes equipped on-hit effects, but the native owner
        // percentage at39C0E8..39C10C is independent of that later gate.
        attack.damage.flags = 0x80;
        let request = HitRequest {
            attacker: rows[usize::from(shot)].actor,
            victim: rows[2].actor,
            attack,
            point: [0.0; 3],
            volty_index: volty.then_some(0),
            equipment_effects: Vec::new(),
        };
        let tables = effect_world.battle.tables.clone().unwrap();
        let item_table = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let mut effects = ObservedEffects {
            inner: BattleHitEffectHost {
                manager: &mut effect_world.battle.effects,
                parameters: &mut effect_world.battle.parameters,
                acquisition: &mut effect_world.battle.acquisition,
                progression: &mut effect_world.battle.progression,
                seed: &mut effect_world.session_seed,
                frame: EffectFrame {
                    battle_clock: 1.0,
                    world_clock: 0,
                    in_battle: true,
                    battle_running: true,
                    during_setup: false,
                },
                battle_lookup_ready: true,
                personal_effects_owned: false,
                hero: 238,
                item_table: &item_table,
                revision_stage: &mut revision_stage,
            },
            seen: Vec::new(),
        };
        let mut random = EngineRandom::from_seed(19);
        let result = resolve_hit(
            &mut rows,
            &request,
            HitFacts::default(),
            &mut random,
            &mut effects,
        )?;
        assert_eq!(result.damage, damage);
        let seen = std::mem::take(&mut effects.seen);
        drop(effects);
        Ok((rows, seen, effect_world.battle.progression.pending_effects))
    }

    #[test]
    fn absorb_hp_keeps_integer_percent_creator_and_pre_cap_hit_damage() -> io::Result<()> {
        // Original USA OtherData5/member2 row30: [18,2,4,6,8,10].
        // Person238 has skill row30/level3, hence 6 percent. The fixed-damage
        // fixtures isolate the on-hit ABI, not Valkyrie's authored attack power.
        for (shot, damage, hp, max, victim_hp, healed, shown) in [
            (false, 133, 970, 1000, 1000, 7, 7),
            (true, 133, 999, 1000, 1000, 1, 7),
            (true, 1, 100, 1000, 1000, 0, 0),
            (true, 20_000, 100, 10_000, 37, 1200, 1200),
            (true, 200_000, 100, 20_000, 37, 9999, 9999),
        ] {
            let (rows, seen, pending) = run_case(shot, 6, damage, hp, max, victim_hp, false)?;
            assert_eq!(seen.len(), 1);
            let (request, hp_at_effect) = seen[0];
            assert_eq!(
                request.effect,
                ApcAddEffect {
                    id: 0x1018,
                    value: 6
                }
            );
            assert_eq!(request.owner, Some(rows[0].actor));
            assert_eq!(request.attacker, rows[usize::from(shot)].actor);
            assert_eq!(request.victim, rows[2].actor);
            assert_eq!(request.damage, damage as i32);
            assert_eq!(
                hp_at_effect, victim_hp,
                "native drain runs before target SetDamage"
            );
            assert_eq!(rows[0].hp, hp + healed);
            assert_eq!(rows[1].hp, 1, "the shot has no HP writer");
            assert_eq!(rows[2].hp, victim_hp.saturating_sub(damage.min(9999)));
            assert_eq!(
                pending,
                [EffectCommand::CureHp {
                    actor: rows[0].actor,
                    amount: shown
                }]
            );
        }
        Ok(())
    }

    #[test]
    fn absorb_hp_requires_positive_revision_and_normal_hit() -> io::Result<()> {
        for (revision, volty) in [(0, false), (-6, false), (6, true)] {
            let (rows, seen, pending) = run_case(true, revision, 133, 100, 1000, 1000, volty)?;
            assert!(seen.is_empty());
            assert!(pending.is_empty());
            assert_eq!(rows[0].hp, 100);
            assert_eq!(rows[2].hp, 867);
        }
        Ok(())
    }
}
