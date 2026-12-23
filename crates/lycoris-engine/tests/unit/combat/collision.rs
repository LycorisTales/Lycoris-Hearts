use super::*;
use crate::combat::{
    action::{ActionState, GrabState},
    character::CharacterParameters,
    damage::DamageStats,
    setup::{BattleOrder, OrderFlags},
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
fn attack() -> RuntimeAttack {
    RuntimeAttack {
        damage: DamageAttack {
            power: 1.0,
            damage_type: 1,
            flags: 0,
            element: 0,
            attack_class: 0,
            sure_hit: false,
        },
        collision_attribute: 12,
        target_filter: 3,
        stop_range: 40.0,
        reach: 50.0,
        launch_angle: 0.0,
        attack_angle: 0.0,
        knockback: 0.0,
        rehit_lock: 10.0,
        hit_stop: 0.0,
        blow: false,
        hit_sound: 0xffff,
        hit_effect_character: 4001,
        hit_effect_number: 1,
        script: 0,
        runtime_set_flag: 0,
        add_effects: Vec::new(),
    }
}

fn request() -> HitRequest {
    HitRequest {
        attacker: actor(0),
        victim: actor(1),
        attack: attack(),
        point: [1.0, 2.0, 3.0],
        volty_index: None,
        equipment_effects: Vec::new(),
        kh2_percent: None,
    }
}
fn words(draws: &[u32]) -> EngineRandom {
    let mut table = [0; crate::rng::TABLE_WORDS];
    table[2..2 + draws.len()].copy_from_slice(draws);
    EngineRandom::from_state(table, 1).unwrap()
}
fn consumed(random: &EngineRandom, initial: &EngineRandom, count: usize) {
    let mut expected = initial.clone();
    for _ in 0..count {
        expected.draw();
    }
    assert_eq!(random, &expected);
}
fn roster() -> Vec<BattleCharacter> {
    vec![character(0, 1, 0), character(1, 1000, 1)]
}

#[test]
fn invincible_refusal_consumes_nothing_and_volty_bypasses_it() {
    let mut rows = roster();
    rows[1].action.status_invincibility = 1;
    let initial = words(&[0, 0, 0, 0]);
    let mut random = initial.clone();
    let outcome = resolve_hit(
        &mut rows,
        &request(),
        HitFacts::default(),
        &mut random,
        &mut NoHitEffects,
    )
    .unwrap();
    assert_eq!(outcome.disposition, HitDisposition::Invincible);
    assert_eq!(rows[1].hp, 1000);
    assert_eq!(random, initial);
    let mut hit = request();
    hit.volty_index = Some(0);
    let outcome = resolve_hit(
        &mut rows,
        &hit,
        HitFacts::default(),
        &mut random,
        &mut NoHitEffects,
    )
    .unwrap();
    assert_eq!(outcome.disposition, HitDisposition::Hit);
    assert!(outcome.damage > 0);
    assert!(rows[1].hp < 1000);
}

#[test]
fn miss_locks_but_skips_all_records_counters_and_chains() {
    let mut rows = roster();
    rows[1].damage_stats.avoidance = 101;
    let initial = words(&[0, 99]);
    let mut random = initial.clone();
    let outcome = resolve_hit(
        &mut rows,
        &request(),
        HitFacts::default(),
        &mut random,
        &mut NoHitEffects,
    )
    .unwrap();
    assert_eq!(outcome.disposition, HitDisposition::Miss);
    consumed(&random, &initial, 2);
    assert_eq!(rows[1].hp, 1000);
    assert_eq!(rows[0].last_attack, None);
    assert_eq!(rows[1].last_damage, None);
    assert_eq!(rows[0].attack_hit_times, 0);
    assert_eq!(rows[1].damage_times_for_script, 0);
    assert_eq!(rows[1].action.damage_chain, 0);
    assert_eq!(rows[1].action.rehit_locks.len(), 1);
    assert!(outcome.events.contains(&HitEvent::HitSound(0x11)));
    assert!(
        !outcome
            .events
            .iter()
            .any(|event| matches!(event, HitEvent::HitMark { .. }))
    );
}

#[test]
fn critical_product_is_chopped_before_integer_conversion() {
    let mut rows = roster();
    let mut hit = request();
    hit.attack.damage.power = 0.22;
    let mut rng = words(&[0, 0, 0, 99, 99]);
    let result = resolve_hit(
        &mut rows,
        &hit,
        HitFacts::default(),
        &mut rng,
        &mut NoHitEffects,
    )
    .unwrap();
    assert!(result.critical_bonus_applied);
    // Five times the stored multiplier produces 0x40df_ffff.
    assert_eq!(result.damage, 6);
}

#[test]
fn critical_multiplier_applies_once_per_swing_with_fixed_rng_order() {
    let mut rows = roster();
    // Draw order: hit-back, physical hit, random float, critical, low-damage voice.
    // The critical branch is ratio difference + roll >=95.
    let initial = words(&[0, 0, 0, 99, 99]);
    let mut random = initial.clone();
    let first = resolve_hit(
        &mut rows,
        &request(),
        HitFacts::default(),
        &mut random,
        &mut NoHitEffects,
    )
    .unwrap();
    assert!(first.critical);
    assert!(first.critical_bonus_applied);
    assert_eq!(first.damage, 33);
    consumed(&random, &initial, 5);
    rows[1].action.rehit_locks.clear();
    random = initial.clone();
    let second = resolve_hit(
        &mut rows,
        &request(),
        HitFacts::default(),
        &mut random,
        &mut NoHitEffects,
    )
    .unwrap();
    assert!(second.critical);
    assert!(!second.critical_bonus_applied);
    assert_eq!(second.damage, 24);
    consumed(&random, &initial, 5);
}

struct RejectEffect;
impl HitEffects for RejectEffect {
    fn execute(
        &mut self,
        _: HitEffectRequest,
        _: &mut [BattleCharacter],
        _: &mut EngineRandom,
    ) -> io::Result<u32> {
        Err(invalid("rejected prepared effect"))
    }
}
#[test]
fn malformed_or_failed_effect_does_not_publish_rng_hp_or_records() {
    let mut rows = roster();
    let before = rows.clone();
    let initial = words(&[0, 0, 99, 0]);
    let mut random = initial.clone();
    let mut hit = request();
    hit.attack
        .add_effects
        .push(ApcAddEffect { id: 1, value: 0 });
    assert!(
        resolve_hit(
            &mut rows,
            &hit,
            HitFacts::default(),
            &mut random,
            &mut RejectEffect
        )
        .is_err()
    );
    assert_eq!(rows, before);
    assert_eq!(random, initial);
    hit.attack.damage.power = f32::NAN;
    assert!(
        resolve_hit(
            &mut rows,
            &hit,
            HitFacts::default(),
            &mut random,
            &mut NoHitEffects
        )
        .is_err()
    );
    assert_eq!(rows, before);
    assert_eq!(random, initial);
}

struct Geometry {
    seen: Vec<(ActorId, bool, [f32; 3])>,
    centre: [f32; 3],
}
impl HitGeometry for Geometry {
    fn overlaps(
        &mut self,
        _: ActorId,
        victim: ActorId,
        use_y: bool,
        attack_mask: u32,
        hurt_mask: u32,
    ) -> bool {
        assert_eq!((attack_mask, hurt_mask), (0x0c, 0x20));
        self.seen.push((victim, use_y, self.centre));
        true
    }
    fn shortest_point(&mut self, _: ActorId, centre: [f32; 3], _: u32) -> [f32; 3] {
        self.centre = centre;
        centre
    }
}
#[test]
fn candidate_order_is_pool_order_and_sieve_excludes_holders() {
    let mut rows = vec![
        character(3, 1003, 1),
        character(0, 1, 0),
        character(2, 1002, 1),
        character(1, 1001, 1),
    ];
    rows[1].current_attack = Some(attack());
    rows[2].action.grab = Some(GrabState {
        victim: actor(3),
        remaining: 10.0,
    });
    rows[0].held_by = Some(actor(2)); // Hurt disabling belongs to the geometry owner.
    let source = CollisionSource {
        actor: actor(0),
        state: CollisionState {
            attribute: 0x400000,
            parameter_owner: Some(actor(0)),
            node_four: Some([4.0, 5.0, 6.0]),
            ..CollisionState::default()
        },
        position: [0.0; 3],
    };
    let mut geometry = Geometry {
        seen: Vec::new(),
        centre: [0.0; 3],
    };
    let result = collect_candidates(&rows, source, &mut geometry).unwrap();
    assert_eq!(
        result
            .iter()
            .map(|candidate| candidate.victim.index)
            .collect::<Vec<_>>(),
        vec![1, 3]
    );
    assert!(geometry.seen.iter().all(|row| row.1));
    assert_eq!(result[0].point, [4.0, 5.0, 6.0]);
}

#[test]
fn confusion_replaces_team_filter_with_creator_exclusion() {
    let mut rows = vec![
        character(0, 1, 0),
        character(1, 2000, 0),
        character(2, 2, 0),
        character(3, 1000, 1),
    ];
    rows[0].ailment = 2;
    rows[0].current_attack = Some(attack());
    rows[1].owner = Some(actor(0));
    let source = CollisionSource {
        actor: actor(0),
        state: CollisionState {
            attribute: 0x400000,
            parameter_owner: Some(actor(0)),
            ..CollisionState::default()
        },
        position: [0.0; 3],
    };
    let mut geometry = Geometry {
        seen: Vec::new(),
        centre: [0.0; 3],
    };
    let result = collect_candidates(&rows, source, &mut geometry).unwrap();
    assert_eq!(
        result
            .iter()
            .map(|candidate| candidate.victim.index)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
}

#[test]
fn successful_damage_sets_inertia_then_requests_motion_without_knockback_restart() {
    let mut rows = roster();
    rows[1].action.kind = 1;
    rows[1].action.base_status = 1;
    rows[1].action.fake_death = true;
    let mut hit = request();
    hit.attack.damage.flags = 1;
    hit.attack.knockback = 20.0;
    let facts = HitFacts {
        reaction_motions: ReactionMotions {
            damage: [true, false],
            down: [false, false],
            ..ReactionMotions::default()
        },
        ..HitFacts::default()
    };
    let outcome = resolve_hit(
        &mut rows,
        &hit,
        facts,
        &mut words(&[99, 0, 99, 99, 99]),
        &mut NoHitEffects,
    )
    .unwrap();
    let inertia = outcome
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                HitEvent::Inertia {
                    magnitude: 20.0,
                    ..
                }
            )
        })
        .unwrap();
    let motion = outcome
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                HitEvent::Motion {
                    effect: ActionEffect::MotionRequest {
                        motion: 16,
                        action_kind: 16,
                        ..
                    },
                    ..
                }
            )
        })
        .unwrap();
    assert!(inertia < motion);
    assert!(
        !outcome
            .events
            .iter()
            .any(|event| matches!(event, HitEvent::Knockback { .. }))
    );
    assert_eq!(rows[1].action.kind, 1);
    assert!(rows[1].action.no_down_freeze);
    assert_eq!(rows[1].action.pending_kind, Some(17));
    assert!(!rows[1].action.fake_death);
}

