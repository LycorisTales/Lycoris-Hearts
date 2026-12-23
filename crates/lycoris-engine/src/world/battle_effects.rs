//! Ordered special effects and persistent battle progression.
//! The collision owner stages this state together with the live roster and RNG.

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// The guard-back-attack revision: special effect type 0x73 is its only
/// writer, and its battle start adds the sign-extended low half of each
/// element's value as a halfword.
fn guard_back_attack_revision(elements: impl IntoIterator<Item = (u32, u32)>) -> i16 {
    elements
        .into_iter()
        .filter(|(id, _)| id & 0xfff == 0x73)
        .fold(0i16, |sum, (_, value)| sum.wrapping_add(value as i16))
}

/// One Random(100) at party attach, negating the ambush when it is
/// unsigned-below the summed revision.
fn ambush_negated(random: &mut EngineRandom, rate: i32) -> bool {
    random.draw_modulo(100) < rate as u32
}

#[cfg(test)]
mod status_reference_tests {
    use super::*;
    use crate::{
        combat::{
            action::ActionState,
            character::CharacterParameters,
            setup::{BattleOrder, OrderFlags},
        },
        game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    };
    use lycoris_core::GameBuild;
    use std::sync::Arc;

    fn world() -> World {
        let items: Arc<[u8]> = Arc::from(vec![0; ITEM_PARAMETER_BYTES]);
        let mut seed = SessionSeed::blank(
            GameBuild::Usa,
            "status-reference-fixture".into(),
            items.clone(),
        )
        .unwrap();
        let ready = seed.ready_mut().unwrap();
        let tables = BattleSourceTables {
            item_parameters: items,
            ..Default::default()
        };
        let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
        for (index, value) in [(1u16, 20u8), (2, 50), (3, 70)] {
            let actor = ActorId {
                index,
                generation: 1,
            };
            let person = ready.state.people.get_mut(u32::from(index)).unwrap();
            for at in [0usize, 4, 12] {
                person.prefix_mut()[at..at + 4].copy_from_slice(&100i32.to_le_bytes());
            }
            person.prefix_mut()[0x24] = value;
            let order = BattleOrder {
                character: u32::from(index),
                instance: 0,
                stand: 0,
                placement_a: 0,
                placement_b: 0,
                placement_c: 0,
                flags: OrderFlags(0),
            };
            let parameter = BattleParameters::initialize(order, Some(person), &tables).unwrap();
            let mut character = BattleCharacter::new(
                actor,
                order,
                CharacterParameters {
                    hp: 100,
                    hp_max: 100,
                    damage: parameter.damage_stats(),
                    volty: value,
                    ailment: 0,
                },
                ActionState::new(false, [0, 1, 2, 3, 4], 4),
            )
            .unwrap();
            character.attach_status = 4;
            character.owned_volty.carry = if index == 1 { 0.75 } else { 0.25 };
            let mut plugin = super::super::battle_actors::BattlePlugins::default();
            plugin.ids[3] = 0x401;
            world.battle.characters.push(character);
            world.battle.parameters.insert(actor, parameter);
            world.battle.plugins.insert(actor, plugin);
        }
        world.battle.tables = Some(Arc::new(tables));
        world.install_session_seed(ready.clone());
        world.battle_sync_shared_volty().unwrap();
        world
    }
    #[test]
    fn ether_lands_on_jack_during_an_item_motion_but_ignores_other_targets() -> io::Result<()> {
        use crate::combat::{kh2_ether::EFFECT_ID, kh2_magic::Mp};
        let mut world = world();
        world.battle.character_mut(id(3)).unwrap().team = 1;
        world.battle.character_mut(id(1)).unwrap().action.item_state = 3;
        let mp = Mp {
            mp: 15,
            ..Mp::full(100)
        };
        world.session_seed.as_mut().unwrap().state.kh2_mp = Some(mp);
        let mut revisions = world.battle_stage_effect_revisions()?;
        let tables = world.battle.tables.clone().unwrap();
        let table = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let frame = EffectFrame {
            in_battle: true,
            battle_running: true,
            ..world.battle_effect_frame(false)
        };
        let mut host = BattleHitEffectHost {
            manager: &mut world.battle.effects,
            parameters: &mut world.battle.parameters,
            acquisition: &mut world.battle.acquisition,
            progression: &mut world.battle.progression,
            revision_stage: &mut revisions,
            seed: &mut world.session_seed,
            frame,
            battle_lookup_ready: true,
            personal_effects_owned: false,
            hero: 1,
            item_table: &table,
            item_boost: None,
            charge_per_mp: Some(12.0),
        };
        let mut random = EngineRandom::from_seed(23);
        for (victim, expected) in [(id(2), 15), (id(3), 15), (id(1), 100)] {
            host.execute(
                HitEffectRequest {
                    effect: ApcAddEffect {
                        id: u32::from(EFFECT_ID),
                        value: 100,
                    },
                    attacker: id(2),
                    victim,
                    owner: Some(id(1)),
                    damage: 0,
                    aux: 0,
                    result_flags: 0,
                },
                &mut world.battle.characters,
                &mut random,
            )?;
            assert_eq!(
                host.seed.as_ref().unwrap().state.kh2_mp.unwrap().mp,
                expected
            );
            assert!(world.battle.characters.iter().all(|actor| actor.hp == 100));
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires FINALMIX_ISO"]
    fn ether_compiles_the_herb_extract_shot_with_only_its_effect_changed() -> io::Result<()> {
        use crate::combat::kh2_ether::{EFFECT_ID, Ether};
        use lycoris_assets::combat_data::PreparedCombatData;
        use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_base_source};
        let path = std::path::PathBuf::from(std::env::var_os("FINALMIX_ISO").unwrap());
        let source = open_base_source(&path, DEFAULT_READ_LIMIT)?;
        let data = PreparedCombatData::load(source.as_ref(), GameBuild::Usa, Default::default())?;
        let mut items = data.item_parameters().to_vec();
        items.copy_within(823 * 28..824 * 28, 974 * 28);
        items[974 * 28 + 6..974 * 28 + 8].copy_from_slice(&EFFECT_ID.to_le_bytes());
        items[974 * 28 + 8..974 * 28 + 12].copy_from_slice(&100u32.to_le_bytes());
        let tables = BattleSourceTables {
            item_attacks: data.item_attacks(),
            item_parameters: items.into(),
            ..Default::default()
        };
        let shots = compile_battle_sets(
            &tables,
            true,
            Some(Ether {
                item: 974,
                template: 823,
            }),
        )?;
        let mut expected = shots[&823].clone();
        let mut changed = 0;
        for attack in &mut expected {
            if let Some(effect) = attack.add_effects.first_mut() {
                assert_eq!(effect.id, 0x9016);
                *effect = ApcAddEffect {
                    id: u32::from(EFFECT_ID),
                    value: 100,
                };
                changed += 1;
            }
        }
        assert!(changed > 0);
        assert_eq!(shots[&974], expected);
        Ok(())
    }

    #[test]
    fn item_number_parameter_reads_active_action_with_task_search_and_store_gates() {
        use crate::{combat::action::ItemUse, interpreter::ScriptHost};

        fn read(
            world: &mut World,
            character: u32,
            variant: u32,
            store: Option<u32>,
        ) -> Option<u32> {
            WorldHost {
                world,
                assets: &mut NoAssets,
            }
            .character_parameter(character, variant, 57, store)
        }

        let mut world = world();
        for (actor, item) in [(id(1), 866), (id(2), 867), (id(3), 868)] {
            world.battle.plugins.get_mut(&actor).unwrap().ids[2] = 0x301;
            let action = &mut world.battle.character_mut(actor).unwrap().action;
            action.item_state = 3;
            action.item = Some(ItemUse {
                number: item,
                target_type: 1,
                motion_variant: 0,
                target: None,
                revive_identity: None,
            });
        }
        world.battle.character_mut(id(1)).unwrap().order.instance = 0x100;
        let second = world.battle.character_mut(id(2)).unwrap();
        second.order.character = 1;
        second.order.instance = 1;
        world.battle.characters.reverse();

        assert_eq!(read(&mut world, 1, 0, None), Some(0));
        world.application.records[0] = super::super::application::ProcessTask {
            status: 7,
            number: 4,
            task_present: true,
            task_ready_byte: 0,
            flags: 0,
        };
        assert_eq!(read(&mut world, 1, 0, None), Some(0));
        world.application.records[0].task_ready_byte = 1;
        assert_eq!(read(&mut world, 1, 0, None), Some(866));
        assert_eq!(read(&mut world, 1, 1, None), Some(867));
        assert_eq!(read(&mut world, 1, 0x100, None), Some(0));
        assert_eq!(read(&mut world, 1, u32::MAX, None), Some(866));
        assert_eq!(read(&mut world, u32::MAX, u32::MAX, None), Some(866));
        assert_eq!(read(&mut world, 999, 0, None), Some(0));
        assert_eq!(read(&mut world, 1, 0, Some(999)), Some(0));
        assert_eq!(read(&mut world, 1, 0, None), Some(866));
        world.battle.character_mut(id(1)).unwrap().action.item_state = 0;
        assert_eq!(read(&mut world, 1, 0, None), Some(0));
        world.battle.plugins.get_mut(&id(3)).unwrap().ids[2] = 0x300;
        assert_eq!(read(&mut world, 3, 0, None), Some(0));
        assert_eq!(world.stats.character_parameter_writes, 0);
    }
    fn id(index: u16) -> ActorId {
        ActorId {
            index,
            generation: 1,
        }
    }
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/unit/world/battle_effects/native_script_effects.rs"
    ));
    mod se_scheduling {
        use super::*;
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/unit/world/battle_effects/se_scheduling.rs"
        ));
    }
    mod weapon_learning {
        use super::*;
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/unit/world/battle_effects/weapon_learning.rs"
        ));
    }
    mod ambush_negation {
        use super::*;
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/unit/world/battle_effects/ambush_negation.rs"
        ));
    }
    mod global_friend_exp {
        use super::*;
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/unit/world/battle_effects/global_friend_exp.rs"
        ));
    }
    #[test]
    fn reward_search_uses_attachment_and_retained_party_slots_and_prunes_removed_actors() {
        let mut world = world();
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .config
            .set_party([1, 0, 0, 0, 0]);
        world.battle.plugins.get_mut(&id(1)).unwrap().attached = false;
        world.battle.character_mut(id(1)).unwrap().party_slot = Some(0);
        world.battle.plugins.get_mut(&id(2)).unwrap().attached = true;
        world.battle.character_mut(id(2)).unwrap().party_slot = Some(1);
        world.battle.plugins.get_mut(&id(3)).unwrap().attached = true;
        world.battle.character_mut(id(3)).unwrap().party_slot = None;
        world.battle.progression.used_formation.insert(id(2));
        world.battle.plugins.get_mut(&id(2)).unwrap().ids[3] = 0x402;
        world.battle.characters.reverse();
        world.battle_refresh_participants().unwrap();
        let participants = &world.battle.progression.reward_participants;
        assert_eq!(
            participants
                .iter()
                .map(|p| p.identity.actor)
                .collect::<Vec<_>>(),
            [id(1), id(2), id(3)]
        );
        assert!(!participants[0].native_order); // a configured party member can be unattached
        assert!(participants[1].native_order && participants[1].field_party_member);
        assert!(!participants[1].used_formation); // the shot plugin answers false
        assert!(!participants[2].field_party_member);
        world
            .battle
            .characters
            .retain(|character| character.actor != id(2));
        world.battle_refresh_participants().unwrap();
        assert!(
            !world
                .battle
                .progression
                .reward_participants
                .iter()
                .any(|p| p.identity.actor == id(2))
        );
    }
    #[test]
    fn declared_drop_luck_reads_persistent_orders_after_their_actors_are_removed() {
        use crate::combat::{runtime::BattleRuntime, setup::BattleSetup};
        let mut world = world();
        let mut setup = BattleSetup::default();
        for actor in [id(1), id(2), id(3)] {
            let mut order = world.battle.character(actor).unwrap().order;
            if actor == id(3) {
                order.flags = OrderFlags(1);
            }
            setup.add(order);
        }
        world.battle.runtime = Some(BattleRuntime::new(setup, false));
        for (character, base, bonus) in [(1, -20i16, 10i16), (2, 800, 500), (3, 500, 0)] {
            let person = world
                .session_seed
                .as_mut()
                .unwrap()
                .state
                .people
                .get_mut(character)
                .unwrap();
            person.prefix_mut()[0x20..0x22].copy_from_slice(&base.to_le_bytes());
            person.prefix_mut()[0x22..0x24].copy_from_slice(&bonus.to_le_bytes());
        }
        // Current team and live Status2 are irrelevant to this declared-order roll.
        world.battle.character_mut(id(1)).unwrap().team = 1;
        world
            .battle
            .parameters
            .get_mut(&id(1))
            .unwrap()
            .status2
            .luck = 200;
        world
            .battle
            .characters
            .retain(|character| character.actor != id(2));
        assert_eq!(world.battle_declared_personal_luck().unwrap(), [0, 999]);
    }
    #[test]
    fn emotion_uses_standard_party_gates_and_signed_persistent_bounds() {
        let mut world = world();
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .config
            .set_current_character(1);
        for (index, mood) in [(1, 250i16), (2, 500), (3, -500)] {
            let actor = id(index);
            world.battle.plugins.get_mut(&actor).unwrap().attached = true;
            world.battle.character_mut(actor).unwrap().party_slot = Some(index as u8 - 1);
            world
                .session_seed
                .as_mut()
                .unwrap()
                .state
                .people
                .get_mut(u32::from(index))
                .unwrap()
                .prefix_mut()[0x7a..0x7c]
                .copy_from_slice(&mood.to_le_bytes());
        }
        let mood = |world: &World, character| {
            i16::from_le_bytes(
                world
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .people
                    .get(character)
                    .unwrap()
                    .prefix()[0x7a..0x7c]
                    .try_into()
                    .unwrap(),
            )
        };
        world.battle.character_mut(id(1)).unwrap().order.instance = 0x100;
        world.battle_add_emotion(id(1), 1).unwrap();
        assert_eq!(mood(&world, 1), 250);
        world.battle_add_emotion(id(2), 1).unwrap();
        assert_eq!(mood(&world, 2), 501);
        assert_eq!(
            i16::from_le_bytes(
                world.battle_status_parameters(id(2)).unwrap().life[0x7a..0x7c]
                    .try_into()
                    .unwrap()
            ),
            501
        );
        // A copied nonhero instance writes PersonalData, without mutating its
        // independent cloned StatusParameter's life bytes.
        world.battle.character_mut(id(3)).unwrap().order.instance = 1;
        world
            .battle
            .parameters
            .get_mut(&id(3))
            .unwrap()
            .persistent_person = None;
        let copy = world.battle.parameters[&id(3)].life[0x7a..0x7c].to_vec();
        world.battle_add_emotion(id(3), 1).unwrap();
        assert_eq!(mood(&world, 3), -499);
        assert_eq!(world.battle.parameters[&id(3)].life[0x7a..0x7c], copy);
        for class in [0x400, 0x402] {
            world.battle.plugins.get_mut(&id(2)).unwrap().ids[3] = class;
            world.battle_add_emotion(id(2), 10).unwrap();
            assert_eq!(mood(&world, 2), 501);
        }
        world.battle.plugins.get_mut(&id(2)).unwrap().ids[3] = 0x401;
        world.battle.plugins.get_mut(&id(2)).unwrap().attached = false;
        world.battle_add_emotion(id(2), 10).unwrap();
        world.battle.plugins.get_mut(&id(2)).unwrap().attached = true;
        world.battle.character_mut(id(2)).unwrap().party_slot = None;
        world.battle_add_emotion(id(2), 10).unwrap();
        world.battle.character_mut(id(2)).unwrap().party_slot = Some(1);
        world.battle.character_mut(id(2)).unwrap().team = 1;
        world.battle_add_emotion(id(2), 10).unwrap();
        assert_eq!(mood(&world, 2), 501);
        world.battle.character_mut(id(2)).unwrap().team = 0;
        for (old, delta, expected) in [(999i16, 10, 1000), (-999, -10, -1000)] {
            world
                .session_seed
                .as_mut()
                .unwrap()
                .state
                .people
                .get_mut(2)
                .unwrap()
                .prefix_mut()[0x7a..0x7c]
                .copy_from_slice(&old.to_le_bytes());
            world.battle_add_emotion(id(2), delta).unwrap();
            assert_eq!(mood(&world, 2), expected);
        }
    }
    #[test]
    fn automatic_skill_refresh_preserves_and_immediately_publishes_hp() {
        let mut world = world();
        // This refresh targets the live battle Param, not NULL/field LifeData.
        world.application.records[0] = super::super::application::ProcessTask {
            status: 7,
            number: 4,
            task_present: true,
            task_ready_byte: 1,
            flags: 0,
        };
        world.battle.parameters.get_mut(&id(2)).unwrap().life[0x0c..0x10]
            .copy_from_slice(&1000i32.to_le_bytes());
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .people
            .get_mut(2)
            .unwrap()
            .prefix_mut()[0x0c..0x10]
            .copy_from_slice(&1000i32.to_le_bytes());
        let mut rows = vec![[0; 6]; 5];
        rows[4] = [0x6c, 20, 50, 100, 200, 300];
        world.battle.tables = Some(Arc::new(BattleSourceTables {
            item_parameters: Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
            skill_effects: Arc::from(rows),
            ..Default::default()
        }));
        let mut random = EngineRandom::from_seed(5);
        let subject = effect_subject(
            &world.battle.characters,
            &world.battle.parameters,
            &world.battle.progression,
            id(2),
        )
        .unwrap();
        let tables = world.battle_effect_tables().unwrap();
        let frame = world.battle_effect_frame(false);
        let output = world
            .battle
            .effects
            .execute_skill(&subject, 5, 1, &tables.skill_effects, frame, &mut random)
            .unwrap();
        world
            .battle_apply_effect_output_with_random(output, Some(&mut random))
            .unwrap();
        assert_eq!(world.battle.character(id(2)).unwrap().hp_max, 120);
        world.battle.character_mut(id(2)).unwrap().hp = 110;
        world.battle_publish_effect_parameters();
        world
            .battle_apply_reward_updates(
                &mut NoAssets,
                None,
                SettlementOutput {
                    updates: vec![
                        RewardUpdate::PersonalSkill {
                            character: 2,
                            progress: PersonalSkillProgress {
                                row: 5,
                                level: 2,
                                battles: 0,
                                formation_battles: 0,
                            },
                        },
                        RewardUpdate::RefreshSkill {
                            actor: id(2),
                            row: 5,
                            level: 2,
                        },
                    ],
                    complete: false,
                },
                &mut random,
            )
            .unwrap();
        let actor = world.battle.character(id(2)).unwrap();
        assert_eq!((actor.hp, actor.hp_max), (110, 150));
        assert_eq!(
            i32::from_le_bytes(
                world
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .people
                    .get(2)
                    .unwrap()
                    .prefix()[0..4]
                    .try_into()
                    .unwrap()
            ),
            110
        );
        assert_eq!(
            i32::from_le_bytes(
                world.battle.parameters[&id(2)].life[0..4]
                    .try_into()
                    .unwrap()
            ),
            110
        );
    }
    fn cached_revision_world() -> World {
        let mut world = world();
        world.battle.tables = Some(Arc::new(BattleSourceTables {
            item_parameters: Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
            ..Default::default()
        }));
        let owner = world.battle.character_mut(id(1)).unwrap();
        owner.revisions.move_speed = 5;
        owner.action.untargetable = true;
        world.battle_test_retain_parameter(id(1), 0x401).unwrap();
        world.battle_test_clear_parameter_view(id(1)).unwrap();
        world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = 0x400;
        let mut parameter = world.battle_status_parameters(id(1)).unwrap().clone();
        parameter.persistent_person = None;
        world.battle_test_clear_parameter_view(id(3)).unwrap();
        world.battle.parameters.insert(id(3), parameter);
        let plugin = world.battle.plugins.get_mut(&id(3)).unwrap();
        plugin.ids[3] = 0x402;
        plugin.parameter_alias = Some(id(1));
        plugin.leader_status_owner = Some(id(1));
        let shot = world.battle.character_mut(id(3)).unwrap();
        shot.status_reference = Some(id(1));
        shot.volty_enabled = true;
        world.battle_sync_shared_volty().unwrap();
        world.battle_stage_effect_revisions().unwrap();
        world
    }
    #[test]
    fn revision_staging_preserves_selected_status_before_task4_without_binding_se_owner() {
        let mut world = cached_revision_world();
        assert_ne!(world.application.task_readiness(4), 4);
        world
            .battle
            .effects
            .owners
            .push(crate::combat::effects::EffectOwner {
                identity: effect_identity(world.battle.character(id(3)).unwrap()),
                revision_owner: Some(id(1)),
                revisions: EffectRevisions {
                    move_speed: 999,
                    ..Default::default()
                },
                elements: Vec::new(),
            });
        let stage = world.battle_stage_effect_revisions().unwrap();
        assert_eq!(
            stage.references.get(&id(3)),
            Some(&id(1)),
            "Shot direct getter retains creator status"
        );
        assert_eq!(stage.values[&id(1)].move_speed, 5);
        assert_eq!(world.battle_status_revisions(id(1)).unwrap().move_speed, 5);
        assert_eq!(
            world.battle.character(id(3)).unwrap().revisions.move_speed,
            5
        );
        assert_eq!(
            world.battle.character(id(1)).unwrap().revisions,
            EffectRevisions::default(),
            "active Base still exposes reset dummy"
        );
        let owner = &world.battle.effects.owners[0];
        assert_eq!(
            owner.revision_owner, None,
            "a sound effect without a ready battle character cannot bind direct status"
        );
        assert_eq!(owner.revisions, EffectRevisions::default());
    }

    #[test]
    fn shot_revision_hooks_write_the_cached_status_and_base_reads_reset_the_dummy() {
        let mut world = cached_revision_world();
        world.application.records[0] = super::super::application::ProcessTask {
            status: 7,
            number: 4,
            task_present: true,
            task_ready_byte: 1,
            flags: 0,
        };
        let mut random = EngineRandom::from_seed(40);
        for (actor, amount) in [(id(3), 17u32), (id(1), 99)] {
            let subject = effect_subject(
                &world.battle.characters,
                &world.battle.parameters,
                &world.battle.progression,
                actor,
            )
            .unwrap();
            let frame = EffectFrame {
                battle_clock: 0.0,
                world_clock: 0,
                in_battle: true,
                battle_running: true,
                during_setup: false,
            };
            let output = world
                .battle
                .effects
                .execute(
                    EffectRequest {
                        id: 0xd039,
                        value: (60 << 16) | amount,
                        executor: None,
                        target: subject.identity,
                        damage: 0,
                        aux: -1,
                        result_flags: [0; 2],
                    },
                    &subject,
                    None,
                    frame,
                    &mut random,
                )
                .unwrap();
            assert_eq!(output.disposition, EffectDisposition::Applied);
            world
                .battle_apply_effect_output_with_random(output, Some(&mut random))
                .unwrap();
            assert_eq!(world.battle_status_revisions(id(1)).unwrap().move_speed, 22);
            assert_eq!(
                world.battle.character(id(3)).unwrap().revisions.move_speed,
                22
            );
            assert_eq!(
                world.battle.character(id(1)).unwrap().revisions,
                EffectRevisions::default()
            );
        }
        let output = world
            .battle_abort_special_effect(id(3), 0xd039, 0xffff, None, true)
            .unwrap();
        world
            .battle_apply_effect_output_with_random(output, Some(&mut random))
            .unwrap();
        assert_eq!(world.battle_status_revisions(id(1)).unwrap().move_speed, 5);
        assert_eq!(
            world.battle.character(id(3)).unwrap().revisions.move_speed,
            5
        );
        world.battle_test_restore_parameter(id(1), 0x401).unwrap();
        world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = 0x401;
        assert_eq!(
            world.battle.character(id(1)).unwrap().revisions.move_speed,
            5
        );
    }
    #[test]
    fn null_life_and_recalculate_virtuals_leave_shot_and_cached_status_unchanged() {
        let mut world = cached_revision_world();
        let cached_life = world.battle_status_parameters(id(1)).unwrap().life.clone();
        // The active Shot snapshot deliberately differs from its computed
        // status, so a mistaken RecalculateStatus call is observable.
        world.battle.parameters.get_mut(&id(3)).unwrap().life[0x14..0x16]
            .copy_from_slice(&99i16.to_le_bytes());
        let shot_life = world.battle.parameters[&id(3)].life.clone();
        let shot_core = world.battle.parameters[&id(3)].core;
        world
            .battle_apply_effect_output_with_random(
                EffectOutput {
                    disposition: EffectDisposition::Applied,
                    result_flags: [0; 2],
                    commands: vec![
                        EffectCommand::BonusDelta {
                            actor: id(3),
                            stat: BonusStat::Attack,
                            amount: 9,
                        },
                        EffectCommand::BonusDelta {
                            actor: id(3),
                            stat: BonusStat::HpMax,
                            amount: 30,
                        },
                        EffectCommand::Recalculate { actor: id(3) },
                        EffectCommand::BonusDelta {
                            actor: id(1),
                            stat: BonusStat::Attack,
                            amount: 15,
                        },
                        EffectCommand::Recalculate { actor: id(1) },
                    ],
                },
                None,
            )
            .unwrap();
        assert_eq!(
            world.battle_status_parameters(id(1)).unwrap().life,
            cached_life
        );
        assert_eq!(world.battle.parameters[&id(3)].life, shot_life);
        assert_eq!(world.battle.parameters[&id(3)].core, shot_core);
        let shot = world.battle.character(id(3)).unwrap();
        assert_eq!((shot.hp, shot.hp_max), (1, 1));
        world.battle_set_untargetable(id(1), false).unwrap();
        world.battle_set_untargetable(id(3), true).unwrap();
        assert!(!world.battle.character(id(3)).unwrap().action.untargetable);
        world.battle_test_restore_parameter(id(1), 0x401).unwrap();
        world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = 0x401;
        assert!(world.battle.character(id(1)).unwrap().action.untargetable);
    }
    #[test]
    fn base_and_shot_deletion_use_live_reward_virtuals_even_with_a_cached_standard_status() {
        for class in [0x400, 0x402] {
            let mut world = world();
            world.battle.tables = Some(Arc::new(BattleSourceTables {
                item_parameters: Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
                ..Default::default()
            }));
            let parameter = world.battle.parameters.get_mut(&id(2)).unwrap();
            parameter.life[0x28..0x2a].copy_from_slice(&500u16.to_le_bytes());
            parameter.life[0x2a..0x2c].copy_from_slice(&100u16.to_le_bytes());
            world.battle_test_retain_parameter(id(2), 0x401).unwrap();
            let plugin = world.battle.plugins.get_mut(&id(2)).unwrap();
            plugin.ids[3] = class;
            plugin.attached = true;
            let character = world.battle.character_mut(id(2)).unwrap();
            character.team = 1;
            character.hp = if class == 0x402 { 75 } else { 0 };
            world.battle.progression.normal_items.insert(id(2), 1);
            world.battle.acquisition.money = 11;
            world.battle.acquisition.experience = 12;
            world.battle.acquisition.special_drop = Some((1, 10));
            let mut random = EngineRandom::from_seed(37);
            let before = random.clone();
            world
                .battle_collect_deleted_reward(id(2), &mut random)
                .unwrap();
            assert_eq!(world.battle.acquisition.money, 11);
            assert_eq!(world.battle.acquisition.experience, 12);
            assert!(world.battle.acquisition.drops.is_empty());
            assert_eq!(world.battle.acquisition.special_drop, Some((1, 10)));
            assert_eq!(random, before);
        }
    }
    #[test]
    fn settled_personal_skill_updates_the_cached_standard_status() {
        let mut world = world();
        world.battle.tables = Some(Arc::new(BattleSourceTables {
            item_parameters: Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
            ..Default::default()
        }));
        world.battle_test_retain_parameter(id(1), 0x401).unwrap();
        world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = 0x400;
        let progress = PersonalSkillProgress {
            row: 3,
            level: 2,
            battles: 7,
            formation_battles: 4,
        };
        world
            .battle_apply_reward_updates(
                &mut NoAssets,
                None,
                SettlementOutput {
                    updates: vec![RewardUpdate::PersonalSkill {
                        character: 1,
                        progress,
                    }],
                    complete: false,
                },
                &mut EngineRandom::from_seed(38),
            )
            .unwrap();
        assert_eq!(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap()
                .prefix()[0x58..0x5c],
            [3, 2, 7, 4]
        );
        assert_eq!(
            world.battle_status_parameters(id(1)).unwrap().life[0x58..0x5c],
            [3, 2, 7, 4]
        );
    }
    #[test]
    fn base_and_shot_ailment_and_cure_virtuals_preserve_the_cached_standard_state() {
        for class in [0x400, 0x402] {
            let mut world = world();
            world.battle.tables = Some(Arc::new(BattleSourceTables {
                item_parameters: Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
                ..Default::default()
            }));
            world.battle.character_mut(id(1)).unwrap().ailment = 6;
            world.battle.parameters.get_mut(&id(1)).unwrap().life[0x54] = 6;
            world.battle_test_retain_parameter(id(1), 0x401).unwrap();
            world.battle_test_clear_parameter_view(id(1)).unwrap();
            world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = class;
            let mut random = EngineRandom::from_seed(39);
            let before = random.clone();
            world
                .battle_set_ailment(
                    &mut NoAssets,
                    id(1),
                    10,
                    -1.0,
                    &mut BattleFormationRuntime::Random(&mut random),
                )
                .unwrap();
            world
                .battle_set_ailment(
                    &mut NoAssets,
                    id(1),
                    0,
                    -1.0,
                    &mut BattleFormationRuntime::Random(&mut random),
                )
                .unwrap();
            world
                .battle_initialize_ailment_control(&mut NoAssets, id(1), 10, false, &mut random)
                .unwrap();
            world
                .battle_cure_hp(&mut NoAssets, id(1), u32::MAX, true)
                .unwrap();
            world
                .battle_apply_effect_output_with_random(
                    EffectOutput {
                        disposition: EffectDisposition::Applied,
                        result_flags: [0; 2],
                        commands: vec![
                            EffectCommand::SetAilment {
                                actor: id(1),
                                ailment: 10,
                                during_setup: false,
                            },
                            EffectCommand::CureHp {
                                actor: id(1),
                                amount: -1,
                            },
                            EffectCommand::SpoilHp {
                                actor: id(1),
                                amount: 1,
                            },
                        ],
                    },
                    Some(&mut random),
                )
                .unwrap();
            let actor = world.battle.character(id(1)).unwrap();
            assert_eq!((actor.hp, actor.hp_max, actor.ailment), (1, 1, 0));
            assert_eq!(world.battle_status_parameters(id(1)).unwrap().ailment(), 6);
            assert!(!world.battle.ailments.contains_key(&id(1)));
            assert!(world.battle.progression.pending_effects.is_empty());
            assert_eq!(random, before);
        }
    }
    #[test]
    fn cure_feedback_is_admitted_for_living_standard_and_capped_even_when_hp_is_full() {
        let mut world = world();
        world.battle.tables = Some(Arc::new(BattleSourceTables {
            item_parameters: Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
            ..Default::default()
        }));
        world.battle.character_mut(id(2)).unwrap().hp = 0;
        let output = EffectOutput {
            disposition: EffectDisposition::Applied,
            result_flags: [0; 2],
            commands: vec![
                EffectCommand::CureHp {
                    actor: id(1),
                    amount: -1,
                },
                EffectCommand::CureHp {
                    actor: id(2),
                    amount: 50,
                },
            ],
        };
        world
            .battle_apply_effect_output_with_random(output, None)
            .unwrap();
        assert_eq!(world.battle.character(id(1)).unwrap().hp, 100);
        assert_eq!(world.battle.character(id(2)).unwrap().hp, 0);
        assert_eq!(
            world.battle.progression.pending_effects,
            [EffectCommand::CureHp {
                actor: id(1),
                amount: 9999,
            }]
        );
        world
            .battle_cure_hp(&mut NoAssets, id(2), 50, true)
            .unwrap();
        assert_eq!(world.battle.character(id(2)).unwrap().hp, 0);
    }
    #[test]
    fn hp_spoil_queues_damage_feedback_before_the_damage_reaction() {
        for (old_hp, amount, died, low_hp) in [(100, 99, false, true), (1, 1, true, false)] {
            let mut world = world();
            world.battle.character_mut(id(1)).unwrap().hp = old_hp;
            let mut random = EngineRandom::from_seed(40);
            let mut expected = random.clone();
            if died {
                expected.draw_modulo(100);
            }
            world
                .battle_apply_effect_output_with_random(
                    EffectOutput {
                        disposition: EffectDisposition::Applied,
                        result_flags: [0; 2],
                        commands: vec![EffectCommand::SpoilHp {
                            actor: id(1),
                            amount,
                        }],
                    },
                    Some(&mut random),
                )
                .unwrap();
            let target = world.battle.character(id(1)).unwrap();
            assert_eq!(target.hp, if died { 0 } else { 1 });
            // The KO ailment waits for the queued feedback; death is not
            // untargetable.
            assert_eq!(target.ailment, 0);
            assert!(!target.action.untargetable);
            assert_eq!(
                world.battle.progression.pending_effects,
                [
                    EffectCommand::DamageFeedback {
                        actor: id(1),
                        died,
                        low_hp,
                    },
                    EffectCommand::SpoilHp {
                        actor: id(1),
                        amount,
                    },
                ]
            );
            assert_eq!(random, expected);
        }
    }
    #[test]
    fn rebirth_turns_untargetable_with_its_body_and_releases_it_at_the_end() {
        let mut world = world();
        let actor = id(2);
        world.battle.plugins.get_mut(&actor).unwrap().ids[0] = 0x102;
        for (other, effect) in [(id(1), false), (id(3), true)] {
            let character = world.battle.character_mut(other).unwrap();
            character.target = Some(actor);
            character.effect = effect;
        }
        // A dead record rebuilds the body at 1 HP; the revival HP replaces it.
        world.battle.character_mut(actor).unwrap().hp = 1;
        let mut random = EngineRandom::from_seed(42);
        let before = random.clone();
        world
            .battle_rebirth_start(
                &mut NoAssets,
                actor,
                0.2,
                &mut BattleFormationRuntime::Random(&mut random),
            )
            .unwrap();
        let revived = world.battle.character(actor).unwrap();
        assert!(revived.action.untargetable);
        assert_eq!(revived.hp, 20);
        let plugin = &world.battle.plugins[&actor];
        assert_eq!(plugin.control_halt_masks[&0x102u16], 1);
        assert!(plugin.ai_aux.paused);
        // Only a standard, non-effect character aiming at it loses its target.
        assert_eq!(world.battle.character(id(1)).unwrap().target, None);
        assert_eq!(world.battle.character(id(3)).unwrap().target, Some(actor));
        world
            .battle_rebirth_finish(
                &mut NoAssets,
                actor,
                &mut BattleFormationRuntime::Random(&mut random),
            )
            .unwrap();
        assert!(!world.battle.character(actor).unwrap().action.untargetable);
        let plugin = &world.battle.plugins[&actor];
        assert_eq!(plugin.control_halt_masks[&0x102u16], 0);
        assert!(!plugin.ai_aux.paused);
        assert_eq!(random, before);
        world.battle.character_mut(actor).unwrap().hp = 0;
        world
            .battle_rebirth_start(
                &mut NoAssets,
                actor,
                0.2,
                &mut BattleFormationRuntime::Random(&mut random),
            )
            .unwrap();
        assert_eq!(
            world.battle.character(actor).unwrap().hp,
            0,
            "a body at 0 HP refuses the revival HP"
        );
    }
    #[test]
    fn replacing_or_clearing_a_freezing_ailment_lifts_the_motion_freeze_at_once() {
        for (held, next) in [(3u8, 0u8), (3, 6), (7, 0)] {
            let mut world = world();
            let character = world.battle.character_mut(id(2)).unwrap();
            character.ailment = held;
            character.action.freeze_flags = 2;
            let command = EffectCommand::SetAilment {
                actor: id(2),
                ailment: next,
                during_setup: false,
            };
            world
                .battle_apply_effect_output_with_random(
                    EffectOutput {
                        disposition: EffectDisposition::Applied,
                        result_flags: [0; 2],
                        commands: vec![command.clone()],
                    },
                    None,
                )
                .unwrap();
            let action = &world.battle.character(id(2)).unwrap().action;
            assert_eq!(action.freeze_flags, 0);
            assert!(action.unfreeze_requested);
            assert!(world.battle.progression.pending_effects.contains(&command));
        }
    }
    struct HistoryFixture;
    impl crate::combat::tactics::TacticsHost for HistoryFixture {
        fn actor(&self, _: ActorId) -> Option<crate::combat::tactics::TacticsActorFacts> {
            Some(crate::combat::tactics::TacticsActorFacts {
                live: true,
                ..Default::default()
            })
        }
        fn other_team_characters(&self, _: ActorId) -> Vec<ActorId> {
            Vec::new()
        }
        fn closest_point(&mut self, _: ActorId, point: [f32; 3]) -> io::Result<[f32; 3]> {
            Ok(point)
        }
        fn breach_investigator(&mut self, _: ActorId) -> io::Result<Option<bool>> {
            Ok(None)
        }
        fn execute(&mut self, _: crate::combat::tactics::TacticsCommand) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn inactive_standard_histories_survive_base_and_shot_virtuals_but_selected_401_can_delete() {
        use crate::combat::tactics::{TacticsOrder, TacticsUser};
        let mut world = world();
        let mut user = TacticsUser::default();
        user.add(
            id(1),
            TacticsOrder {
                id: 0,
                sender: id(1),
                target: None,
                lifetime: f32::MAX,
            },
            &mut HistoryFixture,
        )
        .unwrap();
        world.battle.progression.tactics_users.insert(id(1), user);
        world.battle_test_retain_parameter(id(1), 0x401).unwrap();
        for class in [0x400, 0x402] {
            world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = class;
            assert!(world.battle_active_tactics(id(1), 0).is_none());
            world.battle_delete_tactics(id(1), -1).unwrap();
            world
                .battle_delete_selected_tactics(id(1), class, -1)
                .unwrap();
            assert_eq!(
                world.battle.progression.tactics_users[&id(1)]
                    .active_think()
                    .unwrap()
                    .id,
                0
            );
        }
        world
            .battle_delete_selected_tactics(id(1), 0x401, -1)
            .unwrap();
        assert!(
            world.battle.progression.tactics_users[&id(1)]
                .active_think()
                .is_none()
        );
    }
    #[test]
    fn script_gauge_assignment_uses_the_active_owner_and_clears_carry() {
        use crate::interpreter::ScriptHost;
        let mut world = world();
        let access = |world: &mut World, number, value| {
            WorldHost {
                world,
                assets: &mut NoAssets,
            }
            .character_parameter(number, 0, 63, value)
        };
        for (input, expected) in [(u32::MAX, 0), (150, 100), (50, 50)] {
            assert_eq!(access(&mut world, 2, Some(input)), Some(0));
            assert_eq!(access(&mut world, 2, None), Some(expected));
        }
        world.application.records[0] = super::super::application::ProcessTask {
            status: 7,
            number: 4,
            task_present: true,
            task_ready_byte: 1,
            flags: 0,
        };
        world
            .battle
            .plugins
            .get_mut(&id(2))
            .unwrap()
            .leader_status_owner = Some(id(1));
        assert_eq!(access(&mut world, 2, None), Some(20));
        assert_eq!(access(&mut world, 2, Some(20)), Some(0));
        world.battle_add_volty(id(2), 0.5).unwrap();
        assert_eq!(
            world.battle_get_volty(id(1)).unwrap(),
            VoltyGauge {
                value: 20,
                carry: 0.5
            }
        );
        for class in [0x400, 0x402] {
            world.battle.plugins.get_mut(&id(2)).unwrap().ids[3] = class;
            assert_eq!(access(&mut world, 2, Some(80)), Some(0));
            assert_eq!(access(&mut world, 2, None), Some(0));
            assert_eq!(access(&mut world, 1, None), Some(20));
        }
    }
    #[test]
    fn promotion_uses_new_leaders_own_gauge_and_preserves_dormant_status() {
        let mut world = world();
        let mut random = EngineRandom::from_seed(7);
        let mut assets = NoAssets;
        world.battle.character_mut(id(1)).unwrap().leader = true;
        for actor in [id(2), id(3)] {
            world
                .battle_parameter_leader_changed(&mut assets, actor, id(1), &mut random)
                .unwrap();
        }
        world.battle_add_volty(id(2), 0.5).unwrap();
        assert_eq!(
            world.battle_get_volty(id(1)).unwrap(),
            VoltyGauge {
                value: 21,
                carry: 0.25
            }
        );
        assert_eq!(
            world.battle.character(id(2)).unwrap().owned_volty,
            VoltyGauge {
                value: 50,
                carry: 0.25
            }
        );
        world
            .battle_change_leader_with_scripts(&mut assets, None, id(2), true)
            .unwrap();
        assert!(!world.battle.character(id(1)).unwrap().leader);
        assert!(world.battle.character(id(2)).unwrap().leader);
        world.battle_add_volty(id(3), 0.75).unwrap();
        assert_eq!(
            world.battle_get_volty(id(1)).unwrap(),
            VoltyGauge {
                value: 51,
                carry: 0.0
            }
        );
        assert_eq!(world.battle.character(id(1)).unwrap().owned_volty.value, 21);
        let people = &world.session_seed.as_ref().unwrap().state.people;
        assert_eq!(people.get(1).unwrap().prefix()[0x24], 21);
        assert_eq!(people.get(2).unwrap().prefix()[0x24], 51);
    }
    #[test]
    fn orphaned_gauge_reads_persistent_value_and_lives_until_last_reference_releases() {
        let mut world = world();
        let mut random = EngineRandom::from_seed(7);
        let mut assets = NoAssets;
        world
            .battle_parameter_leader_changed(&mut assets, id(2), id(1), &mut random)
            .unwrap();
        world.battle.progression.retired_volty.insert(
            id(1),
            RetiredBattleVolty {
                gauge: world.battle.character(id(1)).unwrap().owned_volty,
                persistent_person: Some(1),
            },
        );
        world
            .battle
            .characters
            .retain(|character| character.actor != id(1));
        world.battle.parameters.remove(&id(1));
        world.battle.plugins.remove(&id(1));
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .people
            .get_mut(1)
            .unwrap()
            .prefix_mut()[0x24] = 33;
        world.battle_sync_shared_volty().unwrap();
        world.battle_add_volty(id(2), 0.25).unwrap();
        assert_eq!(
            world.battle_get_volty(id(2)).unwrap(),
            VoltyGauge {
                value: 34,
                carry: 0.0
            }
        );
        assert_eq!(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap()
                .prefix()[0x24],
            34
        );
        world
            .battle_parameter_leader_changed(&mut assets, id(2), id(2), &mut random)
            .unwrap();
        assert!(world.battle.progression.retired_volty.is_empty());
        assert_eq!(
            world.battle_get_volty(id(2)).unwrap(),
            VoltyGauge {
                value: 50,
                carry: 0.25
            }
        );
    }
    #[test]
    fn base_virtual_is_zero_even_when_an_enabled_alias_retains_its_status() {
        let mut world = world();
        let mut random = EngineRandom::from_seed(7);
        world
            .battle_parameter_leader_changed(&mut NoAssets, id(2), id(1), &mut random)
            .unwrap();
        world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = 0x400;
        world.battle_sync_shared_volty().unwrap();
        assert_eq!(
            world.battle_get_volty(id(1)).unwrap(),
            VoltyGauge::default()
        );
        assert!(!world.battle.character(id(1)).unwrap().volty_enabled);
        world.battle_add_volty(id(1), 99.0).unwrap();
        world.battle_add_volty(id(2), 0.25).unwrap();
        world.battle_commit_shared_volty().unwrap();
        assert_eq!(
            world.battle.character(id(1)).unwrap().owned_volty,
            VoltyGauge {
                value: 21,
                carry: 0.0
            }
        );
        assert_eq!(
            world.battle_get_volty(id(1)).unwrap(),
            VoltyGauge::default()
        );
        assert_eq!(
            world.battle_get_volty(id(2)).unwrap(),
            VoltyGauge {
                value: 21,
                carry: 0.0
            }
        );
    }
    #[test]
    fn level_panel_recovery_cures_living_member_and_preserves_dead_nonhero() {
        let mut world = world();
        let actor = world.battle.character_mut(id(2)).unwrap();
        actor.hp = 15;
        actor.ailment = 1;
        world
            .battle_results_recover_character(
                &mut NoAssets,
                2,
                90,
                &mut BattleFormationRuntime::Random(&mut EngineRandom::from_seed(1)),
            )
            .unwrap();
        // An ailment with no effect behind it survives the cure.
        assert_eq!(
            (
                world.battle.character(id(2)).unwrap().hp,
                world.battle.character(id(2)).unwrap().ailment
            ),
            (90, 1)
        );
        let person = world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(2)
            .unwrap();
        assert_eq!(
            i32::from_le_bytes(person.prefix()[..4].try_into().unwrap()),
            90
        );
        world.battle.character_mut(id(2)).unwrap().hp = 0;
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .people
            .get_mut(2)
            .unwrap()
            .prefix_mut()[..4]
            .copy_from_slice(&0i32.to_le_bytes());
        world
            .battle_results_recover_character(
                &mut NoAssets,
                2,
                100,
                &mut BattleFormationRuntime::Random(&mut EngineRandom::from_seed(1)),
            )
            .unwrap();
        assert_eq!(world.battle.character(id(2)).unwrap().hp, 0);
        assert_eq!(
            i32::from_le_bytes(
                world
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .people
                    .get(2)
                    .unwrap()
                    .prefix()[..4]
                    .try_into()
                    .unwrap()
            ),
            0
        );
    }
    #[test]
    fn base_and_shot_level_panels_do_not_restore_the_cached_hero_status() {
        for class in [0x400, 0x402] {
            let mut world = world();
            world
                .session_seed
                .as_mut()
                .unwrap()
                .state
                .config
                .set_current_character(1);
            world
                .session_seed
                .as_mut()
                .unwrap()
                .state
                .people
                .get_mut(1)
                .unwrap()
                .prefix_mut()[..4]
                .copy_from_slice(&0i32.to_le_bytes());
            world.battle.parameters.get_mut(&id(1)).unwrap().life[..4]
                .copy_from_slice(&0i32.to_le_bytes());
            world.battle.character_mut(id(1)).unwrap().hp = 0;
            world.battle_test_retain_parameter(id(1), 0x401).unwrap();
            world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = class;
            let actor = world.battle.character_mut(id(1)).unwrap();
            actor.hp = 1;
            actor.hp_max = 1;
            world
                .battle_results_recover_character(
                    &mut NoAssets,
                    1,
                    100,
                    &mut BattleFormationRuntime::Random(&mut EngineRandom::from_seed(1)),
                )
                .unwrap();
            let actor = world.battle.character(id(1)).unwrap();
            assert_eq!((actor.hp, actor.hp_max), (1, 1));
            assert_eq!(world.battle_status_parameters(id(1)).unwrap().hp(), 0);
            assert_eq!(
                i32::from_le_bytes(
                    world
                        .session_seed
                        .as_ref()
                        .unwrap()
                        .state
                        .people
                        .get(1)
                        .unwrap()
                        .prefix()[..4]
                        .try_into()
                        .unwrap()
                ),
                0
            );
        }
    }
    #[test]
    fn dead_hero_panel_restores_aliased_hp_without_changing_knockout_or_revive_action() {
        let mut world = world();
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .config
            .set_current_character(1);
        let actor = world.battle.character_mut(id(1)).unwrap();
        actor.hp = 0;
        actor.ailment = 10;
        let person = world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .people
            .get_mut(1)
            .unwrap();
        person.prefix_mut()[..4].copy_from_slice(&0i32.to_le_bytes());
        person.prefix_mut()[4..8].copy_from_slice(&95i32.to_le_bytes());
        person.prefix_mut()[8..12].copy_from_slice(&20i32.to_le_bytes());
        person.prefix_mut()[12..16].copy_from_slice(&110i32.to_le_bytes());
        world
            .battle_results_recover_character(
                &mut NoAssets,
                1,
                999,
                &mut BattleFormationRuntime::Random(&mut EngineRandom::from_seed(1)),
            )
            .unwrap();
        let actor = world.battle.character(id(1)).unwrap();
        assert_eq!(
            (actor.hp, actor.ailment, actor.action.revive_state),
            (110, 10, 0)
        );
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
            110
        );
        world.battle_publish_effect_parameters();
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
            110
        );
    }
    #[test]
    fn a_fresh_shot_status_reference_cannot_publish_a_stale_person_record() {
        let mut world = world();
        let parameter = world.battle.parameters[&id(1)].clone();
        world.battle.parameters.insert(id(3), parameter);
        let plugin = world.battle.plugins.get_mut(&id(3)).unwrap();
        plugin.ids[3] = 0x402;
        plugin.parameter_alias = Some(id(1));
        let shot = world.battle.character_mut(id(3)).unwrap();
        shot.hp = 100;
        shot.owned_volty = VoltyGauge {
            value: 20,
            carry: 0.75,
        };
        world.battle.character_mut(id(1)).unwrap().hp = 88;
        world
            .battle_commit_volty(
                id(1),
                VoltyGauge {
                    value: 31,
                    carry: 0.5,
                },
            )
            .unwrap();
        world.battle_publish_effect_parameters();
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
            88
        );
        assert_eq!(person.prefix()[0x24], 31);
    }
    #[test]
    fn sudden_death_initializes_ko_and_clears_fake_death_with_one_roll() {
        let mut world = world();
        let seed = world.session_seed.as_mut().unwrap();
        seed.state.config.set_current_character(1);
        seed.state.people.get_mut(2).unwrap().prefix_mut()[0x7a..0x7c]
            .copy_from_slice(&500i16.to_le_bytes());
        world.battle.plugins.get_mut(&id(2)).unwrap().attached = true;
        world.battle.character_mut(id(2)).unwrap().party_slot = Some(1);
        world
            .battle
            .character_mut(id(1))
            .unwrap()
            .action
            .queue_sudden_death(id(2), 40_000);
        let target = world.battle.character_mut(id(2)).unwrap();
        target.action.fake_death = true;
        target.action.guard_counter_source = 12.0;
        let mut random = EngineRandom::from_seed(9);
        let mut expected = random.clone();
        expected.draw_modulo(100);
        world
            .battle_check_sudden_death(&mut NoAssets, id(1), &mut random)
            .unwrap();
        let target = world.battle.character(id(2)).unwrap();
        assert_eq!(
            (target.hp, target.ailment, target.action.dying_stage),
            (0, 10, 2)
        );
        assert_eq!(target.action.dying_time, 1.0);
        assert_eq!(target.action.freeze_flags & 4, 4);
        assert_eq!(
            (target.action.pending_kind, target.action.priority_floor),
            (Some(0), Some(0))
        );
        assert!(!target.action.fake_death);
        assert_eq!(target.action.guard_counter_source, 12.0);
        assert!(world.battle.ailments[&id(2)].initialised);
        assert_eq!(
            i16::from_le_bytes(
                world
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .people
                    .get(2)
                    .unwrap()
                    .prefix()[0x7a..0x7c]
                    .try_into()
                    .unwrap()
            ),
            475
        );
        assert_eq!(
            i16::from_le_bytes(
                world.battle_status_parameters(id(2)).unwrap().life[0x7a..0x7c]
                    .try_into()
                    .unwrap()
            ),
            475
        );
        assert!(
            world
                .battle
                .character(id(1))
                .unwrap()
                .action
                .sudden_death
                .is_empty()
        );
        assert_eq!(random, expected);
    }
    #[test]
    fn cached_standard_gauge_remains_distinct_from_active_shot_creator() {
        let mut world = world();
        world.battle_test_retain_parameter(id(1), 0x401).unwrap();
        let mut shot_parameter = world.battle.parameters[&id(2)].clone();
        shot_parameter.persistent_person = None;
        world.battle.parameters.insert(id(1), shot_parameter);
        let plugin = world.battle.plugins.get_mut(&id(1)).unwrap();
        plugin.ids[3] = 0x402;
        plugin.parameter_alias = Some(id(2));
        plugin.leader_status_owner = Some(id(2));
        let plugin = world.battle.plugins.get_mut(&id(3)).unwrap();
        plugin.leader_status_owner = Some(id(1));
        world.battle_sync_shared_volty().unwrap();
        world.battle_add_volty(id(3), 0.5).unwrap();
        assert_eq!(
            world.battle_get_volty(id(3)).unwrap(),
            VoltyGauge {
                value: 21,
                carry: 0.25
            }
        );
        assert_eq!(
            world.battle_get_volty(id(1)).unwrap(),
            VoltyGauge {
                value: 50,
                carry: 0.25
            }
        );
        assert_eq!(
            world.battle_status_parameters(id(1)).unwrap().life[0x24],
            21
        );
        assert_eq!(world.battle.parameters[&id(1)].life[0x24], 50);
        assert_eq!(world.battle_own_status_owner(id(1)).unwrap(), id(2));
        let plugin = world.battle.plugins.get_mut(&id(3)).unwrap();
        plugin.ids[3] = 0x402;
        plugin.parameter_alias = Some(id(1));
        // This pointer was captured before actor1 switched to its own Shot.
        assert_eq!(world.battle_own_status_owner(id(3)).unwrap(), id(1));
    }
    #[test]
    fn base_view_cannot_publish_over_retained_standard_personal_life() {
        let mut world = world();
        world.battle_test_retain_parameter(id(1), 0x401).unwrap();
        world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = 0x400;
        world.battle.character_mut(id(1)).unwrap().hp = 0;
        world.battle_publish_effect_parameters();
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
            100
        );
        assert_eq!(person.prefix()[0x24], 20);
    }
    #[test]
    fn personal_growth_updates_cached_standard_and_captured_shot_without_changing_base_view() {
        let mut world = world();
        world.battle_test_retain_parameter(id(1), 0x401).unwrap();
        world.battle_test_clear_parameter_view(id(1)).unwrap();
        world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = 0x400;
        let base = world.battle.character(id(1)).unwrap();
        let base_hp = (base.hp, base.hp_max);
        let alias = world.battle.parameters[&id(1)].clone();
        world.battle.parameters.insert(id(3), alias);
        let plugin = world.battle.plugins.get_mut(&id(3)).unwrap();
        plugin.ids[3] = 0x402;
        plugin.parameter_alias = Some(id(1));
        let shot = world.battle.character_mut(id(3)).unwrap();
        shot.hp = 1;
        shot.hp_max = 1;
        world
            .battle
            .parameters
            .get_mut(&id(3))
            .unwrap()
            .persistent_person = None;
        let person = world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .people
            .get_mut(1)
            .unwrap();
        for (at, value) in [(0, 75i32), (4, 140), (12, 200)] {
            person.prefix_mut()[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        person.prefix_mut()[0x14..0x16].copy_from_slice(&50i16.to_le_bytes());
        person.prefix_mut()[0x25] = 7;
        person.prefix_mut()[0x50..0x54].copy_from_slice(&2000u32.to_le_bytes());
        world.battle_reflect_personal_growth(1).unwrap();
        let cached = world.battle_status_parameters(id(1)).unwrap();
        assert_eq!(
            (
                cached.hp(),
                cached.hp_max(),
                cached.level(),
                cached.core.attack
            ),
            (75, 140, 7, 50)
        );
        let base = world.battle.character(id(1)).unwrap();
        assert_eq!((base.hp, base.hp_max), base_hp);
        let shot = world.battle.character(id(3)).unwrap();
        assert_eq!((shot.hp, shot.hp_max, shot.damage_stats.level), (1, 1, 7));
        world.battle_publish_effect_parameters();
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
            75
        );
        world.battle_test_restore_parameter(id(1), 0x401).unwrap();
        world.battle.plugins.get_mut(&id(1)).unwrap().ids[3] = 0x401;
        let restored = world.battle.character(id(1)).unwrap();
        assert_eq!(
            (restored.hp, restored.hp_max, restored.damage_stats.level),
            (75, 140, 7)
        );
    }
    #[test]
    fn retired_status_growth_keeps_the_captured_key_and_survives_checkpoint_with_owned_storage() {
        let mut world = world();
        world
            .battle
            .character_mut(id(1))
            .unwrap()
            .revisions
            .critical_bonus = 17;
        let parameter = world.battle.parameters[&id(1)].clone();
        world.battle.parameters.insert(id(3), parameter);
        let plugin = world.battle.plugins.get_mut(&id(3)).unwrap();
        plugin.ids[3] = 0x402;
        plugin.parameter_alias = Some(id(1));
        plugin.leader_status_owner = Some(id(2));
        let shot = world.battle.character_mut(id(3)).unwrap();
        shot.hp = 1;
        shot.hp_max = 1;
        shot.hp_writable = false;
        let allocated = world.battle.progression.retained_bytes();
        world.battle_retire_referenced_status(id(1)).unwrap();
        assert!(
            world.battle.progression.retained_bytes()
                >= allocated
                    + world.battle.progression.retired_status[&id(1)]
                        .parameters
                        .life
                        .len()
        );
        world.battle.characters.retain(|actor| actor.actor != id(1));
        world.battle.parameters.remove(&id(1));
        world.battle.plugins.remove(&id(1));
        world.battle_sync_shared_volty().unwrap();
        assert_eq!(world.battle_own_status_owner(id(3)).unwrap(), id(1));
        assert_eq!(world.battle_volty_owner(id(3)).unwrap(), id(2));
        assert_eq!(
            world.battle_status_revisions(id(1)).unwrap().critical_bonus,
            17
        );
        let digest = |world: &World| {
            let mut words = Vec::new();
            world
                .battle
                .progression
                .fold_digest(&mut |word| words.push(word));
            words
        };
        let saved = crate::checkpoint::WorldState::capture(&world);
        let before = digest(&world);
        let person = world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .people
            .get_mut(1)
            .unwrap();
        person.prefix_mut()[0x14..0x16].copy_from_slice(&50i16.to_le_bytes());
        person.prefix_mut()[0x25] = 7;
        world.battle_reflect_personal_growth(1).unwrap();
        assert_eq!(
            world.battle_status_parameters(id(1)).unwrap().core.attack,
            50
        );
        let shot = world.battle.character(id(3)).unwrap();
        assert_eq!((shot.hp, shot.hp_max, shot.damage_stats.level), (1, 1, 7));
        assert_ne!(digest(&world), before);
        saved.restore(&mut world).unwrap();
        assert_eq!(digest(&world), before);
        assert_eq!(
            world.battle_status_parameters(id(1)).unwrap().core.attack,
            0
        );
        assert_eq!(
            world.battle_status_revisions(id(1)).unwrap().critical_bonus,
            17
        );
    }
    #[test]
    fn knockout_retains_equipment_only_for_actual_party_members() {
        let mut world = world();
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .config
            .set_party([1, 0, 0, 0, 0]);
        let mut random = EngineRandom::from_seed(1);
        for actor in [id(1), id(2)] {
            assert!(world.battle.parameters[&actor].persistent_person.is_some());
            let subject = effect_subject(
                &world.battle.characters,
                &world.battle.parameters,
                &world.battle.progression,
                actor,
            )
            .unwrap();
            world
                .battle
                .effects
                .execute(
                    EffectRequest {
                        id: 0x2049,
                        value: 100,
                        executor: None,
                        target: subject.identity,
                        damage: 0,
                        aux: -1,
                        result_flags: [0; 2],
                    },
                    &subject,
                    None,
                    EffectFrame {
                        battle_clock: 0.0,
                        world_clock: 0,
                        in_battle: true,
                        battle_running: true,
                        during_setup: false,
                    },
                    &mut random,
                )
                .unwrap();
            world
                .battle_initialize_ailment_control(&mut NoAssets, actor, 10, false, &mut random)
                .unwrap();
        }
        assert!(world.battle.effects.contains(
            effect_identity(world.battle.character(id(1)).unwrap()),
            0x2049,
            0xffff
        ));
        assert!(!world.battle.effects.contains(
            effect_identity(world.battle.character(id(2)).unwrap()),
            0x2049,
            0xffff
        ));
    }
    #[test]
    fn global_effect_owner_order_survives_transfer_and_recreation_appends_at_tail() {
        use super::super::special_effects::{
            CharacterEffects, SpecialEffectCollection, SpecialEffectElement,
        };
        let mut world = world();
        let marker = |character, variant| CharacterEffects {
            character,
            variant,
            elements: vec![SpecialEffectElement {
                id: 0x5006,
                value: 11,
                runtime: [0; 2],
            }],
        };
        world.special_effects = Some(SpecialEffectCollection {
            equipment_owned: true,
            owners: vec![marker(1, 7), marker(2, 0), marker(3, 0)],
            ..Default::default()
        });
        assert_eq!(
            world.battle_effect_owner_order().unwrap(),
            [(1, 7), (2, 0), (3, 0)]
        );
        let live = effect_subject(
            &world.battle.characters,
            &world.battle.parameters,
            &world.battle.progression,
            id(1),
        )
        .unwrap();
        let field = world.special_effects.as_mut().unwrap().owners.remove(0);
        world
            .battle
            .effects
            .import_field(
                &live,
                &field,
                EffectFrame {
                    battle_clock: 0.0,
                    world_clock: 0,
                    in_battle: true,
                    battle_running: true,
                    during_setup: true,
                },
            )
            .unwrap();
        assert_eq!(
            world.battle_effect_owner_order().unwrap(),
            [(1, 7), (2, 0), (3, 0)]
        );
        let latest = world.battle.effects.export_field(live.identity).unwrap();
        world.battle_return_field_effect_owner(latest).unwrap();
        world.battle.effects.take_owner(live.identity).unwrap();
        assert_eq!(
            world.battle_effect_owner_order().unwrap(),
            [(1, 7), (2, 0), (3, 0)]
        );
        assert_eq!(
            world
                .special_effects
                .as_ref()
                .unwrap()
                .owners
                .iter()
                .map(|owner| (owner.character, owner.variant))
                .collect::<Vec<_>>(),
            [(1, 7), (2, 0), (3, 0)]
        );
        // Cleanup genuinely deletes number 2's owner. A subsequent
        // creation is a new tail link rather than a historical-slot revival.
        world.special_effects.as_mut().unwrap().owners.remove(1);
        assert_eq!(world.battle_effect_owner_order().unwrap(), [(1, 7), (3, 0)]);
        let before = {
            let mut words = Vec::new();
            world.battle.progression.fold_digest(&mut |v| words.push(v));
            words
        };
        world
            .special_effects
            .as_mut()
            .unwrap()
            .owners
            .push(marker(2, 9));
        assert_eq!(
            world.battle_effect_owner_order().unwrap(),
            [(1, 7), (3, 0), (2, 9)]
        );
        let after = {
            let mut words = Vec::new();
            world.battle.progression.fold_digest(&mut |v| words.push(v));
            words
        };
        assert_ne!(before, after);
        let restored = world.battle.progression.clone();
        let mut again = Vec::new();
        restored.fold_digest(&mut |v| again.push(v));
        assert_eq!(after, again);
    }

    #[test]
    fn null_first_variant_callback_clears_personal_ailment_but_skips_ready4_life_and_later_variant()
    {
        use super::super::special_effects::SpecialEffectCollection;
        let mut world = world();
        world.application.records[0] = super::super::application::ProcessTask {
            status: 7,
            number: 4,
            task_present: true,
            task_ready_byte: 1,
            flags: 0,
        };
        world.special_effects = Some(SpecialEffectCollection {
            equipment_owned: true,
            ..Default::default()
        });
        let identity = EffectActor {
            actor: id(1),
            character: 1,
            instance: 7,
        };
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .people
            .get_mut(1)
            .unwrap()
            .prefix_mut()[0x54] = 8;
        // The later instance 1 owns independent life data. Instance 0 shares
        // the raw ailment byte but still has an independent cached ailment;
        // its corresponding source law is covered by the next regression.
        let later = world.battle.character_mut(id(1)).unwrap();
        later.order.instance = 1;
        later.ailment = 8;
        world
            .battle
            .parameters
            .get_mut(&id(1))
            .unwrap()
            .persistent_person = None;
        world
            .battle
            .parameters
            .get_mut(&id(1))
            .unwrap()
            .set_ailment_only(None, 8);
        let before = world.battle.parameters[&id(1)].life.clone();
        let output = EffectOutput {
            disposition: EffectDisposition::Applied,
            result_flags: [0; 2],
            commands: vec![
                EffectCommand::OwnerCallback {
                    identity,
                    command: Box::new(EffectCommand::SetAilment {
                        actor: id(1),
                        ailment: 0,
                        during_setup: false,
                    }),
                },
                EffectCommand::OwnerCallback {
                    identity,
                    command: Box::new(EffectCommand::BonusDelta {
                        actor: id(1),
                        stat: BonusStat::Avoidance,
                        amount: 9990,
                    }),
                },
            ],
        };
        world
            .battle_apply_effect_output_with_random(output, None)
            .unwrap();
        assert_eq!(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap()
                .prefix()[0x54],
            0
        );
        assert_eq!(
            world.battle.character(id(1)).unwrap().ailment,
            8,
            "NULL first variant cannot target independent later instance1"
        );
        assert_eq!(
            world.battle.parameters[&id(1)].life,
            before,
            "ready4 NULL GetLifeData has no bonus inverse"
        );
    }

    #[test]
    fn null_first_owner_raw_q_alias_preserves_cached_status_control_and_replay() -> io::Result<()> {
        use super::super::special_effects::SpecialEffectCollection;
        use crate::combat::ailments::AilmentControl;
        let mut world = world();
        world.application.records[0] = super::super::application::ProcessTask {
            status: 7,
            number: 4,
            task_present: true,
            task_ready_byte: 1,
            flags: 0,
        };
        world.special_effects = Some(SpecialEffectCollection {
            equipment_owned: true,
            ..Default::default()
        });
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .people
            .get_mut(1)
            .unwrap()
            .prefix_mut()[0x54] = 8;
        world
            .battle
            .parameters
            .get_mut(&id(1))
            .unwrap()
            .set_ailment_only(None, 8);
        let mut private = world.battle.parameters[&id(1)].clone();
        private.persistent_person = None;
        world.battle.parameters.insert(id(2), private);
        for (actor, instance, elapsed) in [(id(1), 0, 101.0), (id(2), 1, 202.0)] {
            let character = world.battle.character_mut(actor).unwrap();
            character.order.character = 1;
            character.order.instance = instance;
            character.ailment = 8;
            character.ailment_elapsed = elapsed;
            let mut control = AilmentControl::new(8, true)?;
            control.incarnation = u64::from(instance) + 1;
            world.battle.ailments.insert(actor, control);
        }
        world.battle_publish_effect_parameters();
        let controls = world.battle.ailments.clone();
        let private_before = world.battle.parameters[&id(2)].clone();
        let mut replay = world.clone();
        let output = EffectOutput {
            disposition: EffectDisposition::Applied,
            result_flags: [0; 2],
            commands: vec![EffectCommand::OwnerCallback {
                identity: EffectActor {
                    actor: id(1),
                    character: 1,
                    instance: 7,
                },
                command: Box::new(EffectCommand::SetAilment {
                    actor: id(1),
                    ailment: 0,
                    during_setup: false,
                }),
            }],
        };
        for candidate in [&mut world, &mut replay] {
            candidate.battle_apply_effect_output_with_random(output.clone(), None)?;
            for _ in 0..3 {
                candidate.battle_publish_effect_parameters();
            }
            assert_eq!(
                candidate
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .people
                    .get(1)
                    .unwrap()
                    .prefix()[0x54],
                0
            );
            assert_eq!(
                candidate.battle.parameters[&id(1)].life[0x54],
                0,
                "instance0 raw pointer sees Personal q cure"
            );
            assert_eq!(
                candidate.battle.parameters[&id(1)].ailment(),
                8,
                "status+74 does not alias raw life+54"
            );
            assert_eq!(
                candidate.battle.parameters[&id(2)],
                private_before,
                "instance1 owns its raw life copy"
            );
            for (actor, elapsed) in [(id(1), 101.0), (id(2), 202.0)] {
                let character = candidate.battle.character(actor).unwrap();
                assert_eq!((character.ailment, character.ailment_elapsed), (8, elapsed));
            }
            assert_eq!(
                candidate.battle.ailments, controls,
                "NULL callback cannot finish either live controller"
            );
            assert!(candidate.battle.progression.pending_effects.is_empty());
            let parameters = BattleParameters::initialize(
                candidate.battle.character(id(1)).unwrap().order,
                candidate.session_seed.as_ref().unwrap().state.people.get(1),
                candidate.battle.tables.as_ref().unwrap(),
            )?;
            assert_eq!(
                parameters.ailment(),
                0,
                "genuine reentry seeds new cached q from current raw life"
            );
        }
        let digest = |candidate: &World| {
            let mut words = Vec::new();
            candidate.battle.fold_digest(&mut |word| words.push(word));
            words
        };
        assert_eq!(digest(&world), digest(&replay));
        Ok(())
    }

    #[test]
    fn same_q_setter_and_null_personal_write_preserve_command_order() -> io::Result<()> {
        use super::super::special_effects::SpecialEffectCollection;
        for native_setter_last in [false, true] {
            let mut world = world();
            world.application.records[0] = super::super::application::ProcessTask {
                status: 7,
                number: 4,
                task_present: true,
                task_ready_byte: 1,
                flags: 0,
            };
            world.special_effects = Some(SpecialEffectCollection {
                equipment_owned: true,
                ..Default::default()
            });
            world.battle.character_mut(id(1)).unwrap().ailment = 8;
            world
                .battle
                .parameters
                .get_mut(&id(1))
                .unwrap()
                .set_ailment_only(None, 8);
            world.battle_publish_effect_parameters();
            let mut commands = vec![
                EffectCommand::OwnerCallback {
                    identity: EffectActor {
                        actor: id(1),
                        character: 1,
                        instance: 7,
                    },
                    command: Box::new(EffectCommand::SetAilment {
                        actor: id(1),
                        ailment: 0,
                        during_setup: false,
                    }),
                },
                EffectCommand::SetAilmentParameter {
                    actor: id(1),
                    ailment: 8,
                },
            ];
            if !native_setter_last {
                commands.reverse();
            }
            world.battle_apply_effect_output_with_random(
                EffectOutput {
                    disposition: EffectDisposition::Applied,
                    result_flags: [0; 2],
                    commands,
                },
                None,
            )?;
            world.battle_publish_effect_parameters();
            let raw = if native_setter_last { 8 } else { 0 };
            assert_eq!(
                world
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .people
                    .get(1)
                    .unwrap()
                    .prefix()[0x54],
                raw
            );
            assert_eq!(world.battle.parameters[&id(1)].life[0x54], raw);
            assert_eq!(world.battle.parameters[&id(1)].ailment(), 8);
            assert_eq!(world.battle.character(id(1)).unwrap().ailment, 8);
            assert!(world.battle.progression.pending_effects.is_empty());
        }
        Ok(())
    }

    #[test]
    fn outside_ready_direct_personal_q_and_bonus_flush_only_exact_raw_lanes() -> io::Result<()> {
        use super::super::special_effects::SpecialEffectCollection;
        let mut world = world();
        assert_ne!(world.application.task_readiness(4), 4);
        world.special_effects = Some(SpecialEffectCollection {
            equipment_owned: true,
            ..Default::default()
        });
        world.battle.character_mut(id(1)).unwrap().ailment = 8;
        world
            .battle
            .parameters
            .get_mut(&id(1))
            .unwrap()
            .set_ailment_only(None, 8);
        world.battle_publish_effect_parameters();
        let old = i16::from_le_bytes(
            world.battle.parameters[&id(1)].life[0x22..0x24]
                .try_into()
                .unwrap(),
        );
        let output = EffectOutput {
            disposition: EffectDisposition::Applied,
            result_flags: [0; 2],
            commands: vec![
                EffectCommand::SetAilmentParameter {
                    actor: id(1),
                    ailment: 6,
                },
                EffectCommand::OwnerCallback {
                    identity: EffectActor {
                        actor: id(1),
                        character: 1,
                        instance: 7,
                    },
                    command: Box::new(EffectCommand::BonusDelta {
                        actor: id(1),
                        stat: BonusStat::Luck,
                        amount: 7,
                    }),
                },
            ],
        };
        world.battle_apply_effect_output_with_random(output, None)?;
        let parameter = &world.battle.parameters[&id(1)];
        assert_eq!(parameter.life[0x54], 6);
        assert_eq!(
            i16::from_le_bytes(parameter.life[0x22..0x24].try_into().unwrap()),
            old.wrapping_add(7)
        );
        assert_eq!(parameter.ailment(), 8);
        assert_eq!(world.battle.character(id(1)).unwrap().ailment, 8);
        assert_eq!(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap()
                .prefix()[0x54],
            6
        );
        Ok(())
    }

    #[test]
    fn shared_owner_attach_retire_and_reentry_transfer_one_canonical_field_view() -> io::Result<()>
    {
        use super::super::special_effects::{
            CharacterEffects, SpecialEffectCollection, SpecialEffectElement,
        };
        let mut world = world();
        world
            .session_seed
            .as_mut()
            .unwrap()
            .state
            .config
            .set_party([1, 0, 0, 0, 0]);
        world.application.records[0] = super::super::application::ProcessTask {
            status: 7,
            number: 4,
            task_present: true,
            task_ready_byte: 1,
            flags: 0,
        };
        let later = world.battle.character_mut(id(2)).unwrap();
        later.order.character = 1;
        later.order.instance = 1;
        world
            .battle
            .parameters
            .get_mut(&id(2))
            .unwrap()
            .persistent_person = None;
        world.special_effects = Some(SpecialEffectCollection {
            equipment_owned: true,
            owners: vec![CharacterEffects {
                character: 1,
                variant: 7,
                elements: vec![SpecialEffectElement {
                    id: 0x5006,
                    value: 11,
                    runtime: [0; 2],
                }],
            }],
            ..Default::default()
        });
        let mut random = EngineRandom::from_seed(43);
        let rng = random.state();
        world.battle_character_battle_start_effects(&mut NoAssets, id(1), &mut random, true)?;
        assert!(world.special_effects.as_ref().unwrap().owners.is_empty());
        assert_eq!(world.battle.effects.owners.len(), 1);
        assert_eq!(world.battle.effects.owners[0].identity.instance, 7);
        world.battle_character_battle_start_effects(&mut NoAssets, id(2), &mut random, true)?;
        assert_eq!(
            world.battle.effects.owners.len(),
            1,
            "second person instance reuses the original owner"
        );
        assert!(world.special_effects.as_ref().unwrap().owners.is_empty());
        world.battle_finish_deleted_effects(&mut NoAssets, id(2))?;
        assert_eq!(
            world.battle.effects.owners.len(),
            1,
            "another native-key actor still owns the battle view"
        );
        assert!(world.special_effects.as_ref().unwrap().owners.is_empty());
        world
            .battle
            .characters
            .retain(|character| character.actor != id(2));
        world.battle_finish_deleted_effects(&mut NoAssets, id(1))?;
        assert!(world.battle.effects.owners.is_empty());
        assert_eq!(world.special_effects.as_ref().unwrap().owners.len(), 1);
        assert_eq!(world.battle_effect_owner_order()?, [(1, 7)]);
        // The field owns the one mutable representation after exit. These
        // independent field equipment/daylight writes must survive reentry.
        let field = &mut world.special_effects.as_mut().unwrap().owners[0];
        field.elements[0].value = 19;
        field.elements.push(SpecialEffectElement {
            id: 0x2023,
            value: 10,
            runtime: [13, 0],
        });
        world.battle.progression.initialized.remove(&id(1));
        world.battle_character_battle_start_effects(&mut NoAssets, id(1), &mut random, true)?;
        assert!(world.special_effects.as_ref().unwrap().owners.is_empty());
        let identity = world.battle_effect_identity(id(1))?;
        assert_eq!(
            world.battle.effects.attack_effects(identity, 16)?,
            [(6, 19)]
        );
        let exported = world.battle.effects.export_field(identity).unwrap();
        assert_eq!(exported.variant, 7);
        assert_eq!(exported.elements[1].runtime, [13, 0]);
        assert_eq!(world.battle_effect_owner_order()?, [(1, 7)]);
        assert_eq!(
            random.state(),
            rng,
            "transfer and callback lookup consume no invented RNG"
        );
        let snapshot = world.battle.effects.clone();
        assert_eq!(snapshot, world.battle.effects);
        Ok(())
    }
    #[cfg(feature = "step2-debug")]
    #[test]
    fn a_person_record_write_shows_in_battle_as_it_is_read_live() {
        use crate::combat::{runtime::BattleRuntime, setup::BattleSetup};
        fn person(world: &mut World) -> &mut crate::personal::PersonalData {
            let seed = world.session_seed.as_mut().unwrap();
            seed.state.people.get_mut(2).unwrap()
        }
        let mut world = world();
        let mut setup = BattleSetup::default();
        for actor in [id(1), id(2), id(3)] {
            setup.add(world.battle.character(actor).unwrap().order);
        }
        world.battle.runtime = Some(BattleRuntime::new(setup, false));
        let before = *person(&mut world).prefix();
        let status2 = world.battle.parameters[&id(2)].status2;
        {
            let prefix = person(&mut world).prefix_mut();
            prefix[0..4].copy_from_slice(&40i32.to_le_bytes());
            prefix[4..8].copy_from_slice(&150i32.to_le_bytes());
            prefix[0x0c..0x10].copy_from_slice(&999i32.to_le_bytes());
            prefix[0x24] = 90;
            prefix[0x20..0x22].copy_from_slice(&300i16.to_le_bytes());
        }
        world.battle_reflect_person_life(2, &before);
        let character = world.battle.character(id(2)).unwrap();
        assert_eq!((character.hp, character.hp_max), (40, 150));
        assert_eq!(character.owned_volty.value, 90);
        assert_eq!(character.damage_stats.luck, 300);
        assert_eq!(
            world.battle.parameters[&id(2)].status2,
            status2,
            "RecalcuAll's cache waits for its next run"
        );
        world.battle_publish_effect_parameters();
        assert_eq!(
            &person(&mut world).prefix()[0..4],
            &40i32.to_le_bytes(),
            "publication keeps the edit instead of the battle's old copy"
        );
        assert_eq!(world.battle.character(id(1)).unwrap().hp, 100);
    }
    #[cfg(feature = "step2-debug")]
    #[test]
    fn end_battle_picks_a_result_and_reason_and_writes_the_result_word() {
        use crate::{
            combat::{runtime::BattleRuntime, setup::BattleSetup},
            debug_editors::DebugEditorKind,
            interpreter::Interpreter,
            pad::{CIRCLE, CROSS, DOWN},
        };
        let mut world = world();
        world.battle.runtime = Some(BattleRuntime::new(BattleSetup::default(), false));
        let flags = world.session_seed.as_ref().unwrap().state.flags.clone();
        let mut interpreter = Interpreter::new(flags, EngineRandom::from_seed(1));
        let mut press = |world: &mut World, button: u16| {
            let close = world.debug_editor_run_pad(&mut interpreter, button, button, button);
            world.debug_editor_run_pad(&mut interpreter, 0, 0, 0);
            close
        };
        assert!(world.debug_editor_open(DebugEditorKind::BattleResult, 1));
        // Down to "lose", Cross; Circle back and the choice stays on "lose".
        assert!(!press(&mut world, DOWN));
        assert!(!press(&mut world, CROSS));
        assert!(!press(&mut world, CIRCLE));
        let editor = world.debug_editors.active.as_ref().unwrap();
        assert_eq!((editor.column, editor.selected), (0, 2));
        // Cross on "lose", Down twice to "hero action", Cross.
        assert!(!press(&mut world, CROSS));
        assert!(!press(&mut world, DOWN));
        assert!(!press(&mut world, DOWN));
        assert!(press(&mut world, CROSS), "the picker closes the menu");
        assert_eq!(world.battle.result_word, 0x0203);
        assert_eq!(world.battle.runtime.as_ref().unwrap().result_word(), 0x0203);
        assert!(world.debug_editors.active.is_none());
        // Circle on the first column closes without a result.
        world.battle.result_word = 0;
        assert!(world.debug_editor_open(DebugEditorKind::BattleResult, 1));
        assert!(press(&mut world, CIRCLE));
        assert_eq!(world.battle.result_word, 0);
    }
}
use super::battle_formation::BattleFormationRuntime;
use super::*;
use crate::combat::{
    action::{ActionEffect, ItemUse},
    assets::BattleSourceTables,
    character::{BattleCharacter, VoltyGauge},
    collision::{HitEffectRequest, HitEffects, RuntimeAttack},
    damage::{CoreStats, Status2},
    effects::*,
    formation::*,
    parameters::BattleParameters,
    rewards::*,
    runtime::{BattleEffect, BattleId, BattleReply},
};
use crate::{
    game_state::ReadySessionSeed,
    interpreter::{Interpreter, ScriptValueAccess},
    rng::EngineRandom,
};
use lycoris_formats::{apc::ApcAddEffect, item_parameters::ItemParameters};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BattleTactic {
    pub id: u8,
    pub sender: ActorId,
    pub recipient: Option<ActorId>,
    pub target: Option<ActorId>,
    pub once: bool,
    pub eternal: bool,
}

