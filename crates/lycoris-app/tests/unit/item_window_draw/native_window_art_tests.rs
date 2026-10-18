use super::*;
#[test]
fn actual_native_window_money_and_item_select_assets() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(std::path::PathBuf::from)
    else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let page = CampCardPage::load(source.as_ref(), GameBuild::Usa)?;
    let setup = page.member(170).expect("native money setup");
    let entered = animated_setup(&page, setup, 172, 174, 9.0, false);
    let ended = animated_setup(&page, setup, 172, 174, 9.0, true);
    assert_eq!(primitives(&entered)[0].position, [-350, -222]);
    assert_eq!(primitives(&ended)[0].position, [-626, -222]);
    assert_eq!(primitives(&ended)[3].colour >> 24, 0);
    assert!(
        law::card(2, 0)
            .unwrap()
            .objects
            .iter()
            .any(|object| object.object == 4 && object.content == law::CampContent::Plate)
    );
    for id in [10, 12, 14, 30, 32, 34, 70, 72, 74, 82, 84, 86, 106] {
        assert!(page.member(id).is_some(), "native PAF {id}");
    }
    for packet in [13, 14, 15, 16, 25, 26, 58, 59, 60, 63, 64, 65, 68, 70] {
        assert!(page.packet(packet).is_some(), "native camp packet {packet}");
    }
    assert!(page.item_descriptions.packet(1).is_some());
    // The production loader must retain the Equip card and both animations.
    // List artwork alone previously made the broad draw check pass.
    for id in [410, 412, 414] {
        assert!(
            page.member(id).is_some(),
            "Equip PAF {id} missing from live asset load"
        );
    }
    assert_eq!(page.member(414).unwrap().duration, 9);

    let quantity = page.member(110).expect("native quantity selector");
    let quantity_primitives = quantity.evaluate(0.0, [0, 0]).primitives;
    assert_eq!(quantity_primitives[0].position, Some([320, 46]));
    assert_eq!(quantity_primitives[0].size, Some([59, 127]));
    assert!((quantity_primitives[0].angle.unwrap() - std::f32::consts::FRAC_PI_2).abs() < 0.001);
    assert_eq!(quantity_primitives[1].position, Some([396, -34]));
    assert_eq!(quantity_primitives[1].size, Some([96, 31]));
    assert!((quantity_primitives[1].angle.unwrap() + std::f32::consts::FRAC_PI_2).abs() < 0.001);
    assert_eq!(quantity_primitives[3].position, Some([336, 16]));
    assert_eq!(quantity_primitives[4].position, Some([336, 16]));
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    // Real disc PAFs and glyphs: all three overflow modal owners must draw.
    use lycoris_engine::message::event_item_replace::{OwnedRow, Phase, Replacement};
    let mut reward = Replacement {
        phase: Phase::Incoming,
        incoming: [(1, 1); 5],
        incoming_releasable: [true; 5],
        incoming_len: 1,
        incoming_cursor: 0,
        owned: [OwnedRow::default(); 100],
        owned_len: 1,
        owned_cursor: 0,
        owned_first: 0,
        scroll_from: None,
        scroll_clock_bits: 0,
        owned_layout_reset: false,
        focus_from_owned: false,
        focus_owned: false,
        focus_changed: false,
        focus_clock_bits: 0,
        leave_yes: false,
        can_leave: true,
        pending_swap: None,
        finished: false,
        panel_clock_bits: 9.0f32.to_bits(),
        confirm_clock_bits: 9.0f32.to_bits(),
        exiting: false,
        confirm_closing: false,
        leave_after_confirm: false,
    };
    reward.owned[0] = OwnedRow {
        index: 0,
        item: 1,
        count: 2,
        releasable: false,
    };
    for phase in [Phase::Incoming, Phase::Owned, Phase::ConfirmLeave] {
        reward.phase = phase;
        let mut emitted = Vec::new();
        let mut textures = Vec::new();
        let mut diagnostics = Vec::new();
        draw_event_item_replacement(
            &mut emitted,
            &mut textures,
            &page,
            &font,
            None,
            &reward,
            false,
            &mut diagnostics,
            None,
        )?;
        assert!(
            !emitted.is_empty(),
            "native reward overflow {phase:?} must render"
        );
        assert!(
            emitted.iter().any(|item| item.corners == [0x80282828; 4]),
            "protected owned row must be dimmed"
        );
    }
    // Regression: adopting native plate depth must carry digits/text with
    // it. Fixed content priority43 puts money digits behind plate41/42.
    for id in [130, 110, 150] {
        let setup = page.member(id).expect("native numeric card");
        let prims = primitives(setup);
        let mut emitted = Vec::new();
        let mut images = Vec::new();
        let mut sequence = 0;
        for object in [1, 2] {
            draw_select_primitive(
                &mut emitted,
                &mut images,
                &page,
                setup,
                object,
                [0, 0],
                &mut sequence,
            )?;
        }
        let plate_end = emitted.len();
        draw_select_number(
            &mut emitted,
            &mut images,
            &page,
            &prims[2],
            1234,
            8,
            [0, 0],
            &mut sequence,
        )?;
        assert!(plate_end > 0 && emitted.len() > plate_end);
        assert!(
            emitted[plate_end..].iter().all(|digit| emitted[..plate_end]
                .iter()
                .all(|plate| digit.priority < plate.priority)),
            "PAF{id} digits must be in front of their own plates"
        );
    }
    let quantity = page.member(110).expect("native quantity selector");
    let mut quantity_items = Vec::new();
    let mut quantity_images = Vec::new();
    let mut quantity_sequence = 0;
    for object in [1, 2] {
        draw_select_quarter_turn_primitive(
            &mut quantity_items,
            &mut quantity_images,
            &page,
            quantity,
            object,
            [20, 30],
            &mut quantity_sequence,
        )?;
    }
    assert_eq!(quantity_items[0].rect, [340.0, 17.0, 127.0, 59.0]);
    assert_eq!(quantity_items[1].rect, [385.0, -4.0, 31.0, 96.0]);

    let confirm = primitives(page.member(94).expect("native confirmation"));
    let mut confirm_runs = Vec::new();
    select_packet_run(
        &mut confirm_runs,
        &font,
        &confirm,
        4,
        page.packet(3),
        [0, 0],
        None,
    )?;
    assert!(
        confirm_runs
            .iter()
            .all(|run| run.priority < select_priority(&confirm[0])
                && run.priority < select_priority(&confirm[1])),
        "confirmation glyphs must be in front of both plates"
    );
    assert!(
        select_priority(&confirm[6]) < select_priority(&confirm[0]),
        "confirmation cursor must be in front of its plate"
    );
    use lycoris_engine::message::{
        item_select_window::{ItemSelectFocus, ItemSelectRow, ItemSelectWindow},
        window::{WindowInput, WindowParam},
    };
    let mut window = ItemSelectWindow::default();
    window.set_parameter(Some(&WindowParam::ItemSelect {
        character_a: 264,
        character_b: 1,
        field_08: 8,
        field_09: 0,
    }));
    window.set_session(
        &[ItemSelectRow {
            item: 1,
            count: 5,
            source_slot: 0,
            maximum_quantity: 5,
            kind: 2,
            price: 50,
            owned: 2,
            owned_marker: false,
            enabled: true,
        }],
        1000,
    );
    window.send(lycoris_engine::message::window::message::OPEN);
    assert!(window.send(11));
    window.run(12.0, None);
    for expected in [
        ItemSelectFocus::List,
        ItemSelectFocus::Quantity,
        ItemSelectFocus::Confirm,
    ] {
        assert_eq!(window.focus, expected);
        window.run(12.0, None);
        let mut items = Vec::new();
        let mut images = Vec::new();
        let mut notes = Vec::new();
        draw_item_select(
            &mut items,
            &mut images,
            &page,
            &font,
            None,
            &window.publish(),
            false,
            &mut notes,
            None,
        )?;
        assert!(
            !items.is_empty() && !images.is_empty(),
            "native {expected:?} must emit art and text"
        );
        if expected != ItemSelectFocus::List {
            assert!(
                items
                    .iter()
                    .any(|item| item.priority < CARD_CONTENT_PRIORITY)
            );
        }
        if expected == ItemSelectFocus::Quantity {
            // PAF110 object 2 is the up/down arrow strip, 96x31 authored
            // and turned a quarter, so it stands 31 wide and 96 tall.
            let arrows = items
                .iter()
                .find(|item| item.rect[2] == 31.0 && item.rect[3] == 96.0)
                .expect("the quantity card must draw its up/down arrows");
            // A sprite draws from its corners, so they must be the upright
            // rect of the pre-turned image, not the authored rotated quad.
            let lycoris_render::overlay::OverlayKind::ScriptSprite { points, .. } = arrows.kind
            else {
                panic!("the arrow strip is a PAF sprite");
            };
            let [x, y, w, h] = arrows.rect;
            assert_eq!(
                points.map(|p| p.map(f64::from_bits)),
                [[x, y], [x + w, y], [x, y + h], [x + w, y + h]]
            );
            // PAF122 carries the arrows 15 left over the tens digit and
            // PAF124 brings them back; each lasts seven frames.
            let arrow_x = |window: &ItemSelectWindow| -> io::Result<f64> {
                let mut items = Vec::new();
                let mut images = Vec::new();
                draw_item_select(
                    &mut items,
                    &mut images,
                    &page,
                    &font,
                    None,
                    &window.publish(),
                    false,
                    &mut Vec::new(),
                    None,
                )?;
                Ok(items
                    .iter()
                    .find(|item| item.rect[2] == 31.0 && item.rect[3] == 96.0)
                    .expect("arrows")
                    .rect[0])
            };
            let mut digits = window.clone();
            digits.run_with_pad(7.0, None, lycoris_engine::pad::LEFT);
            digits.run(7.0, None);
            assert_eq!(arrow_x(&digits)?, x - 15.0);
            digits.run_with_pad(7.0, None, lycoris_engine::pad::RIGHT);
            digits.run(7.0, None);
            assert_eq!(arrow_x(&digits)?, x);
        }
        window.run(1.0, Some(WindowInput::Confirm));
    }
    assert_eq!(window.focus, ItemSelectFocus::Equip);
    window.set_session(&[], 950);
    let mut items = Vec::new();
    let mut images = Vec::new();
    draw_item_select(
        &mut items,
        &mut images,
        &page,
        &font,
        None,
        &window.publish(),
        false,
        &mut Vec::new(),
        None,
    )?;
    assert!(
        items
            .iter()
            .any(|item| item.priority < CARD_CONTENT_PRIORITY),
        "native PAF410 Equip prompt must remain visible after the transaction refresh"
    );
    let mut present = ItemSelectWindow::default();
    present.set_parameter(Some(
        &lycoris_engine::message::window::WindowParam::ItemSelect {
            character_a: 1,
            character_b: 48,
            field_08: 7,
            field_09: 5,
        },
    ));
    present.set_session(
        &[ItemSelectRow {
            item: 723,
            count: 2,
            maximum_quantity: 2,
            source_slot: 0,
            kind: 5,
            price: 0,
            owned: 2,
            owned_marker: false,
            enabled: true,
        }],
        0,
    );
    present.send(11);
    present.run(11., None);
    present.run(1., Some(WindowInput::Confirm));
    let mut owner = lycoris_engine::message::window::WindowCursor::default();
    owner.cursor.run(Some((0, [52., -147.7])), 1.);
    owner.cursor.run(Some((0, [52., -147.7])), 1.);
    owner.hold_list_line(Some(0), 1.);
    owner.cursor.run(Some((1, [111., 183.])), 1.);
    assert!(owner.cursor.moving());
    let mut with_hold = Vec::new();
    let mut without_hold = Vec::new();
    draw_item_select(
        &mut with_hold,
        &mut images,
        &page,
        &font,
        None,
        &present.publish(),
        true,
        &mut Vec::new(),
        Some(&owner),
    )?;
    owner.hold_list_line(None, 1.);
    draw_item_select(
        &mut without_hold,
        &mut images,
        &page,
        &font,
        None,
        &present.publish(),
        true,
        &mut Vec::new(),
        Some(&owner),
    )?;
    assert_eq!(
        with_hold.len(),
        without_hold.len() + 1,
        "moving child retains exactly the parent's original underline, no duplicate feather/orbit"
    );
    Ok(())
}
