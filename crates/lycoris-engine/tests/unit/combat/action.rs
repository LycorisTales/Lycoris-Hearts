use super::*;

#[test]
fn reset_action_clears_native_reset_latches_without_forcing_or_restarting_the_motion() {
    let mut action = ActionState::new(true, [0, 1, 2, 3, 4], 4);
    action.kind = 4;
    action.base_status = 13;
    action.pending_kind = Some(3);
    action.priority_floor = Some(4);
    action.interrupt_kind_override = Some(17);
    action.direct_motion_requested = true;
    action.initial_idle_request = false;
    action.no_down_freeze = true;
    action.unfreeze_requested = true;
    action.freeze_flags = 3;
    action.attack_phase = 3;
    action.attack_target = Some(id(2));
    action.item_state = 2;
    action.backstep_state = 1;
    action.combo_accept = true;

    let effects = action.reset_action();

    assert_eq!(effects, [ActionEffect::StopMovement]);
    assert_eq!(
        (action.kind, action.base_status, action.attack_phase),
        (4, 13, 0)
    );
    assert_eq!(
        (action.pending_kind, action.priority_floor),
        (Some(0), Some(0))
    );
    assert_eq!(action.attack_target, None);
    assert_eq!((action.item_state, action.backstep_state), (0, 0));
    assert_eq!(action.freeze_flags, 2);
    assert!(!action.no_down_freeze && !action.unfreeze_requested);
    assert!(!action.initial_idle_request && action.direct_motion_requested);
    assert!(action.motion_locked);
    assert_eq!(action.interrupt_kind_override, Some(17));
    assert!(action.combo_accept);
    assert_eq!(action.combo, [0, 1, 2, 3, 4]);
}

fn id(index: u16) -> ActorId {
    ActorId {
        index,
        generation: 1,
    }
}
fn catalog() -> ActionCatalog {
    let mut source = ActionCatalog::default();
    source.motions.extend([
        1, 3, 8, 9, 10, 13, 14, 15, 16, 17, 18, 19, 21, 24, 25, 26, 27, 28, 29, 65, 66, 75, 221,
    ]);
    for motion in [14, 25, 26, 27, 28, 29, 75] {
        source.attacks.insert(
            motion,
            AttackProperties {
                class: 0,
                target_filter: 3,
                script: 0,
            },
        );
    }
    source.compensation_frames.insert((0, 1), 7);
    source
}

#[test]
fn pose_uses_only_slot_three_and_limits_fallback_to_five_and_six() -> io::Result<()> {
    let mut source = catalog();
    source.motions.insert(5);
    source.pose_motions.extend([6, 8, 23]);
    let mut action = idle(false);
    action.attack_phase = 1;
    action.attack_target = Some(id(2));
    let effects = action.do_pose(5, false, params(), &source)?;
    assert!(
        effects.contains(&ActionEffect::DirectMotion(DirectMotionRequest {
            motion: 6,
            variant: 0,
            action_kind: 5,
            slot: Some(3),
            speed: 1.0,
            compensation: None,
            end_frame: 0.0,
            repeats: -1,
            restart: false,
        }))
    );
    assert_eq!(action.attack_phase, 0);
    assert_eq!(action.attack_target, None);
    assert!(effects.contains(&ActionEffect::StopMovement));
    for motion in [8, 23] {
        let effects = idle(false).do_pose(motion, false, params(), &source)?;
        let request = effects
            .iter()
            .find_map(|effect| match effect {
                ActionEffect::DirectMotion(request) => Some(*request),
                _ => None,
            })
            .unwrap();
        assert_eq!(request.repeats, if motion == 8 { 0 } else { -1 });
        assert_eq!(request.slot, Some(3));
    }
    let mut action = idle(false);
    let before = action.clone();
    assert_eq!(
        action
            .do_pose(9, true, params(), &source)
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        action, before,
        "an unrelated missing pose must not become pose6"
    );
    source.pose_motions.clear();
    assert!(
        idle(false).do_pose(5, true, params(), &source).is_err(),
        "main motion5 cannot supply slot3"
    );
    Ok(())
}

