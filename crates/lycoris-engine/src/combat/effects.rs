//! Owned USA special-effect state (step0_00 `ExecuteSpecialEffect_Main`, 0x2E02F0).
//!
//! Character HP, life-data bonuses, inventory and presentation are applied by
//! the battle owner in the order returned here. No wall-clock timers are used.

use crate::{actors::ActorId, rng::EngineRandom};
use std::{io, mem::size_of};

/// USA2E44E0 retains the first-created number/instance. Person numbers below
/// 0x131 share one owner across instances. The actor handle is a factual cache;
/// native callbacks resolve the retained number/instance anew, including NULL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EffectActor {
    pub actor: ActorId,
    pub character: u32,
    pub instance: u32,
}

impl EffectActor {
    /// Owner searches2E44E0/2DFDC0/2E4970 ignore instances only below305.
    /// This predicate must not normalize the first-created retained instance.
    pub fn same_native_owner(self, other: Self) -> bool {
        self.character == other.character
            && (self.character < 305 || self.instance == other.instance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    mod scheduling {
        use super::*;
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/unit/combat/effects_scheduling.rs"
        ));
    }
    fn operation(command: &EffectCommand) -> &EffectCommand {
        match command {
            EffectCommand::OwnerCallback { command, .. } => command,
            command => command,
        }
    }
    fn subject() -> EffectSubject {
        EffectSubject {
            identity: EffectActor {
                actor: ActorId {
                    index: 3,
                    generation: 2,
                },
                character: 1,
                instance: 0,
            },
            team: 0,
            attached: true,
            life_data_available: true,
            revision_owner: Some(ActorId {
                index: 3,
                generation: 2,
            }),
            hp: 100,
            hp_max: 200,
            level: 20,
            status2_luck: 0,
            status2_queer_resist: 0,
            ailment: 0,
            ailment_immune: false,
            ailment_evasion: [0; 11],
            formation_member: false,
            formation_member2: false,
            base_stats: [130, 110, 70, 80],
            last_attack_damage: 0,
            normal_item: 0,
            stolen_item: false,
            action_status: 1,
            revisions: EffectRevisions::default(),
        }
    }
    fn frame(clock: f32) -> EffectFrame {
        EffectFrame {
            battle_clock: clock,
            world_clock: 0,
            in_battle: true,
            battle_running: true,
            during_setup: false,
        }
    }
    fn request(id: u32, value: u32, subject: &EffectSubject) -> EffectRequest {
        EffectRequest {
            id,
            value,
            executor: None,
            target: subject.identity,
            damage: 0,
            aux: -1,
            result_flags: [0; 2],
        }
    }
    #[test]
    fn packed_lifetimes_use_signed_high_half_and_expire_at_native_boundary() {
        let s = subject();
        let mut manager = EffectManager::default();
        let mut random = EngineRandom::from_seed(5);
        assert_eq!(lifespan_end(0xffff_0001, true, frame(12.0)), f32::MAX);
        assert_eq!(lifespan_end(0x003c_001e, true, frame(12.0)), 72.0);
        let applied = manager
            .execute(
                request(0xd01b, 0x003c_001e, &s),
                &s,
                None,
                frame(12.0),
                &mut random,
            )
            .unwrap();
        assert!(applied.commands.contains(&EffectCommand::BonusDelta {
            actor: s.identity.actor,
            stat: BonusStat::Attack,
            amount: 39
        }));
        let tick = [EffectTickSubject {
            subject: s,
            struggle: 0.0,
            ailment_effective: true,
        }];
        let warning = manager.tick(&tick, frame(71.0), 1.0, &mut random).unwrap();
        assert_eq!(
            warning.commands,
            [EffectCommand::BuffBlink {
                actor: s.identity.actor,
                id: 0xd01b
            }]
        );
        assert!(manager.contains(s.identity, 0xd01b, 0xffff));
        assert!(
            manager
                .tick(&tick, frame(71.0), 0.0, &mut random)
                .unwrap()
                .commands
                .is_empty()
        );
        let expired = manager.tick(&tick, frame(72.0), 1.0, &mut random).unwrap();
        assert!(
            expired
                .commands
                .iter()
                .map(operation)
                .any(|command| *command
                    == EffectCommand::BonusDelta {
                        actor: s.identity.actor,
                        stat: BonusStat::Attack,
                        amount: -39
                    })
        );
        assert!(!manager.contains(s.identity, 0xd01b, 0xffff));
    }
    #[test]
    fn equipment_markers_import_without_inflicting_their_ailment() {
        let s = subject();
        let mut manager = EffectManager::default();
        let field = crate::world::special_effects::CharacterEffects {
            character: 1,
            variant: 0,
            elements: vec![
                crate::world::special_effects::SpecialEffectElement {
                    id: 0x5006,
                    value: 1.0f32.to_bits(),
                    runtime: [0; 2],
                },
                crate::world::special_effects::SpecialEffectElement {
                    id: 0x5014,
                    value: 10,
                    runtime: [0; 2],
                },
            ],
        };
        let output = manager.import_field(&s, &field, frame(0.0)).unwrap();
        assert!(
            !output
                .commands
                .iter()
                .any(|command| matches!(command, EffectCommand::SetAilment { .. }))
        );
        assert_eq!(
            manager.attack_effects(s.identity, 16).unwrap(),
            [(6, 1.0f32.to_bits()), (0x14, 10)]
        );
        assert!(manager.attack_effects(s.identity, 1).is_err());
    }
    #[test]
    fn negative_guard_is_unsigned_and_consumes_only_the_guard_draw() {
        let mut s = subject();
        s.revisions.ailment_guard[6] = -1;
        let mut random = EngineRandom::from_seed(10);
        let mut expected = random.clone();
        expected.draw_modulo(100);
        assert!(!check_ailment(None, &s, 6, 1000.0, false, &mut random).unwrap());
        assert_eq!(random, expected);
        assert_eq!(EffectRevisions::default().futile_attack, -1);
    }
    #[test]
    fn steal_rate_is_the_parameter_float_word() {
        let target = subject();
        let mut owner = subject();
        owner.identity.actor.index = 4;
        let mut manager = EffectManager::default();
        let mut random = EngineRandom::from_seed(10);
        let mut expected = random.clone();
        expected.draw_modulo(100);
        let roll = expected.draw_modulo(90) as i32;
        let output = manager
            .execute(
                request(0x1015, 9.0f32.to_bits(), &target),
                &target,
                Some(&owner),
                frame(0.0),
                &mut random,
            )
            .unwrap();
        assert_eq!(random, expected);
        assert_eq!(
            output
                .commands
                .iter()
                .any(|c| matches!(c, EffectCommand::Steal { .. })),
            90 + roll >= 100
        );
    }
    #[test]
    fn cure_requests_keep_unsigned_amounts_before_the_native_9999_cap() {
        let s = subject();
        let output = EffectManager::default()
            .execute(
                request(0x16, u32::MAX, &s),
                &s,
                None,
                frame(0.0),
                &mut EngineRandom::from_seed(11),
            )
            .unwrap();
        assert_eq!(output.result_flags[0] & 1, 1);
        assert_eq!(
            output.commands,
            [EffectCommand::CureHp {
                actor: s.identity.actor,
                amount: -1,
            }]
        );
    }
    #[test]
    fn null_life_data_keeps_the_signed_percent_parameter_for_a_later_finish() {
        let mut s = subject();
        s.life_data_available = false;
        let mut manager = EffectManager::default();
        manager
            .execute(
                request(0xd01b, (60 << 16) | 30, &s),
                &s,
                None,
                frame(0.0),
                &mut EngineRandom::from_seed(12),
            )
            .unwrap();
        let element = &manager.owner(s.identity).unwrap().elements[0];
        assert!(matches!(
            element.runtime,
            EffectRuntime::ParamUp { amount: 30, .. }
        ));
        let finished = manager.abort(s.identity, 0xd01b, 0xffff, None, true);
        assert!(
            finished
                .commands
                .iter()
                .map(operation)
                .any(|command| *command
                    == EffectCommand::BonusDelta {
                        actor: s.identity.actor,
                        stat: BonusStat::Attack,
                        amount: -30,
                    })
        );
    }
    #[test]
    fn simultaneous_alias_expirations_write_one_shared_revision_block_in_native_order() {
        let mut first = subject();
        let mut second = first;
        second.identity.actor.index = 4;
        second.identity.character = 2;
        let mut manager = EffectManager::default();
        let mut random = EngineRandom::from_seed(13);
        manager
            .execute(
                request(0xd039, (60 << 16) | 10, &first),
                &first,
                None,
                frame(0.0),
                &mut random,
            )
            .unwrap();
        second.revisions = manager.owner(first.identity).unwrap().revisions;
        manager
            .execute(
                request(0xd039, (60 << 16) | 7, &second),
                &second,
                None,
                frame(0.0),
                &mut random,
            )
            .unwrap();
        first.revisions = manager.owner(first.identity).unwrap().revisions;
        second.revisions = first.revisions;
        assert_eq!(first.revisions.move_speed, 17);
        let tick = [first, second].map(|subject| EffectTickSubject {
            subject,
            struggle: 0.0,
            ailment_effective: true,
        });
        let output = manager.tick(&tick, frame(60.0), 1.0, &mut random).unwrap();
        let values = output
            .commands
            .iter()
            .filter_map(|command| match operation(command) {
                EffectCommand::Revisions { revisions, .. } => Some(revisions.move_speed),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(values, [7, 0]);
        // The exact shared writes [7,0] above survive in the callback output;
        // native deferred cleanup now retires both genuinely empty SE owners.
        assert!(manager.owner(first.identity).is_none());
        assert!(manager.owner(second.identity).is_none());
        let before = random.clone();
        let again = manager.tick(&tick, frame(61.0), 1.0, &mut random).unwrap();
        assert!(
            again.commands.is_empty(),
            "retired owners cannot repeat either inverse"
        );
        assert_eq!(random, before);
    }
    #[test]
    fn regeneration_deadline_is_strict_and_pills_tick_on_first_run() {
        let s = subject();
        let mut manager = EffectManager::default();
        let mut random = EngineRandom::from_seed(10);
        manager
            .execute(request(0x2037, 7, &s), &s, None, frame(0.0), &mut random)
            .unwrap();
        manager
            .execute(request(0x9038, 120, &s), &s, None, frame(0.0), &mut random)
            .unwrap();
        let tick = [EffectTickSubject {
            subject: s,
            struggle: 0.0,
            ailment_effective: true,
        }];
        let first = manager.tick(&tick, frame(0.0), 1.0, &mut random).unwrap();
        assert_eq!(
            first
                .commands
                .iter()
                .filter(|command| matches!(command, EffectCommand::CureHp { .. }))
                .count(),
            1
        );
        let exact = manager.tick(&tick, frame(60.0), 1.0, &mut random).unwrap();
        assert!(!exact.commands.contains(&EffectCommand::CureHp {
            actor: s.identity.actor,
            amount: 7
        }));
        let later = manager.tick(&tick, frame(61.0), 1.0, &mut random).unwrap();
        assert!(later.commands.contains(&EffectCommand::CureHp {
            actor: s.identity.actor,
            amount: 7
        }));
    }
    #[test]
    fn finish_retains_only_party_equipment_skills_and_ailments() {
        let s = subject();
        let mut manager = EffectManager::default();
        let mut random = EngineRandom::from_seed(3);
        for (id, value) in [
            (0x2049, 100),
            (0xc06f, 12),
            (0x0006, (-2.0f32).to_bits()),
            (0xd039, 50),
        ] {
            manager
                .execute(request(id, value, &s), &s, None, frame(0.0), &mut random)
                .unwrap();
        }
        manager.battle_finish(s.identity, true, true);
        let ids: Vec<_> = manager
            .owner(s.identity)
            .unwrap()
            .elements
            .iter()
            .map(|element| element.id)
            .collect();
        assert_eq!(ids, [0x2049, 0xc06f, 0x0006]);
        manager.abort_group(s.identity, 0xc, true);
        assert!(manager.contains(s.identity, 0x2049, 0xffff));
        assert!(!manager.contains(s.identity, 0xc06f, 0xffff));
        manager.battle_finish(s.identity, false, true);
        assert!(manager.owner(s.identity).unwrap().elements.is_empty());
    }
    #[test]
    fn usa_owner_search_below305_keeps_first_variant_for_query_abort_and_btlstart() {
        let mut first = subject();
        first.identity.character = 304;
        first.identity.instance = 7;
        let mut second = first;
        second.identity.actor.index = 9;
        second.identity.instance = 0;
        let mut manager = EffectManager::default();
        let mut random = EngineRandom::from_seed(31);
        manager
            .execute_equipment(request(0x5001, 11, &first), &first, frame(0.0), &mut random)
            .unwrap();
        let applied = manager
            .execute(
                request(0xd01b, (60 << 16) | 30, &second),
                &second,
                None,
                frame(0.0),
                &mut random,
            )
            .unwrap();
        assert_eq!(manager.owners.len(), 1);
        assert_eq!(
            manager.owner(second.identity).unwrap().identity,
            first.identity
        );
        assert_eq!(
            manager.attack_effects(second.identity, 16).unwrap(),
            [(0x0001, 11)]
        );
        assert!(applied.commands.iter().any(|command| matches!(command,
            EffectCommand::BonusDelta { actor, stat: BonusStat::Attack, amount: 39 }
                if *actor == second.identity.actor)));
        assert!(applied.commands.iter().any(|command| matches!(command,
            EffectCommand::OwnerCallback { identity, command }
                if *identity == first.identity && matches!(command.as_ref(), EffectCommand::BuffStarted { .. }))));
        let finished = manager.abort(second.identity, 0xd01b, 0xffff, None, true);
        assert!(!manager.contains(first.identity, 0xd01b, 0xffff));
        assert!(finished.commands.iter().any(|command| matches!(command,
            EffectCommand::OwnerCallback { identity, command }
                if *identity == first.identity && matches!(command.as_ref(),
                    EffectCommand::BonusDelta { actor, amount: -39, .. } if *actor == first.identity.actor))));
    }

    #[test]
    fn usa_owner_search_at305_retains_distinct_instances_but_rebinds_same_native_key() {
        let mut first = subject();
        first.identity.character = 305;
        first.identity.instance = 7;
        let mut second = first;
        second.identity.actor.index = 9;
        second.identity.instance = 0;
        let mut manager = EffectManager::default();
        let mut random = EngineRandom::from_seed(32);
        manager
            .execute_equipment(request(0x5001, 11, &first), &first, frame(0.0), &mut random)
            .unwrap();
        manager
            .execute_equipment(
                request(0x5001, 22, &second),
                &second,
                frame(0.0),
                &mut random,
            )
            .unwrap();
        assert_eq!(manager.owners.len(), 2);
        assert_eq!(
            manager.attack_effects(first.identity, 16).unwrap(),
            [(0x0001, 11)]
        );
        assert_eq!(
            manager.attack_effects(second.identity, 16).unwrap(),
            [(0x0001, 22)]
        );
        let mut replacement = first;
        replacement.identity.actor.generation += 1;
        manager
            .execute_equipment(
                request(0x5002, 33, &replacement),
                &replacement,
                frame(0.0),
                &mut random,
            )
            .unwrap();
        assert_eq!(
            manager.owners.len(),
            2,
            "replacement of a factual actor handle is not owner creation"
        );
        assert_eq!(
            manager
                .owner(replacement.identity)
                .unwrap()
                .identity
                .instance,
            7
        );
        assert!(manager.contains(replacement.identity, 0x5002, 0xffff));
        assert!(!manager.contains(second.identity, 0x5002, 0xffff));
    }

    #[test]
    fn usa_field_transfer_reentry_uses_latest_canonical_elements_and_first_created_variant() {
        use crate::world::special_effects::{CharacterEffects, SpecialEffectElement};
        let mut live = subject();
        live.identity.character = 33;
        let mut field = CharacterEffects {
            character: 33,
            variant: 7,
            elements: vec![SpecialEffectElement {
                id: 0x2023,
                value: 10,
                runtime: [13, 1],
            }],
        };
        let mut manager = EffectManager::default();
        manager.import_field(&live, &field, frame(0.0)).unwrap();
        assert_eq!(manager.owner(live.identity).unwrap().identity.instance, 7);
        field = manager.export_field(live.identity).unwrap();
        assert_eq!(
            manager.take_owner(live.identity).unwrap().identity.instance,
            7
        );
        assert!(manager.owner(live.identity).is_none());
        // An actual field equipment replacement and day/night transition occur
        // while no combat view exists. Reentry must never revive the old copy.
        field.elements[0].runtime[1] = 0;
        field.elements.push(SpecialEffectElement {
            id: 0x5006,
            value: 19,
            runtime: [0, 0],
        });
        live.identity.actor.generation += 1;
        manager.import_field(&live, &field, frame(100.0)).unwrap();
        assert_eq!(
            manager.attack_effects(live.identity, 16).unwrap(),
            [(6, 19)]
        );
        let exported = manager.export_field(live.identity).unwrap();
        assert_eq!(exported, field);
        assert_eq!(exported.variant, 7);
        assert_eq!(manager.clone(), manager);
    }

    #[test]
    fn usa_queer_init_and_btlstart_use_current_request_and_retained_owner_separately() {
        let mut first = subject();
        first.identity.instance = 7;
        let mut second = first;
        second.identity.actor.index = 9;
        second.identity.instance = 0;
        let mut manager = EffectManager::default();
        let mut random = EngineRandom::from_seed(33);
        manager
            .execute_equipment(request(0x5001, 11, &first), &first, frame(0.0), &mut random)
            .unwrap();
        let output = manager
            .execute_forced_ailment(&second, 6, -2.0, frame(0.0))
            .unwrap();
        assert!(output.commands.iter().any(|command| matches!(command,
            EffectCommand::SetAilmentParameter { actor, ailment: 6 } if *actor == second.identity.actor)));
        assert!(output.commands.iter().any(|command| matches!(command,
            EffectCommand::OwnerCallback { identity, command }
                if *identity == first.identity && matches!(command.as_ref(),
                    EffectCommand::StartAilmentControl { actor, ailment: 6, .. } if *actor == first.identity.actor))));
    }
    #[test]
    fn usa_imported_first_variant_revision_binding_never_uses_importer_handle() {
        use crate::world::special_effects::{CharacterEffects, SpecialEffectElement};
        let mut importer = subject();
        importer.identity.character = 33;
        importer.identity.instance = 1;
        let field = CharacterEffects {
            character: 33,
            variant: 7,
            elements: vec![SpecialEffectElement {
                id: 0x2026,
                value: 25,
                runtime: [3, 25],
            }],
        };
        let mut manager = EffectManager::default();
        manager.import_field(&importer, &field, frame(0.0)).unwrap();
        assert_eq!(
            manager.owner(importer.identity).unwrap().identity.instance,
            7
        );
        assert_eq!(
            manager.owner(importer.identity).unwrap().revision_owner,
            None
        );
        let mut later_revision = EffectRevisions::default();
        later_revision.move_speed = 77;
        manager.set_revision_reference(
            importer.identity,
            Some(importer.identity.actor),
            later_revision,
        );
        assert_eq!(
            manager.owner(importer.identity).unwrap().revision_owner,
            None,
            "same cached handle is not retained first-variant GetBtlChr"
        );
        assert_eq!(
            manager.owner(importer.identity).unwrap().revisions,
            EffectRevisions::default()
        );
        let mut first = importer.identity;
        first.instance = 7;
        first.actor.generation += 1;
        manager.set_revision_reference(first, Some(first.actor), later_revision);
        let owner = manager.owner(first).unwrap();
        assert_eq!(
            owner.identity, first,
            "exact retained variant can bind its new live handle"
        );
        assert_eq!(owner.revision_owner, Some(first.actor));
        assert_eq!(owner.revisions, later_revision);
    }
    #[test]
    fn usa_second_lowperson_attachment_repeats_additive_btlstart_then_finishes_once() {
        for (id, value) in [(0x2026, 7), (0x2039, 20)] {
            let first = subject();
            let mut second = first;
            second.identity.actor.index = 9;
            second.identity.instance = 1;
            second.revision_owner = Some(second.identity.actor);
            let mut manager = EffectManager::default();
            let mut random = EngineRandom::from_seed(47);
            let rng = random.state();
            manager
                .execute(
                    request(id, value, &first),
                    &first,
                    None,
                    frame(0.0),
                    &mut random,
                )
                .unwrap();
            let lane = |r: EffectRevisions| {
                if id == 0x2026 {
                    r.elemental_alleviation[3]
                } else {
                    r.move_speed
                }
            };
            assert_eq!(
                lane(manager.owner(first.identity).unwrap().revisions),
                value as i16
            );
            let output = manager.battle_start(&second, frame(1.0)).unwrap();
            assert_eq!(manager.owners.len(), 1);
            assert_eq!(
                manager.owner(second.identity).unwrap().identity,
                first.identity
            );
            assert_eq!(
                lane(manager.owner(first.identity).unwrap().revisions),
                (value * 2) as i16,
                "USA per-actor attachment repeats the first owner's additive BtlStart"
            );
            assert!(output.commands.iter().any(|command| matches!(command,
                EffectCommand::OwnerCallback { identity, command }
                if *identity == first.identity && matches!(command.as_ref(),
                    EffectCommand::Revisions { revisions, .. } if lane(*revisions) == (value * 2) as i16))));
            let output = manager.abort(second.identity, id, 0xffff, None, true);
            assert_eq!(
                lane(manager.owner(first.identity).unwrap().revisions),
                value as i16,
                "one element receives one native inverse on Finish, even after two attachments"
            );
            assert_eq!(
                output
                    .commands
                    .iter()
                    .filter(|command| matches!(command,
                EffectCommand::OwnerCallback { command, .. }
                if matches!(command.as_ref(), EffectCommand::Revisions { .. })))
                    .count(),
                1
            );
            assert_eq!(random.state(), rng);
        }
    }
}

/// The retail `CBtlChrSeRevision` fields, with their native storage widths.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EffectRevisions {
    pub elemental_alleviation: [i16; 5],
    pub move_speed: i16,
    pub short_time_magic: i16,
    pub short_time_miracle: i16,
    pub volty_up: i16,
    pub shove_up: f32,
    pub skill_up: [u8; 4],
    pub stand_hp_one: i16,
    pub copy_status: i16,
    pub disable_steal: i16,
    pub disable_guard_break: i16,
    pub disable_hit_back: i16,
    pub guard_damage_zero: i16,
    pub move_speed_down: u8,
    pub futile_attack: i16,
    /// Index 0 is unused; q 1..9 occupies +0x2A+2q.
    pub ailment_guard: [i16; 10],
    pub intensify_link: [i16; 4],
    pub intensify_link_max: i16,
    pub volty_damage_bonus: i16,
    pub critical_bonus: i16,
    pub save_volty: i16,
    pub guard_back_attack: i16,
    pub steal_hp: i16,
    pub steal_up: f32,
}

impl Default for EffectRevisions {
    fn default() -> Self {
        Self {
            elemental_alleviation: [0; 5],
            move_speed: 0,
            short_time_magic: 0,
            short_time_miracle: 0,
            volty_up: 0,
            shove_up: 0.0,
            skill_up: [0; 4],
            stand_hp_one: 0,
            copy_status: 0,
            disable_steal: 0,
            disable_guard_break: 0,
            disable_hit_back: 0,
            guard_damage_zero: 0,
            move_speed_down: 0,
            futile_attack: -1,
            ailment_guard: [0; 10],
            intensify_link: [-1; 4],
            intensify_link_max: 0,
            volty_damage_bonus: 0,
            critical_bonus: 0,
            save_volty: 0,
            guard_back_attack: 0,
            steal_hp: 0,
            steal_up: 0.0,
        }
    }
}

impl EffectRevisions {
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for v in self.elemental_alleviation {
            fold(v as u16 as u32);
        }
        for v in [
            self.move_speed,
            self.short_time_magic,
            self.short_time_miracle,
            self.volty_up,
            self.stand_hp_one,
            self.copy_status,
            self.disable_steal,
            self.disable_guard_break,
            self.disable_hit_back,
            self.guard_damage_zero,
            self.futile_attack,
            self.intensify_link_max,
            self.volty_damage_bonus,
            self.critical_bonus,
            self.save_volty,
            self.guard_back_attack,
            self.steal_hp,
        ] {
            fold(v as u16 as u32);
        }
        fold(self.shove_up.to_bits());
        for v in self.skill_up {
            fold(u32::from(v));
        }
        fold(u32::from(self.move_speed_down));
        for v in self.ailment_guard {
            fold(v as u16 as u32);
        }
        for v in self.intensify_link {
            fold(v as u16 as u32);
        }
        fold(self.steal_up.to_bits());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BonusStat {
    HpMax,
    Attack,
    Defence,
    Avoidance,
    Luck,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RewardRevisions {
    pub money: i32,
    pub item: i32,
    pub experience: i32,
}

/// Facts from the actor immediately before execution; callers must apply an
/// output before making the next hit request because heals and ailments are
/// observed by the remainder of that same native hit.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EffectSubject {
    pub identity: EffectActor,
    pub team: u8,
    pub attached: bool,
    /// Param.GetLifeDataDirect is NULL for Base400/Shot402, even though Shot
    /// stat getters borrow a separate retained status.
    pub life_data_available: bool,
    /// Standard own +8C or Shot's captured +1C. Base's freshly reset revision
    /// dummy has no persistent owner.
    pub revision_owner: Option<ActorId>,
    pub hp: i32,
    pub hp_max: i32,
    pub level: u8,
    pub status2_luck: u8,
    pub status2_queer_resist: u8,
    pub ailment: u8,
    pub ailment_immune: bool,
    pub ailment_evasion: [u8; 11],
    pub formation_member: bool,
    /// `IsFormationMember2`, which also covers members in the start sequence.
    pub formation_member2: bool,
    pub base_stats: [i16; 4],
    pub last_attack_damage: i32,
    pub normal_item: u16,
    pub stolen_item: bool,
    pub action_status: u8,
    pub revisions: EffectRevisions,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EffectFrame {
    pub battle_clock: f32,
    pub world_clock: i32,
    pub in_battle: bool,
    pub battle_running: bool,
    pub during_setup: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EffectRequest {
    pub id: u32,
    pub value: u32,
    pub executor: Option<EffectActor>,
    pub target: EffectActor,
    pub damage: i32,
    pub aux: i32,
    /// Native result bytes, accumulated across the hit's SE queue.
    pub result_flags: [u8; 2],
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum EffectCommand {
    /// BtlStart/Finish/GetLifeData(NULL) uses the first-created owner identity.
    /// InitEffect commands remain ordinary current-request commands.
    OwnerCallback {
        identity: EffectActor,
        command: Box<EffectCommand>,
    },
    BonusDelta {
        actor: ActorId,
        stat: BonusStat,
        amount: i32,
    },
    Recalculate {
        actor: ActorId,
    },
    Revisions {
        actor: ActorId,
        revisions: EffectRevisions,
    },
    RewardRevisionDelta(RewardRevisions),
    CureHp {
        actor: ActorId,
        amount: i32,
    },
    SpoilHp {
        actor: ActorId,
        amount: i32,
    },
    /// Feedback from an actual ParamStandard::SetDamage call, consumed after
    /// the staged HP write and before its Action reaction (USA3AF35C..414).
    DamageFeedback {
        actor: ActorId,
        died: bool,
        low_hp: bool,
    },
    AddVolty {
        actor: ActorId,
        amount: f32,
    },
    SetAilmentParameter {
        actor: ActorId,
        ailment: u8,
    },
    StartAilmentControl {
        actor: ActorId,
        ailment: u8,
        during_setup: bool,
    },
    SetAilment {
        actor: ActorId,
        ailment: u8,
        during_setup: bool,
    },
    StruggleFeedback {
        actor: ActorId,
    },
    FireJump {
        actor: ActorId,
    },
    QueueSuddenDeath {
        attacker: ActorId,
        target: ActorId,
        rate: i32,
    },
    /// The world performs the inventory transaction and marks the enemy only
    /// on success. The result bit 4 is committed after this transaction.
    Steal {
        owner: EffectActor,
        target: EffectActor,
    },
    SuckStart {
        executor: ActorId,
        target: ActorId,
    },
    GiveItem {
        target: EffectActor,
        item: u32,
    },
    ClearTargeters {
        target: ActorId,
    },
    Escape {
        target: ActorId,
    },
    Analyze {
        target: EffectActor,
    },
    /// Resolve the retained battle order, prohibit the controlled hero, then
    /// spawn the normal rebirth process (0x20 HpMax), not an immediate heal.
    Revive {
        target: EffectActor,
    },
    FieldReference {
        flag: u32,
        delta: i32,
    },
    /// MoveSpeedUp Init2E84B0..2E8508 / Finish2E8600..2E8654: literal
    /// character1 adds `delta` to cfg+4E0, reading a stored 0 as 0x78.
    HeroSpeedSetting {
        delta: i32,
    },
    PersonForm {
        target: EffectActor,
        form: u32,
    },
    BuffStarted {
        actor: ActorId,
        id: u32,
        end_time: f32,
    },
    BuffBlink {
        actor: ActorId,
        id: u32,
    },
    BuffFinished {
        actor: ActorId,
        id: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EffectDisposition {
    Applied,
    NoChange,
    RejectedNative,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EffectOutput {
    pub disposition: EffectDisposition,
    pub result_flags: [u8; 2],
    pub commands: Vec<EffectCommand>,
}

impl EffectOutput {
    fn new(flags: [u8; 2]) -> Self {
        Self {
            disposition: EffectDisposition::NoChange,
            result_flags: flags,
            commands: Vec::new(),
        }
    }
    fn push_owner(&mut self, identity: EffectActor, command: EffectCommand) {
        self.push(EffectCommand::OwnerCallback {
            identity,
            command: Box::new(command),
        });
    }
    fn push(&mut self, command: EffectCommand) {
        self.disposition = EffectDisposition::Applied;
        self.commands.push(command);
    }
}

const PERMANENT: f32 = f32::MAX;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum EffectRuntime {
    Marker,
    ParamUp {
        stat: BonusStat,
        amount: i32,
        end: f32,
    },
    AllParamUp {
        amount: i32,
    },
    TimeWindow {
        amount: i32,
        active: bool,
    },
    Revision {
        amount: u32,
        hooked: bool,
    },
    MoveSpeedUp {
        amount: i16,
        end: f32,
        hooked: bool,
    },
    /// USA2E2720 builds MoveSpeedDown on LifeSpanForBattle (vt 156710 keeps
    /// Run2E50D0); its ctor zeroes +18, so InitEffect2E51F0 takes the plain
    /// value. BtlStart2E7330/Finish2E7380 add/subtract one at rev +28.
    MoveSpeedDown {
        end: f32,
        hooked: bool,
    },
    LifeSpan {
        end: f32,
    },
    /// USA2E2830 Defence0 (vt 1566F0, Base Run never expires). +18 records
    /// that Init2E71A0 found LifeData and subtracted 9990 from Def bonus +1A.
    Defence0 {
        applied: bool,
    },
    Ailment {
        ailment: u8,
        end: f32,
        struggle: f32,
        threshold: f32,
        active: bool,
        myopia_penalty: bool,
    },
    AutoCure {
        tracked: Option<u64>,
        end: f32,
    },
    AutoCureHp {
        next: f32,
        amount: i32,
    },
    AutoCureHp2 {
        end: f32,
        next: f32,
    },
    /// CureHpWalk+18/+1C survive field/battle handoff unchanged.
    WalkingHp {
        previous: f32,
        accumulated: f32,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EffectElement {
    /// Stable identity for AutoCure: replacing the same ailment type restarts
    /// its timer because the native class tracks the element pointer.
    pub serial: u64,
    pub id: u32,
    pub value: u32,
    pub runtime: EffectRuntime,
    pub buff_blinked: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EffectOwner {
    pub identity: EffectActor,
    pub revision_owner: Option<ActorId>,
    pub revisions: EffectRevisions,
    pub elements: Vec<EffectElement>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EffectManager {
    pub owners: Vec<EffectOwner>,
    next_serial: u64,
}

impl Default for EffectManager {
    fn default() -> Self {
        Self {
            owners: Vec::new(),
            next_serial: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EffectOwnerKey {
    pub character: u32,
    pub instance: u32,
}

/// Saved-next traversal over immediate portable removals. Retired links stay
/// in pending until visited; additions join only when a saved next existed.
/// A new tail appended by the original last callback waits until the next Run.
pub(crate) struct EffectRunList<T> {
    pending: std::collections::VecDeque<T>,
    seen: Vec<T>,
    saved_next: bool,
}
impl<T: Copy + Eq> EffectRunList<T> {
    pub(crate) fn new(order: Vec<T>) -> Self {
        Self {
            pending: order.iter().copied().collect(),
            seen: order,
            saved_next: false,
        }
    }
    pub(crate) fn next(&mut self) -> Option<T> {
        let next = self.pending.pop_front();
        self.saved_next = !self.pending.is_empty();
        next
    }
    pub(crate) fn after_callback(&mut self, order: Vec<T>) {
        if !self.saved_next {
            return;
        }
        for key in order {
            if !self.seen.contains(&key) {
                self.seen.push(key);
                self.pending.push_back(key);
            }
        }
    }
}

/// Only the virtual facts actually read by an element Run. Base/Shot can
/// answer HP/ailment stubs without owning an ordinary status/life table.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EffectRunSubject {
    pub identity: EffectActor,
    pub attached: bool,
    pub revision: Option<(ActorId, EffectRevisions)>,
    pub ailment: u8,
    pub ailment_effective: bool,
    pub struggle: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EffectTickSubject {
    pub subject: EffectSubject,
    pub struggle: f32,
    /// Onset motion has ended and the ailment controller is not neglected.
    pub ailment_effective: bool,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn truncate(value: f32) -> io::Result<i32> {
    if !value.is_finite() || !(-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        return Err(invalid(
            "special-effect native integer conversion is unrepresentable",
        ));
    }
    Ok(value as i32)
}

/// USA 2E51D4 uses arithmetic shift and 2E51F4 CVT.S.W, both signed.
pub fn lifespan_end(value: u32, packed: bool, frame: EffectFrame) -> f32 {
    if !frame.in_battle {
        return PERMANENT;
    }
    let duration = if packed {
        ((value as i32) >> 16) as f32
    } else {
        (value as i32) as f32
    };
    if duration < 0.1 {
        PERMANENT
    } else {
        frame.battle_clock + duration
    }
}

/// A retained LifeSpan +18 keeps its absolute battle-clock value: field
/// ownership never reruns InitEffect2E5170 and BtlStart does not touch it.
/// A finite end is at least 0.1 past a nonnegative clock, so 0 encodes FLT_MAX.
fn retained_end_word(end: f32) -> u32 {
    if end == PERMANENT { 0 } else { end.to_bits() }
}

fn retained_end(word: u32) -> f32 {
    if word == 0 {
        PERMANENT
    } else {
        f32::from_bits(word)
    }
}

/// QueerState BtlStart2E9A50 duration table 372FA0, indexed by q.
fn ailment_duration(ailment: u8) -> f32 {
    match ailment {
        1 | 4 | 9 => 900.0,
        2 | 7 => 1200.0,
        3 | 5 | 8 => 1800.0,
        _ => PERMANENT,
    }
}

/// QueerState BtlStart2E9B48..2E9B8C: +24 is 90 (q3), 60 (q7), else -1.0;
/// Run2E9E00 struggles only when it is positive.
fn ailment_threshold(ailment: u8) -> f32 {
    match ailment {
        3 => 90.0,
        7 => 60.0,
        _ => PERMANENT,
    }
}

fn daylight(clock: i32) -> bool {
    (0x13c680..0x3b5380).contains(&((clock as u32) % 0x4f1a00))
}

/// USA2E62C8/2E62E4 use separate EE SUB.S and ADD.S. The caller
/// performs the direct-person HP writer, then discards accumulated excess.
pub(crate) fn walking_hp_progress(
    previous: &mut f32,
    accumulated: &mut f32,
    threshold: f32,
    distance: f32,
) -> bool {
    let mut delta = crate::camera_runtime::r5900::sub(distance, *previous);
    *previous = distance;
    if delta < 0.0 {
        delta = distance;
    }
    *accumulated = crate::camera_runtime::r5900::add(*accumulated, delta);
    // Native C.LT.S/bc1t skips only a strict less-than, including unordered.
    !matches!(
        (*accumulated).partial_cmp(&threshold),
        Some(std::cmp::Ordering::Less)
    )
}

fn param_stat(effect: u32) -> Option<BonusStat> {
    match effect {
        0x19..=0x1b => Some(BonusStat::Attack),
        0x1f | 0x58 => Some(BonusStat::Defence),
        0x1c..=0x1d => Some(BonusStat::Avoidance),
        0x20 | 0x71 => Some(BonusStat::Luck),
        0x6c => Some(BonusStat::HpMax),
        _ => None,
    }
}

fn admitted(id: u32, frame: EffectFrame) -> bool {
    let group = id >> 12;
    if matches!(group, 3 | 4 | 6 | 7 | 8 | 10)
        || (matches!(group, 0 | 1 | 11 | 13) && !frame.in_battle)
    {
        return false;
    }
    let effect = id & 0xfff;
    match effect {
        1..=9 => matches!(group, 0 | 5 | 9 | 11 | 14),
        0x0a..=0x12 | 0x16..=0x17 => matches!(group, 0 | 9 | 11),
        0x13 => true,
        0x14 => matches!(group, 0 | 5),
        0x15 | 0x53..=0x54 => group == 1,
        0x18 => matches!(group, 1 | 12),
        0x19 | 0x6c | 0x23..=0x24 | 0x26..=0x29 | 0x36..=0x37 | 0x3e..=0x3f | 0x49..=0x4b => {
            matches!(group, 2 | 12)
        }
        0x1d => matches!(group, 0 | 2),
        0x1b => matches!(group, 0 | 2 | 11 | 13),
        0x58 => matches!(group, 2 | 11 | 13),
        0x20 | 0x1c => matches!(group, 0 | 2 | 12),
        0x1f | 0x1a => matches!(group, 0 | 2 | 11 | 12),
        // Case2E1D30 tests only group9. Outside battle Init2E5170 stores
        // FLT_MAX and Run2E86F0 finishes it on the first Run.
        0x38 => group == 9,
        0x39 => matches!(group, 2 | 11 | 13),
        0x3d => group == 11 || (group == 9 && frame.in_battle),
        0x4c => matches!(group, 2 | 12 | 13 | 14),
        0x4d => matches!(group, 2 | 12 | 13),
        0x4e => matches!(group, 2 | 12 | 14),
        0x59 | 0x5f => group == 11,
        0x5a => matches!(group, 0 | 11),
        0x5b => group == 0,
        0x5c => group == 9,
        0x5d..=0x5e | 0x60..=0x61 => group == 14,
        0x62..=0x70 | 0x81 => group == 12,
        0x7a..=0x7c => group == 9 && frame.in_battle,
        0x80 => matches!(group, 2 | 13 | 14),
        0x3b..=0x3c | 0x40..=0x45 | 0x71..=0x79 | 0x7d..=0x7e | 0x82 => group == 2,
        // The berry/book cases are explicitly field-only. Battle dispatch
        // returns -1; the field owner owns their persistent writers.
        _ => false,
    }
}

/// USA 387D00. Every failed branch consumes only the draws before that branch.
pub fn check_ailment(
    attacker: Option<&EffectSubject>,
    target: &EffectSubject,
    ailment: u8,
    rate: f32,
    immunity_marker: bool,
    random: &mut EngineRandom,
) -> io::Result<bool> {
    if !(1..=10).contains(&ailment) {
        return Err(invalid("ailment is outside retail 1..10"));
    }
    if ailment != 10 {
        if !rate.is_finite() {
            return Err(invalid("ailment rate is not finite"));
        }
        if target.ailment_immune || immunity_marker {
            return Ok(false);
        }
        if random.draw_modulo(100)
            < target.revisions.ailment_guard[usize::from(ailment)] as i32 as u32
        {
            return Ok(false);
        }
        let chance = truncate(rate * random.draw_modulo(100) as f32)?
            + attacker.map_or(0, |attacker| i32::from(attacker.status2_luck))
            - i32::from(target.status2_queer_resist);
        if chance < 91 {
            return Ok(false);
        }
    }
    if random.draw_modulo(100) < u32::from(target.ailment_evasion[usize::from(ailment)]) {
        return Ok(false);
    }
    if target.formation_member && random.draw() & 1 == 0 {
        return Ok(false);
    }
    Ok(true)
}

pub fn can_ever_inflict(
    target: &EffectSubject,
    ailment: u8,
    immunity_marker: bool,
) -> io::Result<bool> {
    if !(1..=10).contains(&ailment) {
        return Err(invalid("ailment is outside retail 1..10"));
    }
    Ok((ailment == 10
        || (!target.ailment_immune
            && !immunity_marker
            && target.revisions.ailment_guard[usize::from(ailment)] < 100))
        && target.ailment_evasion[usize::from(ailment)] < 100)
}

/// Tables at USA 3F2360..3F23CF, indexed by the native ailment state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AilmentPermissions {
    pub cure_by_damage: bool,
    pub cure_by_event: bool,
    pub attack: bool,
    pub guard: bool,
    pub speak: bool,
    pub tactics: bool,
    pub item: bool,
}

pub fn ailment_permissions(ailment: u8) -> io::Result<AilmentPermissions> {
    const TABLES: [[u8; 11]; 7] = [
        [0, 0, 1, 1, 1, 1, 0, 1, 1, 0, 0],
        [0, 0, 1, 1, 1, 1, 0, 1, 0, 0, 0],
        [1, 1, 1, 0, 1, 0, 1, 0, 1, 0, 0],
        [1, 1, 1, 0, 0, 0, 1, 0, 1, 1, 0],
        [1, 1, 0, 0, 1, 0, 1, 1, 1, 1, 1],
        [1, 1, 0, 0, 1, 0, 1, 1, 1, 1, 0],
        [1, 1, 0, 0, 1, 0, 1, 0, 1, 1, 0],
    ];
    let q = usize::from(ailment);
    if q > 10 {
        return Err(invalid("ailment permission index exceeds retail table"));
    }
    Ok(AilmentPermissions {
        cure_by_damage: TABLES[0][q] != 0,
        cure_by_event: TABLES[1][q] != 0,
        attack: TABLES[2][q] != 0,
        guard: TABLES[3][q] != 0,
        speak: TABLES[4][q] != 0,
        tactics: TABLES[5][q] != 0,
        item: TABLES[6][q] != 0,
    })
}

fn add_bonus(output: &mut EffectOutput, actor: ActorId, stat: BonusStat, amount: i32) {
    output.push(EffectCommand::BonusDelta {
        actor,
        stat,
        amount,
    });
    output.push(EffectCommand::Recalculate { actor });
}

fn all_bonus(output: &mut EffectOutput, actor: ActorId, amount: i32, hp: bool) {
    for stat in [
        BonusStat::Attack,
        BonusStat::Defence,
        BonusStat::Avoidance,
        BonusStat::Luck,
    ] {
        output.push(EffectCommand::BonusDelta {
            actor,
            stat,
            amount,
        });
    }
    if hp {
        output.push(EffectCommand::BonusDelta {
            actor,
            stat: BonusStat::HpMax,
            amount,
        });
    }
    output.push(EffectCommand::Recalculate { actor });
}

fn runtime_for(
    id: u32,
    value: u32,
    base_stats: Option<[i16; 4]>,
    frame: EffectFrame,
) -> io::Result<EffectRuntime> {
    let effect = id & 0xfff;
    if matches!(id >> 12, 3..=7) {
        return Ok(EffectRuntime::Marker);
    }
    if let Some(stat) = param_stat(effect) {
        let mut amount = i32::from(value as i16);
        if let Some(index) = match effect {
            0x1b => Some(0),
            0x58 => Some(1),
            0x1d => Some(2),
            _ => None,
        }
        .filter(|_| base_stats.is_some())
        {
            amount = amount.wrapping_mul(i32::from(base_stats.unwrap()[index])) / 100;
        }
        return Ok(EffectRuntime::ParamUp {
            stat,
            amount,
            end: lifespan_end(value, true, frame),
        });
    }
    Ok(match effect {
        1..=9 => {
            let rate = f32::from_bits(value);
            if !rate.is_finite() {
                return Err(invalid("ailment source rate is not finite"));
            }
            let duration = ailment_duration(effect as u8);
            let end = if (-2.5 < rate && rate < -1.5) || duration == PERMANENT {
                PERMANENT
            } else {
                frame.battle_clock + duration
            };
            EffectRuntime::Ailment {
                ailment: effect as u8,
                end,
                struggle: 0.0,
                threshold: ailment_threshold(effect as u8),
                active: frame.in_battle,
                myopia_penalty: effect == 8,
            }
        }
        0x23..=0x24 => EffectRuntime::TimeWindow {
            amount: value as i32,
            active: value != 0 && daylight(frame.world_clock) == (effect == 0x23),
        },
        0x36 => {
            if !f32::from_bits(value).is_finite() {
                return Err(invalid("AutoCure duration is not finite"));
            }
            EffectRuntime::AutoCure {
                tracked: None,
                // Constructor leaves this zero outside battle; the actual
                // Execute BtlStart hook2E8A00 writes -1 when flag220 is set.
                end: if frame.in_battle { -1.0 } else { 0.0 },
            }
        }
        0x37 => EffectRuntime::AutoCureHp {
            next: -1.0,
            amount: value as i32,
        },
        0x38 => EffectRuntime::AutoCureHp2 {
            end: lifespan_end(value, false, frame),
            next: -1.0,
        },
        0x39 => EffectRuntime::MoveSpeedUp {
            amount: value as u16 as i16,
            end: lifespan_end(value, true, frame),
            hooked: false,
        },
        0x3d => EffectRuntime::LifeSpan {
            end: lifespan_end(value, id >> 12 == 11, frame),
        },
        // InitEffect2E72D0 calls LifeSpanForBattle::InitEffect2E5170 first.
        0x54 => EffectRuntime::MoveSpeedDown {
            end: lifespan_end(value, false, frame),
            hooked: false,
        },
        // Ctor2E28D0 zeroes the +18 applied byte; Init decides it.
        0x59 => EffectRuntime::Defence0 { applied: false },
        0x78 => EffectRuntime::WalkingHp {
            // Inline native constructor2E3668..366C zeroes both counters.
            previous: 0.0,
            accumulated: 0.0,
        },
        0x81 => EffectRuntime::AllParamUp {
            amount: value as i32,
        },
        0x18
        | 0x26..=0x29
        | 0x3b..=0x3c
        | 0x3e..=0x45
        | 0x49..=0x4e
        | 0x5e
        | 0x62..=0x6b
        | 0x6d..=0x70
        | 0x73
        | 0x75
        | 0x7d => {
            if matches!(effect, 0x3f | 0x7d) && !f32::from_bits(value).is_finite() {
                return Err(invalid("special-effect float magnitude is not finite"));
            }
            EffectRuntime::Revision {
                amount: value,
                hooked: false,
            }
        }
        _ => EffectRuntime::Marker,
    })
}

fn revision_hook(revision: &mut EffectRevisions, effect: u32, value: u32, add: bool) {
    let signed = value as i16;
    let delta = if add { signed } else { signed.wrapping_neg() };
    let add16 = |slot: &mut i16| *slot = slot.wrapping_add(delta);
    match effect {
        0x18 => add16(&mut revision.steal_hp),
        0x26..=0x29 => {
            add16(&mut revision.elemental_alleviation[[3, 2, 4, 1][(effect - 0x26) as usize]])
        }
        0x39 => add16(&mut revision.move_speed),
        0x3b => add16(&mut revision.short_time_magic),
        0x3c => add16(&mut revision.short_time_miracle),
        0x3e => add16(&mut revision.volty_up),
        0x3f => {
            revision.shove_up += if add {
                f32::from_bits(value)
            } else {
                -f32::from_bits(value)
            }
        }
        0x42..=0x45 => {
            let slot = &mut revision.skill_up[(effect - 0x42) as usize];
            *slot = if add {
                slot.wrapping_add(value as u8)
            } else {
                slot.wrapping_sub(value as u8)
            };
        }
        0x49 => add16(&mut revision.stand_hp_one),
        0x4a => add16(&mut revision.copy_status),
        0x4b => add16(&mut revision.disable_steal),
        0x4c => add16(&mut revision.disable_guard_break),
        0x4d => add16(&mut revision.disable_hit_back),
        0x4e => add16(&mut revision.guard_damage_zero),
        0x54 => {
            revision.move_speed_down = if add {
                revision.move_speed_down.wrapping_add(1)
            } else {
                revision.move_speed_down.wrapping_sub(1)
            }
        }
        0x5e => revision.futile_attack = if add { signed } else { -1 },
        0x62..=0x6a => add16(&mut revision.ailment_guard[(effect - 0x61) as usize]),
        0x6b => {
            for slot in &mut revision.ailment_guard[1..] {
                add16(slot);
            }
        }
        0x6d => {
            if add {
                if let Some(slot) = revision.intensify_link.iter_mut().find(|slot| **slot == -1) {
                    *slot = signed;
                    if i32::from(revision.intensify_link_max) < value as i32 {
                        revision.intensify_link_max = signed;
                    }
                }
            } else if let Some(slot) = revision
                .intensify_link
                .iter_mut()
                .find(|slot| i32::from(**slot) == value as i32)
            {
                *slot = -1;
                if i32::from(revision.intensify_link_max) == value as i32 {
                    revision.intensify_link_max =
                        revision.intensify_link.into_iter().fold(0, i16::max);
                }
            }
        }
        0x6e => add16(&mut revision.volty_damage_bonus),
        0x6f => add16(&mut revision.critical_bonus),
        0x70 => add16(&mut revision.save_volty),
        0x73 => add16(&mut revision.guard_back_attack),
        0x7d => {
            revision.steal_up += if add {
                f32::from_bits(value)
            } else {
                -f32::from_bits(value)
            }
        }
        _ => {}
    }
}

fn reward_delta(effect: u32, value: u32, add: bool) -> RewardRevisions {
    let amount = if add {
        value as i32
    } else {
        (value as i32).wrapping_neg()
    };
    match effect {
        0x40 => RewardRevisions {
            money: amount,
            ..Default::default()
        },
        0x41 => RewardRevisions {
            item: amount,
            ..Default::default()
        },
        0x75 => RewardRevisions {
            experience: amount,
            ..Default::default()
        },
        _ => RewardRevisions::default(),
    }
}

impl EffectManager {
    /// Current virtual getters may change without recreating the SE owner.
    /// Binding uses the retained exact number/instance, never an importing
    /// actor's cached handle. A native revision hook writes one shared block;
    /// all aliases observe it
    /// before the next hook, including another expiration in this same Run.
    pub fn set_revision_reference(
        &mut self,
        identity: EffectActor,
        reference: Option<ActorId>,
        revisions: EffectRevisions,
    ) {
        if let Some(owner) = self.owners.iter_mut().find(|owner| {
            owner.identity.character == identity.character
                && owner.identity.instance == identity.instance
        }) {
            owner.identity.actor = identity.actor;
            owner.revision_owner = reference;
            owner.revisions = if reference.is_some() {
                revisions
            } else {
                EffectRevisions::default()
            };
        }
        if let Some(reference) = reference {
            for owner in &mut self.owners {
                if owner.revision_owner == Some(reference) {
                    owner.revisions = revisions;
                }
            }
        }
    }

    fn hook_revision(
        &mut self,
        owner: usize,
        effect: u32,
        value: u32,
        add: bool,
    ) -> EffectRevisions {
        let reference = self.owners[owner].revision_owner;
        let mut revisions = if reference.is_some() {
            self.owners[owner].revisions
        } else {
            EffectRevisions::default()
        };
        revision_hook(&mut revisions, effect, value, add);
        let identity = self.owners[owner].identity;
        self.set_revision_reference(identity, reference, revisions);
        revisions
    }
    /// An equipped item's effect. SetItemEquipmentSpecialEffect (USA2DFA70),
    /// SetEquipedItemByIndex (296C54) and DisplaySpEffect (31A2EC) pass the
    /// item's raw +6 id to ExecuteSpecialEffect_Main like any other request:
    /// its category gate (372F60) returns -1 for groups 3/4/6/7, and only the
    /// type cases that admit group 5 create the CSingleElement attack markers
    /// GetSpecialEffectNumForAttack (2DFCA0) reads. No other code creates an
    /// element.
    pub fn execute_equipment(
        &mut self,
        request: EffectRequest,
        target: &EffectSubject,
        frame: EffectFrame,
        random: &mut EngineRandom,
    ) -> io::Result<EffectOutput> {
        self.execute(request, target, None, frame, random)
    }
    /// Param.SetQueerState's forced, negative-rate path makes no RNG call.
    /// This entry permits direct parameter users to preserve that fact.
    pub fn execute_forced_ailment(
        &mut self,
        target: &EffectSubject,
        ailment: u8,
        rate: f32,
        frame: EffectFrame,
    ) -> io::Result<EffectOutput> {
        if !(1..=9).contains(&ailment) || !rate.is_finite() || rate >= 0.0 {
            return Err(invalid("forced ailment requires native negative rate"));
        }
        self.set_revision_reference(target.identity, target.revision_owner, target.revisions);
        let mut output = EffectOutput::new([0; 2]);
        if target.ailment == ailment || matches!(target.ailment, 5 | 10) {
            return Ok(output);
        }
        if target.ailment != 0 {
            for group in [0, 0x9000, 0xb000, 0xe000] {
                self.append_abort(target, group | u32::from(target.ailment), &mut output);
            }
        }
        output.result_flags[0] |= 8;
        let runtime = runtime_for(
            u32::from(ailment),
            rate.to_bits(),
            target.life_data_available.then_some(target.base_stats),
            frame,
        )?;
        for category in [0, 0x1000, 0x9000, 0xb000] {
            self.append_abort(target, category | u32::from(ailment), &mut output);
        }
        self.install(
            target,
            u32::from(ailment),
            rate.to_bits(),
            runtime,
            frame,
            &mut output,
        );
        Ok(output)
    }
    fn ensure_owner(&mut self, subject: &EffectSubject) -> usize {
        if let Some(index) = self
            .owners
            .iter()
            .position(|owner| owner.identity.same_native_owner(subject.identity))
        {
            return index;
        }
        self.owners.push(EffectOwner {
            identity: subject.identity,
            revision_owner: subject.revision_owner,
            revisions: subject.revisions,
            elements: Vec::new(),
        });
        self.owners.len() - 1
    }

    pub fn owner(&self, identity: EffectActor) -> Option<&EffectOwner> {
        self.owners
            .iter()
            .find(|owner| owner.identity.same_native_owner(identity))
    }

    pub fn owner_identities(&self) -> Vec<EffectActor> {
        self.owners.iter().map(|owner| owner.identity).collect()
    }

    /// Move a canonical port view at the last actor retirement. This is not
    /// native BattleFinish's deletion rule: a nonempty owner survives in field.
    pub fn take_owner(&mut self, identity: EffectActor) -> Option<EffectOwner> {
        let index = self
            .owners
            .iter()
            .position(|owner| owner.identity.same_native_owner(identity))?;
        Some(self.owners.remove(index))
    }

    pub fn contains(&self, actor: EffectActor, id: u32, mask: u32) -> bool {
        self.owner(actor).is_some_and(|owner| {
            owner
                .elements
                .iter()
                .any(|element| element.id & mask == id & mask)
        })
    }

    fn install(
        &mut self,
        subject: &EffectSubject,
        id: u32,
        value: u32,
        mut runtime: EffectRuntime,
        frame: EffectFrame,
        output: &mut EffectOutput,
    ) {
        let index = self.ensure_owner(subject);
        let actor = subject.identity.actor;
        let identity = self.owners[index].identity;
        let effect = id & 0xfff;
        match &mut runtime {
            EffectRuntime::ParamUp { stat, amount, end } => {
                add_bonus(output, actor, *stat, *amount);
                if frame.in_battle {
                    output.push_owner(
                        identity,
                        EffectCommand::BuffStarted {
                            actor: identity.actor,
                            id,
                            end_time: *end,
                        },
                    );
                }
            }
            EffectRuntime::AllParamUp { amount } => all_bonus(output, actor, *amount, true),
            EffectRuntime::TimeWindow { amount, active } => {
                if *active {
                    all_bonus(output, actor, *amount, false);
                }
            }
            EffectRuntime::Ailment {
                ailment,
                myopia_penalty,
                ..
            } => {
                if *myopia_penalty {
                    add_bonus(output, actor, BonusStat::Avoidance, -9990);
                    add_bonus(output, actor, BonusStat::Luck, -9990);
                }
                output.push(EffectCommand::SetAilmentParameter {
                    actor,
                    ailment: *ailment,
                });
                if frame.in_battle {
                    output.push_owner(
                        identity,
                        EffectCommand::StartAilmentControl {
                            actor: identity.actor,
                            ailment: *ailment,
                            during_setup: frame.during_setup,
                        },
                    );
                }
            }
            EffectRuntime::Revision { amount, hooked } if frame.in_battle => {
                let revisions = self.hook_revision(index, effect, *amount, true);
                *hooked = true;
                output.push_owner(
                    identity,
                    EffectCommand::Revisions {
                        actor: identity.actor,
                        revisions,
                    },
                );
                if matches!(effect, 0x40..=0x41 | 0x75) {
                    output.push_owner(
                        identity,
                        EffectCommand::RewardRevisionDelta(reward_delta(effect, *amount, true)),
                    );
                }
            }
            EffectRuntime::MoveSpeedUp {
                amount,
                end,
                hooked,
            } => {
                // Init2E84B0..2E8508 runs in every frame: the LHU amount is
                // added for GetCharaNumberAndID(param) number 1 only.
                if *amount != 0 && subject.identity.character == 1 {
                    output.push(EffectCommand::HeroSpeedSetting {
                        delta: i32::from(*amount as u16),
                    });
                }
                if frame.in_battle {
                    let revisions = self.hook_revision(index, effect, *amount as u16 as u32, true);
                    *hooked = true;
                    output.push_owner(
                        identity,
                        EffectCommand::Revisions {
                            actor: identity.actor,
                            revisions,
                        },
                    );
                    output.push_owner(
                        identity,
                        EffectCommand::BuffStarted {
                            actor: identity.actor,
                            id,
                            end_time: *end,
                        },
                    );
                }
            }
            // 2E45D8 calls BtlStart only under config220. LifeSpanForBattle
            // has no up-window, so no buff icon starts.
            EffectRuntime::MoveSpeedDown { hooked, .. } if frame.in_battle => {
                let revisions = self.hook_revision(index, effect, value, true);
                *hooked = true;
                output.push_owner(
                    identity,
                    EffectCommand::Revisions {
                        actor: identity.actor,
                        revisions,
                    },
                );
            }
            EffectRuntime::LifeSpan { end } if frame.in_battle => output.push_owner(
                identity,
                EffectCommand::BuffStarted {
                    actor,
                    id,
                    end_time: *end,
                },
            ),
            EffectRuntime::Defence0 { applied } => {
                // Init2E71A0: GetLifeData(param) non-NULL subtracts 0x2706
                // from Def bonus +1A, Recalcs that request and sets +18 = 1.
                if subject.life_data_available {
                    add_bonus(output, actor, BonusStat::Defence, -9990);
                    *applied = true;
                }
                // Tail2E45D8: BtlStart2E7180 only Recalcs the retained owner.
                if frame.in_battle {
                    output.push_owner(
                        identity,
                        EffectCommand::Recalculate {
                            actor: identity.actor,
                        },
                    );
                }
            }
            _ => {}
        }
        self.owners[index].elements.push(EffectElement {
            serial: self.next_serial,
            id,
            value,
            runtime,
            buff_blinked: false,
        });
        self.next_serial = self.next_serial.wrapping_add(1);
        output.disposition = EffectDisposition::Applied;
    }

    fn finish_at(
        &mut self,
        owner: usize,
        index: usize,
        _attached: bool,
        output: &mut EffectOutput,
    ) {
        let element = self.owners[owner].elements.remove(index);
        let identity = self.owners[owner].identity;
        let actor = identity.actor;
        let mut callback = EffectOutput::new([0; 2]);
        let effect = element.id & 0xfff;
        match element.runtime {
            EffectRuntime::ParamUp { stat, amount, .. } => {
                add_bonus(&mut callback, actor, stat, amount.wrapping_neg())
            }
            EffectRuntime::AllParamUp { amount } => {
                all_bonus(&mut callback, actor, amount.wrapping_neg(), true)
            }
            EffectRuntime::TimeWindow { amount, active } => {
                if active {
                    all_bonus(&mut callback, actor, amount.wrapping_neg(), false);
                }
            }
            EffectRuntime::Ailment { myopia_penalty, .. } => {
                callback.push(EffectCommand::SetAilment {
                    actor,
                    ailment: 0,
                    during_setup: false,
                });
                if myopia_penalty {
                    add_bonus(&mut callback, actor, BonusStat::Avoidance, 9990);
                    add_bonus(&mut callback, actor, BonusStat::Luck, 9990);
                }
            }
            EffectRuntime::Revision {
                amount,
                hooked: true,
            } => {
                let revisions = self.hook_revision(owner, effect, amount, false);
                callback.push(EffectCommand::Revisions { actor, revisions });
                if matches!(effect, 0x40..=0x41 | 0x75) {
                    callback.push(EffectCommand::RewardRevisionDelta(reward_delta(
                        effect, amount, false,
                    )));
                }
            }
            EffectRuntime::MoveSpeedUp { amount, hooked, .. } => {
                if hooked {
                    let revisions = self.hook_revision(owner, effect, amount as u16 as u32, false);
                    callback.push(EffectCommand::Revisions { actor, revisions });
                }
                // Finish2E8600..2E8654 is unconditional: GetCharaNumberAndID
                // (NULL) is the retained owner, and -(LHU amount) is added.
                if amount != 0 && identity.character == 1 {
                    callback.push(EffectCommand::HeroSpeedSetting {
                        delta: -i32::from(amount as u16),
                    });
                }
            }
            // FinishEffect2E7380: rev +28 -= 1.
            EffectRuntime::MoveSpeedDown { hooked: true, .. } => {
                let revisions = self.hook_revision(owner, effect, element.value, false);
                callback.push(EffectCommand::Revisions { actor, revisions });
            }
            // Finish2E7200: the +18 byte gates GetLifeData(NULL) +1A += 0x2706.
            EffectRuntime::Defence0 { applied: true } => {
                callback.push(EffectCommand::BonusDelta {
                    actor,
                    stat: BonusStat::Defence,
                    amount: 9990,
                });
            }
            _ => {}
        }
        // Defence0 Finish2E7244 zeroes +C before Recalc, so the recalculation
        // no longer sees this already-removed element.
        if effect == 0x59 {
            callback.push(EffectCommand::Recalculate { actor });
        }
        if let Some(flag) = match effect {
            0x77 => Some(0x392),
            0x79 => Some(0x378),
            0x7e => Some(0x1cb),
            _ => None,
        } {
            callback.push(EffectCommand::FieldReference { flag, delta: -1 });
        }
        callback.push(EffectCommand::BuffFinished {
            actor,
            id: element.id,
        });
        for command in callback.commands {
            output.push_owner(identity, command);
        }
    }

    /// Native AbortSpecialEffect removes the first match unless id is zero.
    pub fn abort(
        &mut self,
        actor: EffectActor,
        id: u32,
        mask: u32,
        value: Option<u32>,
        attached: bool,
    ) -> EffectOutput {
        let mut output = EffectOutput::new([0; 2]);
        let Some(owner) = self
            .owners
            .iter()
            .position(|owner| owner.identity.same_native_owner(actor))
        else {
            return output;
        };
        let mut index = 0;
        while index < self.owners[owner].elements.len() {
            let element = &self.owners[owner].elements[index];
            if (id == 0 || element.id & mask == id & mask)
                && value.is_none_or(|value| element.value == value)
            {
                self.finish_at(owner, index, attached, &mut output);
                if id != 0 {
                    break;
                }
            } else {
                index += 1;
            }
        }
        output
    }

    /// Character AbortSpecialEffect(type0, group) removes every member of that
    /// group. It is distinct from the manager's id0 (abort every element).
    pub fn abort_group(&mut self, actor: EffectActor, group: u8, attached: bool) -> EffectOutput {
        let mut output = EffectOutput::new([0; 2]);
        let Some(owner) = self
            .owners
            .iter()
            .position(|owner| owner.identity.same_native_owner(actor))
        else {
            return output;
        };
        let mut index = 0;
        while index < self.owners[owner].elements.len() {
            if self.owners[owner].elements[index].id >> 12 == u32::from(group) {
                self.finish_at(owner, index, attached, &mut output);
            } else {
                index += 1;
            }
        }
        output
    }

    /// USA2E4790 retains equipment/skills and ailments only for field party
    /// members. A non-party battle actor loses all elements at this boundary.
    pub fn battle_finish(
        &mut self,
        actor: EffectActor,
        party_member: bool,
        attached: bool,
    ) -> EffectOutput {
        let mut output = EffectOutput::new([0; 2]);
        let Some(owner) = self
            .owners
            .iter()
            .position(|owner| owner.identity.same_native_owner(actor))
        else {
            return output;
        };
        let mut index = 0;
        while index < self.owners[owner].elements.len() {
            let id = self.owners[owner].elements[index].id;
            let keep = party_member
                && (id >> 12 == 12
                    || (2..=7).contains(&(id >> 12))
                    || (1..=9).contains(&(id & 0xfff)));
            if keep {
                if let EffectRuntime::Ailment { active, .. } =
                    &mut self.owners[owner].elements[index].runtime
                {
                    *active = false;
                }
                index += 1;
            } else {
                self.finish_at(owner, index, attached, &mut output);
            }
        }
        output
    }

    /// Convert retained class-owned fields to the existing shared field
    /// manager. Live battle timers are deliberately not copied to field Run.
    pub fn export_field(
        &self,
        actor: EffectActor,
    ) -> Option<crate::world::special_effects::CharacterEffects> {
        let owner = self.owner(actor)?;
        Some(crate::world::special_effects::CharacterEffects {
            character: owner.identity.character,
            variant: owner.identity.instance,
            elements: owner
                .elements
                .iter()
                .map(|element| {
                    let runtime = match &element.runtime {
                        EffectRuntime::ParamUp { amount, end, .. } => {
                            [*amount as u32, retained_end_word(*end)]
                        }
                        EffectRuntime::AllParamUp { amount } => [*amount as u32, 0],
                        EffectRuntime::TimeWindow { amount, active } => {
                            [*amount as u32, u32::from(*active)]
                        }
                        EffectRuntime::Ailment { myopia_penalty, .. } => {
                            [u32::from(*myopia_penalty), 0]
                        }
                        EffectRuntime::AutoCure { tracked, end } => [
                            end.to_bits(),
                            tracked
                                .and_then(|serial| {
                                    owner
                                        .elements
                                        .iter()
                                        .position(|other| other.serial == serial)
                                })
                                .map_or(0, |index| (index + 1) as u32),
                        ],
                        EffectRuntime::AutoCureHp { next, amount } => {
                            [next.to_bits(), *amount as u32]
                        }
                        EffectRuntime::WalkingHp {
                            previous,
                            accumulated,
                        } => [previous.to_bits(), accumulated.to_bits()],
                        EffectRuntime::Revision { amount, .. } => match element.id & 0xfff {
                            0x26..=0x29 => {
                                [[3, 2, 4, 1][(element.id as usize & 0xfff) - 0x26], *amount]
                            }
                            0x62..=0x6a => [*amount, (element.id & 0xfff) - 0x61],
                            0x6b => [*amount, 0xff],
                            _ => [*amount, 0],
                        },
                        EffectRuntime::MoveSpeedUp { amount, end, .. } => {
                            [*amount as u16 as u32, retained_end_word(*end)]
                        }
                        EffectRuntime::Defence0 { applied } => [u32::from(*applied), 0],
                        _ => [0, 0],
                    };
                    crate::world::special_effects::SpecialEffectElement {
                        id: element.id,
                        value: element.value,
                        runtime,
                    }
                })
                .collect(),
        })
    }

    fn append_abort(&mut self, target: &EffectSubject, id: u32, output: &mut EffectOutput) {
        let aborted = self.abort(target.identity, id, 0xffff, None, target.attached);
        if !aborted.commands.is_empty() {
            output.disposition = EffectDisposition::Applied;
        }
        output.commands.extend(aborted.commands);
    }

    fn cure(&mut self, target: &EffectSubject, ailment: Option<u8>, output: &mut EffectOutput) {
        let before = target.ailment;
        for q in 1..=9 {
            if ailment.is_some_and(|ailment| q != ailment) {
                continue;
            }
            for group in [0, 0x9000, 0xb000, 0xe000] {
                self.append_abort(target, group | u32::from(q), output);
            }
        }
        output.result_flags[1] |= 4;
        if (1..=9).contains(&before)
            && ailment.is_none_or(|q| q == before)
            && output.commands.iter().any(|c| {
                matches!(c, EffectCommand::SetAilment { ailment: 0, .. })
                    || matches!(c, EffectCommand::OwnerCallback { command, .. }
                        if matches!(command.as_ref(), EffectCommand::SetAilment { ailment: 0, .. }))
            })
        {
            output.result_flags[0] |= 1;
        }
    }

    /// Execute one retail parameter. `owner` is the first creator with native
    /// id <2000, resolved by the character/action owner before this call,
    /// except for ailments and 0x5A, whose cases read GetExecBtlChr2E0100 and
    /// therefore receive the actual executor.
    pub fn execute(
        &mut self,
        request: EffectRequest,
        target: &EffectSubject,
        owner: Option<&EffectSubject>,
        frame: EffectFrame,
        random: &mut EngineRandom,
    ) -> io::Result<EffectOutput> {
        if target.identity != request.target {
            return Err(invalid(
                "special-effect target facts do not match the request",
            ));
        }
        if !frame.battle_clock.is_finite() {
            return Err(invalid("special-effect battle clock is not finite"));
        }
        self.set_revision_reference(target.identity, target.revision_owner, target.revisions);
        let mut output = EffectOutput::new(request.result_flags);
        if !admitted(request.id, frame) {
            output.disposition = EffectDisposition::RejectedNative;
            return Ok(output);
        }
        let effect = request.id & 0xfff;
        let group = request.id >> 12;
        match effect {
            1..=9 if group != 5 => {
                let rate = f32::from_bits(request.value);
                if !rate.is_finite() {
                    return Err(invalid("ailment rate is not finite"));
                }
                if output.result_flags[0] & 8 != 0 || u32::from(target.ailment) == effect {
                    return Ok(output);
                }
                if frame.in_battle
                    && rate >= 0.0
                    && !check_ailment(
                        owner,
                        target,
                        effect as u8,
                        rate,
                        self.contains(target.identity, 0x3d, 0xfff),
                        random,
                    )?
                {
                    return Ok(output);
                }
                if matches!(target.ailment, 5 | 10) {
                    return Ok(output);
                }
                if target.ailment != 0 {
                    for group in [0, 0x9000, 0xb000, 0xe000] {
                        self.append_abort(target, group | u32::from(target.ailment), &mut output);
                    }
                }
                output.result_flags[0] |= 8;
            }
            0x0a..=0x12 => {
                self.cure(target, Some((effect - 9) as u8), &mut output);
                return Ok(output);
            }
            0x13 => {
                self.cure(target, None, &mut output);
                return Ok(output);
            }
            0x14 if group == 0 => {
                if request.aux >= 0
                    && let Some(owner) = owner
                    && check_ailment(Some(owner), target, 10, 0.0, false, random)?
                {
                    output.push(EffectCommand::QueueSuddenDeath {
                        attacker: owner.identity.actor,
                        target: target.identity.actor,
                        rate: request.aux,
                    });
                }
                return Ok(output);
            }
            0x15 => {
                let Some(owner) = owner else {
                    return Ok(output);
                };
                if random.draw_modulo(100) < target.revisions.disable_steal as i32 as u32 {
                    return Ok(output);
                }
                // USA 2E0ACC passes the parameter word as LWC1 f12 to
                // CheckStealEffective 387B60: the rate is float bits.
                let rate = f32::from_bits(request.value);
                let chance = truncate(10.0 * (rate + owner.revisions.steal_up))?
                    + random.draw_modulo(90) as i32
                    + i32::from(owner.status2_luck)
                    - i32::from(target.status2_queer_resist);
                if chance >= 100 {
                    output.push(EffectCommand::Steal {
                        owner: owner.identity,
                        target: target.identity,
                    });
                }
                return Ok(output);
            }
            0x5a => {
                // 2E2900..2E2938: GetExecBtlChr (SieveByNumberID, no +A8
                // owner climb; callers pass the executor) and GetTgetBtlChr;
                // either NULL returns -1 before any heal.
                let Some(executor) = owner else {
                    output.disposition = EffectDisposition::RejectedNative;
                    return Ok(output);
                };
                // 2E2940..2E2958: exec Param vt+124 below zero skips SetCure
                // and reaches the tail; there is no 0x10 heal bit.
                let amount = executor.last_attack_damage;
                if amount < 0 {
                    return Ok(output);
                }
                output.push(EffectCommand::CureHp {
                    actor: target.identity.actor,
                    amount,
                });
                // 2E2978..2E29A4: a nonzero SetCure result sets byte0 bit1.
                if target.hp > 0 && target.hp < target.hp_max && amount != 0 {
                    output.result_flags[0] |= 1;
                }
                return Ok(output);
            }
            0x16 | 0x17 | 0x5c => {
                let amount = match effect {
                    0x17 | 0x5c => request.value.wrapping_mul(target.hp_max as u32) / 100,
                    _ => request.value,
                } as i32;
                output.result_flags[0] |= 0x10;
                output.push(EffectCommand::CureHp {
                    actor: target.identity.actor,
                    amount,
                });
                if target.hp > 0 && target.hp < target.hp_max && amount as u32 != 0 {
                    output.result_flags[0] |= 1;
                }
                if effect == 0x5c {
                    output.push(EffectCommand::AddVolty {
                        actor: target.identity.actor,
                        amount: request.value as f32,
                    });
                }
                return Ok(output);
            }
            0x18 if group == 1 => {
                if let Some(owner) = owner {
                    let amount = (request.damage as u32).wrapping_mul(request.value) / 100;
                    output.push(EffectCommand::CureHp {
                        actor: owner.identity.actor,
                        amount: amount as i32,
                    });
                }
                return Ok(output);
            }
            0x53 => {
                // 2E26A8..2E26E0: a NULL GetExecBtlChr or GetTgetBtlChr
                // returns -1 before Random(100) at 2E26E8. The target here is
                // already a resolved battle subject.
                let Some(executor) = request.executor else {
                    output.disposition = EffectDisposition::RejectedNative;
                    return Ok(output);
                };
                if random.draw_modulo(100) < request.value {
                    output.push(EffectCommand::SuckStart {
                        executor: executor.actor,
                        target: target.identity.actor,
                    });
                }
                return Ok(output);
            }
            0x5b => {
                output.push(EffectCommand::GiveItem {
                    target: target.identity,
                    item: request.value,
                });
                return Ok(output);
            }
            0x5f => {
                output.push(EffectCommand::AddVolty {
                    actor: target.identity.actor,
                    amount: request.value as f32,
                });
                return Ok(output);
            }
            0x7a => {
                output.push(EffectCommand::Escape {
                    target: target.identity.actor,
                });
                return Ok(output);
            }
            0x7b => {
                if target.hp > 0 {
                    output.push(EffectCommand::Analyze {
                        target: target.identity,
                    });
                }
                return Ok(output);
            }
            0x7c => {
                if frame.battle_running {
                    output.push(EffectCommand::Revive {
                        target: target.identity,
                    });
                }
                return Ok(output);
            }
            _ => {}
        }
        // Cases2E14B8/2E1DF4/2E2028/2E2848 test action vt+9C IsFormationMember2
        // and jump to tail2E43E8 with s1 still zero (2E03AC). These groups are
        // 0/9/B, so the tail still replace-aborts the type in 0/1/9/B before
        // returning 0 (2E45F0) without a new element or result bit 2.
        if target.formation_member2
            && ((param_stat(effect).is_some() && matches!(group, 0 | 11))
                || (effect == 0x39 && group == 11)
                || (effect == 0x3d && matches!(group, 9 | 11))
                || (effect == 0x59 && group == 11))
        {
            for category in [0, 0x1000, 0x9000, 0xb000] {
                self.append_abort(target, category | effect, &mut output);
            }
            return Ok(output);
        }
        // Construct/validate the runtime before aborting an existing effect.
        let runtime = runtime_for(
            request.id,
            request.value,
            target.life_data_available.then_some(target.base_stats),
            frame,
        )?;
        if !(2..8).contains(&group) {
            for category in [0, 0x1000, 0x9000, 0xb000] {
                self.append_abort(target, category | effect, &mut output);
            }
        }
        if (param_stat(effect).is_some() || effect == 0x39) && group != 2 {
            output.result_flags[0] |= 2;
        }
        if effect == 0x5d {
            output.push(EffectCommand::ClearTargeters {
                target: target.identity.actor,
            });
        }
        if effect == 0x82 && request.value != 0 {
            // 2E3FA0..2E3FC0: value2 transforms to Rachel (2E4200), value1 to
            // Cornelia (2E4020); only value0 news ForConeria. Every other
            // value reaches the group2 tail with s1 zero and returns 0.
            if matches!(request.value, 1 | 2) {
                output.push(EffectCommand::PersonForm {
                    target: target.identity,
                    form: request.value,
                });
            }
            return Ok(output);
        }
        if let Some(flag) = match effect {
            0x77 => Some(0x392),
            0x79 => Some(0x378),
            0x7e => Some(0x1cb),
            _ => None,
        } {
            output.push(EffectCommand::FieldReference { flag, delta: 1 });
        }
        self.install(
            target,
            request.id,
            request.value,
            runtime,
            frame,
            &mut output,
        );
        Ok(output)
    }

    /// ExecuteSkillSpecialEffect at USA 2DF830, using the actual six-word row.
    pub fn execute_skill(
        &mut self,
        subject: &EffectSubject,
        row: u8,
        level: u8,
        table: &[[u32; 6]],
        frame: EffectFrame,
        random: &mut EngineRandom,
    ) -> io::Result<EffectOutput> {
        if row == 0 || level == 0 {
            return Ok(EffectOutput::new([0; 2]));
        }
        let source = table
            .get(usize::from(row - 1))
            .ok_or_else(|| invalid("innate skill row is absent"))?;
        // ExecuteSkillSpecialEffect 2DF8CC..2DF908: the value word is the row
        // base + level * 4 with no bound, so the flags' 3-bit levels 6 and 7
        // read on into the next 24-byte row.
        let word = usize::from(row - 1) * 6 + usize::from(level);
        let value = table
            .get(word / 6)
            .map(|next| next[word % 6])
            .ok_or_else(|| invalid("innate skill level exceeds native table"))?;
        self.execute(
            EffectRequest {
                id: (source[0] & 0xfff) | 0xc000,
                value,
                executor: None,
                target: subject.identity,
                damage: 0,
                aux: -1,
                result_flags: [0; 2],
            },
            subject,
            None,
            frame,
            random,
        )
    }

    /// Copy already-initialized shared field elements. Stat amounts and blind
    /// penalties are already present in life data and must not be applied twice.
    pub fn import_field(
        &mut self,
        subject: &EffectSubject,
        field: &crate::world::special_effects::CharacterEffects,
        frame: EffectFrame,
    ) -> io::Result<EffectOutput> {
        if field.character != subject.identity.character
            || (field.character >= 305 && field.variant != subject.identity.instance)
        {
            return Err(invalid("field effect owner differs from battle actor"));
        }
        self.set_revision_reference(subject.identity, subject.revision_owner, subject.revisions);
        let imported = Self::restore_field_elements(field, frame, self.next_serial)?;
        let mut retained = *subject;
        retained.identity.instance = field.variant;
        if retained.identity.instance != subject.identity.instance {
            // The importing actor need not be the retained first variant.
            retained.revision_owner = None;
            retained.revisions = EffectRevisions::default();
        }
        let index = self.ensure_owner(&retained);
        if !self.owners[index].elements.is_empty() {
            return Err(invalid(
                "field effects were already imported for this actor",
            ));
        }
        self.next_serial = self.next_serial.wrapping_add(imported.len() as u64);
        self.owners[index].elements = imported;
        self.battle_start(subject, frame)
    }

    /// Decode initialized class fields without executing Init or BtlStart.
    /// Finish can be called on a field-retained owner during an active battle.
    fn restore_field_elements(
        field: &crate::world::special_effects::CharacterEffects,
        frame: EffectFrame,
        serial_base: u64,
    ) -> io::Result<Vec<EffectElement>> {
        let mut imported = Vec::new();
        for element in field.elements.iter().filter(|element| element.id != 0) {
            if !admitted(element.id, frame) {
                return Err(invalid(
                    "field effect has no owned retail battle representation",
                ));
            }
            // The stored amounts, not today's base stats, own the inverse.
            let mut runtime = runtime_for(element.id, element.value, None, frame)?;
            match &mut runtime {
                EffectRuntime::ParamUp { amount, end, .. } => {
                    *amount = element.runtime[0] as i32;
                    *end = retained_end(element.runtime[1]);
                }
                EffectRuntime::MoveSpeedUp { end, .. } => *end = retained_end(element.runtime[1]),
                EffectRuntime::Defence0 { applied } => *applied = element.runtime[0] != 0,
                EffectRuntime::TimeWindow { amount, active } => {
                    *amount = element.runtime[0] as i32;
                    *active = element.runtime[1] != 0;
                }
                EffectRuntime::AllParamUp { amount } => *amount = element.runtime[0] as i32,
                EffectRuntime::Ailment { myopia_penalty, .. } => {
                    *myopia_penalty = element.runtime[0] != 0
                }
                EffectRuntime::AutoCure { tracked, end } => {
                    *end = f32::from_bits(element.runtime[0]);
                    *tracked = if element.runtime[1] == 0 {
                        None
                    } else {
                        let index = (element.runtime[1] - 1) as usize;
                        let target = field.elements.get(index).ok_or_else(|| {
                            invalid("field AutoCure pointer is outside its element list")
                        })?;
                        (target.id != 0).then(|| {
                            serial_base.wrapping_add(
                                field.elements[..index]
                                    .iter()
                                    .filter(|other| other.id != 0)
                                    .count() as u64,
                            )
                        })
                    };
                }
                EffectRuntime::AutoCureHp { next, amount } => {
                    *next = f32::from_bits(element.runtime[0]);
                    *amount = element.runtime[1] as i32;
                }
                EffectRuntime::WalkingHp {
                    previous,
                    accumulated,
                } => {
                    *previous = f32::from_bits(element.runtime[0]);
                    *accumulated = f32::from_bits(element.runtime[1]);
                }
                _ => {}
            }
            imported.push(EffectElement {
                serial: serial_base.wrapping_add(imported.len() as u64),
                id: element.id,
                value: element.value,
                runtime,
                buff_blinked: false,
            });
        }
        Ok(imported)
    }

    /// USA AbortSpecialEffect(ID0) also visits owners that never received
    /// BtlStart. Use their retained fields and the same Finish implementation;
    /// callbacks resolve number/instance later, including native NULL results.
    pub(crate) fn abort_field_owner(
        field: &crate::world::special_effects::CharacterEffects,
        frame: EffectFrame,
    ) -> io::Result<EffectOutput> {
        let identity = EffectActor {
            actor: ActorId {
                index: u16::MAX,
                generation: 0,
            },
            character: field.character,
            instance: field.variant,
        };
        let mut manager = Self::default();
        manager.owners.push(EffectOwner {
            identity,
            revision_owner: None,
            revisions: EffectRevisions::default(),
            elements: Self::restore_field_elements(field, frame, 1)?,
        });
        Ok(manager.abort(identity, 0, 0, None, false))
    }

    /// USA38A770 guards each actor's first attachment, not the shared owner.
    /// Every real attachment invokes each element's BtlStart. The additive
    /// bodies2E8C80/2E5F60/2E8530 have no already-hooked guard; Finish still
    /// subtracts once. World initialized gating owns incidental polls.
    pub fn battle_start(
        &mut self,
        subject: &EffectSubject,
        frame: EffectFrame,
    ) -> io::Result<EffectOutput> {
        let mut output = EffectOutput::new([0; 2]);
        self.set_revision_reference(subject.identity, subject.revision_owner, subject.revisions);
        let Some(index) = self
            .owners
            .iter()
            .position(|owner| owner.identity.same_native_owner(subject.identity))
        else {
            return Ok(output);
        };
        let identity = self.owners[index].identity;
        let mut elements = std::mem::take(&mut self.owners[index].elements);
        for element in &mut elements {
            let id = element.id;
            let effect = id & 0xfff;
            // WithBtlUpWindow::BtlStart2E50B0 calls CheckMakeUpWindow(1), which
            // acts only for groups B/D (2E4E8C..2E4EA0) and a live GetBtlChr.
            let window = frame.in_battle && matches!(id >> 12, 11 | 13);
            match &mut element.runtime {
                EffectRuntime::Revision { amount, hooked } => {
                    self.hook_revision(index, effect, *amount, true);
                    *hooked = true;
                    if matches!(effect, 0x40..=0x41 | 0x75) {
                        output.push_owner(
                            identity,
                            EffectCommand::RewardRevisionDelta(reward_delta(effect, *amount, true)),
                        );
                    }
                }
                // ParamUp's vt+14 is 2E50B0 itself; 0x3D is a bare WithBtlUpWindow.
                EffectRuntime::ParamUp { end, .. } | EffectRuntime::LifeSpan { end } => {
                    if window {
                        output.push_owner(
                            identity,
                            EffectCommand::BuffStarted {
                                actor: identity.actor,
                                id,
                                end_time: *end,
                            },
                        );
                    }
                }
                // BtlStart2E8530 calls 2E50B0 before its additive revision.
                EffectRuntime::MoveSpeedUp {
                    amount,
                    end,
                    hooked,
                } => {
                    if window {
                        output.push_owner(
                            identity,
                            EffectCommand::BuffStarted {
                                actor: identity.actor,
                                id,
                                end_time: *end,
                            },
                        );
                    }
                    self.hook_revision(index, effect, *amount as u16 as u32, true);
                    *hooked = true;
                }
                // BtlStart2E7180 only Recalcs the retained owner.
                EffectRuntime::Defence0 { .. } => output.push_owner(
                    identity,
                    EffectCommand::Recalculate {
                        actor: identity.actor,
                    },
                ),
                // BtlStart2E7330 likewise adds without an already-hooked guard.
                EffectRuntime::MoveSpeedDown { hooked, .. } => {
                    self.hook_revision(index, effect, element.value, true);
                    *hooked = true;
                }
                // These are genuine BtlStart callbacks, distinct from raw
                // representation migration (USA2E8A00/2E8870).
                EffectRuntime::AutoCure { end, .. } => *end = -1.0,
                EffectRuntime::AutoCureHp { next, .. }
                | EffectRuntime::AutoCureHp2 { next, .. } => *next = -1.0,
                EffectRuntime::Ailment {
                    ailment,
                    end,
                    threshold,
                    active,
                    ..
                } => {
                    // BtlStart2E9A6C..2E9B44 re-arms +1C = table372FA0[q] +
                    // clock on every attachment unless it is FLT_MAX, then
                    // rewrites threshold +24. Struggle +20 is not touched.
                    if *end != PERMANENT {
                        let duration = ailment_duration(*ailment);
                        *end = if duration == PERMANENT {
                            PERMANENT
                        } else {
                            frame.battle_clock + duration
                        };
                    }
                    *threshold = ailment_threshold(*ailment);
                    *active = frame.in_battle;
                    output.push_owner(
                        identity,
                        EffectCommand::StartAilmentControl {
                            actor: identity.actor,
                            ailment: *ailment,
                            during_setup: frame.during_setup,
                        },
                    );
                }
                _ => {}
            }
        }
        self.owners[index].elements = elements;
        output.push_owner(
            identity,
            EffectCommand::Revisions {
                actor: identity.actor,
                revisions: self.owners[index].revisions,
            },
        );
        Ok(output)
    }

    /// Attack-equipped markers in list order, USA 2DFCA0. The native count can
    /// exceed the written buffer; surface that explicitly instead of reading
    /// unwritten memory or silently dropping gameplay effects.
    pub fn attack_effects(
        &self,
        actor: EffectActor,
        capacity: usize,
    ) -> io::Result<Vec<(u32, u32)>> {
        let effects: Vec<_> = self
            .owner(actor)
            .into_iter()
            .flat_map(|owner| owner.elements.iter())
            .filter_map(|element| match element.id >> 12 {
                5 => Some((element.id & 0xfff, element.value)),
                4 => Some(((element.id & 0xfff) | 0x1000, element.value)),
                _ => None,
            })
            .collect();
        if effects.len() > capacity {
            return Err(invalid(
                "native attack SE count exceeds the 16-entry written buffer",
            ));
        }
        Ok(effects)
    }

    /// Stable list identity. The retained number/instance survives a live
    /// actor's model detach or physical replacement (USA2E55D0).
    pub fn owner_run_keys(&self) -> Vec<EffectOwnerKey> {
        self.owners
            .iter()
            .map(|owner| EffectOwnerKey {
                character: owner.identity.character,
                instance: owner.identity.instance,
            })
            .collect()
    }

    pub fn element_run_serials(&self, key: EffectOwnerKey) -> Vec<u64> {
        self.run_owner_index(key)
            .map(|index| {
                self.owners[index]
                    .elements
                    .iter()
                    .map(|element| element.serial)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn run_owner_index(&self, key: EffectOwnerKey) -> Option<usize> {
        self.owners.iter().position(|owner| {
            owner.identity.character == key.character && owner.identity.instance == key.instance
        })
    }

    /// Run one native callback. The world resolves GetBtlChr afresh and flushes
    /// this output before resolving the next callback's facts. NULL is the
    /// source readiness/Sieve result, not a fabricated actor snapshot.
    pub fn tick_element(
        &mut self,
        key: EffectOwnerKey,
        serial: u64,
        tick: Option<&EffectRunSubject>,
        frame: EffectFrame,
        random: &mut EngineRandom,
    ) -> io::Result<EffectOutput> {
        if !frame.battle_clock.is_finite() {
            return Err(invalid("effect Run requires a finite native battle clock"));
        }
        let mut output = EffectOutput::new([0; 2]);
        let Some(owner_index) = self.run_owner_index(key) else {
            return Ok(output);
        };
        let Some(index) = self.owners[owner_index]
            .elements
            .iter()
            .position(|element| element.serial == serial)
        else {
            return Ok(output);
        };
        if let Some(tick) = tick {
            if !tick.struggle.is_finite() {
                return Err(invalid("ailment struggle is not finite"));
            }
            // Retain native +1C/+20. Only the resolved portable live handle
            // changes when the same number/variant is physically replaced.
            self.owners[owner_index].identity.actor = tick.identity.actor;
            self.owners[owner_index].revision_owner = tick.revision.map(|(owner, _)| owner);
            if let Some((_, revisions)) = tick.revision {
                self.owners[owner_index].revisions = revisions;
            }
        }
        let actor = self.owners[owner_index].identity.actor;
        // USA2E8A48 searches type1..9 before considering list order within
        // that type. Re-read here: an earlier callback may already have cured.
        let first_ailment = (1..=9).find_map(|kind| {
            self.owners[owner_index]
                .elements
                .iter()
                .find(|element| element.id & 0xfff == kind)
                .map(|element| element.serial)
        });
        let element = &mut self.owners[owner_index].elements[index];
        let effect = element.id & 0xfff;
        let mut finished = false;
        let mut cure_all = false;
        match &mut element.runtime {
            // MoveSpeedDown's vt+1C is LifeSpanForBattle::Run2E50D0 itself.
            EffectRuntime::ParamUp { end, .. }
            | EffectRuntime::MoveSpeedUp { end, .. }
            | EffectRuntime::MoveSpeedDown { end, .. }
            | EffectRuntime::LifeSpan { end } => {
                finished = frame.in_battle && *end != PERMANENT && *end <= frame.battle_clock;
                // WithBtlUpWindow calls LifeSpan first and returns immediately
                // on expiry; it cannot create a new blink at that boundary.
                if !finished
                    && matches!(element.id >> 12, 11 | 13)
                    && *end != PERMANENT
                    && !element.buff_blinked
                    && crate::camera_runtime::r5900::sub(*end, 175.0) <= frame.battle_clock
                {
                    if tick.is_some() {
                        output.push(EffectCommand::BuffBlink {
                            actor,
                            id: element.id,
                        });
                    }
                    element.buff_blinked = true;
                }
            }
            EffectRuntime::TimeWindow { amount, active } if *amount != 0 => {
                let next = daylight(frame.world_clock) == (effect == 0x23);
                if next != *active {
                    all_bonus(
                        &mut output,
                        actor,
                        if next { *amount } else { amount.wrapping_neg() },
                        false,
                    );
                    *active = next;
                }
            }
            EffectRuntime::AutoCure { tracked, end } if frame.in_battle => {
                if *end > 0.0 {
                    if first_ailment.is_none() {
                        *end = -1.0;
                        *tracked = None;
                    } else if *tracked != first_ailment {
                        *end = crate::camera_runtime::r5900::add(
                            frame.battle_clock,
                            f32::from_bits(element.value),
                        );
                        *tracked = first_ailment;
                    } else if *end <= frame.battle_clock {
                        cure_all = true;
                        *end = -1.0;
                    }
                } else if first_ailment.is_some() {
                    *end = crate::camera_runtime::r5900::add(
                        frame.battle_clock,
                        f32::from_bits(element.value),
                    );
                    *tracked = first_ailment;
                }
            }
            EffectRuntime::AutoCureHp { next, amount }
                if frame.in_battle && *next < frame.battle_clock =>
            {
                if *next < 0.0 {
                    *next = frame.battle_clock;
                } else if tick.is_some() {
                    output.push(if *amount >= 0 {
                        EffectCommand::CureHp {
                            actor,
                            amount: *amount,
                        }
                    } else {
                        EffectCommand::SpoilHp {
                            actor,
                            amount: amount.wrapping_neg(),
                        }
                    });
                }
                *next = crate::camera_runtime::r5900::add(*next, 60.0);
            }
            EffectRuntime::AutoCureHp2 { end, next } => {
                finished = !frame.in_battle || (*end != PERMANENT && *end <= frame.battle_clock);
                if !finished {
                    if *next < 0.0 {
                        *next = frame.battle_clock;
                    }
                    if *next <= frame.battle_clock {
                        *next = crate::camera_runtime::r5900::add(*next, 20.0);
                        // USA2E87B8 tests GetBtlChr before drawing Random(5).
                        if tick.is_some() {
                            output.push(EffectCommand::CureHp {
                                actor,
                                amount: (random.draw_modulo(5) + 1) as i32,
                            });
                        }
                    }
                }
            }
            EffectRuntime::Ailment {
                ailment,
                end,
                struggle,
                threshold,
                active,
                ..
            } => {
                if !frame.in_battle {
                    *active = false;
                }
                if *active {
                    finished = *end != PERMANENT && *end <= frame.battle_clock;
                    if !finished
                        && matches!(*ailment, 3 | 7)
                        && *threshold > 0.0
                        && frame.battle_running
                        && let Some(tick) = tick
                        && tick.ailment_effective
                        && tick.ailment == *ailment
                    {
                        *struggle = crate::camera_runtime::r5900::add(*struggle, tick.struggle);
                        finished = *struggle >= *threshold;
                        // Reaching the threshold returns before Control.vt40.
                        if !finished && tick.struggle > 0.5 {
                            output.push(EffectCommand::StruggleFeedback { actor });
                        }
                    }
                }
            }
            _ => {}
        }
        if finished {
            self.finish_at(
                owner_index,
                index,
                tick.is_some_and(|tick| tick.attached),
                &mut output,
            );
        }
        if cure_all {
            // The native request uses the retained owner number/instance. Its
            // ordered Abort list is independent of GetBtlChr being non-NULL.
            for kind in 1..=9 {
                for group in [0, 0x9000, 0xb000, 0xe000] {
                    let aborted = self.abort(
                        self.owners[owner_index].identity,
                        group | kind,
                        0xffff,
                        None,
                        tick.is_some_and(|tick| tick.attached),
                    );
                    output.commands.extend(aborted.commands);
                }
            }
        }
        Ok(output)
    }

    /// CureHpWalk's Run counters before its direct PersonalData HP write.
    /// Reset is separate because native2E6418 stores zero after that writer.
    pub(crate) fn walking_hp_run(
        &mut self,
        key: EffectOwnerKey,
        serial: u64,
        distance: f32,
    ) -> io::Result<bool> {
        let Some(owner) = self.run_owner_index(key) else {
            return Ok(false);
        };
        let Some(element) = self.owners[owner]
            .elements
            .iter_mut()
            .find(|element| element.serial == serial)
        else {
            return Ok(false);
        };
        let EffectRuntime::WalkingHp {
            previous,
            accumulated,
        } = &mut element.runtime
        else {
            return Err(invalid("CureHpWalk Run has a different runtime class"));
        };
        Ok(walking_hp_progress(
            previous,
            accumulated,
            f32::from_bits(element.value),
            distance,
        ))
    }
    pub(crate) fn walking_hp_finish_run(
        &mut self,
        key: EffectOwnerKey,
        serial: u64,
    ) -> io::Result<()> {
        let Some(owner) = self.run_owner_index(key) else {
            return Ok(());
        };
        let Some(element) = self.owners[owner]
            .elements
            .iter_mut()
            .find(|element| element.serial == serial)
        else {
            return Ok(());
        };
        let EffectRuntime::WalkingHp { accumulated, .. } = &mut element.runtime else {
            return Err(invalid("CureHpWalk reset has a different runtime class"));
        };
        *accumulated = 0.0;
        Ok(())
    }

    /// Native2E4B48 performs Finish on zero-ID elements even while paused.
    /// This representation has no production zero-ID producer: admission
    /// rejects type0, field import excludes already-finished tombstones, and
    /// abort/replacement/expiration call finish_at before removing the element.
    /// Thus only empty-owner reclamation is deferred here. Reject an unfinished
    /// tombstone instead of silently losing its class-owned inverse hooks.
    pub fn cleanup_finished(&mut self) -> io::Result<()> {
        if self
            .owners
            .iter()
            .any(|owner| owner.elements.iter().any(|element| element.id == 0))
        {
            return Err(invalid(
                "unfinished zero-ID SE violates synchronous Finish ownership",
            ));
        }
        self.owners.retain(|owner| !owner.elements.is_empty());
        Ok(())
    }

    /// Pure ordered adapter used by core callers. Production uses tick_element
    /// with a fresh live read and synchronous flush for every native callback.
    pub fn tick(
        &mut self,
        subjects: &[EffectTickSubject],
        frame: EffectFrame,
        sync: f32,
        random: &mut EngineRandom,
    ) -> io::Result<EffectOutput> {
        if !sync.is_finite() || sync < 0.0 {
            return Err(invalid("effect tick requires finite native timing"));
        }
        let mut output = EffectOutput::new([0; 2]);
        let mut owners = EffectRunList::new(self.owner_run_keys());
        while let Some(key) = owners.next() {
            let tick = subjects.iter().find(|tick| {
                tick.subject.identity.character == key.character
                    && (tick.subject.identity.instance as u8 as u32) == key.instance
            });
            let mut elements = EffectRunList::new(self.element_run_serials(key));
            while let Some(serial) = elements.next() {
                // A pure adapter has no external callback owner. Retain the
                // revision changes made by earlier element Finish hooks rather
                // than reinstalling the caller's initial snapshot every time.
                let revision = self.run_owner_index(key).and_then(|index| {
                    let owner = &self.owners[index];
                    owner
                        .revision_owner
                        .map(|reference| (reference, owner.revisions))
                });
                let facts = tick.map(|tick| EffectRunSubject {
                    identity: tick.subject.identity,
                    attached: tick.subject.attached,
                    revision,
                    ailment: tick.subject.ailment,
                    ailment_effective: tick.ailment_effective,
                    struggle: tick.struggle,
                });
                let result = self.tick_element(key, serial, facts.as_ref(), frame, random)?;
                output.disposition = if result.commands.is_empty() {
                    output.disposition
                } else {
                    EffectDisposition::Applied
                };
                output.commands.extend(result.commands);
                elements.after_callback(self.element_run_serials(key));
            }
            owners.after_callback(self.owner_run_keys());
        }
        self.cleanup_finished()?;
        Ok(output)
    }

    pub fn retained_bytes(&self) -> usize {
        self.owners.capacity() * size_of::<EffectOwner>()
            + self
                .owners
                .iter()
                .map(|owner| owner.elements.capacity() * size_of::<EffectElement>())
                .sum::<usize>()
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.next_serial as u32);
        fold((self.next_serial >> 32) as u32);
        fold(self.owners.len() as u32);
        for owner in &self.owners {
            fold(u32::from(owner.identity.actor.index));
            fold(owner.identity.actor.generation);
            fold(owner.identity.character);
            fold(owner.identity.instance);
            fold(u32::from(owner.revision_owner.is_some()));
            if let Some(reference) = owner.revision_owner {
                fold(u32::from(reference.index));
                fold(reference.generation);
            }
            owner.revisions.fold_digest(fold);
            fold(owner.elements.len() as u32);
            for element in &owner.elements {
                fold(element.serial as u32);
                fold((element.serial >> 32) as u32);
                fold(element.id);
                fold(element.value);
                fold(u32::from(element.buff_blinked));
                match &element.runtime {
                    EffectRuntime::Marker => fold(0),
                    EffectRuntime::ParamUp { stat, amount, end } => {
                        fold(1);
                        fold(*stat as u32);
                        fold(*amount as u32);
                        fold(end.to_bits());
                    }
                    EffectRuntime::AllParamUp { amount } => {
                        fold(2);
                        fold(*amount as u32);
                    }
                    EffectRuntime::TimeWindow { amount, active } => {
                        fold(3);
                        fold(*amount as u32);
                        fold(u32::from(*active));
                    }
                    EffectRuntime::Revision { amount, hooked } => {
                        fold(4);
                        fold(*amount);
                        fold(u32::from(*hooked));
                    }
                    EffectRuntime::MoveSpeedUp {
                        amount,
                        end,
                        hooked,
                    } => {
                        fold(5);
                        fold(*amount as u16 as u32);
                        fold(end.to_bits());
                        fold(u32::from(*hooked));
                    }
                    EffectRuntime::LifeSpan { end } => {
                        fold(6);
                        fold(end.to_bits());
                    }
                    EffectRuntime::Ailment {
                        ailment,
                        end,
                        struggle,
                        threshold,
                        active,
                        myopia_penalty,
                    } => {
                        fold(7);
                        fold(u32::from(*ailment));
                        fold(end.to_bits());
                        fold(struggle.to_bits());
                        fold(threshold.to_bits());
                        fold(u32::from(*active));
                        fold(u32::from(*myopia_penalty));
                    }
                    EffectRuntime::AutoCure { tracked, end } => {
                        fold(8);
                        fold(u32::from(tracked.is_some()));
                        let serial = tracked.unwrap_or(0);
                        fold(serial as u32);
                        fold((serial >> 32) as u32);
                        fold(end.to_bits());
                    }
                    EffectRuntime::AutoCureHp { next, amount } => {
                        fold(9);
                        fold(next.to_bits());
                        fold(*amount as u32);
                    }
                    EffectRuntime::AutoCureHp2 { end, next } => {
                        fold(10);
                        fold(end.to_bits());
                        fold(next.to_bits());
                    }
                    EffectRuntime::WalkingHp {
                        previous,
                        accumulated,
                    } => {
                        fold(11);
                        fold(previous.to_bits());
                        fold(accumulated.to_bits());
                    }
                    EffectRuntime::MoveSpeedDown { end, hooked } => {
                        fold(12);
                        fold(end.to_bits());
                        fold(u32::from(*hooked));
                    }
                    EffectRuntime::Defence0 { applied } => {
                        fold(13);
                        fold(u32::from(*applied));
                    }
                }
            }
        }
    }
}
