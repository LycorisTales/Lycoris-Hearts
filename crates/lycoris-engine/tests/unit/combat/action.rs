use super::*;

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
fn full_volty_aura_uses_its_gates_and_success_only_unclamped_cooldown() -> io::Result<()> {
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
fn status_priority_orders_pending_requests() {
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
fn attack_charge_magic_and_prayer_keep_facing() {
    let source = catalog();
    let mut a = idle(true);
    assert!(a.can_rotate());
    let effects = a
        .do_attack(AttackRequest::NextCombo, None, params(), &source)
        .unwrap();
    assert!(effects.contains(&ActionEffect::SnapPosture));
    let effects = a
        .apply_animation_event(ActionAnimationEvent::ChangeKind(4), params(), &source)
        .unwrap();
    assert!(!effects.contains(&ActionEffect::SnapPosture));
    assert_eq!(a.public_status(), 13);
    assert!(!a.can_rotate());
    let mut a = idle(true);
    a.kind = 9;
    a.charge_state = 1;
    assert!(a.can_rotate());
    a.charge_state = 3;
    assert!(!a.can_rotate());
    let effects = a
        .apply_animation_event(ActionAnimationEvent::ChangeKind(6), params(), &source)
        .unwrap();
    assert!(effects.contains(&ActionEffect::SnapPosture));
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
fn magic_requires_countdown_event_and_strict_time_and_has_luck_levels() {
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
fn bend_pose_lasts_only_while_idle_blends_in_then_a_dead_stander_falls() -> io::Result<()> {
    let source = catalog();
    let mut a = idle(false);
    a.apply_animation_event(ActionAnimationEvent::ChangeKind(15), params(), &source)?;
    a.apply_animation_event(ActionAnimationEvent::ChangeKind(1), params(), &source)?;
    assert_eq!(a.special_pose, Some(8));
    a.motion_blending = true;
    assert_eq!(a.public_status(), 8);
    a.motion_blending = false;
    assert_eq!(a.public_status(), 1, "a finished blend hides the pose");

    let dead = ActionParameters {
        live: false,
        ..params()
    };
    let blending = ActionFrameFacts {
        motion_blending: true,
        ..ActionFrameFacts::default()
    };
    assert!(a.advance_revival_tail(blending)?.is_empty());
    assert_eq!((a.special_pose, a.public_status()), (Some(8), 8));
    assert!(
        !a.dead_stander(dead),
        "a blending pose is not standing idle"
    );

    // The tail only clears the pose; the World starts the fall.
    let effects = a.advance_revival_tail(ActionFrameFacts::default())?;
    assert_eq!(a.special_pose, None);
    assert!(effects.is_empty());
    assert!(a.dead_stander(dead));
    assert!(!a.dead_stander(params()));
    a.dying_stage = 2;
    assert!(!a.dead_stander(dead));
    Ok(())
}

#[test]
fn damage_status_turns_to_its_damage_yaw_and_keeps_its_turn_timer() -> io::Result<()> {
    let mut a = idle(false);
    a.kind = 16;
    a.base_status = 9;
    a.damage_yaw = 1.25;
    a.rotation_time = 5.0;
    a.attack_target = Some(id(2));
    let effects = a.advance_requests_before_colour(
        ActionFrameFacts::default(),
        params(),
        &catalog(),
        &mut EngineRandom::from_seed(7),
    )?;
    assert!(effects.contains(&ActionEffect::TurnToYaw(1.25)));
    assert!(!effects.iter().any(|effect| matches!(
        effect,
        ActionEffect::RotateTo { .. } | ActionEffect::FreezeRotation
    )));
    assert_eq!(a.rotation_time, 5.0);
    a.kind = 1;
    a.base_status = 1;
    let effects = a.advance_requests_before_colour(
        ActionFrameFacts::default(),
        params(),
        &catalog(),
        &mut EngineRandom::from_seed(7),
    )?;
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::TurnToYaw(_)))
    );
    Ok(())
}

#[test]
fn thrown_item_turns_toward_its_target_until_facing() -> io::Result<()> {
    let source = catalog();
    let mut action = idle(true);
    action.do_use_item(
        ItemUse {
            number: 1,
            target_type: 3,
            motion_variant: 1,
            target: Some(id(1)),
            revive_identity: None,
        },
        true,
    )?;
    assert_eq!(action.item_state, 1);
    let mut random = EngineRandom::from_seed(7);
    let turning = ActionFrameFacts {
        target: Some(id(1)),
        direction_difference: 1.0,
        delta: 1.0,
        ..ActionFrameFacts::default()
    };
    let effects = action.advance(turning, params(), &source, &mut random)?;
    assert_eq!(action.item_state, 1);
    assert!(effects.contains(&ActionEffect::RotateTo {
        target: id(1),
        frames: f32::MAX,
    }));
    let facing = ActionFrameFacts {
        direction_difference: 0.0,
        ..turning
    };
    action.advance(facing, params(), &source, &mut random)?;
    assert_eq!(action.item_state, 2);
    Ok(())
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
    // The second phase tests facing, not the movement stop status.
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
fn a_targetless_turn_timer_still_runs_down_then_stops_the_turn() -> io::Result<()> {
    let source = catalog();
    let mut random = EngineRandom::from_seed(7);
    let frame = ActionFrameFacts {
        delta: 1.0,
        ..ActionFrameFacts::default()
    };
    // A combo branch after an in-place first attack arms the timer without a target.
    let mut a = idle(true);
    a.do_attack(AttackRequest::NextCombo, None, params(), &source)?;
    a.apply_animation_event(ActionAnimationEvent::ChangeKind(4), params(), &source)?;
    a.apply_animation_event(ActionAnimationEvent::ComboAccept, params(), &source)?;
    a.do_attack(AttackRequest::NextCombo, None, params(), &source)?;
    a.apply_animation_event(ActionAnimationEvent::ComboBranch, params(), &source)?;
    assert_eq!((a.attack_target, a.rotation_time), (None, 7.0));
    let mut t = a.clone();
    t.attack_target = Some(id(1));
    let turns = |effects: &[ActionEffect]| {
        effects.iter().any(|effect| {
            matches!(
                effect,
                ActionEffect::RotateTo { .. } | ActionEffect::FreezeRotation
            )
        })
    };
    for expected in [6.0, 5.0, 4.0, 3.0, 2.0, 1.0, -1.0] {
        let effects = a.advance_requests_before_colour(frame, params(), &source, &mut random)?;
        assert_eq!(a.rotation_time, expected);
        assert!(!turns(&effects));
        let before = t.rotation_time;
        let effects = t.advance_requests_before_colour(frame, params(), &source, &mut random)?;
        assert_eq!(t.rotation_time, expected);
        assert!(effects.contains(&ActionEffect::RotateTo {
            target: id(1),
            frames: before,
        }));
    }
    let effects = a.advance_requests_before_colour(frame, params(), &source, &mut random)?;
    assert!(effects.contains(&ActionEffect::FreezeRotation));
    assert_eq!(a.rotation_time, 0.0);
    // An unbounded turn never runs down.
    a.rotation_time = f32::MAX;
    let effects = a.advance_requests_before_colour(frame, params(), &source, &mut random)?;
    assert_eq!(a.rotation_time, f32::MAX);
    assert!(!turns(&effects));
    Ok(())
}

#[test]
fn a_charge_whose_target_was_deleted_still_expires_its_turn() -> io::Result<()> {
    let source = catalog();
    let mut random = EngineRandom::from_seed(7);
    let frame = ActionFrameFacts {
        delta: 1.0,
        ..ActionFrameFacts::default()
    };
    let mut b = idle(false);
    b.charge_state = 4;
    b.charge_needed = 100.0;
    b.attack_target = Some(id(1));
    b.character_deleted(id(1));
    let effects = b.advance_requests_before_colour(frame, params(), &source, &mut random)?;
    assert_eq!(b.rotation_time, -1.0);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ActionEffect::RotateTo { .. }))
    );
    b.charge_state = 0;
    let effects = b.advance_requests_before_colour(frame, params(), &source, &mut random)?;
    assert!(effects.contains(&ActionEffect::FreezeRotation));
    assert_eq!(b.rotation_time, 0.0);
    Ok(())
}

