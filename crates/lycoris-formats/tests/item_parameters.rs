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

#[test]
fn item_fields_are_written_in_place() -> std::io::Result<()> {
    use lycoris_formats::item_parameters::{ItemParameters, RECORD_BYTES, set_field, write_field};
    let mut table = vec![0u8; RECORD_BYTES * 3];
    table[RECORD_BYTES + 0x14] = 0x0a; // the low nibble stays
    table[RECORD_BYTES + 0x16] = 0x05; // other bits stay
    set_field(&mut table, 1, "model", 31)?;
    set_field(&mut table, 1, "kind", 7)?;
    set_field(&mut table, 1, "equippable", 1)?;
    set_field(&mut table, 1, "effect_parameter", 0x0102_0304)?;
    let parsed = ItemParameters::parse(&table, 16)?;
    let record = parsed.record(1)?;
    assert_eq!(record.modeling_value(), 31);
    assert_eq!(record.kind(), 7);
    assert!(record.equippable());
    assert_eq!(record.effect_parameter(), 0x0102_0304);
    assert_eq!(table[RECORD_BYTES + 0x14] & 0x0f, 0x0a);
    assert_eq!(table[RECORD_BYTES + 0x16], 0x0d);
    assert_eq!(parsed.record(0)?.bytes(), &[0u8; 28]);
    write_field(&mut table, 2, 0x0c, 2, None, 300)?;
    assert_eq!(
        &table[RECORD_BYTES * 2 + 0x0c..RECORD_BYTES * 2 + 0x0e],
        &[0x2c, 0x01]
    );
    // Refused: a value too wide, an unknown name, a record or bytes outside.
    assert!(set_field(&mut table, 1, "kind", 16).is_err());
    assert!(set_field(&mut table, 1, "colour", 1).is_err());
    assert!(set_field(&mut table, 3, "model", 1).is_err());
    assert!(write_field(&mut table, 0, 26, 4, None, 1).is_err());
    assert!(write_field(&mut table, 0, 0, 2, None, 0x1_0000).is_err());
    Ok(())
}