/// The camp work retains the item request. Exit stage 2 uses the item only
/// after its equipment/action reset and the hero attach-status gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BattleCampItemUse {
    pub actor: ActorId,
    pub item: ItemUse,
}

/// A status parameter's Volty value and carry survive its creating actor
/// while another parameter plugin still references it.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RetiredBattleVolty {
    pub gauge: VoltyGauge,
    pub persistent_person: Option<u16>,
}

/// A shot plugin keeps the actual refcounted status, including its stat
/// and revision getters, after the creating actor is released. Shot HP
/// getters remain the base constants and do not write this kept status.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RetiredBattleStatus {
    pub parameters: BattleParameters,
    pub revisions: EffectRevisions,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleProgression {
    /// Global owner slots, including dormant field/nonparticipant keys.
    /// Transfers keep their slot; genuine cleanup removes it before recreation.
    pub effect_owner_order: Vec<(u32, u32)>,
    pub initialized: BTreeSet<ActorId>,
    pub attached: BTreeSet<ActorId>,
    pub stolen: BTreeSet<ActorId>,
    pub normal_items: BTreeMap<ActorId, u16>,
    pub last_stolen_items: BTreeMap<ActorId, Vec<u16>>,
    pub used_formation: BTreeSet<ActorId>,
    pub previous_controls: BTreeMap<ActorId, u16>,
    pub tactics: BTreeMap<ActorId, BattleTactic>,
    pub tactics_users: BTreeMap<ActorId, crate::combat::tactics::TacticsUser>,
    /// The standard plugin's acceptance defaults false; its word is queried
    /// only after its writer.
    pub tactics_acceptance: BTreeMap<ActorId, (bool, Option<u32>)>,
    pub pending_tactics_announcements: BTreeMap<ActorId, u16>,
    pub pending_tactics_replies: Vec<(ActorId, u16)>,
    pub pending_tactics_cancellations: Vec<(ActorId, u16)>,
    pub pending_camp_item_uses: Vec<BattleCampItemUse>,
    pub retired_volty: BTreeMap<ActorId, RetiredBattleVolty>,
    pub retired_status: BTreeMap<ActorId, RetiredBattleStatus>,
    pub navigators: BTreeMap<ActorId, crate::combat::formation_navigation::FormationNavigation>,
    pub hermite: crate::combat::formation_navigation::FormationHermitePool,
    pub formation_pause: Option<super::battle_formation::FormationPause>,
    pub formation_members: BTreeMap<ActorId, (ActorId, u8)>,
    pub formation_cannot_move: BTreeMap<(ActorId, u8), [f32; 3]>,
    pub earth_unrest: BTreeMap<ActorId, super::battle_tactics_execution::EarthUnrest>,
    pub field_references: BTreeMap<u32, i32>,
    pub pending_effects: Vec<EffectCommand>,
    pub item_attacks: BTreeMap<u16, Vec<RuntimeAttack>>,
    pub tactics_attacks: BTreeMap<u16, Vec<RuntimeAttack>>,
    /// Ordered identities survive battle-character deletion while EXP is reflected.
    pub reward_participants: Vec<RewardParticipant>,
}

