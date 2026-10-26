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
    window.input(WindowInput::Cancel);
    window.advance(9.0);
    window.input(WindowInput::Confirm);
    assert!(!window.finished);
    window.advance(9.0);
    window.input(WindowInput::Cancel);
    window.advance(9.0);
    window.input(WindowInput::Down);
    window.advance(9.0);
    window.input(WindowInput::Confirm);
    window.advance(9.0);
    assert!(!window.finished);
    window.advance(9.0);
    assert!(window.finished);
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
