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
