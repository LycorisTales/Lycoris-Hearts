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
        hit_sound: 0xffff,
        hit_effect_character: 4001,
        hit_effect_number: 1,
        script: 0,
        runtime_set_flag: 0,
        add_effects: Vec::new(),
    }
}

#[test]
fn physical_attack_retains_its_distinct_native_collision_attribute_byte() -> io::Result<()> {
    let mut bytes = vec![0; 16 + 0x3c];
    bytes[2] = 1;
    bytes[6] = 0;
    bytes[7] = 3;
    bytes[16 + 0x0e] = 12;
    bytes[16 + 0x0f] = 1;
    bytes[16 + 0x14..16 + 0x18].copy_from_slice(&1.0f32.to_le_bytes());
    let (set, _) = ApcSet::parse(&bytes, 1)?;
    let attack = RuntimeAttack::from_apc(&set, set.parameter(0).unwrap())?;
    assert_eq!(attack.damage.attack_class, 0);
    assert_eq!(attack.collision_attribute, 12);
    assert_eq!(
        (u32::from(attack.collision_attribute) >> 2) << 22,
        0x00c0_0000
    );
    assert_eq!(RuntimeAttack::native_dummy().collision_attribute, 0);
    Ok(())
}

#[test]
fn retail_jack_break_keeps_its_event_script_separate_from_the_effect_character() -> io::Result<()> {
    // Original USA disc183, Jack APC group[0,0,1], set12 at0xBC. Native
    // Attach385DF0..385E0C maps header+A to set+C, read by Break3CF5BC;
    // header+8 maps to set+E. The actual action archive has script15 and
    // no script0. Only the nine parameter bodies below are synthetic.
    let header = [
        0x0c, 0x00, 0x09, 0x00, 0x00, 0x00, 0x02, 0x03, 0x00, 0x00, 0x0f, 0x00, 0x00, 0x00, 0x00,
        0x00,
    ];
    let mut bytes = header.to_vec();
    for index in 0..header[2] {
        let mut parameter = [0; 0x3c];
        parameter[0] = index;
        bytes.extend_from_slice(&parameter);
    }
    let (set, _) = ApcSet::parse(&bytes, 9)?;
    assert_eq!((set.id, set.value_08, set.value_0a), (12, 0, 15));
    let attack = RuntimeAttack::from_apc(&set, set.parameter(0).unwrap())?;
    assert_eq!(attack.script, 15);
    assert_eq!(attack.properties().script, 15);

    // Tactics/effect characters use the independent u16 field. Changing it
    // cannot replace the script byte, and a zero script still stays zero.
    bytes[8..10].copy_from_slice(&4043u16.to_le_bytes());
    let (set, _) = ApcSet::parse(&bytes, 9)?;
    assert_eq!(set.value_08, 4043);
    assert_eq!(
        RuntimeAttack::from_apc(&set, set.parameter(0).unwrap())?.script,
        15
    );
    bytes[10] = 0;
    let (set, _) = ApcSet::parse(&bytes, 9)?;
    assert_eq!(
        set.value_08, 4043,
        "immutable source retains the original field"
    );
    assert_eq!(
        RuntimeAttack::from_apc(&set, set.parameter(0).unwrap())?.script,
        0
    );
    Ok(())
}