#[test]
fn damage_yaw_follows_the_hit_side_even_when_the_clip_falls_back() {
    // The victim faces along the hit (side 1), but only the side-0 clip exists.
    let mut rows = roster();
    rows[1].action.kind = 1;
    rows[1].action.base_status = 1;
    let direction = hit_direction(&rows[1], &rows[0], false);
    rows[1].yaw = direction;
    let mut hit = request();
    hit.attack.damage.flags = 1;
    let facts = HitFacts {
        reaction_motions: ReactionMotions {
            damage: [true, false],
            ..ReactionMotions::default()
        },
        ..HitFacts::default()
    };
    let outcome = resolve_hit(
        &mut rows,
        &hit,
        facts,
        &mut words(&[99, 0, 99, 99, 99]),
        &mut NoHitEffects,
    )
    .unwrap();
    assert!(outcome.events.iter().any(|event| matches!(
        event,
        HitEvent::Motion {
            effect: ActionEffect::MotionRequest { motion: 16, .. },
            ..
        }
    )));
    assert_eq!(rows[1].action.damage_side, 0);
    assert_eq!(rows[1].action.damage_yaw, direction);
}

/// Accepts every special effect without changing anything (the cure arm runs
/// a cleared ailment through the effect owner).
struct AcceptEffects;
impl HitEffects for AcceptEffects {
    fn execute(
        &mut self,
        _: HitEffectRequest,
        _: &mut [BattleCharacter],
        _: &mut EngineRandom,
    ) -> io::Result<u32> {
        Ok(0)
    }
}

