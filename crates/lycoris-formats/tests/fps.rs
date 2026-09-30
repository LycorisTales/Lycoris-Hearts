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
fn texture_name_kind4_crosses_segment_boundary_in_package() -> std::io::Result<()> {
    use lycoris_formats::{chain::Segment, fps::texture_name_package};
    let mut package = vec![0u8; 0x300];
    package[0x100..0x104].copy_from_slice(b"FPS\0");
    package[0x148..0x14c].copy_from_slice(&1u32.to_le_bytes());
    package[0x118..0x11c].copy_from_slice(&0xf0u32.to_le_bytes());
    package[0x150..0x154].copy_from_slice(&1u32.to_le_bytes());
    package[0x204..0x206].copy_from_slice(&4i16.to_le_bytes());
    package[0x206..0x208].copy_from_slice(&7i16.to_le_bytes());
    package[0x228..0x22c].copy_from_slice(&(-0x180i32).to_le_bytes());
    package[0x84..0x8c].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    let segment = Segment {
        magic: *b"FPS\0",
        offset: 0x100,
        previous_size: 0,
        next_delta: 0,
        data: &package[0x100..],
    };
    assert_eq!(
        texture_name_package(&package, &segment, 7, 1, |_| unreachable!())?,
        Some([0x04030201, 0x08070605])
    );
    Ok(())
}
#[test]
fn transparency_header_uses_payload_offsets_and_checks_bounds() -> std::io::Result<()> {
    let mut bytes = [0u8; 0x66];
    bytes[..4].copy_from_slice(b"FPS\0");
    bytes[4..8].copy_from_slice(&0x56u32.to_le_bytes());
    bytes[0x14..0x18].copy_from_slice(&0x12345678u32.to_le_bytes());
    bytes[0x4c] = 6;
    bytes[0x64..0x66].copy_from_slice(&0x8001u16.to_le_bytes());
    let chain = segments(&bytes, 1)?;
    let header = lycoris_formats::fps::transparency_header(&chain[0])?;
    assert_eq!(
        (header.field_04, header.kind_3c, header.flags_54),
        (0x12345678, 6, 0x8001)
    );
    let mut segment = chain
        .into_iter()
        .next()
        .ok_or_else(|| std::io::Error::other("missing fixture"))?;
    segment.data = &bytes[..0x65];
    assert!(lycoris_formats::fps::transparency_header(&segment).is_err());
    segment.data = &bytes;
    segment.magic = *b"BAD\0";
    assert!(lycoris_formats::fps::transparency_header(&segment).is_err());
    Ok(())
}
#[test]
fn shadow_probe_offset_preserves_bits_and_checks_header() -> std::io::Result<()> {
    let mut bytes = [0u8; 0x2c];
    bytes[..4].copy_from_slice(b"FPS\0");
    bytes[4..8].copy_from_slice(&0x1cu32.to_le_bytes());
    bytes[0x28..0x2c].copy_from_slice(&0x80000000u32.to_le_bytes());
    for (offset, bits) in [
        (0x1c, 0x80000000u32),
        (0x20, 3.5f32.to_bits()),
        (0x24, 0x7fc00123),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&bits.to_le_bytes());
    }
    let chain = segments(&bytes, 1)?;
    assert_eq!(
        lycoris_formats::fps::bounding_center(&chain[0])?.map(f32::to_bits),
        [0x80000000, 3.5f32.to_bits(), 0x7fc00123]
    );
    assert_eq!(
        lycoris_formats::fps::shadow_probe_y_offset(&chain[0])?.to_bits(),
        0x80000000
    );
    let mut short = lycoris_formats::chain::Segment {
        magic: *b"FPS\0",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &bytes[..0x2b],
    };
    assert!(lycoris_formats::fps::shadow_probe_y_offset(&short).is_err());
    short.magic = *b"FSS\0";
    assert!(lycoris_formats::fps::shadow_probe_y_offset(&short).is_err());
    assert!(lycoris_formats::fps::bounding_center(&short).is_err());
    short.magic = *b"FPS\0";
    short.data = &bytes[..0x27];
    assert!(lycoris_formats::fps::bounding_center(&short).is_err());
    Ok(())
}
#[test]
fn draw_list_offsets_fields_and_inherited_bindings() -> std::io::Result<()> {
    use lycoris_formats::fps::{Record, draw_bindings, draw_records};
    let mut data = vec![0u8; 512];
    data[..4].copy_from_slice(b"FPS\0");
    data[4..8].copy_from_slice(&496u32.to_le_bytes());
    data[0x48..0x4c].copy_from_slice(&0x40u32.to_le_bytes());
    data[0x50..0x54].copy_from_slice(&1u32.to_le_bytes());
    data[0x54..0x58].copy_from_slice(&7u32.to_le_bytes());
    for (at, value) in [(0x84, 1u32), (0x88, 17), (0x8c, 3), (0xe8, 25), (0xec, 6)] {
        data[0x80 + at..0x84 + at].copy_from_slice(&value.to_le_bytes());
    }
    let chain = segments(&data, 1)?;
    let draws = draw_records(&chain[0], 1)?;
    assert_eq!(draws[0].offset, 0x80);
    assert_eq!(draws[0].texture, [17, 3]);
    assert_eq!(draws[0].second_texture, Some([25, 6]));
    assert_eq!(draws[0].raw, &data[0x80..0x170]);
    let records = [
        Record {
            offset: 0,
            next_delta: 16,
            flags: 0,
            packets: [None; 5],
        },
        Record {
            offset: 0x40,
            next_delta: 16,
            flags: 1,
            packets: [None; 5],
        },
        Record {
            offset: 0x180,
            next_delta: 16,
            flags: 0,
            packets: [None; 5],
        },
    ];
    assert_eq!(
        draw_bindings(&data, &records, &draws)?,
        vec![
            None,
            Some(lycoris_formats::fps::DrawBinding::Listed(0)),
            Some(lycoris_formats::fps::DrawBinding::Listed(0))
        ]
    );
    assert_eq!(
        draw_bindings(&data, &records, &[])?[1],
        Some(lycoris_formats::fps::DrawBinding::Inline { offset: 0x80 })
    );
    assert!(draw_records(&chain[0], 0).is_err());
    data[0x54..0x58].copy_from_slice(&31u32.to_le_bytes());
    assert!(draw_records(&segments(&data, 1)?[0], 1).is_err());
    data[0xdc..0xe0].copy_from_slice(&1u32.to_le_bytes());
    assert!(draw_bindings(&data, &records, &[]).is_err());
    Ok(())
}
#[test]
fn draw_ref_is_optional_and_bounded() -> std::io::Result<()> {
    use lycoris_formats::{fps::Record, vif::Registers};
    let mut record = Record {
        offset: 0,
        next_delta: 0x130,
        flags: 0,
        packets: [None; 5],
    };
    assert!(record.draw_vif_state(&[])?.is_none());
    record.flags = 1;
    let data = vec![0; 0x130];
    assert_eq!(record.draw_vif_state(&data)?, Some(Registers::default()));
    assert!(record.draw_vif_state(&data[..0x12f]).is_err());
    record.offset = usize::MAX;
    assert!(record.draw_vif_state(&data).is_err());
    Ok(())
}
#[test]
fn record_dma_span_retains_or_overrides_state() -> std::io::Result<()> {
    use lycoris_formats::{fps::Record, vif::Registers};
    let mut data = vec![0; 32];
    data[3] = 0x20;
    data[4..8].copy_from_slice(&0x50505050u32.to_le_bytes());
    let record = Record {
        offset: 0,
        next_delta: 16,
        flags: 0,
        packets: [None; 5],
    };
    let state = record.outgoing_vif_state(&data, Registers::default())?;
    assert_eq!(state.mask, Some(0x50505050));
    let next = Record {
        offset: 16,
        ..record
    };
    assert_eq!(next.outgoing_vif_state(&data, state.clone())?, state);
    assert!(
        next.outgoing_vif_state(&data[..31], Registers::default())
            .is_err()
    );
    for delta in [-16, 0, 15] {
        let invalid = Record {
            next_delta: delta,
            ..next
        };
        assert!(
            invalid
                .outgoing_vif_state(&data, Registers::default())
                .is_err()
        );
    }
    Ok(())
}
#[test]
fn optional_attributes_preserve_values_and_require_mask_state() -> std::io::Result<()> {
    use lycoris_formats::fps::Record;
    let mut data = vec![0, 0, 1, 0x69];
    for v in [4096i16, -4096, 0] {
        data.extend_from_slice(&v.to_le_bytes());
    }
    let record = Record {
        offset: 0,
        next_delta: 1,
        flags: 0,
        packets: [None, Some(0), None, None, None],
    };
    assert_eq!(
        record.attribute::<3>(&data, 1, 4096.0, 1)?,
        Some(vec![[1.0, -1.0, 0.0]])
    );
    assert!(record.attribute::<2>(&data, 2, 4096.0, 1)?.is_none());
    assert!(record.attribute::<3>(&data, 1, 4096.0, 2).is_err());
    data[3] |= 0x10;
    assert!(record.attribute::<3>(&data, 1, 4096.0, 1).is_err());
    // The upload profile supplies X/Y from input, but Z from ROW.
    assert_eq!(
        record.attribute_with_initial::<2>(&data, 1, 4096.0, 1, Record::polygon_vif_profile())?,
        Some(vec![[1.0, -1.0]])
    );
    assert!(
        record
            .attribute_with_initial::<3>(&data, 1, 4096.0, 1, Record::polygon_vif_profile())
            .is_err()
    );
    // A later local STMASK overrides the supplied initial profile.
    let mut overridden = vec![0, 0, 0, 0x20, 0xff, 0xff, 0xff, 0xff];
    overridden.extend_from_slice(&data);
    let shifted = Record {
        packets: [None, Some(8), None, None, None],
        ..record
    };
    assert!(
        shifted
            .attribute_with_initial::<2>(&overridden, 1, 4096.0, 1, Record::polygon_vif_profile())
            .is_err()
    );
    Ok(())
}