#[test]
fn pose_force_bypasses_pending_item_and_backstep_then_clears_both() -> io::Result<()> {
    let mut source = catalog();
    source.pose_motions.insert(8);
    let mut action = idle(false);
    action.item_state = 2;
    action.backstep_state = 1;
    action.motion_locked = true;
    let before = action.clone();
    assert_eq!(
        action
            .do_pose(8, false, params(), &source)
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(action, before);
    action.do_pose(8, true, params(), &source)?;
    assert_eq!((action.item_state, action.backstep_state), (0, 0));
    assert_eq!(action.pending_kind, Some(1));
    Ok(())
}

#[test]
fn provoke_uses_positive_fifteen_once_and_native_pending_action_gates() -> io::Result<()> {
    let mut source = catalog();
    source.motions.insert(23);
    let mut action = idle(false);
    action.tactic = Some(PendingTactic {
        id: 1,
        recipient: None,
        target: None,
        remaining: 1.0,
    });
    let effects = action.do_provoke(params(), &source)?;
    assert!(
        effects.contains(&ActionEffect::DirectMotion(DirectMotionRequest {
            motion: 23,
            variant: 0,
            action_kind: 5,
            slot: None,
            speed: 1.0,
            compensation: Some(15.0),
            end_frame: 0.0,
            repeats: 0,
            restart: false,
        }))
    );
    let mut action = idle(false);
    action.backstep_state = 1;
    let before = action.clone();
    assert_eq!(
        action.do_provoke(params(), &source).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(action, before);
    Ok(())
}

#[test]
fn grab_loop_increments_the_actual_playing_byte_and_preserves_native_direct_arguments()
-> io::Result<()> {
    for current in [25u8, 75, 255] {
        let mut source = catalog();
        source.playing_motion = Some(current);
        source.motions.insert(current.wrapping_add(1));
        let mut action = idle(false);
        action.grab = Some(GrabState {
            victim: id(2),
            remaining: 130.0,
        });
        let effects = action.do_attack(AttackRequest::GrabLoop, None, params(), &source)?;
        let request = effects
            .iter()
            .find_map(|effect| match effect {
                ActionEffect::DirectMotion(request) => Some(*request),
                _ => None,
            })
            .unwrap();
        assert_eq!(request.encoded_motion(), current.wrapping_add(1));
        assert_eq!(
            (request.action_kind, request.repeats, request.restart),
            (4, -1, true)
        );
        assert_eq!((request.speed, request.compensation), (1.0, Some(5.0)));
    }
    let mut action = idle(false);
    action.grab = Some(GrabState {
        victim: id(2),
        remaining: 130.0,
    });
    let before = action.clone();
    assert_eq!(
        action
            .do_attack(AttackRequest::GrabLoop, None, params(), &catalog())
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        action, before,
        "an absent animation owner cannot imply motion221"
    );
    Ok(())
}

#[test]
fn forced_idle_resets_motion_before_storing_the_available_ailment_variant() -> io::Result<()> {
    let mut source = catalog();
    source.motions.insert(51);
    let mut parameters = params();
    parameters.ailment = 9;
    let mut action = idle(false);
    action.motion_locked = true;
    let effects = action.do_idle(true, parameters, &source)?;
    assert_eq!(effects[0], ActionEffect::ResetMotion);
    assert!(matches!(
        effects[1],
        ActionEffect::MotionRequest {
            motion: 51,
            action_kind: 1,
            ..
        }
    ));
    source.motions.remove(&51);
    let effects = action.do_idle(true, parameters, &source)?;
    assert!(matches!(
        effects[1],
        ActionEffect::MotionRequest {
            motion: 1,
            action_kind: 1,
            ..
        }
    ));
    Ok(())
}

#[test]
fn get_up_consumes_damage_side_and_missing_clip_queues_idle_without_idle_interrupt()
-> io::Result<()> {
    assert_eq!(ActionState::new(false, [0xff; 5], 4).damage_side, 0xff);
    for has_get_up in [false, true] {
        let mut source = catalog();
        if !has_get_up {
            source.motions.remove(&18);
        }
        let mut action = idle(false);
        action.kind = 17;
        action.base_status = 10;
        action.damage_side = 0;
        assert!(action.can_interrupt(14));
        assert!(!action.can_interrupt(1));
        let effects = action.do_get_up(params(), &source)?;
        let expected_kind = if has_get_up { 14 } else { 1 };
        let expected_motion = if has_get_up { 18 } else { 1 };
        assert_eq!(
            effects,
            vec![ActionEffect::MotionRequest {
                motion: expected_motion,
                action_kind: expected_kind,
                compensation: 0.0,
            }]
        );
        assert_eq!(action.damage_side, 0xff);
        assert_eq!(action.pending_kind, Some(1));
    }
    let mut action = idle(false);
    action.kind = 17;
    action.base_status = 10;
    action.damage_side = 1;
    action.motion_locked = true;
    assert_eq!(
        action.do_get_up(params(), &catalog()).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        action.damage_side, 1,
        "a refused SetGetUp retains its damage side"
    );
    Ok(())
}

#[test]
fn magic_charge_requires_both_charge_and_casting_source_clips_before_any_voice_draw()
-> io::Result<()> {
    for missing in [Some(13), Some(14), None] {
        let mut source = catalog();
        if let Some(motion) = missing {
            source.motions.remove(&motion);
        }
        let mut action = idle(false);
        action.charge_state = 2;
        let mut random = EngineRandom::from_seed(7);
        let mut expected = random.clone();
        let effects = action.advance_requests_before_colour(
            ActionFrameFacts::default(),
            params(),
            &source,
            &mut random,
        )?;
        if missing.is_some() {
            assert_eq!(action.charge_state, 0);
            assert!(!effects.iter().any(|effect| matches!(
                effect,
                ActionEffect::MotionRequest { action_kind: 9, .. }
            )));
        } else {
            assert_eq!(action.charge_state, 3);
            assert!(effects.iter().any(|effect| matches!(
                effect,
                ActionEffect::MotionRequest {
                    motion: 13,
                    action_kind: 9,
                    ..
                }
            )));
            expected.draw_modulo(100);
        }
        assert_eq!(random, expected);
    }
    Ok(())
}

fn params() -> ActionParameters {
    ActionParameters {
        live: true,
        volty: 100,
        luck: 200,
        ..ActionParameters::default()
    }
}
fn idle(hero: bool) -> ActionState {
    let mut action = ActionState::new(hero, [0, 1, 2, 3, 0xff], 4);
    action.kind = 1;
    action.base_status = 1;
    action
}

#[test]
fn full_volty_aura_uses_native_gates_and_success_only_unclamped_cooldown() -> io::Result<()> {
    let mut action = idle(false);
    action.motion_attribute = 2;
    let eligible = FullVoltyAuraFacts {
        team: 1,
        volty_percent: 1.0,
        ailment: 0,
        present: false,
    };
    assert_eq!(
        action.full_volty_aura_request(eligible)?,
        Some(ActionEffect::StartFullVoltyAura)
    );
    assert!(
        action.can_volty_break(),
        "a refused creation has not started300"
    );
    action.advance_full_volty_cooldown(1.0)?;
    assert_eq!(action.volty_cooldown, 0.0);
    assert_eq!(
        action.full_volty_aura_request(eligible)?,
        Some(ActionEffect::StartFullVoltyAura),
        "native Initialize failure is retried"
    );
    action.full_volty_aura_created();
    action.advance_full_volty_cooldown(1.0)?;
    assert_eq!(action.volty_cooldown, 299.0);
    assert!(!action.can_volty_break());
    assert_eq!(
        action.full_volty_aura_request(FullVoltyAuraFacts {
            present: true,
            ..eligible
        })?,
        None,
        "an existing aura does not restart its timer"
    );
    action.advance_full_volty_cooldown(299.5)?;
    assert_eq!(action.volty_cooldown, -0.5);
    assert!(action.can_volty_break());
    action.advance_full_volty_cooldown(10.0)?;
    assert_eq!(action.volty_cooldown, -0.5);

    for facts in [
        FullVoltyAuraFacts {
            team: 0,
            ..eligible
        },
        FullVoltyAuraFacts {
            team: 0x10,
            ..eligible
        },
        FullVoltyAuraFacts {
            volty_percent: 0.99,
            ..eligible
        },
        FullVoltyAuraFacts {
            ailment: 9,
            ..eligible
        },
        FullVoltyAuraFacts {
            ailment: 10,
            ..eligible
        },
    ] {
        assert_eq!(action.full_volty_aura_request(facts)?, None);
        assert_eq!(
            action.full_volty_aura_request(FullVoltyAuraFacts {
                present: true,
                ..facts
            })?,
            Some(ActionEffect::EndFullVoltyAura)
        );
    }
    for status in 0..=18 {
        action.base_status = status;
        let expected = if matches!(status, 0 | 9 | 10 | 11 | 12) {
            None
        } else {
            Some(ActionEffect::StartFullVoltyAura)
        };
        assert_eq!(action.full_volty_aura_request(eligible)?, expected);
    }
    action.base_status = 1;
    action.motion_attribute = 1;
    assert_eq!(action.full_volty_aura_request(eligible)?, None);
    action.full_volty_aura_deleted();
    assert_eq!(action.volty_cooldown, 0.0);
    assert_eq!(
        action
            .full_volty_aura_request(FullVoltyAuraFacts {
                volty_percent: f32::NAN,
                ..eligible
            })
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    Ok(())
}

#[test]
fn status_priority_matches_native_pending_requests() {
    let mut a = idle(true);
    a.guard_latch = 2;
    a.backstep_state = 1;
    a.item_state = 2;
    a.charge_state = 1;
    a.attack_phase = 1;
    assert_eq!(a.public_status(), 3);
    a.attack_phase = 3;
    assert_eq!(a.public_status(), 13);
    a.attack_phase = 0;
    assert_eq!(a.public_status(), 4);
    a.charge_state = 3;
    assert_eq!(a.public_status(), 14);
    a.prayer = true;
    assert_eq!(a.public_status(), 16);
    a.charge_state = 0;
    assert_eq!(a.public_status(), 18);
    a.item_state = 0;
    assert_eq!(a.public_status(), 6);
    a.backstep_state = 0;
    assert_eq!(a.public_status(), 5);
}

#[test]
fn interrupts_use_current_override_priority_freeze_and_anim_type() {
    let mut a = idle(true);
    assert!(a.can_interrupt(4));
    a.priority_floor = Some(5);
    assert!(!a.can_interrupt(4));
    a.priority_floor = None;
    a.pending_kind = Some(17);
    assert!(a.can_interrupt(4));
    a.interrupt_kind_override = Some(17);
    assert!(!a.can_interrupt(4));
    assert!(a.can_interrupt(14));
    a.interrupt_kind_override = None;
    a.pending_kind = None;
    a.animation_type = 1;
    assert!(a.can_interrupt(3));
    assert!(!a.can_interrupt(4));
    a.animation_type = 4;
    a.frozen = true;
    assert!(!a.can_interrupt(18));
    a.frozen = false;
    a.motion_locked = true;
    assert!(!a.can_interrupt(0));
}

#[test]
fn combo_requests_wait_for_source_branch_and_max_five_is_strict() {
    let source = catalog();
    let mut a = idle(true);
    a.do_attack(AttackRequest::NextCombo, None, params(), &source)
        .unwrap();
    assert_eq!(a.chain_step, 0);
    assert_eq!(a.public_status(), 1);
    assert!(!a.combo_accept);
    a.apply_animation_event(ActionAnimationEvent::ChangeKind(4), params(), &source)
        .unwrap();
    assert_eq!(a.chain_step, 1);
    assert_eq!(a.public_status(), 13);
    assert!(
        a.do_attack(AttackRequest::NextCombo, None, params(), &source)
            .is_err()
    );
    a.apply_animation_event(ActionAnimationEvent::ComboAccept, params(), &source)
        .unwrap();
    let request = a
        .do_attack(AttackRequest::NextCombo, None, params(), &source)
        .unwrap();
    assert!(
        !request
            .iter()
            .any(|effect| matches!(effect, ActionEffect::MotionRequest { .. }))
    );
    assert!(a.chain_requested);
    let effects = a
        .apply_animation_event(ActionAnimationEvent::ComboBranch, params(), &source)
        .unwrap();
    assert_eq!(a.chain_step, 1);
    assert_eq!(a.attack_index, 1);
    assert!(effects.contains(&ActionEffect::MotionRequest {
        motion: 26,
        action_kind: 4,
        compensation: 7.0
    }));
    a.apply_animation_event(ActionAnimationEvent::ChangeKind(4), params(), &source)
        .unwrap();
    assert_eq!(a.chain_step, 2);
    a.chain_step = 5;
    a.combo_accept = true;
    assert!(!a.can_chain_attack(false, 0));
    assert!(a.can_chain_attack(true, 0));
    a.annul_chain();
    assert!(!a.can_chain_attack(true, 0));
}

#[test]
fn volty_attack_pays_on_motion_start_not_approach_and_guard_counter_is_exact() {
    let source = catalog();
    let mut a = idle(true);
    a.guard_counter_source = 45.0;
    let effects = a
        .do_attack(AttackRequest::VoltyAttack, Some(id(1)), params(), &source)
        .unwrap();
    assert_eq!(a.attack_phase, 1);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::AddVolty(_)))
    );
    assert_eq!(
        (
            a.guard_counter_source,
            a.guard_counter_window,
            a.revenge_window
        ),
        (0.0, 30.0, 60.0)
    );
    let effects = a
        .advance(
            ActionFrameFacts {
                target: Some(id(1)),
                approach: ApproachStatus::Arrived,
                ..ActionFrameFacts::default()
            },
            params(),
            &source,
            &mut EngineRandom::from_seed(7),
        )
        .unwrap();
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::AddVolty(_)))
    );
    assert_eq!(a.attack_phase, 2);
    assert_eq!(a.special_attack, 0);
    let effects = a
        .advance(
            ActionFrameFacts {
                target: Some(id(1)),
                approach: ApproachStatus::Arrived,
                ..ActionFrameFacts::default()
            },
            params(),
            &source,
            &mut EngineRandom::from_seed(7),
        )
        .unwrap();
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::AddVolty(_)))
    );
    assert_eq!(a.special_attack, 0xff);
    let effects = a
        .apply_animation_event(ActionAnimationEvent::ChangeKind(4), params(), &source)
        .unwrap();
    assert!(effects.contains(&ActionEffect::AddVolty(-10.0)));
    assert_eq!(a.special_attack, 1);
    assert_eq!(volty_cost(10, 50), 5.0);
    assert_eq!(volty_cost(10, 100), 0.0);
    assert_eq!(volty_cost(10, 101), 0.0);
    assert_eq!(volty_cost(10, -32768), 3287.0);
}

