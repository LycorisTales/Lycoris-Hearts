use super::*;
#[test]
fn analog_boundaries_and_character_options() {
    let choose = |radius, a, b| select_intent(0., 0., radius, true, 0, a, b);
    assert_eq!(choose(15., 1, 1).motion, 1);
    assert!(!choose(15., 1, 1).heading_requested);
    assert_eq!(choose(50., 1, 1).group, 0);
    assert_eq!(choose(51., 1, 1).group, 2);
    assert_eq!(choose(82., 1, 1).group, 2);
    assert_eq!(choose(83., 1, 1).group, 1);
    assert_eq!(choose(82., 0, 0).group, 0);
    assert_eq!(choose(45., 0, 0).rate, 0.5);
}
#[test]
fn dpad_is_camera_relative_and_analog_has_priority() {
    assert_eq!(select_intent(2., 0., 0., false, 0x40, 1, 1).yaw, 2.);
    assert_eq!(select_intent(2., 0., 0., false, 0x50, 1, 1).motion, 1);
    assert!(!select_intent(2., 0., 0., false, 0x50, 1, 1).heading_requested);
    let analog = select_intent(2., 1., 60., true, 0x10, 1, 1);
    assert_eq!(analog.group, 2);
    assert_eq!(analog.yaw, 1. + (2. - f32::from_bits(0x3fc90fdb)));
}

#[test]
fn partial_stick_rate_waits_for_a_literal_walk_and_finished_complement() {
    let intent = select_intent(0.0, 0.0, 25.0, true, 0, 1, 1);
    assert_eq!(intent.rate, 0.5);
    for motion in [0, 1, 7, 8, 9, 10, 33, 64] {
        assert!(
            (field_playback_rate(intent, motion, 12.0, 120) - 1.2).abs() < 0.00001,
            "motion{motion} must reset to rate1 before the hero multiplier"
        );
    }
    for motion in 2..=6 {
        assert!((field_playback_rate(intent, motion, -0.5, 120) - 1.2).abs() < 0.00001);
        assert!((field_playback_rate(intent, motion, 0.0, 120) - 0.6).abs() < 0.00001);
        assert_eq!(field_playback_rate(intent, motion, 5.0, 100), 0.5);
    }
    let mut idle = intent;
    constrain_motion(&mut idle, false, false, true);
    assert_eq!(
        field_playback_rate(idle, 3, 5.0, 200),
        0.5,
        "idle never receives the hero's movement multiplier"
    );
}

/// CharacterControlByJoyPad 38850C: the walk rate is an EE `div.s`, which
/// rounds to nearest (ee-division-rounding.md): 33 / 50 is 0x3F28F5C3, where
/// a truncating divide gives 0x3F28F5C2.
#[test]
fn walk_rate_is_a_nearest_divide() {
    let intent = select_intent(0., 0., 33., true, 0, 1, 1);
    assert_eq!((intent.group, intent.rate.to_bits()), (0, 0x3f28_f5c3));
}
