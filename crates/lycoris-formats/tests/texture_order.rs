use lycoris_formats::texture_order::parse_at;

#[test]
fn fisa_entries_use_attachment_origin_and_retain_raw_durations() -> std::io::Result<()> {
    let mut bytes = [0u8; 128];
    bytes[32..36].copy_from_slice(b"FISA");
    bytes[48..50].copy_from_slice(&2u16.to_le_bytes());
    bytes[50..52].copy_from_slice(&1u16.to_le_bytes());
    bytes[52..56].copy_from_slice(&6u32.to_le_bytes());
    bytes[56..60].copy_from_slice(&80u32.to_le_bytes());
    bytes[60..64].copy_from_slice(&2u32.to_le_bytes());
    bytes[64..68].copy_from_slice(&96u32.to_le_bytes());
    bytes[68..72].copy_from_slice(&(-3i32).to_le_bytes());
    let order = parse_at(&bytes, 32, 16, 2)?;
    assert_eq!(order.textures, [96, 112]);
    assert_eq!(order.durations, [2, -3]);
    assert_eq!((order.mode, order.span), (1, 6));
    assert!(parse_at(&bytes, 32, 16, 1).is_err());
    assert!(parse_at(&bytes[..71], 32, 16, 2).is_err());
    assert!(parse_at(&bytes, 32, 64, 2).is_err());
    assert!(parse_at(&bytes, usize::MAX, 16, 2).is_err());
    assert!(parse_at(&bytes, 0, 16, 2).is_err());
    Ok(())
}