impl BattleProgression {
    pub fn retained_bytes(&self) -> usize {
        self.effect_owner_order.capacity() * size_of::<(u32, u32)>()
            + (self.initialized.len()
                + self.attached.len()
                + self.stolen.len()
                + self.used_formation.len())
                * size_of::<ActorId>()
            + self.normal_items.len() * size_of::<(ActorId, u16)>()
            + self
                .last_stolen_items
                .values()
                .map(|items| size_of::<(ActorId, Vec<u16>)>() + items.capacity() * 2)
                .sum::<usize>()
            + self.previous_controls.len() * size_of::<(ActorId, u16)>()
            + self.tactics.len() * size_of::<(ActorId, BattleTactic)>()
            + self
                .tactics_users
                .values()
                .map(crate::combat::tactics::TacticsUser::retained_bytes)
                .sum::<usize>()
            + self.tactics_acceptance.len() * size_of::<(ActorId, (bool, Option<u32>))>()
            + self.pending_tactics_announcements.len() * size_of::<(ActorId, u16)>()
            + (self.pending_tactics_replies.capacity()
                + self.pending_tactics_cancellations.capacity())
                * size_of::<(ActorId, u16)>()
            + self.pending_camp_item_uses.capacity() * size_of::<BattleCampItemUse>()
            + self.retired_volty.len() * size_of::<(ActorId, RetiredBattleVolty)>()
            + self
                .retired_status
                .values()
                .map(|state| {
                    size_of::<(ActorId, RetiredBattleStatus)>() + state.parameters.retained_bytes()
                })
                .sum::<usize>()
            + self
                .navigators
                .values()
                .map(crate::combat::formation_navigation::FormationNavigation::retained_bytes)
                .sum::<usize>()
            + self.hermite.retained_bytes()
            + self
                .formation_pause
                .as_ref()
                .map_or(0, super::battle_formation::FormationPause::retained_bytes)
            + self.formation_members.len() * size_of::<(ActorId, (ActorId, u8))>()
            + self.formation_cannot_move.len() * size_of::<((ActorId, u8), [f32; 3])>()
            + self.earth_unrest.len()
                * size_of::<(ActorId, super::battle_tactics_execution::EarthUnrest)>()
            + self.field_references.len() * size_of::<(u32, i32)>()
            + self.pending_effects.capacity() * size_of::<EffectCommand>()
            + self.reward_participants.capacity() * size_of::<RewardParticipant>()
            + self
                .item_attacks
                .values()
                .chain(self.tactics_attacks.values())
                .map(|attacks| {
                    attacks.capacity() * size_of::<RuntimeAttack>()
                        + attacks
                            .iter()
                            .map(|a| a.add_effects.capacity() * size_of::<ApcAddEffect>())
                            .sum::<usize>()
                })
                .sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.effect_owner_order.len() as u32);
        for (character, instance) in &self.effect_owner_order {
            fold(*character);
            fold(*instance);
        }
        for set in [
            &self.initialized,
            &self.attached,
            &self.stolen,
            &self.used_formation,
        ] {
            fold(set.len() as u32);
            for actor in set {
                fold_actor(*actor, fold);
            }
        }
        for map in [&self.normal_items, &self.previous_controls] {
            fold(map.len() as u32);
            for (actor, item) in map {
                fold_actor(*actor, fold);
                fold(u32::from(*item));
            }
        }
        fold(self.last_stolen_items.len() as u32);
        for (actor, items) in &self.last_stolen_items {
            fold_actor(*actor, fold);
            fold(items.len() as u32);
            for item in items {
                fold(u32::from(*item));
            }
        }
        fold(self.tactics.len() as u32);
        for (actor, tactic) in &self.tactics {
            fold_actor(*actor, fold);
            fold(u32::from(tactic.id));
            fold_actor(tactic.sender, fold);
            fold_optional_actor(tactic.recipient, fold);
            fold_optional_actor(tactic.target, fold);
            fold(u32::from(tactic.once));
            fold(u32::from(tactic.eternal));
        }
        fold(self.field_references.len() as u32);
        for (flag, count) in &self.field_references {
            fold(*flag);
            fold(*count as u32);
        }
        fold(self.tactics_users.len() as u32);
        for (actor, user) in &self.tactics_users {
            fold_actor(*actor, fold);
            user.fold_digest(fold);
        }
        fold(self.tactics_acceptance.len() as u32);
        for (actor, (enabled, mask)) in &self.tactics_acceptance {
            fold_actor(*actor, fold);
            fold(u32::from(*enabled));
            fold(u32::from(mask.is_some()));
            if let Some(mask) = mask {
                fold(*mask);
            }
        }
        fold(self.pending_tactics_announcements.len() as u32);
        for (actor, line) in &self.pending_tactics_announcements {
            fold_actor(*actor, fold);
            fold(u32::from(*line));
        }
        for requests in [
            &self.pending_tactics_replies,
            &self.pending_tactics_cancellations,
        ] {
            fold(requests.len() as u32);
            for (actor, line) in requests {
                fold_actor(*actor, fold);
                fold(u32::from(*line));
            }
        }
        fold(self.pending_camp_item_uses.len() as u32);
        for request in &self.pending_camp_item_uses {
            fold_actor(request.actor, fold);
            fold(request.item.number);
            fold(u32::from(request.item.target_type));
            fold(u32::from(request.item.motion_variant));
            fold_optional_actor(request.item.target, fold);
            fold(u32::from(request.item.revive_identity.is_some()));
            if let Some((number, instance)) = request.item.revive_identity {
                fold(u32::from(number));
                fold(u32::from(instance));
            }
        }
        fold(self.retired_volty.len() as u32);
        for (owner, state) in &self.retired_volty {
            fold_actor(*owner, fold);
            fold(u32::from(state.gauge.value));
            fold(state.gauge.carry.to_bits());
            fold(state.persistent_person.map_or(u32::MAX, u32::from));
        }
        fold(self.retired_status.len() as u32);
        for (owner, state) in &self.retired_status {
            fold_actor(*owner, fold);
            state.parameters.fold_digest(&mut *fold);
            state.revisions.fold_digest(&mut *fold);
        }
        fold(self.navigators.len() as u32);
        for (actor, navigator) in &self.navigators {
            fold_actor(*actor, fold);
            navigator.fold_digest(&mut *fold);
        }
        self.hermite.fold_digest(&mut *fold);
        fold(u32::from(self.formation_pause.is_some()));
        if let Some(pause) = &self.formation_pause {
            pause.fold_digest(fold);
        }
        fold(self.formation_members.len() as u32);
        for (actor, (leader, slot)) in &self.formation_members {
            fold_actor(*actor, fold);
            fold_actor(*leader, fold);
            fold(u32::from(*slot));
        }
        fold(self.formation_cannot_move.len() as u32);
        for ((leader, slot), point) in &self.formation_cannot_move {
            fold_actor(*leader, fold);
            fold(u32::from(*slot));
            for value in point {
                fold(value.to_bits());
            }
        }
        fold(self.earth_unrest.len() as u32);
        for (actor, state) in &self.earth_unrest {
            fold_actor(*actor, fold);
            fold(u32::from(state.step));
        }
        fold(self.pending_effects.len() as u32);
        for command in &self.pending_effects {
            fold_effect_command(command, fold);
        }
        for attacks in [&self.item_attacks, &self.tactics_attacks] {
            fold(attacks.len() as u32);
            for (id, parameters) in attacks {
                fold(u32::from(*id));
                fold(parameters.len() as u32);
                for parameter in parameters {
                    parameter.fold_digest(fold);
                }
            }
        }
        fold(self.reward_participants.len() as u32);
        for p in &self.reward_participants {
            fold_identity(p.identity, fold);
            for value in [
                u32::from(p.team),
                u32::from(p.native_order),
                u32::from(p.field_party_member),
                u32::from(p.live),
                u32::from(p.ailment),
                u32::from(p.used_formation),
            ] {
                fold(value);
            }
            fold(u32::from(p.personal_skill.is_some()));
            if let Some(skill) = p.personal_skill {
                for v in [
                    skill.row,
                    skill.level,
                    skill.battles,
                    skill.formation_battles,
                ] {
                    fold(u32::from(v));
                }
            }
        }
    }
}

