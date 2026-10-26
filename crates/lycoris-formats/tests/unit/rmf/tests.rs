use super::*;

#[test]
fn embedded_english_table_parses() -> io::Result<()> {
    let table = english_glyph_table()?;
    assert!(table.len() > 400);
    assert_eq!(table.get(1), Some(" "));
    assert_eq!(table.get(10), Some("\n"));
    assert_eq!(table.get(0), None);
    // Source-backed regeneration corrected old aliases and missing entries.
    assert_eq!(table.get(0x0041), Some("\u{a5}"));
    assert_eq!(table.get(0x00e6), Some("\u{3090}"));
    assert_eq!(table.get(0x00e7), Some("\u{3091}"));
    assert_eq!(table.get(0x003b), Some("="));
    assert_eq!(table.get(0x0044), Some("#"));
    assert_eq!(table.get(0x405e), Some("\u{2606}"));
    assert_eq!(table.get(0xc014), Some("[R1]"));
    assert_eq!(table.get(0xc01c), None); // Unused blank tile, not a yen sign.
    assert!(table.provenance().contains("GAME-VERIFIED"));
    Ok(())
}

fn options(table_base: TableBase) -> Options {
    Options {
        table_base,
        packet_end: PacketEnd::LocalGlyphBlock,
    }
}

fn le(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// ReMiX `186#751/15~0/1`: the whole RMF member is sixteen bytes, so the
/// packet count at `+0x10` is read past the end of the script's decode
/// buffer. Nothing is refused; no packet resolves.
#[test]
fn a_payload_that_ends_inside_the_header_resolves_no_packet() -> io::Result<()> {
    let data = [
        b'R', b'M', b'F', b'1', 0xce, 0, 0, 0, 0, 0, 0, 0, 0x64, 0x02, 0, 0,
    ];
    for table_base in [TableBase::English, TableBase::Japanese] {
        let rmf = Rmf::parse(
            &data,
            options(table_base),
            Limits::default(),
            &GlyphTable::empty(),
        )?;
        assert_eq!(rmf.header.unknown_04, 0xce);
        assert_eq!(rmf.header.unknown_0c, 0x264);
        assert_eq!(rmf.header.packet_count, 0);
        assert!(rmf.packets.is_empty());
        assert!(rmf.diagnostics.is_empty());
        assert!(
            rmf.reads_past_payload
                .iter()
                .any(|note| note.contains("0x10") && note.contains("packet count"))
        );
        assert_eq!(rmf.header.raw, &data[..]);
        assert_eq!(rmf.reconstruct()?, data);
    }
    Ok(())
}

/// A count whose table runs past the payload: the slots the payload holds are
/// read and the rest are absent packets, one lookup at a time as
/// `GetPacketAddress` makes them.
#[test]
fn table_slots_past_the_payload_are_absent_packets() -> io::Result<()> {
    let mut data = Vec::from(*b"RMF1");
    data.extend(le(&[0xce, 0, 0, 3, 0, MISSING_PACKET]));
    let rmf = Rmf::parse(
        &data,
        options(TableBase::English),
        Limits::default(),
        &GlyphTable::empty(),
    )?;
    assert_eq!(rmf.header.packet_count, 3);
    assert_eq!(rmf.header.packet_offsets, vec![MISSING_PACKET]);
    assert_eq!(rmf.packets.len(), 1);
    assert!(
        rmf.reads_past_payload
            .iter()
            .any(|note| note.contains("1..3"))
    );
    assert_eq!(rmf.reconstruct()?, data);
    Ok(())
}

/// ReMiX `186#999/3~0/1`: packets 1..7 start mid-stream, so `packet+4` reads
/// a record pair as the speaker count. The engine never compares it with the
/// packet; the packet keeps no table and its stream lands outside it, and
/// packet 0 still decodes.
#[test]
fn an_oversized_speaker_count_leaves_only_that_packet_without_a_stream() -> io::Result<()> {
    let mut first = le(&[1, 1, 0x0000_0014]);
    first.extend([0x0f, 0x25, 0, 0, 1, 0, 0x30, 0, 0, 0]);
    let second = [
        0x07, 0x10, 0x00, 0x03, 0x04, 0x20, 0x8a, 0xff, 0xbe, 0x00, 0x0e, 0x4e, 0x03, 0x00, 0x01,
        0x00, 0x00, 0x00,
    ];
    let mut data = Vec::from(*b"RMF1");
    let first_at = 0x20u32;
    let second_at = first_at + first.len() as u32;
    data.extend(le(&[0xce, 0, 0, 2, 0, first_at, second_at]));
    data.extend(&first);
    data.extend(second);
    let rmf = Rmf::parse(
        &data,
        options(TableBase::English),
        Limits::default(),
        &GlyphTable::empty(),
    )?;
    let body = |index: usize| {
        rmf.packets
            .get(index)
            .and_then(|packet| packet.body.as_ref())
    };
    let ok = body(0).ok_or_else(|| io::Error::other("packet 0 body"))?;
    assert!(ok.table_complete);
    assert_eq!(ok.table, vec![0x14]);
    assert!(ok.tokens.as_ref().is_some_and(|tokens| !tokens.is_empty()));
    let broken = body(1).ok_or_else(|| io::Error::other("packet 1 body"))?;
    assert_eq!(broken.table_count, 0xff8a_2004);
    assert!(!broken.table_complete);
    assert!(broken.table.is_empty());
    assert_eq!(broken.command_stream_offset, 0xfe28_8018);
    assert!(broken.tokens.is_none());
    assert!(rmf.reads_past_payload.is_empty());
    assert_eq!(rmf.reconstruct()?, data);
    Ok(())
}

/// `8 + (count << 2)` is 32-bit arithmetic: a count of `0xFFFF_FFFE` puts the
/// stream back at the packet's own first byte, and that is what is decoded.
#[test]
fn a_wrapping_speaker_count_puts_the_stream_where_the_engine_does() -> io::Result<()> {
    let mut data = Vec::from(*b"RMF1");
    data.extend(le(&[0xce, 0, 0, 1, 0, 0x1c]));
    data.extend(le(&[0, 0xffff_fffe]));
    let rmf = Rmf::parse(
        &data,
        options(TableBase::English),
        Limits::default(),
        &GlyphTable::empty(),
    )?;
    let body = rmf
        .packets
        .first()
        .and_then(|packet| packet.body.as_ref())
        .ok_or_else(|| io::Error::other("packet 0 body"))?;
    assert!(!body.table_complete);
    assert_eq!(body.command_stream_offset, 0);
    let tokens = body.tokens.as_deref().unwrap_or_default();
    assert!(matches!(tokens.first(), Some(Token::Record(record)) if record.opcode == 0));
    assert_eq!(tokens.first().map(Token::offset), Some(0));
    Ok(())
}
