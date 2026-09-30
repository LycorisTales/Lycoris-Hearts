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
fn native_group_overrides_keep_flag334_as_slow_movement() {
    let mut intent = select_intent(0.0, 0.0, 90.0, true, 0, 1, 1);
    constrain_motion(&mut intent, true, false, true);
    assert_eq!(
        (intent.motion, intent.group),
        (2, 2),
        "the live effect selects group2 before flag890 tests group0"
    );
    constrain_motion(&mut intent, true, true, false);
    assert_eq!(
        (intent.motion, intent.group),
        (2, 0),
        "flag334 restricts movement to group0; it does not stop the hero"
    );
    assert!(intent.heading_requested);
    constrain_motion(&mut intent, false, false, true);
    assert_eq!((intent.motion, intent.group), (1, 0));
    assert!(
        intent.heading_requested,
        "flag890 changes the motion, not the separately selected heading"
    );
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

#[test]
fn camera_octant_orientation_and_native_hero_rate() {
    assert_eq!(camera_base_yaw(1., 0.), f32::from_bits(0x4096cbe4));
    assert!((camera_base_yaw(0., 1.) - std::f32::consts::PI).abs() < 0.000001);
    assert_eq!(hero_speed_percent(0, false, false), 120);
    assert_eq!(hero_speed_percent(180, false, false), 150);
    assert_eq!(hero_speed_percent(180, false, true), 200);
    assert_eq!(hero_speed_percent(180, true, true), 100);
}
