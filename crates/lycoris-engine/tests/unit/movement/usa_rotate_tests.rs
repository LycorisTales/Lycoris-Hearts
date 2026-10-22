use super::CharacterRotate;
use crate::placement::Posture;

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
