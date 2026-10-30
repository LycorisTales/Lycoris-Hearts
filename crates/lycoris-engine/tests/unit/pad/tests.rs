use super::*;
#[test]
fn native_analog_direction_threshold_and_disconnect() {
    let mut pad = Ps2PadState::default();
    pad.sample(true, 0, [128, 37, 0, 255], [0; 12]);
    assert_eq!(pad.native_direction_bits(), 0);
    pad.sample(true, 0, [128, 36, 128, 128], [0; 12]);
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
    let mut pad = Ps2PadState::default();
    pad.sample(true, 0, [0, 128, 255, 128], [0; 12]);
    let mut stored = [0; 4];
    pad.zero_sign_flips(stored);
    stored = pad.native_analog_words();
    assert_eq!(stored, [-90, 0, 90, 0]);
    pad.sample(true, 0, [255, 128, 0, 128], [0; 12]);
    pad.zero_sign_flips(stored);
    assert_eq!(pad.sticks, [128, 128, 128, 128]);
    stored = pad.native_analog_words();
    assert_eq!(stored, [0; 4]);
    pad.sample(true, 0, [255, 128, 0, 128], [0; 12]);
    pad.zero_sign_flips(stored);
    assert_eq!(pad.native_analog_words(), [90, 0, -90, 0]);
}