/// The draws one cure-by-damage hit takes from the shared RNG, for a victim
/// whose ailment is `elapsed` frames old.
fn cure_draws(elapsed: f32) -> usize {
    let mut rows = roster();
    rows[1].ailment = 2;
    rows[1].ailment_elapsed = elapsed;
    let mut hit = request();
    hit.attack.damage.flags = 1;
    let initial = words(&[0, 0, 0, 99, 99]);
    let mut random = initial.clone();
    let outcome = resolve_hit(
        &mut rows,
        &hit,
        HitFacts::default(),
        &mut random,
        &mut AcceptEffects,
    )
    .unwrap();
    assert!(
        outcome
            .events
            .iter()
            .any(|event| matches!(event, HitEvent::ClearAilment { .. }))
    );
    let mut probe = initial;
    for count in 0..64 {
        if probe == random {
            return count;
        }
        probe.draw();
    }
    panic!("draw count exceeds the probe bound");
}

#[test]
fn cure_by_damage_rolls_even_when_the_reaction_is_damage() {
    // Damage: the cure flag starts as reaction==2, then a
    // separate Random(100) < 25 is drawn for any non-Volty hit whose
    // ailment is at least 180 old.
    assert_eq!(cure_draws(180.0), cure_draws(0.0) + 1);
}