#[test]
fn low_volty_refuses_approach_but_admits_an_in_place_authored_attack() {
    let source = catalog();
    let parameters = ActionParameters {
        volty: 0,
        ..params()
    };
    let mut approach = idle(true);
    assert!(
        approach
            .do_attack(AttackRequest::VoltyAttack, Some(id(1)), parameters, &source)
            .is_err()
    );
    assert_eq!(approach.attack_phase, 0);
    assert_eq!(approach.runtime_set_write, Some((75, 1)));

    let mut in_place = idle(true);
    let effects = in_place
        .do_attack(AttackRequest::VoltyAttack, None, parameters, &source)
        .unwrap();
    assert!(effects.contains(&ActionEffect::MotionRequest {
        motion: 75,
        action_kind: 4,
        compensation: -1.0,
    }));
    assert_eq!(in_place.special_attack, 0xff);
    let started = in_place
        .apply_animation_event(ActionAnimationEvent::ChangeKind(4), parameters, &source)
        .unwrap();
    assert!(started.contains(&ActionEffect::AddVolty(-10.0)));
}

#[test]
fn approach_aborts_changed_target_and_nonhero_detour_at_180() {
    let source = catalog();
    let mut a = idle(false);
    a.do_attack(AttackRequest::NextCombo, Some(id(1)), params(), &source)
        .unwrap();
    a.advance(
        ActionFrameFacts {
            target: Some(id(1)),
            detouring: true,
            delta: 179.0,
            ..ActionFrameFacts::default()
        },
        params(),
        &source,
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert_eq!(a.attack_phase, 1);
    a.advance(
        ActionFrameFacts {
            target: Some(id(1)),
            detouring: true,
            delta: 1.0,
            ..ActionFrameFacts::default()
        },
        params(),
        &source,
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert_eq!(a.attack_phase, 0);
    let mut a = idle(true);
    a.do_attack(AttackRequest::NextCombo, Some(id(1)), params(), &source)
        .unwrap();
    a.advance(
        ActionFrameFacts {
            target: Some(id(2)),
            ..ActionFrameFacts::default()
        },
        params(),
        &source,
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert_eq!(a.attack_phase, 0);
}

#[test]
fn locks_cap_thirty_pierce_only_skips_status_windows_and_expire_in_order() {
    let mut a = idle(true);
    a.guard_counter_window = 1.0;
    a.status_invincibility = 1;
    assert!(a.is_invincible(Some(id(99)), false));
    assert!(!a.is_invincible(Some(id(99)), true));
    for index in 0..31 {
        a.set_rehit_lock(id(index), if index == 0 { 1.0 } else { 2.0 });
    }
    assert_eq!(a.rehit_locks.len(), 30);
    assert!(a.is_invincible(Some(id(0)), true));
    a.advance(
        ActionFrameFacts {
            delta: 1.0,
            ..ActionFrameFacts::default()
        },
        params(),
        &catalog(),
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert_eq!(a.rehit_locks.len(), 29);
    assert_eq!(a.rehit_locks[0].attacker, id(1));
    a.set_rehit_lock(id(1), 0.0);
    assert_eq!(a.rehit_locks[0].attacker, id(2));
}

#[test]
fn chain_timers_count_down_and_juggle_resets_on_landing() {
    let mut a = idle(true);
    a.damage_chain = 3;
    a.damage_chain_time = 75.0;
    a.guard_chain = 4;
    a.guard_chain_time = 75.0;
    a.juggle_count = 5;
    a.juggle_time = f32::MAX;
    a.advance(
        ActionFrameFacts {
            delta: 74.0,
            airborne: true,
            ..ActionFrameFacts::default()
        },
        params(),
        &catalog(),
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert_eq!(a.damage_chain, 3);
    assert_eq!(a.juggle_count, 5);
    a.advance(
        ActionFrameFacts {
            delta: 1.0,
            ..ActionFrameFacts::default()
        },
        params(),
        &catalog(),
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert_eq!((a.damage_chain, a.guard_chain, a.juggle_count), (0, 0, 0));
}

#[test]
fn magic_requires_countdown_event_and_strict_time_and_has_native_luck_levels() {
    let source = catalog();
    let mut a = idle(true);
    let mut random = EngineRandom::from_seed(7);
    a.do_magic_charge(3, None, params(), &source, &mut random)
        .unwrap();
    assert_eq!(a.charge_needed, 120.0);
    a.advance(
        ActionFrameFacts {
            delta: 200.0,
            ..ActionFrameFacts::default()
        },
        params(),
        &source,
        &mut random,
    )
    .unwrap();
    assert_eq!(a.charge_state, 3);
    assert_eq!(a.charge_elapsed, 0.0);
    a.apply_animation_event(ActionAnimationEvent::ChangeKind(9), params(), &source)
        .unwrap();
    a.apply_animation_event(ActionAnimationEvent::MagicCountdownStart, params(), &source)
        .unwrap();
    a.advance(
        ActionFrameFacts {
            delta: 120.0,
            ..ActionFrameFacts::default()
        },
        params(),
        &source,
        &mut random,
    )
    .unwrap();
    assert_eq!(a.charge_state, 4);
    let effects = a
        .advance(
            ActionFrameFacts {
                delta: 0.001,
                ..ActionFrameFacts::default()
            },
            params(),
            &source,
            &mut random,
        )
        .unwrap();
    assert!(effects.iter().any(|effect| matches!(
        effect,
        ActionEffect::MotionRequest {
            motion: 14,
            action_kind: 11,
            ..
        }
    )));
    assert_eq!(a.charge_state, 4);
    a.apply_animation_event(ActionAnimationEvent::ChangeKind(11), params(), &source)
        .unwrap();
    assert_eq!(a.charge_state, 5);
    assert_eq!(a.public_status(), 15);
    let mut a = idle(true);
    let low = ActionParameters {
        luck: 70,
        ..params()
    };
    a.do_magic_charge(3, None, low, &source, &mut random)
        .unwrap();
    assert_eq!(a.magic_level, 1);
    let mut a = idle(true);
    let mid = ActionParameters {
        luck: 71,
        ..params()
    };
    a.do_magic_charge(3, None, mid, &source, &mut random)
        .unwrap();
    assert_eq!(a.magic_level, 2);
    assert_eq!(ActionState::magic_charge_time(3, 150), Some(0.0));
}

#[test]
fn item_identity_retained_until_source_motion_leaves_and_no_effect_fabricated() {
    let mut a = idle(true);
    let source = catalog();
    let item = ItemUse {
        number: 37,
        target_type: 3,
        motion_variant: 1,
        target: Some(id(1)),
        revive_identity: None,
    };
    assert!(a.do_use_item(item, false).unwrap().is_empty());
    assert_eq!(a.item_state, 1);
    assert_eq!(a.using_item_number(), 37);
    assert_eq!(a.using_item_target(), Some(id(1)));
    let effects = a
        .advance(
            ActionFrameFacts {
                target: Some(id(1)),
                direction_difference: 0.0,
                ..ActionFrameFacts::default()
            },
            params(),
            &source,
            &mut EngineRandom::from_seed(7),
        )
        .unwrap();
    assert_eq!(a.item_state, 2);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::MotionRequest { .. }))
    );
    let effects = a
        .advance(
            ActionFrameFacts::default(),
            params(),
            &source,
            &mut EngineRandom::from_seed(7),
        )
        .unwrap();
    assert_eq!(a.item_state, 3);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::MotionRequest { motion: 65, .. }))
    );
    a.apply_animation_event(ActionAnimationEvent::ChangeKind(12), params(), &source)
        .unwrap();
    a.apply_animation_event(ActionAnimationEvent::ChangeKind(1), params(), &source)
        .unwrap();
    assert_eq!(a.using_item_number(), 0);
}

