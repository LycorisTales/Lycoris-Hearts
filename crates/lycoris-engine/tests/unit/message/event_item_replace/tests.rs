use super::*;
fn data() -> Vec<u8> {
    let mut bytes = vec![0; 28 * 6];
    for n in 1..6 {
        bytes[n * 28 + 0x14] = 0x10;
        bytes[n * 28 + 0x15] = 0x80;
    }
    bytes[5 * 28 + 0x15] = 0x81;
    bytes
}
fn inventory() -> PersonalInventory {
    PersonalInventory {
        first: [ItemInfo([0; 4]); 10],
        second: [ItemInfo([0; 4]); 100],
    }
}
#[test]
fn swap_preserves_displaced_stack_and_cancel_preserves_inventory() -> io::Result<()> {
    let bytes = data();
    let table = ItemParameters::parse(&bytes, 6)?;
    let mut inv = inventory();
    inv.second[0] = ItemInfo([1, 0, 7, 0]);
    let mut window = Replacement::new(&[(2, 3)], &inv, &table)?;
    window.advance(9.0);
    window.input(WindowInput::Confirm);
    window.advance(9.0);
    window.input(WindowInput::Confirm);
    assert!(window.apply_pending(&mut inv, &table)?);
    assert_eq!(inv.get(0), Some(&ItemInfo([2, 0, 3, 0])));
    assert_eq!(window.incoming[0], (1, 7));
    assert_eq!(window.phase, Phase::Incoming);
    let checkpoint = window;
    window.advance(9.0);
    let press = |window: &mut Replacement, input| window.input_with_pads(Some(input), (0, 0));
    // Circle on a row only jumps the cursor to the End stop, with the Cancel
    // sound.
    assert_eq!(press(&mut window, WindowInput::Cancel), vec![2]);
    assert_eq!((window.phase, window.incoming_cursor), (Phase::Incoming, 1));
    // Circle on the End stop opens the ask window with the OK sound; the ask
    // window starts the cursor on point 1, the answer that leaves.
    assert_eq!(press(&mut window, WindowInput::Cancel), vec![1]);
    assert_eq!(window.phase, Phase::ConfirmLeave);
    assert!(window.leave_yes);
    window.advance(9.0);
    // The ask window's Circle answers 2 with the Cancel sound; the list hands
    // the cursor back to the End stop at once while the ask window's exit 478
    // plays out.
    assert_eq!(press(&mut window, WindowInput::Cancel), vec![2]);
    assert_eq!((window.phase, window.incoming_cursor), (Phase::Incoming, 1));
    assert!(window.confirm_closing && window.accepting_input());
    assert!(!window.exiting && !window.finished);
    // Cross on the End stop asks again; Cross on point 1 answers 1, and the
    // list stops in the same update.
    assert_eq!(press(&mut window, WindowInput::Confirm), vec![1]);
    assert_eq!(window.phase, Phase::ConfirmLeave);
    assert!(!window.confirm_closing);
    window.advance(9.0);
    assert_eq!(press(&mut window, WindowInput::Confirm), vec![1]);
    assert!(window.exiting);
    window.advance(8.0);
    assert!(window.confirm_closing && !window.finished);
    window.advance(1.0);
    assert!(window.finished && !window.confirm_closing);
    assert!(!window.gone, "the lists are destroyed this Run");
    window.advance(1.0);
    assert!(window.gone, "and gone the next");
    assert_eq!(checkpoint.incoming[0], (1, 7));
    assert_eq!(inv.get(0).unwrap().item(), 2);
    Ok(())
}
#[test]
fn protected_equipped_special_and_duplicate_stack_are_not_replaced() -> io::Result<()> {
    let mut bytes = data();
    bytes[3 * 28 + 0x15] = 0;
    let table = ItemParameters::parse(&bytes, 6)?;
    let mut inv = inventory();
    inv.first[0] = ItemInfo([5, 0, 1, 0]);
    inv.second[0] = ItemInfo([1, 0, 1, 1]);
    inv.second[1] = ItemInfo([3, 0, 1, 0]);
    inv.second[2] = ItemInfo([2, 0, 4, 0]);
    let original = inv.clone();
    for i in 0..4 {
        assert!(swap(&mut inv, &table, i, ItemInfo([2, 0, 1, 0]))?.is_none());
    }
    assert_eq!(inv, original);
    let mut window = Replacement::new(&[(3, 1)], &inv, &table)?;
    assert_eq!(window.owned_len, 3);
    assert!(!window.can_leave);
    window.advance(9.0);
    window.input(WindowInput::Cancel);
    assert_eq!(window.phase, Phase::Incoming);
    Ok(())
}
#[test]
fn mandatory_key_blocks_exit_even_after_the_last_legal_swap() -> io::Result<()> {
    let mut bytes = data();
    bytes[3 * 28 + 0x15] = 0;
    bytes[5 * 28 + 0x15] = 1;
    let table = ItemParameters::parse(&bytes, 6)?;
    let mut inv = inventory();
    inv.second[0] = ItemInfo([1, 0, 7, 0]);
    let mut window = Replacement::new(&[(5, 1), (3, 1)], &inv, &table)?;
    let confirm = crate::pad::confirm_button();
    let acknowledge = |window: &mut Replacement| {
        window.input(WindowInput::Cancel);
        window.input(WindowInput::Confirm);
        assert_eq!(window.caution(), Some((0.0, false)));
        window.input_with_pads(Some(WindowInput::Confirm), (confirm, confirm));
    };
    // Taking the second reward does not make the remaining key optional.
    acknowledge(&mut window);
    assert!(!window.apply_pending(&mut inv, &table)?);
    assert_eq!(window.phase, Phase::Incoming);
    window.input(WindowInput::Up);
    window.input(WindowInput::Confirm);
    window.input(WindowInput::Confirm);
    assert!(window.apply_pending(&mut inv, &table)?);
    assert_eq!(inv.second[0], ItemInfo([3, 0, 1, 0]));
    assert_eq!(window.incoming[1], (1, 7));
    acknowledge(&mut window);
    assert!(!window.apply_pending(&mut inv, &table)?);
    assert_eq!(window.phase, Phase::Incoming);
    assert!(!window.can_leave && !window.exiting);
    assert_eq!(window.incoming[0], (5, 1));
    Ok(())
}

