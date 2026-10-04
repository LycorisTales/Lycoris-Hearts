use super::*;

fn pad(held: u16, pressed: u16, sticks: [u8; 4]) -> Ps2PadState {
    Ps2PadState {
        connected: true,
        held,
        pressed,
        sticks,
        ..Ps2PadState::default()
    }
}
fn tick(control: &mut PadControl, held: u16, pressed: u16) -> PadFrame {
    control
        .process(
            pad(held, pressed, [128; 4]),
            PadFacts::default(),
            1.0,
            &mut FastRandom::from_seed(1),
        )
        .unwrap()
}
fn id(index: u16) -> ActorId {
    ActorId {
        index,
        generation: 1,
    }
}
fn target_facts(current: Option<ActorId>) -> TargetFacts {
    TargetFacts {
        owner: id(0),
        current_target: current,
        current_live: current.is_some(),
        position: [0.0; 3],
        facing_yaw: 0.0,
        public_status: 1,
    }
}
fn candidate(index: u16, position: [f32; 3]) -> TargetCandidate {
    TargetCandidate {
        actor: id(index),
        position,
        can_target: true,
    }
}

#[test]
fn square_tap_and_six_tick_hold_emit_once() {
    let mut c = PadControl::default();
    assert_eq!(tick(&mut c, pad::SQUARE, pad::SQUARE).action, None);
    assert_eq!(tick(&mut c, 0, 0).action, Some(PadAction::VoltyAttack));
    assert_eq!(tick(&mut c, 0, 0).action, None);
    let mut c = PadControl::default();
    for i in 0..5 {
        assert_eq!(
            tick(&mut c, pad::SQUARE, if i == 0 { pad::SQUARE } else { 0 }).action,
            None
        );
    }
    assert_eq!(
        tick(&mut c, pad::SQUARE, 0).action,
        Some(PadAction::VoltyAttack)
    );
    assert_eq!(tick(&mut c, pad::SQUARE, 0).action, None);
}

#[test]
fn refused_break_chord_is_consumed_before_first_attack_admission_and_requires_a_new_press() {
    let ready = PadFacts {
        can_first_attack: true,
        volty_percent: 1.0,
        weapon_type: Some(1),
        volty_skill: true,
        ..Default::default()
    };
    let chord = pad::SQUARE | pad::CROSS;
    let mut control = PadControl::default();
    let mut fast = FastRandom::from_seed(1);
    let first = control
        .process(
            pad(chord, chord, [128; 4]),
            PadFacts {
                can_first_attack: false,
                ..ready
            },
            1.0,
            &mut fast,
        )
        .unwrap();
    assert_eq!(first.action, None);
    assert_eq!((control.square_window, control.cross_window), (0.0, 0.0));
    let held = control
        .process(pad(chord, 0, [128; 4]), ready, 1.0, &mut fast)
        .unwrap();
    assert_eq!(held.action, Some(PadAction::Guard { initial: true }));
    for _ in 0..18 {
        assert_ne!(
            control
                .process(pad(0, 0, [128; 4]), ready, 1.0, &mut fast)
                .unwrap()
                .action,
            Some(PadAction::VoltyBreak)
        );
    }
    assert_eq!(
        control
            .process(pad(chord, chord, [128; 4]), ready, 1.0, &mut fast)
            .unwrap()
            .action,
        Some(PadAction::VoltyBreak)
    );
}

#[test]
fn guard_initial_window_is_four_ticks_and_held_guard_is_continuous() {
    let mut c = PadControl::default();
    for i in 0..4 {
        assert_eq!(
            tick(&mut c, pad::CROSS, if i == 0 { pad::CROSS } else { 0 }).action,
            Some(PadAction::Guard { initial: true })
        );
    }
    assert_eq!(
        tick(&mut c, pad::CROSS, 0).action,
        Some(PadAction::Guard { initial: false })
    );
}

#[test]
fn double_cross_and_blocked_priority_do_not_fall_through() {
    let mut c = PadControl::default();
    tick(&mut c, pad::CROSS, pad::CROSS);
    tick(&mut c, 0, 0);
    c.disable_mask = disable::BACKSTEP | disable::REFUSAL_SOUND;
    let frame = tick(&mut c, pad::CROSS | pad::CIRCLE, pad::CROSS | pad::CIRCLE);
    assert_eq!(frame.action, None);
    assert_eq!(frame.refusal_sounds, 1);
    assert_eq!(frame.struggle, 2.0);
}