#[test]
fn refused_item_motion_retries_without_stopping_attack_movement() {
    let mut action = idle(true);
    action
        .do_use_item(
            ItemUse {
                number: 37,
                target_type: 1,
                motion_variant: 0,
                target: None,
                revive_identity: None,
            },
            false,
        )
        .unwrap();
    let mut source = catalog();
    source.motions.remove(&15);
    let effects = action
        .advance(
            ActionFrameFacts::default(),
            params(),
            &source,
            &mut EngineRandom::from_seed(7),
        )
        .unwrap();
    assert_eq!(action.item_state, 2);
    assert_eq!(action.using_item_number(), 37);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::StopMovement))
    );
    source.motions.insert(15);
    let effects = action
        .advance(
            ActionFrameFacts::default(),
            params(),
            &source,
            &mut EngineRandom::from_seed(7),
        )
        .unwrap();
    assert_eq!(action.item_state, 3);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::MotionRequest { motion: 15, .. }))
    );
}

#[test]
fn grab_player_escapes_by_struggle_and_ai_by_ticks() {
    let mut a = idle(false);
    a.start_grab(id(1), 1, true, true, false).unwrap();
    a.advance(
        ActionFrameFacts {
            delta: 100.0,
            grabbed_victim_pad_controlled: true,
            ..ActionFrameFacts::default()
        },
        params(),
        &catalog(),
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert_eq!(a.grab.unwrap().remaining, 30.0);
    let effects = a
        .advance(
            ActionFrameFacts {
                grabbed_victim_pad_controlled: true,
                grabbed_victim_struggle: 30.0,
                ..ActionFrameFacts::default()
            },
            params(),
            &catalog(),
            &mut EngineRandom::from_seed(7),
        )
        .unwrap();
    assert_eq!(a.grab, None);
    assert!(effects.contains(&ActionEffect::GrabReleased { victim: id(1) }));
    a.start_grab(id(1), 1, true, false, false).unwrap();
    a.advance(
        ActionFrameFacts {
            delta: 120.0,
            ..ActionFrameFacts::default()
        },
        params(),
        &catalog(),
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert_eq!(a.grab, None);
    a.formation_member = true;
    assert!(
        a.start_grab(id(1), 1, true, false, false)
            .unwrap()
            .is_empty()
    );
    assert_eq!(a.grab, None);
}

#[test]
fn tactics_delay_starts_after_line_and_failure_loses_paid_cost() {
    let mut a = idle(true);
    let source = catalog();
    let effects = a
        .start_tactics(13, None, Some(id(1)), 20, false, params())
        .unwrap();
    assert!(effects.contains(&ActionEffect::AddVolty(-20.0)));
    a.advance(
        ActionFrameFacts {
            delta: 500.0,
            tactics_line_waiting: true,
            ..ActionFrameFacts::default()
        },
        params(),
        &source,
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert_eq!(a.tactic.unwrap().remaining, 120.0);
    let effects = a
        .advance(
            ActionFrameFacts {
                delta: 120.0,
                ..ActionFrameFacts::default()
            },
            params(),
            &source,
            &mut EngineRandom::from_seed(7),
        )
        .unwrap();
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::TacticsReady { id: 13, .. }))
    );
    a.start_tactics(13, None, None, 20, false, params())
        .unwrap();
    a.base_status = 9;
    let effects = a
        .advance(
            ActionFrameFacts::default(),
            params(),
            &source,
            &mut EngineRandom::from_seed(7),
        )
        .unwrap();
    assert!(effects.contains(&ActionEffect::CancelTactics));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::AddVolty(_)))
    );
}

