use super::*;
#[test]
fn reads_both_authored_lanes_without_reinterpreting_bits() -> io::Result<()> {
    let mut bytes = [0u8; 0x20];
    bytes[..4].copy_from_slice(b"IDOM");
    bytes[0x18..0x1c].copy_from_slice(&0x80000000u32.to_le_bytes());
    bytes[0x1c..].copy_from_slice(&0x3f000000u32.to_le_bytes());
    let mut segment = Segment {
        magic: *b"IDOM",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    };
    assert_eq!(initial_lanes(&segment)?, [0x80000000, 0x3f000000]);
    segment.data = &bytes[..0x1c];
    assert!(initial_lanes(&segment).is_err());
    Ok(())
}
