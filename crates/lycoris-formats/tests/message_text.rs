//! The message packet text form and the glyph codecs, on synthetic packets.
use lycoris_formats::message_text::{
    GlyphCodec, MAX_CHOICE_OPTIONS, decode_packet, encode_packet, shift_jis_cells,
};
use std::io;

fn english() -> io::Result<GlyphCodec> {
    GlyphCodec::english()
}

/// `word_00`, the speaker table, then the stream, padded to four bytes.
fn packet(word_00: u32, speakers: &[(u16, u16)], stream: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&word_00.to_le_bytes());
    out.extend_from_slice(&(speakers.len() as u32).to_le_bytes());
    for &(character, variant) in speakers {
        out.extend_from_slice(&character.to_le_bytes());
        out.extend_from_slice(&variant.to_le_bytes());
    }
    out.extend_from_slice(stream);
    out.resize(out.len().next_multiple_of(4), 0);
    out
}

fn words(text: &str, codec: &GlyphCodec) -> Vec<u8> {
    let mut out = Vec::new();
    for character in text.chars() {
        let record = match character {
            ' ' => [0x01, 0x00],
            '\n' => [0x0a, 0x00],
            other => codec.word(other).unwrap_or(0).to_le_bytes(),
        };
        out.extend_from_slice(&record);
    }
    out
}

fn round_trip(bytes: &[u8], codec: &GlyphCodec) -> io::Result<String> {
    let text = decode_packet(bytes, codec)?;
    assert_eq!(encode_packet(&text, codec)?, bytes, "text: {text}");
    Ok(text)
}

#[test]
fn a_dialogue_page_reads_as_tags_and_text_and_counts_are_recomputed() -> io::Result<()> {
    let codec = english()?;
    let mut stream = vec![0x0f, 0x25, 0, 0, 11, 0];
    stream.extend_from_slice(&[0x0e, 0x20, 1, 0, 1, 0]);
    stream.extend_from_slice(&[0x02, 0x20, 0x6a, 0x69, 0x5f, 0x80]);
    stream.extend_from_slice(&[0x04, 0x20, 0x0e, 0xff, 0xa8, 0x00]);
    stream.extend_from_slice(&words("Hi there\n{ok}", &codec));
    stream.extend_from_slice(&[0x0f, 0x20, 0x78, 0, 3, 0, 0, 0]);
    let bytes = packet(11, &[(280, 0), (12, 1)], &stream);
    let text = round_trip(&bytes, &codec)?;
    assert_eq!(
        text,
        "{speakers:280.0,12.1}{page}{speaker:1,1}{color:6a695f80}{pos:-242,168}\
         Hi there\n{{ok}}{wait:120,3}"
    );
    // The counts are not in the text: they come from the glyphs.
    let shorter = text.replace("there", "you");
    let encoded = encode_packet(&shorter, &codec)?;
    assert_eq!(u32::from_le_bytes(encoded[0..4].try_into().unwrap()), 9);
    assert_eq!(&encoded[16..22], &[0x0f, 0x25, 0, 0, 9, 0]);
    Ok(())
}

#[test]
fn option_glyphs_count_in_the_packet_and_their_page() -> io::Result<()> {
    let codec = english()?;
    let mut stream = vec![0x0f, 0x25, 0, 0, 0, 0];
    stream.extend_from_slice(&[0x0f, 0x24, 0, 0, 0x82, 0]);
    stream.extend_from_slice(&words("Yes", &codec));
    stream.extend_from_slice(&[0, 0]);
    stream.extend_from_slice(&words("No way", &codec));
    stream.extend_from_slice(&[0, 0, 0, 0]);
    let text = "{speakers}{page}{choice:cancel}{option}Yes{option}No way{/choice}";
    let encoded = encode_packet(text, &codec)?;
    let mut expected = packet(8, &[], &stream);
    expected[12] = 8; // the page's count
    assert_eq!(encoded, expected);
    assert_eq!(round_trip(&encoded, &codec)?, text);
    Ok(())
}