fn error(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn fold_actor(actor: ActorId, fold: &mut impl FnMut(u32)) {
    fold(u32::from(actor.index));
    fold(actor.generation);
}
fn fold_optional_actor(actor: Option<ActorId>, fold: &mut impl FnMut(u32)) {
    fold(u32::from(actor.is_some()));
    if let Some(actor) = actor {
        fold_actor(actor, fold);
    }
}
fn fold_identity(actor: EffectActor, fold: &mut impl FnMut(u32)) {
    fold_actor(actor.actor, fold);
    fold(actor.character);
    fold(actor.instance);
}
fn fold_effect_command(command: &EffectCommand, fold: &mut impl FnMut(u32)) {
    use EffectCommand as C;
    match command {
        C::OwnerCallback { identity, command } => {
            fold(24);
            fold_identity(*identity, fold);
            fold_effect_command(command, fold);
        }
        C::SetAilmentParameter { actor, ailment } => {
            fold(25);
            fold_actor(*actor, fold);
            fold(u32::from(*ailment));
        }
        C::StartAilmentControl {
            actor,
            ailment,
            during_setup,
        } => {
            fold(26);
            fold_actor(*actor, fold);
            fold(u32::from(*ailment));
            fold(u32::from(*during_setup));
        }
        C::BonusDelta {
            actor,
            stat,
            amount,
        } => {
            fold(0);
            fold_actor(*actor, fold);
            fold(*stat as u32);
            fold(*amount as u32);
        }
        C::Recalculate { actor } => {
            fold(1);
            fold_actor(*actor, fold);
        }
        C::Revisions { actor, revisions } => {
            fold(2);
            fold_actor(*actor, fold);
            revisions.fold_digest(fold);
        }
        C::RewardRevisionDelta(r) => {
            fold(3);
            fold(r.money as u32);
            fold(r.item as u32);
            fold(r.experience as u32);
        }
        C::CureHp { actor, amount } | C::SpoilHp { actor, amount } => {
            fold(if matches!(command, C::CureHp { .. }) {
                4
            } else {
                5
            });
            fold_actor(*actor, fold);
            fold(*amount as u32);
        }
        C::AddVolty { actor, amount } => {
            fold(6);
            fold_actor(*actor, fold);
            fold(amount.to_bits());
        }
        C::Kh2Mp { actor, share } => {
            fold(28);
            fold_actor(*actor, fold);
            fold(*share);
        }
        C::SetAilment {
            actor,
            ailment,
            during_setup,
        } => {
            fold(7);
            fold_actor(*actor, fold);
            fold(u32::from(*ailment));
            fold(u32::from(*during_setup));
        }
        C::StruggleFeedback { actor } | C::FireJump { actor } => {
            fold(if matches!(command, C::FireJump { .. }) {
                9
            } else {
                8
            });
            fold_actor(*actor, fold);
        }
        C::QueueSuddenDeath {
            attacker,
            target,
            rate,
        } => {
            fold(10);
            fold_actor(*attacker, fold);
            fold_actor(*target, fold);
            fold(*rate as u32);
        }
        C::Steal { owner, target } => {
            fold(11);
            fold_identity(*owner, fold);
            fold_identity(*target, fold);
        }
        C::SuckStart { executor, target } => {
            fold(12);
            fold_actor(*executor, fold);
            fold_actor(*target, fold);
        }
        C::GiveItem { target, item } => {
            fold(13);
            fold_identity(*target, fold);
            fold(*item);
        }
        C::ClearTargeters { target } | C::Escape { target } => {
            fold(if matches!(command, C::Escape { .. }) {
                15
            } else {
                14
            });
            fold_actor(*target, fold);
        }
        C::Analyze { target } | C::Revive { target } => {
            fold(if matches!(command, C::Revive { .. }) {
                17
            } else {
                16
            });
            fold_identity(*target, fold);
        }
        C::FieldReference { flag, delta } => {
            fold(18);
            fold(*flag);
            fold(*delta as u32);
        }
        C::HeroSpeedSetting { delta } => {
            fold(27);
            fold(*delta as u32);
        }
        C::PersonForm { target, form } => {
            fold(19);
            fold_identity(*target, fold);
            fold(*form);
        }
        C::BuffStarted {
            actor,
            id,
            end_time,
        } => {
            fold(20);
            fold_actor(*actor, fold);
            fold(*id);
            fold(end_time.to_bits());
        }
        C::BuffFinished { actor, id } => {
            fold(21);
            fold_actor(*actor, fold);
            fold(*id);
        }
        C::BuffBlink { actor, id } => {
            fold(22);
            fold_actor(*actor, fold);
            fold(*id);
        }
        C::DamageFeedback {
            actor,
            died,
            low_hp,
        } => {
            fold(23);
            fold_actor(*actor, fold);
            fold(u32::from(*died));
            fold(u32::from(*low_hp));
        }
    }
}

pub(super) fn effect_identity(character: &BattleCharacter) -> EffectActor {
    EffectActor {
        actor: character.actor,
        character: character.order.character,
        instance: character.order.instance,
    }
}
fn find_character(characters: &[BattleCharacter], actor: ActorId) -> io::Result<&BattleCharacter> {
    characters
        .iter()
        .find(|c| c.actor == actor)
        .ok_or_else(|| error("special effect actor was deleted"))
}
fn find_character_mut(
    characters: &mut [BattleCharacter],
    actor: ActorId,
) -> io::Result<&mut BattleCharacter> {
    characters
        .iter_mut()
        .find(|c| c.actor == actor)
        .ok_or_else(|| error("special effect actor was deleted"))
}
pub(super) fn effect_subject(
    characters: &[BattleCharacter],
    parameters: &BTreeMap<ActorId, BattleParameters>,
    progression: &BattleProgression,
    actor: ActorId,
) -> io::Result<EffectSubject> {
    let character = find_character(characters, actor)?;
    let parameter = parameters
        .get(&actor)
        .ok_or_else(|| error("special effect parameter plugin is absent"))?;
    Ok(EffectSubject {
        identity: effect_identity(character),
        team: character.team,
        attached: progression.attached.contains(&actor),
        life_data_available: character.hp_writable,
        revision_owner: character
            .volty_enabled
            .then_some(character.status_reference.unwrap_or(actor)),
        hp: character.hp as i32,
        hp_max: character.hp_max as i32,
        level: parameter.level(),
        status2_luck: parameter.status2.luck,
        status2_queer_resist: parameter.status2.queer_resist,
        ailment: character.ailment,
        ailment_immune: character.order.flags.ailment_immune(),
        ailment_evasion: parameter.ailment_evasion,
        formation_member: character.action.formation_active,
        formation_member2: character.action.formation_member,
        base_stats: [0x14, 0x18, 0x1c, 0x20]
            .map(|at| i16::from_le_bytes([parameter.life[at], parameter.life[at + 1]])),
        last_attack_damage: character.last_attack_damage as i32,
        normal_item: progression.normal_items.get(&actor).copied().unwrap_or(0),
        stolen_item: progression.stolen.contains(&actor),
        action_status: character.action.public_status(),
        revisions: character.revisions,
    })
}

pub(super) fn recalculate_parameter(parameter: &mut BattleParameters, weakness: bool) {
    parameter.core = CoreStats::from_base_bonus([0x14, 0x18, 0x1c, 0x20].map(|at| {
        [
            i16::from_le_bytes([parameter.life[at], parameter.life[at + 1]]),
            i16::from_le_bytes([parameter.life[at + 2], parameter.life[at + 3]]),
        ]
    }));
    parameter.status2 = Status2::calculate(parameter.core, parameter.equipment_stats, weakness);
}
fn recalculate(
    characters: &mut [BattleCharacter],
    parameters: &mut BTreeMap<ActorId, BattleParameters>,
    actor: ActorId,
) -> io::Result<()> {
    let character = find_character_mut(characters, actor)?;
    if !character.hp_writable {
        // Base and shot plugins do not recalculate status.
        return Ok(());
    }
    let parameter = parameters
        .get_mut(&actor)
        .ok_or_else(|| error("stat effect has no standard parameter plugin"))?;
    recalculate_parameter(
        parameter,
        character.ailment == 5 || character.has_effect(0x59),
    );
    character.damage_stats = parameter.damage_stats();
    if character.hp_writable {
        character.hp_max = parameter.hp_max();
        character.hp = character.hp.min(character.hp_max);
    }
    Ok(())
}

fn synchronize_effects(manager: &EffectManager, characters: &mut [BattleCharacter]) {
    for character in characters {
        character.active_effects = manager
            .owner(effect_identity(character))
            .into_iter()
            .flat_map(|owner| owner.elements.iter().map(|e| e.id))
            .collect();
    }
}

/// Host-side mutable context, staged by the collision caller. It has no I/O.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct EffectRevisionStage {
    pub references: BTreeMap<ActorId, ActorId>,
    pub values: BTreeMap<ActorId, EffectRevisions>,
    initial_values: BTreeMap<ActorId, EffectRevisions>,
    /// Exact shared-LifeData writes made while this host borrows World fields.
    /// Flush after the host borrow, before any ordinary parameter publication.
    personal_life_writes: Vec<(u32, usize, usize)>,
}

pub(super) struct BattleHitEffectHost<'a> {
    pub manager: &'a mut EffectManager,
    pub parameters: &'a mut BTreeMap<ActorId, BattleParameters>,
    pub acquisition: &'a mut Acquisition,
    pub progression: &'a mut BattleProgression,
    pub seed: &'a mut Option<ReadySessionSeed>,
    pub frame: EffectFrame,
    pub battle_lookup_ready: bool,
    pub personal_effects_owned: bool,
    pub hero: u32,
    pub item_table: &'a ItemParameters<'a>,
    pub revision_stage: &'a mut EffectRevisionStage,
    /// Mod feature `kh2-combo`: Jack and the percentage his healing items
    /// restore (Item Boost).
    pub item_boost: Option<(ActorId, u32)>,
    /// MP Charge units restored per MP, independent of the current motion.
    pub charge_per_mp: Option<f32>,
}

impl BattleHitEffectHost<'_> {
    fn set_ailment_only(&mut self, actor: ActorId, ailment: u8) -> io::Result<()> {
        let parameter = self
            .parameters
            .get_mut(&actor)
            .ok_or_else(|| error("SE native q setter has no Standard status"))?;
        let persistent = parameter.persistent_person.map(u32::from);
        let person = persistent.and_then(|number| self.seed.as_mut()?.state.people.get_mut(number));
        let wrote_person = person.is_some();
        parameter.set_ailment_only(person, ailment);
        if wrote_person && let Some(number) = persistent {
            self.revision_stage
                .personal_life_writes
                .push((number, 0x54, 1));
        }
        Ok(())
    }

    /// Return flags after inventory-dependent theft succeeds or fails.
    fn apply(
        &mut self,
        output: EffectOutput,
        characters: &mut [BattleCharacter],
        mut random: Option<&mut EngineRandom>,
    ) -> io::Result<[u8; 2]> {
        let mut flags = output.result_flags;
        synchronize_effects(self.manager, characters);
        for command in output.commands {
            if let EffectCommand::OwnerCallback { identity, command } = command {
                let mut command = *command;
                let actor = self
                    .battle_lookup_ready
                    .then(|| {
                        characters
                            .iter()
                            .find(|character| {
                                character.order.character == identity.character
                                    && u32::from(character.order.instance as u8)
                                        == identity.instance
                            })
                            .map(|character| character.actor)
                    })
                    .flatten();
                if let Some(actor) = actor {
                    match &mut command {
                        EffectCommand::BonusDelta { actor: target, .. }
                        | EffectCommand::Recalculate { actor: target }
                        | EffectCommand::Revisions { actor: target, .. }
                        | EffectCommand::SetAilment { actor: target, .. }
                        | EffectCommand::StartAilmentControl { actor: target, .. }
                        | EffectCommand::BuffStarted { actor: target, .. }
                        | EffectCommand::BuffBlink { actor: target, .. }
                        | EffectCommand::BuffFinished { actor: target, .. } => *target = actor,
                        EffectCommand::RewardRevisionDelta(_) => {
                            if !self.progression.attached.contains(&actor) {
                                continue;
                            }
                        }
                        EffectCommand::FieldReference { .. }
                        | EffectCommand::HeroSpeedSetting { .. } => {}
                        _ => {
                            return Err(error("SE owner callback has an unsupported command"));
                        }
                    }
                } else {
                    match command {
                        EffectCommand::BonusDelta { stat, amount, .. } => {
                            if self.battle_lookup_ready {
                                continue;
                            }
                            if !self.personal_effects_owned {
                                return Err(error(
                                    "NULL SE LifeData write has no owned personal manager",
                                ));
                            }
                            if let Some(person) = self
                                .seed
                                .as_mut()
                                .and_then(|seed| seed.state.people.get_mut(identity.character))
                            {
                                let at = match stat {
                                    BonusStat::HpMax => 8,
                                    BonusStat::Attack => 0x16,
                                    BonusStat::Defence => 0x1a,
                                    BonusStat::Avoidance => 0x1e,
                                    BonusStat::Luck => 0x22,
                                };
                                if stat == BonusStat::HpMax {
                                    let old = i32::from_le_bytes(
                                        person.prefix()[at..at + 4].try_into().map_err(|_| {
                                            error("SE personal HP bonus lane absent")
                                        })?,
                                    );
                                    person.prefix_mut()[at..at + 4]
                                        .copy_from_slice(&old.wrapping_add(amount).to_le_bytes());
                                } else {
                                    let old = i16::from_le_bytes(
                                        person.prefix()[at..at + 2]
                                            .try_into()
                                            .map_err(|_| error("SE personal bonus lane absent"))?,
                                    );
                                    person.prefix_mut()[at..at + 2].copy_from_slice(
                                        &old.wrapping_add(amount as i16).to_le_bytes(),
                                    );
                                }
                                self.revision_stage.personal_life_writes.push((
                                    identity.character,
                                    at,
                                    if stat == BonusStat::HpMax { 4 } else { 2 },
                                ));
                            }
                            continue;
                        }
                        EffectCommand::SetAilment { ailment: 0, .. } => {
                            if !self.personal_effects_owned {
                                return Err(error(
                                    "NULL SE Finish q write has no owned personal manager",
                                ));
                            }
                            if let Some(person) = self
                                .seed
                                .as_mut()
                                .and_then(|seed| seed.state.people.get_mut(identity.character))
                            {
                                person.prefix_mut()[0x54] = 0;
                                self.revision_stage.personal_life_writes.push((
                                    identity.character,
                                    0x54,
                                    1,
                                ));
                            }
                            continue;
                        }
                        EffectCommand::Recalculate { .. }
                        | EffectCommand::Revisions { .. }
                        | EffectCommand::RewardRevisionDelta(_)
                        | EffectCommand::StartAilmentControl { .. }
                        | EffectCommand::BuffStarted { .. }
                        | EffectCommand::BuffBlink { .. }
                        | EffectCommand::BuffFinished { .. } => continue,
                        // The move-speed-up finish writes its config word after
                        // the null battle-character revision branch.
                        EffectCommand::FieldReference { .. }
                        | EffectCommand::HeroSpeedSetting { .. } => {}
                        _ => return Err(error("NULL SE callback contains a live-only operation")),
                    }
                }
                self.apply(
                    EffectOutput {
                        disposition: EffectDisposition::Applied,
                        result_flags: [0; 2],
                        commands: vec![command],
                    },
                    characters,
                    random.as_deref_mut(),
                )?;
                continue;
            }
            let deferred = match command {
                EffectCommand::OwnerCallback { .. } => {
                    return Err(error("nested SE owner callback is invalid"));
                }
                EffectCommand::SetAilmentParameter { actor, ailment } => {
                    let number = find_character(characters, actor)?.order.character;
                    if !self.battle_lookup_ready {
                        if !self.personal_effects_owned {
                            return Err(error("SE Init q write has no owned personal manager"));
                        }
                        if let Some(person) = self
                            .seed
                            .as_mut()
                            .and_then(|seed| seed.state.people.get_mut(number))
                        {
                            person.prefix_mut()[0x54] = ailment;
                            self.revision_stage
                                .personal_life_writes
                                .push((number, 0x54, 1));
                        }
                    } else if find_character(characters, actor)?.hp_writable {
                        let character = find_character_mut(characters, actor)?;
                        if character.ailment != ailment {
                            character.ailment_elapsed = 0.0;
                        }
                        character.ailment = ailment;
                        self.set_ailment_only(actor, ailment)?;
                        recalculate(characters, self.parameters, actor)?;
                    }
                    None
                }
                EffectCommand::StartAilmentControl {
                    actor,
                    ailment,
                    during_setup,
                } => {
                    if !find_character(characters, actor)?.hp_writable {
                        continue;
                    }
                    // Making the control deletes the previous one, which lifts
                    // its motion freeze at once.
                    find_character_mut(characters, actor)?
                        .action
                        .off_freeze_flag(2);
                    Some(EffectCommand::SetAilment {
                        actor,
                        ailment,
                        during_setup,
                    })
                }
                EffectCommand::BonusDelta {
                    actor,
                    stat,
                    amount,
                } => {
                    if !find_character(characters, actor)?.hp_writable {
                        // Base and shot plugins have no direct life data.
                        // Their borrowed stats are read-only here.
                        continue;
                    }
                    let parameter = self
                        .parameters
                        .get_mut(&actor)
                        .ok_or_else(|| error("bonus effect parameter plugin absent"))?;
                    let at = match stat {
                        BonusStat::HpMax => 8,
                        BonusStat::Attack => 0x16,
                        BonusStat::Defence => 0x1a,
                        BonusStat::Avoidance => 0x1e,
                        BonusStat::Luck => 0x22,
                    };
                    if stat == BonusStat::HpMax {
                        let old = i32::from_le_bytes([
                            parameter.life[at],
                            parameter.life[at + 1],
                            parameter.life[at + 2],
                            parameter.life[at + 3],
                        ]);
                        parameter.life[at..at + 4]
                            .copy_from_slice(&old.wrapping_add(amount).to_le_bytes());
                    } else {
                        let old = i16::from_le_bytes([parameter.life[at], parameter.life[at + 1]]);
                        parameter.life[at..at + 2]
                            .copy_from_slice(&old.wrapping_add(amount as i16).to_le_bytes());
                    }
                    if let Some(person) = parameter
                        .persistent_person
                        .and_then(|id| self.seed.as_mut()?.state.people.get_mut(u32::from(id)))
                    {
                        let length = if stat == BonusStat::HpMax { 4 } else { 2 };
                        person.prefix_mut()[at..at + length]
                            .copy_from_slice(&parameter.life[at..at + length]);
                    }
                    None
                }
                EffectCommand::Recalculate { actor } => {
                    recalculate(characters, self.parameters, actor)?;
                    None
                }
                EffectCommand::Revisions { actor, revisions } => {
                    if let Some(reference) = self.revision_stage.references.get(&actor).copied() {
                        self.revision_stage.values.insert(reference, revisions);
                        for character in characters.iter_mut() {
                            if self.revision_stage.references.get(&character.actor)
                                == Some(&reference)
                            {
                                character.revisions = revisions;
                            }
                        }
                        self.manager.set_revision_reference(
                            effect_identity(find_character(characters, actor)?),
                            Some(reference),
                            revisions,
                        );
                    } else {
                        // The base plugin's SE revision resets a shared dummy on
                        // every read. Its transient writes are not own status.
                        find_character_mut(characters, actor)?.revisions =
                            EffectRevisions::default();
                        self.manager.set_revision_reference(
                            effect_identity(find_character(characters, actor)?),
                            None,
                            EffectRevisions::default(),
                        );
                    }
                    None
                }
                EffectCommand::RewardRevisionDelta(delta) => {
                    self.acquisition.add_revision(delta);
                    None
                }
                EffectCommand::CureHp { actor, amount } => {
                    let character = find_character_mut(characters, actor)?;
                    // The standard plugin's cure displays the capped request
                    // after admitting a nonzero-HP target. Base and shot do
                    // nothing, including the presentation effects.
                    let admitted = character.hp_writable && character.live();
                    let amount = (amount as u32).min(9999);
                    character.set_cure(amount, false);
                    admitted.then_some(EffectCommand::CureHp {
                        actor,
                        amount: amount as i32,
                    })
                }
                EffectCommand::SpoilHp { actor, amount } => {
                    let character = find_character_mut(characters, actor)?;
                    if !character.hp_writable {
                        // Base and shot damage has no HP, RNG, or
                        // damage-number side effects.
                        continue;
                    }
                    let result = character.set_damage(
                        amount as u32,
                        false,
                        random
                            .as_deref_mut()
                            .ok_or_else(|| error("damage effect requires the shared battle RNG"))?,
                    );
                    self.progression
                        .pending_effects
                        .push(EffectCommand::DamageFeedback {
                            actor,
                            died: result.died,
                            low_hp: result.low_hp,
                        });
                    Some(EffectCommand::SpoilHp { actor, amount })
                }
                EffectCommand::Kh2Mp { actor, share } => {
                    // The item can land on any normal target. Only the party's
                    // Jack owns MP, including while the item motion owns control.
                    if let Some(charge_per_mp) = self.charge_per_mp
                        && self
                            .parameters
                            .get(&actor)
                            .and_then(|p| p.persistent_person)
                            == Some(crate::combat::kh2_ether::JACK as u16)
                        && find_character(characters, actor)?.team == 0
                        && let Some(seed) = self.seed.as_mut()
                        && let Some(mp) = seed.state.kh2_mp
                    {
                        seed.state.kh2_mp =
                            Some(crate::combat::kh2_ether::apply(mp, share, charge_per_mp));
                    }
                    None
                }
                EffectCommand::AddVolty { actor, amount } => {
                    // The base parameter plugin (0x400) has no status
                    // parameter and adds no Volty. Standard/Shot retain one below.
                    if !self.parameters.contains_key(&actor) {
                        continue;
                    }
                    let index = characters
                        .iter()
                        .position(|character| character.actor == actor)
                        .ok_or_else(|| error("effect Volty actor absent"))?;
                    crate::combat::character::add_shared_volty(characters, index, amount)?;
                    None
                }
                EffectCommand::SetAilment {
                    actor,
                    ailment,
                    during_setup,
                } => {
                    if ailment > 10 {
                        return Err(error("effect ailment exceeds native table"));
                    }
                    let character = find_character_mut(characters, actor)?;
                    // Base and shot ailment setting returns -1 without
                    // altering the captured standard status or its controls.
                    if !character.hp_writable {
                        continue;
                    }
                    let changed = character.ailment != ailment;
                    character.ailment = ailment;
                    if changed {
                        character.ailment_elapsed = 0.0;
                    }
                    self.set_ailment_only(actor, ailment)?;
                    recalculate(characters, self.parameters, actor)?;
                    if (changed || ailment == 0) && !during_setup {
                        // Deleting or replacing the control lifts its motion
                        // freeze at once; the control follows with the queue.
                        find_character_mut(characters, actor)?
                            .action
                            .off_freeze_flag(2);
                        Some(EffectCommand::SetAilment {
                            actor,
                            ailment,
                            during_setup,
                        })
                    } else {
                        None
                    }
                }
                EffectCommand::QueueSuddenDeath {
                    attacker,
                    target,
                    rate,
                } => {
                    find_character_mut(characters, attacker)?
                        .action
                        .queue_sudden_death(target, rate);
                    None
                }
                EffectCommand::Steal { owner, target } => {
                    let owner_team = find_character(characters, owner.actor)?.team;
                    let target_team = find_character(characters, target.actor)?.team;
                    if let Some(seed) = self.seed.as_mut() {
                        if owner_team == 0
                            && target_team != 0
                            && !self.progression.stolen.contains(&target.actor)
                        {
                            let item = self
                                .progression
                                .normal_items
                                .get(&target.actor)
                                .copied()
                                .unwrap_or(0);
                            if item != 0
                                && seed
                                    .state
                                    .people
                                    .get_mut(self.hero)
                                    .ok_or_else(|| error("theft hero personal record absent"))?
                                    .inventory
                                    .set_possession_item(self.item_table, u32::from(item), 1)?
                                    == 0
                            {
                                let history = self
                                    .progression
                                    .last_stolen_items
                                    .entry(owner.actor)
                                    .or_default();
                                if history.len() < 5 {
                                    history.push(item);
                                    self.progression.stolen.insert(target.actor);
                                    flags[0] |= 4;
                                } else {
                                    seed.state
                                        .people
                                        .get_mut(self.hero)
                                        .ok_or_else(|| error("theft hero personal record absent"))?
                                        .inventory
                                        .set_possession_item(
                                            self.item_table,
                                            u32::from(item),
                                            -1,
                                        )?;
                                }
                            }
                        } else if owner_team != 0
                            && target.character == self.hero
                            && target.instance as u8 == 0
                        {
                            let inventory = &mut seed
                                .state
                                .people
                                .get_mut(self.hero)
                                .ok_or_else(|| error("theft hero personal record absent"))?
                                .inventory;
                            let eligible = inventory
                                .entries()
                                .filter(|entry| !entry.equipped())
                                .map(|entry| {
                                    Ok((
                                        entry.item(),
                                        self.item_table.record(u32::from(entry.item()))?.bytes()
                                            [0x16]
                                            & 2
                                            != 0,
                                    ))
                                })
                                .collect::<io::Result<Vec<_>>>()?
                                .into_iter()
                                .filter_map(|(id, eligible)| eligible.then_some(id))
                                .collect::<Vec<_>>();
                            if !eligible.is_empty() {
                                let item = eligible[random
                                    .as_deref_mut()
                                    .ok_or_else(|| {
                                        error("theft selection requires the shared battle RNG")
                                    })?
                                    .draw_modulo(eligible.len() as u32)
                                    as usize];
                                let history = self
                                    .progression
                                    .last_stolen_items
                                    .entry(target.actor)
                                    .or_default();
                                if history.len() < 5 {
                                    history.push(item);
                                    inventory.set_possession_item(
                                        self.item_table,
                                        u32::from(item),
                                        -1,
                                    )?;
                                    flags[0] |= 4;
                                }
                            }
                        }
                    } else {
                        return Err(error("theft has no persistent inventory owner"));
                    }
                    if flags[0] & 4 != 0 {
                        Some(EffectCommand::Steal { owner, target })
                    } else {
                        None
                    }
                }
                EffectCommand::GiveItem { target, item } => {
                    if target.character == self.hero && target.instance as u8 == 0 {
                        self.seed
                            .as_mut()
                            .and_then(|seed| seed.state.people.get_mut(self.hero))
                            .ok_or_else(|| error("GiveItem hero record absent"))?
                            .inventory
                            .set_possession_item(self.item_table, item, 1)?;
                    } else {
                        self.acquisition
                            .add_dropped_item(item as u16, 1, 0, self.item_table)?;
                    }
                    None
                }
                EffectCommand::ClearTargeters { target } => {
                    for character in characters.iter_mut() {
                        if character.target == Some(target) {
                            character.target = None;
                        }
                    }
                    None
                }
                EffectCommand::FieldReference { flag, delta } => {
                    let seed = self
                        .seed
                        .as_mut()
                        .ok_or_else(|| error("field effect flag owner absent"))?;
                    let count = self
                        .progression
                        .field_references
                        .entry(flag)
                        .or_insert(i32::from(seed.state.flags.get(flag)));
                    *count = count.wrapping_add(delta);
                    seed.state.set_config_event_flag(flag, *count != 0);
                    None
                }
                EffectCommand::HeroSpeedSetting { delta } => {
                    // The hero speed setting is also global 52; the SE phase publishes it to
                    // the live interpreter like flag 914 above.
                    let seed = self
                        .seed
                        .as_mut()
                        .ok_or_else(|| error("SE hero speed owner absent"))?;
                    let current = seed.state.config.hero_speed_setting();
                    seed.state.set_hero_speed_setting(
                        (if current == 0 { 0x78 } else { current }).wrapping_add(delta),
                    );
                    None
                }
                other => Some(other),
            };
            if let Some(deferred) = deferred {
                self.progression.pending_effects.push(deferred);
            }
        }
        Ok(flags)
    }
}

impl HitEffects for BattleHitEffectHost<'_> {
    fn execute(
        &mut self,
        request: HitEffectRequest,
        characters: &mut [BattleCharacter],
        random: &mut EngineRandom,
    ) -> io::Result<u32> {
        let target = effect_subject(
            characters,
            self.parameters,
            self.progression,
            request.victim,
        )?;
        let executor = effect_subject(
            characters,
            self.parameters,
            self.progression,
            request.attacker,
        )?;
        let owner = request
            .owner
            .map(|id| effect_subject(characters, self.parameters, self.progression, id))
            .transpose()?;
        let effect = EffectRequest {
            id: request.effect.id,
            value: request.effect.value,
            executor: Some(executor.identity),
            target: target.identity,
            damage: request.damage,
            aux: request.aux,
            result_flags: [
                request.result_flags as u8,
                (request.result_flags >> 8) as u8,
            ],
        };
        // Ailment chance and 0x5A (the executing character, no owner climb) use
        // the actual attacker. Creator revisions are used by theft, drain,
        // recovery and instant death.
        let probability_owner = if matches!(effect.id & 0xfff, 1..=9 | 0x5a) {
            Some(&executor)
        } else {
            owner.as_ref()
        };
        let mut output =
            self.manager
                .execute(effect, &target, probability_owner, self.frame, random)?;
        if let Some((jack, percent)) = self.item_boost
            && request.attacker == jack
            && effect.id >> 12 == 9
        {
            boost_item_cure(
                &mut output,
                effect.id & 0xfff,
                effect.value,
                &target,
                percent,
            );
        }
        let flags = self.apply(output, characters, Some(random))?;
        Ok(u32::from(flags[0]) | (u32::from(flags[1]) << 8))
    }
}

