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
fn forced_damage_is_a_signed_wrapping_add_of_the_negated_amount() {
    // The amount is negated and added as 32-bit words: forced 0xFFFFFFFF adds
    // one, then the maximum is stored when the sum is above it.
    let mut c = character(0, 1);
    c.hp = 50;
    let mut random = EngineRandom::from_seed(7);
    let hit = c.set_damage(u32::MAX, true, &mut random);
    assert_eq!(c.hp, 51);
    assert_eq!(hit.removed, 0);
    c.hp = 100;
    c.set_damage(u32::MAX - 9, true, &mut random);
    assert_eq!(c.hp, 100);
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
fn survival_draw_is_lethal_only_and_keeps_an_unsigned_percent() {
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
    c.ailment = 6;
    let hit = c.set_damage(200, true, &mut random);
    assert!(hit.died);
    // The KO state belongs to the caller, after the ailment effects end.
    assert_eq!(c.ailment, 6);
    assert_eq!(random, before);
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
fn volty_addition_wraps_the_word_before_clamp_and_keeps_overflow_carry() {
    let mut gauge = VoltyGauge {
        value: 50,
        carry: 0.75,
    };
    // CVT.W.S(2^31)=INT_MAX; ADDU(50,INT_MAX) is negative, and
    // CVT.S.W(INT_MAX)=2^31-128. The game therefore writes gauge 0/carry 128.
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
fn each_attack_of_a_chain_is_checked_for_a_miss() {
    let mut c = character(0, 1);
    c.investigator_mut().current_chain = 1;
    c.attack_hit_times = 2;
    c.apply_action_effects(&[ActionEffect::AttackFinished {
        special: false,
        chain_ended: false,
    }])
    .unwrap();
    let investigator = c.investigator.unwrap();
    assert_eq!(investigator.finish.flags & 6, 0);
    assert_eq!(investigator.current_chain, 1);
    assert_eq!(c.attack_hit_times, 0);

    c.apply_action_effects(&[ActionEffect::AttackFinished {
        special: false,
        chain_ended: true,
    }])
    .unwrap();
    let investigator = c.investigator.unwrap();
    assert_eq!(investigator.finish.flags & 6, 2);
    assert_eq!(investigator.current_chain, 0);
}
