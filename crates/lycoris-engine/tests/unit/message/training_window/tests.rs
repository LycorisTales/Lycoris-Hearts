use super::*;

#[test]
fn training_uses_progress_flags_locks_and_native_result_indices() {
    assert_eq!(TrainingWindow::flag_base(4, 19), Some(1438));
    assert_eq!(TrainingWindow::flag_base(0, 0), None);
    let mut states = [0; 20];
    states[0] = 3;
    states[11] = 2;
    let mut window = TrainingWindow::new(4, states);
    assert_eq!(window.result, -1, "START leaves the native result idle");
    assert_eq!(window.cursor, 1, "first not-completed lesson");
    assert!(!window.has_drawable());
    assert!(window.send(11));
    assert_eq!(window.result, 0);
    assert_eq!(window.run(0.0, None), Some(TrainingSound::Open));
    assert_eq!(window.run(0.0, None), None, "OPEN sound is emitted once");
    window.run(9.0, None);
    assert_eq!(
        window.run(1.0, Some(WindowInput::Confirm)),
        Some(TrainingSound::Error)
    );
    assert_eq!(window.result, 0);
    // Twenty lessons: CCampCursor's ICampScroll pages by ten, keeping the row.
    assert_eq!(
        window.run(1.0, Some(WindowInput::NextTab)),
        Some(TrainingSound::Move)
    );
    assert_eq!((window.cursor, window.first), (11, 10));
    window.run(1.0, Some(WindowInput::PreviousTab));
    assert_eq!((window.cursor, window.first), (1, 0));
    for _ in 0..10 {
        window.run(1.0, Some(WindowInput::Down));
        window.run(9.0, None);
    }
    assert_eq!(window.cursor, 11);
    assert_eq!(window.first, 2);
    assert_eq!(window.lesson_packet(11), Some(76));
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(window.result, 13);
    window.run(4.0, None);
    window.send(12);
    assert_eq!(
        window.phase_clock(),
        4.,
        "frame-out must not restart an exiting list"
    );
    window.run(5.0, None);
    assert_eq!(window.phase, TrainingPhase::Finished);
    assert_eq!(window.result, 13, "choice survives the last child Run");
    window.run(1.0, None);
    assert_eq!(
        window.result, -1,
        "next manager Run releases script close polling"
    );
    let mut complete = TrainingWindow::new(1, [3; 20]);
    assert_eq!((complete.cursor, complete.first), (19, 10));
    complete.send(11);
    complete.run(0.0, None);
    complete.run(9.0, None);
    for _ in 0..10 {
        complete.run(1.0, Some(WindowInput::Up));
    }
    assert_eq!(
        (complete.cursor, complete.first, complete.scroll_from),
        (9, 9, Some(10))
    );
    assert!(!complete.accepting_input());
    complete.run(8.0, Some(WindowInput::Confirm));
    assert_eq!(
        complete.result, 0,
        "scroll owns input until all9frames finish"
    );
    complete.run(1.0, None);
    assert!(complete.accepting_input());
}
