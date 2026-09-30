use lycoris_formats::fis::parse;
#[test]
fn rgb24_expands_alpha_only_from_explicit_texa() -> std::io::Result<()> {
    let data = fixture();
    let mut image = parse(&data, 0, 64)?;
    image.psm = 1;
    image.pixels = &[0, 0, 0, 0, 0, 1, 2, 3, 4, 255, 128, 0];
    let texa = lycoris_formats::gs::Texa::from_raw(0x55u64 << 32 | 1 << 15 | 96);
    assert_eq!((texa.ta0, texa.aem, texa.ta1), (96, true, 85));
    assert_eq!(
        image.linear_rgb24_rgba(texa, 4)?.pixels,
        vec![
            [0, 0, 0, 0],
            [0, 0, 1, 96],
            [2, 3, 4, 96],
            [255, 128, 0, 96]
        ]
    );
    let opaque_black = lycoris_formats::gs::Texa { aem: false, ..texa };
    assert_eq!(
        image.linear_rgb24_rgba(opaque_black, 4)?.pixels[0],
        [0, 0, 0, 96]
    );
    assert!(image.linear_rgb24_rgba(texa, 3).is_err());
    image.pixels = &[0; 11];
    assert!(image.linear_rgb24_rgba(texa, 4).is_err());
    image.pixels = &[0; 12];
    image.flags |= 0x2000;
    assert!(image.linear_rgb24_rgba(texa, 4).is_err());
    Ok(())
}
#[test]
fn palette_upload_rejects_shapes_that_change_cache_mapping() -> std::io::Result<()> {
    let data = fixture();
    let storage: Vec<u8> = (0u16..256).flat_map(|i| [i as u8, 0, 0, 128]).collect();
    let mut image = parse(&data, 0, 64)?;
    image.psm = 0x14;
    image.clut_entries = 256;
    image.palette_storage = &storage;
    image.clut_packet_offset = Some(0);
    let mut packet = vec![0; 128];
    packet[16..24].copy_from_slice(&(4u64 | (1u64 << 60)).to_le_bytes());
    packet[24..32].copy_from_slice(&14u64.to_le_bytes());
    for (i, value) in [0, 0, 16 | (16u64 << 32), 0].into_iter().enumerate() {
        let at = 32 + i * 16;
        packet[at..at + 8].copy_from_slice(&value.to_le_bytes());
        packet[at + 8..at + 16].copy_from_slice(&(0x50u64 + i as u64).to_le_bytes());
    }
    packet[108..112].copy_from_slice(&0x50000041u32.to_le_bytes());
    packet[112..120].copy_from_slice(&(64u64 | (2u64 << 58)).to_le_bytes());
    assert_eq!(image.palettes_from_upload(&packet, 16)?.len(), 16);
    image.pixels = &[0x80, 0xf7];
    let decoded = image.indexed_rgba(&packet, 2, 4, 0)?;
    assert_eq!(decoded.dimensions, [2, 2]);
    assert_eq!(
        decoded.pixels,
        vec![
            [32, 0, 0, 128],
            [48, 0, 0, 128],
            [39, 0, 0, 128],
            [55, 0, 0, 128]
        ]
    );
    assert!(image.indexed_rgba(&packet, 16, 4, 0).is_err());
    assert!(image.indexed_rgba(&packet, 2, 3, 0).is_err());
    // Equal byte count alone is insufficient: different rows change GS placement.
    packet[64..72].copy_from_slice(&(8u64 | (32u64 << 32)).to_le_bytes());
    assert!(image.palettes_from_upload(&packet, 16).is_err());
    packet[64..72].copy_from_slice(&(16u64 | (16u64 << 32)).to_le_bytes());
    packet[48] = 1;
    assert!(image.palettes_from_upload(&packet, 16).is_err());
    image.clut_packet_offset = None;
    assert!(image.palettes_from_upload(&packet, 16).is_err());
    Ok(())
}
#[test]
fn palette_variants_preserve_declared_selection_and_alpha() -> std::io::Result<()> {
    let data = fixture();
    let storage: Vec<u8> = (0u16..256).flat_map(|i| [i as u8, 0, 0, 128]).collect();
    let mut image = parse(&data, 0, 64)?;
    image.palette_storage = &storage;
    image.psm = 0x14;
    image.clut_entries = 32;
    let palettes = image.palettes(2)?;
    assert_eq!(
        palettes[0].iter().map(|c| c[0]).collect::<Vec<_>>(),
        (0..8).chain(16..24).collect::<Vec<_>>()
    );
    assert_eq!(
        palettes[1].iter().map(|c| c[0]).collect::<Vec<_>>(),
        (8..16).chain(24..32).collect::<Vec<_>>()
    );
    assert_eq!(palettes[1][15][3], 128);
    image.clut_entries = 160;
    let larger = image.palettes(16)?;
    assert_eq!(larger.len(), 10);
    assert_eq!(larger[2][0][0], 32);
    assert_eq!(larger[2][8][0], 48);
    let mut used = larger.iter().flatten().map(|c| c[0]).collect::<Vec<_>>();
    used.sort_unstable();
    assert_eq!(used, (0..160).collect::<Vec<u8>>());
    image.clut_entries = 256;
    assert_eq!(image.palettes(16)?.len(), 16);
    assert!(image.palettes(1).is_err());
    image.psm = 0x13;
    image.clut_entries = 256;
    let palette = image.palettes(1)?;
    assert_eq!(palette[0][8][0], 16);
    assert_eq!(palette[0][16][0], 8);
    image.palette_storage = &storage[..100];
    assert!(image.palettes(1).is_err());
    image.clut_entries = 512;
    assert!(image.palettes(2).is_err());
    Ok(())
}
#[test]
fn linear_indices_preserve_bytes_and_low_nibble_order() -> std::io::Result<()> {
    let mut data = fixture();
    data[0x4c..0x4e].copy_from_slice(&0x13u16.to_le_bytes());
    data[0x44..0x48].copy_from_slice(&4u32.to_le_bytes());
    data[0xe0..0xe4].copy_from_slice(&[0, 17, 128, 255]);
    assert_eq!(
        parse(&data, 0, 64)?.indices(&data, 4, 0)?,
        vec![0, 17, 128, 255]
    );
    data[0x4c..0x4e].copy_from_slice(&0x14u16.to_le_bytes());
    data[0x44..0x48].copy_from_slice(&2u32.to_le_bytes());
    data[0xe0..0xe2].copy_from_slice(&[0x91, 0xf4]);
    let image = parse(&data, 0, 64)?;
    assert_eq!(image.indices(&data, 4, 0)?, vec![1, 9, 4, 15]);
    assert!(image.indices(&data, 3, 0).is_err());
    Ok(())
}
#[test]
fn upload_rectangle_and_image_quadwords_agree() -> std::io::Result<()> {
    use lycoris_formats::fis::{Transfer, validate_upload};
    let mut t = Transfer {
        bitbltbuf: 0,
        trxpos: 0,
        trxreg: 3 | (2u64 << 32),
        trxdir: 0,
    };
    assert_eq!(t.required_bytes()?, 24);
    t.bitbltbuf = 0x14u64 << 56;
    assert_eq!(t.required_bytes()?, 3);
    t.trxdir = 1;
    assert!(t.required_bytes().is_err());
    let mut data = vec![0; 128];
    data[16..24].copy_from_slice(&(4u64 | (1u64 << 60)).to_le_bytes());
    data[24..32].copy_from_slice(&14u64.to_le_bytes());
    for (i, value) in [0, 0, 3 | (2u64 << 32), 0].into_iter().enumerate() {
        let at = 32 + i * 16;
        data[at..at + 8].copy_from_slice(&value.to_le_bytes());
        data[at + 8..at + 16].copy_from_slice(&(0x50u64 + i as u64).to_le_bytes());
    }
    data[112..120].copy_from_slice(&(2u64 | (2u64 << 58)).to_le_bytes());
    data[12..16].copy_from_slice(&0x50000005u32.to_le_bytes());
    data[108..112].copy_from_slice(&0x51000003u32.to_le_bytes());
    assert!(validate_upload(&data, 0, 32).is_ok());
    data[12..16].fill(0);
    let original = data.clone();
    let runtime = lycoris_formats::fis::prepare_upload(&data, 0, 32, 0x123400000000, 0xcf)?;
    assert_eq!(&runtime[12..16], &0x6c050060u32.to_le_bytes());
    assert_eq!(&runtime[0x60..0x64], &0x150000cfu32.to_le_bytes());
    assert_eq!(&runtime[0x20..0x28], &0x123400000000u64.to_le_bytes());
    assert_eq!(&runtime[0x40..0x50], &data[0x40..0x50]);
    assert_eq!(&runtime[0x68..0x80], &data[0x68..0x80]);
    assert_eq!(data, original);
    assert!(validate_upload(&data, 0, 24).is_err());
    data[112..120].copy_from_slice(&(1u64 | (2u64 << 58)).to_le_bytes());
    assert!(validate_upload(&data, 0, 32).is_err());
    Ok(())
}
#[test]
fn transfer_registers_are_order_independent_and_unique() -> std::io::Result<()> {
    use lycoris_formats::fis::transfer;
    let mut data = vec![0; 128];
    data[16..24].copy_from_slice(&(4u64 | (1u64 << 60)).to_le_bytes());
    data[24..32].copy_from_slice(&14u64.to_le_bytes());
    for (i, reg) in [0x52u64, 0x50, 0x53, 0x51].into_iter().enumerate() {
        let at = 32 + i * 16;
        data[at..at + 8].copy_from_slice(&(reg + 100).to_le_bytes());
        data[at + 8..at + 16].copy_from_slice(&reg.to_le_bytes());
    }
    let result = transfer(&data, 0)?;
    assert_eq!(result.bitbltbuf, 180);
    assert_eq!(result.trxreg, 182);
    assert!(transfer(&data[..127], 0).is_err());
    data[56..64].copy_from_slice(&0x52u64.to_le_bytes());
    assert!(transfer(&data, 0).is_err());
    data[16..24].copy_from_slice(&4u64.to_le_bytes());
    assert!(transfer(&data, 0).is_err());
    Ok(())
}
fn fixture() -> Vec<u8> {
    let mut data = vec![0; 0x150];
    data[..4].copy_from_slice(b"FIS\0");
    data[0x10..0x12].copy_from_slice(&0x1004u16.to_le_bytes());
    data[0x14..0x18].copy_from_slice(b"test");
    data[0x1c..0x20].copy_from_slice(&0x30u32.to_le_bytes());
    data[0x40..0x44].copy_from_slice(&[2, 0, 2, 0]);
    data[0x44..0x48].copy_from_slice(&16u32.to_le_bytes());
    data[0x48..0x4c].copy_from_slice(&0x50u32.to_le_bytes());
    data[0xe0..0xf0].fill(128);
    data
}
#[test]
fn direct_storage_is_borrowed_without_alpha_or_dimension_changes() -> std::io::Result<()> {
    let data = fixture();
    let image = parse(&data, 0, 16)?;
    assert_eq!(image.raw_dimensions, [2, 2]);
    assert_eq!(image.name, *b"test");
    assert_eq!(image.pixels, &[128; 16]);
    assert_eq!(image.linear_rgba(4)?, vec![[128; 4]; 4]);
    assert!(image.linear_rgba(3).is_err());
    assert!(image.palette_storage.is_empty());
    assert!(image.clut_packet_offset.is_none());
    assert!(parse(&data, 0, 15).is_err());
    assert!(parse(&data[..0xef], 0, 16).is_err());
    assert!(parse(&data, usize::MAX, 16).is_err());
    Ok(())
}
#[test]
fn special_dimensions_do_not_use_log2_repair() -> std::io::Result<()> {
    let mut data = fixture();
    data[0x10..0x12].copy_from_slice(&0x3000u16.to_le_bytes());
    data[0x40..0x44].copy_from_slice(&[4, 0, 1, 0]);
    data[0x4c..0x4e].copy_from_slice(&0x14u16.to_le_bytes());
    let image = parse(&data, 0, 64)?;
    assert_eq!(image.dimensions()?, [8, 4]);
    image.validate_pixel_size()?;
    assert!(image.linear_rgba(64).is_err());
    data[0x40..0x42].copy_from_slice(&3u16.to_le_bytes());
    data[0x4e..0x50].copy_from_slice(&[3, 2]);
    assert!(parse(&data, 0, 64)?.validate_pixel_size().is_err());
    Ok(())
}
#[test]
fn paletted_storage_and_bad_offsets() -> std::io::Result<()> {
    let mut data = fixture();
    data[0x1c..0x20].copy_from_slice(&0x130u32.to_le_bytes());
    data[0x20..0x24].copy_from_slice(&64u32.to_le_bytes());
    data[0x24..0x28].copy_from_slice(&0x70u32.to_le_bytes());
    let header = data[0x40..0x50].to_vec();
    data[0x140..0x150].copy_from_slice(&header);
    let image = parse(&data, 0, 64)?;
    assert_eq!(image.palette_storage.len(), 64);
    assert_eq!(image.clut_packet_offset, Some(0x80));
    data[0x20..0x24].copy_from_slice(&400u32.to_le_bytes());
    assert!(parse(&data, 0, 512).is_err());
    Ok(())
}

