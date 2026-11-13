use super::*;

fn row(character: u16, state: u8, name_sort: u16, race_sort: u32) -> DictionaryRow {
    DictionaryRow {
        character,
        state,
        name_sort,
        race_sort,
    }
}

/// The change icons' clock keeps running after the view's entry has ended
/// (the entry clock holds at its end; the icons stood still on it), and
/// restarts with the entry when the view changes.
#[test]
fn the_view_clock_runs_on_past_the_entry_and_restarts_with_a_new_view() {
    let mut window = FriendDictionaryWindow::default();
    window.set_rows(&[row(2, 1, 20, 1), row(1, 2, 10, 2), row(3, 0, 30, 3)]);
    window.send(super::super::window::message::OPEN);
    window.run(1.0, None);
    window.run(TRANSITION_FRAMES, None);
    window.run(30.0, None);
    let list = window.publish();
    assert_eq!(list.phase, DictionaryPhase::List);
    assert_eq!(list.entry_clock(), TRANSITION_FRAMES);
    assert!(list.view_clock() > TRANSITION_FRAMES + 20.0);
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, None);
    let detail = window.publish();
    assert_eq!(detail.phase, DictionaryPhase::Detail);
    assert_eq!(detail.view_clock(), detail.entry_clock());
    assert!(detail.view_clock() < TRANSITION_FRAMES);
}

#[test]
fn rows_sort_open_detail_and_return_to_list() {
    let mut window = FriendDictionaryWindow::default();
    window.set_rows(&[row(2, 1, 20, 1), row(1, 2, 10, 2), row(3, 0, 30, 3)]);
    window.send(super::super::window::message::OPEN);
    window.run(1.0, None);
    window.run(TRANSITION_FRAMES, None);
    assert_eq!(window.phase, DictionaryPhase::List);
    assert!(
        window.take_sounds().is_empty(),
        "frame-in is silent natively"
    );
    assert_eq!(window.rows[0].character, 2);
    window.run(1.0, Some(WindowInput::Confirm));
    // The push stops the list; the manager makes the detail one Run later.
    assert_eq!(window.phase, DictionaryPhase::List);
    window.run(1.0, None);
    assert_eq!(window.phase, DictionaryPhase::Detail);
    assert_eq!(window.selected_character, Some(2));
    assert_eq!(window.outgoing_phase, Some(DictionaryPhase::List));
    window.run(TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Cancel));
    assert_eq!(window.phase, DictionaryPhase::List);
    assert_eq!(window.outgoing_character, Some(2));
    window.run(TRANSITION_FRAMES, None);
    assert_eq!(window.selected_character, None);
    window.run(1.0, Some(WindowInput::NextTab));
    assert_eq!(window.rows[0].character, 1);
    assert_eq!(
        window.take_sounds(),
        vec![
            FriendDictionarySound::Decide,
            FriendDictionarySound::Cancel,
            FriendDictionarySound::WindowMove,
        ]
    );
}

#[test]
fn same_run_cross_and_shoulder_follow_the_on_push_chain() {
    use crate::pad::{CROSS, R2};
    let rows: Vec<_> = (1..=24)
        .map(|c| row(c, (c % 2) as u8, c, c.into()))
        .collect();
    let open = |rows: &[DictionaryRow], cursor: usize| {
        let mut window = FriendDictionaryWindow::default();
        window.set_rows(rows);
        window.send(super::super::window::message::OPEN);
        window.run(1.0, None);
        window.run(TRANSITION_FRAMES, None);
        window.cursor = cursor;
        window
    };
    let both = (CROSS | R2, CROSS | R2);
    // A fitting list: Cross returns before the fits guard.
    let mut short = open(&rows[..6], 1);
    short.run_with_pad(1.0, Some(WindowInput::Confirm), both);
    assert_eq!((short.first, short.cursor), (0, 1));
    assert_eq!(short.take_sounds(), [FriendDictionarySound::Warning]);
    // A bound list: the warning Cross keeps the cursor, so the cursor still
    // pages after the push.
    let mut long = open(&rows, 1);
    long.run_with_pad(1.0, Some(WindowInput::Confirm), both);
    assert_eq!((long.first, long.cursor), (10, 11));
    assert_eq!(
        long.take_sounds(),
        [
            FriendDictionarySound::Warning,
            FriendDictionarySound::Cursor
        ]
    );
    // An accepted Cross stops the list: no page.
    let mut accepted = open(&rows, 0);
    accepted.run_with_pad(1.0, Some(WindowInput::Confirm), both);
    accepted.run(1.0, None);
    assert_eq!(accepted.phase, DictionaryPhase::Detail);
    assert_eq!((accepted.first, accepted.cursor), (0, 0));
    assert_eq!(accepted.take_sounds(), [FriendDictionarySound::Decide]);
}

