//! Actual-USA party-window art and wide-alias regressions.

use crate::item_window_draw::{
    CampCardLayout, CampCardPage, animated_setup, draw_camp_card, lay_camp_card_for_display,
    primitives,
};
use lycoris_core::GameBuild;
use lycoris_engine::message::camp_windows as law;
use lycoris_formats::font::Font;
use std::{io, path::PathBuf};

fn party_card(variant: u8, class: &'static str) -> law::CampCardState {
    law::CampCardState::new(
        13,
        variant,
        class,
        true,
        10_000.0,
        0,
        0,
        1,
        0,
        [1, 2, 0, 0],
        2,
        0,
    )
}

fn settled_anchor(page: &CampCardPage, layout: &CampCardLayout) -> io::Result<[i16; 2]> {
    let setup = page.member(layout.art.setup_paf).ok_or_else(|| {
        io::Error::other(format!(
            "party setup PAF member {} is absent",
            layout.art.setup_paf
        ))
    })?;
    let settled = animated_setup(
        page,
        setup,
        layout.art.entry_paf,
        layout.art.exit_paf,
        f32::MAX,
        false,
    );
    let origin = primitives(&settled)
        .first()
        .map(|primitive| primitive.position)
        .ok_or_else(|| io::Error::other("party settled PAF has no primitive zero"))?;
    Ok([
        origin[0].saturating_add(layout.slide[0]),
        origin[1].saturating_add(layout.slide[1]),
    ])
}