#[test]
fn dying_finish_waits_down_ten_ticks_line_and_nonhero_fade() {
    let source = catalog();
    let mut a = idle(false);
    a.dying_stage = 1;
    a.advance(
        ActionFrameFacts {
            delta: 100.0,
            ..ActionFrameFacts::default()
        },
        params(),
        &source,
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert_eq!(a.dying_stage, 1);
    a.kind = 17;
    a.base_status = 10;
    a.advance(
        ActionFrameFacts::default(),
        params(),
        &source,
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert_eq!((a.dying_stage, a.dying_time), (2, 10.0));
    a.advance(
        ActionFrameFacts {
            delta: 10.0,
            death_line_waiting: true,
            ..ActionFrameFacts::default()
        },
        params(),
        &source,
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert!(!a.is_dying_process_finished());
    let effects = a
        .advance(
            ActionFrameFacts::default(),
            params(),
            &source,
            &mut EngineRandom::from_seed(7),
        )
        .unwrap();
    assert!(effects.contains(&ActionEffect::StartDeathFade));
    assert_eq!(a.dying_stage, 3);
    a.advance(
        ActionFrameFacts {
            death_fade_working: true,
            ..ActionFrameFacts::default()
        },
        params(),
        &source,
        &mut EngineRandom::from_seed(7),
    )
    .unwrap();
    assert_eq!(a.dying_stage, 3);
    assert!(
        a.advance(
            ActionFrameFacts::default(),
            params(),
            &source,
            &mut EngineRandom::from_seed(7)
        )
        .unwrap()
        .contains(&ActionEffect::DeleteRequest)
    );
    assert!(a.is_dying_process_finished());
}

#[test]
fn invalid_frame_and_unattached_character_are_atomic() {
    let mut a = idle(true);
    a.guard_latch = 2;
    let before = a.clone();
    let mut random = EngineRandom::from_seed(7);
    let rng = random.clone();
    assert!(
        a.advance(
            ActionFrameFacts {
                delta: f32::NAN,
                ..ActionFrameFacts::default()
            },
            params(),
            &catalog(),
            &mut random
        )
        .is_err()
    );
    assert_eq!(a, before);
    assert_eq!(random, rng);
    assert!(
        a.advance(
            ActionFrameFacts {
                delta: 50.0,
                attach_status: 3,
                ..ActionFrameFacts::default()
            },
            params(),
            &catalog(),
            &mut random
        )
        .unwrap()
        .is_empty()
    );
    assert_eq!(a, before);
}

#[test]
fn missing_down_motion_reports_down_and_releases_only_its_freeze_bit() {
    let mut source = catalog();
    source.motions.remove(&17);
    source.motions.remove(&67);
    let mut a = idle(true);
    let effects = a
        .do_damage_motion_only(5.0, 0, false, params(), &source)
        .unwrap();
    assert!(a.no_down_freeze);
    assert_eq!(a.kind, 1);
    assert_eq!(a.pending_kind, Some(17));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::QueueMotion { .. }))
    );
    a.apply_animation_event(ActionAnimationEvent::ChangeKind(0), params(), &source)
        .unwrap();
    a.freeze_flags = 1;
    assert_eq!(a.public_status(), 10);
    let effects = a.do_get_up(params(), &source).unwrap();
    assert!(a.unfreeze_requested);
    assert_eq!(a.freeze_flags, 0);
    assert!(!a.no_down_freeze);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        ActionEffect::MotionRequest {
            action_kind: 14,
            ..
        }
    )));
    let mut a = idle(true);
    a.kind = 0;
    a.base_status = 0;
    a.no_down_freeze = true;
    a.fake_death = true;
    a.freeze_flags = 3;
    assert_eq!(
        a.do_get_up(params(), &source).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(a.freeze_flags, 2);
    assert!(!a.no_down_freeze);
    assert!(!a.unfreeze_requested);
    assert!(!a.fake_death);
}

