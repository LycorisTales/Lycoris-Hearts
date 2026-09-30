use lycoris_formats::texture_order::parse_at;

#[test]
fn attachment_search_resolves_inline_external_and_later_chunks() -> std::io::Result<()> {
    use lycoris_formats::texture_order::find_attachment;
    let mut bytes = [0u8; 256];
    // Inline chain starts48, passes a non-FISA chunk, and finds FISA at80.
    bytes[48..52].copy_from_slice(b"TEST");
    bytes[60..64].copy_from_slice(&32u32.to_le_bytes());
    bytes[80..84].copy_from_slice(b"FISA");
    bytes[96..98].copy_from_slice(&1u16.to_le_bytes());
    bytes[100..104].copy_from_slice(&2u32.to_le_bytes());
    bytes[104..108].copy_from_slice(&160u32.to_le_bytes());
    bytes[108..112].copy_from_slice(&2u32.to_le_bytes());
    let inline = find_attachment(&bytes, 0, None, false, 2, 1)?
        .ok_or_else(|| std::io::Error::other("missing inline FISA"))?;
    assert_eq!(inline.textures, [208]);
    // Direct pointer selects origin80, so the same entry resolves differently.
    let external = find_attachment(&bytes, 0, Some(96), false, 1, 1)?
        .ok_or_else(|| std::io::Error::other("missing external FISA"))?;
    assert_eq!(external.textures, [240]);
    assert_eq!(
        find_attachment(&bytes, 0, Some(usize::MAX), true, 2, 1)?.map(|o| o.textures),
        Some(vec![208])
    );
    assert!(find_attachment(&bytes, 0, None, false, 1, 1).is_err());
    assert!(find_attachment(&bytes, 0, Some(8), false, 2, 1).is_err());
    assert!(find_attachment(&bytes, 0, Some(260), false, 2, 1).is_err());
    bytes[60..64].fill(0);
    assert!(find_attachment(&bytes, 0, None, false, 1, 1)?.is_none());
    Ok(())
}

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
