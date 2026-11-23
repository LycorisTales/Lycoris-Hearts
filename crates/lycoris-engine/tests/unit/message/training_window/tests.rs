use super::*;

#[test]
fn training_uses_progress_flags_locks_and_result_indices() {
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
    // Twenty lessons: the cursor's scroll pages by ten, keeping the row.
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
    assert_eq!(window.result, 0, "the manager answers on its next Run");
    window.run(1.0, None);
    assert_eq!((window.result, window.phase), (13, TrainingPhase::Exiting));
    assert_eq!(
        window.cursor_calls.deletes, 0,
        "the cursor waits for the frame-out"
    );
    window.run(4.0, None);
    window.send(12);
    assert_eq!(
        window.phase_clock(),
        4.,
        "frame-out must not restart an exiting list"
    );
    assert_eq!(
        window.cursor_calls.deletes, 1,
        "the frame-out deletes the cursor"
    );
    window.send(12);
    assert_eq!(window.cursor_calls.deletes, 1);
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

#[test]
fn training_reads_the_pad_words_as_ccamp_cursor_does() {
    use crate::pad::{CROSS, DOWN, UP};
    let mut window = TrainingWindow::new(1, [0; LESSONS]);
    window.send(11);
    window.run(0.0, None);
    window.run(9.0, None);
    assert!(window.accepting_input());
    // A new Cross drops the same-update direction.
    assert_eq!(
        window.run_with_pad(
            1.0,
            Some(WindowInput::Confirm),
            (CROSS | DOWN, CROSS | DOWN)
        ),
        vec![TrainingSound::Error]
    );
    assert_eq!(window.cursor, 0);
    // Repeat pulses alone move the cursor, one row each.
    for row in 1..=3 {
        assert_eq!(
            window.run_with_pad(1.0, Some(WindowInput::Down), (0, DOWN)),
            vec![TrainingSound::Move]
        );
        assert_eq!(window.cursor, row);
    }
    // Live words decide: a stale semantic Up does not act as well.
    window.run_with_pad(1.0, Some(WindowInput::Up), (DOWN, DOWN));
    assert_eq!(window.cursor, 4);
    // Idle words: the queued or policy input acts.
    window.run_with_pad(1.0, Some(WindowInput::Up), (0, 0));
    assert_eq!(window.cursor, 3);
    window.run_with_pad(1.0, None, (UP, UP));
    assert_eq!(window.cursor, 2);
}

/// Deleted mid-entry, the list's exit plays on from where its entry stood; a
/// settled list exits from its end.
#[test]
fn a_deleted_list_exits_from_where_its_entry_stood() {
    let mut window = TrainingWindow::new(1, [0; LESSONS]);
    window.send(11);
    window.run(4.0, None);
    window.send(12);
    assert_eq!(
        (window.phase, window.phase_clock(), window.exit_entry()),
        (TrainingPhase::Exiting, 0.0, 4.0)
    );
    let mut settled = TrainingWindow::new(1, [0; LESSONS]);
    settled.send(11);
    settled.run(TRANSITION_FRAMES, None);
    settled.run(1.0, Some(WindowInput::Cancel));
    settled.run(0.0, None);
    assert_eq!(
        (settled.phase, settled.exit_entry()),
        (TrainingPhase::Exiting, f32::MAX)
    );
}

/// Deleted mid-scroll, the list keeps its scrolled rows and pose for its exit.
#[test]
fn a_list_deleted_mid_scroll_keeps_the_scrolled_pose() {
    let mut window = TrainingWindow::new(1, [0; LESSONS]);
    window.send(11);
    window.run(TRANSITION_FRAMES, None);
    for _ in 0..10 {
        window.run(1.0, Some(WindowInput::Down));
    }
    assert_eq!(window.scroll_from, Some(0));
    window.run(3.0, None);
    window.send(12);
    window.run(2.0, None);
    assert_eq!(
        (window.phase, window.scroll_from, window.scroll_clock()),
        (TrainingPhase::Exiting, Some(0), 3.0)
    );
}

/// Deleted while the cursor held its scroll, the list ends the scroll once
/// its exit has played and plays its one-frame end PAF before it goes.
#[test]
fn a_held_scroll_ends_after_the_exit() {
    let mut window = TrainingWindow::new(1, [0; LESSONS]);
    window.send(11);
    window.run(TRANSITION_FRAMES, None);
    for _ in 0..10 {
        window.run(1.0, Some(WindowInput::Down));
    }
    assert!(window.cursor_scroll_held());
    window.send(12);
    window.run(TRANSITION_FRAMES, None);
    assert_eq!(window.phase, TrainingPhase::Exiting);
    assert_eq!(window.exit_scroll_end(), Some(0.0));
    assert!(window.scroll_from.is_none() && window.cursor_scroll_held());
    window.run(1.0, None);
    assert_eq!(window.phase, TrainingPhase::Finished);
    assert!(!window.cursor_scroll_held());
}