#[test]
fn prayer_bypasses_animation_fourteen_without_requiring_an_authored_attack() {
    let source = ActionCatalog::default();
    let mut action = idle(true);
    let effects = action.do_pray(43, params(), &source).unwrap();
    assert!(effects.contains(&ActionEffect::SetAttackBypass {
        animation: 14,
        source: 43,
    }));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::SetAttackParameter { .. }))
    );
    assert_eq!(action.prayer_id, 43);
    assert_eq!(action.charge_state, 2);
}

#[test]
fn source_motion_request_keeps_current_status_until_change_callback() {
    let mut a = idle(true);
    let source = catalog();
    a.do_damage_motion_only(5.0, 0, false, params(), &source)
        .unwrap();
    assert_eq!((a.kind, a.base_status), (1, 1));
    assert_eq!(a.priority_floor, Some(16));
    assert_eq!(a.pending_kind, Some(17));
    assert!(!a.can_interrupt(4));
    a.apply_animation_event(ActionAnimationEvent::ChangeKind(16), params(), &source)
        .unwrap();
    assert_eq!((a.kind, a.public_status()), (16, 9));
    assert_eq!(a.priority_floor, None);
    assert_eq!(a.pending_kind, Some(17));
    a.apply_animation_event(ActionAnimationEvent::ChangeKind(17), params(), &source)
        .unwrap();
    assert_eq!(a.public_status(), 10);
}