#[test]
fn cure_by_damage_rolls_when_no_control_is_left() {
    // With its control deleted, an ailment that stayed counts as long past.
    assert_eq!(cure_draws(f32::MAX), cure_draws(180.0));
}

#[test]
fn low_damage_victim_voice_compares_damage_unsigned() {
    // Damage: `sltu damage, HPMax/20`. A negative damage
    // (alleviation above 100) is a huge unsigned value: no roll, no 0xD5.
    let mut rows = roster();
    rows[1].order.flags = OrderFlags(1 << 23);
    rows[1].revisions.elemental_alleviation[0] = 200;
    let outcome = resolve_hit(
        &mut rows,
        &request(),
        HitFacts::default(),
        &mut words(&[]),
        &mut NoHitEffects,
    )
    .unwrap();
    assert_eq!(rows[1].hp, 1000);
    assert!(
        !outcome
            .events
            .iter()
            .any(|event| matches!(event, HitEvent::Conversation { id: 0xd5, .. }))
    );
}

#[test]
fn hit_direction_uses_the_libm_atan2f_on_ee_differences() {
    // Damage: `sub.s`, then atan2f.
    let mut rows = roster();
    rows[0].position = [1.0, 0.0, 2.0];
    rows[1].position = [4.0, 0.0, 6.0];
    assert_eq!(
        hit_direction(&rows[1], &rows[0], false).to_bits(),
        crate::world::fall_ground::atan2f(3.0, 4.0).to_bits()
    );
    // `add.s` truncates pi + 1: 0x408487ED, where IEEE rounding to
    // even would give 0x408487EE.
    rows[1].yaw = 1.0;
    assert_eq!(
        hit_direction(&rows[1], &rows[0], true).to_bits(),
        0x4084_87ed
    );
}

#[test]
fn one_hit_adds_both_rewards_sequentially_to_a_shared_team_gauge() {
    let mut rows = roster();
    rows[1].volty_reference = Some(actor(0));
    rows[0].revisions.volty_up = 50;
    rows[1].revisions.volty_up = 25;
    resolve_hit(
        &mut rows,
        &request(),
        HitFacts::default(),
        &mut words(&[0, 0, 0, 99, 99]),
        &mut NoHitEffects,
    )
    .unwrap();
    assert_eq!(rows[0].volty, rows[1].volty);
    assert_eq!(rows[0].volty.value, 4);
    assert_eq!(rows[0].volty.carry, 0.0);
    assert_eq!(rows[0].owned_volty, rows[0].volty);
    assert_eq!(rows[1].owned_volty.value, 0);
}