#[test]
fn dead_bytes_after_an_end_record_and_extra_padding_stay_exact() -> io::Result<()> {
    let codec = english()?;
    // One page, an end record, a dead page, the real end, then four zero
    // bytes more than the padding needs. The first word counts both pages.
    let mut stream = vec![0x0f, 0x25, 0, 0, 2, 0];
    stream.extend_from_slice(&words("Ab", &codec));
    stream.extend_from_slice(&[0, 0, 0x0f, 0x25, 0, 0, 3, 0]);
    stream.extend_from_slice(&words("Cde", &codec));
    stream.extend_from_slice(&[0, 0]);
    let mut bytes = packet(5, &[], &stream);
    bytes.extend_from_slice(&[0; 4]);
    let text = round_trip(&bytes, &codec)?;
    // The real end and two zero pairs of the extra padding are explicit;
    // the last pair is the implicit end.
    assert_eq!(text, "{speakers}{page}Ab{end}{page}Cde{end}{end}");
    Ok(())
}

#[test]
fn counts_that_break_the_rule_and_unknown_records_are_kept_explicitly() -> io::Result<()> {
    let codec = english()?;
    let mut stream = vec![0x0f, 0x25, 2, 0, 7, 0];
    stream.extend_from_slice(&[0x0b, 0x10, 0x34, 0x12]);
    stream.extend_from_slice(&[0x10, 0x80]);
    stream.extend_from_slice(&words("A", &codec));
    stream.extend_from_slice(&[0, 0]);
    let bytes = packet(40, &[(1, 0)], &stream);
    let text = round_trip(&bytes, &codec)?;
    assert_eq!(
        text,
        "{speakers:1.0}{count:40}{page:2,count=7}{raw:0b103412}{glyph:8010}A"
    );
    Ok(())
}

#[test]
fn packets_that_do_not_close_cleanly_fall_back_to_tail_or_whole_bytes() -> io::Result<()> {
    let codec = english()?;
    // A record cut short by the packet end.
    let mut stream = words("A", &codec);
    stream.extend_from_slice(&[0x0f, 0x28]);
    let bytes = packet(1, &[], &stream);
    let text = round_trip(&bytes, &codec)?;
    assert_eq!(text, "{speakers}A{tail:0f28}");
    // A speaker word whose stream lies past the packet.
    let mut bytes = vec![0, 0, 0, 0, 0x04, 0x20, 0x8a, 0xff];
    bytes.extend_from_slice(&[0x13, 0x00, 0, 0]);
    let text = round_trip(&bytes, &codec)?;
    assert_eq!(text, "{packet:000000000420 8aff13000000}".replace(' ', ""));
    Ok(())
}

#[test]
fn every_named_record_tag_encodes_to_its_record() -> io::Result<()> {
    let codec = english()?;
    let cases: [(&str, &[u8]); 16] = [
        ("{color:01020304}", &[0x02, 0x20, 1, 2, 3, 4]),
        ("{shadow:00000000}", &[0x02, 0x21, 0, 0, 0, 0]),
        ("{size:2867,5734}", &[0x03, 0x20, 0x33, 0x0b, 0x66, 0x16]),
        ("{scale:2048,4096}", &[0x03, 0x21, 0x00, 0x08, 0x00, 0x10]),
        ("{pos:-1,2}", &[0x04, 0x20, 0xff, 0xff, 2, 0]),
        ("{move:0,-20}", &[0x04, 0x21, 0, 0, 0xec, 0xff]),
        ("{font:1}", &[0x05, 0x01]),
        ("{signal:10}", &[0x06, 0x10, 10, 0]),
        ("{speed:3}", &[0x07, 0x10, 0, 3]),
        ("{ruby:0xbc}", &[0x09, 0x10, 0xbc, 0]),
        ("{/ruby:0xbc}", &[0x09, 0x11, 0xbc, 0]),
        ("{plate:1,1,96,0}", &[0x0e, 0x4e, 1, 0, 1, 0, 96, 0, 0, 0]),
        ("{voice:31,6}", &[0x0f, 0x28, 31, 0, 6, 0]),
        ("{wait:-1,3}", &[0x0f, 0x20, 0xff, 0xff, 3, 0]),
        ("{no-skip:1}", &[0x0f, 0x13, 1, 0]),
        (
            "{select:0,2,-200,40,-200,100}",
            &[
                0x0f, 0x62, 0, 0, 2, 0, 0x38, 0xff, 40, 0, 0x38, 0xff, 100, 0,
            ],
        ),
    ];
    for (tag, record) in cases {
        let text = format!("{{speakers}}{tag}");
        let encoded = encode_packet(&text, &codec)?;
        assert_eq!(&encoded[8..8 + record.len()], record, "{tag}");
        assert_eq!(decode_packet(&encoded, &codec)?, text, "{tag}");
    }
    Ok(())
}

