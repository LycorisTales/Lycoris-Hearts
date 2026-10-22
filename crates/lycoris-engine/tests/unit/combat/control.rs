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
