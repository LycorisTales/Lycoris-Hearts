//! RMF1 container and token-stream reading.
//!
//! Synthetic fixtures cover the header, the packet offset table (missing,
//! duplicate, unsorted, out of range, overflowing counts), gap/trailing
//! preservation and the token dispatch rules. The last test decodes real map
//! archives and skips, loudly, without game data.
use lycoris_formats::rmf::{
    self, GlyphTable, Limits, MISSING_PACKET, Options, PacketEnd, Rmf, TableBase, Token,
};
use std::io;

// ------------------------------------------------------------ fixture help --

fn header(unknowns: [u32; 4], offsets: &[u32]) -> Vec<u8> {
    let mut out = Vec::from(b"RMF1");
    out.extend_from_slice(&unknowns[0].to_le_bytes());
    out.extend_from_slice(&unknowns[1].to_le_bytes());
    out.extend_from_slice(&unknowns[2].to_le_bytes());
    out.extend_from_slice(&(offsets.len() as u32).to_le_bytes());
    out.extend_from_slice(&unknowns[3].to_le_bytes());
    for offset in offsets {
        out.extend_from_slice(&offset.to_le_bytes());
    }
    out
}

/// `word_00`, speaker table, then the command stream.
fn packet(word_00: u32, table: &[u32], stream: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&word_00.to_le_bytes());
    out.extend_from_slice(&(table.len() as u32).to_le_bytes());
    for entry in table {
        out.extend_from_slice(&entry.to_le_bytes());
    }
    out.extend_from_slice(stream);
    out
}

fn parse<'a>(data: &'a [u8], glyphs: &GlyphTable) -> io::Result<Rmf<'a>> {
    Rmf::parse(data, Options::default(), Limits::default(), glyphs)
}

fn tokens_of<'a>(rmf: &'a Rmf<'a>, index: usize) -> &'a [Token<'a>] {
    rmf.packets
        .get(index)
        .and_then(|packet| packet.body.as_ref())
        .and_then(|body| body.tokens.as_deref())
        .unwrap_or(&[])
}

fn record_at<'a>(rmf: &'a Rmf<'a>, packet: usize, token: usize) -> Option<&'a rmf::Record<'a>> {
    tokens_of(rmf, packet).get(token).and_then(Token::as_record)
}

// ------------------------------------------------------------------ header --

#[test]
fn magic_and_fixed_header_are_required() {
    let glyphs = GlyphTable::empty();
    assert!(parse(b"NOPE\0\0\0\0", &glyphs).is_err());
    assert!(parse(b"RMF1\0\0\0\0", &glyphs).is_err());
    // Exactly the fixed header with no packets is valid and carries no packets.
    let empty = header([1, 2, 3, 4], &[]);
    let rmf = parse(&empty, &glyphs);
    assert!(rmf.as_ref().is_ok_and(|rmf| rmf.packets.is_empty()));
    assert_eq!(rmf.map(|rmf| rmf.header.unknown_0c).ok(), Some(3));
}

#[test]
fn unknown_header_words_survive_the_round_trip() -> io::Result<()> {
    let glyphs = GlyphTable::empty();
    let data = header([0xdead_beef, 0, 0x1234, 0xfeed_face], &[]);
    let rmf = parse(&data, &glyphs)?;
    assert_eq!(rmf.header.unknown_04, 0xdead_beef);
    assert_eq!(rmf.header.unknown_08, 0);
    assert_eq!(rmf.header.unknown_0c, 0x1234);
    assert_eq!(rmf.header.unknown_14, Some(0xfeed_face));
    assert_eq!(rmf.header.table_end, 0x18);
    assert_eq!(rmf.reconstruct()?, data);
    Ok(())
}