#[test]
fn a_forced_stop_ends_an_item_or_back_step_turn_and_drops_its_target() -> io::Result<()> {
    let source = catalog();
    let mut random = EngineRandom::from_seed(7);
    let turning = ActionFrameFacts {
        target: Some(id(1)),
        direction_difference: 1.0,
        delta: 1.0,
        ..ActionFrameFacts::default()
    };
    let mut item = idle(true);
    item.do_use_item(
        ItemUse {
            number: 1,
            target_type: 3,
            motion_variant: 1,
            target: Some(id(1)),
            revive_identity: None,
        },
        true,
    )?;
    item.advance_requests_before_colour(turning, params(), &source, &mut random)?;
    assert_eq!(item.item_state, 1);
    let mut back_step = idle(true);
    back_step.do_backstep(Some(id(1)), params(), &source)?;
    back_step.advance_requests_before_colour(turning, params(), &source, &mut random)?;
    assert_eq!(back_step.backstep_state, 1);
    for mut a in [item, back_step] {
        assert_eq!((a.attack_target, a.rotation_time), (Some(id(1)), f32::MAX));
        // An unforced stop leaves the turn running.
        let mut stops = Vec::new();
        a.stop_attack_move(false, &mut stops);
        assert_eq!((a.attack_target, a.rotation_time), (Some(id(1)), f32::MAX));
        a.stop_attack_move(true, &mut stops);
        // Neither branch stops the movement.
        assert!(stops.is_empty());
        assert_eq!((a.item_state, a.backstep_state), (0, 0));
        assert_eq!((a.attack_target, a.rotation_time), (None, -1.0));
        let effects = a.advance_requests_before_colour(turning, params(), &source, &mut random)?;
        assert!(effects.contains(&ActionEffect::FreezeRotation));
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, ActionEffect::RotateTo { .. }))
        );
        assert_eq!(a.rotation_time, 0.0);
    }
    Ok(())
}