/// The GS blends with `(A-B)*C>>7 + D`, so a stored alpha byte of 0x80 is 1.0.
/// The expansion is one integer doubling with saturation, and it is one-way.
#[test]
fn ps2_alpha_expansion_is_explicit_and_one_way() -> std::io::Result<()> {
    use lycoris_formats::fis::{AlphaScale, RgbaImage};
    for (stored, expanded) in [
        (0u8, 0u8),
        (0x40, 0x80),
        (0x7f, 0xfe),
        (0x80, 0xff),
        (0xff, 0xff),
    ] {
        assert_eq!(AlphaScale::expand(stored), expanded);
        assert_eq!(
            AlphaScale::Host8Bit.convert([1, 2, 3, stored]),
            [1, 2, 3, expanded]
        );
        // The stored scale never converts, which is what makes it stateable.
        assert_eq!(
            AlphaScale::GsStored.convert([1, 2, 3, stored]),
            [1, 2, 3, stored]
        );
    }
    let data = fixture();
    let image = parse(&data, 0, 16)?;
    let decoded = image.direct_rgba(&data, 4)?;
    assert_eq!(decoded.alpha, AlphaScale::GsStored);
    assert_eq!(decoded.pixels, vec![[128; 4]; 4]);
    let host = image
        .direct_rgba(&data, 4)?
        .into_scale(AlphaScale::Host8Bit)?;
    assert_eq!(host.alpha, AlphaScale::Host8Bit);
    assert_eq!(host.pixels, vec![[128, 128, 128, 255]; 4]);
    // Idempotent in the same scale, refused in the losing direction.
    let again = image
        .direct_rgba(&data, 4)?
        .into_scale(AlphaScale::GsStored)?;
    assert_eq!(again.alpha, AlphaScale::GsStored);
    assert!(host.into_scale(AlphaScale::GsStored).is_err());
    let indexed = RgbaImage {
        dimensions: [1, 1],
        pixels: vec![[0, 0, 0, 0x81]],
        alpha: AlphaScale::GsStored,
    };
    // Over-bright saturates; the doubling is deliberately not reversible.
    assert_eq!(
        indexed.into_scale(AlphaScale::Host8Bit)?.pixels,
        vec![[0, 0, 0, 255]]
    );
    Ok(())
}

