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
