use super::*;

#[test]
#[ignore = "requires LYCORIS_GAME_PATH"]
fn source_save_places_use_the_identified_overlay_layout() -> io::Result<()> {
    use lycoris_formats::rmf::{GlyphTable, Limits, Options, PacketEnd, Rmf, TableBase};

    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH missing"))?;
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let table_base = match build {
        lycoris_core::GameBuild::Usa => TableBase::English,
        lycoris_core::GameBuild::Japan => TableBase::Japanese,
        _ => return Err(io::Error::other("Invalid game source")),
    };
    let places = load_save_places(source.as_ref())?;
    let parsed = Rmf::parse(
        &places,
        Options {
            table_base,
            packet_end: PacketEnd::LocalGlyphBlock,
        },
        Limits::default(),
        &GlyphTable::empty(),
    )?;
    assert!(!parsed.packets.is_empty());
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    Ok(())
}

#[test]
#[ignore = "requires local USA source assets"]
fn ordinary_ask_uses_source_exit_track_before_settlement() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH absent"))?;
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let page = SaveLoadPage::load(source.as_ref())?;
    let mut window = SaveLoadWindow::new(lycoris_engine::message::save_load_window::Mode::Save, 1)?;
    window.set_catalog([lycoris_engine::message::save_load_window::SlotKind::Empty; 99])?;
    let mut state = SaveLoadVisualState::new();
    for _ in 0..60 {
        state.advance(&page, &window, 1.0)?;
    }
    let input = |pressed| lycoris_engine::message::save_load_window::Input {
        pressed,
        animation_settled: true,
        ..Default::default()
    };
    window.input(input(0x4000))?;
    for _ in 0..60 {
        state.advance(&page, &window, 1.0)?;
    }
    window.input(input(0x4000))?; // default No
    state.advance(&page, &window, 0.0)?;
    assert!(!state.settled(), "source34 must start before consuming No");
    assert!(page.members[&34].duration > 0);
    for _ in 0..page.members[&34].duration {
        state.advance(&page, &window, 1.0)?;
    }
    assert!(state.settled());
    window.input(input(0))?;
    assert_eq!(window.state(), &State::Select);
    Ok(())
}
#[test]
fn selected_row_uses_native_colour_and_resets_previous_row() {
    let mut plate = paf::Paf {
        offset: 0,
        attribute: 0,
        unknown: 0,
        duration: 1,
        primitive_count: 5,
        last_block_words: 0,
        blocks: Vec::new(),
        end: 0,
    };
    apply_selected_row_colours(&mut plate, 0).unwrap();
    assert_eq!(
        plate.evaluate(0.0, [0, 0]).primitives[0].colours,
        Some([0x80dc_beb4; 4])
    );
    apply_selected_row_colours(&mut plate, 3).unwrap();
    let reached = plate.evaluate(0.0, [0, 0]);
    for (index, row) in reached.primitives.iter().enumerate() {
        assert_eq!(
            row.colours,
            Some([if index == 3 { 0x80dc_beb4 } else { 0x8080_8080 }; 4])
        );
    }
    assert!(apply_selected_row_colours(&mut plate, 5).is_err());
}
#[test]
fn source_cursor_anchor_preserves_clear_hidden_bit_until_controller_shows_it() {
    let mut anchor = paf::Primitive::default();
    let mut operand = Vec::new();
    operand.extend_from_slice(&0x5800_0000u32.to_le_bytes());
    operand.extend_from_slice(&0x5800_0000u32.to_le_bytes());
    paf::apply_command(
        &mut anchor,
        &paf::Command {
            slot: 0,
            field: paf::Field::MaskedWord,
            kind: paf::CommandKind::Absolute,
            operand,
        },
        [0, 0],
    );
    assert!(anchor.hidden(window_attribute_seed(DisplayMode::SixteenNine)));
    let mut operand = Vec::new();
    operand.extend_from_slice(&0x5800_0000u32.to_le_bytes());
    operand.extend_from_slice(&0xd800_0000u32.to_le_bytes());
    paf::apply_command(
        &mut anchor,
        &paf::Command {
            slot: 0,
            field: paf::Field::MaskedWord,
            kind: paf::CommandKind::Absolute,
            operand,
        },
        [0, 0],
    );
    assert!(!anchor.hidden(window_attribute_seed(DisplayMode::SixteenNine)));
}
#[test]
fn window_wide_seed_obeys_later_source_masks() {
    let mut primitive = paf::Primitive::default();
    assert_eq!(
        primitive.attribute(window_attribute_seed(DisplayMode::SixteenNine))
            & paf::ATTRIBUTE_WIDE_SCALE,
        paf::ATTRIBUTE_WIDE_SCALE
    );
    let mut operand = Vec::new();
    operand.extend_from_slice(&0u32.to_le_bytes());
    operand.extend_from_slice(&paf::ATTRIBUTE_WIDE_SCALE.to_le_bytes());
    paf::apply_command(
        &mut primitive,
        &paf::Command {
            slot: 0,
            field: paf::Field::MaskedWord,
            kind: paf::CommandKind::Absolute,
            operand,
        },
        [0, 0],
    );
    assert_eq!(
        primitive.attribute(window_attribute_seed(DisplayMode::SixteenNine))
            & paf::ATTRIBUTE_WIDE_SCALE,
        0
    );
    assert_eq!(
        window_attribute_seed(DisplayMode::FourThree),
        paf::ATTRIBUTE_HIDDEN
    );
}
#[test]
fn text_owners_have_disjoint_atlas_ranges() {
    let mut ranges = Vec::new();
    for (window, objects) in [(10, vec![4, 7]), (30, vec![4, 5]), (40, (6..=55).collect())] {
        for object in objects {
            let first = text_atlas_owner(window, object).unwrap();
            assert!(
                ranges
                    .iter()
                    .all(|previous: &u64| previous.abs_diff(first) >= 0x1_0000)
            );
            ranges.push(first);
        }
    }
    assert!(MAX_TOKENS <= 0x1_0000);
}
#[test]
fn zero_step_observation_does_not_run_or_complete_new_source_track() {
    let track = paf::Paf {
        offset: 0,
        attribute: 0,
        unknown: 0,
        duration: 8,
        primitive_count: 0,
        last_block_words: 0,
        blocks: Vec::new(),
        end: 0,
    };
    let start = advance_visual_track(&track, 0.0, 0.0);
    assert_eq!(start.clock, 0.0);
    assert!(!start.finished);
    let running = advance_visual_track(&track, 0.0, 1.0);
    assert_eq!(running.clock, 1.0);
    assert!(!running.finished);
    let end = advance_visual_track(&track, 7.0, 1.0);
    assert!(end.finished);
    assert!(advance_visual_track(&track, end.clock, 0.0).finished);
    let looping = paf::Paf {
        attribute: 0x4000,
        ..track
    };
    assert!(!advance_visual_track(&looping, 8.0, 0.0).finished);
}
#[test]
fn controller_position_is_absolute_even_without_authored_position() {
    let plate = paf::Paf {
        offset: 0,
        attribute: 0,
        unknown: 0,
        duration: 0,
        primitive_count: 1,
        last_block_words: 0,
        blocks: Vec::new(),
        end: 0,
    };
    assert_eq!(plate.evaluate(0.0, [0, 0]).primitives[0].position, None);
    let positioned = with_controller_position(&plate, 0, [123.0, -45.0]).unwrap();
    assert_eq!(
        positioned.evaluate(0.0, [0, 0]).primitives[0].position,
        Some([123, -45])
    );
    let moved = with_controller_position(&positioned, 0, [7.0, 9.0]).unwrap();
    assert_eq!(
        moved.evaluate(0.0, [0, 0]).primitives[0].position,
        Some([7, 9])
    );
    let fractional = with_controller_position(&positioned, 0, [7.5, -15.6]).unwrap();
    assert_eq!(
        fractional.evaluate(0.0, [0, 0]).primitives[0].position,
        Some([8, -16])
    );
    let ties = with_controller_position(&positioned, 0, [8.5, -16.5]).unwrap();
    assert_eq!(
        ties.evaluate(0.0, [0, 0]).primitives[0].position,
        Some([8, -16])
    );
    assert!(with_controller_position(&plate, 1, [0.0, 0.0]).is_err());
}
