use super::*;

fn lip_container() -> Vec<u8> {
    let count = 4u32;
    let key_offset = 16u32;
    let value_offset = key_offset + count * 2;
    let mut payload = vec![0u8; 16];
    payload[4..8].copy_from_slice(&count.to_le_bytes());
    payload[8..12].copy_from_slice(&key_offset.to_le_bytes());
    payload[12..16].copy_from_slice(&value_offset.to_le_bytes());
    for key in [0u16, 12, 20, 30] {
        payload.extend_from_slice(&key.to_le_bytes());
    }
    payload.extend_from_slice(&[0, 7, 0, 3]);

    let inner_size = 16u32 + u32::try_from(payload.len()).unwrap_or(u32::MAX);
    let outer_size = 16u32 + inner_size;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"LIP ");
    bytes.extend_from_slice(&outer_size.to_le_bytes());
    bytes.extend_from_slice(&outer_size.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(b"VSC ");
    bytes.extend_from_slice(&inner_size.to_le_bytes());
    bytes.extend_from_slice(&inner_size.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&payload);
    bytes
}

#[test]
fn the_voice_container_supplies_its_own_lip_envelope() -> io::Result<()> {
    let lip = parse_voice_lip(&lip_container())?
        .ok_or_else(|| io::Error::other("fixture LIP/VSC was not found"))?;
    assert_eq!(lip.len(), 4);
    assert_eq!(lip.value_at(0.0, 6.0), 0);
    assert_eq!(lip.value_at(4.0, 6.0), 7);
    assert_eq!(lip.value_at(12.0, 6.0), 0);
    Ok(())
}

#[test]
fn a_lip_array_outside_the_voice_container_is_rejected() {
    let mut bytes = lip_container();
    bytes[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(parse_voice_lip(&bytes).is_err());
}
