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
fn malformed_headers_and_truncated_records_are_rejected() {
    let source = packet(&word_bytes(&[0x20]));
    let mut bad_speakers = source.clone();
    bad_speakers[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut truncated = source[..12].to_vec();
    truncated.extend_from_slice(&[3, 0x20, 0, 12]);
    for raw in [vec![0; 7], bad_speakers, truncated, source[..14].to_vec()] {
        assert!(Prompt::parse(&raw).is_err());
    }
}

/// `TextOut` only sizes its sprite buffers from `packet+0` (USA
/// 0x2B9A20..0x2B9A34); `PutText` draws the stream. A header that also
/// counts spaces, as edited text often does, parses, and an edit writes the
/// count of what it leaves.
#[test]
fn header_glyph_count_is_not_checked_against_the_stream() {
    let mut raw = packet(&word_bytes(&[0x20, 1, 0x21]));
    raw[..4].copy_from_slice(&3u32.to_le_bytes());
    let prompt = Prompt::parse(&raw).unwrap();
    assert_eq!((prompt.declared, prompt.glyphs), (3, 2));
    assert_eq!(prompt.words, [0x20, 1, 0x21]);
    let edited = prompt.edit(&[Edit::remove(1..2)]).unwrap();
    assert_eq!(u32::from_le_bytes(edited[..4].try_into().unwrap()), 2);
    // A count short of the stream parses too; adapt_prompts logs that one.
    raw[..4].copy_from_slice(&1u32.to_le_bytes());
    let short = Prompt::parse(&raw).unwrap();
    assert_eq!((short.declared, short.glyphs), (1, 2));
}
