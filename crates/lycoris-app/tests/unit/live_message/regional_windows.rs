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
    // Nothing is known past this block, so tile 701 is one glyph the console's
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
