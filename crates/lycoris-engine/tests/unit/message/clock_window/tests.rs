use super::*;

#[test]
fn the_face_changes_on_the_retail_plus_one_boundaries() {
    assert_eq!(face_at((DAY_START_TICK - 1) as i32), ClockFace::Night);
    assert_eq!(face_at(DAY_START_TICK as i32), ClockFace::Day);
    assert_eq!(face_at((NIGHT_START_TICK - 1) as i32), ClockFace::Day);
    assert_eq!(face_at(NIGHT_START_TICK as i32), ClockFace::Night);
}

#[test]
fn frame_out_retains_only_the_authored_nine_frame_exit() {
    let mut clock = ClockWindow::default();
    assert_eq!(clock.result(), -1);
    assert_eq!(clock.window_status(), 1);
    assert!(clock.send(11, DAY_START_TICK as i32, true));
    assert_eq!(clock.result(), 0);
    clock.run(1.0, DAY_START_TICK as i32, false);
    assert!(clock.snapshot().visible);
    assert!(clock.send(12, DAY_START_TICK as i32, true));
    assert_eq!(clock.snapshot().exit_elapsed_frames, Some(0.0));
    clock.run(EXIT_FRAMES - 1.0, NIGHT_START_TICK as i32, false);
    assert!(clock.snapshot().visible);
    assert_eq!(clock.snapshot().face, ClockFace::Day);
    clock.run(1.0, NIGHT_START_TICK as i32, false);
    assert!(!clock.snapshot().visible);
}

#[test]
fn held_open_and_invalidated_close_emit_one_move_sound_each() {
    let mut clock = ClockWindow::default();
    for _ in 0..120 {
        clock.send(11, DAY_START_TICK as i32, true);
        clock.run(1.0, DAY_START_TICK as i32, false);
    }
    assert_eq!(clock.take_move_sounds(), 1);
    clock.run(1.0, DAY_START_TICK as i32, true);
    for _ in 0..120 {
        clock.send(12, DAY_START_TICK as i32, true);
        clock.run(1.0, DAY_START_TICK as i32, true);
    }
    assert_eq!(clock.take_move_sounds(), 1);
    clock.send(11, DAY_START_TICK as i32, false);
    assert_eq!(clock.take_move_sounds(), 0);
    clock.send(11, DAY_START_TICK as i32, true);
    assert_eq!(clock.take_move_sounds(), 1);
}