/// Approaches stop by their own rules; only an attack approach drops the Volty flag.
#[test]
fn stop_attack_move_cancels_each_pending_state_by_its_own_rule() {
    let armed = || {
        let mut a = idle(true);
        a.attack_target = Some(id(1));
        a.rotation_time = f32::MAX;
        a.attack_volty = true;
        a
    };
    let (reset, kept) = ((None, -1.0), (Some(id(1)), f32::MAX));
    for (phase, force, stops) in [
        (1, false, true),
        (2, false, true),
        (3, false, false),
        (1, true, true),
        (3, true, true),
    ] {
        let mut a = armed();
        a.attack_phase = phase;
        let mut effects = Vec::new();
        a.stop_attack_move(force, &mut effects);
        assert_eq!(a.attack_phase, if stops { 0 } else { phase });
        let expected = if stops {
            vec![ActionEffect::StopMovement]
        } else {
            Vec::new()
        };
        assert_eq!(effects, expected);
        assert_eq!(
            (a.attack_target, a.rotation_time),
            if stops { reset } else { kept }
        );
        assert_eq!(a.attack_volty, !stops);
    }
    for (charge, force, stops) in [
        (1, false, true),
        (2, false, false),
        (4, false, false),
        (2, true, true),
        (4, true, true),
        (5, true, false),
    ] {
        let mut a = armed();
        a.charge_state = charge;
        let mut effects = Vec::new();
        a.stop_attack_move(force, &mut effects);
        assert_eq!(a.charge_state, if stops { 0 } else { charge });
        let expected = if stops {
            vec![ActionEffect::StopMovement]
        } else {
            Vec::new()
        };
        assert_eq!(effects, expected);
        assert_eq!(
            (a.attack_target, a.rotation_time),
            if stops { reset } else { kept }
        );
        assert!(a.attack_volty);
    }
}

