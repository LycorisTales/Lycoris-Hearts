//! Source-packet edits for filesystem Save/Load prompts.
//!
//! Retained text uses its original glyph words, including message-local tiles.
//! Typography controls remain in order so those glyphs keep their source style.
use crate::live_message::MAX_TOKENS;
use lycoris_core::GameBuild;
use lycoris_engine::message::tokens::{Token, walk_tokens};
use lycoris_formats::font::Font;
use std::{collections::BTreeMap, io, ops::Range};

const PROMPTS: [u16; 7] = [1, 5, 7, 10, 13, 17, 18];

pub(crate) fn adapt_prompts(menu: &[u8], font: &Font) -> io::Result<BTreeMap<u16, Vec<u8>>> {
    PROMPTS
        .into_iter()
        .map(|id| {
            let asset = lycoris_session_assets::message_asset_from_rmf(menu, id, font.build())?
                .ok_or_else(|| invalid("Save/Load source prompt absent"))?;
            let prompt = Prompt::parse(&asset.packet)?;
            let edits = match font.build() {
                GameBuild::Usa => {
                    english_edits(&prompt, id, |code| font.glyph_for_shift_jis(code))?
                }
                GameBuild::Japan => {
                    japanese_edits(&prompt, id, |code| font.glyph_for_shift_jis(code))?
                }
                _ => return Err(invalid("Save/Load prompt layout unsupported")),
            };
            Ok((id, prompt.edit(&edits)?))
        })
        .collect()
}

struct Prompt<'a> {
    raw: &'a [u8],
    start: usize,
    end: usize,
    tokens: Vec<Token<'a>>,
    /// Glyphs, spaces, and line breaks only; formatting records have no index.
    words: Vec<u16>,
}

struct Edit {
    range: Range<usize>,
    words: Vec<u16>,
}

impl Edit {
    fn remove(range: Range<usize>) -> Self {
        Self {
            range,
            words: Vec::new(),
        }
    }
}

impl<'a> Prompt<'a> {
    fn parse(raw: &'a [u8]) -> io::Result<Self> {
        let header = raw
            .get(..8)
            .ok_or_else(|| invalid("Save/Load prompt header short"))?;
        let speakers = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        let start = speakers
            .checked_mul(4)
            .and_then(|n| n.checked_add(8))
            .filter(|&n| n <= raw.len())
            .ok_or_else(|| invalid("Save/Load prompt speaker table invalid"))?;
        let tokens = walk_tokens(&raw[start..], start, MAX_TOKENS)?;
        let mut words = Vec::new();
        let mut end = None;
        for token in &tokens {
            if token.truncated() {
                return Err(invalid("Save/Load prompt record truncated"));
            }
            if token.is_end() {
                if token.raw != [0, 0] {
                    return Err(invalid("Save/Load prompt terminator invalid"));
                }
                end = Some(token.offset);
                break;
            }
            if let Some(word) = visible_word(token) {
                words.push(word);
            } else if !matches!(
                (token.opcode(), token.subcode(), token.raw.len()),
                (Some(2 | 3), Some(0x20 | 0x21), 6) | (Some(5), Some(0..=2), 2)
            ) {
                // Positioning, ruby, branches, and selections need their own
                // layout/offset handling before their text can be edited.
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Save/Load prompt has unsupported native controls",
                ));
            }
        }
        let end = end.ok_or_else(|| invalid("Save/Load prompt lacks native End"))?;
        let count = words.iter().filter(|&&word| is_glyph(word)).count();
        if u32::from_le_bytes(header[..4].try_into().unwrap()) as usize != count {
            return Err(invalid(
                "Save/Load prompt glyph count disagrees with stream",
            ));
        }
        Ok(Self {
            raw,
            start,
            end,
            tokens,
            words,
        })
    }

    fn lines(&self, expected: usize) -> io::Result<Vec<Range<usize>>> {
        let mut result = Vec::new();
        let mut start = 0;
        for (index, &word) in self.words.iter().enumerate() {
            if word == 10 {
                result.push(start..index);
                start = index + 1;
            }
        }
        result.push(start..self.words.len());
        if result.len() != expected || result.iter().any(Range::is_empty) {
            return Err(invalid("Save/Load prompt line layout changed"));
        }
        Ok(result)
    }

    fn unique(&self, words: &[u16]) -> io::Result<Range<usize>> {
        if words.is_empty() {
            return Err(invalid("Save/Load prompt anchor empty"));
        }
        let mut matches = self
            .words
            .windows(words.len())
            .enumerate()
            .filter_map(|(at, window)| (window == words).then_some(at));
        let start = matches
            .next()
            .ok_or_else(|| invalid("Save/Load prompt anchor absent"))?;
        if matches.next().is_some() {
            return Err(invalid("Save/Load prompt anchor ambiguous"));
        }
        Ok(start..start + words.len())
    }

    fn edit(&self, edits: &[Edit]) -> io::Result<Vec<u8>> {
        let mut previous = 0;
        for edit in edits {
            if edit.range.start < previous
                || edit.range.start >= edit.range.end
                || edit.range.end > self.words.len()
                || edit
                    .words
                    .iter()
                    .any(|&word| !is_glyph(word) && !matches!(word, 1 | 10))
            {
                return Err(invalid(
                    "Save/Load prompt edit range or replacement invalid",
                ));
            }
            previous = edit.range.end;
        }
        let mut result = self.raw[..self.start].to_vec();
        let mut index = 0;
        let mut next_edit = 0;
        let mut glyphs = 0u32;
        for token in &self.tokens {
            if token.is_end() {
                break;
            }
            let Some(word) = visible_word(token) else {
                result.extend_from_slice(token.raw);
                continue;
            };
            let edit = edits.get(next_edit);
            if let Some(edit) = edit.filter(|edit| edit.range.start == index) {
                for &replacement in &edit.words {
                    result.extend_from_slice(&replacement.to_le_bytes());
                    glyphs += u32::from(is_glyph(replacement));
                }
            }
            if !edit.is_some_and(|edit| edit.range.contains(&index)) {
                result.extend_from_slice(token.raw);
                glyphs += u32::from(is_glyph(word));
            }
            index += 1;
            if edit.is_some_and(|edit| edit.range.end == index) {
                next_edit += 1;
            }
        }
        result[..4].copy_from_slice(&glyphs.to_le_bytes());
        result.extend_from_slice(&self.raw[self.end..]);
        Ok(result)
    }
}

