//! The item name table (disc file 24): names as text in the release's glyph
//! encoding, and back byte for byte.
use lycoris_core::GameBuild;
use lycoris_formats::{
    item_names::{
        ITEM_NAME_DISK, NameText, decode_name, encode_name, name_words, read_name, record_bytes,
        text_words, write_name,
    },
    message_text::GlyphCodec,
};
use std::io;

/// "Handmade Tunic II" as ReMiX's name table stores it for item 1
/// (`docs/remix/work/params/24-clean.bin`): letters from 0x63/0x7D, spaces as
/// word 1.
const TUNIC_II: [u16; 17] = [
    0x6a, 0x7d, 0x8a, 0x80, 0x89, 0x7d, 0x80, 0x81, 0x01, 0x76, 0x91, 0x8a, 0x85, 0x7f, 0x01, 0x6b,
    0x6b,
];

fn record(words: &[u16], bytes: usize) -> Vec<u8> {
    let mut out = vec![0u8; bytes];
    for (slot, word) in out.as_chunks_mut::<2>().0.iter_mut().zip(words) {
        *slot = word.to_le_bytes();
    }
    out
}

fn name(text: &str) -> NameText {
    NameText {
        name: text.to_owned(),
        tail: Vec::new(),
    }
}

fn error_text<T>(result: io::Result<T>) -> String {
    match result {
        Ok(_) => String::new(),
        Err(error) => error.to_string(),
    }
}

#[test]
fn usa_names_encode_to_the_release_glyph_words() -> io::Result<()> {
    let codec = GlyphCodec::english()?;
    assert_eq!(ITEM_NAME_DISK, 24);
    assert_eq!(
        (record_bytes(GameBuild::Usa), name_words(GameBuild::Usa)),
        (42, 21)
    );
    assert_eq!(
        (record_bytes(GameBuild::Japan), name_words(GameBuild::Japan)),
        (32, 16)
    );
    let encoded = encode_name(&name("Handmade Tunic II"), &codec, GameBuild::Usa)?;
    assert_eq!(encoded, record(&TUNIC_II, 42));
    assert_eq!(decode_name(&encoded, &codec), name("Handmade Tunic II"));
    // The Japanese release's records are 32 bytes, 16 words.
    assert_eq!(
        encode_name(&name("Handmade Tunic"), &codec, GameBuild::Japan)?,
        record(&TUNIC_II[..14], 32)
    );
    Ok(())
}

#[test]
fn every_record_reads_as_text_and_back() -> io::Result<()> {
    let codec = GlyphCodec::from_entries(
        "test",
        [
            (0x20, '{'),
            (0x21, '}'),
            (0x22, 'A'),
            (0x23, 'B'),
            (0xc022, 'A'),
        ],
    );
    let mut with_tail = record(&[0x22, 0x23], 42);
    with_tail[6] = 0xaa;
    with_tail[8] = 0xbb;
    let mut last_byte = vec![0u8; 42];
    last_byte[41] = 7;
    let mut last_tail = vec![0u8; 39];
    last_tail.push(7);
    let cases: Vec<(Vec<u8>, &str, Vec<u8>)> = vec![
        // Empty.
        (vec![0u8; 42], "", Vec::new()),
        // Braces, a space, a word with no character and a second word for A.
        (
            record(&[0x20, 0x22, 0x21, 0x01, 0x0003, 0xc022, 0x23], 42),
            "{{A}} {glyph:0003}{glyph:c022}B",
            Vec::new(),
        ),
        // Bytes after the terminator are the tail (trailing zeros left out).
        (with_tail, "AB", vec![0xaa, 0x00, 0xbb]),
        // A name that fills the record has no terminator.
        (record(&[0x22; 21], 42), "AAAAAAAAAAAAAAAAAAAAA", Vec::new()),
        // A tail right after an empty name.
        (last_byte, "", last_tail),
        // A space alone.
        (record(&[0x01], 42), " ", Vec::new()),
    ];
    for (bytes, text, tail) in cases {
        let decoded = decode_name(&bytes, &codec);
        assert_eq!(decoded.name, text);
        assert_eq!(decoded.tail, tail, "{text:?}");
        assert_eq!(
            encode_name(&decoded, &codec, GameBuild::Usa)?,
            bytes,
            "{text:?}"
        );
    }
    // A table: read one record, write another.
    let mut table = vec![0u8; 42 * 3];
    write_name(&mut table, 2, &name("BA"), &codec, GameBuild::Usa)?;
    assert_eq!(&table[84..88], &[0x23, 0, 0x22, 0]);
    assert_eq!(read_name(&table, 2, &codec, GameBuild::Usa)?, name("BA"));
    assert_eq!(read_name(&table, 0, &codec, GameBuild::Usa)?, name(""));
    assert!(read_name(&table, 3, &codec, GameBuild::Usa).is_err());
    assert!(write_name(&mut table, 3, &name("A"), &codec, GameBuild::Usa).is_err());
    Ok(())
}

#[test]
fn names_that_do_not_fit_or_encode_are_refused() -> io::Result<()> {
    let codec = GlyphCodec::english()?;
    let usa = GameBuild::Usa;
    // 22 glyphs on USA, 17 on the Japanese records.
    let long = encode_name(&name("ABCDEFGHIJKLMNOPQRSTUV"), &codec, usa);
    assert!(error_text(long).contains("at most 21"));
    assert!(encode_name(&name("ABCDEFGHIJKLMNOPQ"), &codec, GameBuild::Japan).is_err());
    assert!(encode_name(&name("ABCDEFGHIJKLMNOPQRSTU"), &codec, usa).is_ok());
    // A character the table has no glyph for.
    assert!(error_text(encode_name(&name("Snow \u{2603}"), &codec, usa)).contains('\u{2603}'));
    // Tags: only {glyph:XXXX}, never glyph 0, braces closed.
    for bad in [
        "{glyph:0000}",
        "{glyph:12345}",
        "{glyph:xyz}",
        "{color:ff}",
        "{glyph:12",
        "A}B",
    ] {
        assert!(text_words(bad, &codec).is_err(), "{bad}");
    }
    assert_eq!(text_words("{glyph:1}A", &codec)?, [0x0001, 0x63]);
    // A tail with no room after the name.
    let full = NameText {
        name: "ABCDEFGHIJKLMNOPQRSTU".to_owned(),
        tail: vec![1],
    };
    assert!(encode_name(&full, &codec, usa).is_err());
    let crowded = NameText {
        name: "AB".to_owned(),
        tail: vec![1; 37],
    };
    assert!(encode_name(&crowded, &codec, usa).is_err());
    let fits = NameText {
        name: "AB".to_owned(),
        tail: vec![1; 36],
    };
    assert!(encode_name(&fits, &codec, usa).is_ok());
    Ok(())
}
