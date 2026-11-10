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
    // 3A33EC: `mul.s` 2pi * unit (truncating).
    let expected_angle = crate::fall_control::ee::mul(TAU, expected.next_unit());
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

#[test]
fn auto_target_distance_cut_is_horizontal_and_ties_keep_pool_order() {
    // SieveByDistance(1500, false) 3B65F0/3B7170 zeroes Y: a candidate
    // 1509 away in 3D but 1130 away horizontally stays, and its cone
    // (VU length 1508.9) still admits it straight ahead.
    let mut c = PadControl::default();
    let candidates = [
        candidate(1, [0.0, 0.0, -100.0]),
        candidate(2, [0.0, 1000.0, 1130.0]),
    ];
    assert_eq!(
        c.search_target(target_facts(None), &candidates, 1.0)
            .unwrap(),
        (TargetSearch::Changed, Some(id(2)))
    );
    // QuickSort 3BAAF0 swaps only on a strict `c.lt.s`: equal distances keep
    // their pool order, so the forced fallback takes the first.
    let mut c = PadControl::default();
    let tied = [
        candidate(3, [100.0, 0.0, 0.0]),
        candidate(1, [-100.0, 0.0, 0.0]),
    ];
    assert_eq!(
        c.search_target(target_facts(None), &tied, 1.0).unwrap(),
        (TargetSearch::Changed, Some(id(3)))
    );
}

#[test]
fn camera_relative_stick_and_escape_bearing_use_libm_and_ee_arithmetic() {
    use crate::{
        fall_control::ee,
        particles::math::{HALF_PI, fast_sincos},
        world::fall_ground::{atan2f, fmodf},
    };
    // ControlPad::Process 3A3848..3A38D8.
    let look = [0.3, -0.2, 0.9];
    let mut yaw = fmodf(
        ee::sub(f32::from_bits(0x4096_cbe4), atan2f(look[2], look[0])),
        TAU,
    );
    if ee::lt(yaw, 0.0) {
        yaw = ee::add(yaw, TAU);
    }
    let [cos, sin] = fast_sincos(ee::sub(yaw, HALF_PI));
    let x_in = ee::mul(-40.0, ANALOG_SCALE);
    let z_in = ee::mul(70.0, ANALOG_SCALE);
    assert_eq!(
        camera_relative([70.0, -40.0], Some(look)).map(f32::to_bits),
        [
            ee::add(ee::mul(x_in, cos), ee::mul(z_in, sin)),
            0.0,
            ee::add(ee::mul(x_in, ee::neg(sin)), ee::mul(z_in, cos)),
        ]
        .map(f32::to_bits)
    );
    // ControlEscape::Process 3A0E28..3A0E30.
    let mut escape = EscapeControl::default();
    let frame = escape
        .process([1.0, 0.0, 2.0], 0.0, Some([4.0, 9.0, -3.0]), 1, 1.0)
        .unwrap();
    assert_eq!(
        frame.direction.map(f32::to_bits),
        Some(atan2f(3.0, -5.0).to_bits())
    );
}

#[test]
fn pad_lanes_follow_cradipad_words_and_clamped_radius() {
    // ReadPad 2BE1A0..2BE1E8: sqrt.s(1 + 4) rounds to nearest
    // (ee-division-rounding.md case C); 90 caps the radius.
    assert_eq!(stick_radius([1.0, 2.0]).to_bits(), 0x400f_1bbd);
    assert_eq!(stick_radius([90.0, 90.0]), 90.0);
    // GetAnalogDistanceDiffer 2BDD38..2BDD60: integer previous - current.
    assert_eq!(word_distance([3, 0], [0, 4]), 5.0);
    assert_eq!(word_distance([1, 0], [0, 2]).to_bits(), 0x400f_1bbd);
}

#[test]
fn libm_turn_y_uses_libm_sinf_cosf_and_the_vu0_matrix_rows() {
    // CharacterMove 3A2FA4..3A3058: sinf/cosf 1214D0/1212F8 of 1.0 are
    // 0x3F576AA5 / 0x3F0A5141 (stepped from the USA instructions with the
    // guard-bit add.s; the host's sin(1) is 0x3F576AA4), row 0 = (c, 0, -s),
    // row 2 = (s, 0, c).
    let turned = libm_turn_y([1.0, 0.0, 0.0], 1.0);
    assert_eq!(turned[0].to_bits(), 0x3F0A_5141);
    assert_eq!(turned[1], 0.0);
    assert_eq!(turned[2].to_bits(), 0xBF57_6AA5);
    let turned = libm_turn_y([0.0, 0.0, 1.0], 1.0);
    assert_eq!(turned[0].to_bits(), 0x3F57_6AA5);
    assert_eq!(turned[2].to_bits(), 0x3F0A_5141);
}

#[test]
fn battle_camera_difference_wraps_both_angles_with_fmodf_and_add_s() {
    use crate::{fall_control::ee, world::fall_ground::fmodf};
    // CBtlCamera::Run 388BD4..388C04: fmodf by 2pi, `add.s` 2pi when negative.
    let wrapped = ee::add(fmodf(-0.1, TAU), TAU);
    assert_eq!(camera_wrap(-0.1).to_bits(), wrapped.to_bits());
    assert_eq!(camera_wrap(7.0).to_bits(), fmodf(7.0, TAU).to_bits());
    // 388C48..388CC4: d = c - a (or a - c), past pi `sub.s` 2pi - d.
    let a = camera_wrap(0.2);
    let c = camera_wrap(-0.1);
    let expected = ee::sub(TAU, ee::sub(c, a));
    assert_eq!(camera_difference(0.2, -0.1).to_bits(), expected.to_bits());
    assert_eq!(
        camera_difference(1.0, 0.5).to_bits(),
        ee::sub(1.0, 0.5).to_bits()
    );
}