#[test]
fn japanese_layout_reads_the_table_at_0x14() -> io::Result<()> {
    let glyphs = GlyphTable::empty();
    // 0x14 layout: the word the 0x18 layout calls `unknown_14` is offsets[0].
    let mut data = header([9, 0, 0, 0x14 + 4], &[]);
    data.truncate(0x14);
    data.extend_from_slice(&0x18u32.to_le_bytes());
    data.extend_from_slice(&packet(1, &[], &[0x00, 0x00]));
    let options = Options {
        table_base: TableBase::Japanese,
        packet_end: PacketEnd::PayloadEnd,
    };
    // The count word still sits at 0x10, so it has to be corrected by hand.
    data.get_mut(0x10..0x14)
        .ok_or_else(|| io::Error::other("fixture too short"))?
        .copy_from_slice(&1u32.to_le_bytes());
    let rmf = Rmf::parse(&data, options, Limits::default(), &glyphs)?;
    assert_eq!(rmf.header.unknown_14, None);
    assert_eq!(rmf.header.table_end, 0x18);
    assert_eq!(rmf.header.packet_offsets, vec![0x18]);
    assert_eq!(rmf.packets.len(), 1);
    assert_eq!(rmf.reconstruct()?, data);
    Ok(())
}

// -------------------------------------------------------------- offsets --

/// One file covering the four offset-table cases at once: a missing packet, a
/// duplicate that aliases an existing range, offsets stored out of order, and an
/// uncovered gap between the header and the first packet.
#[test]
fn missing_duplicate_and_unsorted_offsets_are_all_preserved() -> io::Result<()> {
    let glyphs = GlyphTable::empty();
    let mut data = header([0, 0, 0, 0], &[56, MISSING_PACKET, 44, 56]);
    assert_eq!(data.len(), 0x28);
    data.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]); // gap at 40..44
    data.extend_from_slice(&packet(7, &[], &[0x00, 0x00, 0x00, 0x00])); // 44..56
    data.extend_from_slice(&packet(9, &[], &[0x00, 0x00, 0x00, 0x00])); // 56..68

    let rmf = parse(&data, &glyphs)?;
    let bounds: Vec<_> = rmf
        .packets
        .iter()
        .map(|packet| (packet.offset, packet.end, packet.alias_of))
        .collect();
    assert_eq!(
        bounds,
        vec![
            // The last present offset runs to the payload end.
            (Some(56), Some(68), None),
            (None, None, None),
            // 44 ends at the next strictly greater present offset, 56.
            (Some(44), Some(56), None),
            // A duplicate offset aliases the same range; it is recorded, not dropped.
            (Some(56), Some(68), Some(0)),
        ]
    );
    assert_eq!(
        rmf.packets.first().map(|p| p.raw),
        rmf.packets.get(3).map(|p| p.raw)
    );
    assert_eq!(rmf.packets.get(1).map(|p| p.raw.len()), Some(0));
    assert_eq!(
        rmf.gaps
            .iter()
            .map(|gap| (gap.offset, gap.bytes))
            .collect::<Vec<_>>(),
        vec![(40, &[0xde, 0xad, 0xbe, 0xef][..])]
    );
    assert_eq!(rmf.trailing.len(), 0);
    assert_eq!(rmf.reconstruct()?, data);
    Ok(())
}

#[test]
fn trailing_bytes_after_the_last_packet_are_kept() -> io::Result<()> {
    let glyphs = GlyphTable::empty();
    let mut data = header([0, 0, 0, 0], &[0x1c]);
    data.extend_from_slice(&packet(1, &[], &[0x00, 0x00]));
    // A packet's range always reaches the payload end, so make the tail
    // unreachable by pointing the only offset at the payload end itself.
    let mut empty_last = header([0, 0, 0, 0], &[0x1c]);
    empty_last.extend_from_slice(&[0x11, 0x22, 0x33, 0x44]);
    let end = empty_last.len() as u32;
    empty_last
        .get_mut(0x18..0x1c)
        .ok_or_else(|| io::Error::other("fixture too short"))?
        .copy_from_slice(&end.to_le_bytes());
    let rmf = parse(&empty_last, &glyphs)?;
    assert_eq!(rmf.packets.first().map(|p| p.raw.len()), Some(0));
    assert!(rmf.gaps.is_empty());
    assert_eq!(rmf.trailing_offset, 0x1c);
    assert_eq!(rmf.trailing, &[0x11, 0x22, 0x33, 0x44][..]);
    assert_eq!(rmf.reconstruct()?, empty_last);
    // And the ordinary file reconstructs too.
    assert_eq!(parse(&data, &glyphs)?.reconstruct()?, data);
    Ok(())
}

