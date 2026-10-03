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
