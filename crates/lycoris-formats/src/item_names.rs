//! The item name table (parameter kind 6, disc file 24, one SLZ block): one
//! fixed-size record per item holding its name as glyph words, the words
//! message text uses ([`crate::message_text`]), ended by a zero word unless
//! the name fills the record.
//!
//! - USA (and debug) records are 42 bytes, 21 words; the Japanese release's
//!   are 32 bytes, 16 words. These are the engine's own copy limits
//!   (`lycoris-session-assets` `item_names::item_layout`).
//! - Word 1 is a space, as in message text. The words are font positions,
//!   not Shift-JIS: the release's [`GlyphCodec`] gives them characters (the
//!   reviewed English table for the USA disc, the font's own Shift-JIS
//!   tables for the Japanese one).
//!
//! A name as text: characters for glyphs, a space for word 1,
//! `{glyph:XXXX}` for any other word (one with no character, or not the
//! codec's canonical word for its character), and `{{` / `}}` for literal
//! braces. Bytes after the terminating word are kept apart as the name's
//! tail, so the text and the tail give the record back byte for byte.
use crate::message_text::GlyphCodec;
use lycoris_core::GameBuild;
use std::io;

/// The disc file holding the item name table (parameter kind 6).
pub const ITEM_NAME_DISK: u32 = crate::catalog::PARAMETER_BASE + 6;
/// The word a space is.
pub const SPACE_WORD: u16 = 1;

/// Bytes per name record on `build`.
pub const fn record_bytes(build: GameBuild) -> usize {
    match build {
        GameBuild::Japan => 32,
        GameBuild::Usa | GameBuild::Debug | GameBuild::Unknown => 42,
    }
}

/// The glyph words a name holds at most on `build` (with no terminator when
/// it has that many).
pub const fn name_words(build: GameBuild) -> usize {
    record_bytes(build) / 2
}

/// One name record as text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NameText {
    /// The name in the text form (see the module documentation).
    pub name: String,
    /// The bytes after the name's terminating word, trailing zeros left out;
    /// empty for a clean record.
    pub tail: Vec<u8>,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn push_word(out: &mut String, word: u16, codec: &GlyphCodec) {
    if word == SPACE_WORD {
        out.push(' ');
        return;
    }
    match codec.character(word) {
        Some(character) if codec.canonical_word(character) == Some(word) => match character {
            '{' => out.push_str("{{"),
            '}' => out.push_str("}}"),
            other => out.push(other),
        },
        _ => out.push_str(&format!("{{glyph:{word:04x}}}")),
    }
}

/// One name record (an even number of bytes) as text: the words up to the
/// first zero word, and the bytes after it.
pub fn decode_name(record: &[u8], codec: &GlyphCodec) -> NameText {
    let mut name = String::new();
    let mut tail_start = record.len() - record.len() % 2;
    for (index, pair) in record.as_chunks::<2>().0.iter().enumerate() {
        let word = u16::from_le_bytes(*pair);
        if word == 0 {
            tail_start = (index + 1) * 2;
            break;
        }
        push_word(&mut name, word, codec);
    }
    let tail = record.get(tail_start..).unwrap_or_default();
    let used = tail
        .iter()
        .rposition(|&byte| byte != 0)
        .map_or(0, |last| last + 1);
    NameText {
        name,
        tail: tail[..used].to_vec(),
    }
}