mod pad_words {
    //! The dictionary reads the Run's pad words itself and consumes nothing
    //! (the list cursor, the detail and the complete window). Each manager
    //! case passes the semantic input the session derives from the same words.
    use super::*;
    use crate::message::window::{Overlay, WindowProcessState, message};
    use crate::message::window_manager::WindowRuntime;
    use crate::pad::{CIRCLE, CROSS, DOWN, L1};

    const DICTIONARY: u32 = 22;
    const TRAINING: u32 = 17;

    fn rows() -> Vec<DictionaryRow> {
        // One unknown row keeps the completion entry out of the list.
        vec![row(1, 2, 1, 1), row(2, 2, 2, 2), row(3, 0, 3, 3)]
    }

    fn dictionary(manager: &WindowRuntime) -> &FriendDictionaryWindow {
        match &manager.get(DICTIONARY).expect("window 22 is open").state {
            WindowProcessState::FriendDictionary(window) => window,
            _ => panic!("window 22 is the friend dictionary"),
        }
    }

    fn training_cursor(manager: &WindowRuntime) -> usize {
        match &manager.get(TRAINING).expect("window 17 is open").state {
            WindowProcessState::Training(window) => window.cursor,
            _ => panic!("window 17 is the training manager"),
        }
    }

    /// The dictionary list, with the training list opened before it when
    /// `with_training`.
    fn open(with_training: bool) -> WindowRuntime {
        let mut manager = WindowRuntime::default();
        manager.set_overlay_running(Overlay::Field, true);
        if with_training {
            assert!(manager.send(0, TRAINING, message::START, None));
            assert!(manager.send(0, TRAINING, message::OPEN, None));
        }
        manager.set_friend_dictionary_rows(&rows());
        assert!(manager.send(0, DICTIONARY, message::START, None));
        assert!(manager.send(0, DICTIONARY, message::OPEN, None));
        manager.run(1, 1.0, None, None);
        manager.run(2, TRANSITION_FRAMES, None, None);
        assert!(dictionary(&manager).accepting_input());
        manager.take_sounds();
        manager
    }

    #[test]
    fn the_dictionary_and_an_earlier_list_both_move_on_one_press() {
        let mut manager = open(true);
        manager.set_save_load_pad(DOWN, DOWN);
        manager.run(3, 1.0, Some(WindowInput::Down), None);
        assert_eq!(training_cursor(&manager), 1);
        assert_eq!(dictionary(&manager).cursor, 1);
        let sounds = manager.take_sounds();
        assert_eq!(
            sounds
                .iter()
                .filter(|(_, id, se)| *id == DICTIONARY && se.id == 0)
                .count(),
            1
        );
    }

    #[test]
    fn a_held_down_repeats_in_the_list() {
        let mut manager = open(true);
        for (tick, row) in [(3, 1), (4, 2)] {
            manager.set_save_load_pad(0, DOWN);
            // Six frames end the cursor slide (CURSOR_MOVE_FRAMES).
            manager.run(tick, 6.0, Some(WindowInput::Down), None);
            assert_eq!(dictionary(&manager).cursor, row);
        }
    }

    #[test]
    fn cross_beats_the_same_run_direction_and_shoulder() {
        let mut window = FriendDictionaryWindow::default();
        window.set_rows(&rows());
        window.send(message::OPEN);
        window.run(1.0, None);
        window.run(TRANSITION_FRAMES, None);
        let sort = window.sort_mode;
        // The push tests Cross before L1/R1; the session's
        // one input would have been the shoulder.
        window.run_with_pad(
            1.0,
            Some(WindowInput::PreviousTab),
            (CROSS | L1 | DOWN, CROSS | L1 | DOWN),
        );
        window.run(1.0, None);
        assert_eq!(window.phase, DictionaryPhase::Detail);
        assert_eq!(window.selected_character, Some(1));
        assert_eq!(window.sort_mode, sort);
        assert_eq!(window.take_sounds(), [FriendDictionarySound::Decide]);
    }

    #[test]
    fn the_detail_pages_on_new_presses_only() {
        let mut window = FriendDictionaryWindow::default();
        window.set_rows(&rows());
        window.send(message::OPEN);
        window.run(1.0, None);
        window.run(TRANSITION_FRAMES, None);
        window.run_with_pad(1.0, None, (CROSS, CROSS));
        window.run(1.0, None);
        window.run(TRANSITION_FRAMES, None);
        // The portrait: state 2 -> 3 with alpha
        // 16 * 9 = 144, clamped to 0x80, so the texture is ready.
        window.run(TRANSITION_FRAMES, None);
        assert_eq!(window.detail_texture_state, DETAIL_TEXTURE_READY);
        assert!(window.accepting_input());
        window.take_sounds();
        // The detail reads the new-press word alone: a repeat pulse does nothing.
        window.run_with_pad(1.0, Some(WindowInput::Down), (0, DOWN));
        assert_eq!(window.selected_character, Some(1));
        window.run_with_pad(1.0, Some(WindowInput::Down), (DOWN, DOWN));
        assert_eq!(window.selected_character, Some(2));
        assert_eq!(window.take_sounds(), [FriendDictionarySound::WindowMove]);
        // Circle comes before the directions.
        window.run_with_pad(1.0, Some(WindowInput::Down), (CIRCLE | DOWN, CIRCLE | DOWN));
        assert_eq!(window.phase, DictionaryPhase::List);
        assert_eq!(window.take_sounds(), [FriendDictionarySound::Cancel]);
    }