/// A status change keeps the prayer count as a word that stops at 0x7FFFFFFF;
/// the guard latch byte stops at 0.
#[test]
fn prayer_count_is_a_word_capped_at_i32_max_and_guard_latch_stops_at_zero() -> io::Result<()> {
    let mut action = idle(true);
    action.prayer = true;
    let mut effects = Vec::new();
    for (before, after) in [
        (0, 1),
        (255, 256),
        (0x7fff_fffe, 0x7fff_ffff),
        (0x7fff_ffff, 0x7fff_ffff),
    ] {
        action.kind = 9;
        action.prayer_count = before;
        action.miracle_cooldown = 0.0;
        action.change_kind(11, params(), &mut effects);
        assert_eq!(action.prayer_count, after);
        assert_eq!(action.miracle_cooldown, 210.0);
        assert_eq!(action.charge_state, 5);
    }
    action.kind = 10;
    action.prayer = false;
    action.change_kind(11, params(), &mut effects);
    assert_eq!(action.prayer_count, 0x7fff_ffff);

    let mut action = idle(true);
    action.guard_latch = 2;
    for expected in [1, 0, 0] {
        action.advance_latches(ActionFrameFacts::default())?;
        assert_eq!(action.guard_latch, expected);
    }
    Ok(())
}

/// Action processing lowers the get-up and guard-counter windows by `sub.s`
/// while above 0 and stores them without a clamp.
#[test]
fn guard_and_get_up_windows_go_below_zero_unclamped() -> io::Result<()> {
    let mut a = idle(true);
    a.post_get_up_window = 0.5;
    a.advance_latches(ActionFrameFacts {
        delta: 2.0,
        ..ActionFrameFacts::default()
    })?;
    assert_eq!(a.post_get_up_window, -1.5);
    let mut a = idle(true);
    a.guard_counter_window = 1.0;
    a.advance(
        ActionFrameFacts {
            delta: 3.0,
            ..ActionFrameFacts::default()
        },
        params(),
        &catalog(),
        &mut EngineRandom::from_seed(7),
    )?;
    assert_eq!(a.guard_counter_window, -2.0);
    Ok(())
}

/// Without the conversation manager the magic charge draws no Random(100).
#[test]
fn magic_charge_draws_only_with_a_conversation_manager() -> io::Result<()> {
    for manager in [true, false] {
        let mut a = idle(true);
        a.charge_state = 2;
        let mut random = EngineRandom::from_seed(7);
        a.advance_requests_before_colour(
            ActionFrameFacts {
                conversation_manager: manager,
                ..ActionFrameFacts::default()
            },
            params(),
            &catalog(),
            &mut random,
        )?;
        assert_eq!(a.charge_state, 3);
        assert_eq!(random == EngineRandom::from_seed(7), !manager);
    }
    Ok(())
}

#[test]
fn prohibited_magic_charge_sets_link_refusal_only_from_zero() {
    // A nonzero link refusal skips the store of 1.
    let source = catalog();
    let mut a = idle(true);
    a.prohibit_attack = true;
    let mut random = EngineRandom::from_seed(7);
    assert!(
        a.do_magic_charge(3, None, params(), &source, &mut random)
            .is_err()
    );
    assert_eq!(a.link_refusal, 1);
    a.link_refusal = 2;
    assert!(
        a.do_magic_charge(3, None, params(), &source, &mut random)
            .is_err()
    );
    assert_eq!(a.link_refusal, 2);
}

#[test]
fn rebirth_end_check_follows_its_body_and_a_missing_model() -> io::Result<()> {
    let working = ActionFrameFacts {
        model_ready: true,
        revive_colour_working: true,
        ..ActionFrameFacts::default()
    };
    // The loaded model runs the body; the fade keeps the rebirth going.
    let mut a = idle(false);
    a.revive_state = 1;
    a.status_invincibility = 4;
    let effects = a.advance_revival_tail(working)?;
    assert_eq!(effects, [ActionEffect::Revive { fraction: 0.2 }]);
    assert_eq!((a.revive_state, a.status_invincibility), (2, 4));
    let effects = a.advance_revival_tail(working)?;
    assert!(effects.is_empty());
    let finished = ActionFrameFacts {
        revive_colour_working: false,
        ..working
    };
    let effects = a.advance_revival_tail(finished)?;
    assert_eq!(effects, [ActionEffect::ReviveFinished]);
    assert_eq!((a.revive_state, a.status_invincibility), (0, 0));
    // A finished fade ends the rebirth in the frame that runs its body.
    let mut a = idle(false);
    a.revive_state = 1;
    a.status_invincibility = 4;
    let effects = a.advance_revival_tail(finished)?;
    assert_eq!(
        effects,
        [
            ActionEffect::Revive { fraction: 0.2 },
            ActionEffect::ReviveFinished
        ]
    );
    assert_eq!((a.revive_state, a.status_invincibility), (0, 0));
    // State 1 without a loaded model reaches the end check directly.
    let mut a = idle(false);
    a.revive_state = 1;
    a.status_invincibility = 4;
    let effects = a.advance_revival_tail(ActionFrameFacts {
        model_ready: false,
        ..working
    })?;
    assert!(effects.is_empty());
    assert_eq!(a.revive_state, 1);
    let effects = a.advance_revival_tail(ActionFrameFacts {
        model_ready: false,
        ..finished
    })?;
    assert_eq!(effects, [ActionEffect::ReviveFinished]);
    assert_eq!((a.revive_state, a.status_invincibility), (0, 0));
    Ok(())
}

