use super::*;
use crate::pad::CROSS;

#[test]
fn non_shop_confirmation_retains_parent_and_present_waits_for_caller() {
    for subtype in [0, 2, 7] {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 1,
            character_b: 48,
            field_08: subtype,
            field_09: 0,
        }));
        window.set_session(&[row(42, 4)], 0);
        window.send(11);
        window.run(11., None);
        window.run(1., Some(WindowInput::Confirm));
        assert_eq!(window.focus, ItemSelectFocus::Confirm);
        assert_eq!(window.take_action(), None);
        window.run(1., Some(WindowInput::Cancel));
        assert!(!window.accepting_input());
        window.run(1., None);
        assert_eq!(window.focus, ItemSelectFocus::List);
        assert_eq!(window.take_action(), None);
        window.run(1., Some(WindowInput::Confirm));
        window.run(1., Some(WindowInput::Confirm));
        assert_eq!(window.take_action(), None, "child has only released");
        window.run(1., Some(WindowInput::Confirm));
        if subtype == 7 {
            assert_eq!(
                window.take_action(),
                Some(ItemSelectAction::Gift {
                    from: 1,
                    to: 48,
                    item: 42,
                    source_slot: 0,
                })
            );
            assert_eq!(window.result, 0, "manager precedes list Work");
            window.run(1., Some(WindowInput::Confirm));
            assert_eq!((window.phase, window.result), (ItemSelectPhase::Decided, 1));
            assert_eq!(window.committed_item, Some(42));
            assert_eq!(window.take_action(), None);
            window.send(12);
            assert_eq!(window.result, 1);
            window.run(11., None);
            assert_eq!(window.result, -1);
        } else {
            assert!(matches!(
                window.take_action(),
                Some(ItemSelectAction::Transfer { item: 42, .. })
            ));
            assert_eq!(window.phase, ItemSelectPhase::Active);
        }
    }
}

fn row(item: u16, kind: u8) -> ItemSelectRow {
    ItemSelectRow {
        item,
        count: 3,
        maximum_quantity: 3,
        source_slot: 0,
        kind,
        price: 25,
        owned: 0,
        owned_marker: false,
        enabled: true,
        purchasable: true,
    }
}

#[test]
fn gramophone_insert_and_remove_confirm_before_transfer() {
    for subtype in [4, 5] {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 23,
            character_b: 41,
            field_08: subtype,
            field_09: 0,
        }));
        window.set_session(&[row(42, 5)], 0);
        window.send(11);
        window.run(COMMON_TRANSITION_FRAMES, None);
        window.run(1.0, Some(WindowInput::Confirm));
        assert_eq!(window.focus, ItemSelectFocus::Confirm);
        assert_eq!(window.take_action(), None);
        window.run(1.0, Some(WindowInput::Confirm));
        window.run(1.0, None);
        assert_eq!(
            window.take_action(),
            Some(ItemSelectAction::Transfer {
                from: 23,
                to: 41,
                item: 42,
                count: 1,
                source_slot: 0,
            })
        );
    }
}

#[test]
fn shop_uses_quantity_and_yes_confirmation_before_transaction() {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    window.set_session(&[row(11, 2)], 100);
    window.send(11);
    window.run(COMMON_TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, Some(WindowInput::Up));
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(
        window.take_action(),
        Some(ItemSelectAction::Shop {
            buyer: 1,
            seller: 264,
            player: 1,
            buying: true,
            item: 11,
            count: 2,
            unit_price: 25,
            source_slot: 0,
        })
    );
}

#[test]
fn odd_transfer_and_sell_subtypes_keep_parameter_a_as_source() {
    for subtype in [1, 3, 5, 7, 9] {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 23,
            character_b: 41,
            field_08: subtype,
            field_09: 0,
        }));
        let kind = if subtype == 5 { 5 } else { 4 };
        window.set_session(&[row(11, kind)], 100);
        window.send(11);
        window.run(11.0, None);
        window.run(1.0, Some(WindowInput::Confirm));
        if subtype == 9 {
            window.run(1.0, Some(WindowInput::Confirm));
            window.run(1.0, Some(WindowInput::Confirm));
            assert!(matches!(
                window.take_action(),
                Some(ItemSelectAction::Shop {
                    buyer: 41,
                    seller: 23,
                    player: 23,
                    buying: false,
                    ..
                })
            ));
        } else {
            window.run(1.0, Some(WindowInput::Confirm));
            window.run(1.0, None);
            let action = window.take_action();
            if subtype == 7 {
                assert!(matches!(
                    action,
                    Some(ItemSelectAction::Gift {
                        from: 23,
                        to: 41,
                        ..
                    })
                ));
            } else {
                assert!(matches!(
                    action,
                    Some(ItemSelectAction::Transfer {
                        from: 23,
                        to: 41,
                        ..
                    })
                ));
            }
        }
    }
}