#[test]
fn hero_combo_uses_u16_flag_bases_and_four_bit_sentinel() {
    let mut flags = EventFlags::from_words([0; 256]);
    let presets = [
        [300, 304, 0, 308, 312],
        [400, 404, 0, 408, 412],
        [500, 504, 0, 508, 512],
        [600, 604, 0, 608, 612],
    ];
    flags.set(300, true);
    flags.set(302, true);
    for flag in 304..308 {
        flags.set(flag, true);
    }
    flags.set(313, true);
    assert_eq!(
        reflect_hero_combo(1, 1, [9; 5], &presets, &flags).unwrap(),
        [5, 255, 255, 0, 2]
    );
    assert_eq!(
        reflect_hero_combo(0x108, 1, [9; 5], &presets, &flags).unwrap(),
        [5, 255, 255, 0, 2]
    );
    assert_eq!(
        reflect_hero_combo(1000, 0, [9; 5], &presets, &flags).unwrap(),
        [9; 5]
    );
    assert!(reflect_hero_combo(1, 0, [9; 5], &presets, &flags).is_err());
    assert!(reflect_hero_combo(1, 5, [9; 5], &presets, &flags).is_err());
}

#[test]
fn combo_marker_checks_next_step_before_control_callback() {
    let mut a = idle(false);
    a.chain_step = 1;
    assert!(a.check_combo_branch(1));
    assert!(a.check_combo_branch(255));
    assert!(!a.check_combo_branch(0));
    a.chain_volty = true;
    assert!(a.check_combo_branch(10));
    assert!(!a.check_combo_branch(1));
}

#[test]
fn initial_idle_compensation_uses_its_constructor_latch_and_actual_running_motion() {
    let ordinary = MotionBlendFacts {
        current_motion: 25,
        ..Default::default()
    };
    assert_eq!(motion_compensation(1, 1, ordinary), 0.0);
    assert_eq!(
        motion_compensation(
            1,
            1,
            MotionBlendFacts {
                initial_idle_request: true,
                ..ordinary
            }
        ),
        8.0
    );
    assert_eq!(
        motion_compensation(
            1,
            1,
            MotionBlendFacts {
                initial_idle_request: true,
                ..Default::default()
            }
        ),
        0.0
    );
    // The earlier native transition cases still take precedence.
    assert_eq!(
        motion_compensation(
            2,
            1,
            MotionBlendFacts {
                initial_idle_request: true,
                ..ordinary
            }
        ),
        5.0
    );
    let a = ActionState::new(false, [255; 5], 0);
    assert!(a.initial_idle_request);
    assert!(!a.direct_motion_requested);
    let mut words = Vec::new();
    a.fold_digest(&mut |word| words.push(word));
    let mut changed = a.clone();
    changed.direct_motion_requested = true;
    let mut other = Vec::new();
    changed.fold_digest(&mut |word| other.push(word));
    assert_ne!(words, other);
}