#[test]
fn out_of_range_offsets_and_counts_fail_bounded() {
    let glyphs = GlyphTable::empty();
    // An offset past the payload is refused rather than silently clamped, which
    // is what the legacy Python slicing did.
    let past_end = header([0, 0, 0, 0], &[0x1000]);
    assert!(parse(&past_end, &glyphs).is_err());

    // A packet count whose table cannot fit is refused.
    let mut overflow = header([0, 0, 0, 0], &[]);
    if let Some(count) = overflow.get_mut(0x10..0x14) {
        count.copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    }
    assert!(parse(&overflow, &glyphs).is_err());

    // So is a count that fits the table but exceeds the caller's budget.
    let many = header([0, 0, 0, 0], &[MISSING_PACKET; 8]);
    let limits = Limits {
        max_packets: 4,
        ..Limits::default()
    };
    assert!(Rmf::parse(&many, Options::default(), limits, &glyphs).is_err());
    assert!(Rmf::parse(&many, Options::default(), Limits::default(), &glyphs).is_ok());

    // And a payload larger than the byte budget never allocates a packet table.
    let limits = Limits {
        max_payload_bytes: 4,
        ..Limits::default()
    };
    assert!(Rmf::parse(&many, Options::default(), limits, &glyphs).is_err());
}

#[test]
fn packet_bodies_need_eight_bytes_and_a_table_that_fits() -> io::Result<()> {
    let glyphs = GlyphTable::empty();
    let mut short = header([0, 0, 0, 0], &[0x1c]);
    short.extend_from_slice(&[1, 2, 3, 4]);
    // 0x1c..len is four bytes: too short for the packet header.
    let rmf = parse(&short, &glyphs)?;
    assert!(rmf.packets.first().is_some_and(|p| p.body.is_none()));

    // A declared speaker table that does not fit is reported, not invented.
    let mut wide = header([0, 0, 0, 0], &[0x1c]);
    wide.extend_from_slice(&packet(0, &[], &[]));
    if let Some(count) = wide.get_mut(0x20..0x24) {
        count.copy_from_slice(&64u32.to_le_bytes());
    }
    let rmf = parse(&wide, &glyphs)?;
    let body = rmf
        .packets
        .first()
        .and_then(|packet| packet.body.as_ref())
        .ok_or_else(|| io::Error::other("expected a packet body"))?;
    assert_eq!((body.table_count, body.table_complete), (64, false));
    assert_eq!(body.command_stream_offset, 8 + 64 * 4);
    assert!(body.tokens.is_none());

    // A table count past the caller's budget fails instead of allocating.
    let limits = Limits {
        max_table_entries: 8,
        ..Limits::default()
    };
    assert!(Rmf::parse(&wide, Options::default(), limits, &glyphs).is_err());
    Ok(())
}

// ------------------------------------------------------------------ tokens --