#[test]
fn owned_list_square_opens_the_present_detail_until_any_press() -> io::Result<()> {
    use crate::pad::{CROSS, SQUARE};
    let bytes = data();
    let table = ItemParameters::parse(&bytes, 6)?;
    let mut inv = inventory();
    inv.second[0] = ItemInfo([1, 0, 7, 0]);
    let mut window = Replacement::new(&[(2, 3)], &inv, &table)?;
    window.advance(9.0);
    window.input(WindowInput::Confirm);
    assert_eq!(window.phase, Phase::Owned);
    window.advance(9.0);
    // The owned-item list's push.
    assert_eq!(window.input_with_pads(None, (SQUARE, SQUARE)), vec![1]);
    assert_eq!(window.detail(), Some((1, 0.0, None)));
    window.advance(1.0);
    // Cross closes the detail silently; no swap is requested.
    assert!(
        window
            .input_with_pads(Some(WindowInput::Confirm), (CROSS, CROSS))
            .is_empty()
    );
    assert_eq!(window.pending_swap, None);
    // Its exit plays on from where its entry stood.
    assert_eq!(window.detail(), Some((1, 1.0, Some(0.0))));
    window.advance(9.0);
    assert_eq!(window.detail(), None);
    Ok(())
}
/// The new-item list's push: the caution opens on the End stop, when ending is
/// not allowed, with the Warning sound, holds the cursor, and Cross or Circle
/// closes it with OK. Square warns on the End stop and opens a reward's detail
/// with OK, which any fresh button but R3 closes with OK.
#[test]
fn the_incoming_list_has_its_caution_and_detail_windows() -> io::Result<()> {
    use crate::pad::{CIRCLE, CROSS, DOWN, R3, SQUARE, UP};
    let mut bytes = data();
    bytes[3 * 28 + 0x15] = 0;
    let table = ItemParameters::parse(&bytes, 6)?;
    let mut inv = inventory();
    inv.second[0] = ItemInfo([1, 0, 1, 0]);
    let mut window = Replacement::new(&[(3, 1)], &inv, &table)?;
    assert!(!window.can_leave);
    window.advance(9.0);
    // Square on the reward row (item 3): the detail opens with OK.
    assert_eq!(window.input_with_pads(None, (SQUARE, SQUARE)), vec![1]);
    assert_eq!(window.detail(), Some((3, 0.0, None)));
    // R3 alone (0xFFFB clears it) leaves it open; any other fresh button,
    // a direction included, closes it with OK and the cursor stays.
    assert!(window.input_with_pads(None, (R3, R3)).is_empty());
    assert_eq!(
        window.input_with_pads(Some(WindowInput::Down), (DOWN, DOWN)),
        vec![1]
    );
    assert_eq!(window.incoming_cursor, 0);
    assert_eq!(window.detail(), Some((3, 0.0, Some(0.0))));
    // To the End stop; Square there only warns.
    window.input_with_pads(Some(WindowInput::Down), (DOWN, DOWN));
    assert_eq!(window.incoming_cursor, 1);
    assert_eq!(window.input_with_pads(None, (SQUARE, SQUARE)), vec![3]);
    // Cross on End when ending is not allowed: the caution, with the Warning
    // sound.
    assert_eq!(
        window.input_with_pads(Some(WindowInput::Confirm), (CROSS, CROSS)),
        vec![3]
    );
    assert_eq!(window.caution(), Some((0.0, false)));
    assert!(
        window
            .input_with_pads(Some(WindowInput::Up), (UP, UP))
            .is_empty()
    );
    assert_eq!(window.incoming_cursor, 1);
    window.advance(2.0);
    assert_eq!(
        window.input_with_pads(Some(WindowInput::Cancel), (CIRCLE, CIRCLE)),
        vec![1]
    );
    assert_eq!(window.caution(), Some((0.0, true)));
    assert_eq!(window.caution_entry(), 2.0);
    assert_eq!(window.phase, Phase::Incoming);
    Ok(())
}
/// The owned-item list's push: Cross with the index at or past the count warns;
/// an empty list keeps one point.
#[test]
fn cross_on_an_empty_owned_list_warns() -> io::Result<()> {
    let bytes = data();
    let table = ItemParameters::parse(&bytes, 6)?;
    let inv = inventory();
    let mut window = Replacement::new(&[(2, 3)], &inv, &table)?;
    assert_eq!(window.owned_len, 0);
    window.advance(9.0);
    window.input(WindowInput::Confirm);
    assert_eq!(window.phase, Phase::Owned);
    window.advance(9.0);
    assert_eq!(
        window.input_with_pads(Some(WindowInput::Confirm), (crate::pad::CROSS, 0)),
        vec![3]
    );
    assert_eq!(window.pending_swap, None);
    Ok(())
}
/// Detail windows are single-instance (id 1), so the lists' Square guard counts
/// every detail window in the manager, closing ones too, and opens no new one
/// while two remain.
#[test]
fn square_opens_no_third_detail_while_two_are_closing() -> io::Result<()> {
    use crate::pad::{CROSS, SQUARE};
    let bytes = data();
    let table = ItemParameters::parse(&bytes, 6)?;
    let mut inv = inventory();
    inv.second[0] = ItemInfo([1, 0, 7, 0]);
    let mut window = Replacement::new(&[(2, 3)], &inv, &table)?;
    window.advance(9.0);
    window.input(WindowInput::Confirm);
    window.advance(9.0);
    for _ in 0..2 {
        assert_eq!(window.input_with_pads(None, (SQUARE, SQUARE)), vec![1]);
        assert!(window.input_with_pads(None, (CROSS, CROSS)).is_empty());
    }
    assert_eq!(window.live_details(), 2);
    assert!(window.input_with_pads(None, (SQUARE, SQUARE)).is_empty());
    assert_eq!(window.detail(), Some((1, 0.0, Some(0.0))));
    window.advance(9.0);
    assert_eq!(window.live_details(), 0);
    assert_eq!(window.input_with_pads(None, (SQUARE, SQUARE)), vec![1]);
    Ok(())
}
/// A detail closed mid-entry keeps where its entry stood for its exit, and a
/// second closing one keeps its own beside it.
#[test]
fn closing_details_keep_their_entry_pose() -> io::Result<()> {
    use crate::pad::{CROSS, SQUARE};
    let bytes = data();
    let table = ItemParameters::parse(&bytes, 6)?;
    let mut inv = inventory();
    inv.second[0] = ItemInfo([1, 0, 7, 0]);
    let mut window = Replacement::new(&[(2, 3)], &inv, &table)?;
    window.advance(9.0);
    window.input(WindowInput::Confirm);
    window.advance(9.0);
    window.input_with_pads(None, (SQUARE, SQUARE));
    window.advance(3.0);
    window.input_with_pads(None, (CROSS, CROSS));
    window.input_with_pads(None, (SQUARE, SQUARE));
    window.advance(1.0);
    window.input_with_pads(None, (CROSS, CROSS));
    let entries: Vec<_> = window.details().iter().map(|detail| detail.1).collect();
    assert_eq!(entries, vec![1.0, 3.0]);
    Ok(())
}
/// The lists and the final ask take pushes while their entries play; a list
/// switch made during the entry waits for it, and the exits start from where
/// the entries stood.
#[test]
fn pushes_during_entries_and_exits_from_their_pose() -> io::Result<()> {
    let bytes = data();
    let table = ItemParameters::parse(&bytes, 6)?;
    let mut inv = inventory();
    inv.second[0] = ItemInfo([1, 0, 7, 0]);
    let mut window = Replacement::new(&[(2, 3)], &inv, &table)?;
    window.advance(2.0);
    window.input(WindowInput::Confirm);
    assert_eq!(window.phase, Phase::Owned);
    window.advance(3.0);
    assert_eq!(window.focus_clock(), 0.0);
    window.advance(5.0);
    assert_eq!(window.focus_clock(), 5.0);

    let mut window = Replacement::new(&[(2, 3)], &inv, &table)?;
    window.advance(1.0);
    window.input(WindowInput::Cancel);
    window.input(WindowInput::Cancel);
    assert_eq!(window.phase, Phase::ConfirmLeave);
    window.advance(4.0);
    window.input(WindowInput::Confirm);
    assert!(window.exiting && window.confirm_closing);
    assert_eq!((window.confirm_entry(), window.panel_entry()), (4.0, 5.0));
    window.advance(2.0);
    assert_eq!(window.panel_entry(), 5.0);
    Ok(())
}
