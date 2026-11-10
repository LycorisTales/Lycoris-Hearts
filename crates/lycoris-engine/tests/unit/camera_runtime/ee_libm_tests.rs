//! The LIBM.A routines ported bit for bit and the field sites that now call
//! them. Expected words come from stepping the USA instructions on exact
//! values with the dumps' COP1 rounding (ee-division-rounding.md: add/sub/mul
//! truncate, div.s and sqrt.s round to nearest, rsqrt.s truncates); where the
//! host's libm gives a different word, the comment names it.

use super::libm::{acosf, powf, sqrtf};
use crate::fall_control::ee;
use crate::world::fall_ground::atan2f;

fn word(value: f32) -> u32 {
    value.to_bits()
}

/// __ieee754_sqrtf 120250: the integer root, a negative word as
/// (x-x)/(x-x) = +Fmax, a denormal word returned as it is.
#[test]
fn libm_sqrtf_is_the_integer_root() {
    assert_eq!(word(sqrtf(2.0)), 0x3fb5_04f3);
    assert_eq!(word(sqrtf(10.0)), 0x404a_62c2);
    assert_eq!(word(sqrtf(0.3)), 0x3f0c_378c);
    assert_eq!(word(sqrtf(-4.0)), 0x7fff_ffff);
    assert_eq!(word(sqrtf(f32::from_bits(0x0000_0123))), 0x0000_0123);
}

/// __ieee754_acosf 11E8F0 on all three arms. The host rounds acos(0.8) to
/// 0x3F24BC7D and acos(0.9999) to 0x3C67B9D5.
#[test]
fn libm_acosf_matches_retail_words() {
    assert_eq!(word(acosf(0.8)), 0x3f24_bc7c);
    assert_eq!(word(acosf(0.9999)), 0x3c67_b9d4);
    assert_eq!(word(acosf(0.3)), 0x3fa2_0faf);
    assert_eq!(word(acosf(-0.7)), 0x4016_280a);
    assert_eq!(word(acosf(1.0)), 0);
    assert_eq!(word(acosf(-1.0)), 0x4049_0fda);
    assert_eq!(word(acosf(1.0e-20)), 0x3fc9_0fda);
}

/// __ieee754_powf 11F6C0, the general arm and the y = 1 / 2 / 0 shortcuts.
/// The host gives 0x3F3A9FBD for 0.9^3 and 0x3E9D9624 for 0.5^1.7.
#[test]
fn libm_powf_matches_retail_words() {
    assert_eq!(word(powf(0.9, 3.0)), 0x3f3a_9fbe);
    assert_eq!(word(powf(0.5, 1.7)), 0x3e9d_9623);
    assert_eq!(word(powf(0.75, 1.5)), 0x3f26_46e1);
    assert_eq!(word(powf(0.8, 2.5)), 0x3f12_8aff);
    assert_eq!(word(powf(0.37, 1.0)), word(0.37));
    assert_eq!(word(powf(0.37, 2.0)), word(ee::mul(0.37, 0.37)));
    assert_eq!(word(powf(0.37, 0.0)), word(1.0));
}

/// CVector::LookAt 1EAEE0: both angles through atan2f, the root by sqrt.s.
/// sqrt.s(58) rounds to nearest, 0x40F3B46A; atan2f(3, 7) (its div.s y/x
/// at 11F1D0 and atanf's at 121174.. now nearest) is 0x3ECF4DFA. The host's
/// atan2 gives 0x3EF79D8F for the pitch, where atan2f gives 0x3EF79D8D.
#[test]
fn movement_look_at_uses_atan2f() {
    let (pitch, yaw) = crate::movement::look_at([0.0; 3], [3.0, -4.0, 7.0]);
    assert_eq!(word(yaw), 0x3ecf_4dfa);
    assert_eq!(word(pitch), 0x3ef7_9d8d);
    assert_eq!(word(yaw), word(atan2f(3.0, 7.0)));
}

/// CThrowVector::SetParam 2BEDC0: VU0 length, atan2f heading, the height-0
/// arm's div.s.
#[test]
fn throw_set_param_uses_ee_words() {
    let params =
        crate::movement::throw_set_param_to_point(0, [3.0, 0.0, 7.0], false, 5.0, 1.0, 0.0);
    let horizontal = f32::from_bits(0x40f3_b469);
    assert_eq!(word(params.field_18), 0x3ecf_4dfa);
    let field_20 = ee::div(ee::mul(1.0, horizontal), ee::mul(2.0, 5.0));
    assert_eq!(word(params.field_20), word(field_20));
    assert_eq!(word(params.field_0c), word(ee::div(horizontal, field_20)));
}

/// CharacterControlByJoyPad 3883D0..388424: fmodf(3pi/2 - atan2f(z, x)).
/// atan2f(3, 7) is 0x3ECF4DFA (nearest div.s); the truncating `sub.s` from
/// 3pi/2 gives the same 0x4089D704 as with the old truncating divide.
#[test]
fn field_camera_yaw_uses_atan2f_and_fmodf() {
    assert_eq!(
        word(crate::field_control::camera_base_yaw(7.0, 3.0)),
        0x4089_d704
    );
}