/// PSMCT32 bodies are direct colour. A special-flag body is only accepted when
/// its own packet proves the upload rectangle is the identity.
#[test]
fn direct_psmct32_bodies_require_an_identity_upload_when_special() -> std::io::Result<()> {
    use lycoris_formats::fis::AlphaScale;
    let mut data = fixture();
    data[0xe0..0xf0].copy_from_slice(&[1, 2, 3, 0, 4, 5, 6, 0x40, 7, 8, 9, 0x80, 10, 11, 12, 0xff]);
    let image = parse(&data, 0, 16)?;
    let decoded = image.direct_rgba(&data, 4)?;
    assert_eq!(decoded.dimensions, [2, 2]);
    assert_eq!(decoded.alpha, AlphaScale::GsStored);
    assert_eq!(
        decoded.pixels,
        vec![
            [1, 2, 3, 0],
            [4, 5, 6, 0x40],
            [7, 8, 9, 0x80],
            [10, 11, 12, 0xff]
        ]
    );
    assert!(image.direct_rgba(&data, 3).is_err());
    // Same bytes, now declared as a GS-layout upload: the packet must agree.
    data[0x10..0x12].copy_from_slice(&0x3004u16.to_le_bytes());
    let mut with_packet = data.clone();
    with_packet[0x70..0x78].copy_from_slice(&(4u64 | (1u64 << 60)).to_le_bytes());
    with_packet[0x78..0x80].copy_from_slice(&14u64.to_le_bytes());
    for (i, value) in [0, 0, 2 | (2u64 << 32), 0].into_iter().enumerate() {
        let at = 0x80 + i * 16;
        with_packet[at..at + 8].copy_from_slice(&value.to_le_bytes());
        with_packet[at + 8..at + 16].copy_from_slice(&(0x50u64 + i as u64).to_le_bytes());
    }
    with_packet[0xcc..0xd0].copy_from_slice(&0x50000002u32.to_le_bytes());
    with_packet[0xd0..0xd8].copy_from_slice(&(1u64 | (2u64 << 58)).to_le_bytes());
    assert_eq!(
        parse(&with_packet, 0, 16)?
            .direct_rgba(&with_packet, 4)?
            .pixels
            .len(),
        4
    );
    // A rectangle that is not the stored dimensions needs a GS replay.
    with_packet[0xa0..0xa8].copy_from_slice(&(4u64 | (1u64 << 32)).to_le_bytes());
    assert!(
        parse(&with_packet, 0, 16)?
            .direct_rgba(&with_packet, 4)
            .is_err()
    );
    // Without a packet at all the special body is not read as if it were linear.
    assert!(parse(&data, 0, 16)?.direct_rgba(&data, 4).is_err());
    let mut wrong_psm = data.clone();
    wrong_psm[0x4c..0x4e].copy_from_slice(&1u16.to_le_bytes());
    assert!(
        parse(&wrong_psm, 0, 16)?
            .direct_rgba(&wrong_psm, 4)
            .is_err()
    );
    Ok(())
}

