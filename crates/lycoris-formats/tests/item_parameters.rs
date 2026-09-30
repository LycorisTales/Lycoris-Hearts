use lycoris_formats::item_parameters::ItemParameters;

#[test]
fn item_records_preserve_unknown_bytes_and_check_extent() -> std::io::Result<()> {
    let mut bytes = [0xa5; 56];
    bytes[28..30].copy_from_slice(&3012u16.to_le_bytes());
    bytes[34..36].copy_from_slice(&700u16.to_le_bytes());
    bytes[36..40].copy_from_slice(&0x87654321u32.to_le_bytes());
    bytes[48] = 0x1f;
    bytes[50] = 8;
    let table = ItemParameters::parse(&bytes, 2)?;
    let item = table.record(1)?;
    assert_eq!(item.bytes(), &bytes[28..]);
    assert_eq!(item.modeling_value(), 3012);
    assert_eq!(item.kind(), 1);
    assert!(item.equippable());
    assert_eq!(
        (item.special_effect(), item.effect_parameter()),
        (700, 0x87654321)
    );
    assert!(table.record(2).is_err());
    assert!(table.record(u32::MAX).is_err());
    assert!(ItemParameters::parse(&bytes, 1).is_err());
    // A trailing partial record is trimmed, not refused (the ReMiX table is 16
    // bytes short of whole records): one record stays addressable, the second is
    // refused by number; a table with no whole record is an error.
    let trimmed = ItemParameters::parse(&bytes[..55], 2)?;
    assert!(trimmed.record(0).is_ok());
    assert!(trimmed.record(1).is_err());
    assert!(ItemParameters::parse(&bytes[..27], 2).is_err());
    Ok(())
}