fn request() -> HitRequest {
    HitRequest {
        attacker: actor(0),
        victim: actor(1),
        attack: attack(),
        point: [1.0, 2.0, 3.0],
        volty_index: None,
        equipment_effects: Vec::new(),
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
fn hp_feedback_preserves_low_hp_and_new_death_as_distinct_native_results() -> io::Result<()> {
    for (damage, died, low_hp) in [(850.0, false, true), (1000.0, true, false)] {
        let mut rows = roster();
        let mut request = request();
        request.attack.damage.damage_type = 4;
        request.attack.damage.power = damage;
        let outcome = resolve_hit(
            &mut rows,
            &request,
            HitFacts::default(),
            &mut words(&[0; 8]),
            &mut NoHitEffects,
        )?;
        assert!(outcome.events.iter().any(|event| matches!(event,
            HitEvent::HpDamage { victim, died: actual_death, low_hp: actual_low, .. }
            if *victim == actor(1) && *actual_death == died && *actual_low == low_hp
        )));
    }
    Ok(())
}

#[test]
fn missing_parameter_keeps_the_global_dummy_set_and_zero_runtime_flag() {
    let mut header = [0; 16];
    header[3] = 4;
    header[6] = 10;
    header[7] = 1;
    header[8..10].copy_from_slice(&99u16.to_le_bytes());
    header[10] = 1;
    let (set, _) = ApcSet::parse(&header, 0).unwrap();
    let dummy = RuntimeAttack::from_set_dummy(&set);
    assert_eq!(dummy, RuntimeAttack::native_dummy());
    assert_eq!(dummy.damage.element, 0);
    assert_eq!(dummy.damage.attack_class, 0);
    assert_eq!(dummy.target_filter, 3);
    assert_eq!(dummy.runtime_set_flag, 0);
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
fn immune_branch_draws_nohitback_only_but_records_hit_and_mark() {
    let mut rows = roster();
    rows[1].revisions.futile_attack = 1;
    let initial = words(&[99]);
    let mut random = initial.clone();
    let outcome = resolve_hit(
        &mut rows,
        &request(),
        HitFacts::default(),
        &mut random,
        &mut NoHitEffects,
    )
    .unwrap();
    assert_eq!(outcome.disposition, HitDisposition::Immune);
    consumed(&random, &initial, 1);
    assert_eq!(rows[1].hp, 1000);
    assert_eq!(rows[0].attack_hit_times, 1);
    assert_eq!(rows[1].damage_times_for_script, 1);
    assert_eq!(rows[1].action.damage_chain, 1);
    assert_eq!(rows[0].last_attack.unwrap().damage, 0);
    assert_eq!(rows[1].last_damage, None);
    assert!(outcome.events.contains(&HitEvent::HitMark {
        character: 4001,
        number: 1,
        point: request().point,
        direction: native_pi()
    }));
}

#[test]
fn critical_multiplier_applies_once_per_swing_with_fixed_rng_order() {
    let mut rows = roster();
    // _DoDamage hit-back, physical hit, RandomFloat, critical, low-damage voice.
    // The native critical branch is ratio difference + roll >=95.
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

#[test]
fn set_flag_suppresses_dealt_gauge_and_drives_mode_three_script_count() {
    let mut rows = roster();
    rows[1].damage_count_mode = 3;
    let mut hit = request();
    hit.attack.runtime_set_flag = 1;
    resolve_hit(
        &mut rows,
        &hit,
        HitFacts::default(),
        &mut words(&[0, 0, 99, 0]),
        &mut NoHitEffects,
    )
    .unwrap();
    assert_eq!(rows[0].volty.value, 0);
    assert_eq!(rows[1].damage_times_for_script, 1);
    assert!(rows[1].volty.value > 0);
    rows[1].action.rehit_locks.clear();
    hit.attack.runtime_set_flag = 0;
    resolve_hit(
        &mut rows,
        &hit,
        HitFacts::default(),
        &mut words(&[0, 0, 99, 0]),
        &mut NoHitEffects,
    )
    .unwrap();
    assert!(rows[0].volty.value > 0);
    assert_eq!(rows[1].damage_times_for_script, 1);
}

#[test]
fn guard_unsigned_revision_zero_damage_and_sound_override() {
    let mut rows = roster();
    rows[1].action.kind = 2;
    rows[1].action.base_status = 5;
    rows[1].action.guard_latch = 1;
    rows[1].revisions.guard_damage_zero = -1;
    rows[1].yaw = std::f32::consts::PI;
    let initial = words(&[0, 0, 0, 0, 99]);
    let mut random = initial.clone();
    let outcome = resolve_hit(
        &mut rows,
        &request(),
        HitFacts::default(),
        &mut random,
        &mut NoHitEffects,
    )
    .unwrap();
    assert!(outcome.guarded);
    assert_eq!(outcome.damage, 0);
    assert!(rows[1].action.guard_succeeded);
    assert_eq!(rows[1].action.guard_counter_source, 45.0);
    assert_eq!(rows[1].guard_times_for_script, 1);
    assert!(outcome.events.contains(&HitEvent::HitSound(0x43)));
    assert_eq!(rows[1].hp, 1000);
}

#[test]
fn shot_hp_stub_keeps_contact_without_damage_feedback_or_survival_draw() -> io::Result<()> {
    let mut standard = roster();
    standard[1].action.kind = 2;
    standard[1].action.base_status = 5;
    standard[1].yaw = native_pi();
    standard[1].revisions.stand_hp_one = 100;
    let mut shot = standard.clone();
    shot[1].hp = 1;
    shot[1].hp_max = 1;
    shot[1].hp_writable = false;
    shot[1].status_reference = Some(actor(2));
    shot.push(character(2, 1001, 1));
    let mut hit = request();
    hit.attack.damage.attack_class = 1;
    let initial = words(&[0, 0, 99, 0, 99, 0, 99, 0]);
    let mut standard_random = initial.clone();
    let standard_hit = resolve_hit(
        &mut standard,
        &hit,
        HitFacts::default(),
        &mut standard_random,
        &mut NoHitEffects,
    )?;
    let mut shot_random = initial;
    let shot_hit = resolve_hit(
        &mut shot,
        &hit,
        HitFacts::default(),
        &mut shot_random,
        &mut NoHitEffects,
    )?;
    assert!(shot_hit.guarded);
    assert!(shot_hit.damage > 0);
    assert_eq!(shot_hit.damage, standard_hit.damage);
    assert!(!shot_hit.died);
    assert_eq!((shot[1].hp, shot[2].hp), (1, 1000));
    assert_eq!(shot[1].action.guard_chain, 1);
    assert_eq!(shot[1].guard_times_for_script, 1);
    assert!(!shot_hit.events.iter().any(|event| matches!(
        event,
        HitEvent::DamageNumber { .. } | HitEvent::HpDamage { .. } | HitEvent::DeathCredit { .. }
    )));
    assert_eq!(shot_random, standard_random);
    Ok(())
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
fn shot_self_filter_resolves_creator_and_uses_no_y_geometry() {
    let mut rows = vec![
        character(0, 1, 0),
        character(1, 2000, 0),
        character(2, 1000, 1),
    ];
    rows[1].owner = Some(actor(0));
    let mut ap = attack();
    ap.target_filter = 1;
    rows[1].current_attack = Some(ap);
    let source = CollisionSource {
        actor: actor(1),
        state: CollisionState {
            kind: CollisionKind::Shot,
            attribute: 0x400000,
            parameter_owner: Some(actor(1)),
            ..CollisionState::default()
        },
        position: [9.0, 8.0, 7.0],
    };
    let mut geometry = Geometry {
        seen: Vec::new(),
        centre: [0.0; 3],
    };
    let result = collect_candidates(&rows, source, &mut geometry).unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].victim, actor(0));
    assert!(!geometry.seen[0].1);
    assert_eq!(result[0].point, source.position);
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
fn bend_uses_available_side_and_negative_first_interval_before_replay_timer() {
    let mut rows = roster();
    rows[1].action.kind = 1;
    rows[1].action.base_status = 1;
    rows[1].action.damage_chain = 2;
    let mut hit = request();
    hit.attack.damage.power = 10.0;
    let facts = HitFacts {
        reaction_motions: ReactionMotions {
            bend: [true, false],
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
    assert_eq!(outcome.reaction, Reaction::Bend);
    assert_eq!(rows[1].action.kind, 1);
    assert_eq!(rows[1].action.priority_floor, Some(15));
    let motion = outcome
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                HitEvent::Motion {
                    effect: ActionEffect::MotionRequest {
                        motion: 24,
                        action_kind: 15,
                        compensation: -5.0
                    },
                    ..
                }
            )
        })
        .unwrap();
    let timer = outcome
        .events
        .iter()
        .position(|event| matches!(event, HitEvent::BendStiffness([5.0, 12.0, 19.0])))
        .unwrap();
    assert!(motion < timer);
    assert_eq!(rows[1].action.pending_kind, Some(1));
    assert_eq!(rows[1].action.damage_chain, 3);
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
fn additional_mark_uses_creator_parameter_and_preserves_resolved_hit_point() {
    let mut rows = roster();
    rows.push(character(2, 4000, 0));
    rows[2].owner = Some(actor(0));
    rows[0].additional_hitmark = 2;
    rows[2].additional_hitmark = 1;
    let mut hit = request();
    hit.attacker = actor(2);
    let outcome = resolve_hit(
        &mut rows,
        &hit,
        HitFacts::default(),
        &mut words(&[99, 0, 99, 99, 99]),
        &mut NoHitEffects,
    )
    .unwrap();
    assert!(outcome.events.contains(&HitEvent::AdditionalHitMark {
        kind: 2,
        point: hit.point,
        direction: native_pi(),
        victim: actor(1)
    }));
    assert!(
        !outcome
            .events
            .iter()
            .any(|event| matches!(event, HitEvent::AdditionalHitMark { kind: 1, .. }))
    );
}

#[test]
fn volty_branch_skips_ordinary_gains_records_marks_and_counts() {
    let mut rows = roster();
    let mut hit = request();
    hit.volty_index = Some(0);
    hit.attack.damage.flags = 1;
    let outcome = resolve_hit(
        &mut rows,
        &hit,
        HitFacts::default(),
        &mut words(&[99, 0, 99]),
        &mut NoHitEffects,
    )
    .unwrap();
    assert!(outcome.damage > 0);
    assert!(rows[1].hp < 1000);
    assert_eq!(rows[0].volty.value, 0);
    assert_eq!(rows[1].volty.value, 0);
    assert_eq!(rows[0].last_attack, None);
    assert_eq!(rows[1].last_damage, None);
    assert_eq!(rows[1].action.damage_chain, 0);
    assert_eq!(rows[0].attack_hit_times, 0);
    assert_eq!(rows[1].damage_times_for_script, 0);
    assert!(rows[1].action.rehit_locks.is_empty());
    assert!(!outcome.events.iter().any(|event| matches!(
        event,
        HitEvent::HitMark { .. } | HitEvent::AdditionalHitMark { .. } | HitEvent::HitSound(_)
    )));
    assert!(outcome.events.contains(&HitEvent::HitFeedback(actor(0))));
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
fn hit_volty_zero_divisor_preserves_sll_word_sign_before_conversion() -> io::Result<()> {
    // SLL32, not float multiplication: sufficiently large positive damage
    // yields a negative numerator and the negative CVT.W.S endpoint.
    assert_eq!(hit_volty_gain(1, 0, 1.99)?.to_bits(), 0x4eff_ffff);
    assert_eq!(hit_volty_gain(1 << 30, 0, 1.99)?.to_bits(), 0xcf00_0000);
    assert_eq!(hit_volty_gain(i32::MAX, 0, 1.99)?.to_bits(), 0xcf00_0000);
    Ok(())
}