/// The glyph words of a name in the text form. Fails on a character the
/// codec has no glyph for, a tag other than `{glyph:XXXX}`, a lone brace and
/// glyph 0 (it ends a name).
pub fn text_words(text: &str, codec: &GlyphCodec) -> io::Result<Vec<u16>> {
    let glyph = |character: char| {
        codec.word(character).ok_or_else(|| {
            invalid(format!(
                "`{character}` has no glyph in the {} character table; write the glyph as \
                 {{glyph:XXXX}}",
                codec.name()
            ))
        })
    };
    let mut words = Vec::new();
    let mut rest = text;
    while let Some(character) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("{{") {
            words.push(glyph('{')?);
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix("}}") {
            words.push(glyph('}')?);
            rest = after;
            continue;
        }
        if let Some(after) = rest.strip_prefix('{') {
            let (tag, after) = after.split_once('}').ok_or_else(|| {
                invalid("a `{` with no closing `}`; write a literal brace as `{{`")
            })?;
            let hex = tag.strip_prefix("glyph:").ok_or_else(|| {
                invalid(format!(
                    "`{{{tag}}}` is not a name tag; names take only {{glyph:XXXX}}"
                ))
            })?;
            let word = Some(hex)
                .filter(|hex| (1..=4).contains(&hex.len()))
                .filter(|hex| hex.chars().all(|digit| digit.is_ascii_hexdigit()))
                .and_then(|hex| u16::from_str_radix(hex, 16).ok())
                .ok_or_else(|| {
                    invalid(format!("`{{{tag}}}`: a glyph is one to four hex digits"))
                })?;
            if word == 0 {
                return Err(invalid(
                    "{glyph:0000} cannot stand in a name; a zero word ends it",
                ));
            }
            words.push(word);
            rest = after;
            continue;
        }
        if character == '}' {
            return Err(invalid(
                "a `}` with no opening `{`; write a literal brace as `}}`",
            ));
        }
        words.push(if character == ' ' {
            SPACE_WORD
        } else {
            glyph(character)?
        });
        rest = &rest[character.len_utf8()..];
    }
    Ok(words)
}

/// One name record for `build`: the name's words, a zero word when there is
/// room, the tail, and zeros to the record's end. Fails when the name has
/// more words than the release's records hold, or the tail does not fit
/// after the terminator.
pub fn encode_name(name: &NameText, codec: &GlyphCodec, build: GameBuild) -> io::Result<Vec<u8>> {
    let bytes = record_bytes(build);
    let limit = name_words(build);
    let words = text_words(&name.name, codec)?;
    if words.len() > limit {
        return Err(invalid(format!(
            "`{}` is {} glyphs; an item name holds at most {limit} on this release",
            name.name,
            words.len()
        )));
    }
    let mut out = vec![0u8; bytes];
    for (slot, word) in out.as_chunks_mut::<2>().0.iter_mut().zip(&words) {
        *slot = word.to_le_bytes();
    }
    if !name.tail.is_empty() {
        let start = (words.len() + 1) * 2;
        let end = start + name.tail.len();
        if words.len() >= limit || end > bytes {
            return Err(invalid(format!(
                "`{}` and its {}-byte tail do not fit a {bytes}-byte name record",
                name.name,
                name.tail.len()
            )));
        }
        out[start..end].copy_from_slice(&name.tail);
    }
    Ok(out)
}

/// The byte range of item `item`'s record in a decoded name table.
fn record_range(table: &[u8], item: u32, build: GameBuild) -> io::Result<std::ops::Range<usize>> {
    let bytes = record_bytes(build);
    usize::try_from(item)
        .ok()
        .and_then(|item| item.checked_mul(bytes))
        .filter(|start| start + bytes <= table.len())
        .map(|start| start..start + bytes)
        .ok_or_else(|| {
            invalid(format!(
                "item {item} is outside the item name table ({} names)",
                table.len() / bytes
            ))
        })
}

/// Item `item`'s name in the decoded name table `table`.
pub fn read_name(
    table: &[u8],
    item: u32,
    codec: &GlyphCodec,
    build: GameBuild,
) -> io::Result<NameText> {
    let range = record_range(table, item, build)?;
    Ok(decode_name(&table[range], codec))
}

/// Replace item `item`'s name record in the decoded name table `table`.
pub fn write_name(
    table: &mut [u8],
    item: u32,
    name: &NameText,
    codec: &GlyphCodec,
    build: GameBuild,
) -> io::Result<()> {
    let range = record_range(table, item, build)?;
    let record = encode_name(name, codec, build)?;
    table[range].copy_from_slice(&record);
    Ok(())
}