    #[test]
    fn the_detail_pages_only_once_its_portrait_texture_is_ready() {
        let mut window = FriendDictionaryWindow::default();
        window.set_rows(&rows());
        window.send(message::OPEN);
        window.run(1.0, None);
        window.run(TRANSITION_FRAMES, None);
        window.run_with_pad(1.0, None, (CROSS, CROSS));
        window.run(1.0, None);
        // Opening starts the portrait load: state 1, alpha 0.
        assert_eq!(window.detail_texture_state, 1);
        for _ in 0..8 {
            window.run(1.0, None);
        }
        // Run 1: state 1 -> 2; runs 2..8: alpha 16 per Run.
        assert_eq!(
            (window.detail_texture_state, window.detail_texture_alpha),
            (3, 112)
        );
        window.take_sounds();
        // Run 9: the entry has ended, but the input still sees the state at
        // 3, so Down is refused; then the alpha reaches 0x80.
        window.run_with_pad(1.0, Some(WindowInput::Down), (DOWN, DOWN));
        assert_eq!(window.selected_character, Some(1));
        assert_eq!(window.detail_texture_state, DETAIL_TEXTURE_READY);
        assert!(window.take_sounds().is_empty());
        // Run 10 pages, and the next portrait starts loading.
        window.run_with_pad(1.0, Some(WindowInput::Down), (DOWN, DOWN));
        assert_eq!(window.selected_character, Some(2));
        assert_eq!(window.detail_texture_state, 2);
        assert_eq!(window.take_sounds(), [FriendDictionarySound::WindowMove]);
        // Circle is taken while the portrait loads.
        window.run_with_pad(1.0, None, (CIRCLE, CIRCLE));
        assert_eq!(window.phase, DictionaryPhase::List);
    }

    #[test]
    fn the_policy_cancel_still_closes_the_dictionary() {
        let mut manager = open(false);
        manager.run(3, 1.0, None, Some(0));
        // The push answers 1; the manager reflects it next Run.
        assert_eq!(dictionary(&manager).result, RESULT_RUNNING);
        manager.run(4, 1.0, None, None);
        assert_eq!(dictionary(&manager).phase, DictionaryPhase::Exiting);
        assert_eq!(dictionary(&manager).result, RESULT_DONE);
    }
}

/// The detail's page change empties the texts with a delay of 2, each Run
/// counts it down and the texts refill at 0, so the texts are missing for the
/// change's own Run. The top picture attaches on its second Run and fades in
/// by 16 a Run to 0x80.
#[test]
fn detail_texts_wait_two_runs_and_the_top_picture_fades_in() {
    use crate::pad::{CROSS, DOWN};
    let mut window = FriendDictionaryWindow::default();
    window.set_rows(&[row(1, 2, 1, 1), row(2, 2, 2, 2), row(3, 0, 3, 3)]);
    window.send(super::super::window::message::OPEN);
    window.run(1.0, None);
    // The frame-in Run: Init's state 1, then the element Run takes 2.
    assert_eq!(window.top_texture_state, 2);
    assert_eq!(window.publish().top_alpha, None);
    window.run(1.0, None);
    assert_eq!(window.publish().top_alpha, Some(16));
    for _ in 0..7 {
        window.run(1.0, None);
    }
    assert_eq!(window.top_texture_state, DETAIL_TEXTURE_READY);
    assert_eq!(window.publish().top_alpha, Some(0x80));
    window.run(TRANSITION_FRAMES, None);
    assert!(window.accepting_input());
    window.run_with_pad(1.0, None, (CROSS, CROSS));
    window.run(1.0, None);
    assert_eq!(window.phase, DictionaryPhase::Detail);
    window.run(TRANSITION_FRAMES, None);
    window.run(TRANSITION_FRAMES, None);
    assert_eq!(window.detail_texture_state, DETAIL_TEXTURE_READY);
    window.run_with_pad(1.0, Some(WindowInput::Down), (DOWN, DOWN));
    assert_eq!(window.selected_character, Some(2));
    assert!(window.publish().detail_message_hidden);
    window.run(1.0, None);
    assert!(!window.publish().detail_message_hidden);
}