impl World {
    pub(super) fn battle_stage_effect_revisions(&mut self) -> io::Result<EffectRevisionStage> {
        let mut stage = EffectRevisionStage::default();
        for character in &self.battle.characters {
            // The standard and shot plugins return their stored SE revision
            // unconditionally. Task 4 readiness gates the SE owner's
            // battle-character lookup below, not these status objects.
            if !self.battle_volty_enabled(character.actor) {
                continue;
            }
            let owner = self.battle_own_status_owner(character.actor)?;
            let revisions = self
                .battle_status_revisions(owner)
                .ok_or_else(|| error("effect revision status owner absent"))?;
            stage.references.insert(character.actor, owner);
            stage.values.insert(owner, revisions);
        }
        stage.initial_values = stage.values.clone();
        let bindings = self
            .battle
            .effects
            .owners
            .iter()
            .map(|owner| {
                (self.application.task_readiness(4) == 4)
                    .then(|| {
                        self.battle_action_parameter_character(
                            owner.identity.character,
                            owner.identity.instance,
                        )
                    })
                    .flatten()
            })
            .collect::<Vec<_>>();
        for character in &mut self.battle.characters {
            let reference = stage.references.get(&character.actor).copied();
            let revisions = reference
                .and_then(|owner| stage.values.get(&owner).copied())
                .unwrap_or_default();
            character.revisions = revisions;
            self.battle.effects.set_revision_reference(
                effect_identity(character),
                reference,
                revisions,
            );
        }
        for (owner, actor) in self.battle.effects.owners.iter_mut().zip(bindings) {
            if let Some(actor) = actor {
                owner.identity.actor = actor;
            }
            owner.revision_owner = actor.and_then(|actor| stage.references.get(&actor).copied());
            owner.revisions = owner
                .revision_owner
                .and_then(|reference| stage.values.get(&reference).copied())
                .unwrap_or_default();
        }
        Ok(stage)
    }
    pub(super) fn battle_commit_effect_revisions(
        &mut self,
        stage: &EffectRevisionStage,
    ) -> io::Result<()> {
        // The same commit also serves the staged collision host, after cloned
        // seed/parameters are accepted and before hit callbacks publish them.
        for &(number, at, length) in &stage.personal_life_writes {
            self.battle_mirror_personal_life_lane(number, at, length)?;
        }
        for (owner, revisions) in &stage.values {
            if stage.initial_values.get(owner) != Some(revisions) {
                self.battle_set_status_revisions(*owner, *revisions)?;
            }
        }
        Ok(())
    }
    /// Only the standard parameter keeps the flag. Turning untargetable
    /// clears the target of every standard, non-effect character aiming at it.
    pub(crate) fn battle_set_untargetable(
        &mut self,
        actor: ActorId,
        value: bool,
    ) -> io::Result<()> {
        let character = find_character(&self.battle.characters, actor)?;
        if !character.hp_writable {
            return Ok(());
        }
        if value && !character.action.untargetable {
            for other in &mut self.battle.characters {
                if other.hp_writable && !other.effect && other.target == Some(actor) {
                    other.target = None;
                }
            }
        }
        find_character_mut(&mut self.battle.characters, actor)?
            .action
            .untargetable = value;
        Ok(())
    }
    /// The actor's OWN status, including a shot's kept creator status; it
    /// does not follow that actor's Volty reference.
    pub(crate) fn battle_own_status_owner(&self, actor: ActorId) -> io::Result<ActorId> {
        // A shot already captures a canonical status parameter pointer at
        // initialization. Its owner can subsequently switch parameter class;
        // looking through that owner's current virtual would retarget it.
        Ok(self
            .battle
            .plugins
            .get(&actor)
            .filter(|plugin| plugin.ids[3] == 0x402)
            .and_then(|plugin| plugin.parameter_alias)
            .unwrap_or(actor))
    }
    pub(crate) fn battle_volty_owner(&self, actor: ActorId) -> io::Result<ActorId> {
        match self
            .battle
            .plugins
            .get(&actor)
            .and_then(|plugin| plugin.leader_status_owner)
        {
            Some(owner) => Ok(owner),
            None => self.battle_own_status_owner(actor),
        }
    }
    fn battle_volty_enabled(&self, actor: ActorId) -> bool {
        self.battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| matches!(plugin.ids[3], 0x401 | 0x402))
    }
    pub(crate) fn battle_get_volty(&self, actor: ActorId) -> io::Result<VoltyGauge> {
        if !self.battle_volty_enabled(actor) {
            return Ok(VoltyGauge::default());
        }
        let owner = self.battle_volty_owner(actor)?;
        if let Some(character) = self.battle.character(owner) {
            let Some(parameter) = self.battle_status_parameters(owner) else {
                return Ok(VoltyGauge::default());
            };
            let mut gauge = character.owned_volty;
            // Instance-zero StatusParameter holds the actual persistent life
            // pointer, so intervening script writes are visible immediately.
            if let Some(person) = parameter.persistent_person.and_then(|id| {
                self.session_seed
                    .as_ref()
                    .and_then(|seed| seed.state.people.get(u32::from(id)))
            }) {
                gauge.value = person.prefix()[0x24];
            }
            return Ok(gauge);
        }
        let state = self
            .battle
            .progression
            .retired_volty
            .get(&owner)
            .ok_or_else(|| error("retired Volty status owner absent"))?;
        let mut gauge = state.gauge;
        if let Some(person) = state.persistent_person.and_then(|id| {
            self.session_seed
                .as_ref()
                .and_then(|seed| seed.state.people.get(u32::from(id)))
        }) {
            gauge.value = person.prefix()[0x24];
        }
        Ok(gauge)
    }
    /// Update the actual life Volty and carry once, then refresh getter snapshots.
    pub(crate) fn battle_commit_volty(
        &mut self,
        owner: ActorId,
        gauge: VoltyGauge,
    ) -> io::Result<()> {
        if !gauge.carry.is_finite() {
            return Err(error("non-finite native Volty carry"));
        }
        if self.battle.character(owner).is_some() && self.battle_status_parameters(owner).is_none()
        {
            // The base parameter plugin (0x400) ignores this setter.
            return Ok(());
        }
        let persistent = if let Some(character) = self.battle.character_mut(owner) {
            character.owned_volty = gauge;
            let parameter = self
                .battle_status_parameters_mut(owner)
                .ok_or_else(|| error("living Volty status has no parameter"))?;
            parameter.life[0x24] = gauge.value;
            parameter.persistent_person
        } else {
            let state = self
                .battle
                .progression
                .retired_volty
                .get_mut(&owner)
                .ok_or_else(|| error("retired Volty status owner disappeared"))?;
            state.gauge = gauge;
            let persistent = state.persistent_person;
            if let Some(status) = self.battle.progression.retired_status.get_mut(&owner) {
                status.parameters.life[0x24] = gauge.value;
            }
            persistent
        };
        if let Some(person) = persistent.and_then(|id| {
            self.session_seed
                .as_mut()
                .and_then(|seed| seed.state.people.get_mut(u32::from(id)))
        }) {
            person.prefix_mut()[0x24] = gauge.value;
        }
        let aliases = self
            .battle
            .characters
            .iter()
            .map(|character| Ok((character.actor, self.battle_volty_owner(character.actor)?)))
            .collect::<io::Result<Vec<_>>>()?;
        for (actor, reference) in aliases {
            if reference == owner && self.battle_volty_enabled(actor) {
                let character = find_character_mut(&mut self.battle.characters, actor)?;
                character.volty = gauge;
                character.volty_reference = (reference != actor).then_some(reference);
            }
        }
        Ok(())
    }
    pub(crate) fn battle_add_volty(&mut self, actor: ActorId, amount: f32) -> io::Result<()> {
        if !self.battle_volty_enabled(actor) {
            return Ok(());
        }
        let owner = self.battle_volty_owner(actor)?;
        let mut gauge = self.battle_get_volty(actor)?;
        gauge.add(amount)?;
        self.battle_commit_volty(owner, gauge)
    }
    pub(crate) fn battle_sync_shared_volty(&mut self) -> io::Result<()> {
        let aliases = self
            .battle
            .characters
            .iter()
            .map(|character| {
                Ok((
                    character.actor,
                    self.battle_volty_owner(character.actor)?,
                    self.battle_get_volty(character.actor)?,
                    self.battle_volty_enabled(character.actor),
                ))
            })
            .collect::<io::Result<Vec<_>>>()?;
        let mut referenced = aliases
            .iter()
            .map(|(_, owner, _, _)| *owner)
            .collect::<BTreeSet<_>>();
        referenced.extend(
            self.battle
                .plugins
                .values()
                .flat_map(|plugin| [plugin.parameter_alias, plugin.leader_status_owner])
                .flatten(),
        );
        referenced.extend(
            self.battle
                .plugins
                .values()
                .flat_map(|plugin| plugin.retained_parameters.values())
                .flat_map(|state| state.status_reference_owners())
                .flatten(),
        );
        self.battle
            .progression
            .retired_volty
            .retain(|owner, _| referenced.contains(owner));
        self.battle
            .progression
            .retired_status
            .retain(|owner, _| referenced.contains(owner));
        let statuses = aliases
            .iter()
            .filter(|(_, _, _, enabled)| *enabled)
            .map(|(_, owner, gauge, _)| (*owner, *gauge))
            .collect::<BTreeMap<_, _>>();
        for (owner, gauge) in statuses {
            if let Some(character) = self.battle.character_mut(owner) {
                character.owned_volty = gauge;
                if let Some(parameter) = self.battle_status_parameters_mut(owner) {
                    parameter.life[0x24] = gauge.value;
                }
            } else if let Some(status) = self.battle.progression.retired_status.get_mut(&owner) {
                status.parameters.life[0x24] = gauge.value;
                if let Some(state) = self.battle.progression.retired_volty.get_mut(&owner) {
                    state.gauge = gauge;
                }
            }
        }
        for (actor, reference, gauge, enabled) in aliases {
            let character = find_character_mut(&mut self.battle.characters, actor)?;
            character.volty_enabled = enabled;
            character.volty_reference = (reference != actor).then_some(reference);
            character.volty = gauge;
        }
        Ok(())
    }
    pub(crate) fn battle_commit_shared_volty(&mut self) -> io::Result<()> {
        let mut gauges = BTreeMap::new();
        for character in &self.battle.characters {
            if !self.battle_volty_enabled(character.actor) {
                continue;
            }
            let owner = character.volty_reference.unwrap_or(character.actor);
            if let Some(previous) = gauges.insert(owner, character.volty)
                && previous != character.volty
            {
                return Err(error("staged shared Volty references disagree"));
            }
        }
        for (owner, gauge) in gauges {
            self.battle_commit_volty(owner, gauge)?;
        }
        Ok(())
    }
    /// A camp item use starts the item action; neither HP nor the possession row
    /// changes here. The authored item action performs both later.
    pub(crate) fn battle_flush_camp_item_use(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        // The camp's last-ask work records the request. Dispatching it there
        // would let exit stage 2's action reset erase the pending item. Stage
        // 2 is reached only after that reset and the attach 1..3 gate, in the
        // same scene-after Run as the battle item use, before actor processing.
        if self.game_mode.menu.exit_stage != 2 {
            return Ok(());
        }
        while let Some(request) = self
            .battle
            .progression
            .pending_camp_item_uses
            .first()
            .copied()
        {
            // The battle item use ignores the action's 0/-1 refusal result.
            self.battle_use_item(assets, request.actor, request.item, &mut interpreter.random)?;
            self.battle.progression.pending_camp_item_uses.remove(0);
        }
        Ok(())
    }
    pub(super) fn battle_flush_effects(
        &mut self,
        assets: &mut dyn EventAssets,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        self.battle_flush_effects_runtime(assets, &mut BattleFormationRuntime::Random(random))
    }
    pub(super) fn battle_flush_effects_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        self.battle_flush_effects_runtime(assets, &mut BattleFormationRuntime::Full(interpreter))
    }
    pub(super) fn battle_flush_effects_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        while !self.battle.progression.pending_effects.is_empty() {
            let pending = std::mem::take(&mut self.battle.progression.pending_effects);
            // Each HP spoil queues its damage feedback right before itself.
            let mut spoil_feedback = None;
            for command in pending {
                match command {
                    EffectCommand::SetAilment {
                        actor,
                        ailment,
                        during_setup,
                    } => {
                        if ailment == 0 {
                            self.battle_delete_ailment_control(assets, actor)?;
                        } else {
                            self.battle_initialize_ailment_control(
                                assets,
                                actor,
                                ailment,
                                during_setup,
                                runtime.random(),
                            )?;
                        }
                    }
                    EffectCommand::DamageFeedback {
                        actor,
                        died,
                        low_hp,
                    } => {
                        spoil_feedback = Some((actor, died));
                        self.battle_parameter_damage_feedback_runtime(
                            assets, actor, died, low_hp, runtime,
                        )?;
                    }
                    EffectCommand::SpoilHp { actor, amount } => {
                        // The death reaction follows whenever this spoil's own
                        // damage killed, whatever the ailment became since.
                        if spoil_feedback.take() == Some((actor, true))
                            && self.battle.character(actor).is_some()
                        {
                            self.battle_damage_spoil_reaction(assets, actor, runtime)?;
                        }
                        if !self.battle_effect_presentation(
                            assets,
                            &EffectCommand::SpoilHp { actor, amount },
                        )? {
                            return Err(error("damage effect presentation owner absent"));
                        }
                    }
                    EffectCommand::SuckStart { executor, target } => {
                        let Some(victim) = self.battle.character(target) else {
                            continue;
                        };
                        let status = victim.action.public_status();
                        let live = victim.live();
                        let controlled = victim.controlled_hero;
                        let volty_user = status == 17;
                        let effects = match self
                            .battle
                            .character_mut(executor)
                            .ok_or_else(|| error("Suck executor deleted"))?
                            .action
                            .start_grab(target, status, live, controlled, volty_user)
                        {
                            Ok(effects) => effects,
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                            Err(e) => return Err(e),
                        };
                        match runtime {
                            BattleFormationRuntime::Full(interpreter) => self
                                .apply_battle_action_effects_with_scripts(
                                    assets,
                                    executor,
                                    &effects,
                                    interpreter,
                                )?,
                            BattleFormationRuntime::Random(random) => self
                                .apply_battle_action_effects(assets, executor, &effects, random)?,
                        }
                    }
                    EffectCommand::FireJump { actor } => {
                        if self.battle_fire_jump_runtime(assets, actor, runtime)?
                            && let Some(control) = self.battle.ailments.get_mut(&actor)
                            && control.ailment == 4
                        {
                            control.fire_jump_timer = 180.0;
                        }
                    }
                    EffectCommand::Escape { target } => {
                        self.battle_escape_effect(assets, target, runtime)?;
                    }
                    EffectCommand::Revive { target } => {
                        let interpreter = runtime.interpreter().ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::Unsupported,
                                "revive creation requires the live script owner and its RNG",
                            )
                        })?;
                        self.battle_revive_effect(assets, target, interpreter)?;
                    }
                    EffectCommand::Analyze { target } => {
                        // Window 4 Start stops a showing banter script.
                        self.battle_analyze_effect(assets, runtime.interpreter(), target)?;
                    }
                    EffectCommand::PersonForm { target, form } => {
                        self.battle_person_form(assets, target, form, runtime.random())?;
                    }
                    other => {
                        if !self.battle_effect_presentation(assets, &other)? {
                            return Err(io::Error::new(
                                io::ErrorKind::Unsupported,
                                format!(
                                    "battle effect presentation has no concrete owner: {other:?}"
                                ),
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) fn battle_fire_jump_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<bool> {
        let result = match runtime {
            BattleFormationRuntime::Full(interpreter) => self.dispatch_battle_action_with_scripts(
                assets,
                actor,
                interpreter,
                |character, source, _| {
                    character
                        .action
                        .do_fire_jump(character.action_parameters(), source)
                },
            ),
            BattleFormationRuntime::Random(random) => {
                self.dispatch_battle_action(assets, actor, random, |character, source, _| {
                    character
                        .action
                        .do_fire_jump(character.action_parameters(), source)
                })
            }
        };
        let succeeded = match result {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => false,
            Err(e) => return Err(e),
        };
        if succeeded && self.battle_conversation_showing_time() >= 60.0 {
            let effects = [ActionEffect::Conversation(0xe0)];
            match runtime {
                BattleFormationRuntime::Full(interpreter) => self
                    .apply_battle_action_effects_with_scripts(
                        assets,
                        actor,
                        &effects,
                        interpreter,
                    )?,
                BattleFormationRuntime::Random(random) => {
                    self.apply_battle_action_effects(assets, actor, &effects, random)?
                }
            }
        }
        Ok(succeeded)
    }
    /// The number sieve uses physical pool order, signed-negative wildcards
    /// and the low byte of each declared instance. Getter callers resolve
    /// abstraction and apply their own task/class gates.
    pub(super) fn battle_action_parameter_character(
        &self,
        number: u32,
        variant: u32,
    ) -> Option<ActorId> {
        self.battle
            .characters
            .iter()
            .filter(|character| {
                ((number as i32) < 0 || character.order.character == number)
                    && ((variant as i32) < 0
                        || u32::from(character.order.instance as u8) == variant)
            })
            .min_by_key(|character| character.actor.index)
            .map(|character| character.actor)
    }

    /// Live parameter plugins are selected only while task 4 is exactly
    /// ready (4). The field fallback addresses the personal data directly.
    /// Code 12 is raw ailment state; its inert store returns the supplied word.
    pub(super) fn battle_script_status_parameter(
        &mut self,
        number: u32,
        variant: u32,
        code: u32,
        store: Option<u32>,
    ) -> io::Result<u32> {
        if !matches!(code, 0 | 1 | 12) {
            return Err(invalid("unowned script status parameter"));
        }
        if code == 12
            && let Some(value) = store
        {
            // The supplied word is returned; neither branch has an ailment writer.
            return Ok(value);
        }
        if self.application.task_readiness(4) == 4 {
            if code == 1 && store.is_some() {
                return Ok(0);
            }
            let Some(actor) = self.battle_action_parameter_character(number, variant) else {
                return Ok(0);
            };
            let selected = self
                .battle
                .plugins
                .get(&actor)
                .map_or(0x400, |plugin| plugin.ids[3]);
            match selected {
                0x400 | 0x402 => {
                    // Base/shot HP and max HP are a literal 1; setting HP is a
                    // no-op. Shot reads its own ailment byte, not shared status.
                    Ok(if store.is_some() {
                        0
                    } else if code != 12 {
                        1
                    } else if selected == 0x402 {
                        u32::from(find_character(&self.battle.characters, actor)?.ailment)
                    } else {
                        0
                    })
                }
                0x401 => {
                    if let Some(value) = store {
                        let character = find_character(&self.battle.characters, actor)?;
                        if !character.hp_writable || !character.live() || value == 0 {
                            return Ok(0);
                        }
                        let number = character.order.character;
                        self.require_camp_use_write_access(
                            Some(number),
                            "battle script character HP writer",
                        )?;
                        let character = find_character_mut(&mut self.battle.characters, actor)?;
                        let writes = character.hp_writable && character.live() && value != 0;
                        // Dead/literal-zero requests are refused and signed HP
                        // is clamped. Damage (and its q10) is never invoked.
                        character.set_hp(value as i32);
                        if writes {
                            self.battle_publish_effect_parameters();
                            self.battle_sync_parameter_aliases()?;
                            self.stats.character_parameter_writes =
                                self.stats.character_parameter_writes.saturating_add(1);
                        }
                        Ok(0)
                    } else {
                        let character = find_character(&self.battle.characters, actor)?;
                        Ok(match code {
                            0 => character.hp,
                            1 => character.hp_max,
                            12 => u32::from(character.ailment),
                            _ => unreachable!(),
                        })
                    }
                }
                _ => Err(invalid(
                    "script status parameter has an unknown active Param",
                )),
            }
        } else {
            // The field arms reject supplied numbers >= 305 BEFORE the
            // character-number resolver. Variant and physical actors do
            // not participate in this direct persistent-life lookup.
            if number >= 305 {
                return Ok(0);
            }
            if store.is_some() {
                self.require_camp_use_write_access(
                    Some(number),
                    "script personal HP parameter writer",
                )?;
            }
            // The field getters dereference personal life even when the
            // character manager's person table is null. A missing
            // preparation owner cannot supply that memory value.
            let person = self
                .session_seed
                .as_mut()
                .and_then(|seed| seed.state.people.get_mut(number))
                .ok_or_else(|| error("script personal HP/ailment data unavailable"))?;
            if code == 12 {
                return Ok(u32::from(person.prefix()[0x54]));
            }
            let word = |bytes: &[u8], at: usize| {
                i32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
            };
            let hp_max = |bytes: &[u8]| {
                let sum = word(bytes, 4).wrapping_add(word(bytes, 8));
                if sum < 0 { 0 } else { sum.min(word(bytes, 12)) }
            };
            let Some(value) = store else {
                return Ok(if code == 0 {
                    word(person.prefix(), 0) as u32
                } else {
                    hp_max(person.prefix()) as u32
                });
            };
            let value = value as i32;
            let bytes = person.prefix_mut();
            let before = word(bytes, 0);
            if code == 0 {
                let maximum = hp_max(bytes);
                let hp = if maximum < value {
                    maximum
                } else {
                    value.max(0)
                };
                bytes[..4].copy_from_slice(&hp.to_le_bytes());
            } else {
                let limit = word(bytes, 12);
                let base = if limit < value { limit } else { value.max(0) };
                bytes[4..8].copy_from_slice(&base.to_le_bytes());
                // Nonnegative requests return immediately;
                // only the negative-reset branch also clamps current HP.
                if value < 0 {
                    let maximum = hp_max(bytes);
                    let hp = word(bytes, 0);
                    let hp = if maximum < hp { maximum } else { hp.max(0) };
                    bytes[..4].copy_from_slice(&hp.to_le_bytes());
                }
            }
            self.stats.character_parameter_writes =
                self.stats.character_parameter_writes.saturating_add(1);
            // Mod feature `kh2-combo`: a script healing Jack (a bed, an inn,
            // the story) brings his MP back with his HP.
            if code == 0 && number == crate::combat::kh2_ether::JACK {
                self.kh2_mp_follow_hp(before);
            }
            Ok(0)
        }
    }

    /// The standard action plugin returns the using-item number only while
    /// its item state is nonzero. The base returns 0, including while stored
    /// item data exists.
    pub(super) fn battle_using_item_number(&self, number: u32, variant: u32) -> u32 {
        let Some(actor) = self.battle_action_parameter_character(number, variant) else {
            return 0;
        };
        if !self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| plugin.ids[2] == 0x301)
        {
            return 0;
        }
        self.battle
            .character(actor)
            .filter(|character| character.action.item_state != 0)
            .map_or(0, |character| character.action.using_item_number())
    }

    /// Character parameters used by authored combat effects.
    /// Field character lookups and selected battle virtuals remain distinct.
    pub(super) fn battle_effect_script_parameter(
        &mut self,
        number: u32,
        variant: u32,
        code: u32,
        store: Option<u32>,
    ) -> io::Result<u32> {
        let packed_order = |character: &BattleCharacter| {
            character.order.character | (u32::from(character.order.instance as u8) << 16)
        };
        match code {
            8 => {
                // The physical character's walked distance. Every store
                // clears it, independently of the supplied value.
                let Some(id) = self.find_character(number, variant) else {
                    return Ok(0);
                };
                let actor = self
                    .actors
                    .get_mut(id)
                    .ok_or_else(|| invalid("native walked-distance actor was retired"))?;
                if store.is_some() {
                    actor.walking_distance = 0.0;
                    return Ok(0);
                }
                let value = actor.walking_distance;
                if !value.is_finite() || !(-2_147_483_648.0..2_147_483_648.0).contains(&value) {
                    return Err(invalid(
                        "walked distance cannot be converted by native cvt.w.s",
                    ));
                }
                Ok(value as i32 as u32)
            }
            50 => {
                // Only a ready task 4 selects the parameter plugin's target.
                // Otherwise character 9900 supplies the configured field hero.
                if store.is_some() {
                    return Ok(0);
                }
                if self.application.task_readiness(4) != 4 {
                    let hero = self
                        .session_seed
                        .as_ref()
                        .map_or(self.policy.current_character, |seed| {
                            seed.state.config.current_character()
                        });
                    return Ok(self
                        .actors
                        .find(u32::from(hero), 0)
                        .and_then(|id| self.actors.get(id))
                        .map_or(0, |actor| {
                            u32::from(actor.number as u16) | ((actor.packed & 255) << 16)
                        }));
                }
                let Some(actor) = self.battle_action_parameter_character(number, variant) else {
                    return Ok(0);
                };
                let selected = self.battle.plugins.get(&actor).map(|plugin| plugin.ids[3]);
                // Standard and shot keep a target; base answers null.
                if !matches!(selected, Some(0x401 | 0x402)) {
                    return Ok(0);
                }
                Ok(self
                    .battle
                    .character(actor)
                    .and_then(|character| character.target)
                    .and_then(|target| self.battle.character(target))
                    .map_or(0, packed_order))
            }
            51 => {
                // A ready task 4 selects the action plugin's charge count.
                // Standard reads it even outside charge/prayer states; base
                // returns 0.0 despite any cached standard value.
                if store.is_some() || self.application.task_readiness(4) != 4 {
                    return Ok(0);
                }
                let value = self
                    .battle_action_parameter_character(number, variant)
                    .filter(|actor| {
                        self.battle
                            .plugins
                            .get(actor)
                            .is_some_and(|plugin| plugin.ids[2] == 0x301)
                    })
                    .and_then(|actor| self.battle.character(actor))
                    .map_or(0.0, |character| character.action.charge_elapsed);
                if !value.is_finite() || !(-2_147_483_648.0..2_147_483_648.0).contains(&value) {
                    return Err(invalid(
                        "magic charge count cannot be converted by native cvt.w.s",
                    ));
                }
                Ok(value as i32 as u32)
            }
            52 | 53 => {
                // The next parked animation request, not the running copy.
                // These field character getters have no task 4/live gate.
                if store.is_some() {
                    return Ok(0);
                }
                let Some(actor) = self
                    .actors
                    .find(number, variant)
                    .and_then(|id| self.actors.get(id))
                else {
                    return Ok(0);
                };
                let Some(request) = actor.anim.next_parked() else {
                    return Ok(0);
                };
                if code == 52 {
                    Ok(request.index & 0x3ff)
                } else if request.slot < 8 {
                    // Attaching stores the packed animation set per slot;
                    // its high 6 bits are the kind.
                    Ok(u32::from(actor.animation_slot(request.slot).unwrap_or(0) as u16) >> 10)
                } else {
                    Ok(0)
                }
            }
            55 => {
                // Follow the owner while the order number is >= 2000.
                // The threshold is literal: an enemy below 2000 is a terminal
                // owner regardless of the portable effect classification.
                if store.is_some() || self.application.task_readiness(4) != 4 {
                    return Ok(0);
                }
                let mut current = self.battle_action_parameter_character(number, variant);
                for _ in 0..=self.battle.characters.len() {
                    let Some(character) = current.and_then(|id| self.battle.character(id)) else {
                        return Ok(0);
                    };
                    if character.order.character < 2000 {
                        return Ok(packed_order(character));
                    }
                    current = character.owner;
                }
                Err(invalid("native effect creator chain contains a cycle"))
            }
            58 => {
                // The character's RCAD record (a clone's source), then its
                // weight index. The low 4 bits are masked into the RCAD
                // halfword at 0x0A, bits 6..9, overlapping the low 2 bits of
                // the separately stored sound byte at 0x0B.
                let Some(id) = self.find_character(number, variant) else {
                    return Ok(0);
                };
                let source = self
                    .actors
                    .get(id)
                    .ok_or_else(|| invalid("native RCAD actor was retired"))?
                    .clone_of
                    .unwrap_or(id);
                let Some(actor) = self.actors.get_mut(source) else {
                    return Err(invalid("native clone RCAD source was retired"));
                };
                let Some(mut attributes) = actor.attributes else {
                    return Ok(0);
                };
                if let Some(value) = store {
                    attributes.weight_index = (value & 15) as u8;
                    attributes.ground_sound_flags =
                        (attributes.ground_sound_flags & !3) | ((attributes.weight_index >> 2) & 3);
                    actor.attributes = Some(attributes);
                    // Physical clones borrow this same RCAD pointer. Keep
                    // their prepared facts coherent for Loader/ground owners.
                    for clone in self
                        .actors
                        .iter_mut()
                        .filter(|actor| actor.clone_of == Some(source))
                    {
                        clone.attributes = Some(attributes);
                    }
                    Ok(0)
                } else {
                    Ok(u32::from(attributes.weight_index))
                }
            }
            _ => Err(invalid("unowned effect-script character parameter")),
        }
    }

    fn battle_escape_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<bool> {
        let target = find_character(&self.battle.characters, actor)?;
        let team = target.team;
        let level = target.damage_stats.level;
        if team < 4
            && !self
                .battle
                .runtime
                .as_ref()
                .and_then(|r| r.finish())
                .is_some_and(|f| f.escape_enabled()[usize::from(team)])
        {
            return Ok(false);
        }
        let maximum = self
            .battle
            .characters
            .iter()
            .filter(|c| c.team != team && !c.effect && c.attach_status >= 4 && c.live())
            .map(|c| c.damage_stats.level)
            .max();
        let Some(maximum) = maximum else {
            return Ok(false);
        };
        let chance = if i32::from(level) - i32::from(maximum) < 6 {
            90
        } else {
            100
        };
        // The escape check: an empty enemy list returns false before any
        // draw; otherwise exactly one Random(100) with success while
        // unsigned-below 90 or 100.
        if runtime.random().draw_modulo(100) >= chance {
            return Ok(false);
        }
        let actors = self
            .battle
            .characters
            .iter()
            .filter(|c| c.team == team && !c.effect)
            .map(|c| c.actor)
            .collect::<Vec<_>>();
        for id in actors {
            // Each party control is replaced after the chance roll.
            // The AI and formation teardown callbacks share the live script
            // owner. Retain it for the full effect dispatch.
            self.battle_activate_plugin(
                assets,
                runtime.interpreter(),
                id,
                CONTROL_ESCAPE as u16,
                0,
            )?;
        }
        Ok(true)
    }
    fn battle_revive_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        target: EffectActor,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        if !self
            .battle
            .runtime
            .as_ref()
            .is_some_and(|r| r.phase() == crate::combat::runtime::BattlePhase::BattleLoop)
            || self
                .battle
                .identity(BattleId {
                    number: target.character,
                    instance: target.instance,
                })
                .is_some()
        {
            return Ok(());
        }
        let order = self
            .battle
            .runtime
            .as_ref()
            .ok_or_else(|| error("revive effect battle runtime absent"))?
            .setup()
            .orders()
            .iter()
            .copied()
            // The first order with the character's number, whatever its instance.
            .find(|o| o.character == target.character);
        let Some(order) = order else {
            return Ok(());
        };
        let Some(id) = self.battle_make_character(assets, Some(interpreter), order, None)? else {
            return Ok(());
        };
        if self.battle.character(id).is_some_and(|c| c.controlled_hero) {
            self.battle_delete_character(assets, Some(interpreter), id, false)?;
            return Ok(());
        }
        // The reborn character is ordered into the battle before its plugins.
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| error("revive plugin owner missing"))?
            .attached = true;
        for plugin in [
            0x102,
            0x301,
            0x401,
            0x601,
            0x201,
            if order.flags.flying() { 0x502 } else { 0x501 },
        ] {
            self.battle_activate_plugin(assets, Some(interpreter), id, plugin, 0)?;
        }
        self.battle
            .plugins
            .get_mut(&id)
            .ok_or_else(|| error("revive loader plugin missing"))?
            .attach_pending = true;
        self.battle_attach_attack_parameters(id)?;
        self.battle_add_emotion(id, 10)?;
        // The rebirth process: state 1, the invincibility bit and the
        // fade-in colour mode. Untargetable waits for the loaded model.
        let character = self
            .battle
            .character_mut(id)
            .ok_or_else(|| error("revived actor disappeared"))?;
        character.action.revive_state = 1;
        character.action.status_invincibility |= 4;
        self.battle
            .presentation
            .colour_controllers
            .entry(id)
            .or_default()
            .start(2)
    }
    /// Rebirth with the model loaded: a body that cannot be placed where it
    /// stands moves to the nearest battle stand that holds it; then the
    /// control halts, the character turns untargetable, takes its revival
    /// HP, a cure effect and a heal number.
    pub(super) fn battle_rebirth_start(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        fraction: f32,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        let pose = self
            .actors
            .get(actor)
            .map(|entry| (entry.local_position().as_array(), entry.placement.posture));
        if let Some((position, posture)) = pose
            && !self.battle_can_arrange_posture(assets, actor, position, posture, None)?
            && let Some(stand) = self.battle_nearest_empty_stand(assets, actor, position)?
        {
            self.battle_set_stand_position(assets, actor, stand as i32)?;
        }
        self.battle_rebirth_halt(assets, actor, 0x3f, runtime)?;
        self.battle_set_untargetable(actor, true)?;
        let character = find_character_mut(&mut self.battle.characters, actor)?;
        // The revival HP replaces the current HP; a body at 0 HP keeps it.
        character.set_hp((fraction * character.hp_max as f32) as i32);
        let hp = character.hp;
        // Cure type 2; initialization selects authored motion 3 for this
        // action revival.
        self.battle_cure_effect_with_scripts(assets, runtime.interpreter(), actor, 2)?;
        self.battle_damage_number(actor, hp as i32, 3, 50.0, -1.0)
    }
    /// The nearest battle stand (150..=169) by VU0 distance from `origin`
    /// whose ground can hold the character.
    fn battle_nearest_empty_stand(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        origin: [f32; 3],
    ) -> io::Result<Option<u32>> {
        let mut stands: [u32; 20] = std::array::from_fn(|index| 150 + index as u32);
        let mut distances = [f32::MAX; 20];
        for (stand, distance) in stands.iter().zip(&mut distances) {
            if let Some(pose) = self.battle_primary_stand_pose(assets, *stand)? {
                *distance = crate::vu0::distance(pose.authored, origin);
            }
        }
        crate::combat::script::auxiliary::sort_target_stands(&mut stands, &mut distances);
        for stand in stands {
            let Some(pose) = self.battle_primary_stand_pose(assets, stand)? else {
                continue;
            };
            let posture = crate::placement::Posture {
                pitch: pose.rotation[0],
                yaw: pose.rotation[1],
                roll: pose.rotation[2],
            };
            if self.battle_can_arrange_posture(assets, actor, pose.authored, posture, None)? {
                return Ok(Some(stand));
            }
        }
        Ok(None)
    }
    /// A spoil that killed. Without the ex-die clip the body first keeps its
    /// facing as its damage yaw and gets its knock-back inertia.
    fn battle_damage_spoil_reaction(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        let ex_die = self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| plugin.catalog.motions.contains(&19));
        if !ex_die {
            self.battle_spoil_knock_back(actor)?;
        }
        match runtime {
            BattleFormationRuntime::Full(interpreter) => self.dispatch_battle_action_with_scripts(
                assets,
                actor,
                interpreter,
                |character, source, _| {
                    character
                        .action
                        .do_damage_spoil_reaction(character.action_parameters(), source)
                },
            ),
            BattleFormationRuntime::Random(random) => {
                self.dispatch_battle_action(assets, actor, random, |character, source, _| {
                    character
                        .action
                        .do_damage_spoil_reaction(character.action_parameters(), source)
                })
            }
        }
    }
    /// The body keeps its facing as its damage yaw. Unless it is airborne it
    /// slides back from that facing on a fall-off section or a floor that
    /// does not hold it; otherwise its inertia stops.
    fn battle_spoil_knock_back(&mut self, actor: ActorId) -> io::Result<()> {
        let Some(entry) = self.actors.get(actor) else {
            return Ok(());
        };
        let yaw = if entry.data_attached {
            super::fall_control::chara_rotate2(entry)[1]
        } else {
            0.0
        };
        let section = entry.fall.as_ref().map(|fall| fall.section);
        let slides = entry.collision_present && entry.floor.attribute & 2 == 0;
        if let Some(character) = self.battle.character_mut(actor) {
            character.action.damage_yaw = yaw;
        }
        let Some(section) = section.filter(|section| !(2..=6).contains(section)) else {
            return Ok(());
        };
        if (10..=12).contains(&section) || slides {
            self.battle_polar_inertia(
                actor,
                5.0,
                f32::from_bits(0xbf75_be0b),
                crate::fall_control::ee::add(f32::from_bits(0x4049_0fdb), yaw),
            )
        } else {
            self.battle_polar_inertia(actor, 0.0, 0.0, 0.0)
        }
    }
    /// The end of rebirth releases the control halt and the untargetable flag.
    pub(super) fn battle_rebirth_finish(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        self.battle_rebirth_halt(assets, actor, 0, runtime)?;
        self.battle_set_untargetable(actor, false)
    }
    fn battle_rebirth_halt(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        mask: u32,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        let (interpreter, random) = match runtime {
            BattleFormationRuntime::Full(interpreter) => (Some(&mut **interpreter), None),
            BattleFormationRuntime::Random(random) => (None, Some(&mut **random)),
        };
        self.battle_function_halt_with_scripts(assets, actor, mask, 0, interpreter, random)
    }
    pub(super) fn battle_check_sudden_death(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        self.battle_check_sudden_death_runtime(
            assets,
            id,
            &mut BattleFormationRuntime::Random(random),
        )
    }
    pub(super) fn battle_check_sudden_death_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        let queued = find_character(&self.battle.characters, id)?
            .action
            .sudden_death
            .clone();
        let luck = self
            .battle
            .parameters
            .get(&id)
            .ok_or_else(|| error("instant death owner parameter absent"))?
            .status2
            .luck;
        let team = find_character(&self.battle.characters, id)?.team;
        for queued in queued {
            let Some(target) = self.battle.character(queued.actor) else {
                continue;
            };
            let resist = self
                .battle
                .parameters
                .get(&queued.actor)
                .ok_or_else(|| error("instant death target parameter absent"))?
                .status2
                .queer_resist;
            let target_team = target.team;
            // The sudden-death check rolls every non-null slot in slot order;
            // its effectiveness is signed rate / 200 + one Random(100) + luck
            // - ailment resistance, effective from 101 (`slti 0x65`).
            let chance =
                queued.rate / 200 + runtime.random().draw_modulo(100) as i32 + i32::from(luck)
                    - i32::from(resist);
            if chance < 101 {
                continue;
            }
            let result = find_character_mut(&mut self.battle.characters, queued.actor)?.set_damage(
                0x7fff_ffff,
                true,
                runtime.random(),
            );
            if !result.died {
                continue;
            }
            // The parameter's damage constructs q10 before the action's
            // sudden death shortens its dying sequence.
            self.battle_parameter_damage_feedback_runtime(
                assets,
                queued.actor,
                true,
                false,
                runtime,
            )?;
            let character = find_character_mut(&mut self.battle.characters, queued.actor)?;
            if character.action.dying_stage <= 2 {
                character.action.dying_stage = 2;
                character.action.dying_time = 1.0;
            }
            // Clear the fake-death byte the fake-death test reads.
            character.action.fake_death = false;
            // The body stops where it stands for the fade.
            self.battle_on_motion_freeze_with_scripts(
                assets,
                queued.actor,
                4,
                runtime.interpreter(),
            )?;
            if team != target_team || team == 0xf {
                match runtime {
                    BattleFormationRuntime::Full(interpreter) => self
                        .apply_battle_action_effects_with_scripts(
                            assets,
                            id,
                            &[ActionEffect::Conversation(0xd0)],
                            interpreter,
                        )?,
                    BattleFormationRuntime::Random(random) => self.apply_battle_action_effects(
                        assets,
                        id,
                        &[ActionEffect::Conversation(0xd0)],
                        random,
                    )?,
                }
                if team == 0 {
                    self.battle_record_party_killer(id);
                }
            }
            self.battle_add_kill_skill_points(id)?;
        }
        find_character_mut(&mut self.battle.characters, id)?
            .action
            .sudden_death
            .clear();
        self.battle_publish_effect_parameters();
        Ok(())
    }
    /// The battle main's killer: the team-0 character credited with the
    /// latest enemy KO (by damage or sudden death). The pre-end state and the
    /// win message speak through it.
    pub(super) fn battle_record_party_killer(&mut self, killer: ActorId) {
        let Some(order) = self.battle.character(killer).map(|c| c.order) else {
            return;
        };
        if let Some(runtime) = self.battle.runtime.as_mut() {
            runtime.record_killer(order.into());
        }
    }
    pub(super) fn battle_add_kill_skill_points(&mut self, killer: ActorId) -> io::Result<()> {
        let hero = self.battle_hero();
        let character = find_character(&self.battle.characters, killer)?;
        let identity = effect_identity(character);
        let bonus = character.revisions.skill_up;
        let weapon = self
            .battle
            .parameters
            .get(&killer)
            .and_then(|p| p.equipment[0]);
        let tables = self.battle_effect_tables()?;
        let items = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let weapon_type = weapon
            .map(|id| {
                items.record(u32::from(id)).map(|record| {
                    ((u16::from_le_bytes([record.bytes()[0x18], record.bytes()[0x19]]) >> 7) & 15)
                        as u8
                })
            })
            .transpose()?;
        self.battle
            .acquisition
            .add_skill_point_check(identity, hero, weapon_type, bonus);
        Ok(())
    }
    pub(crate) fn battle_add_emotion(&mut self, actor: ActorId, delta: i8) -> io::Result<()> {
        let character = self
            .battle
            .character(actor)
            .ok_or_else(|| error("emotion update character unavailable"))?;
        let identity = effect_identity(character);
        // The standard plugin tests team, the attached bit, the stored
        // party slot, and the hero's low instance byte. Base and shot
        // plugins ignore emotion.
        if !self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| plugin.ids[3] == 0x401 && plugin.attached)
            || character.team != 0
            || character.party_slot.is_none()
            || (identity.character == self.battle_hero() && identity.instance as u8 == 0)
            || identity.character >= 305
        {
            return Ok(());
        }
        let seed = self
            .session_seed
            .as_mut()
            .ok_or_else(|| error("emotion has no persistent person owner"))?;
        let person = seed
            .state
            .people
            .get_mut(identity.character)
            .ok_or_else(|| error("emotion person record absent"))?;
        let old = i16::from_le_bytes([person.prefix()[0x7a], person.prefix()[0x7b]]);
        // The persistent signed field at person byte 0x7A is written,
        // independently of a copied battle status parameter's life data:
        // the halfword plus the delta, limited to -1000..1000, stored back.
        let value = (i32::from(old) + i32::from(delta)).clamp(-1000, 1000) as i16;
        person.prefix_mut()[0x7a..0x7c].copy_from_slice(&value.to_le_bytes());
        let owners = self
            .battle
            .plugins
            .keys()
            .chain(self.battle.progression.retired_status.keys())
            .copied()
            .filter(|owner| {
                self.battle_status_parameters(*owner)
                    .is_some_and(|parameter| {
                        parameter.persistent_person.map(u32::from) == Some(identity.character)
                    })
            })
            .collect::<BTreeSet<_>>();
        for owner in owners {
            self.battle_status_parameters_mut(owner)
                .ok_or_else(|| error("emotion status owner disappeared"))?
                .life[0x7a..0x7c]
                .copy_from_slice(&value.to_le_bytes());
        }
        Ok(())
    }
    /// Special effect 0x13: every ailment effect on the target finishes.
    fn battle_cure_all_ailment_effects_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        target: EffectActor,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        self.battle_execute_special_effect_runtime(
            assets,
            EffectRequest {
                id: 0x13,
                value: 0,
                executor: None,
                target,
                damage: 0,
                aux: -1,
                result_flags: [0; 2],
            },
            runtime,
        )?;
        Ok(())
    }
    /// The standard parameter's ailment cure: every ailment effect finishes
    /// (each finish clears the ailment and deletes its control), then any
    /// control left is deleted. A KO state or an ailment with no effect behind
    /// it keeps its value. Base and shot parameters ignore the request.
    pub(super) fn battle_cure_ailment_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        if !self
            .battle
            .character(actor)
            .is_some_and(|character| character.hp_writable)
        {
            return Ok(());
        }
        // Effects queued before the cure complete first.
        self.battle_flush_effects_runtime(assets, runtime)?;
        let Some(target) = self
            .battle
            .character(actor)
            .filter(|character| character.hp_writable)
            .map(effect_identity)
        else {
            return Ok(());
        };
        // An actor with no status parameters owns no special effects.
        if self.battle.parameters.contains_key(&actor) {
            self.battle_cure_all_ailment_effects_runtime(assets, target, runtime)?;
        }
        self.battle_delete_ailment_control(assets, actor)
    }
    /// The standard parameter's KO state: the full ailment cure ends every
    /// ailment effect first (each finish clears the ailment and deletes its
    /// control), then ailment 10 is stored and the Death control is made.
    fn battle_set_ko_ailment_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        // Effects queued before the damage complete before the KO state.
        self.battle_flush_effects_runtime(assets, runtime)?;
        let Some(target) = self
            .battle
            .character(actor)
            .filter(|character| character.hp_writable)
            .map(effect_identity)
        else {
            return Ok(());
        };
        self.battle_cure_all_ailment_effects_runtime(assets, target, runtime)?;
        let character = find_character_mut(&mut self.battle.characters, actor)?;
        character.ailment = 10;
        character.ailment_elapsed = 0.0;
        self.battle_publish_effect_parameters();
        self.battle_initialize_ailment_control(assets, actor, 10, false, runtime.random())
    }
    pub(super) fn battle_parameter_damage_feedback_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        died: bool,
        low_hp: bool,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        if died {
            // KO state, emotion loss, waiting-CD withdrawal.
            self.battle_set_ko_ailment_runtime(assets, actor, runtime)?;
            self.battle_add_emotion(actor, -25)?;
            self.battle_delete_waiting_conversation(assets, runtime.interpreter(), actor, 0xcd)?;
        } else if low_hp {
            match runtime {
                BattleFormationRuntime::Full(interpreter) => {
                    self.battle_request_conversation(assets, Some(interpreter), actor, 0xcd)?
                }
                BattleFormationRuntime::Random(random) => {
                    self.battle_request_conversation_with_random(assets, actor, 0xcd, random)?
                }
            }
        }
        Ok(())
    }
    fn battle_refresh_participants(&mut self) -> io::Result<()> {
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| error("reward participants have no persistent state"))?;
        self.battle.progression.reward_participants.clear();
        for character in &self.battle.characters {
            let identity = effect_identity(character);
            let person = seed.state.people.get(identity.character);
            let plugin = self.battle.plugins.get(&character.actor);
            let next = RewardParticipant {
                identity,
                team: character.team,
                // The attached bit, and the stored field-party slot,
                // independently of current config.
                native_order: plugin.is_some_and(|plugin| plugin.attached),
                field_party_member: character.party_slot.is_some(),
                live: character.live(),
                ailment: character.ailment,
                used_formation: plugin.is_some_and(|plugin| plugin.ids[3] == 0x401)
                    && self
                        .battle
                        .progression
                        .used_formation
                        .contains(&character.actor),
                personal_skill: person.map(PersonalSkillProgress::from_person),
            };
            self.battle.progression.reward_participants.push(next);
        }
        self.battle
            .progression
            .reward_participants
            .sort_by_key(|participant| participant.identity.actor.index);
        Ok(())
    }
    fn battle_declared_personal_luck(&self) -> io::Result<Vec<u16>> {
        let setup = self
            .battle
            .runtime
            .as_ref()
            .ok_or_else(|| error("special-person drop has no declared battle orders"))?
            .setup();
        let seed = self
            .session_seed
            .as_ref()
            .ok_or_else(|| error("special-person drop has no persistent person state"))?;
        // Walk the declared team-zero orders, including
        // people whose physical battle actor has already been removed.
        Ok(setup
            .orders()
            .iter()
            .filter(|order| order.flags.team() == 0)
            .filter_map(|order| seed.state.people.get(order.character))
            .map(|person| {
                let base = i16::from_le_bytes([person.prefix()[0x20], person.prefix()[0x21]]);
                let bonus = i16::from_le_bytes([person.prefix()[0x22], person.prefix()[0x23]]);
                (i32::from(base) + i32::from(bonus)).clamp(0, 999) as u16
            })
            .collect())
    }
    pub(super) fn battle_collect_deleted_reward(
        &mut self,
        actor: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        self.battle_refresh_participants()?;
        let character = find_character(&self.battle.characters, actor)?;
        if character.order.character >= 2000 {
            return Ok(());
        }
        let parameter = self
            .battle
            .parameters
            .get(&actor)
            .ok_or_else(|| error("deleted reward parameter missing"))?;
        let standard = self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| plugin.ids[3] == 0x401);
        let drops = if !standard {
            Vec::new() // Base and shot plugins add no drop items.
        } else if parameter.is_enemy {
            parameter.life[0x54..0x68]
                .as_chunks::<4>()
                .0
                .iter()
                .take_while(|row| u16::from_le_bytes([row[0], row[1]]) != 0)
                .map(|row| DropSlot {
                    item: u16::from_le_bytes([row[0], row[1]]),
                    count: row[2],
                    flags: row[3],
                })
                .collect()
        } else {
            crate::inventory::PersonalInventory::from_battle_bytes(&parameter.life)?
                .entries()
                .map(|entry| DropSlot {
                    item: entry.item(),
                    count: entry.quantity(),
                    flags: entry.flags(),
                })
                .collect()
        };
        let deleted = DeletedRewardCharacter {
            identity: effect_identity(character),
            team: character.team,
            // Base and shot plugins are always live, regardless of the
            // stored status parameter's HP, so acquisition exits immediately.
            live: !standard || character.live(),
            attached: self.battle.plugins.get(&actor).is_some_and(|p| p.attached),
            money: if standard {
                u32::from(u16::from_le_bytes([
                    parameter.life[0x28],
                    parameter.life[0x29],
                ]))
            } else {
                0
            },
            experience: if standard {
                self.kh2_experience(u32::from(u16::from_le_bytes([
                    parameter.life[0x2a],
                    parameter.life[0x2b],
                ])))
            } else {
                0
            },
            normal_item: if standard {
                self.battle
                    .progression
                    .normal_items
                    .get(&actor)
                    .copied()
                    .unwrap_or(0)
            } else {
                0
            },
            normal_drop_rate: if parameter.is_enemy {
                parameter.life[0x68]
            } else {
                100
            },
            status2_luck: parameter.status2.luck,
            stolen_item: standard && self.battle.progression.stolen.contains(&actor),
            drops,
        };
        let tables = self.battle_effect_tables()?;
        let table = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let kh2 = self.kh2_reward_revisions(&table);
        self.battle.acquisition.add_revision(kh2);
        let collected = self
            .battle
            .acquisition
            .character_deleted(&deleted, &table, random);
        self.battle.acquisition.add_revision(negated(kh2));
        collected
    }
    fn battle_apply_reward_updates(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        output: SettlementOutput,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let tables = self.battle_effect_tables()?;
        let item_table = ItemParameters::parse(&tables.item_parameters, 1024)?;
        for update in output.updates {
            match update {
                RewardUpdate::Inventory {
                    character,
                    inventory,
                } => {
                    self.session_seed
                        .as_mut()
                        .and_then(|s| s.state.people.get_mut(character))
                        .ok_or_else(|| error("reward inventory person absent"))?
                        .inventory = *inventory;
                }
                RewardUpdate::Money { character, value } => {
                    self.session_seed
                        .as_mut()
                        .and_then(|s| s.state.people.get_mut(character))
                        .ok_or_else(|| error("reward money person absent"))?
                        .set_money(value);
                }
                RewardUpdate::WeaponSkillPoints { weapon_type, value } => {
                    let state = &mut self
                        .session_seed
                        .as_mut()
                        .ok_or_else(|| error("weapon skill config absent"))?
                        .state;
                    state.set_weapon_skill_points(weapon_type, value);
                    // This uses the same config global array as scripts.
                    // Publish before RunPhase::Publish copies
                    // interpreter values back over the persistent config.
                    if (1..=4).contains(&weapon_type)
                        && let Some(interpreter) = interpreter.as_mut()
                    {
                        let index = 21 + usize::from(weapon_type);
                        interpreter.values.global[index] = state.global_values[index];
                    }
                }
                RewardUpdate::Experience {
                    character,
                    delta,
                    no_window,
                } => {
                    // Liquidation queues an element even for zero EXP, with a
                    // window. Duplicate rejection keeps the first.
                    self.experience.request_amount(character, delta, no_window);
                }
                RewardUpdate::PersonalSkill {
                    character,
                    progress,
                } => {
                    let person = self
                        .session_seed
                        .as_mut()
                        .and_then(|s| s.state.people.get_mut(character))
                        .ok_or_else(|| error("reward skill person absent"))?;
                    person.prefix_mut()[0x58..0x5c].copy_from_slice(&[
                        progress.row,
                        progress.level,
                        progress.battles,
                        progress.formation_battles,
                    ]);
                    let owners = self
                        .battle
                        .plugins
                        .keys()
                        .chain(self.battle.progression.retired_status.keys())
                        .copied()
                        .filter(|actor| {
                            self.battle_status_parameters(*actor)
                                .is_some_and(|parameter| {
                                    parameter.persistent_person.map(u32::from) == Some(character)
                                })
                        })
                        .collect::<BTreeSet<_>>();
                    for owner in owners {
                        self.battle_status_parameters_mut(owner)
                            .ok_or_else(|| error("reward skill status owner disappeared"))?
                            .life[0x58..0x5c]
                            .copy_from_slice(&[
                                progress.row,
                                progress.level,
                                progress.battles,
                                progress.formation_battles,
                            ]);
                    }
                }
                RewardUpdate::Flag { index, value } => {
                    self.session_seed
                        .as_mut()
                        .ok_or_else(|| error("reward flag state absent"))?
                        .state
                        .set_config_event_flag(index, value);
                    if let Some(interpreter) = interpreter.as_mut() {
                        interpreter.flags.set(index, value);
                    }
                }
                RewardUpdate::Emotion { actor, delta } => {
                    self.battle_add_emotion(actor, delta)?;
                }
                RewardUpdate::RemoveDroppableNpcItems { character } => {
                    let person = self
                        .session_seed
                        .as_mut()
                        .and_then(|s| s.state.people.get_mut(character))
                        .ok_or_else(|| error("reward source NPC absent"))?;
                    remove_droppable_npc_items(&mut person.inventory, &item_table)?;
                }
                RewardUpdate::RefreshSkill { actor, row, level } => {
                    if let Some(character) = self.battle.character(actor) {
                        let hp = character.hp;
                        let attached = character.attach_status >= 4;
                        let reinstall =
                            character.order.character < 305 && character.order.instance as u8 == 0;
                        let output =
                            self.battle_abort_special_effect_group(actor, 0xc, attached)?;
                        self.battle_apply_effect_output(assets, &output)?;
                        // This is the automatic skill special effect, whose
                        // low-instance-byte gate is separate from the explicit
                        // skill special effect Links execute.
                        if reinstall {
                            let subject = effect_subject(
                                &self.battle.characters,
                                &self.battle.parameters,
                                &self.battle.progression,
                                actor,
                            )?;
                            let output = self.battle.effects.execute_skill(
                                &subject,
                                row,
                                level,
                                &tables.skill_effects,
                                self.battle_effect_frame(false),
                                random,
                            )?;
                            self.battle_apply_effect_output_with_random(output, Some(random))?;
                        }
                        find_character_mut(&mut self.battle.characters, actor)?.set_hp(hp as i32);
                        self.battle_publish_effect_parameters();
                    } else if let Some(seed) = self.session_seed.as_mut() {
                        let character = self
                            .battle
                            .progression
                            .reward_participants
                            .iter()
                            .find(|p| p.identity.actor == actor)
                            .map(|p| p.identity.character)
                            .ok_or_else(|| error("skill refresh source identity absent"))?;
                        if let Some(manager) = self.special_effects.as_mut() {
                            let ids = manager
                                .for_character(character, 0)
                                .into_iter()
                                .flat_map(|owner| owner.elements.iter())
                                .filter(|e| e.id >> 12 == 0xc)
                                .map(|e| e.id)
                                .collect::<Vec<_>>();
                            for id in ids {
                                manager.abort_field_id(&mut seed.state, character, id)?;
                            }
                            manager.install_character_skill(&mut seed.state, character)?;
                        }
                    }
                }
            }
        }
        self.battle_flush_effects(assets, random)
    }
    /// Mod feature `global-friend-exp` for this launch: the percent of a won
    /// battle's EXP that every recruited friend who earned no award of their
    /// own also gets, or `None` for the game's own award alone.
    pub fn set_global_friend_exp(&mut self, percent: Option<u32>) {
        self.global_friend_exp = percent;
    }
    /// Mod feature `global-friend-exp`, run right
    /// after a won battle's participant EXP awards, from their adjusted EXP.
    /// - The share is `base * percent / 100` as one unsigned multiply/divide
    ///   on the product's low word; a zero share awards nobody.
    /// - Each character number 1..=0x130 must be a recruited person (person
    ///   attribute bit 0x10) the participant award did not queue, so party
    ///   members who sat the battle out get it too.
    /// - The award is queued on the same EXP reflection manager after the
    ///   participants, so level-ups and growth are theirs. It is queued with
    ///   no window, so it is reflected and deleted in the same pass; with a
    ///   window a stale record would later reject the
    ///   friend's own participant award.
    fn battle_award_global_friend_experience(&mut self) -> io::Result<()> {
        let Some(percent) = self.global_friend_exp else {
            return Ok(());
        };
        let share = self.battle.acquisition.experience.wrapping_mul(percent) / 100;
        if share == 0 {
            return Ok(());
        }
        let Some(seed) = self.session_seed.as_ref() else {
            return Ok(());
        };
        let count = crate::personal::PERSONAL_COUNT as u32;
        let mut friends = Vec::new();
        for character in 1..count {
            let number = self.resolve_inventory_character(character)?;
            if number >= count {
                continue;
            }
            let person = seed.state.people.get(number);
            if person.is_some_and(crate::personal::PersonalData::recruited)
                && !self.experience.is_waiting(character)
            {
                friends.push(character);
            }
        }
        for character in friends {
            self.experience.request_amount(character, share, true);
        }
        Ok(())
    }
    fn battle_liquidate(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        result: u16,
    ) -> io::Result<bool> {
        self.battle_refresh_participants()?;
        let hero = self.battle_hero();
        let tables = self.battle_effect_tables()?;
        let table = ItemParameters::parse(&tables.item_parameters, 1024)?;
        if self.battle.acquisition.stage == AcquisitionStage::Collecting {
            let declared_personal_luck = if self.battle.acquisition.special_drop.is_some() {
                self.battle_declared_personal_luck()?
            } else {
                Vec::new()
            };
            let seed = self
                .session_seed
                .as_ref()
                .ok_or_else(|| error("reward settlement state absent"))?;
            let person = seed
                .state
                .people
                .get(hero)
                .ok_or_else(|| error("reward hero absent"))?;
            let participants = self.battle.progression.reward_participants.clone();
            let input = SettlementInput {
                result_word: u32::from(result),
                hero,
                party_money: person.money(),
                // Globals 22..25. A script may have
                // changed these earlier in this frame, before seed sync.
                weapon_skill_points: std::array::from_fn(|i| interpreter.values.global[22 + i]),
                party_inventory: &person.inventory,
                participants: &participants,
                declared_personal_luck: &declared_personal_luck,
                flags: &interpreter.flags,
                item_table: &table,
                hero_thresholds: Some(&tables.hero_weapon_thresholds),
                force_volty: self
                    .battle
                    .runtime
                    .as_ref()
                    .is_some_and(|runtime| runtime.setup().settings.flags & 2 != 0),
            };
            let kh2 = self.kh2_reward_revisions(&table);
            self.battle.acquisition.add_revision(kh2);
            let output = self
                .battle
                .acquisition
                .liquidate(&input, &mut interpreter.random);
            self.battle.acquisition.add_revision(negated(kh2));
            let output = output?;
            let complete = output.complete;
            let mut random = interpreter.random.clone();
            self.battle_apply_reward_updates(assets, Some(interpreter), output, &mut random)?;
            interpreter.random = random;
            // A won battle has passed the participant award.
            if self.battle.acquisition.stage == AcquisitionStage::AwaitExperience {
                self.battle_award_global_friend_experience()?;
            }
            return Ok(complete);
        }
        if self.battle.acquisition.stage == AcquisitionStage::Complete {
            return Ok(true);
        }
        let pending = self
            .battle
            .progression
            .reward_participants
            .iter()
            .filter(|participant| participant.eligible_for_experience(hero))
            .map(|participant| participant.identity)
            .collect::<Vec<_>>();
        self.battle
            .acquisition
            .select_reflection_recipients(&pending)?;
        if pending
            .iter()
            .any(|identity| self.experience.is_waiting(identity.character))
        {
            return Ok(false);
        }
        for identity in pending {
            // Taking the parameter consumes the completed manager element
            // while stage 3 is still active, before its ten-frame cooldown.
            if let Some(record) = self.experience.take_parameter(identity.character) {
                self.battle.acquisition.experience_records.push(record);
            }
            self.battle_reflect_personal_growth(identity.character)?;
            let progress = self
                .session_seed
                .as_ref()
                .and_then(|s| s.state.people.get(identity.character))
                .map(PersonalSkillProgress::from_person);
            let output = self
                .battle
                .acquisition
                .reflect_person(identity, hero, progress)?;
            let mut random = interpreter.random.clone();
            self.battle_apply_reward_updates(assets, Some(interpreter), output, &mut random)?;
            interpreter.random = random;
        }
        Ok(self.battle.acquisition.finish_reflection(false)?.complete)
    }
}

