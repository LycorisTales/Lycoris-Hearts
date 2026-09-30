#[test]
fn bounded_directory_preserves_unknown_bytes_and_checks_indices() -> std::io::Result<()> {
    let mut data = vec![0u8; 144];
    data[..4].copy_from_slice(b"RLF2");
    data[4] = 1;
    data[6..8].copy_from_slice(&4u16.to_le_bytes());
    data[8..12].copy_from_slice(&80u32.to_le_bytes());
    data[16..18].copy_from_slice(&0x8070u16.to_le_bytes());
    data[18] = 9;
    data[19] = 0xab;
    data[20..22].copy_from_slice(&1u16.to_le_bytes());
    for lane in 0..4 {
        data[64 + lane * 2..66 + lane * 2].copy_from_slice(&(lane as u16).to_le_bytes());
    }
    let parsed = lycoris_formats::rlf::parse(&data, 1, 1)?;
    assert_eq!(parsed.groups[0].flags, 0x8070);
    assert_eq!(parsed.groups[0].header[3], 0xab);
    assert_eq!(parsed.vertices.len(), 64);
    assert!(parsed.stand_table.is_none());
    for end in 0..data.len() {
        assert!(lycoris_formats::rlf::parse(&data[..end], 1, 1).is_err());
    }
    assert!(lycoris_formats::rlf::parse(&data, 0, 1).is_err());
    assert!(lycoris_formats::rlf::parse(&data, 1, 0).is_err());
    data[70..72].copy_from_slice(&4u16.to_le_bytes());
    assert!(lycoris_formats::rlf::parse(&data, 1, 1).is_err());
    Ok(())
}