#[test]
fn token_dispatch_follows_the_audit_rules() -> io::Result<()> {
    let glyphs = GlyphTable::empty();
    let stream = [
        0x06, 0x10, 0x34, 0x12, // Signal, one payload word
        0x0e, 0x24, 0x05, 0x00, 0x07, 0x00, // 0e -> 0x10 + 4 = Face / Expression
        0x0f, 0x20, 0x0a, 0x00, 0x02, 0x00, // 0f -> 0x20 + 0 = WaitTime / Wait
        0xff, 0xff, // no glyph identity: a raw word
        0x00, 0x00, // End
        0x5a, // odd tail byte
    ];
    let mut data = header([0, 0, 0, 0], &[0x1c]);
    data.extend_from_slice(&packet(0, &[], &stream));
    let rmf = parse(&data, &glyphs)?;
    let tokens = tokens_of(&rmf, 0);
    assert_eq!(tokens.len(), 6);

    let signal = record_at(&rmf, 0, 0).ok_or_else(|| io::Error::other("record 0"))?;
    assert_eq!(
        (
            signal.opcode,
            signal.subcode,
            signal.payload_words,
            signal.size
        ),
        (0x06, 0x10, 1, 4)
    );
    assert_eq!(signal.dispatch_index, Some(0x06));
    assert_eq!(signal.callback_name, Some("Signal"));
    assert_eq!(signal.text_name, Some("Opcode06"));

    let face = record_at(&rmf, 0, 1).ok_or_else(|| io::Error::other("record 1"))?;
    assert_eq!(face.dispatch_index, Some(0x14));
    assert_eq!(face.callback_name, Some("Face"));
    assert_eq!(face.text_name, Some("Expression"));
    assert_eq!(face.size, 6);

    let wait = record_at(&rmf, 0, 2).ok_or_else(|| io::Error::other("record 2"))?;
    assert_eq!(wait.dispatch_index, Some(0x20));
    assert_eq!(wait.callback_name, Some("WaitTime"));
    assert_eq!(wait.text_name, Some("Wait"));

    assert!(matches!(tokens.get(3), Some(Token::Word(word)) if word.word == 0xffff));
    let end = record_at(&rmf, 0, 4).ok_or_else(|| io::Error::other("record 4"))?;
    assert_eq!(
        (end.opcode, end.size, end.callback_name),
        (0, 2, Some("End"))
    );
    assert!(matches!(tokens.get(5), Some(Token::TrailingByte(tail)) if tail.size == 1));
    assert_eq!(rmf.reconstruct()?, data);
    Ok(())
}

#[test]
fn short_records_are_retained_with_their_declared_size() -> io::Result<()> {
    let glyphs = GlyphTable::empty();
    // `0f 25` declares 2 + 2 * (0x25 >> 4) = 6 bytes but only four are present.
    let mut data = header([0, 0, 0, 0], &[0x1c]);
    data.extend_from_slice(&packet(0, &[], &[0x0f, 0x25, 0x01, 0x00]));
    let rmf = parse(&data, &glyphs)?;
    let record = record_at(&rmf, 0, 0).ok_or_else(|| io::Error::other("record 0"))?;
    assert!(record.truncated);
    assert_eq!((record.size, record.declared_size), (4, 6));
    assert_eq!(record.raw, &[0x0f, 0x25, 0x01, 0x00][..]);
    // The walk stops at a truncated record rather than resyncing on rubbish.
    assert_eq!(tokens_of(&rmf, 0).len(), 1);
    assert_eq!(rmf.reconstruct()?, data);
    Ok(())
}

#[test]
fn sentence_payloads_recurse_into_tokens() -> io::Result<()> {
    let glyphs = rmf::english_glyph_table()?;
    // `0f 45` dispatches to 0x25 (Sentence) and declares four payload words, so
    // bytes 6.. are another token stream.
    let stream = [0x0f, 0x45, 0x00, 0x00, 0x02, 0x00, 0x75, 0x00, 0x8b, 0x00];
    let mut data = header([0, 0, 0, 0], &[0x1c]);
    data.extend_from_slice(&packet(0, &[], &stream));
    let rmf = parse(&data, &glyphs)?;
    let record = record_at(&rmf, 0, 0).ok_or_else(|| io::Error::other("record 0"))?;
    assert_eq!(record.dispatch_index, Some(0x25));
    assert_eq!(record.callback_name, Some("Sentence"));
    assert_eq!(record.size, 10);
    let nested = match record.callback_fields.get("payload_tokens") {
        Some(rmf::FieldValue::Tokens(tokens)) => tokens.len(),
        _ => 0,
    };
    assert_eq!(nested, 2);
    let text: String = tokens_of(&rmf, 0).iter().map(Token::text).collect();
    assert_eq!(text, "So");
    Ok(())
}

