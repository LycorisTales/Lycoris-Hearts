//! RMF1 container and token-stream reading.
//!
//! Synthetic fixtures cover the header, the packet offset table (missing,
//! duplicate, unsorted, out of range, overflowing counts), gap preservation
//! and the token dispatch rules.
use lycoris_formats::rmf::{self, GlyphTable, Limits, MISSING_PACKET, Options, Rmf, Token};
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
fn out_of_range_offsets_and_counts_fail_bounded() {
    let glyphs = GlyphTable::empty();
    // An offset past the payload is refused rather than silently clamped, which
    // is what the legacy Python slicing did.
    let past_end = header([0, 0, 0, 0], &[0x1000]);
    assert!(parse(&past_end, &glyphs).is_err());

    // A packet count whose table cannot fit is not refused: the engine reads
    // one slot per lookup, and the slots past the payload resolve no packet.
    let mut overflow = header([0, 0, 0, 0], &[]);
    if let Some(count) = overflow.get_mut(0x10..0x14) {
        count.copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    }
    assert!(parse(&overflow, &glyphs).is_ok_and(|rmf| {
        rmf.header.packet_count == 0xffff_ffff
            && rmf.packets.is_empty()
            && rmf.reads_past_payload.len() == 1
    }));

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
