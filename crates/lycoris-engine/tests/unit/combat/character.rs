use super::*;
use crate::combat::{action::ActionState, setup::OrderFlags};

fn character(index: u16, number: u32) -> BattleCharacter {
    BattleCharacter::new(
        ActorId {
            index,
            generation: 1,
        },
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
            hp: 100,
            hp_max: 100,
            damage: DamageStats {
                level: 1,
                defence: 10,
                ..DamageStats::default()
            },
            volty: 0,
            ailment: 0,
        },
        ActionState::new(false, [0, 1, 2, 3, 4], 4),
    )
    .unwrap()
}

#[test]
fn volty_carry_survives_caps_and_negative_additions() {
    let mut gauge = VoltyGauge::default();
    gauge.set(100);
    gauge.add(0.75).unwrap();
    assert_eq!(gauge.value, 100);
    assert_eq!(gauge.carry, 0.75);
    gauge.add(-10.9).unwrap();
    assert_eq!(gauge.value, 90);
    assert_eq!(gauge.carry, 0.75);
    gauge.add(0.25).unwrap();
    assert_eq!(gauge.value, 91);
    assert_eq!(gauge.carry, 0.0);
    gauge.set(-50);
    assert_eq!(gauge.value, 0);
    assert_eq!(gauge.carry, 0.0);
    let before = gauge;
    assert!(gauge.add(f32::INFINITY).is_err());
    assert_eq!(gauge, before);
}

#[test]
fn hp_damage_cap_invulnerability_and_already_dead_do_not_draw() {
    let mut c = character(0, 1);
    c.hp = 20000;
    c.hp_max = 20000;
    c.order.flags.0 |= 1 << 23;
    let mut random = EngineRandom::from_seed(7);
    let before = random.clone();
    let hit = c.set_damage(u32::MAX, false, &mut random);
    assert_eq!(hit.displayed, 9999);
    assert_eq!(hit.removed, 0);
    assert_eq!(random, before);
    c.order.flags.0 &= !(1 << 23);
    let hit = c.set_damage(10000, false, &mut random);
    assert_eq!(hit.removed, 9999);
    assert_eq!(c.hp, 10001);
    assert_eq!(random, before);
    c.hp = 0;
    assert_eq!(c.set_damage(50, false, &mut random).removed, 0);
    assert_eq!(random, before);
}

#[test]
fn base_and_shot_hp_virtuals_do_not_mutate_or_roll_survival() {
    let mut c = character(0, 4001);
    c.hp = 1;
    c.hp_max = 1;
    c.hp_writable = false;
    c.investigator_mut();
    c.revisions.stand_hp_one = 100;
    let before = c.clone();
    let mut random = EngineRandom::from_seed(7);
    let expected = random.clone();
    assert!(c.live());
    assert_eq!(c.hp_percent(), 1.0);
    c.set_hp(-1);
    assert_eq!(
        c.set_damage(u32::MAX, false, &mut random),
        HpDamageResult::default()
    );
    assert_eq!(
        c.set_damage(u32::MAX, true, &mut random),
        HpDamageResult::default()
    );
    assert_eq!(c.set_cure(100, true), 0);
    assert_eq!(c.set_cure(100, false), 0);
    assert_eq!(c, before);
    assert_eq!(random, expected);
}

#[test]
fn parameter_targetability_and_liveness_use_the_selected_native_virtuals() {
    let mut c = character(0, 1);
    c.hp = 0;
    assert!(!c.live());
    assert_eq!(c.hp_percent(), 0.0);
    assert!(c.targetable());

    c.hp_writable = false;
    assert!(c.live());
    assert_eq!(c.hp_percent(), 1.0);
    assert!(!c.targetable());

    c.hp_writable = true;
    c.action.untargetable = true;
    assert!(!c.targetable());
    c.action.untargetable = false;
    c.active_effects.insert(0x905d);
    assert!(!c.targetable());
}

#[test]
fn no_ko_effect_undoes_forced_damage_and_keeps_one_normally() {
    let mut c = character(0, 1);
    c.active_effects.insert(0x9060);
    let mut random = EngineRandom::from_seed(7);
    let before = random.clone();
    assert!(!c.set_damage(200, false, &mut random).died);
    assert_eq!(c.hp, 1);
    assert_eq!(random, before);
    c.hp = 25;
    assert!(!c.set_damage(100, true, &mut random).died);
    assert_eq!(c.hp, 25);
    assert_eq!(random, before);
}