fn is_motion(effect: &ActionEffect) -> bool {
    matches!(
        effect,
        ActionEffect::MotionRequest { .. }
            | ActionEffect::QueueMotion { .. }
            | ActionEffect::DirectMotion(_)
    )
}

fn motion_request(motion: u8, action_kind: u8) -> ActionEffect {
    ActionEffect::MotionRequest {
        motion,
        action_kind,
        compensation: 0.0,
    }
}

#[test]
fn off_freeze_flag_requests_a_resume_only_when_the_last_bit_clears() {
    let mut a = idle(false);
    a.freeze_flags = 3;
    assert!(!a.off_freeze_flag(2));
    assert!(!a.unfreeze_requested);
    assert!(a.off_freeze_flag(1));
    assert!(a.unfreeze_requested);
    a.unfreeze_requested = false;
    assert!(!a.off_freeze_flag(1));
    assert!(!a.unfreeze_requested);
}

#[test]
fn spoil_death_with_an_ex_die_motion_plays_it_and_never_falls_back() {
    let source = catalog();
    let dead = ActionParameters {
        live: false,
        ..params()
    };
    let mut a = idle(false);
    a.fake_death = true;
    let effects = a.do_damage_spoil_reaction(dead, &source).unwrap();
    assert!(effects.contains(&motion_request(19, 18)));
    assert_eq!(
        (a.priority_floor, a.pending_kind, a.dying_stage),
        (Some(18), Some(0), 0)
    );
    assert!(!a.fake_death);
    let mut b = idle(false);
    b.freeze_flags = 2;
    b.fake_death = true;
    let effects = b.do_damage_spoil_reaction(dead, &source).unwrap();
    assert!(!effects.iter().any(is_motion));
    assert_eq!(b.dying_stage, 0);
    assert!(!b.fake_death);
}

#[test]
fn spoil_death_without_ex_die_restarts_a_running_damage_fall() {
    let mut source = catalog();
    source.motions.remove(&19);
    let dead = ActionParameters {
        live: false,
        ..params()
    };
    let mut a = idle(false);
    a.kind = 16;
    a.base_status = 9;
    let effects = a.do_damage_spoil_reaction(dead, &source).unwrap();
    assert!(effects.contains(&motion_request(16, 16)));
    let down = ActionEffect::QueueMotion {
        motion: 17,
        action_kind: 17,
        compensation: source.compensation_frame(16, 17),
    };
    assert!(effects.contains(&down));
    assert_eq!((a.dying_stage, a.pending_kind), (1, Some(17)));
    // A refused fall skips to the fade only from stage 1 or 2.
    let mut b = idle(false);
    b.freeze_flags = 4;
    b.do_damage_spoil_reaction(dead, &source).unwrap();
    assert_eq!((b.dying_stage, b.dying_time), (2, 1.0));
    let mut c = idle(false);
    c.freeze_flags = 4;
    c.dying_stage = 3;
    c.do_damage_spoil_reaction(dead, &source).unwrap();
    assert_eq!(c.dying_stage, 3);
}

