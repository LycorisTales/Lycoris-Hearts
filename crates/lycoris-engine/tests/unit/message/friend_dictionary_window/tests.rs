use super::*;

fn row(character: u16, state: u8, name_sort: u16, race_sort: u32) -> DictionaryRow {
    DictionaryRow {
        character,
        state,
        name_sort,
        race_sort,
    }
}

#[test]
fn completed_extra_precedes_both_sorts_and_preserves_selected_friend() {
    let mut window = FriendDictionaryWindow::default();
    window.set_rows(&[row(2, 2, 10, 2), row(1, 2, 20, 0)]);
    assert_eq!(
        window
            .rows
            .iter()
            .map(|row| row.character)
            .collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!(window.rows[0].state, 0xfe);
    window.cursor = 2;
    window.sort_mode = 0;
    window.rebuild_rows();
    assert_eq!(
        window
            .rows
            .iter()
            .map(|row| row.character)
            .collect::<Vec<_>>(),
        [0, 2, 1]
    );
    assert_eq!(window.rows[window.cursor].character, 2);
    window.sort_mode = 1;
    window.rebuild_rows();
    assert_eq!(
        window.rows[0].state, 0xfe,
        "Extra also precedes zero race key"
    );
    assert_eq!(window.rows[window.cursor].character, 2);
    assert_eq!(
        window.rows.iter().filter(|row| row.state == 0xfe).count(),
        1
    );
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
fn detail_pages_with_up_down_and_clears_new_on_leaving() {
    let mut window = FriendDictionaryWindow::default();
    window.set_rows(&[row(1, 1, 1, 1), row(2, 0, 2, 2), row(3, 1, 3, 3)]);
    window.send(super::super::window::message::OPEN);
    window.run(1.0, None);
    window.run(TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(TRANSITION_FRAMES, None);
    assert_eq!(window.phase, DictionaryPhase::Detail);
    assert_eq!(window.rows[window.cursor].state, 1, "new while open");
    window.run(1.0, Some(WindowInput::NextTab));
    assert_eq!(window.rows[window.cursor].character, 1, "L1/R1 do not page");
    window.run(1.0, Some(WindowInput::Down));
    assert_eq!(
        window.rows[window.cursor].character, 3,
        "unknown row skipped"
    );
    assert_eq!(window.selected_character, Some(3));
    assert_eq!(window.rows[0].state, 2, "leaving the page removes new");
    assert_eq!(window.rows[window.cursor].state, 1);
    window.run(1.0, Some(WindowInput::Down));
    assert_eq!(window.rows[window.cursor].character, 1, "wraps");
    window.run(1.0, Some(WindowInput::Up));
    assert_eq!(window.rows[window.cursor].character, 3);
    window.run(1.0, Some(WindowInput::Cancel));
    assert_eq!(window.phase, DictionaryPhase::List);
    assert_eq!(window.rows[window.cursor].state, 2);
    // All known: the leading completion row is not a detail page.
    let mut complete = FriendDictionaryWindow::default();
    complete.set_rows(&[row(1, 2, 1, 1), row(2, 2, 2, 2)]);
    assert_eq!(complete.rows.first().map(|row| row.state), Some(0xfe));
    complete.send(super::super::window::message::OPEN);
    complete.run(1.0, None);
    complete.run(TRANSITION_FRAMES, None);
    complete.run(1.0, Some(WindowInput::Down));
    complete.run(CURSOR_MOVE_FRAMES, None);
    complete.run(1.0, Some(WindowInput::Down));
    complete.run(CURSOR_MOVE_FRAMES, None);
    complete.run(1.0, Some(WindowInput::Confirm));
    complete.run(TRANSITION_FRAMES, None);
    complete.run(1.0, Some(WindowInput::Down));
    assert_eq!(complete.rows[complete.cursor].character, 1);
    // One known friend: nothing pages and the new mark stays.
    let mut single = FriendDictionaryWindow::default();
    single.set_rows(&[row(1, 1, 1, 1), row(2, 0, 2, 2)]);
    single.send(super::super::window::message::OPEN);
    single.run(1.0, None);
    single.run(TRANSITION_FRAMES, None);
    single.run(1.0, Some(WindowInput::Confirm));
    single.run(TRANSITION_FRAMES, None);
    single.run(1.0, Some(WindowInput::Down));
    assert_eq!(single.rows[single.cursor].state, 1);
}

#[test]
fn shoulders_page_the_list_by_ten_keeping_the_row() {
    use crate::pad::{L2, R2};
    // Unknown even rows keep the completion entry out of the list.
    let rows: Vec<_> = (1..=24)
        .map(|c| row(c, (c % 2) as u8, c, c.into()))
        .collect();
    let mut window = FriendDictionaryWindow::default();
    window.set_rows(&rows[..24]);
    window.send(super::super::window::message::OPEN);
    window.run(1.0, None);
    window.run(TRANSITION_FRAMES, None);
    window.cursor = 3;
    // More than ten rows: CCampCursor pages on the repeat word too.
    window.run_with_pad(1.0, None, (R2, R2));
    assert_eq!((window.first, window.cursor), (10, 13));
    window.run_with_pad(1.0, None, (0, R2));
    assert_eq!((window.first, window.cursor), (14, 17), "end page clamps");
    window.run_with_pad(1.0, None, (0, R2));
    assert_eq!(window.cursor, 23, "the end page's last row first");
    window.run(CURSOR_MOVE_FRAMES, None);
    window.run_with_pad(1.0, None, (0, R2));
    assert_eq!(window.cursor, 23, "held R2 does not wrap");
    window.run_with_pad(1.0, None, (R2, R2));
    assert_eq!((window.first, window.cursor), (0, 0));
    window.run(CURSOR_MOVE_FRAMES, None);
    // Same-Run R1 + L2 on a bound list: OnPush sorts (3A9578, no cursor
    // change), then CCampCursor::Run pages (31F1A0).
    window.run_with_pad(1.0, Some(WindowInput::NextTab), (L2, L2));
    assert_eq!(window.sort_mode, 0, "L1/R1 still sort first");
    assert_eq!((window.first, window.cursor), (14, 23), "then L2 pages");
    assert_eq!(
        window.take_sounds(),
        [
            vec![FriendDictionarySound::Cursor; 4],
            vec![FriendDictionarySound::WindowMove],
            vec![FriendDictionarySound::Cursor]
        ]
        .concat()
    );
    // Ten rows or fewer: only OnPush's fresh press pages.
    let mut short = FriendDictionaryWindow::default();
    short.set_rows(&rows[..6]);
    short.send(super::super::window::message::OPEN);
    short.run(1.0, None);
    short.run(TRANSITION_FRAMES, None);
    short.run_with_pad(1.0, None, (0, L2));
    assert_eq!(short.cursor, 0);
    short.run_with_pad(1.0, None, (L2, L2));
    assert_eq!((short.first, short.cursor), (0, 5));
    assert_eq!(short.take_sounds(), [FriendDictionarySound::Cursor]);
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
    // A fitting list: Cross 3A9400 returns before the fits guard 3A95F8.
    let mut short = open(&rows[..6], 1);
    short.run_with_pad(1.0, Some(WindowInput::Confirm), both);
    assert_eq!((short.first, short.cursor), (0, 1));
    assert_eq!(short.take_sounds(), [FriendDictionarySound::Warning]);
    // A bound list: the warning Cross keeps the cursor, so CCampCursor::Run
    // still pages after OnPush (31F238).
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
    // An accepted Cross stops the list (SetWorking(false)): no page.
    let mut accepted = open(&rows, 0);
    accepted.run_with_pad(1.0, Some(WindowInput::Confirm), both);
    assert_eq!(accepted.phase, DictionaryPhase::Detail);
    assert_eq!((accepted.first, accepted.cursor), (0, 0));
    assert_eq!(accepted.take_sounds(), [FriendDictionarySound::Decide]);
}

#[test]
fn unknown_rows_are_listed_and_cancel_publishes_two() {
    let mut window = FriendDictionaryWindow::default();
    window.set_rows(&[row(1, 0, 1, 1), row(2, 1, 2, 2)]);
    window.send(super::super::window::message::OPEN);
    window.run(1.0, None);
    window.run(TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, Some(WindowInput::Down));
    assert_eq!(window.rows[window.cursor].character, 2);

    window.run(CURSOR_MOVE_FRAMES, None);
    window.run(1.0, Some(WindowInput::Cancel));
    assert_eq!(window.phase, DictionaryPhase::Exiting);
    assert_eq!(window.result, RESULT_DONE);
    assert_eq!(
        window.take_sounds(),
        vec![
            FriendDictionarySound::Warning,
            FriendDictionarySound::Cursor,
            FriendDictionarySound::Cancel,
        ]
    );
}
