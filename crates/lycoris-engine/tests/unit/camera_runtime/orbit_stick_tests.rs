use super::OrbitCamera;
use crate::pad::R3;

const STICK_FLAG: u32 = 0x8000_0000;

fn stick_orbit(flags: u32) -> OrbitCamera {
    OrbitCamera {
        flags,
        limits: [0.1, -0.1, 0.002],
        ..OrbitCamera::default()
    }
}

/// CRLHCamera::Run 2C0B4C: without flags bit 31 the pad block is skipped, so
/// a full push and an R3 press leave the Run bit for bit as it was.
#[test]
fn right_stick_and_r3_do_nothing_without_flag_bit_31() {
    let mut pushed = stick_orbit(3);
    let mut resting = pushed.clone();
    pushed.set_field_pad([90, -90], R3);
    pushed.advance(1.0);
    resting.advance(1.0);
    assert_eq!(pushed, resting);
    assert_eq!(pushed.stick_mode, 0);
    assert_eq!(
        (pushed.yaw, pushed.velocity, pushed.radius, pushed.height),
        (0.0, 0.0, 1000.0, 1000.0)
    );
}

/// 2C0BF0..2C0C3C: AddAcceleration(-(0x3B8EFA35 * x) / 128, false). A full
/// 90 is mul.s 0x3EC90FDA (truncated), over 128 0x3B490FDA; the step then
/// turns the yaw from 0 to 2 pi less that, 0x40C8F6B9, and +0x60 keeps the
/// friction off for this step. The Y word is not read in this mode.
#[test]
fn right_stick_turns_the_orbit_by_the_retail_acceleration() {
    let mut orbit = stick_orbit(STICK_FLAG);
    orbit.set_field_pad([90, 45], 0);
    orbit.advance(1.0);
    assert_eq!(orbit.velocity.to_bits(), 0xbb49_0fda);
    assert_eq!(orbit.yaw.to_bits(), 0x40c8_f6b9);
    assert_eq!((orbit.radius, orbit.height), (1000.0, 1000.0));
    // The words are this Run's: the next Run reads a pad at rest, and the
    // friction (+0x1C, 0.002) brakes the turn.
    orbit.advance(1.0);
    assert_eq!(orbit.velocity.to_bits(), 0xba8b_fad6);
    // 2C164C..2C167C: the sum is held inside +0x14/+0x18.
    let mut clamped = OrbitCamera {
        flags: STICK_FLAG,
        limits: [0.001, -0.001, 0.0],
        ..OrbitCamera::default()
    };
    clamped.set_field_pad([90, 0], 0);
    clamped.advance(1.0);
    assert_eq!(clamped.velocity, -0.001);
    clamped.set_field_pad([-90, 0], 0);
    clamped.advance(1.0);
    assert_eq!(clamped.velocity, 0.001);
}

/// 2C0BB0..2C0BD8: a new R3 press flips siMode. In mode 1 the stick adds
/// 20 * x / 128 to the radius (2C0C50..2C0C8C) and 20 * y / 128 to the height
/// (2C0C90..2C0CCC) and turns nothing; a second press gives the turn back.
#[test]
fn r3_toggles_the_stick_between_turn_and_radius_height() {
    let mut orbit = stick_orbit(STICK_FLAG);
    orbit.set_field_pad([64, -32], R3);
    orbit.advance(1.0);
    assert_eq!(orbit.stick_mode, 1);
    assert_eq!((orbit.radius, orbit.height), (1010.0, 995.0));
    assert_eq!((orbit.yaw, orbit.velocity), (0.0, 0.0));
    // Held R3 is no new press: the mode stays.
    orbit.set_field_pad([64, 0], 0);
    orbit.advance(1.0);
    assert_eq!(orbit.stick_mode, 1);
    assert_eq!((orbit.radius, orbit.height), (1020.0, 995.0));
    orbit.set_field_pad([0, 0], R3);
    orbit.advance(1.0);
    assert_eq!(orbit.stick_mode, 0);
    orbit.set_field_pad([64, 90], 0);
    orbit.advance(1.0);
    assert_eq!((orbit.radius, orbit.height), (1020.0, 995.0));
    // -(0x3B8EFA35 * 64) / 128 is exact: half the constant.
    assert_eq!(orbit.velocity.to_bits(), 0xbb0e_fa35);
}