#[test]
fn spoil_death_ex_die_keeps_no_dying_stage_even_when_refused() {
    let source = catalog();
    let dead = ActionParameters {
        live: false,
        ..params()
    };
    for frozen in [false, true] {
        let mut a = idle(false);
        a.fake_death = true;
        a.attack_phase = 1;
        if frozen {
            a.freeze_flags = 2;
        }
        let effects = a.do_damage_spoil_reaction(dead, &source).unwrap();
        assert_eq!(a.dying_stage, 0);
        assert!(!a.fake_death);
        assert_eq!(effects.contains(&motion_request(19, 18)), !frozen);
        assert!(!effects.contains(&motion_request(16, 16)));
        assert!(effects.contains(&ActionEffect::StopMovement));
        assert_eq!(a.attack_phase, 0);
    }
}

#[test]
fn spoil_death_without_ex_die_starts_dying_with_the_damage_clip() {
    let mut source = catalog();
    source.motions.remove(&19);
    let dead = ActionParameters {
        live: false,
        ..params()
    };
    let mut a = idle(false);
    a.fake_death = true;
    let effects = a.do_damage_spoil_reaction(dead, &source).unwrap();
    assert_eq!((a.dying_stage, a.dying_time), (1, 0.0));
    assert!(effects.contains(&motion_request(16, 16)));
    assert!(!a.fake_death);
    let mut b = idle(false);
    b.freeze_flags = 2;
    let effects = b.do_damage_spoil_reaction(dead, &source).unwrap();
    assert_eq!((b.dying_stage, b.dying_time), (2, 1.0));
    assert!(!effects.iter().any(is_motion));
}

#[test]
fn damage_motion_only_ends_fake_death_even_when_refused() {
    let source = catalog();
    let mut a = idle(false);
    a.kind = 16;
    a.base_status = 9;
    a.fake_death = true;
    let error = a
        .do_damage_motion_only(0.0, 0, false, params(), &source)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert!(!a.fake_death);
}

/// A back step waits out an attack approach and an item, starts its turn in
/// the next process, and may restart a step already running.
#[test]
fn a_back_step_refuses_only_during_an_attack_or_an_item() -> io::Result<()> {
    let source = catalog();
    let mut attacking = idle(true);
    attacking.attack_phase = 1;
    assert!(
        attacking
            .do_backstep(Some(id(1)), params(), &source)
            .is_err()
    );
    let mut stepping = idle(true);
    stepping.do_backstep(Some(id(1)), params(), &source)?;
    assert_eq!(
        (stepping.backstep_state, stepping.attack_target),
        (1, Some(id(1)))
    );
    assert_eq!(stepping.rotation_time, 0.0);
    stepping.do_backstep(Some(id(2)), params(), &source)?;
    assert_eq!(stepping.attack_target, Some(id(2)));
    Ok(())
}

/// Deleting the character an approach is heading for stops the approach.
#[test]
fn deleting_the_approached_character_stops_the_approach() {
    let mut a = idle(true);
    a.attack_phase = 1;
    a.attack_target = Some(id(1));
    a.rotation_time = f32::MAX;
    let effects = a.character_deleted(id(1));
    assert_eq!(effects, vec![ActionEffect::StopMovement]);
    assert_eq!((a.attack_phase, a.attack_target), (0, None));
    let mut other = idle(true);
    other.attack_phase = 1;
    other.attack_target = Some(id(2));
    assert!(other.character_deleted(id(1)).is_empty());
    assert_eq!(other.attack_target, Some(id(2)));
}

#[test]
fn a_chained_attack_clears_its_special_and_revenge_and_keeps_the_chain() {
    let mut action = idle(true);
    action.kind = 4;
    action.chain_step = 1;
    action.special_attack = 1;
    action.revenge_window = 30.0;
    let mut effects = Vec::new();
    action.change_kind(4, params(), &mut effects);
    assert!(effects.contains(&ActionEffect::AttackFinished {
        special: true,
        chain_ended: false,
    }));
    assert!(!effects.contains(&ActionEffect::CheckSuddenDeath));
    assert_eq!(action.special_attack, 0);
    assert_eq!(action.revenge_window, 0.0);
    assert_eq!(action.chain_step, 2);

    let mut effects = Vec::new();
    action.change_kind(0, params(), &mut effects);
    assert!(effects.contains(&ActionEffect::AttackFinished {
        special: false,
        chain_ended: true,
    }));
    assert!(effects.contains(&ActionEffect::CheckSuddenDeath));
    assert_eq!(action.chain_step, 0);
}
