use lycoris_formats::fis::parse;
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