#[test]
fn buy_quantity_wraps_at_the_purchase_limit_instead_of_catalog_stack() {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    let mut catalog = row(11, 3);
    catalog.count = 1;
    catalog.maximum_quantity = 9;
    window.set_session(&[catalog], 225);
    window.send(11);
    window.run(11.0, None);
    window.run(1.0, Some(WindowInput::Confirm));
    // A push waits for the previous seven-frame count PAF.
    for _ in 0..12 {
        window.run(COUNT_ANIM_FRAMES, Some(WindowInput::Up));
    }
    assert_eq!(window.quantity, 4);
    assert_eq!(
        window.take_sounds(),
        std::iter::once(ItemSelectSound::Decide)
            .chain(std::iter::repeat(ItemSelectSound::Cursor).take(12))
            .collect::<Vec<_>>()
    );
}

#[test]
fn shop_list_repeats_held_shoulders_and_runs_cross_before_the_page() {
    use crate::pad::R2;
    let shop = |subtype: u8, count: u16, enabled: bool| {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 264,
            character_b: 1,
            field_08: subtype,
            field_09: 0,
        }));
        let rows: Vec<_> = (0..count)
            .map(|item| ItemSelectRow {
                enabled,
                ..row(100 + item, 2)
            })
            .collect();
        window.set_session(&rows, 100_000);
        window.send(11);
        window.run(COMMON_TRANSITION_FRAMES, None);
        window.take_sounds();
        window.cursor = 2;
        window
    };
    let page = |window: &mut ItemSelectWindow, input, pad: (u16, u16)| {
        window.run_with_pads(1.0, input, pad.0, pad.1);
        (window.first, window.cursor)
    };
    // Twenty rows bind the scroll: a held R2 repeats.
    let mut window = shop(8, 20, true);
    assert_eq!(page(&mut window, None, (R2, R2)), (8, 10));
    assert_eq!(page(&mut window, None, (0, R2)), (12, 14));
    assert_eq!(page(&mut window, None, (0, R2)), (12, 19));
    assert_eq!(page(&mut window, None, (0, R2)), (12, 19), "no held wrap");
    assert_eq!(window.take_sounds(), vec![ItemSelectSound::Cursor; 3]);
    // Three rows fit: only a fresh press pages.
    let mut short = shop(8, 3, true);
    assert_eq!(page(&mut short, None, (0, R2)), (0, 2));
    assert_eq!(page(&mut short, None, (R2, R2)), (0, 0));
    // Same-update Cross + R2. Cross is tested first: an accepted row opens the
    // count child (no page) ...
    let both = (CROSS | R2, CROSS | R2);
    let mut accept = shop(8, 20, true);
    assert_eq!(page(&mut accept, Some(WindowInput::Confirm), both), (0, 2));
    assert_eq!(accept.focus, ItemSelectFocus::Quantity);
    // ... a sale row's plain warning keeps a bound list paging ...
    let mut sale = shop(9, 20, false);
    assert_eq!(page(&mut sale, Some(WindowInput::Confirm), both), (8, 10));
    assert_eq!(
        sale.take_sounds(),
        vec![ItemSelectSound::Warning, ItemSelectSound::Cursor]
    );
    // ... while the receive check's warning window holds the cursor.
    let mut refused = shop(8, 20, false);
    assert_eq!(page(&mut refused, Some(WindowInput::Confirm), both), (0, 2));
    // A fitting list returns after any Cross.
    let mut short_sale = shop(9, 3, false);
    assert_eq!(
        page(&mut short_sale, Some(WindowInput::Confirm), both),
        (0, 2)
    );
    // Square opens the detail and holds the cursor: no page that update nor
    // while it stays open.
    let mut detail = shop(8, 20, true);
    assert_eq!(page(&mut detail, None, (SQUARE | R2, SQUARE | R2)), (0, 2));
    assert!(detail.detail.is_some());
    assert_eq!(page(&mut detail, None, (0, R2)), (0, 2));
}

