use super::*;

/// An explicit page byte of 1 retains the parchment/hand texture slot.
#[test]
fn camp_explicit_page_byte_retains_its_texture_slot() {
    let word = paf::TexturePage::from_word(0x0001_2C01);
    assert_eq!(word.page, Some(1));
    assert_eq!(
        word.texture_slot(CAMP_SEQUENCE_PAGE_BASE, 1),
        u16::try_from(FALLBACK_TEXTURE_SLOT).unwrap_or(1),
        "measured: see CAMP_SEQUENCE_PAGE_BASE"
    );
    // `PAGE_KEEP` leaves the helper's own slot in place.
    let keep = paf::TexturePage::from_word(0x0001_2CFF);
    assert_eq!(keep.page, None);
    assert_eq!(keep.texture_slot(CAMP_SEQUENCE_PAGE_BASE, 1), 1);
}

#[test]
fn camp_runs_keep_identical_local_glyph_ids_in_separate_resources() -> io::Result<()> {
    use lycoris_formats::font;
    use std::sync::Arc;
    let mut file = Vec::from(*b"Kods");
    file.extend_from_slice(&1_u32.to_le_bytes());
    file.extend_from_slice(&u32::MAX.to_le_bytes());
    let mut colours = [0x8080_8080; font::CLUT_ENTRIES];
    for bank in 0..font::CLUT_ENTRIES / 16 {
        colours[bank * 16 + 1] = 0x8000_00ff;
        colours[bank * 16 + 2] = 0x8000_ff00;
    }
    let font = Font::parse(&file, GameBuild::Japan, &Default::default())?
        .with_clut(font::Clut::from_words(colours), None);
    let tile = |fill| -> io::Result<Arc<font::TilePage>> {
        Ok(Arc::new(font::TilePage::new(
            0,
            0,
            font::TileOrigin::MessageLocalBlock,
            &[fill; font::TILE_BYTES],
            &Default::default(),
        )?))
    };
    let red = tile(0x11)?;
    let green = tile(0x22)?;
    let page = lay_words(
        &[0x8010],
        camp_text_style([1.0, 1.0]),
        &lycoris_engine::message::layout::SpacingTable::new(&font),
    )?;
    let runs: Vec<_> = [red.clone(), green, red]
        .into_iter()
        .enumerate()
        .map(|(index, local_tiles)| CardRun {
            local_tiles: Some(local_tiles),
            object: index as u8 + 1,
            priority: 1,
            width: page.extent[0],
            page: page.clone(),
            colour: 0x8080_8080,
        })
        .collect();
    let mut images = Vec::new();
    let mut items = Vec::new();
    let mut sequence = 0;
    assert_eq!(
        draw_card_runs(
            &mut items,
            &mut images,
            &font,
            None,
            &runs,
            100,
            &mut sequence
        )?,
        3
    );
    assert_eq!(images.len(), 2, "shared attachment reuses its atlas");
    assert_ne!(images[0].key, images[1].key);
    assert_ne!(images[0].pixels[0], images[1].pixels[0]);
    assert_eq!(items[0].texture, items[2].texture);
    assert_ne!(items[0].texture, items[1].texture);
    Ok(())
}