#[test]
fn death_while_frozen_lifts_the_freeze_before_the_ex_die_motion() {
    let mut rows = roster();
    rows[1].hp = 1;
    rows[1].ailment = 3;
    rows[1].action.freeze_flags = 2;
    let facts = HitFacts {
        reaction_motions: ReactionMotions {
            ex_die: true,
            damage: [true, true],
            down: [true, true],
            ..ReactionMotions::default()
        },
        ..HitFacts::default()
    };
    let outcome = resolve_hit(
        &mut rows,
        &request(),
        facts,
        &mut words(&[99, 0, 99, 99, 99]),
        &mut AcceptEffects,
    )
    .unwrap();
    assert!(outcome.died);
    let action = &rows[1].action;
    assert_eq!(action.freeze_flags, 0);
    assert!(action.unfreeze_requested);
    assert_eq!(
        (
            action.priority_floor,
            action.pending_kind,
            action.dying_stage
        ),
        (Some(18), Some(0), 0)
    );
    let motions = outcome
        .events
        .iter()
        .filter_map(|event| match event {
            HitEvent::Motion { effect, .. } => Some(*effect),
            _ => None,
        })
        .filter_map(|effect| match effect {
            ActionEffect::MotionRequest {
                motion,
                action_kind,
                ..
            } => Some((motion, action_kind)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(motions, [(19, 18)]);
}

#[test]
fn cure_by_damage_lifts_a_freeze_before_the_damage_reaction() {
    let mut rows = roster();
    rows[1].ailment = 3;
    rows[1].action.freeze_flags = 2;
    let mut hit = request();
    hit.attack.damage.flags = 1;
    let facts = HitFacts {
        reaction_motions: ReactionMotions {
            damage: [true, true],
            down: [true, true],
            ..ReactionMotions::default()
        },
        ..HitFacts::default()
    };
    let outcome = resolve_hit(
        &mut rows,
        &hit,
        facts,
        &mut words(&[99, 0, 99, 99, 99]),
        &mut AcceptEffects,
    )
    .unwrap();
    assert!(!outcome.died);
    // These effects run no finish, so the ailment itself stays; the freeze
    // lifts with the cure.
    assert_eq!((rows[1].ailment, rows[1].action.freeze_flags), (3, 0));
    assert!(
        outcome
            .events
            .iter()
            .any(|event| matches!(event, HitEvent::ClearAilment { .. }))
    );
    let damaged = outcome.events.iter().any(|event| {
        matches!(
            event,
            HitEvent::Motion {
                effect: ActionEffect::MotionRequest {
                    action_kind: 16,
                    ..
                },
                ..
            }
        )
    });
    assert!(damaged);
}

/// A small hit on a big victim: under 5 % of its max HP.
fn big_victim_bend(kh2: Option<(u8, f32)>, counter: f32, chain: u32) -> (bool, f32) {
    let mut rows = roster();
    rows[1].hp_max = 100_000;
    rows[1].hp = 100_000;
    rows[1].action.kind = 1;
    rows[1].action.base_status = 1;
    rows[1].action.kh2_revenge = counter;
    rows[1].action.damage_chain = chain;
    let facts = HitFacts {
        reaction_motions: ReactionMotions {
            bend: [true, true],
            ..ReactionMotions::default()
        },
        kh2_revenge: kh2,
        ..HitFacts::default()
    };
    let outcome = resolve_hit(
        &mut rows,
        &request(),
        facts,
        &mut words(&[99, 0, 99, 99, 99, 99, 99, 99]),
        &mut NoHitEffects,
    )
    .unwrap();
    let bent = outcome.events.iter().any(|event| {
        matches!(
            event,
            HitEvent::Motion {
                effect: ActionEffect::MotionRequest {
                    action_kind: 15,
                    ..
                },
                ..
            }
        )
    });
    (bent, rows[1].action.kh2_revenge)
}

#[test]
fn kh2_hits_skip_the_five_percent_rule_and_stop_flinching_at_the_revenge_limit() {
    // Radiata's rule: too small a hit does not bend.
    assert!(!big_victim_bend(None, 0.0, 0).0);
    // A KH2 hit bends and raises the counter by its value.
    assert_eq!(big_victim_bend(Some((8, 100.0)), 0.0, 0), (true, 8.0));
    // At the limit it lands without a flinch, and still counts.
    assert_eq!(big_victim_bend(Some((8, 100.0)), 100.0, 0), (false, 108.0));
    assert_eq!(big_victim_bend(Some((8, 200.0)), 100.0, 0), (true, 108.0));
    // Past Radiata's seven-hit chain cap a KH2 hit still bends.
    assert!(big_victim_bend(Some((8, 100.0)), 0.0, 9).0);
}

#[test]
fn keyblade_swing_resists_light_flinches_without_reducing_damage() {
    let hit = |swing: bool, max_hp: u32, knockdown: bool| {
        let mut rows = vec![character(0, 1000, 1), character(1, 1, 0)];
        rows[1].hp = max_hp;
        rows[1].hp_max = max_hp;
        rows[1].action.kind = 4;
        let mut strike = request();
        strike.attack.damage.flags = u8::from(knockdown);
        let facts = HitFacts {
            keyblade_swing: swing,
            reaction_motions: ReactionMotions {
                bend: [true, true],
                damage: [true, true],
                ..Default::default()
            },
            ..Default::default()
        };
        let result = resolve_hit(
            &mut rows,
            &strike,
            facts,
            &mut words(&[99, 0, 99, 99, 99, 99, 99, 99]),
            &mut NoHitEffects,
        )
        .unwrap();
        (result, rows[1].hp, rows[1].action.kind)
    };
    let damage = hit(false, 100_000, false).0.damage;
    assert!(damage > 0);
    let hp = damage * 10;
    let ordinary = hit(false, hp, false);
    let swing = hit(true, hp, false);
    assert_eq!(ordinary.0.reaction, Reaction::Bend);
    assert_eq!(swing.0.reaction, Reaction::None);
    assert_eq!(swing.2, 4);
    assert_eq!(swing.1, ordinary.1);
    assert_eq!(swing.1, hp - damage);
    assert_eq!(hit(true, damage * 5, false).0.reaction, Reaction::Bend);
    assert_eq!(hit(true, hp, true).0.reaction, Reaction::Damage);
}
