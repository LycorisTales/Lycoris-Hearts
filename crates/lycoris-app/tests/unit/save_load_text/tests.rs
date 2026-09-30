use super::*;

fn packet(body: &[u8]) -> Vec<u8> {
    let glyphs = walk_tokens(body, 0, MAX_TOKENS)
        .unwrap()
        .iter()
        .filter(|token| token.glyph().is_some())
        .count() as u32;
    let mut raw = glyphs.to_le_bytes().to_vec();
    raw.extend_from_slice(&1u32.to_le_bytes());
    raw.extend_from_slice(&[7, 0, 2, 0]); // Synthetic speaker entry.
    raw.extend_from_slice(body);
    raw.extend_from_slice(&[0, 0, 0, 0, 0xa5, 0x5a]);
    raw
}

fn word_bytes(words: &[u16]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn formatting<'a>(prompt: &'a Prompt<'a>) -> Vec<&'a [u8]> {
    prompt
        .tokens
        .iter()
        .filter(|token| !token.is_end() && visible_word(token).is_none())
        .map(|token| token.raw)
        .collect()
}

#[test]
fn edits_preserve_speakers_local_glyphs_line_breaks_controls_and_end_tail() {
    let mut body = vec![3, 0x20, 0, 12, 0, 12];
    body.extend_from_slice(&word_bytes(&[0x20, 1, 0x8010, 10]));
    body.extend_from_slice(&[2, 0x20, 0x80, 0x70, 0x60, 0x50]);
    body.extend_from_slice(&word_bytes(&[0x21]));
    let raw = packet(&body);
    let source = Prompt::parse(&raw).unwrap();
    let edited = source
        .edit(&[
            Edit::remove(1..2),
            Edit {
                range: 4..5,
                words: vec![0x33, 1, 0x34],
            },
        ])
        .unwrap();
    let result = Prompt::parse(&edited).unwrap();
    assert_eq!(result.words, [0x20, 0x8010, 10, 0x33, 1, 0x34]);
    assert_eq!(&edited[4..result.start], &raw[4..source.start]);
    assert_eq!(formatting(&result), formatting(&source));
    assert_eq!(&edited[result.end..], &raw[source.end..]);
    assert_eq!(u32::from_le_bytes(edited[..4].try_into().unwrap()), 4);
}

#[test]
fn deleting_a_prefix_preserves_the_retained_glyphs_active_dimensions() {
    let mut body = vec![3, 0x20, 0, 8, 0, 12];
    body.extend_from_slice(&word_bytes(&[0x20, 10]));
    body.extend_from_slice(&[3, 0x20, 0, 12, 0, 12]);
    body.extend_from_slice(&word_bytes(&[0x8010, 0x21]));
    let raw = packet(&body);
    let source = Prompt::parse(&raw).unwrap();
    let edited = source.edit(&[Edit::remove(0..2)]).unwrap();
    let result = Prompt::parse(&edited).unwrap();
    assert_eq!(result.words, [0x8010, 0x21]);
    assert_eq!(formatting(&result), formatting(&source));
    let first_glyph = result
        .tokens
        .iter()
        .position(|token| token.glyph().is_some())
        .unwrap();
    assert_eq!(result.tokens[first_glyph - 1].raw, [3, 0x20, 0, 12, 0, 12]);
}

#[test]
fn invalid_ranges_and_control_replacements_are_rejected() {
    let raw = packet(&word_bytes(&[0x20, 0x21, 0x22]));
    let prompt = Prompt::parse(&raw).unwrap();
    for edits in [
        vec![Edit::remove(1..4)],
        vec![Edit::remove(1..1)],
        vec![Edit::remove(0..2), Edit::remove(1..3)],
        vec![Edit {
            range: 0..1,
            words: vec![0x2003],
        }],
    ] {
        assert!(prompt.edit(&edits).is_err());
    }
    assert_eq!(prompt.edit(&[]).unwrap(), raw);
}

#[test]
fn branch_position_and_ruby_controls_require_explicit_handling() {
    for body in [
        vec![0x0e, 0x10, 0, 0],
        vec![4, 0x20, 0, 0, 0, 0],
        vec![9, 0x10, 0, 0],
    ] {
        let raw = packet(&body);
        assert_eq!(
            Prompt::parse(&raw).err().unwrap().kind(),
            io::ErrorKind::Unsupported
        );
    }
}

#[test]
fn malformed_headers_counts_and_truncated_records_are_rejected() {
    let source = packet(&word_bytes(&[0x20]));
    let mut bad_count = source.clone();
    bad_count[..4].copy_from_slice(&2u32.to_le_bytes());
    let mut bad_speakers = source.clone();
    bad_speakers[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut truncated = source[..12].to_vec();
    truncated.extend_from_slice(&[3, 0x20, 0, 12]);
    for raw in [
        vec![0; 7],
        bad_count,
        bad_speakers,
        truncated,
        source[..14].to_vec(),
    ] {
        assert!(Prompt::parse(&raw).is_err());
    }
}

#[test]
fn english_rebranding_preserves_the_source_sentence_around_the_title() {
    let mut words = ascii_words("No Old Title save data present on dummy", Some).unwrap();
    words.push(10);
    words.extend(ascii_words("storage", Some).unwrap());
    words.push(10);
    words.extend(ascii_words("slot.", Some).unwrap());
    let raw = packet(&word_bytes(&words));
    let prompt = Prompt::parse(&raw).unwrap();
    let edits = english_edits(&prompt, 17, Some).unwrap();
    let edited = prompt.edit(&edits).unwrap();
    assert_eq!(
        Prompt::parse(&edited).unwrap().words,
        ascii_words("No Lycoris Tales save data present.", Some).unwrap()
    );
    assert!(english_edits(&prompt, 17, |_| None).is_err());
}

#[test]
fn japanese_edits_keep_source_local_words_without_reconstructing_them() {
    let lookup = |code| match code {
        0xc982 => Some(0x30), // Locative particle.
        0x4881 => Some(0x31), // Question mark.
        _ => None,
    };
    let mut body = vec![3, 0x20, 0, 8, 0, 12];
    body.extend(word_bytes(&[0x20, 0x21, 10]));
    body.extend_from_slice(&[3, 0x20, 0, 12, 0, 12]);
    body.extend(word_bytes(&[0x30, 0x23, 0x8010, 0x24, 0x31]));
    let raw = packet(&body);
    let prompt = Prompt::parse(&raw).unwrap();
    let edited = prompt
        .edit(&japanese_edits(&prompt, 5, lookup).unwrap())
        .unwrap();
    let result = Prompt::parse(&edited).unwrap();
    assert_eq!(result.words, [0x23, 0x8010, 0x24, 0x31]);
    assert_eq!(formatting(&result), formatting(&prompt));
    assert!(japanese_edits(&prompt, 5, |_| Some(0x70)).is_err());
}

#[test]
fn ambiguous_anchors_and_unexpected_line_layouts_are_rejected() {
    let raw = packet(&word_bytes(&[0x20, 1, 0x20, 10, 0x21]));
    let prompt = Prompt::parse(&raw).unwrap();
    assert!(prompt.unique(&[0x20]).is_err());
    assert!(prompt.unique(&[0x22]).is_err());
    assert!(prompt.lines(3).is_err());
}

fn source_prompts(variable: &str, expected: GameBuild) -> io::Result<()> {
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let path = std::env::var_os(variable)
        .ok_or_else(|| io::Error::other(format!("{variable} is required")))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    assert_eq!(
        lycoris_formats::build::identify(source.as_ref())?.build,
        expected
    );
    let font = Font::load(source.as_ref(), expected, &Default::default())?;
    let menu = lycoris_session_assets::item_window::read_message_data(source.as_ref(), 4)?;
    let adapted = adapt_prompts(&menu, &font)?;
    assert_eq!(adapted.len(), PROMPTS.len());
    for id in PROMPTS {
        let asset = lycoris_session_assets::message_asset_from_rmf(&menu, id, expected)?.unwrap();
        let original = Prompt::parse(&asset.packet)?;
        let result = Prompt::parse(&adapted[&id])?;
        assert_eq!(
            &result.raw[4..result.start],
            &original.raw[4..original.start],
            "prompt {id}"
        );
        assert_eq!(
            &result.raw[result.end..],
            &original.raw[original.end..],
            "prompt {id}"
        );
        assert_eq!(formatting(&result), formatting(&original), "prompt {id}");
        assert!(result.words.len() < original.words.len(), "prompt {id}");
        assert_eq!(result.lines(1)?.len(), 1, "prompt {id}");
        if expected == GameBuild::Japan || !matches!(id, 17 | 18) {
            // Every output word must come from the original in original order.
            let mut remaining = original.words.iter();
            for word in &result.words {
                assert!(
                    remaining.any(|source| source == word),
                    "prompt {id} added or reordered a glyph"
                );
            }
        }
        if expected == GameBuild::Japan && matches!(id, 1 | 5 | 10) {
            assert!(
                result
                    .words
                    .iter()
                    .any(|word| lycoris_formats::font::glyph_source(*word) == 2),
                "prompt {id} lost its local kanji"
            );
            assert!(asset.local_tiles.is_some());
        }
        if matches!(id, 1 | 7 | 13) {
            let stop = if expected == GameBuild::Japan {
                original.lines(3)?[0].end
            } else {
                original
                    .unique(&ascii_words(". ", |code| font.glyph_for_shift_jis(code))?)?
                    .start
                    + 1
            };
            assert_eq!(
                result.words,
                original.words[..stop],
                "prompt {id} changed the status sentence"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_USA_ISO pointing to source assets"]
fn english_source_prompts_preserve_native_text_and_formatting() -> io::Result<()> {
    source_prompts("LYCORIS_USA_ISO", GameBuild::Usa)
}

#[test]
#[ignore = "requires LYCORIS_JAPAN_ISO pointing to source assets"]
fn japanese_source_prompts_preserve_native_text_local_kanji_and_formatting() -> io::Result<()> {
    source_prompts("LYCORIS_JAPAN_ISO", GameBuild::Japan)
}