#[test]
fn clut_selection_follows_the_draw_branch_that_inserts_csa() -> std::io::Result<()> {
    let data = fixture();
    let storage: Vec<u8> = (0u16..256).flat_map(|i| [i as u8, 0, 0, 128]).collect();
    let mut image = parse(&data, 0, 64)?;
    image.palette_storage = &storage;
    image.psm = 0x14;
    image.clut_entries = 32;
    let selection = image.clut_selection()?;
    assert_eq!(selection.variants, 2);
    assert_eq!(selection.entries_per_variant, 16);
    assert!(selection.csa_selected);
    assert_eq!(image.palette_for_csa(1)?, image.palettes(2)?[1]);
    assert!(image.palette_for_csa(2).is_err());
    image.clut_entries = 256;
    assert_eq!(image.clut_selection()?.variants, 16);
    assert_eq!(image.palette_for_csa(15)?.len(), 16);
    assert!(image.palette_for_csa(16).is_err());
    image.psm = 0x13;
    let eight = image.clut_selection()?;
    assert_eq!((eight.variants, eight.entries_per_variant), (1, 256));
    assert!(!eight.csa_selected);

    assert_eq!(image.palette_for_csa(0)?, image.palette_for_csa(9)?);
    assert_eq!(image.palette_for_csa(0)?.len(), 256);
    image.clut_entries = 128;
    assert!(image.clut_selection().is_err());
    image.psm = 0x14;
    image.clut_entries = 24;
    assert!(image.clut_selection().is_err());
    image.clut_entries = 0;
    assert!(image.clut_selection().is_err());
    image.psm = 2;
    image.clut_entries = 32;
    assert!(image.clut_selection().is_err());
    Ok(())
}