#[test]
fn survival_draw_is_lethal_only_and_keeps_native_unsigned_percent() {
    let mut c = character(0, 1);
    c.investigator_mut();
    c.revisions.stand_hp_one = -1;
    let mut random = EngineRandom::from_seed(7);
    let mut expected = random.clone();
    expected.draw();
    let hit = c.set_damage(100, false, &mut random);
    assert!(hit.endured);
    assert!(!hit.died);
    assert_eq!(c.hp, 1);
    assert_eq!(random, expected);
    assert_eq!(c.investigator.unwrap().finish.flags & 1, 1);
    c.hp = 100;
    c.revisions.stand_hp_one = 100;
    let before = random.clone();
    let hit = c.set_damage(200, true, &mut random);
    assert!(hit.died);
    assert_eq!(c.ailment, 10);
    assert_eq!(random, before);
}

#[test]
fn cures_return_actual_restore_and_forced_revive_clears_ko() {
    let mut c = character(0, 1);
    c.hp = 0;
    c.ailment = 10;
    assert_eq!(c.set_cure(100, false), 0);
    assert_eq!(c.ailment, 10);
    assert_eq!(c.set_cure(0, true), 0);
    assert_eq!(c.ailment, 10);
    assert_eq!(c.set_cure(20, true), 20);
    assert_eq!(c.ailment, 0);
    assert_eq!(c.set_cure(u32::MAX, false), 80);
    assert_eq!(c.hp, 100);
}

#[test]
fn set_hp_zero_and_dead_refused_but_signed_nonzero_clamps() {
    let mut c = character(0, 1);
    c.set_hp(0);
    assert_eq!(c.hp, 100);
    c.set_hp(10);
    assert_eq!(c.hp, 10);
    c.set_hp(300);
    assert_eq!(c.hp, 100);
    c.set_hp(-1);
    assert_eq!(c.hp, 0);
    c.set_hp(50);
    assert_eq!(c.hp, 0);
}

#[test]
fn creator_walk_observes_generations_and_refuses_cycles() {
    let mut roster = vec![character(0, 1), character(1, 4000), character(2, 4001)];
    roster[2].owner = Some(roster[1].actor);
    roster[1].owner = Some(roster[0].actor);
    assert_eq!(
        damage_owner_index(&roster, roster[2].actor).unwrap(),
        Some(0)
    );
    roster[1].owner = Some(ActorId {
        index: 0,
        generation: 0,
    });
    assert_eq!(damage_owner_index(&roster, roster[2].actor).unwrap(), None);
    roster[1].owner = Some(roster[2].actor);
    assert!(damage_owner_index(&roster, roster[2].actor).is_err());
}

#[test]
fn deletion_relinks_creator_and_digest_covers_action_collision_and_gauge() {
    let mut c = character(0, 4000);
    let deleted = ActorId {
        index: 1,
        generation: 7,
    };
    let inherited = ActorId {
        index: 2,
        generation: 9,
    };
    c.owner = Some(deleted);
    c.target = Some(deleted);
    c.action.set_rehit_lock(deleted, 100.0);
    c.character_deleted(deleted, Some(inherited));
    assert_eq!(c.owner, Some(inherited));
    assert_eq!(c.target, None);
    assert!(c.action.rehit_locks.is_empty());
    let digest = |c: &BattleCharacter| {
        let mut words = Vec::new();
        c.fold_digest(&mut |word| words.push(word));
        words
    };
    let before = digest(&c);
    let mut changed = c.clone();
    changed.volty.carry = 0.5;
    assert_ne!(digest(&changed), before);
    changed = c.clone();
    changed.action.guard_counter_window = 1.0;
    assert_ne!(digest(&changed), before);
    changed = c.clone();
    changed.collision.attribute = 0x400000;
    assert_ne!(digest(&changed), before);
    assert_eq!(digest(&c.clone()), before);
}

