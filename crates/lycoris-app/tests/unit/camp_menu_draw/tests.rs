use super::*;

#[test]
fn actual_usa_emitted_camp_pages_are_required_but_suppressed_pages_are_not() -> io::Result<()> {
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
    let mut page = CampMenuPage::load(source.as_ref(), GameBuild::Usa)?;
    let archive = paf::read_archive(source.as_ref(), 5, MAX_PAGE_BYTES)?.unwrap();
    let card = archive.member(252, &paf::Limits::default())?.unwrap();
    let evaluated = card.evaluate(0.0, [0, 0]);
    let visible = evaluated
        .primitives
        .iter()
        .position(|primitive| primitive.page().is_some() && !primitive.hidden(paf::SEED_ATTRIBUTE))
        .expect("source card has an emitted textured primitive");
    let hidden = evaluated
        .primitives
        .iter()
        .position(|primitive| primitive.page().is_some() && primitive.hidden(paf::SEED_ATTRIBUTE))
        .expect("source card has a hidden textured primitive");
    for (slot, _) in &mut page.pages {
        *slot = u16::MAX;
    }
    let emit = |shown: &[usize], suppressed: &[usize]| {
        emit_source_member(
            &mut Vec::new(),
            &mut Vec::new(),
            &page,
            &card,
            252,
            &mut 0,
            900,
            [0, 0],
            view::DisplayMode::FourThree,
            shown,
            suppressed,
            &mut Vec::new(),
        )
    };
    let all: Vec<_> = (0..evaluated.primitives.len()).collect();
    emit(&[], &all)?;
    let only_hidden: Vec<_> = all
        .iter()
        .copied()
        .filter(|index| *index != hidden)
        .collect();
    emit(&[], &only_hidden)?;
    assert!(
        emit(&[hidden], &only_hidden)
            .unwrap_err()
            .to_string()
            .contains("requires missing")
    );
    let only_visible: Vec<_> = all
        .iter()
        .copied()
        .filter(|index| *index != visible)
        .collect();
    assert!(
        emit(&[], &only_visible)
            .unwrap_err()
            .to_string()
            .contains("requires missing")
    );
    assert!(
        emit_line_sprite(
            &mut Vec::new(),
            &mut Vec::new(),
            &page,
            &page.cursor_line,
            [0, 0],
            [0, 0],
            [1.0, 1.0],
            None,
            900,
            view::DisplayMode::FourThree,
            &mut 0,
            &mut Vec::new(),
        )
        .unwrap_err()
        .to_string()
        .contains("cursor line requires missing")
    );
    Ok(())
}