#[test]
fn present_list_square_opens_a_silent_closing_detail() {
    use crate::pad::{CROSS, SQUARE};
    let open = |subtype: u8| {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 1,
            character_b: 48,
            field_08: subtype,
            field_09: 0,
        }));
        window.set_session(&[row(42, 5), row(43, 5)], 0);
        window.send(11);
        window.run(COMMON_TRANSITION_FRAMES, None);
        window.take_sounds();
        window
    };
    // The present list's push: Square opens the present detail window.
    let mut present = open(7);
    assert!(present.run_with_pads(1.0, None, SQUARE, SQUARE));
    assert_eq!(present.detail.map(|detail| detail.item), Some(42));
    assert_eq!(present.take_sounds(), vec![ItemSelectSound::Decide]);
    // Cross closes it with no sound and never reaches the list.
    present.run_with_pads(1.0, Some(WindowInput::Confirm), CROSS, CROSS);
    assert!(present.detail.is_none());
    assert_eq!(present.detail_exit.map(|detail| detail.item), Some(42));
    assert!(present.take_sounds().is_empty());
    assert_eq!(present.focus, ItemSelectFocus::List);

    // Window type 6 has no detail for its first row.
    let mut gramophone = open(6);
    gramophone.run_with_pads(1.0, None, SQUARE, SQUARE);
    assert!(gramophone.detail.is_none());
    gramophone.cursor = 1;
    gramophone.run_with_pads(1.0, None, SQUARE, SQUARE);
    // Subtype 6 lists an empty first row, so the first item is row 1.
    assert_eq!(gramophone.detail.map(|detail| detail.item), Some(42));
}

/// The present list's push: an item that cannot be received opens the present
/// warning window with the Warning sound and holds the cursor; the next fresh
/// button but R3 closes it silently. Cross on an empty list warns.
#[test]
fn present_list_warning_window_holds_the_cursor_until_the_next_press() {
    use crate::pad::{CROSS, DOWN, R3};
    let open = |rows: &[ItemSelectRow]| {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 1,
            character_b: 48,
            field_08: 7,
            field_09: 0,
        }));
        window.set_session(rows, 0);
        window.send(11);
        window.run(COMMON_TRANSITION_FRAMES, None);
        window.take_sounds();
        window
    };
    let refused = ItemSelectRow {
        enabled: false,
        ..row(42, 5)
    };
    let mut window = open(&[refused, row(43, 5)]);
    window.run_with_pads(1.0, Some(WindowInput::Confirm), CROSS, CROSS);
    assert_eq!(window.take_sounds(), vec![ItemSelectSound::Warning]);
    assert_eq!(window.publish().warning(), Some((42, 0.0, false)));
    assert_eq!(window.focus, ItemSelectFocus::List);
    // R3 alone leaves it; Down closes it without moving the cursor.
    window.run_with_pads(1.0, None, R3, R3);
    assert_eq!(window.publish().warning(), Some((42, 1.0, false)));
    window.run_with_pads(1.0, Some(WindowInput::Down), DOWN, DOWN);
    assert_eq!(window.cursor, 0);
    assert_eq!(window.publish().warning(), Some((42, 0.0, true)));
    assert!(window.take_sounds().is_empty());

    let mut empty = open(&[]);
    empty.run_with_pads(1.0, Some(WindowInput::Confirm), CROSS, CROSS);
    assert_eq!(empty.take_sounds(), vec![ItemSelectSound::Warning]);
    assert_eq!(empty.publish().warning(), None);
}

