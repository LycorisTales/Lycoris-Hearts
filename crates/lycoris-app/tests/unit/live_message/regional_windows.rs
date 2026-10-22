use super::*;

#[test]
fn local_glyph_atlas_accepts_large_bounded_spans_and_rejects_absent_tiles() -> io::Result<()> {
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
    let error = build_atlases(&font, Some(&local), &[slot(701)], 0, None)
        .err()
        .ok_or_else(|| other("an absent source tile must fail"))?;
    assert!(error.to_string().contains("live_message_atlas_source"));
    Ok(())
}