pub(super) fn compile_battle_sets(
    tables: &BattleSourceTables,
    item: bool,
    ether: Option<crate::combat::kh2_ether::Ether>,
) -> io::Result<BTreeMap<u16, Vec<RuntimeAttack>>> {
    use lycoris_formats::{
        apc::ApcLimits,
        battle_sets::{BattleSetFile, BattleSetKind},
    };
    let bytes = if item {
        &tables.item_attacks
    } else {
        &tables.tactics
    };
    let file = BattleSetFile::parse(
        bytes,
        if item {
            BattleSetKind::Item
        } else {
            BattleSetKind::Tactics
        },
        ApcLimits::default(),
    )?;
    let table = ItemParameters::parse(&tables.item_parameters, 1024)?;
    let mut compiled = BTreeMap::new();
    // Compile Ether from the original Herb Extract set, exactly as if it
    // had its own entry on disc. Only the item table supplies the effect.
    let extra = ether.and_then(|e| file.set(e.template).map(|set| (e.item, set)));
    for (number, set) in file.sets().iter().map(|set| (set.id, set)).chain(extra) {
        let mut parameters = Vec::new();
        for parameter in set.parameters() {
            let mut parameter = parameter.clone();
            if item && parameter.add_effects[0].id != 0 {
                let record = table.record(u32::from(number))?;
                let effect = u32::from(record.special_effect());
                parameter.add_effects.fill(ApcAddEffect { id: 0, value: 0 });
                if effect & 0xfff != 0 {
                    parameter.add_effects[0] = ApcAddEffect {
                        id: effect,
                        value: record.effect_parameter(),
                    };
                }
            }
            parameters.push(RuntimeAttack::from_apc_category(
                set,
                &parameter,
                if item { 0 } else { 0xb },
            )?);
        }
        compiled.insert(number, parameters);
    }
    Ok(compiled)
}

