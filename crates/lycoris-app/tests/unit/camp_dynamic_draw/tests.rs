use super::*;
use lycoris_session_assets::item_window::read_texture_page;

fn original_usa_path() -> Option<std::path::PathBuf> {
    std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(std::path::PathBuf::from)
}

#[test]
fn original_usa_camp_next_experience_matches_four_frozen_personal_records() -> io::Result<()> {
    let Some(path) = original_usa_path() else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let dynamic = CampDynamicPage::load(source.as_ref(), GameBuild::Usa)?;
    // Captured personal records provide independent expectations for the
    // source table's experience threshold lookup.
    for (character, level, group, total, expected) in [
        (1, 52, 1, 548444, 16536),
        (247, 49, 2, 524884, 641),
        (218, 33, 1, 151454, 7496),
        (2, 45, 2, 392148, 21507),
    ] {
        let card = CampPartyCard {
            character,
            level,
            hp: 1,
            max_hp: 1,
            skill: 0,
            skill_rank: 0,
            skill_known: false,
            face_variant: 0,
            leader: false,
            ailment: 0,
            name_words: [0; 16],
            experience_group: group,
            total_experience: total,
        };
        assert_eq!(
            dynamic.next_experience(&card),
            expected,
            "character {character} source table / personal record mismatch"
        );
    }
    Ok(())
}

#[test]
fn original_usa_vp_gauge_follows_live_personal_value() -> io::Result<()> {
    let Some(path) = original_usa_path() else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let archive = paf::read_archive(source.as_ref(), 5, MAX_PAGE_BYTES)?
        .ok_or_else(|| io::Error::other("camp PAF archive missing"))?;
    let plate = archive
        .member(502, &paf::Limits::default())?
        .ok_or_else(|| io::Error::other("VP gauge PAF502 missing"))?;
    let page11 = read_texture_page(source.as_ref(), 0, 35)?;
    let render = |value| -> io::Result<(Vec<OverlayItem>, Vec<String>)> {
        let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
        let count = draw_vp_gauge(
            &mut items,
            &mut images,
            &page11,
            &plate,
            value,
            DisplayMode::SixteenNine,
            [0, 0],
            &mut 0,
            &mut notes,
        )?;
        assert!(count >= 2, "source bar and live number must draw");
        assert!(!images.is_empty());
        Ok((items, notes))
    };
    let (current, notes) = render(67)?;
    assert!(
        !notes
            .iter()
            .any(|note| note.contains("missing") || note.contains("slot")),
        "original VP source should resolve: {notes:?}"
    );
    let (changed, _) = render(42)?;
    assert_ne!(
        current, changed,
        "VP bar and number must follow personal+0x24"
    );
    Ok(())
}

