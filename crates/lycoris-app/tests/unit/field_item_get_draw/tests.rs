use super::*;

#[test]
fn item_row_keeps_the_phrase_centered_in_each_language() {
    // Unequal widths catch a swapped anchor that still centers one run.
    let english = item_get_row_positions(GameBuild::Usa, -170, 340, 74, 121);
    let japanese = item_get_row_positions(GameBuild::Japan, -170, 340, 74, 121);
    assert_eq!(english, [-98, -24]);
    assert_eq!(japanese, [23, -98]);
    assert_eq!(english[0] + 74, english[1]);
    assert_eq!(japanese[1] + 121, japanese[0]);
    assert_eq!(english[0], japanese[1]);
    assert_eq!(english[1] + 121, japanese[0] + 74);
}

#[test]
fn currency_caption_follows_the_complete_japanese_number_field() {
    let digit_pitch = 12;
    let full_field = digit_pitch * 8;
    let marker = 16;
    let [caption, number] =
        item_get_row_positions(GameBuild::Japan, -192, 384, 87, full_field + marker);
    assert_eq!(caption, number + full_field + marker);
    assert!((number + caption + 87).abs() <= 1);
}

#[test]
#[ignore = "requires LYCORIS_USA_ISO and LYCORIS_JAPAN_ISO"]
fn source_currency_reward_binds_the_acquisition_sheet() -> io::Result<()> {
    use crate::item_window_draw::camp_page_reference;
    use crate::live_message::{MAX_PAGE_BYTES, MAX_PAGE_TEXELS};
    use lycoris_engine::message::{field_item_get::ItemGetWindow, window::WindowParam};
    use lycoris_formats::paf;

    for (build, variable) in [
        (GameBuild::Usa, "LYCORIS_USA_ISO"),
        (GameBuild::Japan, "LYCORIS_JAPAN_ISO"),
    ] {
        let path = std::env::var_os(variable)
            .ok_or_else(|| io::Error::other(format!("{variable} required")))?;
        let source = lycoris_formats::source::open_source(
            std::path::Path::new(&path),
            lycoris_formats::source::DEFAULT_READ_LIMIT,
        )?;
        let page = CampCardPage::load(source.as_ref(), build)?;
        let font = Font::load(source.as_ref(), build, &Default::default())?;
        for widescreen in [false, true] {
            let id = if widescreen && page.member(181).is_some_and(|paf| paf.duration != u16::MAX) {
                181
            } else {
                180
            };
            let setup = page.member(id).expect("source acquisition card");
            let marker = primitives(setup)[3];
            let word = marker.page.expect("currency marker texture binding");
            let mut bound_images = Vec::new();
            let reference = camp_page_reference(&page, word, &mut bound_images)?;
            let expected = page.camp_page.rgba(
                &word.binding(paf::PSMT8H),
                MAX_PAGE_BYTES,
                MAX_PAGE_TEXELS,
                MAX_PAGE_BYTES,
            )?;
            let actual = bound_images
                .iter()
                .find(|image| image.key == reference.key)
                .unwrap();
            assert_eq!(actual.dimensions, expected.dimensions);
            assert_eq!(
                actual.pixels.as_ref(),
                expected.pixels.as_slice(),
                "{build:?}: reward marker must use the acquisition sheet"
            );

            let mut state = ItemGetWindow::default();
            state.set_parameter(Some(&WindowParam::ItemGet {
                abstraction: 1,
                item: 1234,
            }));
            state.take_grant();
            state.resolve_grant(true);
            state.send(11);
            state.run(11.0, None);
            let mut items = Vec::new();
            let mut images = Vec::new();
            draw_field_item_get(
                &mut items,
                &mut images,
                &page,
                &font,
                None,
                &state.snapshot().unwrap(),
                widescreen,
                &mut Vec::new(),
            )?;
            assert!(
                items.iter().any(|item| item
                    .texture
                    .as_ref()
                    .is_some_and(|texture| texture.key == reference.key)),
                "the rendered reward must retain the verified marker texture"
            );
            if let Some(output) = std::env::var_os("LYCORIS_APP_TEST_OUTPUT") {
                let output = std::path::PathBuf::from(output);
                std::fs::create_dir_all(&output)?;
                let mode = if widescreen {
                    lycoris_render::view::DisplayMode::SixteenNine
                } else {
                    lycoris_render::view::DisplayMode::FourThree
                };
                crate::camp_dynamic_draw::widen_plane_items(&mut items, mode);
                crate::window_visual_verification::compose(&items, &images)?
                    .save(&output.join(format!("currency-{build:?}-{widescreen}.png")))?;
            }
        }
    }
    Ok(())
}