#[test]
fn actual_usa_party_cards_apply_native_wide_aliases_and_keep_base_members() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(std::path::PathBuf::from)
    else {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)
            .map_err(|error| io::Error::other(error.to_string()))?;
    let font = Font::load(
        source.as_ref(),
        GameBuild::Usa,
        &lycoris_formats::font::Limits::default(),
    )
    .map_err(|error| io::Error::other(error.to_string()))?;
    let page = CampCardPage::load(source.as_ref(), GameBuild::Usa)?;

    assert_eq!(law::NUMBER_TEX_INFO.slot, 14);
    assert_eq!(
        law::NUMBER_TEX_INFO.page,
        u16::from(lycoris_formats::paf::PSMT4HL),
        "GetNumTexInfo +0x0E is the draw PSM, not the slot's PSMT8 carrier"
    );
    assert_eq!(law::NUMBER_TEX_INFO.clut, 7);
    let number_binding = lycoris_formats::paf::TexturePage::from_word(
        (u32::from(law::NUMBER_TEX_INFO.page) << 8)
            | (1 << 16)
            | (u32::from(law::NUMBER_TEX_INFO.clut) << 20),
    )
    .binding(lycoris_formats::paf::PSMT8H);
    assert_eq!(number_binding.psm, lycoris_formats::paf::PSMT4HL);
    assert!(number_binding.four_bit);
    assert_eq!(number_binding.csa, 7);
    assert_eq!(
        number_binding.nibble,
        Some(lycoris_formats::paf::Nibble::Low),
        "PSMT4HL samples the low nibble of the slot-14 carrier"
    );

    let cursor_fade = page
        .member(362)
        .ok_or_else(|| io::Error::other("party cursor fade PAF member 362 is absent"))?;
    assert_eq!(cursor_fade.duration, 5);
    let cursor_colours = |clock| {
        cursor_fade
            .evaluate(clock, [0, 0])
            .primitives
            .first()
            .and_then(|primitive| primitive.colours)
            .ok_or_else(|| io::Error::other(format!("member 362 has no colours at t={clock}")))
    };
    assert_eq!(
        cursor_colours(0.0)?,
        [0x0080_8080; 4],
        "the cursor starts fully transparent"
    );
    assert_eq!(
        cursor_colours(4.0)?,
        [0x8080_8080, 0x1480_8080, 0x8080_8080, 0x1480_8080],
        "the fifth held frame is the native nontransparent settled gradient"
    );

    let mut friends = party_card(law::PARTY_SELECT_FRIENDS_VARIANT, "party select list");
    friends.selector_candidate_len = 1;
    friends.selector_candidates[0] = 0;
    friends.party_panel = Some(law::PartyPanel::Friends);
    friends.party_focus = law::PartyFocus::Friends;
    friends.sort_mode = 7;

    let mut current = party_card(
        law::PARTY_SELECT_CURRENT_PARTY_VARIANT,
        "party now list window",
    );
    current.party_panel = Some(law::PartyPanel::CurrentParty);
    current.party_focus = law::PartyFocus::CurrentParty;

    let mut info = party_card(law::PARTY_SELECT_INFO_VARIANT, "party chr param window");
    info.party_panel = Some(law::PartyPanel::Info);
    info.party_focus = law::PartyFocus::CurrentParty;
    info.info = Some(law::PartyCharacterInfo {
        character: 1,
        level: 1,
        experience_left: 1_234,
        hp: 89,
        max_hp: 89,
        strength: 5,
        defense: 6,
        evasion: 7,
        luck: 8,
        skill: 1,
        skill_rank: 1,
        skill_known: true,
        face_variant: 0,
    });

    let mut confirm = party_card(law::PARTY_SELECT_CONFIRM_VARIANT, "party drop ask window");
    confirm.party_panel = Some(law::PartyPanel::Confirm);
    confirm.party_focus = law::PartyFocus::Confirm;

    let cases = [
        (
            "friends",
            &friends,
            210,
            212,
            14,
            [0, 0],
            [107, 0],
            [23, -699],
            [130, -285],
        ),
        (
            "current party",
            &current,
            228,
            230,
            232,
            [0, 0],
            [-107, 0],
            [-634, -210],
            [-455, -210],
        ),
        (
            "character info",
            &info,
            254,
            256,
            258,
            [0, 0],
            [-107, 0],
            [-637, 24],
            [-425, 24],
        ),
        (
            "confirmation",
            &confirm,
            260,
            262,
            264,
            [0, 0],
            [107, 0],
            [10, 235],
            [117, 61],
        ),
    ];

    for (
        name,
        card,
        setup,
        entry,
        exit,
        four_three_slide,
        wide_slide,
        authored_origin,
        wide_anchor,
    ) in cases
    {
        for base in [setup, entry, exit] {
            assert!(
                page.member(base).is_some(),
                "{name}: native base member {base}"
            );
            assert!(
                page.member(base + 1).is_none(),
                "{name}: absent optional member {} must not replace base {base}",
                base + 1
            );
        }

        let four_three = lay_camp_card_for_display(&page, &font, card, false, &Default::default())?;
        assert!(!four_three.widescreen, "{name}: 4:3 layout marker");
        assert_eq!(four_three.art.setup_paf, setup, "{name}: 4:3 setup");
        assert_eq!(four_three.art.entry_paf, entry, "{name}: 4:3 entry");
        assert_eq!(four_three.art.exit_paf, exit, "{name}: 4:3 exit");
        assert_eq!(
            four_three.slide, four_three_slide,
            "{name}: 4:3 receives no Kods alias offset; entry movement is in the PAF pose"
        );

        let wide = lay_camp_card_for_display(&page, &font, card, true, &Default::default())?;
        assert!(wide.widescreen, "{name}: wide layout marker");
        assert_eq!(wide.art.setup_paf, setup, "{name}: wide setup base kept");
        assert_eq!(wide.art.entry_paf, entry, "{name}: wide entry base kept");
        assert_eq!(wide.art.exit_paf, exit, "{name}: wide exit base kept");
        assert_eq!(wide.slide, wide_slide, "{name}: signed setup alias");

        let origin = primitives(page.member(setup).ok_or_else(|| {
            io::Error::other(format!("{name}: setup member {setup} disappeared"))
        })?)
        .first()
        .map(|primitive| primitive.position)
        .ok_or_else(|| io::Error::other(format!("{name}: primitive zero disappeared")))?;
        assert_eq!(origin, authored_origin, "{name}: authored primitive zero");
        assert_eq!(
            settled_anchor(&page, &wide)?,
            wide_anchor,
            "{name}: source entry blocks plus signed wide alias reach the native anchor"
        );
    }

    let friends_wide =
        lay_camp_card_for_display(&page, &font, &friends, true, &Default::default())?;
    let glyphs = lycoris_formats::rmf::english_glyph_table()
        .map_err(|error| io::Error::other(error.to_string()))?;
    let remove = friends_wide
        .runs
        .iter()
        .find(|run| run.object == 3)
        .ok_or_else(|| io::Error::other("friends row zero did not publish object 3"))?;
    assert_eq!(remove.page.text(&glyphs), "Remove");
    assert!(
        friends_wide.runs.iter().all(|run| run.object != 13),
        "object 13 is native transient state, not a duplicate rendered row"
    );

    let confirm_wide =
        lay_camp_card_for_display(&page, &font, &confirm, true, &Default::default())?;
    let confirm_text = |object| {
        confirm_wide
            .runs
            .iter()
            .find(|run| run.object == object)
            .map(|run| run.page.text(&glyphs))
            .ok_or_else(|| io::Error::other(format!("Confirm object {object} has no text run")))
    };
    assert_eq!(
        confirm_text(4)?
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        "Continue with this party?",
        "the End action overrides the generic removal question with packet 55"
    );
    assert_eq!(confirm_text(5)?, "Yes");
    assert_eq!(confirm_text(6)?, "No");
    let question = confirm_wide
        .runs
        .iter()
        .find(|run| run.object == 4)
        .ok_or_else(|| io::Error::other("Confirm object 4 has no question run"))?;
    let question_tops = question
        .page
        .lines
        .iter()
        .filter(|line| !line.ruby)
        .filter_map(|line| {
            line.glyphs
                .iter()
                .find(|glyph| glyph.kind == lycoris_engine::message::layout::DrawKind::Glyph)
                .map(|glyph| {
                    glyph.y - lycoris_engine::message::layout::glyph_box(glyph.dimensions)[1]
                })
        })
        .collect::<Vec<_>>();
    let [first_top, second_top] = question_tops.as_slice() else {
        return Err(io::Error::other(format!(
            "Confirm question has {} visible lines, expected two",
            question_tops.len()
        )));
    };
    assert_eq!(
        second_top - first_top,
        28,
        "party drop ask window update calls change lines pitch(28) on object 4"
    );

    for (object, text, anchor) in [(5, "Yes", [241, 155]), (6, "No", [241, 187])] {
        let run = confirm_wide
            .runs
            .iter()
            .find(|run| run.object == object)
            .ok_or_else(|| {
                io::Error::other(format!("Confirm object {object} has no {text} run"))
            })?;
        assert_eq!(
            law::first_glyph_sprite(&run.page),
            Some(anchor),
            "{text} first glyph at the live Party Window8 sprite"
        );
    }

    assert!(
        page.face_icons.icon(1, 0)?.is_some(),
        "USA character 1 portrait decodes through the actual face-icon archive"
    );

    let mut friends_focus = friends;
    friends_focus.party_focus = law::PartyFocus::Friends;
    let mut friends_items = Vec::new();
    let mut friends_images = Vec::new();
    let mut friends_diagnostics = Vec::new();
    crate::party_window_decor::draw_party_decor(
        &mut friends_items,
        &mut friends_images,
        &page,
        &font,
        None,
        &friends_focus,
        true,
        &mut friends_diagnostics,
    )?;

    let mut confirm_focus = friends;
    confirm_focus.party_focus = law::PartyFocus::Confirm;
    let mut confirm_items = Vec::new();
    let mut confirm_images = Vec::new();
    let mut confirm_diagnostics = Vec::new();
    crate::party_window_decor::draw_party_decor(
        &mut confirm_items,
        &mut confirm_images,
        &page,
        &font,
        None,
        &confirm_focus,
        true,
        &mut confirm_diagnostics,
    )?;
    assert_eq!(
        friends_items.len(),
        confirm_items.len() + 2,
        "Confirm focus destroys only the native L1/R1 icon children"
    );
    for (focus, diagnostics) in [
        ("Friends", &friends_diagnostics),
        ("Confirm", &confirm_diagnostics),
    ] {
        assert!(
            diagnostics
                .iter()
                .any(|line| line.contains("[overlay.party-sort]")),
            "{focus} focus lost the sort label"
        );
        assert!(
            diagnostics
                .iter()
                .any(|line| line.contains("[overlay.party-arrow]")),
            "{focus} focus lost the centre arrow"
        );
        assert!(
            diagnostics.iter().all(|line| !line.contains("unresolved")),
            "{focus} decor emitted an unresolved source diagnostic: {diagnostics:#?}"
        );
    }

    let mut shared_items = Vec::new();
    let mut shared_images = Vec::new();
    for card in [&friends, &current, &info, &confirm] {
        let layout = lay_camp_card_for_display(&page, &font, card, true, &Default::default())?;
        let items_before = shared_items.len();
        let images_before = shared_images.len();
        let mut diagnostics = Vec::new();
        let quads = draw_camp_card(
            &mut shared_items,
            &mut shared_images,
            &page,
            &font,
            None,
            card,
            &layout,
            &mut diagnostics,
            None,
        )
        .map_err(|error| io::Error::other(format!("{}: {error}", card.class)))?;
        assert!(quads.total() > 0, "{} produced no card quads", card.class);
        assert!(
            shared_items.len() - items_before >= quads.total(),
            "{} published fewer overlay items than its card-local count",
            card.class
        );
        assert!(
            shared_images.len() > images_before,
            "{} published no distinct texture image into the shared batch",
            card.class
        );
        assert!(
            diagnostics.iter().all(|line| {
                !line.contains("unresolved") && !line.contains("missing") && !line.contains("error")
            }),
            "{} emitted an overlay error diagnostic: {diagnostics:#?}",
            card.class
        );

        if card.party_panel == Some(law::PartyPanel::Friends) {
            assert!(
                diagnostics.iter().any(|line| {
                    line.contains("[overlay.party-sort]") && line.contains("mode 7")
                }),
                "Friends card did not draw the selected native sort packet"
            );
        }
        if card.party_panel == Some(law::PartyPanel::Info) {
            let object19 = layout
                .art
                .objects
                .iter()
                .find(|object| object.object == 19)
                .ok_or_else(|| io::Error::other("Info object 19 is absent from the law"))?;
            assert_eq!(
                object19.content,
                law::CampContent::Hidden,
                "party chr param window update hides object 19 in both native branches"
            );
            let info_setup = page.member(layout.art.setup_paf).ok_or_else(|| {
                io::Error::other("Info setup member disappeared before hidden-object accounting")
            })?;
            let evaluated = info_setup.evaluate(0.0, [0, 0]);
            let hidden_source = evaluated
                .primitives
                .get(18)
                .ok_or_else(|| io::Error::other("Info object 19 primitive is absent"))?;
            assert_eq!(hidden_source.source_uv, Some([96, 50]));
            let hidden_primitive = primitives(info_setup)
                .get(18)
                .copied()
                .ok_or_else(|| io::Error::other("Info object 19 geometry is absent"))?;
            assert_eq!(hidden_primitive.size, [26, 26]);
            let hidden_rect = [
                f64::from(hidden_primitive.position[0] + layout.slide[0]),
                f64::from(hidden_primitive.position[1] + layout.slide[1]),
                f64::from(hidden_primitive.size[0]) * f64::from(hidden_primitive.scale[0]),
                f64::from(hidden_primitive.size[1]) * f64::from(hidden_primitive.scale[1]),
            ];
            assert!(
                shared_items[items_before..]
                    .iter()
                    .all(|item| item.rect != hidden_rect),
                "native-hidden Info object 19 emitted its 26x26 placeholder quad"
            );
            assert!(
                layout.runs.iter().any(|run| run.object == 11),
                "Info card did not resolve known skill 1's native message"
            );
            assert!(
                quads.icon > 0,
                "Info card did not draw character 1's portrait"
            );
            let prims = primitives(page.member(layout.art.setup_paf).ok_or_else(|| {
                io::Error::other("Info setup member disappeared before digit accounting")
            })?);
            let visible = |digits: Vec<law::NumberDigit>| {
                digits.into_iter().filter(|digit| !digit.hidden).count()
            };
            let fraction_digits = visible(law::number_fraction(
                89,
                89,
                4,
                prims.get(9).map_or(1.0, |primitive| primitive.scale[1]),
            ));
            let expected_digits = visible(law::number_digits(
                1,
                2,
                prims.get(6).map_or(1.0, |primitive| primitive.scale[0]),
            )) + fraction_digits
                + visible(law::number_digits(
                    1_234,
                    7,
                    prims.get(17).map_or(1.0, |primitive| primitive.scale[0]),
                ))
                + visible(law::number_digits(
                    5,
                    3,
                    prims.get(23).map_or(1.0, |primitive| primitive.scale[0]),
                ))
                + visible(law::number_digits(
                    6,
                    3,
                    prims.get(24).map_or(1.0, |primitive| primitive.scale[0]),
                ))
                + visible(law::number_digits(
                    7,
                    3,
                    prims.get(25).map_or(1.0, |primitive| primitive.scale[0]),
                ))
                + visible(law::number_digits(
                    8,
                    3,
                    prims.get(26).map_or(1.0, |primitive| primitive.scale[0]),
                ));
            assert!(
                fraction_digits > 0,
                "89/89 produced no visible fraction digit"
            );
            assert_eq!(
                quads.digits, expected_digits,
                "Info renderer omitted a native number strip, including HP 89/89"
            );
        }
    }

    let mut image_ids = std::collections::HashSet::new();
    for image in &shared_images {
        assert!(
            image_ids.insert(image.key.id),
            "simultaneous party images reused texture id {:#x} across distinct publications",
            image.key.id
        );
    }
    let card_atlas_base = crate::live_message::PAGE_FIRST_KEY + 0x0100_0000 + 13 * 0x10000;
    for variant in [
        law::PARTY_SELECT_FRIENDS_VARIANT,
        law::PARTY_SELECT_CURRENT_PARTY_VARIANT,
        law::PARTY_SELECT_INFO_VARIANT,
        law::PARTY_SELECT_CONFIRM_VARIANT,
    ] {
        let expected = card_atlas_base + u64::from(variant) * 0x1000;
        assert!(
            image_ids.contains(&expected),
            "shared batch lost window 13 variant {variant}'s atlas key {expected:#x}"
        );
    }
    Ok(())
}