#[test]
fn malformed_text_is_refused_with_a_reason() -> io::Result<()> {
    let codec = english()?;
    for text in [
        "{speakers}lone } brace",
        "{speakers}{page",
        "{speakers}\u{4e00}\u{4e01}",
        "{speakers}{glyph:0001}",
        "{speakers}{raw:0f240000}",
        "{speakers}{raw:0f25}",
        "{speakers}{nonsense:1}",
        "{page}{speakers}",
        "{speakers}{choice}{option}A{end}B{/choice}",
        "{speakers}{choice}{option}A",
        "{speakers}{tail:00}A",
        "{speakers}{choice}{option}a{option}b{option}c{option}d{option}e{/choice}",
    ] {
        assert!(encode_packet(text, &codec).is_err(), "{text}");
    }
    assert_eq!(MAX_CHOICE_OPTIONS, 4);
    Ok(())
}

#[test]
fn the_english_codec_keeps_one_canonical_word_per_character() -> io::Result<()> {
    let codec = english()?;
    // ○ is both the font's symbol (74) and the circle button (0xC010).
    assert_eq!(codec.word('○'), Some(74));
    assert_eq!(codec.character(0xc010), Some('○'));
    let bytes = packet(2, &[], &[74, 0, 0x10, 0xc0, 0, 0]);
    assert_eq!(round_trip(&bytes, &codec)?, "{speakers}○{glyph:c010}");
    // Picture labels longer than one character stay tags.
    assert_eq!(codec.character(0xc014), None);
    // Words below 0x10 in the low byte are records, never characters.
    assert_eq!(codec.character(1), None);
    assert_eq!(codec.word(' '), None);
    Ok(())
}

#[test]
fn the_shift_jis_table_and_variants_name_the_japanese_cells() -> io::Result<()> {
    let cells = shift_jis_cells()?;
    assert_eq!(cells.get(&0x82a0), Some(&'あ'));
    assert_eq!(cells.get(&0x8341), Some(&'ア'));
    assert_eq!(cells.get(&0x8160), Some(&'～'));
    assert_eq!(cells.get(&0x889f), Some(&'亜'));
    assert_eq!(cells.get(&0x8140), Some(&'\u{3000}'));
    assert!(!cells.contains_key(&0x857f));
    // A codec built the way `from_font` builds one: half 0 index 0 is 、.
    let codec = GlyphCodec::from_entries(
        "test",
        [
            (0x0010, '、'),
            (0x0011, '～'),
            (0x4010, '今'),
            (0x0012, 'Ａ'),
        ],
    );
    assert_eq!(codec.word('〜'), Some(0x0011));
    assert_eq!(codec.word('A'), Some(0x0012));
    let encoded = encode_packet("{speakers}今、A\u{3000}〜", &codec)?;
    assert_eq!(
        &encoded[8..18],
        &[0x10, 0x40, 0x10, 0x00, 0x12, 0x00, 0x01, 0x00, 0x11, 0x00]
    );
    assert_eq!(decode_packet(&encoded, &codec)?, "{speakers}今、Ａ ～");
    Ok(())
}