impl World {
    /// Capture first-created source order before any field view is moved.
    /// The two stores are exclusive; query-only fixture duplicates are never
    /// silently converted into independently mutable owners.
    pub(super) fn battle_sync_effect_owner_order(&mut self) -> io::Result<()> {
        let mut current = self
            .special_effects
            .as_ref()
            .map_or_else(Vec::new, |manager| {
                manager
                    .owners
                    .iter()
                    .map(|owner| (owner.character, owner.variant))
                    .collect()
            });
        current.extend(
            self.battle
                .effects
                .owner_identities()
                .into_iter()
                .map(|identity| (identity.character, identity.instance)),
        );
        let same = |a: (u32, u32), b: (u32, u32)| a.0 == b.0 && (a.0 < 305 || a.1 == b.1);
        for (index, key) in current.iter().enumerate() {
            if current[..index].iter().any(|other| same(*other, *key)) {
                return Err(error(
                    "native SE key has more than one current canonical view",
                ));
            }
        }
        self.battle
            .progression
            .effect_owner_order
            .retain(|key| current.iter().any(|live| same(*key, *live)));
        for key in current {
            if !self
                .battle
                .progression
                .effect_owner_order
                .iter()
                .any(|old| same(*old, key))
            {
                self.battle.progression.effect_owner_order.push(key);
            }
        }
        Ok(())
    }
    pub(super) fn battle_effect_owner_order(&mut self) -> io::Result<Vec<(u32, u32)>> {
        self.battle_sync_effect_owner_order()?;
        Ok(self.battle.progression.effect_owner_order.clone())
    }
    fn battle_return_field_effect_owner(
        &mut self,
        field: super::special_effects::CharacterEffects,
    ) -> io::Result<()> {
        let same = |a: (u32, u32), b: (u32, u32)| a.0 == b.0 && (a.0 < 305 || a.1 == b.1);
        let key = (field.character, field.variant);
        let slot = self
            .battle
            .progression
            .effect_owner_order
            .iter()
            .position(|old| same(*old, key))
            .ok_or_else(|| error("returned SE owner has no slot"))?;
        let preceding = &self.battle.progression.effect_owner_order[..slot];
        let manager = self
            .special_effects
            .as_mut()
            .ok_or_else(|| error("party effect return has no shared field effect owner"))?;
        if manager
            .owners
            .iter()
            .any(|owner| same((owner.character, owner.variant), key))
        {
            return Err(error("SE return would duplicate the canonical field owner"));
        }
        let index = manager
            .owners
            .iter()
            .take_while(|owner| {
                preceding
                    .iter()
                    .any(|old| same(*old, (owner.character, owner.variant)))
            })
            .count();
        manager.owners.insert(index, field);
        Ok(())
    }
    pub(super) fn battle_effect_identity(&self, actor: ActorId) -> io::Result<EffectActor> {
        Ok(effect_identity(find_character(
            &self.battle.characters,
            actor,
        )?))
    }

    /// Releasing a party member aborts its special effects (ID 0), even
    /// before battle teardown. Storage location and model attachment do not
    /// change the owner; each Finish resolves its stored identity.
    pub(super) fn battle_finish_party_effects(&mut self, character: u32) -> io::Result<()> {
        self.battle_sync_effect_owner_order()?;
        self.battle_sync_effect_attached();
        self.battle_stage_effect_revisions()?;
        let identity = self
            .battle
            .effects
            .owner_identities()
            .into_iter()
            .find(|owner| owner.character == character);
        let output = if let Some(identity) = identity {
            self.battle.effects.abort(identity, 0, 0, None, false)
        } else {
            let Some(field) = self
                .special_effects
                .as_ref()
                .and_then(|manager| manager.for_character(character, 0))
                .cloned()
            else {
                return Ok(());
            };
            let output = EffectManager::abort_field_owner(&field, self.battle_effect_frame(false))?;
            // Keep tombstones/list identity until the ordinary SE Run.
            for element in &mut self
                .special_effects
                .as_mut()
                .unwrap()
                .owners
                .iter_mut()
                .find(|owner| owner.character == character)
                .unwrap()
                .elements
            {
                element.id = 0;
            }
            output
        };
        if !output.commands.is_empty() {
            self.battle_apply_effect_output_with_random(output, None)?;
        }
        Ok(())
    }
    pub(super) fn battle_abort_special_effect(
        &mut self,
        actor: ActorId,
        id: u32,
        mask: u32,
        value: Option<u32>,
        attached: bool,
    ) -> io::Result<EffectOutput> {
        let identity = self.battle_effect_identity(actor)?;
        self.battle_stage_effect_revisions()?;
        Ok(self
            .battle
            .effects
            .abort(identity, id, mask, value, attached))
    }
    pub(super) fn battle_abort_special_effect_group(
        &mut self,
        actor: ActorId,
        group: u8,
        attached: bool,
    ) -> io::Result<EffectOutput> {
        let identity = self.battle_effect_identity(actor)?;
        self.battle_stage_effect_revisions()?;
        Ok(self.battle.effects.abort_group(identity, group, attached))
    }