#[test]
fn original_usa_jack_card_uses_live_personal_facts() -> io::Result<()> {
    let Some(path) = original_usa_path() else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let archive = paf::read_archive(source.as_ref(), 5, MAX_PAGE_BYTES)?
        .ok_or_else(|| io::Error::other("camp PAF archive missing"))?;
    let plate = archive
        .member(252, &paf::Limits::default())?
        .ok_or_else(|| io::Error::other("party card plate missing"))?;
    let page11 = read_texture_page(source.as_ref(), 0, 35)?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    let dynamic = CampDynamicPage::load(source.as_ref(), GameBuild::Usa)?;
    // Frozen Main Camp.p2s Jack prefix: HP 1032/1398, level 52,
    // skill39/rank5, name words and EXP group 1 total 548444.
    let mut card = CampPartyCard {
        character: 1,
        level: 52,
        hp: 1032,
        max_hp: 1398,
        skill: 39,
        skill_rank: 5,
        skill_known: false,
        face_variant: 0,
        leader: false,
        ailment: 0,
        name_words: [108, 125, 127, 135, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        experience_group: 1,
        total_experience: 548444,
    };
    let render = |card: &CampPartyCard| -> io::Result<(Vec<OverlayItem>, Vec<String>)> {
        let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
        let count = draw_card(
            &mut items,
            &mut images,
            &page11,
            &dynamic,
            &font,
            None,
            &plate,
            [0, 0],
            [0, 0],
            card,
            DisplayMode::SixteenNine,
            &mut 0,
            &mut notes,
        )?;
        assert!(count > 20, "live card must include source picture and text");
        assert!(
            !images.is_empty(),
            "source face/number/glyph images required"
        );
        Ok((items, notes))
    };
    let (original, notes) = render(&card)?;
    assert!(
        !notes
            .iter()
            .any(|note| note.contains("missing") || note.contains("unresolved")),
        "source-backed Jack card should have all its live assets: {notes:?}"
    );
    card.hp = 777;
    let (changed, _) = render(&card)?;
    assert_ne!(
        original, changed,
        "HP number and gauge must reflect live HP"
    );
    // CCampCharaStatusWindow object 6: SetQueerIcon(CPersonalData+0x54).
    card.ailment = 5;
    let (poisoned, notes) = render(&card)?;
    assert!(
        !notes.iter().any(|note| note.contains("camp-dynamic-slot")),
        "queer icon must sample the card's own source page: {notes:?}"
    );
    assert_eq!(poisoned.len(), changed.len() + 1, "one queer icon quad");
    Ok(())
}

#[test]
fn original_usa_money_digits_follow_live_value_and_source_wide_bit() -> io::Result<()> {
    let Some(path) = original_usa_path() else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let archive = paf::read_archive(source.as_ref(), 5, MAX_PAGE_BYTES)?
        .ok_or_else(|| io::Error::other("camp PAF archive missing"))?;
    let plate = archive
        .member(10, &paf::Limits::default())?
        .ok_or_else(|| io::Error::other("money plate missing"))?;
    let page11 = read_texture_page(source.as_ref(), 0, 35)?;
    let render = |value, mode| -> io::Result<Vec<OverlayItem>> {
        let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
        draw_money(
            &mut items,
            &mut images,
            &page11,
            &plate,
            value,
            mode,
            [0, 0],
            &mut 0,
            &mut notes,
        )?;
        assert!(!images.is_empty(), "source number page must decode");
        Ok(items)
    };
    let baseline = render(482678, DisplayMode::FourThree)?;
    let changed = render(482679, DisplayMode::FourThree)?;
    assert!(!baseline.is_empty());
    assert_ne!(baseline, changed, "money must follow live state");
    let wide = render(482678, DisplayMode::SixteenNine)?;
    let source_bit =
        plate.evaluate(0.0, [0, 0]).primitives[2].attribute(0) & paf::ATTRIBUTE_WIDE_SCALE != 0;
    assert!(source_bit, "PAF10 money number must carry authored bit27");
    for (normal, wide) in baseline.iter().zip(&wide) {
        assert_eq!(
            wide.rect,
            if source_bit {
                overlay_wide_plane_rect(DisplayMode::SixteenNine, normal.rect)
            } else {
                normal.rect
            }
        );
    }
    Ok(())
}

#[test]
fn reflect_number_colour_keeps_template_alpha_like_322330() {
    assert_eq!(reflect_number_colour(0x4080_8080, 0x8005_0F69), 0x4005_0F69);
    assert_eq!(reflect_number_colour(0x4080_8080, 0x8000_0000), 0x4000_0000);
    assert_eq!(reflect_number_colour(0x4080_8080, 0), 0x4080_8080);
    assert_eq!(reflect_number_colour(0x4080_8080, u32::MAX), 0x4080_8080);
}

#[test]
fn original_usa_grow_use_object13_takes_the_update_40d380_colour() -> io::Result<()> {
    use lycoris_engine::world::camp_item_use::{HP_GROW_COLOUR, HP_RAISED_COLOUR};
    let Some(path) = original_usa_path() else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let archive = paf::read_archive(source.as_ref(), 5, MAX_PAGE_BYTES)?
        .ok_or_else(|| io::Error::other("camp PAF archive missing"))?;
    let plate = archive
        .member(252, &paf::Limits::default())?
        .ok_or_else(|| io::Error::other("party card plate missing"))?;
    let page11 = read_texture_page(source.as_ref(), 0, 35)?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )?;
    let dynamic = CampDynamicPage::load(source.as_ref(), GameBuild::Usa)?;
    let card = CampPartyCard {
        character: 1,
        level: 52,
        hp: 1032,
        max_hp: 1408,
        skill: 39,
        skill_rank: 5,
        skill_known: false,
        face_variant: 0,
        leader: false,
        ailment: 0,
        name_words: [108, 125, 127, 135, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        experience_group: 1,
        total_experience: 548444,
    };
    let render = |hp_number| -> io::Result<Vec<OverlayItem>> {
        let (mut items, mut images, mut notes) = (Vec::new(), Vec::new(), Vec::new());
        draw_card_with_hp(
            &mut items,
            &mut images,
            &page11,
            &dynamic,
            &font,
            None,
            &plate,
            [0, 0],
            [0, 0],
            &card,
            hp_number,
            DisplayMode::SixteenNine,
            &mut 0,
            &mut notes,
        )?;
        Ok(items)
    };
    let base = render(None)?;
    let template = primitives(&plate)[12].colour;
    eprintln!("PAF252 object13 template colour {template:08x}");
    for colour in [HP_RAISED_COLOUR, HP_GROW_COLOUR] {
        let expected = (template & 0xFF00_0000) | (colour & 0x00FF_FFFF);
        let items = render(Some(CampUseHpNumber {
            hp: 1032,
            max: 1408,
            colour,
        }))?;
        assert_eq!(items.len(), base.len());
        let changed: Vec<_> = base.iter().zip(&items).filter(|(a, b)| a != b).collect();
        assert_eq!(changed.is_empty(), expected == template);
        for (before, after) in changed {
            assert_eq!(before.rect, after.rect, "only object13's colour changes");
            assert_eq!(after.corners, [expected; 4]);
        }
    }
    Ok(())
}
