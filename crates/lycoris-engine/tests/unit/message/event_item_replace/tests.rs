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
fn owned_view_retains_first_row_and_waits_for_authored_scroll() -> io::Result<()> {
    let bytes = data();
    let table = ItemParameters::parse(&bytes, 6)?;
    let mut inv = inventory();
    inv.second[..12].fill(ItemInfo([1, 0, 1, 0]));
    let mut window = Replacement::new(&[(2, 1)], &inv, &table)?;
    window.advance(9.0);
    window.input(WindowInput::Confirm);
    for _ in 0..8 {
        window.input(WindowInput::Down);
    }
    assert_eq!(
        (window.owned_cursor, window.owned_first, window.scroll_from),
        (8, 1, Some(0))
    );
    window.input(WindowInput::Up);
    assert_eq!(window.owned_cursor, 8, "PAF438 still owns the scroll");
    assert!(!window.owned_layout_reset);
    window.advance(9.0);
    assert!(
        window.owned_layout_reset,
        "USA31D058 plays436 at scroll end"
    );
    window.input(WindowInput::Up);
    assert_eq!(
        (window.owned_cursor, window.owned_first),
        (7, 1),
        "Up moves within the retained page"
    );
    window.owned_cursor = 0;
    window.owned_first = 0;
    window.input_with_pad(WindowInput::Up, 0);
    assert_eq!(
        window.owned_cursor, 0,
        "held input cannot wrap the long list"
    );
    window.input_with_pad(WindowInput::Up, 0x10);
    assert_eq!((window.owned_cursor, window.owned_first), (11, 4));
    // A long list pages through CCampCursor's ICampScroll: the end page's
    // last row wraps on a fresh R2, and L2 from the top reaches the end.
    assert_eq!(window.input_with_pad(WindowInput::NextTab, 0x200), Some(0));
    assert_eq!((window.owned_cursor, window.owned_first), (0, 0));
    window.input(WindowInput::PreviousTab);
    assert_eq!((window.owned_cursor, window.owned_first), (11, 4));
    window.input(WindowInput::PreviousTab);
    assert_eq!((window.owned_cursor, window.owned_first), (7, 0));
    // The ICampScroll pages on the repeat word, so a held L2 keeps paging
    // (USA31F1A0), but only a fresh press wraps (31D460).
    let held = (0, crate::pad::L2);
    assert_eq!(window.input_with_pads(None, held), vec![0]);
    assert_eq!((window.owned_cursor, window.owned_first), (0, 0));
    assert!(window.input_with_pads(None, held).is_empty());
    assert_eq!((window.owned_cursor, window.owned_first), (0, 0));
    // A same-Run Cross on an unreleasable row only warns (3961CC), and the
    // bound list still pages after it.
    window.owned[0].releasable = false;
    let both = (
        crate::pad::CROSS | crate::pad::R2,
        crate::pad::CROSS | crate::pad::R2,
    );
    assert_eq!(
        window.input_with_pads(Some(WindowInput::Confirm), both),
        vec![3, 0]
    );
    assert_eq!((window.owned_cursor, window.owned_first), (4, 4));
    Ok(())
}

#[test]
#[ignore = "requires read-only original USA PAF8"]
fn actual_usa_focus_slides_both_lists_and_preserves_scroll_reset() -> io::Result<()> {
    use lycoris_formats::paf;
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_SOURCE required"))?;
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let archive = paf::read_archive(source.as_ref(), 8, 32 * 1024 * 1024)?
        .ok_or_else(|| io::Error::other("USA PAF8 missing"))?;
    let member = |id: u16| {
        archive
            .member(usize::from(id), &paf::Limits::default())
            .unwrap()
            .unwrap()
    };
    for id in [442, 444, 452, 454] {
        assert_eq!(member(id).duration, 5);
    }
    let bytes = data();
    let table = ItemParameters::parse(&bytes, 6)?;
    let mut inv = inventory();
    inv.second[..12].fill(ItemInfo([1, 0, 1, 0]));
    let mut window = Replacement::new(&[(2, 1)], &inv, &table)?;
    window.advance(9.0);
    let position = |window: &Replacement, incoming| {
        let (base, tracks) = window.list_pafs(incoming);
        let mut pool = member(base);
        for (id, clock) in tracks.into_iter().flatten() {
            pool.compose_animation(&member(id), clock);
        }
        pool.evaluate(0.0, [0, 0]).primitives[if incoming { 10 } else { 20 }]
            .position
            .unwrap()
    };
    window.input(WindowInput::Confirm);
    // Independent export usa-event-focus-paf-34: owned442 moves32 per
    // reached block, incoming454 moves31; neither is a guessed offset.
    for (owned, incoming) in [(86, -272), (54, -303), (22, -334), (-10, -365), (-42, -396)] {
        assert_eq!(position(&window, false), [owned, -90]);
        assert_eq!(position(&window, true), [incoming, -90]);
        window.advance(1.0);
    }
    for _ in 0..8 {
        window.input(WindowInput::Down);
    }
    window.advance(9.0);
    assert!(window.owned_layout_reset);
    assert_eq!(
        position(&window, false)[0],
        -42,
        "scroll reset must not slide again"
    );
    let checkpoint = window;
    window.input(WindowInput::Cancel);
    for (owned, incoming) in [(-42, -396), (-10, -365), (22, -334), (54, -303), (86, -272)] {
        assert_eq!(position(&window, false)[0], owned);
        assert_eq!(position(&window, true)[0], incoming);
        window.advance(1.0);
    }
    assert_eq!(position(&checkpoint, false)[0], -42);
    window.input(WindowInput::Confirm);
    window.advance(5.0);
    assert_eq!(
        position(&window, false)[0],
        -42,
        "reentering the retained list must not double the slide"
    );
    assert_eq!(position(&window, true)[0], -396);
    Ok(())
}
