use lycoris_formats::{chain::segments, fps::records};
#[test]
fn texture_names_follow_slots_links_and_storage_kinds() -> std::io::Result<()> {
    use lycoris_formats::{chain::Segment, fps::texture_name};
    let mut bytes = [0u8; 0x200];
    bytes[0x48..0x4c].copy_from_slice(&1u32.to_le_bytes());
    bytes[0x18..0x1c].copy_from_slice(&0x70u32.to_le_bytes());
    bytes[0x50..0x54].copy_from_slice(&2u32.to_le_bytes());
    // First record at80, second at100; links use FPS payload origin10.
    bytes[0x80..0x84].copy_from_slice(&0xf0u32.to_le_bytes());
    bytes[0x86..0x88].copy_from_slice(&3i16.to_le_bytes());
    bytes[0x106..0x108].copy_from_slice(&(-2i16).to_le_bytes());
    bytes[0x108..0x10c].copy_from_slice(&11u32.to_le_bytes());
    bytes[0x10c..0x110].copy_from_slice(&12u32.to_le_bytes());
    bytes[0x144..0x148].copy_from_slice(&21u32.to_le_bytes());
    bytes[0x148..0x14c].copy_from_slice(&22u32.to_le_bytes());
    bytes[0x128..0x12c].copy_from_slice(&0x80u32.to_le_bytes());
    bytes[0x184..0x188].copy_from_slice(&31u32.to_le_bytes());
    bytes[0x188..0x18c].copy_from_slice(&32u32.to_le_bytes());
    bytes[0x120..0x124].copy_from_slice(&0x12345678u32.to_le_bytes());
    fn segment(data: &[u8]) -> Segment<'_> {
        Segment {
            magic: *b"FPS\0",
            offset: 0,
            previous_size: 0,
            next_delta: 0,
            data,
        }
    }
    for (kind, expected) in [
        (0i16, Some([21, 22])),
        (1, Some([11, 12])),
        (4, Some([31, 32])),
        (5, Some([41, 42])),
        (2, None),
    ] {
        bytes[0x104..0x106].copy_from_slice(&kind.to_le_bytes());
        let before = bytes;
        let mut called = false;
        assert_eq!(
            texture_name(&segment(&bytes), -2, 2, |pointer| {
                called = true;
                assert_eq!(pointer, 0x12345678);
                Ok([41, 42])
            })?,
            expected
        );
        assert_eq!(called, kind == 5);
        assert_eq!(bytes, before);
    }
    // Kind 4 may link backwards to a shared payload. The native add is
    // signed; treating the relative word as usize overflows the buffer.
    bytes[0x104..0x106].copy_from_slice(&4i16.to_le_bytes());
    bytes[0x128..0x12c].copy_from_slice(&(-0x40i32).to_le_bytes());
    bytes[0xc4..0xcc].copy_from_slice(&[51, 0, 0, 0, 52, 0, 0, 0]);
    assert_eq!(
        texture_name(&segment(&bytes), -2, 2, |_| unreachable!())?,
        Some([51, 52])
    );
    assert_eq!(
        texture_name(&segment(&bytes), 65534, 2, |_| unreachable!())?,
        None
    );
    assert!(texture_name(&segment(&bytes), -2, 1, |_| unreachable!()).is_err());
    bytes[0x104..0x106].copy_from_slice(&4u16.to_le_bytes());
    bytes[0x128..0x12c].copy_from_slice(&0x80u32.to_le_bytes());
    assert!(texture_name(&segment(&bytes[..0x188]), -2, 2, |_| unreachable!()).is_err());
    bytes[0x50..0x54].copy_from_slice(&(-1i32).to_le_bytes());
    assert_eq!(
        texture_name(&segment(&bytes), -2, 0, |_| unreachable!())?,
        None
    );
    Ok(())
}

#[test]
fn scalar_row_normals_on_fixed_positions_convert_signed_full_words() -> std::io::Result<()> {
    use lycoris_formats::{fps::Record, vif::Registers};
    // V3-16 position followed by an all-ROW S-8 normal, as on both
    // celestial models. ROW is already 32-bit, not an 8-bit payload value.
    let data = [0, 0, 1, 0x69, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0x72, 0];
    let record = Record {
        offset: 12,
        next_delta: 1,
        flags: 0,
        packets: [Some(0), Some(12), None, None, None],
    };
    let initial = Registers {
        mask: Some(0x5555_5555),
        row: Some([0, (-4096_i32) as u32, 4096, 1]),
        ..Default::default()
    };
    assert_eq!(
        record.attribute_with_initial::<3>(&data, 1, 4096.0, 1, initial.clone())?,
        Some(vec![[0.0, -1.0, 1.0]])
    );
    assert!(
        record
            .attribute_with_initial::<3>(&data, 1, 0.0, 1, initial)
            .is_err()
    );
    Ok(())
}
fn fixture() -> Vec<u8> {
    let mut data = vec![0u8; 256];
    data[..4].copy_from_slice(b"FPS\0");
    data[4..8].copy_from_slice(&240u32.to_le_bytes());
    data[0x44..0x48].copy_from_slice(&2u32.to_le_bytes());
    data[0x74..0x76].copy_from_slice(&64u16.to_le_bytes());
    data[0xb4..0xb6].copy_from_slice(&64u16.to_le_bytes());
    data[0x88..0x8a].copy_from_slice(&132u16.to_le_bytes());
    data
}
#[test]
fn record_links_and_packet_base_are_checked() -> std::io::Result<()> {
    let data = fixture();
    let list = segments(&data, 1)?;
    let recs = records(&list[0], 2)?;
    assert_eq!(recs[0].packets[0], Some(240));
    assert_eq!(recs[1].offset, 176);
    assert_eq!(recs[0].packets[1], None);
    assert!(records(&list[0], 1).is_err());
    for (at, value) in [(0x74, 0u16), (0xb4, 0), (0x88, 65535)] {
        let mut data = fixture();
        data[at..at + 2].copy_from_slice(&value.to_le_bytes());
        assert!(records(&segments(&data, 1)?[0], 2).is_err());
    }
    Ok(())
}
