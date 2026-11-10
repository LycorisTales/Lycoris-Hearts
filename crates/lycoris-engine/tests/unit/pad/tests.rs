use super::*;
#[test]
fn native_analog_direction_threshold_and_disconnect() {
    let mut pad = Ps2PadState::default();
    pad.sample(true, 0, [128, 37, 0, 255], [0; 12]);
    assert_eq!(pad.native_direction_bits(), 0);
    // ReadPad 2BDF90..2BE000 rescales by rsqrt.s(1, 3600) * sqrt.s(3600):
    // rsqrt.s truncates its own divide (ee-division-rounding.md case C), so
    // 1/60 is 0x3C888888, the mul.s product chops below 1 and a -60 axis
    // reads -59.999996 (0xC26FFFFF), short of the -60 compare at
    // 2BE0F8..2BE180. A -61 axis reads -60.999996 and sets UP.
    pad.sample(true, 0, [128, 36, 128, 128], [0; 12]);
    assert_eq!(pad.native_direction_bits(), 0);
    pad.sample(true, 0, [128, 35, 128, 128], [0; 12]);
    assert_eq!(pad.native_direction_bits(), UP);
    pad.sample(true, 0, [255, 255, 128, 128], [0; 12]);
    assert_eq!(pad.native_direction_bits(), RIGHT | DOWN);
    pad.sample(false, 0, [255; 4], [0; 12]);
    assert_eq!(pad.native_direction_bits(), 0);
}
#[test]
fn edges_and_disconnect_are_tick_based() {
    let mut pad = Ps2PadState::default();
    pad.sample(true, CROSS | START, [0, 255, 128, 128], [31; 12]);
    assert_eq!(pad.pressed, CROSS | START);
    pad.sample(true, CROSS, [128; 4], [7; 12]);
    assert_eq!(pad.pressed, 0);
    assert_eq!(pad.released, START);
    pad.sample(false, CROSS, [0; 4], [255; 12]);
    assert_eq!(pad.released, CROSS);
    assert_eq!(pad.held, 0);
    assert_eq!(pad.sticks, [128; 4]);
    assert_eq!(pad.pressure, [0; 12]);
}
#[test]
fn host_polls_preserve_short_press_and_latest_analog() {
    let mut queued = Ps2PadState::default();
    let mut device = Ps2PadState::default();
    device.sample(true, CROSS, [10; 4], [80; 12]);
    queued.accumulate_sample(device);
    device.sample(true, 0, [20; 4], [0; 12]);
    queued.accumulate_sample(device);
    assert_eq!(
        (queued.held, queued.pressed, queued.released),
        (0, CROSS, CROSS)
    );
    assert_eq!(queued.sticks, [20; 4]);
    assert_eq!(queued.pressure, [0; 12]);
    queued.accumulate_sample(Ps2PadState::default());
    assert_eq!(queued.pressed, 0);
}
#[test]
fn a_stick_crossing_center_reads_zero_for_one_read() {
    // ReadPad 2BDEE0..2BDF20: full left, then full right, then right again.
    // 2BDF90..2BE000: a full axis is 90 * (rsqrt.s 1/sqrt(8100), whose
    // divide truncates to 0x3C360B60, * sqrt.s 90) = -89.99999
    // (0xC2B3FFFF), whose cvt.w.s word at 2BE1F0 is -89, as the
    // `Jack Lighting` dump stores (ee-division-rounding.md case C).
    let mut pad = Ps2PadState::default();
    pad.sample(true, 0, [0, 128, 255, 128], [0; 12]);
    let mut stored = [0; 4];
    pad.zero_sign_flips(stored);
    stored = pad.native_analog_words();
    assert_eq!(stored, [-89, 0, 89, 0]);
    pad.sample(true, 0, [255, 128, 0, 128], [0; 12]);
    pad.zero_sign_flips(stored);
    assert_eq!(pad.sticks, [128, 128, 128, 128]);
    stored = pad.native_analog_words();
    assert_eq!(stored, [0; 4]);
    pad.sample(true, 0, [255, 128, 0, 128], [0; 12]);
    pad.zero_sign_flips(stored);
    assert_eq!(pad.native_analog_words(), [89, 0, -89, 0]);
}
#[test]
fn a_full_axis_matches_the_jack_lighting_dump() {
    // ee-division-rounding.md case C: axes (0, 90) for the left pair. The
    // rsqrt.s divide truncates (word 89, not 90) and the radius `sqrt.s` at
    // 2BE1A0 rounds to nearest: sqrt(0x42B3FFFF^2 chopped) is 0x42B3FFFF
    // (+0x40), where a truncated root would be 0x42B3FFFE.
    let mut pad = Ps2PadState::default();
    pad.sample(true, 0, [128, 255, 128, 128], [0; 12]);
    let [x, y] = pad.native_stick_position();
    assert_eq!((x.to_bits(), y.to_bits()), (0, 0x42b3_ffff));
    assert_eq!(pad.native_analog_words(), [0, 89, 0, 0]);
    let (_, radius) = crate::world::stick_rotate::stick_polar([x, y]);
    assert_eq!(radius.to_bits(), 0x42b3_ffff);
}