/// CRadiPad::ReadPad 2BDF24..2BE000 rescales every stick read by
/// rsqrt.s(x*x + y*y) * min(sqrt.s, 90): a full diagonal lands on
/// 63.639603, and (40, -36) on 39.999996 / -35.999996, which the stored
/// cvt.w.s words read as 39 and -35.
#[test]
fn pad_stick_rescales_like_read_pad() {
    let pad = |sticks: [u8; 2]| crate::pad::Ps2PadState {
        connected: true,
        sticks: [sticks[0], sticks[1], 128, 128],
        ..crate::pad::Ps2PadState::default()
    };
    let [x, y] = pad([255, 255]).native_stick_position();
    assert_eq!((word(x), word(y)), (0x427e_8ef4, 0x427e_8ef4));
    let [x, y] = pad([200, 60]).native_stick_position();
    assert_eq!((word(x), word(y)), (0x421f_ffff, 0xc20f_ffff));
    assert_eq!(&pad([200, 60]).native_analog_words()[..2], &[39, -35]);
}

/// head_look's look-at is CVector::LookAt 1EAEE0, the movement port.
#[test]
fn head_look_look_at_is_the_lookat_port() {
    let (target, origin) = ([1.0, 2.0, 3.0], [4.0, -2.0, 10.0]);
    let head = crate::head_look::look_at(target, origin);
    let port = crate::movement::look_at(target, origin);
    assert_eq!(
        (head.0.to_bits(), head.1.to_bits()),
        (port.0.to_bits(), port.1.to_bits())
    );
}

/// MakeLookAtMatrix 1E8980 with eye == target: rsqrt.s of 0 is +Fmax, every
/// zero lane times it stays zero, so the basis is zero and only the eye
/// column survives; nothing is refused.
#[test]
fn look_at_world_keeps_a_coincident_eye_and_target() -> std::io::Result<()> {
    let matrix = super::look_at_world([1.0, 2.0, 3.0], [1.0, 2.0, 3.0], 0.0)?;
    for row in 0..3 {
        assert_eq!(&matrix[row][..3], &[0.0; 3]);
    }
    assert_eq!([matrix[0][3], matrix[1][3], matrix[2][3]], [1.0, 2.0, 3.0]);
    Ok(())
}

/// CRLHCamera::Run 2C14A8..2C14EC: the collision length includes the cross
/// point's Y. (0, 300, 400) is 500 long, half the 1000 radius, so the 1000
/// height scales by 1 - 0.5 = 0.5; the XZ length alone (400) gave 600.
#[test]
fn orbit_pose_collision_length_counts_the_cross_y() -> std::io::Result<()> {
    let mut orbit = super::orbit::OrbitCamera::default();
    orbit.flags = 2;
    let eye = orbit.pose([0.0; 3], |_, _, _| Ok((0.0, Some([0.0, 300.0, 400.0]))))?;
    assert_eq!(eye[1], 500.0);
    Ok(())
}

/// The CVector length CCharacterMove uses (29B7C0): VSQRT truncates, so
/// sqrt(58) is 0x40F3B469 where the host rounds to 0x40F3B46A.
#[test]
fn movement_length_is_the_vu0_truncated_root() {
    assert_eq!(word(crate::movement::length3([3.0, 0.0, 7.0])), 0x40f3_b469);
}

/// CQuaternion::GetLookAtVector 1E9720 and FromMatrix 1E8720 on exact words.
#[test]
fn quaternion_look_vector_and_from_matrix_follow_cop1() {
    assert_eq!(
        crate::movement::quaternion_look_at_vector([0.5, 0.5, 0.5, 0.5]),
        [0.0, 1.0, 0.0, 1.0]
    );
    let identity = crate::dynamics::IDENTITY;
    assert_eq!(
        crate::dynamics::quaternion_from_matrix(&identity),
        [0.0, 0.0, 0.0, 1.0]
    );
    let mut flip = identity;
    flip[1][1] = -1.0;
    flip[2][2] = -1.0;
    assert_eq!(
        crate::dynamics::quaternion_from_matrix(&flip),
        [1.0, 0.0, 0.0, 0.0]
    );
}

/// CCharacterRotate::Run 29F314 has no rate shortcut: a rate of 1 takes
/// powf(0, sync), which is 0 for sync 1 and 1 for sync 0 (y = 0 arm), so a
/// zero-sync Run turns by 1 - 1 = 0.
#[test]
fn rotate_rate_one_goes_through_powf() {
    assert_eq!(word(ee::sub(1.0, powf(0.0, 1.0))), word(1.0));
    assert_eq!(word(ee::sub(1.0, powf(0.0, 0.0))), 0);
}