#[test]
fn shared_gauge_writes_preserve_leader_carry_and_dormant_owned_status() {
    let mut roster = vec![character(0, 1), character(1, 2), character(2, 3)];
    roster[1].owned_volty.set(7);
    roster[1].volty_reference = Some(roster[0].actor);
    roster[2].owned_volty.set(9);
    roster[2].volty_reference = Some(roster[0].actor);
    add_shared_volty(&mut roster, 1, 0.6).unwrap();
    add_shared_volty(&mut roster, 2, 0.6).unwrap();
    assert!(roster.iter().all(|character| character.volty.value == 1));
    assert_eq!(roster[0].owned_volty, roster[0].volty);
    assert_eq!(roster[1].owned_volty.value, 7);
    assert_eq!(roster[2].owned_volty.value, 9);
    assert_eq!(roster[0].volty.carry, (0.6f32 + 0.6) - 1.0);
    let retired = ActorId {
        index: 99,
        generation: 7,
    };
    for character in &mut roster {
        character.volty_reference = Some(retired);
        character.volty.set(0);
    }
    add_shared_volty(&mut roster, 0, 0.6).unwrap();
    add_shared_volty(&mut roster, 1, 0.6).unwrap();
    assert!(
        roster
            .iter()
            .all(|character| character.volty == roster[0].volty)
    );
    assert_eq!(roster[0].volty.value, 1);
}

#[test]
fn base_parameter_virtual_skips_addition_but_shared_status_remains_live() {
    let mut roster = vec![character(0, 1), character(1, 2)];
    roster[0].owned_volty.set(7);
    roster[0].volty.set(0);
    roster[0].volty_enabled = false;
    roster[1].volty_reference = Some(roster[0].actor);
    add_shared_volty(&mut roster, 0, 50.0).unwrap();
    assert_eq!(roster[0].owned_volty.value, 7);
    add_shared_volty(&mut roster, 1, 2.5).unwrap();
    assert_eq!(roster[0].owned_volty.value, 9);
    assert_eq!(roster[0].owned_volty.carry, 0.5);
    assert_eq!(roster[0].volty.value, 0);
    assert_eq!(roster[1].volty, roster[0].owned_volty);
}

#[test]
fn volty_conversions_preserve_ee_integer_saturation_and_rtz_float_endpoints() {
    for (bits, whole) in [
        (0x3ffe_b852, 1),
        (0xbffe_b852, -1),
        (0x4eff_ffff, 2_147_483_520),
        (0x4f00_0000, i32::MAX),
        (0xcf00_0000, i32::MIN),
        (0xcf00_0001, i32::MIN),
    ] {
        assert_eq!(volty_integer(f32::from_bits(bits)).unwrap(), whole);
    }
    for (word, bits) in [
        (16_777_219, 0x4b80_0001),
        (-16_777_219, 0xcb80_0001),
        (i32::MAX, 0x4eff_ffff),
        (-i32::MAX, 0xceff_ffff),
        (i32::MIN, 0xcf00_0000),
    ] {
        assert_eq!(volty_float(word).to_bits(), bits);
    }
    assert!(volty_integer(f32::INFINITY).is_err());
    assert!(volty_integer(f32::NAN).is_err());
}

#[test]
fn volty_addition_wraps_the_native_word_before_clamp_and_keeps_overflow_carry() {
    let mut gauge = VoltyGauge {
        value: 50,
        carry: 0.75,
    };
    // CVT.W.S(2^31)=INT_MAX; ADDU(50,INT_MAX) is negative, and
    // CVT.S.W(INT_MAX)=2^31-128. Native therefore writes gauge 0/carry 128.
    gauge.add(f32::from_bits(0x4f00_0000)).unwrap();
    assert_eq!(
        gauge,
        VoltyGauge {
            value: 0,
            carry: 128.0
        }
    );
    gauge.add(1.25).unwrap();
    assert_eq!(
        gauge,
        VoltyGauge {
            value: 100,
            carry: 0.25
        }
    );
    gauge.add(f32::from_bits(0xcf00_0000)).unwrap();
    assert_eq!(
        gauge,
        VoltyGauge {
            value: 0,
            carry: 0.25
        }
    );
    let before = gauge;
    assert!(gauge.add(f32::INFINITY).is_err());
    assert!(gauge.add(f32::NAN).is_err());
    assert_eq!(gauge, before);
}

#[test]
fn started_special_sets_finish_byte0_and_only_normal_attacks_set_their_bit() -> std::io::Result<()>
{
    use crate::combat::action::ActionEffect;
    // ChangeStatus USA 0x396F70..0x396FAC; finish code 0x1A reads both.
    let start = |index, special| [ActionEffect::AttackStarted { index, special }];
    let mut c = character(0, 1);
    c.investigator_mut();
    c.apply_action_effects(&start(4, true))?;
    let finish = c.investigator.unwrap().finish;
    assert_eq!((finish.flags, finish.used_attacks), (0x10, 0));
    c.apply_action_effects(&start(4, false))?;
    let finish = c.investigator.unwrap().finish;
    assert_eq!((finish.flags, finish.used_attacks), (0x10, 1 << 4));
    Ok(())
}
