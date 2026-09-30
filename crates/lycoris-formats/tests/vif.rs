use lycoris_formats::vif::unpack;
#[test]
fn scalar_mask_matches_explicit_rgba() -> std::io::Result<()> {
    use lycoris_formats::vif::Registers;
    let bytes = [0, 0x40, 3, 0x72, 80, 150, 255];
    let masked = unpack(&bytes, 0)?.ok_or_else(|| std::io::Error::other("missing packet"))?;
    let registers = Registers {
        mask: Some(0x40404040),
        row: Some([0, 0, 0, 128]),
        ..Default::default()
    };
    let expected = vec![
        [80, 80, 80, 128],
        [150, 150, 150, 128],
        [255, 255, 255, 128],
    ];
    assert_eq!(masked.colours(Some(&registers))?, expected);
    let plain = [
        0, 0x40, 3, 0x6e, 80, 80, 80, 128, 150, 150, 150, 128, 255, 255, 255, 128,
    ];
    assert_eq!(
        unpack(&plain, 0)?
            .ok_or_else(|| std::io::Error::other("missing packet"))?
            .colours(None)?,
        expected
    );
    assert!(masked.colours(None).is_err());
    for mask in [0x80808080, 0xc0c0c0c0, 0x40404000] {
        assert!(
            masked
                .colours(Some(&Registers {
                    mask: Some(mask),
                    ..Default::default()
                }))
                .is_err()
        );
    }
    Ok(())
}
#[test]
fn register_scan_skips_payloads_and_requires_exact_boundary() -> std::io::Result<()> {
    use lycoris_formats::vif::registers_before;
    let mut bytes = Vec::new();
    for word in [
        0x30000000u32,
        1,
        2,
        3,
        128,
        0xa0000000,
        0x55555555,
        0x50000001,
        0x31000000,
        9,
        9,
        9,
        0,
    ] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    let state = registers_before(&bytes, 0, 48, 10)?;
    assert_eq!(state.row, Some([1, 2, 3, 128]));
    assert_eq!(state.mask, Some(0x55555555));
    assert_eq!(state.column, None);
    assert!(registers_before(&bytes, 0, 40, 10).is_err());
    assert!(registers_before(&bytes, 0, 48, 2).is_err());
    assert!(registers_before(&bytes[..47], 0, 47, 10).is_err());
    Ok(())
}
#[test]
fn signed_unsigned_masked_and_truncation() -> std::io::Result<()> {
    let bytes = [0, 0, 2, 0x72, 0x80, 0x7f];
    let p = unpack(&bytes, 0)?.ok_or_else(|| std::io::Error::other("missing unpack"))?;
    assert!(p.masked);
    assert_eq!(p.integer(0, 0)?, -128);
    assert_eq!(p.integer(1, 0)?, 127);
    assert!(p.integer(2, 0).is_err());
    let bytes = [0, 0x40, 1, 0x65, 0xff, 0xff, 0, 0x80];
    let p = unpack(&bytes, 0)?.ok_or_else(|| std::io::Error::other("missing unpack"))?;
    assert_eq!(p.integer(0, 0)?, 65535);
    assert_eq!(p.integer(0, 1)?, 32768);
    assert!(unpack(&bytes[..7], 0).is_err());
    assert!(unpack(&[0, 0, 0, 0], 0)?.is_none());
    assert!(unpack(&[0, 0, 1, 0x6f], 0).is_err());
    Ok(())
}
