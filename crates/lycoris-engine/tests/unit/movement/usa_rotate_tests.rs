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

#[test]
fn stick_turn_lasts_until_another_rotate_type_is_written() {
    // Command 0x2D operation 6: rotate type 3, speed-limit flag 0.
    let armed = || {
        let mut rotate = CharacterRotate::new(Posture::from_yaw(0.4));
        rotate.set_speed_limit(0.1, 0.0, None);
        rotate.set_stick_turn();
        rotate
    };
    let rotate = armed();
    assert!(rotate.stick_turn());
    assert!(rotate.active);
    assert!(!rotate.speed_limited);
    assert_eq!(rotate.rate, 0.2);
    assert_eq!(rotate.capture, None);
    // The target and current postures keep their values.
    assert_eq!(rotate.target, Posture::from_yaw(0.4));
    assert_eq!(rotate.current, Posture::from_yaw(0.4));

    // The body rotation step's Euler((0, yaw, 0)) replaces the target only.
    let mut turned = armed();
    turned.set_stick_yaw(1.0);
    assert_eq!(turned.target, Posture::from_yaw(1.0));
    assert_eq!(
        turned.target_quaternion,
        super::posture_quaternion(Posture::from_yaw(1.0))
    );
    assert_eq!(turned.current, Posture::from_yaw(0.4));
    // Type 3 has no product with the rotation differ.
    assert!(!turned.absorb_root_rotation(Posture::default(), [0.0, 0.1, 0.0, 1.0]));
    assert_eq!(turned.current, Posture::from_yaw(0.4));
    // Setting a speed limit writes the speed-limit flag, not the type.
    turned.set_speed_limit(0.1, 0.0, None);
    assert!(turned.stick_turn());

    // Setting a target (type 1), the command 0x2D prologue (0), a smooth
    // posture set (0) and a move posture (2).
    let mut rotate = armed();
    rotate.arm(
        super::RotateCapture::Vector([1.0, 0.0, 0.0]),
        -1.0,
        2,
        Posture::default(),
        Posture::default(),
    );
    assert!(!rotate.stick_turn());
    let mut rotate = armed();
    rotate.reset();
    assert!(!rotate.stick_turn());
    let mut rotate = armed();
    rotate.set_chara_posture_smooth(Posture::from_yaw(1.0));
    assert!(!rotate.stick_turn());
    let mut rotate = armed();
    rotate.timed_linear(4.0);
    assert!(!rotate.stick_turn());
    let mut rotate = armed();
    rotate.timed_hermite(4.0);
    assert!(!rotate.stick_turn());
}

#[test]
fn stick_turn_leaves_the_digest_of_every_other_rotate_alone() {
    let words = |rotate: &CharacterRotate| {
        let mut words = Vec::new();
        rotate.fold_digest(&mut |word| words.push(word));
        words
    };
    let mut rotate = CharacterRotate::new(Posture::from_yaw(0.4));
    rotate.set_chara_posture_smooth(Posture::from_yaw(1.0));
    let plain = words(&rotate);
    // The `active` word: 1 without the mode, 3 with it.
    let at = 6 + 3 + 8 + 2;
    assert_eq!(plain[at], 1);
    rotate.stick = true;
    let stick = words(&rotate);
    assert_eq!(stick[at], 3);
    assert_eq!(stick.len(), plain.len());
}
