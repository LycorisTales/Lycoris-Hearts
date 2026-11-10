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
    // USA CEvItemGet_NewItemList::OnPush 395418..3954B8: Circle on a row
    // only jumps the cursor to the End stop, with the Cancel sound.
    assert_eq!(press(&mut window, WindowInput::Cancel), vec![2]);
    assert_eq!((window.phase, window.incoming_cursor), (Phase::Incoming, 1));
    // 3954C0..3955E8: Circle on the End stop opens the ask window with the
    // OK sound; CEvLastAskWindow::Init 39453C starts the cursor on point 1,
    // the answer that leaves.
    assert_eq!(press(&mut window, WindowInput::Cancel), vec![1]);
    assert_eq!(window.phase, Phase::ConfirmLeave);
    assert!(window.leave_yes);
    window.advance(9.0);
    // CPresentAskWindow::OnPush 399AC0: Circle answers 2 with the Cancel
    // sound; NewItemList::Work 394FB0 hands the cursor back to the End stop
    // at once while the ask window's exit 478 plays out.
    assert_eq!(press(&mut window, WindowInput::Cancel), vec![2]);
    assert_eq!((window.phase, window.incoming_cursor), (Phase::Incoming, 1));
    assert!(window.confirm_closing && window.accepting_input());
    assert!(!window.exiting && !window.finished);
    // 395128..395258: Cross on the End stop asks again; 399A54: Cross on
    // point 1 answers 1, and Work 394FE0 stops the list in the same Run.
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
    // CEvItemGet_MyItemList::OnPush 3962E0.
    assert_eq!(window.input_with_pads(None, (SQUARE, SQUARE)), vec![1]);
    assert_eq!(window.detail(), Some((1, 0.0, None)));
    window.advance(1.0);
    // 3964A0: Cross closes the detail silently; no swap is requested.
    assert!(
        window
            .input_with_pads(Some(WindowInput::Confirm), (CROSS, CROSS))
            .is_empty()
    );
    assert_eq!(window.pending_swap, None);
    assert_eq!(window.detail(), Some((1, f32::MAX, Some(0.0))));
    window.advance(9.0);
    assert_eq!(window.detail(), None);
    Ok(())
}
