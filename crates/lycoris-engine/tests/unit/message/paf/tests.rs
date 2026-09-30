use super::*;

#[test]
fn set_param_starts_the_sequence_at_one_frame_a_run() {
    let mut sequence = Sequence::new(SLOT_TALK, MEMBER_BALLOON_FRAME, 0x5000_0000, 55);
    assert_eq!(sequence.speed, DEFAULT_SPEED);
    assert_eq!(sequence.clock, 0.0);
    sequence.run(1.0, 30.0);
    assert_eq!(sequence.clock, 1.0, "one PAF frame per gfSyncCount");
}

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

/// A sequence with no file still keeps its clock, so the report can say
/// which frame the console would be on.
#[test]
fn a_sequence_with_no_duration_only_accumulates() {
    let mut sequence = Sequence::new(SLOT_WINDOW, MEMBER_WINDOW_FRAME, 0x5000_0000, 55);
    sequence.speed = 1.0;
    sequence.run(2.0, 0.0);
    assert_eq!(sequence.clock, 2.0);
}