/// The shop list's push: Cross on an empty list warns (row 0 of the cleared
/// table); a buy row that cannot be received opens the warning window with
/// packet 43 when it cannot be purchased, holds the cursor, and only a Cross
/// closes it, silently.
#[test]
fn shop_warning_window_takes_packet_43_and_closes_on_cross_only() {
    use crate::pad::{CIRCLE, CROSS, DOWN};
    let open = |rows: &[ItemSelectRow]| {
        let mut window = ItemSelectWindow::default();
        window.set_parameter(Some(&WindowParam::ItemSelect {
            character_a: 264,
            character_b: 1,
            field_08: 8,
            field_09: 0,
        }));
        window.set_session(rows, 10);
        window.send(11);
        window.run(COMMON_TRANSITION_FRAMES, None);
        window.take_sounds();
        window
    };
    let mut empty = open(&[]);
    empty.run_with_pads(1.0, Some(WindowInput::Confirm), CROSS, CROSS);
    assert_eq!(empty.take_sounds(), vec![ItemSelectSound::Warning]);
    let poor = ItemSelectRow {
        enabled: false,
        purchasable: false,
        ..row(42, 2)
    };
    let mut window = open(&[poor, row(43, 2)]);
    window.run_with_pads(1.0, Some(WindowInput::Confirm), CROSS, CROSS);
    assert_eq!(window.take_sounds(), vec![ItemSelectSound::Warning]);
    assert_eq!(window.publish().warning(), Some((43, 0.0, false)));
    window.run_with_pads(1.0, Some(WindowInput::Down), DOWN, DOWN);
    window.run_with_pads(1.0, Some(WindowInput::Cancel), CIRCLE, CIRCLE);
    assert_eq!(window.cursor, 0);
    assert!(
        window
            .publish()
            .warning()
            .is_some_and(|(_, _, exiting)| !exiting)
    );
    window.run_with_pads(1.0, Some(WindowInput::Confirm), CROSS, CROSS);
    assert!(
        window
            .publish()
            .warning()
            .is_some_and(|(_, _, exiting)| exiting)
    );
    assert!(window.take_sounds().is_empty());
    assert_eq!(window.focus, ItemSelectFocus::List);
}

