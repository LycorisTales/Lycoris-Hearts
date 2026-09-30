#[test]
fn camera_payload_preserves_offsets_flags_and_exceptional_bits() -> std::io::Result<()> {
    let words = [
        0x80000000u32,
        37,
        2f32.to_bits(),
        (-3f32).to_bits(),
        0x7fc00123,
        9,
    ];
    let bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    let record = lycoris_formats::camera::parse(&bytes)?;
    assert_eq!(record.angle_260.to_bits(), words[0]);
    assert_eq!(record.target_node, 37);
    assert_eq!([record.offset_298, record.offset_2a8], [2., -3.]);
    assert_eq!(record.field_274.to_bits(), words[4]);
    assert_eq!(record.use_offsets, 9);
    for len in 0..24 {
        assert!(lycoris_formats::camera::parse(&bytes[..len]).is_err());
    }
    Ok(())
}