    pub(super) fn battle_sync_effect_attached(&mut self) {
        self.battle.progression.attached = self
            .battle
            .plugins
            .iter()
            .filter_map(|(id, plugin)| plugin.attached.then_some(*id))
            .collect();
    }
    pub(super) fn battle_finish_deleted_effects(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
    ) -> io::Result<()> {
        let Some(character) = self.battle.character(actor) else {
            return Ok(());
        };
        let identity = effect_identity(character);
        let party = self.session_seed.as_ref().is_some_and(|seed| {
            seed.state
                .config
                .party()
                .iter()
                .any(|number| u32::from(*number) == identity.character)
        });
        let attached = self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| plugin.attached);
        self.battle_sync_effect_owner_order()?;
        self.battle_stage_effect_revisions()?;
        let output = self.battle.effects.battle_finish(identity, party, attached);
        self.battle_apply_effect_output(assets, &output)?;
        let another = self.battle.characters.iter().any(|character| {
            character.actor != actor && effect_identity(character).same_native_owner(identity)
        });
        if !another {
            if party
                && let Some(field) = self.battle.effects.export_field(identity)
                && !field.elements.is_empty()
            {
                // Finish/export are complete before removing the combat view.
                // No callback runs while the two views temporarily coexist.
                self.battle_return_field_effect_owner(field)?;
            }
            self.battle.effects.take_owner(identity);
            self.battle_sync_effect_owner_order()?;
        }
        Ok(())
    }
    /// Snapshot at final physical retirement, after the finish hooks
    /// have changed the live status. Captured pointer identities are not
    /// retargeted when their creating actor's pool slot is released.
    pub(crate) fn battle_retire_referenced_status(&mut self, actor: ActorId) -> io::Result<()> {
        let referenced = self
            .battle
            .plugins
            .iter()
            .filter(|(id, _)| **id != actor)
            .flat_map(|(_, plugin)| {
                [plugin.parameter_alias, plugin.leader_status_owner]
                    .into_iter()
                    .chain(
                        plugin
                            .retained_parameters
                            .values()
                            .flat_map(|state| state.status_reference_owners()),
                    )
            })
            .flatten()
            .any(|reference| reference == actor);
        if !referenced {
            return Ok(());
        }
        let parameters = self
            .battle_status_parameters(actor)
            .cloned()
            .ok_or_else(|| error("retiring referenced native status is absent"))?;
        let revisions = self
            .battle_status_revisions(actor)
            .ok_or_else(|| error("retiring referenced native revisions are absent"))?;
        let gauge = self
            .battle
            .character(actor)
            .ok_or_else(|| error("retiring status character is absent"))?
            .owned_volty;
        self.battle.progression.retired_volty.insert(
            actor,
            RetiredBattleVolty {
                gauge,
                persistent_person: parameters.persistent_person,
            },
        );
        self.battle.progression.retired_status.insert(
            actor,
            RetiredBattleStatus {
                parameters,
                revisions,
            },
        );
        Ok(())
    }
    pub(super) fn battle_progression_character_deleted(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        self.battle_refresh_participants()?;
        // Formation managers were told in each leader's slot turn
        // (battle_formation_character_deleted_for).
        for user in self.battle.progression.tactics_users.values_mut() {
            user.character_deleted(actor);
        }
        self.battle_delete_owned_tactics(actor, -1)?;
        self.battle.progression.tactics_users.remove(&actor);
        self.battle.progression.tactics.remove(&actor);
        self.battle.progression.tactics_acceptance.remove(&actor);
        self.battle
            .progression
            .pending_tactics_announcements
            .remove(&actor);
        self.battle
            .progression
            .pending_tactics_replies
            .retain(|(recipient, _)| *recipient != actor);
        self.battle
            .progression
            .pending_tactics_cancellations
            .retain(|(recipient, _)| *recipient != actor);
        self.battle.progression.initialized.remove(&actor);
        self.battle.progression.attached.remove(&actor);
        self.battle.progression.stolen.remove(&actor);
        self.battle.progression.normal_items.remove(&actor);
        self.battle.progression.last_stolen_items.remove(&actor);
        self.battle.progression.used_formation.remove(&actor);
        self.battle.progression.previous_controls.remove(&actor);
        self.battle_flush_effects(assets, random)
    }
    /// The person-form SE always writes person 45, even when invoked by an
    /// unrelated effect owner.
    pub(super) fn battle_person_form(
        &mut self,
        assets: &mut dyn EventAssets,
        _target: EffectActor,
        value: u32,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        self.battle_person_form_with_frame(assets, value, random, self.battle_effect_frame(false))
    }

    fn battle_person_form_with_frame(
        &mut self,
        assets: &mut dyn EventAssets,
        value: u32,
        random: &mut EngineRandom,
        frame: crate::combat::effects::EffectFrame,
    ) -> io::Result<()> {
        let Some((model, item, name)) = super::person_form::person_form(self.build, value) else {
            return Ok(());
        };
        let encoded = super::person_form::display_form_name(assets, value, name)?;
        let tables = self.battle_effect_tables()?;
        let table = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let seed = self
            .session_seed
            .as_mut()
            .ok_or_else(|| error("battle person-form has no persistent person owner"))?;
        let in_party = seed.state.config.party().contains(&45);
        let person = seed
            .state
            .people
            .get_mut(45)
            .ok_or_else(|| error("battle person45 record absent"))?;
        person.set_armor_model(model);
        person.prefix_mut()[0x2c..0x4c].copy_from_slice(&encoded);
        let mut equipment_effects = Vec::new();
        if let Some(index) = person
            .inventory
            .search(item, 0)
            .map(|(index, _)| index as u32)
        {
            crate::equipment::set_equipped_index(
                Some(&mut person.inventory),
                &table,
                45,
                index,
                1 | if in_party { 0x100 } else { 0 },
                true,
                |effect| {
                    equipment_effects.push(effect);
                    Ok(())
                },
            )?;
        }
        let actor = self
            .battle
            .characters
            .iter()
            .find(|character| {
                character.order.character == 45 && character.order.instance as u8 == 0
            })
            .map(|character| character.actor);
        if let Some(actor) = actor {
            let order = find_character(&self.battle.characters, actor)?.order;
            let next = BattleParameters::initialize(
                order,
                self.session_seed
                    .as_ref()
                    .and_then(|seed| seed.state.people.get(45)),
                tables.as_ref(),
            )?;
            let previous = self
                .battle
                .parameters
                .get_mut(&actor)
                .ok_or_else(|| error("person-form live parameters absent"))?;
            previous.equipment = next.equipment;
            previous.equipment_stats = next.equipment_stats;
            previous.ailment_evasion = next.ailment_evasion;
            previous.weapon_reach = next.weapon_reach;
            previous.weapon_class = next.weapon_class;
            previous.attack_element = next.attack_element;
            previous.defence_element = next.defence_element;
            previous.life[0x2c..0x4c].copy_from_slice(&encoded);
            for effect in equipment_effects {
                let (id, value, abort) = match effect {
                    crate::equipment::EquipmentEffect::Abort { id, parameter, .. } => {
                        (u32::from(id), parameter, true)
                    }
                    crate::equipment::EquipmentEffect::Execute { id, parameter, .. } => {
                        (u32::from(id), parameter, false)
                    }
                };
                if abort {
                    let output = self.battle_abort_special_effect(
                        actor,
                        id,
                        0xffff,
                        Some(value),
                        self.battle.plugins.get(&actor).is_some_and(|p| p.attached),
                    )?;
                    self.battle_apply_effect_output_with_random(output, Some(random))?;
                } else {
                    let subject = effect_subject(
                        &self.battle.characters,
                        &self.battle.parameters,
                        &self.battle.progression,
                        actor,
                    )?;
                    let output = self.battle.effects.execute_equipment(
                        EffectRequest {
                            id,
                            value,
                            executor: None,
                            target: subject.identity,
                            damage: 0,
                            aux: -1,
                            result_flags: [0; 2],
                        },
                        &subject,
                        frame,
                        random,
                    )?;
                    self.battle_apply_effect_output_with_random(output, Some(random))?;
                }
            }
            recalculate(
                &mut self.battle.characters,
                &mut self.battle.parameters,
                actor,
            )?;
            self.battle_publish_effect_parameters();
        } else {
            // The detached field owner's Execute shares Random and the forms.
            let mut host = self.field_effect_host(&mut *assets, Some(&mut *random));
            let seed = self
                .session_seed
                .as_mut()
                .ok_or_else(|| error("battle person-form has no persistent person owner"))?;
            let manager = self
                .special_effects
                .as_mut()
                .ok_or_else(|| error("person-form detached field effect owner absent"))?;
            for effect in equipment_effects {
                match effect {
                    crate::equipment::EquipmentEffect::Abort {
                        id,
                        character,
                        parameter,
                    } => manager.abort_equipment_effect(
                        &mut seed.state,
                        character,
                        u32::from(id),
                        parameter,
                    )?,
                    crate::equipment::EquipmentEffect::Execute {
                        id,
                        character,
                        parameter,
                    } => manager.execute_equipment_effect(
                        &mut seed.state,
                        character,
                        u32::from(id),
                        parameter,
                        &mut host,
                    )?,
                }
            }
        }
        Ok(())
    }
    pub(super) fn battle_progression_lifecycle_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        effect: &BattleEffect,
    ) -> io::Result<Option<BattleReply>> {
        use BattleEffect as E;
        let reply = match *effect {
            E::InitializeAcquisition => {
                let hero = self.battle_hero();
                let weapon = self
                    .battle
                    .characters
                    .iter()
                    .find(|character| {
                        character.order.character == hero && character.order.instance & 0xff == 0
                    })
                    .and_then(|character| self.battle.parameters.get(&character.actor))
                    .and_then(|parameters| parameters.equipment[0]);
                let tables = self.battle_effect_tables()?;
                let items = ItemParameters::parse(&tables.item_parameters, 1024)?;
                let class = weapon
                    .map(|item| {
                        items.record(u32::from(item)).map(|record| {
                            ((u16::from_le_bytes([record.bytes()[0x18], record.bytes()[0x19]])
                                >> 7)
                                & 15) as u8
                        })
                    })
                    .transpose()?;
                self.battle.acquisition.init_by_character(class);
                self.battle_refresh_participants()?;
                BattleReply::Done
            }
            E::MakeItemAttackParameters => {
                let tables = self.battle_effect_tables()?;
                self.battle.progression.item_attacks =
                    compile_battle_sets(tables.as_ref(), true, self.kh2_ether())?;
                BattleReply::Done
            }
            E::MakeTacticsAttackParameters => {
                let tables = self.battle_effect_tables()?;
                self.battle.progression.tactics_attacks =
                    compile_battle_sets(tables.as_ref(), false, None)?;
                BattleReply::Done
            }
            E::LiquidateAcquisition { result } => {
                let interpreter = interpreter
                    .as_mut()
                    .ok_or_else(|| error("reward liquidation has no interpreter owner"))?;
                BattleReply::Boolean(self.battle_liquidate(assets, interpreter, result)?)
            }
            E::ClearAilment { character, neglect } => {
                if let Some(actor) = self.battle.identity(character) {
                    let character = find_character(&self.battle.characters, actor)?;
                    let (q, writable) = (character.ailment, character.hp_writable);
                    // Base and shot parameters ignore both the neglect and the cure.
                    if writable && (neglect || ailment_permissions(q)?.cure_by_event) {
                        let interpreter = interpreter
                            .as_deref_mut()
                            .ok_or_else(|| error("ailment cleanup has no interpreter owner"))?;
                        if neglect {
                            self.battle_set_ailment_neglect(assets, actor, true)?;
                        }
                        self.battle_set_ailment(
                            assets,
                            actor,
                            0,
                            -1.0,
                            &mut BattleFormationRuntime::Full(interpreter),
                        )?;
                    }
                }
                BattleReply::Done
            }
            E::DeleteTactics(character) => {
                if let Some(actor) = self.battle.identity(character) {
                    self.battle_delete_tactics(actor, -1)?;
                }
                BattleReply::Done
            }
            E::StopStartingTactics(character) => {
                if let Some(actor) = self.battle.identity(character) {
                    find_character_mut(&mut self.battle.characters, actor)?
                        .action
                        .tactic = None;
                    let interpreter = interpreter
                        .as_deref_mut()
                        .ok_or_else(|| error("tactics cancellation has no interpreter owner"))?;
                    self.battle_progression_action_effect_with_scripts(
                        assets,
                        actor,
                        &crate::combat::action::ActionEffect::CancelTactics,
                        interpreter,
                    )?;
                    self.battle_flush_tactics_lines(assets, interpreter, actor)?;
                }
                BattleReply::Done
            }
            E::EndFormation(character) => {
                if let Some(actor) = self.battle.identity(character) {
                    let interpreter = interpreter
                        .as_deref_mut()
                        .ok_or_else(|| error("formation cleanup has no interpreter owner"))?;
                    self.battle_end_formation_with_scripts(assets, actor, false, interpreter)?;
                }
                BattleReply::Done
            }
            E::EndSuck(character) => {
                if let Some(actor) = self.battle.identity(character) {
                    self.battle_suck_end(
                        assets,
                        actor,
                        false,
                        &mut interpreter
                            .as_mut()
                            .ok_or_else(|| error("grab cleanup has no shared RNG"))?
                            .random,
                    )?;
                }
                BattleReply::Done
            }
            E::AbortFinishSpecialEffects(character) => {
                if let Some(actor) = self.battle.identity(character) {
                    let party = self.session_seed.as_ref().is_some_and(|s| {
                        s.state
                            .config
                            .party()
                            .iter()
                            .any(|id| u32::from(*id) == character.number)
                    });
                    let attached = self.battle.plugins.get(&actor).is_some_and(|p| p.attached);
                    let identity = self.battle_effect_identity(actor)?;
                    self.battle_stage_effect_revisions()?;
                    let output = self.battle.effects.battle_finish(identity, party, attached);
                    self.battle_apply_effect_output(assets, &output)?;
                }
                BattleReply::Done
            }
            E::RevivePersistentKnockedOutPersons => {
                let hero = self.battle_hero();
                let seed = self
                    .session_seed
                    .as_mut()
                    .ok_or_else(|| error("battle End personal data absent"))?;
                for number in 1..305 {
                    let number = if number == 1 { hero } else { number };
                    if let Some(person) = seed.state.people.get_mut(number)
                        && person.prefix()[0x54] == 10
                    {
                        let hp = i32::from_le_bytes([
                            person.prefix()[0],
                            person.prefix()[1],
                            person.prefix()[2],
                            person.prefix()[3],
                        ]);
                        if hp == 0 {
                            let max = i32::from_le_bytes([
                                person.prefix()[4],
                                person.prefix()[5],
                                person.prefix()[6],
                                person.prefix()[7],
                            ])
                            .wrapping_add(i32::from_le_bytes([
                                person.prefix()[8],
                                person.prefix()[9],
                                person.prefix()[10],
                                person.prefix()[11],
                            ]))
                            .max(0)
                            .min(i32::from_le_bytes([
                                person.prefix()[12],
                                person.prefix()[13],
                                person.prefix()[14],
                                person.prefix()[15],
                            ]));
                            person.prefix_mut()[..4].copy_from_slice(&max.min(1).to_le_bytes());
                        }
                        person.prefix_mut()[0x54] = 0;
                    }
                }
                BattleReply::Done
            }
            E::RollAmbushNegation => {
                // At party attach the searcher list is team 0 without the
                // order's not-attach bit; each member adds its signed
                // guard-back-attack revision, then one Random(100) is compared
                // unsigned-below the sum. The caller has already tested the
                // battle flags' ambush bit, so the draw is taken only for an
                // ambush.
                let mut rate = 0i32;
                for owner in &self.battle.effects.owners {
                    if self
                        .battle
                        .character(owner.identity.actor)
                        .is_some_and(|c| c.team == 0 && !c.order.flags.not_attached())
                    {
                        rate = rate.wrapping_add(i32::from(guard_back_attack_revision(
                            owner.elements.iter().map(|e| (e.id, e.value)),
                        )));
                    }
                }
                let random = &mut interpreter
                    .as_mut()
                    .ok_or_else(|| error("ambush has no shared RNG"))?
                    .random;
                BattleReply::Boolean(ambush_negated(random, rate))
            }
            _ => return Ok(None),
        };
        Ok(Some(reply))
    }
}
impl World {
    pub(super) fn battle_is_ailment_effective(
        &self,
        actor: ActorId,
        ailment: u8,
    ) -> io::Result<bool> {
        if ailment > 10 {
            return Err(error("ailment effectiveness query exceeds native table"));
        }
        Ok(self.battle.effects.contains(
            self.battle_effect_identity(actor)?,
            u32::from(ailment),
            0xfff,
        ))
    }
    pub(super) fn battle_set_ailment(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        ailment: u8,
        rate: f32,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<()> {
        if !find_character(&self.battle.characters, actor)?.hp_writable {
            return Ok(());
        }
        if ailment == 0 {
            return self.battle_cure_ailment_runtime(assets, actor, runtime);
        }
        if ailment == 10 {
            // The KO state keeps HP and makes its Death control at once.
            return self.battle_set_ko_ailment_runtime(assets, actor, runtime);
        }
        let subject = effect_subject(
            &self.battle.characters,
            &self.battle.parameters,
            &self.battle.progression,
            actor,
        )?;
        let output = self.battle.effects.execute_forced_ailment(
            &subject,
            ailment,
            rate,
            self.battle_effect_frame(false),
        )?;
        self.battle_apply_effect_output(assets, &output)
    }
    pub(super) fn battle_cure_hp(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        amount: u32,
        display: bool,
    ) -> io::Result<()> {
        let character = find_character_mut(&mut self.battle.characters, actor)?;
        if !character.hp_writable || !character.live() {
            return Ok(());
        }
        let amount = amount.min(9999);
        character.set_cure(amount, false);
        self.battle_publish_effect_parameters();
        if display {
            let output = EffectOutput {
                disposition: EffectDisposition::Applied,
                result_flags: [0; 2],
                commands: vec![EffectCommand::CureHp {
                    actor,
                    amount: amount as i32,
                }],
            };
            for command in &output.commands {
                if !self.battle_effect_presentation(assets, command)? {
                    return Err(error("HP cure has no native presentation owner"));
                }
            }
        }
        Ok(())
    }
    pub(super) fn battle_effect_frame(&self, during_setup: bool) -> EffectFrame {
        EffectFrame {
            battle_clock: self.battle.elapsed,
            world_clock: self.map.world_clock.current(),
            in_battle: self.battle.active(),
            battle_running: self
                .battle
                .runtime
                .as_ref()
                .is_some_and(|r| r.phase() == crate::combat::runtime::BattlePhase::BattleLoop),
            // The ailment effect's battle start derives its ailment control
            // flag from task 4's state, whatever path executed the element.
            // Attach 2's ailment (order ailment, ambush Confusion) runs in
            // AttachPartyStart/AttachEtcStart, so its onset is silent.
            during_setup: during_setup
                || self
                    .battle
                    .runtime
                    .as_ref()
                    .is_some_and(|r| r.phase().is_battle_setup_state()),
        }
    }
    fn battle_hero(&self) -> u32 {
        self.session_seed
            .as_ref()
            .map_or(u32::from(self.policy.current_character), |s| {
                u32::from(s.state.config.current_character())
            })
    }
    pub(super) fn battle_effect_tables(&self) -> io::Result<std::sync::Arc<BattleSourceTables>> {
        self.battle
            .tables
            .clone()
            .ok_or_else(|| error("battle effects have no prepared tables"))
    }
    pub(super) fn battle_apply_effect_output_with_random(
        &mut self,
        output: EffectOutput,
        random: Option<&mut EngineRandom>,
    ) -> io::Result<[u8; 2]> {
        self.battle_sync_effect_owner_order()?;
        self.battle_sync_shared_volty()?;
        let mut revision_stage = self.battle_stage_effect_revisions()?;
        let tables = self.battle_effect_tables()?;
        let table = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let frame = self.battle_effect_frame(false);
        let hero = self.battle_hero();
        let battle_lookup_ready = self.application.task_readiness(4) == 4;
        let personal_effects_owned = self
            .special_effects
            .as_ref()
            .is_some_and(|manager| manager.equipment_owned);
        let charge_per_mp = self.kh2_magic_data().map(|magic| magic.charge_per_mp);
        let mut host = BattleHitEffectHost {
            manager: &mut self.battle.effects,
            parameters: &mut self.battle.parameters,
            acquisition: &mut self.battle.acquisition,
            progression: &mut self.battle.progression,
            seed: &mut self.session_seed,
            frame,
            battle_lookup_ready,
            personal_effects_owned,
            hero,
            item_table: &table,
            revision_stage: &mut revision_stage,
            item_boost: None,
            charge_per_mp,
        };
        let flags = host.apply(output, &mut self.battle.characters, random)?;
        self.battle_commit_effect_revisions(&revision_stage)?;
        self.battle_commit_shared_volty()?;
        self.battle_publish_effect_parameters();
        Ok(flags)
    }
    pub(super) fn battle_apply_effect_output(
        &mut self,
        _assets: &mut dyn EventAssets,
        output: &EffectOutput,
    ) -> io::Result<()> {
        self.battle_apply_effect_output_with_random(output.clone(), None)?;
        Ok(())
    }
    pub(super) fn battle_publish_effect_parameters(&mut self) {
        for character in &self.battle.characters {
            if !self
                .battle
                .plugins
                .get(&character.actor)
                .is_some_and(|plugin| plugin.ids[3] == 0x401)
            {
                // Base400 has a zero virtual view; Shot402 borrows a captured
                // status object. Neither independently publishes personal life.
                continue;
            }
            if let Some(parameter) = self.battle.parameters.get_mut(&character.actor) {
                // A shot retains the creator's status; its portable snapshot
                // is never an independent writer to the personal data.
                // This also covers the interval before its first alias sync.
                let owns_status = self
                    .battle
                    .plugins
                    .get(&character.actor)
                    .is_none_or(|plugin| plugin.parameter_alias.is_none());
                let person = parameter
                    .persistent_person
                    .filter(|_| owns_status)
                    .and_then(|id| {
                        self.session_seed
                            .as_mut()?
                            .state
                            .people
                            .get_mut(u32::from(id))
                    });
                parameter.publish(
                    person,
                    character.hp,
                    character.owned_volty.value,
                    character.ailment,
                );
            }
        }
    }
    /// The other direction of [`Self::battle_publish_effect_parameters`]: a
    /// write to a party member's person record from outside the battle (the
    /// debug Character Parameter Editor). The standard parameter plugin of an
    /// instance-0 person holds that very life data and reads it on every call
    /// (max HP, the status values, Volty percent, the level), so the change
    /// shows at once. The recalculated cache (`status2`) and the equipment
    /// elements keep their values until those run again. `before` is the
    /// record before the write; only changed bytes are taken, so battle-only
    /// state (a challenge's pushed HP) is kept.
    #[cfg(feature = "step2-debug")]
    pub(crate) fn battle_reflect_person_life(&mut self, character: u32, before: &[u8; 0x84]) {
        if !self.battle.active() {
            return;
        }
        let Ok(person_id) = u16::try_from(character) else {
            return;
        };
        let Some(after) = self
            .session_seed
            .as_ref()
            .and_then(|seed| seed.state.people.get(character))
            .map(|person| *person.prefix())
        else {
            return;
        };
        let changed: Vec<usize> = (0..after.len())
            .filter(|&at| before[at] != after[at])
            .collect();
        if changed.is_empty() {
            return;
        }
        // The same owners battle_publish_effect_parameters writes from.
        let owners: Vec<ActorId> = self
            .battle
            .characters
            .iter()
            .filter(|character| {
                self.battle
                    .plugins
                    .get(&character.actor)
                    .is_some_and(|plugin| {
                        plugin.ids[3] == 0x401 && plugin.parameter_alias.is_none()
                    })
            })
            .filter(|character| {
                self.battle
                    .parameters
                    .get(&character.actor)
                    .is_some_and(|parameter| parameter.persistent_person == Some(person_id))
            })
            .map(|character| character.actor)
            .collect();
        for actor in owners {
            let Some(parameter) = self.battle.parameters.get_mut(&actor) else {
                continue;
            };
            for &at in &changed {
                if let Some(byte) = parameter.life.get_mut(at) {
                    *byte = after[at];
                }
            }
            parameter.core = CoreStats::from_base_bonus([0x14, 0x18, 0x1c, 0x20].map(|at| {
                [
                    i16::from_le_bytes([parameter.life[at], parameter.life[at + 1]]),
                    i16::from_le_bytes([parameter.life[at + 2], parameter.life[at + 3]]),
                ]
            }));
            let hp = parameter.hp();
            let hp_max = parameter.hp_max();
            let volty = parameter.volty().min(100);
            let damage_stats = parameter.damage_stats();
            for character in &mut self.battle.characters {
                if character.actor == actor {
                    if character.hp_writable {
                        character.hp_max = hp_max;
                        character.hp = hp.min(hp_max);
                    }
                    character.damage_stats = damage_stats;
                    character.owned_volty.value = volty;
                }
                if character.volty_enabled
                    && character.volty_reference.unwrap_or(character.actor) == actor
                {
                    character.volty.value = volty;
                }
            }
        }
    }
    pub(super) fn battle_execute_special_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        request: EffectRequest,
        random: &mut EngineRandom,
    ) -> io::Result<[u8; 2]> {
        self.battle_execute_special_effect_runtime(
            assets,
            request,
            &mut BattleFormationRuntime::Random(random),
        )
    }
    pub(super) fn battle_execute_special_effect_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        request: EffectRequest,
        interpreter: &mut Interpreter,
    ) -> io::Result<[u8; 2]> {
        self.battle_execute_special_effect_runtime(
            assets,
            request,
            &mut BattleFormationRuntime::Full(interpreter),
        )
    }
    pub(super) fn battle_execute_special_effect_runtime(
        &mut self,
        assets: &mut dyn EventAssets,
        request: EffectRequest,
        runtime: &mut BattleFormationRuntime<'_>,
    ) -> io::Result<[u8; 2]> {
        self.battle_sync_effect_attached();
        self.battle_stage_effect_revisions()?;
        let target = effect_subject(
            &self.battle.characters,
            &self.battle.parameters,
            &self.battle.progression,
            request.target.actor,
        )?;
        let mut owner = request.executor.map(|id| id.actor);
        while let Some(actor) = owner {
            let character = find_character(&self.battle.characters, actor)?;
            if character.order.character < 2000 {
                break;
            }
            owner = character.owner;
        }
        // Ailments and 0x5A read the executing character without the owner climb.
        let source = if matches!(request.id & 0xfff, 1..=9 | 0x5a) {
            request.executor.map(|id| id.actor)
        } else {
            owner
        };
        let source = source
            .map(|id| {
                effect_subject(
                    &self.battle.characters,
                    &self.battle.parameters,
                    &self.battle.progression,
                    id,
                )
            })
            .transpose()?;
        let output = self.battle.effects.execute(
            request,
            &target,
            source.as_ref(),
            self.battle_effect_frame(false),
            runtime.random(),
        )?;
        let flags = self.battle_apply_effect_output_with_random(output, Some(runtime.random()))?;
        self.battle_flush_effects_runtime(assets, runtime)?;
        Ok(flags)
    }
    pub(super) fn battle_character_battle_start_effects(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        random: &mut EngineRandom,
        during_setup: bool,
    ) -> io::Result<()> {
        self.battle_sync_effect_attached();
        if self.battle.progression.initialized.contains(&actor) {
            return Ok(());
        }
        let subject = effect_subject(
            &self.battle.characters,
            &self.battle.parameters,
            &self.battle.progression,
            actor,
        )?;
        self.battle_sync_effect_owner_order()?;
        self.battle_stage_effect_revisions()?;
        let frame = self.battle_effect_frame(during_setup);
        let tables = self.battle_effect_tables()?;
        let table = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let existing = self.battle.effects.owner(subject.identity).is_some();
        if existing {
            let output = self.battle.effects.battle_start(&subject, frame)?;
            self.battle_apply_effect_output_with_random(output, Some(random))?;
        } else {
            let field = self
                .special_effects
                .as_ref()
                .and_then(|manager| {
                    manager.for_character(subject.identity.character, subject.identity.instance)
                })
                .cloned();
            if let Some(field) = field {
                let output = self.battle.effects.import_field(&subject, &field, frame)?;
                let manager = self
                    .special_effects
                    .as_mut()
                    .ok_or_else(|| error("SE imported field manager disappeared"))?;
                let index = manager
                    .owners
                    .iter()
                    .position(|owner| {
                        owner.character == field.character
                            && (field.character < 305 || owner.variant == field.variant)
                    })
                    .ok_or_else(|| error("SE imported field owner disappeared"))?;
                manager.owners.remove(index);
                self.battle_apply_effect_output_with_random(output, Some(random))?;
            }
        }
        // A shared person owner can already exist for a different instance.
        // Only genuinely absent owners construct equipment/skill classes.
        if self.battle.effects.owner(subject.identity).is_none() {
            let parameter = self
                .battle
                .parameters
                .get(&actor)
                .ok_or_else(|| error("battle-start equipment parameter absent"))?;
            let equipment = parameter.equipment;
            for item in equipment.into_iter().flatten() {
                let record = table.record(u32::from(item))?;
                let id = u16::from_le_bytes([record.bytes()[6], record.bytes()[7]]);
                if id & 0xfff != 0 {
                    let value = u32::from_le_bytes([
                        record.bytes()[8],
                        record.bytes()[9],
                        record.bytes()[10],
                        record.bytes()[11],
                    ]);
                    let subject = effect_subject(
                        &self.battle.characters,
                        &self.battle.parameters,
                        &self.battle.progression,
                        actor,
                    )?;
                    let output = self.battle.effects.execute_equipment(
                        EffectRequest {
                            id: u32::from(id),
                            value,
                            executor: None,
                            target: subject.identity,
                            damage: 0,
                            aux: -1,
                            result_flags: [0; 2],
                        },
                        &subject,
                        frame,
                        random,
                    )?;
                    self.battle_apply_effect_output_with_random(output, Some(random))?;
                }
            }
            let parameter = self
                .battle
                .parameters
                .get(&actor)
                .ok_or_else(|| error("battle-start skill parameter absent"))?;
            if !parameter.is_enemy && subject.identity.instance as u8 == 0 {
                let row = parameter.life[0x58];
                let level = parameter.life[0x59];
                let subject = effect_subject(
                    &self.battle.characters,
                    &self.battle.parameters,
                    &self.battle.progression,
                    actor,
                )?;
                let output = self.battle.effects.execute_skill(
                    &subject,
                    row,
                    level,
                    &tables.skill_effects,
                    frame,
                    random,
                )?;
                self.battle_apply_effect_output_with_random(output, Some(random))?;
            }
        }
        self.battle.progression.initialized.insert(actor);
        self.battle_flush_effects(assets, random)
    }
    pub(super) fn battle_parameter_normal_item(
        &mut self,
        actor: ActorId,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        if self.battle.progression.normal_items.contains_key(&actor) {
            return Ok(());
        }
        let tables = self.battle_effect_tables()?;
        let parameter = self
            .battle
            .parameters
            .get(&actor)
            .ok_or_else(|| error("attached effect owner parameter absent"))?;
        let slots = if parameter.is_enemy {
            parameter.life[0x54..0x68]
                .as_chunks::<4>()
                .0
                .iter()
                .take_while(|row| u16::from_le_bytes([row[0], row[1]]) != 0)
                .map(|row| DropSlot {
                    item: u16::from_le_bytes([row[0], row[1]]),
                    count: row[2],
                    flags: row[3],
                })
                .collect::<Vec<_>>()
        } else {
            let inventory =
                crate::inventory::PersonalInventory::from_battle_bytes(&parameter.life)?;
            inventory
                .entries()
                .map(|e| DropSlot {
                    item: e.item(),
                    count: e.quantity(),
                    flags: e.flags(),
                })
                .collect::<Vec<_>>()
        };
        let table = ItemParameters::parse(&tables.item_parameters, 1024)?;
        let eligible = slots
            .iter()
            .filter(|row| row.flags & 6 != 0)
            .map(|row| Ok((row.item, !must_drop(row.item, &table)?)))
            .collect::<io::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(item, eligible)| eligible.then_some(item))
            .collect::<Vec<_>>();
        // The normal-item search (enemy or personal data): rows are walked in
        // storage order, kept when flags bits 1..2 are set and the item is
        // not must-drop, each with weight 1. No kept row returns 0 without a
        // draw; otherwise one Random(count) walks the weights, which with
        // unit weights is the row at that index.
        let normal_item = if eligible.is_empty() {
            0
        } else {
            eligible[random.draw_modulo(eligible.len() as u32) as usize]
        };
        self.battle
            .progression
            .normal_items
            .insert(actor, normal_item);
        Ok(())
    }
    /// Coneria's person-form run has its own flag 220 gate, without a task 4
    /// readiness exclusion. A still-live combat view uses the same prepared
    /// equipment owner while the Execute hook observes the current false 220.
    pub(super) fn run_global_person_form_equipment(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        if interpreter.flags.get(220) {
            return Ok(());
        }
        let Some(seed) = self.session_seed.as_ref() else {
            return Ok(());
        };
        if !seed.state.config.party().contains(&45) {
            return Ok(());
        }
        let Some(person) = seed.state.people.get(45) else {
            return Ok(());
        };
        let day =
            (0x13c680..0x3b5380).contains(&((self.map.world_clock.current() as u32) % 0x4f1a00));
        let (model, value) = if day { (1, 1) } else { (3, 2) };
        if person.armor_model() == model {
            return Ok(());
        }
        if self.application.task_readiness(4) == 4 || !self.battle.effects.owners.is_empty() {
            let mut frame = self.battle_effect_frame(false);
            frame.in_battle = false;
            self.battle_person_form_with_frame(assets, value, &mut interpreter.random, frame)?;
            self.battle_flush_effects_with_scripts(assets, interpreter)
        } else {
            // Personal/config is the portable cache of the same globals.
            // This Run has already read 220 from the live interpreter.
            if let Some(seed) = self.session_seed.as_mut() {
                seed.state.set_config_event_flag(220, false);
            }
            self.run_person_form_equipment(assets, &mut interpreter.random)
        }
    }

    /// The global level-2 effect task. The field and combat stores hold
    /// disjoint parts of the one list; the stored owner order keeps its creation order.
    pub(crate) fn battle_tick_effects(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        sync: f32,
    ) -> io::Result<()> {
        use crate::combat::effects::EffectRunList;
        if !sync.is_finite() || sync < 0.0 {
            return Err(invalid("SE task requires finite native sync"));
        }
        let combat_work = self
            .battle
            .effects
            .owners
            .iter()
            .any(|owner| !owner.elements.is_empty());
        let field_work = self.special_effects.as_ref().is_some_and(|manager| {
            manager.equipment_owned
                && manager
                    .owners
                    .iter()
                    .any(|owner| owner.elements.iter().any(|element| element.id != 0))
        });
        if !combat_work && !field_work {
            // No canonical owned Run callback needs application pause facts.
            // Query-only fixture lists must not gain an active manager here.
            let combat_cleanup = self.battle.effects.cleanup_finished();
            let field_cleanup = self.cleanup_field_equipment_effects();
            let ledger_cleanup = if self.battle.progression.effect_owner_order.is_empty() {
                Ok(())
            } else {
                self.battle_sync_effect_owner_order()
            };
            return combat_cleanup.and(field_cleanup).and(ledger_cleanup);
        }
        let paused = self
            .script_pause
            .pause_mask(self.native_pause_gate())
            .ok_or_else(|| error("SE task: pause state unknown"))?
            != 0;
        let halted = self
            .special_effects
            .as_ref()
            .is_some_and(|manager| manager.run_halt != 0);
        self.battle_sync_effect_owner_order()?;
        let result = (|| {
            if paused || halted {
                return Ok(());
            }
            // This existing field-only adapter uses the same saved-next walk.
            // Its context is exact here; it cannot omit a concurrent combat view.
            if self.battle.effects.owners.is_empty()
                && self.application.task_readiness(4) != 4
                && !interpreter.flags.get(220)
            {
                return self.run_field_equipment_effects_with_random(
                    &interpreter.flags,
                    assets,
                    &mut interpreter.random,
                );
            }
            self.battle_sync_effect_attached();
            let mut owners = EffectRunList::new(self.battle_effect_owner_order()?);
            while let Some((character, instance)) = owners.next() {
                let key = self
                    .battle
                    .effects
                    .owner_run_keys()
                    .into_iter()
                    .find(|key| {
                        key.character == character && (character < 305 || key.instance == instance)
                    });
                if let Some(key) = key {
                    self.battle_tick_effect_owner(assets, interpreter, key)?;
                } else {
                    self.run_remaining_field_effect_owner(
                        assets,
                        interpreter,
                        character,
                        instance,
                    )?;
                }
                self.battle_sync_effect_owner_order()?;
                owners.after_callback(self.battle_effect_owner_order()?);
            }
            Ok(())
        })();
        // The run performs this second pass even when paused or halted.
        let combat_cleanup = self.battle.effects.cleanup_finished();
        let field_cleanup = self.cleanup_field_equipment_effects();
        let ledger_cleanup = self.battle_sync_effect_owner_order();
        result
            .and(combat_cleanup)
            .and(field_cleanup)
            .and(ledger_cleanup)
    }

    fn battle_tick_effect_owner(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        key: crate::combat::effects::EffectOwnerKey,
    ) -> io::Result<()> {
        use crate::combat::effects::{EffectRunList, EffectRunSubject};
        let mut elements = EffectRunList::new(self.battle.effects.element_run_serials(key));
        while let Some(serial) = elements.next() {
            let kind = self
                .battle
                .effects
                .owners
                .iter()
                .find(|owner| {
                    owner.identity.character == key.character
                        && owner.identity.instance == key.instance
                })
                .and_then(|owner| {
                    owner
                        .elements
                        .iter()
                        .find(|element| element.serial == serial)
                })
                .map(|element| element.id);
            if kind == Some(0x2078) {
                if let Some(distance) =
                    self.effect_walking_distance(&interpreter.flags, key.character)?
                    && self.battle.effects.walking_hp_run(key, serial, distance)?
                {
                    self.effect_walking_hp_write(key.character)?;
                    self.battle.effects.walking_hp_finish_run(key, serial)?;
                }
            } else if kind == Some(0x2082) {
                // Coneria's run has an explicit config 220 gate. Normal task
                // teardown retires actors before clearing it.
                self.run_global_person_form_equipment(assets, interpreter)?;
            } else {
                self.battle_sync_parameter_aliases()?;
                self.battle_stage_effect_revisions()?;
                // Each virtual Run reads globals after the preceding full callback.
                let mut frame = self.battle_effect_frame(false);
                frame.in_battle = interpreter.flags.get(220);
                let actor = self.battle_effect_callback_actor(key.character, key.instance);
                let facts = actor
                    .map(|actor| {
                        let character = self
                            .battle
                            .character(actor)
                            .ok_or_else(|| error("SE Sieve returned absent battle actor"))?;
                        Ok::<_, io::Error>(EffectRunSubject {
                            identity: effect_identity(character),
                            attached: self.battle.progression.attached.contains(&actor),
                            revision: character.volty_enabled.then_some((
                                character.status_reference.unwrap_or(actor),
                                character.revisions,
                            )),
                            ailment: if character.hp_writable {
                                character.ailment
                            } else {
                                0
                            },
                            ailment_effective: self.battle_ailment_effective(actor),
                            struggle: self
                                .battle
                                .plugins
                                .get(&actor)
                                .map_or(0.0, |plugin| plugin.struggle),
                        })
                    })
                    .transpose()?;
                let output = self.battle.effects.tick_element(
                    key,
                    serial,
                    facts.as_ref(),
                    frame,
                    &mut interpreter.random,
                )?;
                self.battle_apply_timer_output(assets, interpreter, key.character, actor, output)?;
            }
            elements.after_callback(self.battle.effects.element_run_serials(key));
        }
        Ok(())
    }

    pub(super) fn battle_effect_callback_actor(
        &self,
        character: u32,
        instance: u32,
    ) -> Option<ActorId> {
        (self.application.task_readiness(4) == 4)
            .then(|| self.battle_action_parameter_character(character, instance))
            .flatten()
    }

    /// Flush every callback before the next list element. Tagged owner
    /// hooks resolve their first-created variant in the existing synchronous host.
    pub(super) fn battle_apply_timer_output(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
        character: u32,
        actor: Option<ActorId>,
        output: EffectOutput,
    ) -> io::Result<()> {
        for command in output.commands {
            if matches!(command, EffectCommand::OwnerCallback { .. }) {
                self.battle_apply_effect_output_with_random(
                    EffectOutput {
                        disposition: EffectDisposition::Applied,
                        result_flags: [0; 2],
                        commands: vec![command],
                    },
                    Some(&mut interpreter.random),
                )?;
                self.battle_flush_effects_with_scripts(assets, interpreter)?;
            } else if actor.is_some() {
                if let EffectCommand::SpoilHp { actor, amount } = command {
                    self.battle_spoil_hp_with_scripts(assets, actor, amount, interpreter)?;
                } else {
                    self.battle_apply_effect_output_with_random(
                        EffectOutput {
                            disposition: EffectDisposition::Applied,
                            result_flags: [0; 2],
                            commands: vec![command],
                        },
                        Some(&mut interpreter.random),
                    )?;
                    self.battle_flush_effects_with_scripts(assets, interpreter)?;
                }
            } else {
                self.battle_apply_null_timer_output(
                    character,
                    EffectOutput {
                        disposition: EffectDisposition::Applied,
                        result_flags: [0; 2],
                        commands: vec![command],
                    },
                )?;
            }
        }
        Ok(())
    }

    /// A null battle character suppresses virtual/presentation calls. Life
    /// data comes from the personal data only outside readiness 4; in battle
    /// it comes from the parameter plugin, and a missing actor yields null
    /// even for a personal number.
    fn battle_apply_null_timer_output(
        &mut self,
        character: u32,
        output: EffectOutput,
    ) -> io::Result<()> {
        for command in output.commands {
            match command {
                EffectCommand::BonusDelta { stat, amount, .. } => {
                    if self.application.task_readiness(4) == 4 {
                        continue;
                    }
                    // Match the field manager's check before writes:
                    // imported query-only effects cannot become personal writers.
                    if !self
                        .special_effects
                        .as_ref()
                        .is_some_and(|manager| manager.equipment_owned)
                    {
                        return Err(error(
                            "SE timer personal-life write requires the owned field manager",
                        ));
                    }
                    self.require_camp_use_write_access(
                        Some(character),
                        "SE timer personal-life writer",
                    )?;
                    if let Some(person) = self
                        .session_seed
                        .as_mut()
                        .and_then(|seed| seed.state.people.get_mut(character))
                    {
                        let at = match stat {
                            BonusStat::HpMax => 8,
                            BonusStat::Attack => 0x16,
                            BonusStat::Defence => 0x1a,
                            BonusStat::Avoidance => 0x1e,
                            BonusStat::Luck => 0x22,
                        };
                        if stat == BonusStat::HpMax {
                            let old = i32::from_le_bytes(
                                person.prefix()[at..at + 4]
                                    .try_into()
                                    .map_err(|_| invalid("SE life HP bonus lane absent"))?,
                            );
                            person.prefix_mut()[at..at + 4]
                                .copy_from_slice(&old.wrapping_add(amount).to_le_bytes());
                        } else {
                            let old = i16::from_le_bytes(
                                person.prefix()[at..at + 2]
                                    .try_into()
                                    .map_err(|_| invalid("SE life bonus lane absent"))?,
                            );
                            person.prefix_mut()[at..at + 2]
                                .copy_from_slice(&old.wrapping_add(amount as i16).to_le_bytes());
                        }
                        self.battle_mirror_personal_life_lane(
                            character,
                            at,
                            if stat == BonusStat::HpMax { 4 } else { 2 },
                        )?;
                    }
                }
                EffectCommand::FieldReference { flag, delta } => {
                    let seed = self
                        .session_seed
                        .as_mut()
                        .ok_or_else(|| error("SE field reference owner absent"))?;
                    let count = self
                        .battle
                        .progression
                        .field_references
                        .entry(flag)
                        .or_insert(i32::from(seed.state.flags.get(flag)));
                    *count = count.wrapping_add(delta);
                    seed.state.set_config_event_flag(flag, *count != 0);
                }
                // The move-speed-up finish needs no battle character.
                EffectCommand::HeroSpeedSetting { delta } => {
                    let seed = self
                        .session_seed
                        .as_mut()
                        .ok_or_else(|| error("SE hero speed owner absent"))?;
                    let current = seed.state.config.hero_speed_setting();
                    seed.state.set_hero_speed_setting(
                        (if current == 0 { 0x78 } else { current }).wrapping_add(delta),
                    );
                }
                EffectCommand::SetAilment { ailment: 0, .. } => {
                    // The ailment finish has a separate direct personal-data
                    // clear even when the battle character is null during
                    // ready 4. Its Myopia inverse still uses the life data.
                    if !self
                        .special_effects
                        .as_ref()
                        .is_some_and(|manager| manager.equipment_owned)
                    {
                        return Err(error(
                            "SE Finish personal-ailment write requires the owned field manager",
                        ));
                    }
                    self.require_camp_use_write_access(
                        Some(character),
                        "SE Finish personal-ailment writer",
                    )?;
                    if let Some(person) = self
                        .session_seed
                        .as_mut()
                        .and_then(|seed| seed.state.people.get_mut(character))
                    {
                        person.prefix_mut()[0x54] = 0;
                        self.battle_mirror_personal_life_lane(character, 0x54, 1)?;
                    }
                }
                EffectCommand::Revisions { .. }
                | EffectCommand::Recalculate { .. }
                | EffectCommand::BuffFinished { .. } => {}
                other => {
                    return Err(invalid(format!(
                        "NULL SE timer emitted a live-only operation: {other:?}"
                    )));
                }
            }
        }
        Ok(())
    }

    /// The standard action's damage spoil returns the damage's KO byte, then
    /// applies the genuine reaction. The base action and an already-dead
    /// parameter return zero.
    pub(super) fn battle_spoil_hp_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        actor: ActorId,
        amount: i32,
        interpreter: &mut Interpreter,
    ) -> io::Result<bool> {
        if !self
            .battle
            .plugins
            .get(&actor)
            .is_some_and(|plugin| plugin.ids[2] == 0x301)
            || !self
                .battle
                .character(actor)
                .is_some_and(BattleCharacter::live)
        {
            return Ok(false);
        }
        self.battle_apply_effect_output_with_random(
            EffectOutput {
                disposition: EffectDisposition::Applied,
                result_flags: [0; 2],
                commands: vec![EffectCommand::SpoilHp { actor, amount }],
            },
            Some(&mut interpreter.random),
        )?;
        let died = self
            .battle
            .character(actor)
            .is_some_and(|character| !character.live());
        self.battle_flush_effects_with_scripts(assets, interpreter)?;
        Ok(died)
    }

    /// D5 can construct a reborn actor synchronously, before returning to the
    /// calling script. This entry runs before its script data is borrowed.
    pub(super) fn battle_special_effect_command_with_interpreter(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &crate::commands::DecodedCommand,
        origin: RequestOrigin,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        if command.opcode != 0xd5 {
            return Err(error(
                "special-effect script owner received a different opcode",
            ));
        }
        let (defaults, locals) = interpreter
            .slot(origin.slot)
            .map(|slot| (slot.defaults.clone(), slot.values.clone()))
            .ok_or_else(|| error("battle D5 caller has no live script slot"))?;
        let id = command.word(0)?;
        let abort = command.argument & 0x80 != 0;
        let mut offset = 1;
        let mut resolve = |bit| -> io::Result<(u32, u32)> {
            let raw = if command.argument & bit != 0 {
                let raw = command.word(offset)?;
                offset += 1;
                raw
            } else {
                u32::from(defaults.character) | (u32::from(defaults.variant) << 16)
            };
            crate::abstraction::character(
                raw & 0xffff,
                (raw >> 16) & 255,
                &defaults,
                &locals,
                |number| self.resolve_inventory_character(number),
                |number| {
                    let pair = match number {
                        9950..=9952 => self
                            .equipment_reference(number, (defaults.character, defaults.variant))?,
                        9970..=9971 => self
                            .person_attachment_reference(number, defaults.character)
                            .ok_or_else(|| {
                                error("battle special-effect attachment reference unavailable")
                            })?,
                        _ => return Err(error("invalid battle external character reference")),
                    };
                    Ok((u32::from(pair.0), u32::from(pair.1)))
                },
            )
        };
        let executor = resolve(1)?;
        let target = resolve(2)?;
        if self.battle.managers_present {
            let selected = if abort { executor } else { target };
            let actor = self.battle.identity(BattleId {
                number: selected.0,
                instance: selected.1,
            });
            if abort {
                if let Some(actor) = actor {
                    let attached = self
                        .battle
                        .plugins
                        .get(&actor)
                        .is_some_and(|plugin| plugin.attached);
                    let output =
                        self.battle_abort_special_effect(actor, id, 0xffff, None, attached)?;
                    self.battle_apply_effect_output(assets, &output)?;
                    self.battle_flush_effects_with_scripts(assets, interpreter)?;
                }
            } else {
                let value = command.word(offset)?;
                if let Some(actor) = actor {
                    let target = effect_identity(find_character(&self.battle.characters, actor)?);
                    let executor = self
                        .battle
                        .identity(BattleId {
                            number: executor.0,
                            instance: executor.1,
                        })
                        .and_then(|actor| self.battle.character(actor))
                        .map(effect_identity);
                    self.battle_execute_special_effect_with_scripts(
                        assets,
                        EffectRequest {
                            id,
                            value,
                            executor,
                            target,
                            damage: 0,
                            aux: -1,
                            result_flags: [0; 2],
                        },
                        interpreter,
                    )?;
                } else if id & 0xfff == 0x7c {
                    self.battle
                        .progression
                        .pending_effects
                        .push(EffectCommand::Revive {
                            target: EffectActor {
                                actor: ActorId {
                                    index: u16::MAX,
                                    generation: 0,
                                },
                                character: selected.0,
                                instance: selected.1,
                            },
                        });
                    self.battle_flush_effects_with_scripts(assets, interpreter)?;
                }
            }
        }
        self.executed();
        Ok(())
    }
    pub(super) fn battle_special_effect_command(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &crate::commands::DecodedCommand,
        mut values: Option<&mut ScriptValueAccess<'_>>,
    ) -> io::Result<bool> {
        if command.opcode != 0xd5 {
            return Ok(false);
        }
        let id = command.word(0)?;
        let abort = command.argument & 0x80 != 0;
        let mut locals = crate::event_values::ScriptValues {
            local: [0; 10],
            mode: 0,
        };
        if let Some(values) = values.as_mut() {
            for (index, local) in locals.local.iter_mut().enumerate() {
                *local = values.get(1000 + index as i32)?;
            }
        }
        let defaults = crate::defaults::ScriptDefaults {
            status: 0,
            character: self.slot_defaults.0,
            variant: self.slot_defaults.1,
            object_name: [0; 16],
        };
        let mut offset = 1;
        let mut resolve = |bit| -> io::Result<(u32, u32)> {
            let raw = if command.argument & bit != 0 {
                let raw = command.word(offset)?;
                offset += 1;
                raw
            } else {
                u32::from(defaults.character) | (u32::from(defaults.variant) << 16)
            };
            crate::abstraction::character(
                raw & 0xffff,
                (raw >> 16) & 255,
                &defaults,
                &locals,
                |n| self.resolve_inventory_character(n),
                |number| {
                    let pair = match number {
                        9950..=9952 => self
                            .equipment_reference(number, (defaults.character, defaults.variant))?,
                        9970..=9971 => self
                            .person_attachment_reference(number, defaults.character)
                            .ok_or_else(|| {
                                error("battle special-effect attachment reference unavailable")
                            })?,
                        _ => return Err(error("invalid battle external character reference")),
                    };
                    Ok((u32::from(pair.0), u32::from(pair.1)))
                },
            )
        };
        let executor = resolve(1)?;
        let target = resolve(2)?;
        if !self.battle.managers_present {
            self.executed();
            return Ok(true);
        }
        let selected = if abort { executor } else { target };
        let actor = self.battle.identity(BattleId {
            number: selected.0,
            instance: selected.1,
        });
        if abort {
            if let Some(actor) = actor {
                let attached = find_character(&self.battle.characters, actor)?.attach_status >= 4;
                let output = self.battle_abort_special_effect(actor, id, 0xffff, None, attached)?;
                self.battle_apply_effect_output(assets, &output)?;
            }
        } else {
            let value = command.word(offset)?;
            let random = values
                .as_mut()
                .ok_or_else(|| error("battle D5 has no shared interpreter RNG"))?
                .shared_random();
            if let Some(actor) = actor {
                let target = effect_identity(find_character(&self.battle.characters, actor)?);
                let executor = self
                    .battle
                    .identity(BattleId {
                        number: executor.0,
                        instance: executor.1,
                    })
                    .and_then(|id| self.battle.character(id))
                    .map(effect_identity);
                self.battle_execute_special_effect(
                    assets,
                    EffectRequest {
                        id,
                        value,
                        executor,
                        target,
                        damage: 0,
                        aux: -1,
                        result_flags: [0; 2],
                    },
                    random,
                )?;
            } else if id & 0xfff == 0x7c {
                self.battle
                    .progression
                    .pending_effects
                    .push(EffectCommand::Revive {
                        target: EffectActor {
                            actor: ActorId {
                                index: u16::MAX,
                                generation: 0,
                            },
                            character: selected.0,
                            instance: selected.1,
                        },
                    });
                self.battle_flush_effects(assets, random)?;
            }
        }
        self.executed();
        Ok(true)
    }
}

/// The revision that takes `delta` back off.
fn negated(
    delta: crate::combat::effects::RewardRevisions,
) -> crate::combat::effects::RewardRevisions {
    crate::combat::effects::RewardRevisions {
        money: delta.money.wrapping_neg(),
        item: delta.item.wrapping_neg(),
        experience: delta.experience.wrapping_neg(),
    }
}

/// Item Boost: a healing item's cure at `percent` of its amount, rounded
/// up; a cure by share of maximum HP scales the share.
fn boost_item_cure(
    output: &mut crate::combat::effects::EffectOutput,
    effect: u32,
    value: u32,
    target: &crate::combat::effects::EffectSubject,
    percent: u32,
) {
    for command in &mut output.commands {
        if let EffectCommand::Kh2Mp { share, .. } = command {
            *share = share.saturating_mul(percent) / 100;
            continue;
        }
        if let EffectCommand::CureHp { amount, .. } = command {
            let boosted = match effect {
                0x16 => (i64::from(*amount) * i64::from(percent) + 99) / 100,
                0x17 | 0x5c => {
                    (i64::from(target.hp_max) * i64::from(value) * i64::from(percent) + 9999)
                        / 10000
                }
                _ => continue,
            };
            *amount = boosted.clamp(0, i64::from(i32::MAX)) as i32;
        }
    }
}