/// The shop's simple-info switch window: created at frame-in; the push drops it
/// when the count window opens; the list brings it back when the count window
/// ends without a purchase; after a purchase it comes back only once the money
/// window reads status 1 (the Cross snap).
#[test]
fn shop_sinfo_switch_follows_show_sinfo_icon() {
    let live = |window: &ItemSelectWindow| window.publish().sinfo_switch().map(|(_, e)| !e);
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    window.set_session(&[row(11, 3)], 100);
    window.send(11);
    assert_eq!(live(&window), Some(true));
    window.run(SHOP_TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(window.focus, ItemSelectFocus::Quantity);
    assert_eq!(live(&window), Some(false));
    window.run(1.0, Some(WindowInput::Cancel));
    assert_eq!(live(&window), Some(true));
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(window.focus, ItemSelectFocus::Confirm);
    window.run(1.0, Some(WindowInput::Confirm));
    assert!(window.take_action().is_some());
    assert_eq!(live(&window), Some(false));
    window.set_session(&[row(11, 3)], 75);
    window.run(1.0, None);
    assert_eq!(live(&window), Some(false), "the money window still rolls");
    assert!(!window.accepting_input());
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(live(&window), Some(true));
    assert_eq!(window.money_shown, 75);
    assert!(window.accepting_input());
}

/// The shop list's push: Square opens a detail for the row's item even when it
/// is 0 (an empty list), and only while fewer than two detail elements (single
/// id 1) are still live.
#[test]
fn shop_square_opens_item_zero_and_stops_at_two_live_details() {
    use crate::pad::{CROSS, SQUARE};
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    window.set_session(&[], 10);
    window.send(11);
    window.run(COMMON_TRANSITION_FRAMES, None);
    window.run_with_pads(1.0, None, SQUARE, SQUARE);
    assert_eq!(window.detail.map(|detail| detail.item), Some(0));
    // Close it, open and close a second: two exits are live.
    window.run_with_pads(1.0, None, CROSS, CROSS);
    window.run_with_pads(1.0, None, SQUARE, SQUARE);
    assert!(window.detail.is_some());
    window.run_with_pads(1.0, None, CROSS, CROSS);
    assert!(window.detail_exit.is_some() && window.detail_exit_older.is_some());
    window.run_with_pads(1.0, None, SQUARE, SQUARE);
    assert!(window.detail.is_none(), "a third waits for an exit to end");
    window.run(SHOP_TRANSITION_FRAMES, None);
    window.run_with_pads(1.0, None, SQUARE, SQUARE);
    assert!(window.detail.is_some());
}

/// Down at a bound list's bottom point scrolls one row with the down PAF: the
/// rows keep the old top and no push reaches the list until the PAF ends; the
/// end plays the settle, during which the next edge scroll is refused.
#[test]
fn bound_list_scroll_holds_the_cursor_until_its_paf_and_settle_end() {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    let rows: Vec<_> = (0..20).map(|item| row(100 + item, 2)).collect();
    window.set_session(&rows, 100_000);
    window.send(11);
    window.run(COMMON_TRANSITION_FRAMES, None);
    // The down scroll lasts four frames, the purchase settle two.
    window.scroll_paf_frames = [Some(4), Some(4), Some(2), Some(2), None, None, None, None];
    window.cursor = 7;
    window.take_sounds();
    window.run_with_pads(1.0, Some(WindowInput::Down), DOWN, DOWN);
    assert_eq!((window.first, window.cursor), (1, 8));
    let snapshot = window.publish();
    assert_eq!(
        (
            snapshot.scroll_from,
            snapshot.scroll_paf,
            snapshot.scroll_row()
        ),
        (Some(0), 0x4E, Some(8))
    );
    assert_eq!(window.take_sounds(), vec![ItemSelectSound::Cursor]);
    for _ in 0..3 {
        window.run_with_pads(1.0, Some(WindowInput::Down), 0, DOWN);
        assert!(!window.accepting_input());
    }
    assert_eq!((window.first, window.cursor), (1, 8));
    // The fourth frame ends the scroll; the same Run's Down meets the settle.
    window.run_with_pads(1.0, Some(WindowInput::Down), 0, DOWN);
    let snapshot = window.publish();
    assert_eq!((snapshot.scroll_from, snapshot.scroll_paf), (None, 0));
    assert_eq!(snapshot.scroll_settle_clock(), Some(0.0));
    assert_eq!((window.first, window.cursor), (1, 8));
    assert!(window.take_sounds().is_empty());
    window.run_with_pads(1.0, None, 0, 0);
    window.run_with_pads(1.0, Some(WindowInput::Down), 0, DOWN);
    assert_eq!((window.first, window.cursor), (2, 9));
}

fn shop_window(rows: &[ItemSelectRow]) -> ItemSelectWindow {
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    window.set_session(rows, 100);
    window.send(11);
    window
}

/// A frame-out during the list's entry stops it where it stood, and a live
/// panel's entry stops with it: their exits play on from there.
#[test]
fn frame_out_keeps_the_entry_pose_it_cut() {
    let mut window = shop_window(&[row(11, 3)]);
    window.run(4.0, None);
    window.send(12);
    assert_eq!(window.phase, ItemSelectPhase::Exiting);
    assert_eq!(window.publish().exit_entry(), 4.0);
    window.run(3.0, None);
    assert_eq!(window.publish().exit_entry(), 4.0);

    let mut window = shop_window(&[row(11, 3)]);
    window.run(SHOP_TRANSITION_FRAMES, None);
    window.run_with_pads(1.0, None, crate::pad::R1, crate::pad::R1);
    window.run(2.0, None);
    window.send(12);
    assert_eq!(window.publish().exit_entry(), f32::MAX);
    window.run(3.0, None);
    assert_eq!(window.panel.map(ShopPanel::clock), Some(2.0));
}

/// The count card's entry runs on under the price ask; each deleted window's
/// exit starts from where its own entry stood.
#[test]
fn count_card_and_ask_exits_start_from_their_entry_pose() {
    let mut window = shop_window(&[row(11, 3)]);
    window.run(SHOP_TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(window.focus, ItemSelectFocus::Quantity);
    window.run(2.0, None);
    window.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(window.focus, ItemSelectFocus::Confirm);
    window.run(2.0, None);
    window.run(1.0, Some(WindowInput::Cancel));
    let values = window.outgoing_values.unwrap();
    assert_eq!(window.outgoing_focus, Some(ItemSelectFocus::Confirm));
    assert_eq!(values.entry(), 3.0);
    assert_eq!(window.quantity_clock(), 6.0);
    window.run(1.0, Some(WindowInput::Cancel));
    let values = window.outgoing_values.unwrap();
    assert!(values.closing_quantity);
    assert_eq!((values.entry(), values.quantity_entry()), (7.0, 7.0));
}

/// A warning window or a detail closed mid-entry keeps where its entry stood
/// for its exit.
#[test]
fn warning_and_detail_exits_start_from_their_entry_pose() {
    let poor = ItemSelectRow {
        enabled: false,
        purchasable: false,
        ..row(42, 2)
    };
    let mut window = shop_window(&[poor]);
    window.run(SHOP_TRANSITION_FRAMES, None);
    window.run_with_pads(1.0, Some(WindowInput::Confirm), CROSS, CROSS);
    window.run_with_pads(2.0, None, 0, 0);
    window.run_with_pads(1.0, Some(WindowInput::Confirm), CROSS, CROSS);
    let snapshot = window.publish();
    assert_eq!(snapshot.warning(), Some((43, 0.0, true)));
    assert_eq!(snapshot.warning_entry(), 3.0);

    window.run_with_pads(1.0, None, SQUARE, SQUARE);
    window.run_with_pads(2.0, None, 0, 0);
    window.run_with_pads(1.0, None, CROSS, CROSS);
    assert_eq!(window.detail_exit.map(ItemSelectDetail::entry), Some(3.0));
}

/// The lists take their pushes while their entry plays: the present list
/// every push, the shop list all but Cross, which waits for its PAFs.
#[test]
fn lists_take_pushes_during_their_entry() {
    let mut present = ItemSelectWindow::default();
    present.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 1,
        character_b: 48,
        field_08: 7,
        field_09: 0,
    }));
    present.set_session(&[row(42, 4)], 0);
    present.send(11);
    present.run(2.0, None);
    present.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(present.phase, ItemSelectPhase::Entering);
    assert_eq!(present.focus, ItemSelectFocus::Confirm);

    let mut shop = shop_window(&[row(11, 3)]);
    shop.run(2.0, None);
    shop.run(1.0, Some(WindowInput::Confirm));
    assert_eq!(shop.focus, ItemSelectFocus::List);
    // R1 swaps the panels: the replaced one leaves from the list's entry pose.
    shop.run_with_pads(1.0, None, crate::pad::R1, crate::pad::R1);
    assert_eq!(shop.panel_exit.map(ShopPanel::entry), Some(4.0));
    assert!(shop.take_sounds().contains(&ItemSelectSound::WinMove));
}