#[test]
fn stored_clut_block_is_read_from_the_packet_not_assumed() -> std::io::Result<()> {
    let mut data = fixture();
    data[0x1c..0x20].copy_from_slice(&0x130u32.to_le_bytes());
    data[0x20..0x24].copy_from_slice(&64u32.to_le_bytes());
    data[0x24..0x28].copy_from_slice(&0x70u32.to_le_bytes());
    let header = data[0x40..0x50].to_vec();
    data[0x140..0x150].copy_from_slice(&header);
    data[0x90..0x98].copy_from_slice(&(4u64 | (1u64 << 60)).to_le_bytes());
    data[0x98..0xa0].copy_from_slice(&14u64.to_le_bytes());
    for (i, value) in [0u64, 0, 0, 0].into_iter().enumerate() {
        let at = 0xa0 + i * 16;
        data[at..at + 8].copy_from_slice(&value.to_le_bytes());
        data[at + 8..at + 16].copy_from_slice(&(0x50u64 + i as u64).to_le_bytes());
    }
    let image = parse(&data, 0, 512)?;
    assert_eq!(image.clut_packet_offset, Some(0x80));
    assert_eq!(image.stored_clut_block(&data)?, 0);
    data[0xa0..0xa8].copy_from_slice(&(0x2bu64 << 32).to_le_bytes());
    assert_eq!(parse(&data, 0, 512)?.stored_clut_block(&data)?, 0x2b);
    let plain = fixture();
    assert!(parse(&plain, 0, 16)?.stored_clut_block(&plain).is_err());
    Ok(())
}
