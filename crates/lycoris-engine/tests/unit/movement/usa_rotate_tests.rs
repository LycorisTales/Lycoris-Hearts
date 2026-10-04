use super::{CharacterRotate, quaternion_facing_angle};
use crate::placement::Posture;

#[test]
fn movement_angle_gate_is_strict_and_rejects_unordered_limits() {
    let mut rotate = CharacterRotate::new(Posture::default());
    rotate.set_chara_posture_smooth(Posture::from_yaw(1.0));
    let angle = quaternion_facing_angle(rotate.current_quaternion, rotate.target_quaternion);
    assert!(!rotate.movement_allowed(angle));
    assert!(rotate.movement_allowed(f32::from_bits(angle.to_bits() + 1)));
    assert!(!rotate.movement_allowed(f32::NAN));
    assert!(!rotate.movement_allowed(0.0));
    rotate.set_chara_posture(Posture::default());
    assert!(!rotate.movement_allowed(0.0));
    assert!(rotate.movement_allowed(0.001));
}

#[test]
fn neutral_freeze_copies_the_current_quaternion_without_cancelling_state() {
    let mut rotate = CharacterRotate::new(Posture::default());
    rotate.set_chara_posture_smooth(Posture {
        pitch: 0.5,
        yaw: 1.0,
        roll: -0.2,
    });
    rotate.set_speed_limit(0.1, 3.0, None);
    rotate.run(1.0);
    let current = rotate.current_quaternion;
    let ramp = rotate.speed_ramp;
    rotate.freeze_current();
    assert_eq!(rotate.target_quaternion, current);
    assert_eq!(rotate.current_quaternion, current);
    assert_eq!(rotate.target, rotate.current);
    assert_eq!(rotate.speed_ramp, ramp);
    assert!(rotate.speed_limited);
    assert!(rotate.active);
}

#[test]
fn movement_angle_gate_uses_the_post_turn_remainder() {
    let mut rotate = CharacterRotate::new(Posture::default());
    rotate.set_chara_posture_smooth(Posture::from_yaw(1.0));
    rotate.set_speed_limit(0.25, 0.0, None);
    assert!(!rotate.movement_allowed(0.8));
    rotate.run(1.0);
    assert!(rotate.movement_allowed(0.8));
    assert!(!rotate.movement_allowed(0.7));
}

#[test]
fn timed_rotation_gate_uses_the_sampled_target_not_the_final_key() {
    let mut rotate = CharacterRotate::new(Posture::default());
    rotate.set_chara_posture_smooth(Posture::from_yaw(2.0));
    rotate.set_speed_limit(0.01, 0.0, None);
    rotate.timed_linear(4.0);
    for expected in [0.0, 0.5, 1.0, 1.5] {
        assert!((rotate.run(1.0).yaw - expected).abs() < 1e-6);
        assert_eq!(rotate.current_quaternion, rotate.target_quaternion);
        assert!(rotate.movement_allowed(0.01));
    }

    assert!((rotate.run(1.0).yaw - 1.6).abs() < 1e-6);
    assert!(!rotate.movement_allowed(0.3));
    assert!(rotate.movement_allowed(0.5));
}

#[test]
fn set_character_quaternion_preserves_raw_sign_and_the_retained_turn_owner() {
    let mut rotate = CharacterRotate::new(Posture::default());
    rotate.arm(
        super::RotateCapture::Vector([1.0, 2.0, 3.0]),
        13.0,
        5,
        Posture::from_yaw(0.2),
        Posture::default(),
    );
    rotate.set_chara_posture_smooth(Posture::from_yaw(0.9));
    rotate.set_speed_limit(0.15, 4.0, None);
    rotate.timed_linear(6.0);
    let saved = rotate.clone();
    let quaternion = crate::dynamics::root_quaternion([0.3, 0.6, -0.2]).map(|value| -value);

    rotate.set_chara_quaternion(quaternion);

    assert_eq!(rotate.current_quaternion(), quaternion);
    assert_eq!(rotate.target_quaternion, quaternion);
    assert_eq!(rotate.current, rotate.target);
    assert_eq!(rotate.capture, saved.capture);
    assert_eq!(rotate.duration, saved.duration);
    assert_eq!(rotate.axis_mask, saved.axis_mask);
    assert_eq!(rotate.offset, saved.offset);
    assert_eq!(rotate.timed, saved.timed);
    assert_eq!(rotate.speed_ramp, saved.speed_ramp);
    assert_eq!(rotate.speed_limited, saved.speed_limited);
    assert_eq!(rotate.active, saved.active);
}