fn visible_word(token: &Token<'_>) -> Option<u16> {
    token.glyph().or_else(|| match token.raw {
        [1, 0] => Some(1),
        [10, 0] => Some(10),
        _ => None,
    })
}

fn is_glyph(word: u16) -> bool {
    word & 0xff >= 0x10
}

fn english_edits(
    prompt: &Prompt<'_>,
    id: u16,
    mut glyph: impl FnMut(u16) -> Option<u16>,
) -> io::Result<Vec<Edit>> {
    let mut anchor = |text: &str| prompt.unique(&ascii_words(text, &mut glyph)?);
    let end = prompt.words.len();
    match id {
        1 | 7 | 13 => {
            prompt.lines(3)?;
            let stop = anchor(". ")?.start + 1;
            Ok(vec![Edit::remove(stop..end)])
        }
        5 => {
            prompt.lines(2)?;
            let start = anchor(" on ")?.start;
            let stop = anchor("?")?.start;
            if stop + 1 != end {
                return Err(invalid("Save/Load question suffix changed"));
            }
            Ok(vec![Edit::remove(start..stop)])
        }
        10 => {
            prompt.lines(3)?;
            let start = anchor(" on ")?.start;
            let stop = anchor(" to save data.")?.start;
            Ok(vec![Edit::remove(start..stop)])
        }
        17 | 18 => {
            prompt.lines(3)?;
            let prefix = anchor("No ")?;
            let retained = anchor(" save data present")?;
            let hardware = anchor(" on ")?;
            let period = anchor(".")?;
            if prefix.start != 0 || retained.end != hardware.start || period.end != end {
                return Err(invalid("Save/Load missing-data sentence changed"));
            }
            Ok(vec![
                Edit {
                    range: prefix.end..retained.start,
                    words: ascii_words("Lycoris Tales", &mut glyph)?,
                },
                Edit::remove(retained.end..period.start),
            ])
        }
        _ => Err(invalid("Save/Load prompt has no text adaptation")),
    }
}

fn japanese_edits(
    prompt: &Prompt<'_>,
    id: u16,
    mut glyph: impl FnMut(u16) -> Option<u16>,
) -> io::Result<Vec<Edit>> {
    let end = prompt.words.len();
    let mut require = |at: usize, code: u16| -> io::Result<()> {
        if glyph(code).is_some_and(|word| prompt.words.get(at) == Some(&word)) {
            Ok(())
        } else {
            Err(invalid("Save/Load prompt grammatical anchor changed"))
        }
    };
    match id {
        1 | 7 | 13 => {
            let lines = prompt.lines(3)?;
            require(lines[0].end - 1, 0x4281)?; // Native full stop.
            Ok(vec![Edit::remove(lines[0].end..end)])
        }
        5 => {
            let lines = prompt.lines(2)?;
            require(lines[1].start, 0xc982)?; // Remove the card's locative particle.
            require(end - 1, 0x4881)?;
            Ok(vec![Edit::remove(0..lines[1].start + 1)])
        }
        10 => {
            let lines = prompt.lines(3)?;
            require(lines[1].start, 0xcc82)?; // Remove the card's possessive particle.
            let period =
                glyph(0x4281).ok_or_else(|| invalid("Save/Load source punctuation absent"))?;
            let stop = lines[1]
                .clone()
                .find(|&at| prompt.words[at] == period)
                .ok_or_else(|| invalid("Save/Load free-space sentence absent"))?
                + 1;
            Ok(vec![
                Edit::remove(0..lines[1].start + 1),
                Edit::remove(stop..end),
            ])
        }
        17 | 18 => {
            let lines = prompt.lines(3)?;
            require(lines[2].start, 0xc982)?;
            require(lines[2].start + 1, 0xcd82)?;
            require(end - 1, 0x4281)?;
            Ok(vec![Edit::remove(0..lines[2].start + 2)])
        }
        _ => Err(invalid("Save/Load prompt has no text adaptation")),
    }
}

fn ascii_words(text: &str, mut glyph: impl FnMut(u16) -> Option<u16>) -> io::Result<Vec<u16>> {
    text.bytes()
        .map(|byte| {
            if byte == b' ' {
                return Ok(1);
            }
            let code = match byte {
                b'A'..=b'Z' => 0x6082 + u16::from(byte - b'A') * 0x100,
                b'a'..=b'z' => 0x8182 + u16::from(byte - b'a') * 0x100,
                b'.' => 0x4481,
                b'?' => 0x4881,
                _ => return Err(invalid("Save/Load replacement character unsupported")),
            };
            glyph(code).ok_or_else(|| invalid("Save/Load source glyph absent"))
        })
        .collect()
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
#[path = "../tests/unit/save_load_text/tests.rs"]
mod tests;
