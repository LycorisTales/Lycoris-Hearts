use super::*;

#[test]
fn restart_wraps_the_clock() {
    let mut sequence = Sequence::new(SLOT_TALK, MEMBER_CURSOR, 0x5000_0000, 50);
    sequence.speed = 1.0;
    sequence.clock = 29.5;
    sequence.run(1.0, 30.0);
    assert!((sequence.clock - 0.5).abs() < 1e-5);
}

/// Mode 0 clamps and stays clamped.
#[test]
fn stop_clamps() {
    let mut sequence = Sequence::new(SLOT_TALK, MEMBER_BALLOON_FRAME, 0x5000_0000, 55);
    sequence.mode = LoopMode::Stop;
    sequence.speed = 1.0;
    sequence.clock = 19.0;
    sequence.run(4.0, 20.0);
    assert_eq!(sequence.clock, 20.0);
    sequence.run(4.0, 20.0);
    assert_eq!(sequence.clock, 20.0);
}