#[test]
#[ignore = "requires game data and LYCORIS_RESEARCH_OUT"]
fn source_leader_texture_diagnostics() -> io::Result<()> {
    let path = |key| {
        std::env::var_os(key)
            .map(std::path::PathBuf::from)
            .ok_or_else(|| io::Error::other(format!("{key} required")))
    };
    let source = lycoris_formats::source::open_source(
        &path("LYCORIS_GAME_PATH")?,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let page = CampMenuPage::load(source.as_ref(), GameBuild::Usa)?;
    let archive = paf::read_archive(source.as_ref(), 5, MAX_PAGE_BYTES)?.unwrap();
    let card = archive.member(252, &paf::Limits::default())?.unwrap();
    let word = card.evaluate(0.0, [0, 0]).primitives[4].page().unwrap();
    let mut items = Vec::new();
    let mut images = Vec::new();
    let mut sequence = 0;
    let suppressed: Vec<_> = (0..23).filter(|&index| index != 4).collect();
    emit_source_member(
        &mut items,
        &mut images,
        &page,
        &card,
        252,
        &mut sequence,
        900,
        [0, 0],
        view::DisplayMode::SixteenNine,
        &[4],
        &suppressed,
        &mut Vec::new(),
    )?;
    eprintln!("LEADER_ITEMS {items:?}");
    let rgba = page.page(word.texture_slot(0, 10)).unwrap().rgba(
        &word.binding(paf::PSMT8H),
        MAX_PAGE_BYTES,
        MAX_PAGE_TEXELS,
        MAX_PAGE_BYTES,
    )?;
    let output = path("LYCORIS_RESEARCH_OUT")?;
    std::fs::create_dir_all(&output)?;
    let mut encoder = png::Encoder::new(
        std::fs::File::create(output.join("leader-page.png"))?,
        rgba.dimensions[0],
        rgba.dimensions[1],
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let pixels: Vec<_> = rgba
        .pixels
        .iter()
        .flat_map(|pixel| lycoris_formats::fis::AlphaScale::Host8Bit.convert(*pixel))
        .collect();
    encoder.write_header()?.write_image_data(&pixels)?;
    Ok(())
}

#[test]
fn actual_usa_card_retains_hidden_seed_until_owner_shows_object() -> io::Result<()> {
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
    let page = CampMenuPage::load(source.as_ref(), GameBuild::Usa)?;
    let archive = paf::read_archive(source.as_ref(), 5, MAX_PAGE_BYTES)?.unwrap();
    let card = archive.member(252, &paf::Limits::default())?.unwrap();
    let count = card.evaluate(0.0, [0, 0]).primitives.len();
    for (object, shown, expected) in [
        (21, false, 0),
        (21, true, 1),
        (10, false, 1),
        (4, false, 0),
        (4, true, 1),
    ] {
        let suppressed: Vec<_> = (0..count).filter(|index| *index != object).collect();
        let shown = if shown { vec![object] } else { Vec::new() };
        let (mut items, mut images, mut notes, mut sequence) =
            (Vec::new(), Vec::new(), Vec::new(), 0);
        emit_source_member(
            &mut items,
            &mut images,
            &page,
            &card,
            252,
            &mut sequence,
            900,
            [0, 0],
            view::DisplayMode::SixteenNine,
            &shown,
            &suppressed,
            &mut notes,
        )?;
        assert_eq!(
            items.len(),
            expected,
            "source object{} owner show={shown:?}",
            object + 1
        );
    }
    Ok(())
}

#[test]
fn camp_clock_dial_follows_native_init_and_update() {
    let at = |hour: i32, minute: i32| hour * 216_000 + minute * 3_600;
    let tau = f32::from_bits(0x40C9_0FDB);
    // Object 6 (index 5) hidden by day, object 5 (index 4) otherwise; the
    // window starts one frame after 6:00 and after 18:00.
    assert_eq!(clock_dial(at(15, 0)).0, 5);
    assert_eq!(clock_dial(at(6, 0)).0, 4);
    assert_eq!(clock_dial(at(6, 0) + 1).0, 5);
    assert_eq!(clock_dial(at(18, 0)).0, 5);
    assert_eq!(clock_dial(at(18, 0) + 1).0, 4);
    assert_eq!(clock_dial(at(23, 59)).0, 4);
    // Whole hours only: 15:59 still reads 3.
    assert_eq!(clock_dial(at(0, 0)).1, 0.0);
    assert_eq!(clock_dial(at(12, 30)).1, 0.0);
    let three = tau - f32::from_bits(0x3F06_0A92) * 3.0;
    assert_eq!(clock_dial(at(15, 0)).1, three);
    assert_eq!(clock_dial(at(15, 59)).1, three);
    assert_eq!(clock_dial(at(3, 0) + 5_184_000).1, three);
}
#[test]
fn camp_back_tint_follows_native_time_of_day() {
    let at = |hour: i32, minute: i32| hour * 216_000 + minute * 3_600;
    assert_eq!(back_tint(at(5, 59)), 0x5A38_1000);
    assert_eq!(back_tint(at(6, 0)), 0x5A3C_3A06);
    assert_eq!(back_tint(at(7, 0)), 0);
    assert_eq!(back_tint(at(17, 29)), 0);
    assert_eq!(back_tint(at(17, 30)), 0x5A12_406E);
    assert_eq!(back_tint(at(18, 30)), 0x5A38_1000);
    assert_eq!(back_tint(5_184_000 * 3 + at(12, 0)), 0, "days wrap by divu");
}

#[test]
fn actual_usa_top_menu_rows_are_source_backed_and_selection_changes_picture() -> io::Result<()> {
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
    let page = CampMenuPage::load(source.as_ref(), GameBuild::Usa)?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    assert_eq!(page.alias(12, view::DisplayMode::SixteenNine), -107);
    assert_eq!(page.alias(20, view::DisplayMode::SixteenNine), -107);
    assert_eq!(page.alias(502, view::DisplayMode::SixteenNine), -40);
    assert_eq!(page.alias(20, view::DisplayMode::FourThree), 0);
    assert_eq!(page.rows.len(), 6);
    assert_eq!(
        page.rows[0].evaluate(0.0, [0, 0]).primitives[2].position,
        Some([-331, -119])
    );

    let row = page.rows[0].evaluate(0.0, [0, 0]);
    assert_eq!(
        row.primitives[0].attribute(paf::ATTRIBUTE_WIDE_SCALE),
        0x5800_0000
    );
    assert_eq!(
        row.primitives[1].attribute(paf::ATTRIBUTE_WIDE_SCALE),
        0x5800_0000
    );
    assert_eq!(
        row.primitives[2].attribute(paf::ATTRIBUTE_WIDE_SCALE),
        0x5800_0000
    );
    assert_eq!(
        row.primitives[3].attribute(paf::ATTRIBUTE_WIDE_SCALE),
        0x5800_0000
    );
    let mut four_items = Vec::new();
    let mut four_images = Vec::new();
    let mut wide_items = Vec::new();
    let mut wide_images = Vec::new();
    let mut notes = Vec::new();
    let mut sequence = 0;
    emit_source_member(
        &mut four_items,
        &mut four_images,
        &page,
        &page.rows[0],
        20,
        &mut sequence,
        42,
        [0, 0],
        view::DisplayMode::FourThree,
        &[],
        &[],
        &mut notes,
    )?;
    sequence = 0;
    emit_source_member(
        &mut wide_items,
        &mut wide_images,
        &page,
        &page.rows[0],
        20,
        &mut sequence,
        42,
        [0, 0],
        view::DisplayMode::SixteenNine,
        &[],
        &[],
        &mut notes,
    )?;
    for depth in [955, 998] {
        let four = four_items
            .iter()
            .find(|item| item.priority == depth)
            .ok_or_else(|| io::Error::other("row sprite missing"))?;
        let wide = wide_items
            .iter()
            .find(|item| item.priority == depth)
            .ok_or_else(|| io::Error::other("wide row sprite missing"))?;
        let factor = f64::from(view::DisplayMode::SixteenNine.overlay_horizontal_scale());
        assert_eq!(
            wide.rect[0],
            (four.rect[0] + f64::from(page.alias(20, view::DisplayMode::SixteenNine))) * factor
        );
        assert_eq!(wide.rect[2], four.rect[2] * factor);
    }
    let step = |menu: &mut CampMenu| {
        menu.advance_window_primitives(1.0);
        menu.tick_animation(1.0);
        assert!(page.cursor_layout.run_top_rows(menu, 1.0));
        menu.track_cursor(1.0);
        menu.run_native_cursor(&page.cursor_layout, false, 1.0);
    };

    let mut child_menu = CampMenu::default();
    child_menu.start(3);
    child_menu.reset_top_row_points();
    for _ in 0..20 {
        step(&mut child_menu);
    }
    assert!(child_menu.confirm());
    for _ in 0..20 {
        step(&mut child_menu);
    }
    let child_primitives = child_menu.top_row_windows[0]
        .as_ref()
        .unwrap()
        .pose()
        .evaluate(0.0, [0, 0])
        .primitives;
    for (index, expected_x) in [(0, -522), (1, -516), (2, -438)] {
        assert_eq!(
            child_primitives[index]
                .position
                .map(|position| i32::from(position[0])
                    + i32::from(page.alias(20, view::DisplayMode::SixteenNine))),
            Some(expected_x),
            "frozen original-USA child row object {} X",
            index + 1
        );
    }
    assert_eq!(
        child_primitives[3].colours.map(|colours| colours[0] >> 24),
        Some(0)
    );
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    menu.reset_top_row_points();
    for _ in 0..20 {
        step(&mut menu);
    }
    let mut first = (Vec::new(), Vec::new(), Vec::new());
    let count = draw(
        &mut first.0,
        &mut first.1,
        &page,
        &menu,
        None,
        view::DisplayMode::FourThree,
        &font,
        None,
        &mut first.2,
    )?;
    assert!(
        count >= 12,
        "six source menu rows should produce visible art"
    );
    assert!(!first.1.is_empty(), "textures must decode from the source");
    let feather = first
        .0
        .iter()
        .find(|item| item.priority == 869)
        .ok_or_else(|| io::Error::other("selected PAF2 feather missing"))?;
    assert_eq!(feather.rect[1], -124.0); // PAF2 origin Y=40 below the native target -84
    assert_eq!(feather.rect[2], 42.0);
    assert!(menu.select_tag(2));
    for _ in 0..20 {
        step(&mut menu);
    }
    let mut second = (Vec::new(), Vec::new(), Vec::new());
    draw(
        &mut second.0,
        &mut second.1,
        &page,
        &menu,
        None,
        view::DisplayMode::FourThree,
        &font,
        None,
        &mut second.2,
    )?;
    assert_ne!(first.0, second.0, "selection must change actual quads");

    let mut flags = lycoris_engine::flags::EventFlags::from_words([0; 256]);
    flags.set(439, true); // top tag1 state1: omitted by TopInit
    menu.refresh_tag_states(Some(&flags));
    menu.reset_top_row_points();
    assert_eq!(
        menu.row_point(1).map(|point| point.phase),
        Some(lycoris_engine::world::game_mode::CampRowPhase::Clear)
    );
    for _ in 0..3 {
        step(&mut menu);
    }
    let mut third = (Vec::new(), Vec::new(), Vec::new());
    draw(
        &mut third.0,
        &mut third.1,
        &page,
        &menu,
        None,
        view::DisplayMode::FourThree,
        &font,
        None,
        &mut third.2,
    )?;
    assert!(
        third.0.iter().any(|item| item.priority == 955),
        "PAF34 exit keeps the former row's source icon alive during ClearPoints"
    );
    assert_ne!(second.0, third.0, "PAF34 exit must change actual quads");
    Ok(())
}

// PlayUseEffect's CCampPlayPafAnim windows (456/458) leave bit 27 to the camp
// window seed like OrderGet (460) and Warning (758); without it the 16:9
// sparkle stayed at its unsqueezed X, past the screen edge.
#[test]
fn use_effect_windows_take_the_camp_window_wide_seed() {
    for id in [456, 458, 460, 758, 370, 2, 350, 20, 30] {
        assert_ne!(
            super::camp_window_seed(id) & paf::ATTRIBUTE_WIDE_SCALE,
            0,
            "member {id}"
        );
    }
    for id in [450, 250, 31] {
        assert_eq!(super::camp_window_seed(id) & paf::ATTRIBUTE_WIDE_SCALE, 0);
    }
    assert_ne!(super::camp_window_seed(456) & paf::ATTRIBUTE_HIDDEN, 0);
}