#[test]
fn square_cross_chord_checks_jacks_weapon_skill_and_full_gauge() {
    let p = pad(pad::SQUARE | pad::CROSS, pad::SQUARE | pad::CROSS, [128; 4]);
    let facts = PadFacts {
        can_first_attack: true,
        volty_percent: 1.0,
        weapon_type: Some(2),
        volty_skill: true,
        ..PadFacts::default()
    };
    let run = |f| {
        PadControl::default()
            .process(p, f, 1.0, &mut FastRandom::from_seed(1))
            .unwrap()
    };
    assert_eq!(run(facts).action, Some(PadAction::VoltyBreak));
    assert_eq!(
        run(PadFacts {
            volty_skill: false,
            ..facts
        })
        .action,
        None
    );
    assert_eq!(
        run(PadFacts {
            volty_percent: 0.99,
            ..facts
        })
        .action,
        None
    );
    assert_eq!(
        run(PadFacts {
            character_number: 17,
            weapon_type: None,
            volty_skill: false,
            ..facts
        })
        .action,
        Some(PadAction::VoltyBreak)
    );
}

#[test]
fn struggle_is_replaced_each_frame_and_disabled_struggle_is_zero() {
    let mut c = PadControl::default();
    assert_eq!(
        tick(&mut c, pad::CROSS | pad::CIRCLE, pad::CROSS | pad::CIRCLE).struggle,
        2.0
    );
    assert_eq!(tick(&mut c, 0, 0).struggle, 0.0);
    let moved = c
        .process(
            pad(0, 0, [255, 128, 128, 128]),
            PadFacts::default(),
            1.0,
            &mut FastRandom::from_seed(1),
        )
        .unwrap();
    assert_eq!(moved.struggle, 90.0 * ANALOG_SCALE);
    c.disable_mask = disable::STRUGGLE;
    assert_eq!(
        tick(&mut c, pad::CROSS | pad::CIRCLE, pad::CROSS | pad::CIRCLE).struggle,
        0.0
    );
}

#[test]
fn confusion_random_draw_runs_unconditionally_every_ninety_ticks() {
    let mut c = PadControl::default();
    let mut random = FastRandom::from_seed(7);
    let mut expected = random;
    c.disable_mask = u32::MAX;
    c.process(
        Ps2PadState::default(),
        PadFacts::default(),
        89.0,
        &mut random,
    )
    .unwrap();
    assert_eq!(random, expected);
    let expected_angle = expected.next_unit() * TAU;
    c.process(
        Ps2PadState::default(),
        PadFacts::default(),
        1.0,
        &mut random,
    )
    .unwrap();
    assert_eq!(random, expected);
    assert_eq!(c.confusion_angle.to_bits(), expected_angle.to_bits());
}

#[test]
fn movement_uses_camera_look_and_scripted_requests_take_priority() {
    let facts = PadFacts {
        camera_look: Some([0.0, 0.0, 1.0]),
        ..PadFacts::default()
    };
    let p = pad(0, 0, [128, 0, 128, 128]);
    let frame = PadControl::default()
        .process(p, facts, 1.0, &mut FastRandom::from_seed(1))
        .unwrap();
    let v = frame.movement.unwrap();
    assert!(v[0].abs() < 0.00001 && v[2] > 0.9999);
    assert_eq!(
        PadControl::default()
            .process(
                p,
                PadFacts {
                    scripted_movement: true,
                    ..facts
                },
                1.0,
                &mut FastRandom::from_seed(1)
            )
            .unwrap()
            .movement,
        None
    );
}

#[test]
fn camp_refusal_and_disabled_zero_movement_have_native_sounds() {
    let mut c = PadControl::default();
    assert_eq!(tick(&mut c, pad::TRIANGLE, pad::TRIANGLE).refusal_sounds, 1);
    c.disable_mask = disable::MOVEMENT | disable::REFUSAL_SOUND;
    assert_eq!(tick(&mut c, 0, 0).refusal_sounds, 1);
    c.disable_mask = disable::GUARD | disable::REFUSAL_SOUND;
    assert_eq!(tick(&mut c, pad::CROSS, pad::CROSS).refusal_sounds, 1);
    assert_eq!(tick(&mut c, pad::CROSS, 0).refusal_sounds, 0);
}