#[test]
fn the_glyph_table_is_consulted_before_the_record_rule() -> io::Result<()> {
    let english = rmf::english_glyph_table()?;
    let mut data = header([0, 0, 0, 0], &[0x1c]);
    // 0x0001 is the space glyph, and its low byte is below 0x10, so the engine's
    // own rule would read it as a Nop record instead.
    data.extend_from_slice(&packet(0, &[], &[0x01, 0x00, 0x00, 0x00]));
    let rmf = parse(&data, &english)?;
    match tokens_of(&rmf, 0).first() {
        Some(Token::Glyph(glyph)) => {
            assert_eq!(glyph.text, " ");
            assert!(glyph.shadows_record);
        }
        other => return Err(io::Error::other(format!("expected a glyph, got {other:?}"))),
    }
    // With no table the same bytes are a record, which is the engine's rule.
    let structural = parse(&data, &GlyphTable::empty())?;
    assert_eq!(
        record_at(&structural, 0, 0).map(|record| record.callback_name),
        Some(Some("Nop"))
    );
    Ok(())
}

#[test]
fn token_budgets_are_enforced() -> io::Result<()> {
    let glyphs = GlyphTable::empty();
    let mut data = header([0, 0, 0, 0], &[0x1c]);
    data.extend_from_slice(&packet(0, &[], &[0xff; 64]));
    let limits = Limits {
        max_tokens: 4,
        ..Limits::default()
    };
    assert!(Rmf::parse(&data, Options::default(), limits, &glyphs).is_err());
    Ok(())
}

#[test]
fn text_run_inspection_is_a_heuristic_over_both_alignments() -> io::Result<()> {
    let glyphs = rmf::english_glyph_table()?;
    // "Solieu" preceded by one byte, so only the odd alignment sees it.
    let mut data = vec![0x00];
    for word in [117u16, 139, 136, 133, 129, 145] {
        data.extend_from_slice(&word.to_le_bytes());
    }
    data.push(0xff);
    let runs = rmf::inspect_text_runs(&data, &glyphs, 3);
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs.first().map(|run| (run.offset, run.text.as_str())),
        Some((1, "Solieu"))
    );
    // The empty table recognises nothing, so inspection returns nothing.
    assert!(rmf::inspect_text_runs(&data, &GlyphTable::empty(), 3).is_empty());
    Ok(())
}

// -------------------------------------------------------------- real assets --

/// Map attachment slot 6, packet 0 contains the map name. Read disk map + 206, internal slot 6 and
/// compressed block 0 through the public VFS.
#[test]
fn map_slot_six_packet_zero_is_the_map_name() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE") else {
        println!("skipped: set LYCORIS_GAME_SOURCE to a game folder or ISO to run this");
        return Ok(());
    };
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    if build != lycoris_core::GameBuild::Usa && build != lycoris_core::GameBuild::Debug {
        println!("skipped: map names are English-table evidence; this source is {build:?}");
        return Ok(());
    }
    let glyphs = rmf::english_glyph_table()?;
    let mut vfs = lycoris_formats::vfs::Vfs::new(
        source.as_ref(),
        lycoris_formats::source::DEFAULT_READ_LIMIT as usize,
    );
    for (map, expected) in [
        (312u32, "Solieu Village"),
        (424, "Path of the Spider"),
        (754, "Jack's Place"),
        (506, "Toilet"),
    ] {
        let address = format!("{}/6~0", map + 206).parse()?;
        let bytes = vfs.read(&address)?;
        let rmf = parse(&bytes, &glyphs)?;
        let text: String = tokens_of(&rmf, 0).iter().map(Token::text).collect();
        assert_eq!(text, expected, "map {map} slot 6 packet 0");
        assert_eq!(rmf.reconstruct()?, bytes, "map {map} is not byte exact");
        assert!(
            rmf.diagnostics.is_empty(),
            "map {map}: {:?}",
            rmf.diagnostics
        );
    }
    source.validate_revision(&revision)?;
    Ok(())
}
