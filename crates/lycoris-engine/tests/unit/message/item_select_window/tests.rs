use super::*;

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
fn buy_quantity_wraps_at_native_purchase_limit_instead_of_catalog_stack() {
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
    // USA31AF40: a push waits for the previous seven-frame count PAF.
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
    // Twenty rows bind the ICampScroll (USA2F9118): a held R2 repeats.
    let mut window = shop(8, 20, true);
    assert_eq!(page(&mut window, None, (R2, R2)), (8, 10));
    assert_eq!(page(&mut window, None, (0, R2)), (12, 14));
    assert_eq!(page(&mut window, None, (0, R2)), (12, 19));
    assert_eq!(page(&mut window, None, (0, R2)), (12, 19), "no held wrap");
    assert_eq!(window.take_sounds(), vec![ItemSelectSound::Cursor; 3]);
    // Three rows fit: only OnPush's fresh press pages (2F8D08).
    let mut short = shop(8, 3, true);
    assert_eq!(page(&mut short, None, (0, R2)), (0, 2));
    assert_eq!(page(&mut short, None, (R2, R2)), (0, 0));
    // Same-Run Cross + R2. Cross 2F8710 is tested first: an accepted row
    // opens the count child (no page) ...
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
    // ... while IsCanReceive's warning window holds the cursor (+470).
    let mut refused = shop(8, 20, false);
    assert_eq!(page(&mut refused, Some(WindowInput::Confirm), both), (0, 2));
    // A fitting list returns after any Cross.
    let mut short_sale = shop(9, 3, false);
    assert_eq!(
        page(&mut short_sale, Some(WindowInput::Confirm), both),
        (0, 2)
    );
    // Square 2F8B48 opens the detail and holds the cursor: no page that Run
    // nor while it stays open.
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
    // CPresentItemList::OnPush 39A718: Square opens CPresentDtlCmtWindow.
    let mut present = open(7);
    assert!(present.run_with_pads(1.0, None, SQUARE, SQUARE));
    assert_eq!(present.detail.map(|detail| detail.item), Some(42));
    assert_eq!(present.take_sounds(), vec![ItemSelectSound::Decide]);
    // 39A910: Cross closes it with no sound and never reaches the list.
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