/// The shop's Circle: the manager's next Run deletes the list alone, which
/// exits from where its entry stood; the frame-out deletes the rest, and the
/// window ends once every exit has played.
#[test]
fn shop_circle_deletes_only_the_list() {
    let mut window = shop_window(&[row(11, 3)]);
    window.run(3.0, None);
    window.run(1.0, Some(WindowInput::Cancel));
    assert!(!window.list_deleted && !window.accepting_input());
    window.run(1.0, None);
    let snapshot = window.publish();
    assert!(snapshot.list_deleted && snapshot.list_shown());
    assert_eq!(snapshot.list_exit(), Some((0.0, 4.0)));
    assert_eq!(snapshot.phase, ItemSelectPhase::Entering);
    assert_eq!(window.result, RESULT_END);
    assert!(window.publish().sinfo_switch().is_some_and(|(_, e)| !e));
    window.run(SHOP_TRANSITION_FRAMES, None);
    assert!(!window.publish().list_shown());
    assert_eq!(window.phase, ItemSelectPhase::Active);
    window.send(12);
    window.run(SHOP_TRANSITION_FRAMES, None);
    assert_eq!(window.phase, ItemSelectPhase::Finished);
}

/// The count card refuses Up/Down until its own entry has played.
#[test]
fn count_card_waits_for_its_entry_before_up_and_down() {
    let mut window = shop_window(&[row(11, 3)]);
    window.count_entry_frames = Some(9);
    window.run(SHOP_TRANSITION_FRAMES, None);
    window.run(1.0, Some(WindowInput::Confirm));
    window.run(3.0, Some(WindowInput::Up));
    assert_eq!(window.quantity, 1);
    window.run(6.0, Some(WindowInput::Up));
    assert_eq!(window.quantity, 2);
}

/// The frame-out ends the window only once every exit it started has
/// played: the shop's switch window runs two frames past the list.
#[test]
fn frame_out_waits_for_the_longest_exit() {
    let mut window = shop_window(&[row(11, 3)]);
    let length = |id: u16| EXIT_PAF_IDS.iter().position(|exit| *exit == id).unwrap();
    window.exit_paf_frames[length(0x4A)] = Some(9);
    window.exit_paf_frames[length(SHOP_SINFO_SWITCH_EXIT_PAF)] = Some(11);
    window.run(SHOP_TRANSITION_FRAMES, None);
    assert!(window.publish().sinfo_switch().is_some_and(|(_, e)| !e));
    window.send(12);
    window.run(9.0, None);
    assert_eq!(window.phase, ItemSelectPhase::Exiting);
    assert!(
        window.publish().list_gone,
        "the list is gone after its own exit"
    );
    window.run(2.0, None);
    assert_eq!(window.phase, ItemSelectPhase::Finished);
}