#[test]
fn auto_target_prefers_cone_and_forced_fallback_is_before_distance_cut() {
    let mut c = PadControl::default();
    let candidates = [
        candidate(1, [80.0, 0.0, 10.0]),
        candidate(2, [0.0, 0.0, 300.0]),
    ];
    assert_eq!(
        c.search_target(target_facts(None), &candidates, 1.0)
            .unwrap(),
        (TargetSearch::Changed, Some(id(2)))
    );
    let mut c = PadControl::default();
    let far = [candidate(1, [0.0, 0.0, -2000.0])];
    assert_eq!(
        c.search_target(target_facts(None), &far, 1.0).unwrap(),
        (TargetSearch::Changed, Some(id(1)))
    );
}

#[test]
fn lock_preserves_live_target_and_target_change_skips_r1() {
    let mut c = PadControl {
        locked: true,
        ..PadControl::default()
    };
    let candidates = [candidate(2, [0.0, 0.0, 100.0])];
    assert_eq!(
        c.search_target(target_facts(Some(id(1))), &candidates, 1.0)
            .unwrap()
            .0,
        TargetSearch::Kept
    );
    let mut c = PadControl::default();
    let changed = c
        .finish_input(pad::R1, target_facts(None), &candidates, 1.0)
        .unwrap();
    assert_eq!(changed.search, TargetSearch::Changed);
    assert!(!c.locked);
    let toggled = c
        .finish_input(pad::R1, target_facts(Some(id(2))), &candidates, 1.0)
        .unwrap();
    assert_eq!(toggled.lock_changed, Some(true));
    assert!(c.locked);
}

#[test]
fn retarget_cooldown_skips_expiry_frame_and_liveness_overrides_action_status() {
    let mut c = PadControl::default();
    c.retarget_cooldown = 0.5;
    let candidates = [candidate(2, [0.0, 0.0, 100.0])];
    assert_eq!(
        c.search_target(target_facts(Some(id(1))), &candidates, 1.0)
            .unwrap()
            .0,
        TargetSearch::Kept
    );
    assert_eq!(
        c.search_target(target_facts(Some(id(1))), &candidates, 1.0)
            .unwrap()
            .0,
        TargetSearch::Changed
    );
    let facts = TargetFacts {
        current_live: false,
        public_status: 13,
        ..target_facts(Some(id(1)))
    };
    assert_eq!(
        PadControl::default()
            .search_target(facts, &candidates, 1.0)
            .unwrap()
            .0,
        TargetSearch::Changed
    );
}