#[test]
fn scalar_masked_normals_take_the_complete_strow_vector() -> std::io::Result<()> {
    use lycoris_formats::{fps::Record, vif::Registers};

    let data = [0_u8, 0, 2, 0x72, 17, 29];
    let record = Record {
        offset: 0,
        next_delta: 1,
        flags: 0,
        packets: [None, Some(0), None, None, None],
    };
    let initial = Registers {
        mask: Some(0x5555_5555),
        row: Some([
            0.0_f32.to_bits(),
            (-1.0_f32).to_bits(),
            0.0_f32.to_bits(),
            1.0_f32.to_bits(),
        ]),
        ..Default::default()
    };
    assert_eq!(
        record.attribute_with_initial::<3>(&data, 1, 4096.0, 2, initial)?,
        Some(vec![[0.0, -1.0, 0.0]; 2])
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

#[test]
fn trailing_record_skin_unpack_preserves_slots_and_weights() -> std::io::Result<()> {
    use lycoris_formats::fps::Record;
    let mut data = vec![0u8; 48];
    // V4-32, two vectors, VU address 656. The record starts with one NOP.
    data[4..8].copy_from_slice(&0x6c02_0290u32.to_le_bytes());
    for (at, value) in [
        (8, 656u32),
        (12, 0.25f32.to_bits()),
        (16, 660u32),
        (20, 0.75f32.to_bits()),
        (24, 664u32),
        (28, 1.0f32.to_bits()),
        (32, 0u32),
        (36, f32::NAN.to_bits()),
    ] {
        data[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    let record = Record {
        offset: 0,
        next_delta: 48,
        flags: 0,
        packets: [None; 5],
    };
    let skin = record
        .record_skin(&data, 2)?
        .ok_or_else(|| std::io::Error::other("skin stream not found"))?;
    assert_eq!(skin.slots, [[0, 1], [2, 0]]);
    assert_eq!(skin.weights, [[0.25, 0.75], [1.0, 0.0]]);
    Ok(())
}
