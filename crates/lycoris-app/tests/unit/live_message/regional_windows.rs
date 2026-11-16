use super::*;

#[test]
fn local_glyph_atlas_accepts_large_bounded_spans_and_leaves_out_absent_tiles() -> io::Result<()> {
    let mut font_bytes = Vec::from(*b"Kods");
    font_bytes.extend_from_slice(&1_u32.to_le_bytes());
    font_bytes.extend_from_slice(&u32::MAX.to_le_bytes());
    let font = Font::parse(
        &font_bytes,
        lycoris_core::GameBuild::Japan,
        &font::Limits::default(),
    )?
    .with_clut(
        font::Clut::from_words([0x8080_8080; font::CLUT_ENTRIES]),
        None,
    );
    let local = font::TilePage::new(
        0,
        0,
        font::TileOrigin::MessageLocalBlock,
        &vec![0x11; 701 * font::TILE_BYTES],
        &font::Limits::default(),
    )?;
    let slot = |index| BankedSlot {
        slot: font::GlyphSlot {
            source: 2,
            page: 0,
            half: 0,
            index,
        },
        bank: font::MESSAGE_BOX_BANK,
    };
    let (_, images) = build_atlases(&font, Some(&local), &[slot(0), slot(700)], 0, None)?;
    assert_eq!(images.len(), 1);
    assert!(images[0].dimensions[0] <= 512 && images[0].dimensions[1] <= 2048);
    // Nothing is known past this block, so tile 701 is one glyph the game's
    // read cannot reach: it alone finds no atlas and nothing else is refused.
    let (atlases, images) = build_atlases(&font, Some(&local), &[slot(0), slot(701)], 0, None)?;
    assert_eq!(images.len(), 1);
    assert!(
        atlases
            .find_in_bank(slot(0).slot, font::MESSAGE_BOX_BANK)
            .is_some()
    );
    assert!(
        atlases
            .find_in_bank(slot(701).slot, font::MESSAGE_BOX_BANK)
            .is_none()
    );
    Ok(())
}

#[test]
fn chunked_atlases_share_sixteen_tile_runs_between_labels() -> io::Result<()> {
    let mut font_bytes = Vec::from(*b"Kods");
    font_bytes.extend_from_slice(&1_u32.to_le_bytes());
    font_bytes.extend_from_slice(&u32::MAX.to_le_bytes());
    let font = Font::parse(
        &font_bytes,
        lycoris_core::GameBuild::Japan,
        &font::Limits::default(),
    )?
    .with_clut(
        font::Clut::from_words([0x8080_8080; font::CLUT_ENTRIES]),
        None,
    );
    let local = font::TilePage::new(
        0,
        0,
        font::TileOrigin::MessageLocalBlock,
        &vec![0x11; 701 * font::TILE_BYTES],
        &font::Limits::default(),
    )?;
    let slot = |index| BankedSlot {
        slot: font::GlyphSlot {
            source: 2,
            page: 0,
            half: 0,
            index,
        },
        bank: font::MESSAGE_BOX_BANK,
    };
    let run = |set: &AtlasSet, index| {
        set.find_in_bank(slot(index).slot, font::MESSAGE_BOX_BANK)
            .map(|atlas| (atlas.key, atlas.first, atlas.rows))
    };
    let (first, first_images) = build_chunked_atlases(&font, Some(&local), &[slot(3), slot(40)])?;
    assert_eq!(first_images.len(), 2);
    assert!(
        first_images
            .iter()
            .all(|image| image.dimensions == [512, 32])
    );
    let clut = font.clut().ok_or_else(|| other("no CLUT"))?;
    let reference = overlay::font_page_atlas(
        &local,
        clut,
        font::MESSAGE_BOX_BANK,
        0,
        16,
        ATLAS_COLUMNS,
        first_images[0].key,
    )?;
    assert_eq!(first_images[0].pixels, reference.pixels);
    let (second, second_images) =
        build_chunked_atlases(&font, Some(&local), &[slot(5), slot(700)])?;
    assert_eq!(run(&second, 5), run(&first, 3));
    assert!(run(&first, 3).is_some_and(|(_, first, rows)| first == 0 && rows == 1));
    let shared = second_images
        .iter()
        .filter(|image| {
            first_images
                .iter()
                .any(|held| std::sync::Arc::ptr_eq(&held.pixels, &image.pixels))
        })
        .count();
    assert_eq!(shared, 1);
    assert!(run(&second, 700).is_some_and(|(_, first, rows)| first == 688 && rows == 1));
    let (atlases, images) = build_chunked_atlases(&font, Some(&local), &[slot(0), slot(701)])?;
    assert_eq!(images.len(), 1);
    assert!(run(&atlases, 701).is_none());
    Ok(())
}