#[test]
fn camera_lock_snap_excludes_manual_orbit_and_both_stick_buttons_cancel_snap() {
    let facts = CameraFacts {
        yaw: 0.0,
        pending_yaw: None,
        rotating: false,
        locked: true,
        mode: 0,
        player_yaw: Some(1.0),
        target_yaw: Some(0.001),
    };
    let mut c = BattleCameraControl::default();
    assert_eq!(
        c.process(pad(pad::R2, 0, [128; 4]), facts, 1.0).unwrap(),
        vec![CameraEffect::Snap { yaw: 0.001 }]
    );
    assert!(
        c.process(
            pad(0, pad::L3 | pad::R3, [128; 4]),
            CameraFacts {
                locked: false,
                ..facts
            },
            1.0
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn escape_starts_once_then_counts_sixty_ticks_and_always_requests_getup() {
    let mut c = EscapeControl::default();
    let start = c
        .process([0.0; 3], 0.0, Some([10.0, 0.0, 0.0]), 10, 1.0)
        .unwrap();
    assert!((start.direction.unwrap() - HALF_PI).abs() < 1e-6);
    assert!(start.get_up);
    assert!(!start.escaped);
    let frame = c.process([0.0; 3], 0.0, None, 10, 59.0).unwrap();
    assert_eq!(frame.direction, None);
    assert!(!frame.escaped);
    assert!(c.process([0.0; 3], 0.0, None, 1, 1.0).unwrap().escaped);
}

#[test]
fn copied_controller_retains_every_window_and_digest_changes() {
    let mut c = PadControl::default();
    tick(&mut c, pad::SQUARE, pad::SQUARE);
    let mut copy = c.clone();
    assert_eq!(tick(&mut c, 0, 0), tick(&mut copy, 0, 0));
    let digest = |c: &PadControl| {
        let mut values = Vec::new();
        c.fold_digest(&mut |v| values.push(v));
        values
    };
    assert_eq!(digest(&c), digest(&copy));
    copy.disable_mask = 1;
    assert_ne!(digest(&c), digest(&copy));
}

#[test]
fn native_distance_sort_retains_pivot_swaps_for_equal_distance_candidates() {
    let mut values = [
        (candidate(1, [0.0; 3]), 10.0),
        (candidate(2, [0.0; 3]), 10.0),
        (candidate(3, [0.0; 3]), 5.0),
        (candidate(4, [0.0; 3]), 10.0),
    ];
    native_distance_sort(&mut values);
    assert_eq!(
        values.map(|value| value.0.actor),
        [id(3), id(1), id(2), id(4)]
    );
}

#[test]
fn persistent_rotation_waits_through_motion_then_resumes_or_stops_for_grab() {
    let mut rotation = BattleRotationControl::default();
    assert_eq!(rotation.request(id(1), 0.5, false).unwrap(), None);
    assert_eq!(rotation.state, 2);
    let capture = RotationEffect::Capture {
        target: id(1),
        angle: 0.5,
    };
    assert_eq!(rotation.process(true, false), Some(capture));
    assert_eq!(rotation.process(true, false), None);
    assert_eq!(rotation.process(false, false), Some(RotationEffect::Freeze));
    assert_eq!(rotation.target, Some(id(1)));
    assert_eq!(rotation.process(true, false), Some(capture));
    assert_eq!(rotation.process(true, true), Some(RotationEffect::Freeze));
    assert_eq!(rotation.target, None);
    assert_eq!(rotation.state, 0);
}

#[test]
fn native_function_halt_replaces_each_pad_signal_mask() {
    let mut pad = PadControl::default();
    pad.function_halt(5, 0).unwrap();
    pad.function_halt(16, 1).unwrap();
    assert_eq!(pad.disable_mask, 21);
    pad.function_halt(2, 0).unwrap();
    assert_eq!(pad.disable_mask, 18, "signal0 replaces its old mask");
    pad.function_halt(0, 1).unwrap();
    assert_eq!(pad.disable_mask, 2);
    assert!(pad.function_halt(1, 2).is_err());
    assert_eq!(pad.disable_mask, 2);
}

#[test]
fn struggle_body_pulse_restores_accumulated_bip01_offset_at_six_ticks() {
    let mut pad = PadControl::default();
    pad.struggle_feedback();
    let mut offset = 0.0;
    for _ in 0..3 {
        offset += pad.body_feedback_tick(1.0).unwrap();
    }
    let mut copy = pad.clone();
    pad.struggle_feedback();
    for _ in 0..3 {
        let delta = pad.body_feedback_tick(1.0).unwrap();
        assert_eq!(
            delta,
            copy.body_feedback_tick(1.0).unwrap(),
            "an active pulse is not restarted"
        );
        offset += delta;
    }
    assert_eq!(offset, 0.0);
    assert_eq!(pad.body_feedback_tick(1.0).unwrap(), 0.0);
}

#[test]
fn hit_camera_uses_capture_z_and_delays_restore_until_chain_zero() {
    let mut pad = PadControl::default();
    pad.hit_feedback();
    let first = pad.hit_camera_tick(1, 1.0).unwrap().unwrap();
    assert_eq!(
        (first.scale, first.offset_z, first.frames),
        (1.0, 0.0, 12.0)
    );
    pad.hit_feedback();
    let second = pad.hit_camera_tick(2, 1.0).unwrap().unwrap();
    assert_eq!(
        (second.scale, second.offset_z, second.frames),
        (1.08, 15.0, 12.0)
    );
    assert_eq!(pad.hit_camera_tick(2, 120.0).unwrap(), None);
    assert_eq!(pad.hit_camera_tick(0, 17.0).unwrap(), None);
    let restore = pad.hit_camera_tick(0, 1.0).unwrap().unwrap();
    assert_eq!(
        (restore.scale, restore.offset_z, restore.frames),
        (1.0, 0.0, 24.0)
    );
}