#[test]
fn physical_arrival_waits_one_process_before_motion_and_replays_that_boundary() -> io::Result<()> {
    let source = catalog();
    let mut action = idle(true);
    action.do_attack(AttackRequest::NextCombo, Some(id(1)), params(), &source)?;
    let mut random = EngineRandom::from_seed(7);
    let initial_random = random.clone();
    let arrived = ActionFrameFacts {
        target: Some(id(1)),
        approach: ApproachStatus::Arrived,
        delta: 1.0,
        ..ActionFrameFacts::default()
    };

    let effects = action.advance(arrived, params(), &source, &mut random)?;
    assert_eq!(action.attack_phase, 2);
    assert_eq!(action.rotation_time, f32::MAX);
    assert!(effects.contains(&ActionEffect::RotateTo {
        target: id(1),
        frames: f32::MAX,
    }));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::MotionRequest { .. }))
    );
    assert_eq!(random, initial_random);

    let checkpoint = action.clone();
    let mut replay = checkpoint.clone();
    let mut replay_random = random.clone();
    // Phase2 tests facing; it no longer reads the movement stop status.
    let facing = ActionFrameFacts {
        approach: ApproachStatus::Failed,
        ..arrived
    };
    let effects = action.advance(facing, params(), &source, &mut random)?;
    assert_eq!(action.attack_phase, 3);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        ActionEffect::MotionRequest {
            motion: 25,
            action_kind: 4,
            ..
        }
    )));
    assert_eq!(action.rotation_time, 1.0);
    assert_eq!(random, initial_random);
    assert_eq!(
        effects,
        replay.advance(facing, params(), &source, &mut replay_random)?
    );
    assert_eq!(action, replay);
    assert_eq!(random, replay_random);
    Ok(())
}

#[test]
fn physical_arrival_does_not_test_motion_refusal_until_the_next_process() -> io::Result<()> {
    let mut source = catalog();
    let mut action = idle(true);
    action.do_attack(AttackRequest::NextCombo, Some(id(1)), params(), &source)?;
    source.motions.remove(&25);
    let facts = ActionFrameFacts {
        target: Some(id(1)),
        approach: ApproachStatus::Arrived,
        ..ActionFrameFacts::default()
    };
    let mut random = EngineRandom::from_seed(7);
    let before = random.clone();
    let effects = action.advance(facts, params(), &source, &mut random)?;
    assert_eq!(action.attack_phase, 2);
    assert!(!effects.contains(&ActionEffect::StopMovement));
    let effects = action.advance(facts, params(), &source, &mut random)?;
    assert_eq!(action.attack_phase, 0);
    assert_eq!(action.attack_target, None);
    assert!(effects.contains(&ActionEffect::StopMovement));
    assert_eq!(random, before);
    Ok(())
}

#[test]
fn charge_arrival_starts_immediately_but_state_three_faces_on_the_next_process() -> io::Result<()> {
    let source = catalog();
    let mut action = idle(true);
    let mut random = EngineRandom::from_seed(7);
    action.do_magic_charge(1, Some(id(1)), params(), &source, &mut random)?;
    assert_eq!(action.charge_state, 1);
    // This retained facing request must survive the charge1/2 block. The
    // native state3 write is reached only on the following Process.
    action.rotation_time = 17.0;
    let facts = ActionFrameFacts {
        target: Some(id(1)),
        approach: ApproachStatus::Arrived,
        ..ActionFrameFacts::default()
    };
    let mut expected_random = random.clone();
    let speaks = expected_random.draw_modulo(100) < 50;
    let effects = action.advance(facts, params(), &source, &mut random)?;
    assert_eq!(action.charge_state, 3);
    assert!(effects.iter().any(|effect| matches!(
        effect,
        ActionEffect::MotionRequest {
            motion: 13,
            action_kind: 9,
            ..
        }
    )));
    assert_eq!(effects.contains(&ActionEffect::Conversation(0xd6)), speaks);
    assert_eq!(action.rotation_time, 17.0);
    assert!(effects.contains(&ActionEffect::RotateTo {
        target: id(1),
        frames: 17.0
    }));
    assert_eq!(random, expected_random);

    let checkpoint = action.clone();
    let mut replay = checkpoint.clone();
    let mut replay_random = random.clone();
    let effects = action.advance(facts, params(), &source, &mut random)?;
    assert_eq!(action.rotation_time.to_bits(), 0x3c23_d70a);
    assert_eq!(action.charge_state, 3);
    assert!(effects.contains(&ActionEffect::RotateTo {
        target: id(1),
        frames: 0.01
    }));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::MotionRequest { .. }))
    );
    assert_eq!(random, expected_random);
    assert_eq!(
        effects,
        replay.advance(facts, params(), &source, &mut replay_random)?
    );
    assert_eq!(action, replay);
    assert_eq!(random, replay_random);
    Ok(())
}
