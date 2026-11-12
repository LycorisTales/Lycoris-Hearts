//! A lossless text form of one RMF1 message packet, and the glyph codecs that
//! give glyph words their characters for each release.
//!
//! [`decode_packet`] turns a packet's bytes into text and [`encode_packet`]
//! turns that text back into the same bytes. Characters stand for glyphs and
//! `{...}` tags for everything else:
//!
//! - `{speakers:280.0,12.1}` opens the text: the speaker table as
//!   `character.variant` pairs (`{speakers}` when empty).
//! - A space is the `01 00` record and a line break the `0A 00` record, the two
//!   the engine draws itself. `{{` and `}}` are literal braces.
//! - `{glyph:8012}` is a glyph word by hex: a word with no character (a
//!   file-local tile, a button icon) or not the codec's canonical word for its
//!   character.
//! - Named records: `{color:rrggbbaa}`, `{shadow:rrggbbaa}`, `{size:w,h}`,
//!   `{scale:w,h}`, `{pos:x,y}`, `{move:x,y}`, `{font:n}`, `{signal:n}`,
//!   `{speed:frames}`, `{ruby:mask}` / `{/ruby:mask}`, and the callback records
//!   by name with their halfwords: `{speaker:..}`, `{plate:..}`, `{face:..}`,
//!   `{wait:..}`, `{voice:..}`, `{name:..}`, `{jump:..}`, `{select:..}`, ...
//!   (see [`CALLBACK_NAMES`]).
//! - `{page}` / `{page:flags}` is a `0F 25` sentence. Its glyph count is not
//!   written: the encoder counts it, as it counts the packet's `+0x00` word.
//!   A shipped count that does not follow that rule is kept as
//!   `{page:flags,count=N}` or `{count:N}`.
//! - `{choice}` (with `cancel`, `time=N`, `byte5=N` or `record=HEX`), then
//!   `{option}` before each option string and `{/choice}` after the last.
//! - `{end}` is an end record inside the stream (bytes after it are dead but
//!   kept). The final `00 00` and the zero padding to four bytes are implicit.
//! - `{raw:HEX}` is any other record verbatim, `{tail:HEX}` bytes after the
//!   last token of a packet that does not close cleanly, and `{packet:HEX}`
//!   a whole packet whose header the text form cannot describe.
//!
//! The counting rule, checked over every shipped USA and Japanese packet: the
//! `+0x00` word is the number of glyph words in the packet (option strings and
//! words after an inner end record included; spaces and line breaks are
//! records, not glyphs), and each sentence's `+0x04` the glyph words from it
//! to the next sentence record.
use crate::{
    font::{self, Font},
    rmf::{self, GlyphTable},
    source::AssetSource,
};
use lycoris_core::GameBuild;
use std::{collections::BTreeMap, io};

/// Windows code page 932 double-byte cells to Unicode, used to name the
/// Shift-JIS codes in a font's members 10 and 11. Standard encoding data, not
/// game data.
pub const SHIFT_JIS_TABLE: &str = include_str!("../data/shift-jis-cp932.txt");

/// Options the engine reads after a `0F x4` selection record
/// (`lycoris-engine` `balloon::MAX_OPTIONS`).
pub const MAX_CHOICE_OPTIONS: usize = 4;

/// Tag names of the `0E`/`0F` callback records, by opcode and the low nibble
/// of the subcode (`ms_pCommandFuncTable`). The high nibble is the number of
/// halfword arguments the tag carries.
pub const CALLBACK_NAMES: [(u8, u8, &str); 20] = [
    (0x0e, 0x0, "speaker"),
    (0x0e, 0x1, "bustup"),
    (0x0e, 0x2, "bustup-turn"),
    (0x0e, 0x3, "bustup-move"),
    (0x0e, 0x4, "face"),
    (0x0e, 0x5, "speak"),
    (0x0e, 0x6, "speak-cycle"),
    (0x0e, 0x7, "emotion"),
    (0x0e, 0xa, "eyes"),
    (0x0e, 0xc, "eye-number"),
    (0x0e, 0xd, "bustup-release"),
    (0x0e, 0xe, "plate"),
    (0x0f, 0x0, "wait"),
    (0x0f, 0x2, "select"),
    (0x0f, 0x3, "no-skip"),
    (0x0f, 0x6, "name"),
    (0x0f, 0x7, "jump"),
    (0x0f, 0x8, "voice"),
    // `0F x4` and `0F x5` have their own tags; these two entries only reserve
    // the names.
    (0x0f, 0x4, "choice"),
    (0x0f, 0x5, "page"),
];

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

// ------------------------------------------------------------------ codec --

/// Characters for glyph words, for one release's font.
///
/// Where several words show the same character, the first in font order
/// (source 0, then 1, then 3, then 2; lowest word first) is the canonical one
/// that ordinary text encodes to; the others decode as `{glyph:XXXX}`.
#[derive(Debug, Clone, Default)]
pub struct GlyphCodec {
    name: String,
    to_char: BTreeMap<u16, char>,
    to_word: BTreeMap<char, u16>,
}

/// Unicode characters that name the same Shift-JIS cell in the JIS and the
/// Microsoft mappings, accepted either way on encode.
const VARIANTS: [(char, char); 7] = [
    ('\u{301C}', '\u{FF5E}'),
    ('\u{2016}', '\u{2225}'),
    ('\u{2212}', '\u{FF0D}'),
    ('\u{00A2}', '\u{FFE0}'),
    ('\u{00A3}', '\u{FFE1}'),
    ('\u{00AC}', '\u{FFE2}'),
    ('\u{2014}', '\u{2015}'),
];

fn source_rank(word: u16) -> u8 {
    match rmf::glyph_source(word) {
        0 => 0,
        1 => 1,
        3 => 2,
        _ => 3,
    }
}

impl GlyphCodec {
    /// No characters at all: every glyph decodes as `{glyph:XXXX}`.
    pub fn structural() -> Self {
        Self {
            name: "structural".into(),
            ..Self::default()
        }
    }

    /// Build from `(word, character)` pairs in any order. Words whose low byte
    /// is below 0x10 (the engine reads those as records) and characters that
    /// the text form uses for records (space, control characters) are left
    /// out.
    pub fn from_entries(
        name: impl Into<String>,
        entries: impl IntoIterator<Item = (u16, char)>,
    ) -> Self {
        let mut entries: Vec<(u16, char)> = entries
            .into_iter()
            .filter(|&(word, character)| {
                (word & 0xff) >= u16::from(rmf::RECORD_LOW_BYTE_MAX)
                    && !character.is_control()
                    && character != ' '
                    && character != '\u{FFFD}'
            })
            .collect();
        entries.sort_by_key(|&(word, _)| (source_rank(word), word));
        let mut codec = Self {
            name: name.into(),
            ..Self::default()
        };
        for (word, character) in entries {
            codec.to_char.entry(word).or_insert(character);
            codec.to_word.entry(character).or_insert(word);
        }
        codec
    }

    /// From a [`GlyphTable`]; entries longer than one character (picture
    /// labels such as `[R1]`) stay tags.
    pub fn from_glyph_table(name: impl Into<String>, table: &GlyphTable) -> Self {
        let entries = (0..=u16::MAX).filter_map(|word| {
            let text = table.get(word)?;
            let mut characters = text.chars();
            let character = characters.next()?;
            characters.next().is_none().then_some((word, character))
        });
        Self::from_entries(name, entries)
    }

    /// The reviewed English table (USA release and ReMiX).
    pub fn english() -> io::Result<Self> {
        Ok(Self::from_glyph_table(
            "english",
            &rmf::english_glyph_table()?,
        ))
    }

    /// From a font's own Shift-JIS code tables (members 10 and 11): every
    /// source-0/1 glyph whose stored code is a defined Shift-JIS cell. This is
    /// the Japanese release's character table; for the English font it gives
    /// the Japanese codes the repainted Latin tiles still carry, so use
    /// [`Self::english`] there.
    pub fn from_font(font: &Font) -> io::Result<Self> {
        let cells = shift_jis_cells()?;
        let mut entries = Vec::new();
        for half in 0..2u8 {
            let Some(table) = font.sjis_table(half) else {
                continue;
            };
            for (index, &stored) in table.iter().enumerate() {
                let [lead, trail] = font::shift_jis_pair(stored);
                let Some(&character) = cells.get(&u16::from_be_bytes([lead, trail])) else {
                    continue;
                };
                let low = index % font::GLYPHS_PER_FONT_PAGE + 0x10;
                let high = index / font::GLYPHS_PER_FONT_PAGE;
                let (Ok(low), Ok(high)) = (u16::try_from(low), u16::try_from(high)) else {
                    continue;
                };
                if high > 0x3f {
                    continue;
                }
                entries.push(((u16::from(half) << 14) | (high << 8) | low, character));
            }
        }
        Ok(Self::from_entries(
            format!("font shift-jis tables ({:?})", font.build()),
            entries,
        ))
    }

    /// The codec for the release `build` names: the English table for the USA
    /// and debug builds, the disc font's own tables (disc file 26) for the
    /// Japanese one.
    pub fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        match build {
            GameBuild::Japan => Self::from_font(&Font::load(
                source,
                GameBuild::Japan,
                &font::Limits::default(),
            )?),
            GameBuild::Usa | GameBuild::Debug | GameBuild::Unknown => Self::english(),
        }
    }

    /// Which table the codec came from, for error messages.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Number of glyph words with a character.
    pub fn len(&self) -> usize {
        self.to_char.len()
    }
    /// True for [`Self::structural`].
    pub fn is_empty(&self) -> bool {
        self.to_char.is_empty()
    }
    /// The character `word` shows, canonical or not.
    pub fn character(&self, word: u16) -> Option<char> {
        self.to_char.get(&word).copied()
    }
    /// The canonical word for `character` exactly, with no alias.
    pub fn canonical_word(&self, character: char) -> Option<u16> {
        self.to_word.get(&character).copied()
    }
    /// The word ordinary text encodes `character` to: the canonical word, or
    /// failing that the word for its fullwidth/ASCII counterpart or its
    /// JIS/Microsoft mapping variant.
    pub fn word(&self, character: char) -> Option<u16> {
        if let Some(word) = self.canonical_word(character) {
            return Some(word);
        }
        let code = u32::from(character);
        let counterpart = match code {
            0x21..=0x7e => char::from_u32(code + 0xfee0),
            0xff01..=0xff5e => char::from_u32(code - 0xfee0),
            _ => None,
        };
        if let Some(word) = counterpart.and_then(|other| self.canonical_word(other)) {
            return Some(word);
        }
        VARIANTS.iter().find_map(|&(left, right)| {
            if character == left {
                self.canonical_word(right)
            } else if character == right {
                self.canonical_word(left)
            } else {
                None
            }
        })
    }
}

/// Every defined cell of [`SHIFT_JIS_TABLE`], keyed `lead << 8 | trail`.
pub fn shift_jis_cells() -> io::Result<BTreeMap<u16, char>> {
    let mut cells = BTreeMap::new();
    for line in SHIFT_JIS_TABLE.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let lead = line
            .get(..2)
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            .ok_or_else(|| invalid("Shift-JIS table line without a lead byte"))?;
        let characters = line
            .get(3..)
            .ok_or_else(|| invalid("Shift-JIS table line without cells"))?;
        let trails = (0x40u8..=0x7e).chain(0x80..=0xfc);
        let mut count = 0usize;
        for (trail, character) in trails.zip(characters.chars()) {
            count += 1;
            if character != '\u{FFFD}' {
                cells.insert(u16::from_be_bytes([lead, trail]), character);
            }
        }
        if count != 188 || characters.chars().count() != 188 {
            return Err(invalid(format!(
                "Shift-JIS table row {lead:02x} does not hold 188 cells"
            )));
        }
    }
    Ok(cells)
}

// ------------------------------------------------------------ token model --

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Glyph(u16),
    /// A `0F 25` sentence record of exactly six bytes. `count` is the stored
    /// glyph count (decode) or an override (encode); `None` means counted.
    Page {
        flags: u16,
        count: Option<u16>,
    },
    /// Any other record, verbatim (end records included).
    Record(Vec<u8>),
    /// A `0F x4` selection record and its option strings. Each option's tokens
    /// end with its terminating opcode-0 record.
    Choice {
        record: Vec<u8>,
        named: bool,
        options: Vec<Vec<Token>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Body {
    /// Stored word (decode) or override (encode); `None` means counted.
    word_00: Option<u32>,
    speakers: Vec<(u16, u16)>,
    tokens: Vec<Token>,
    /// `None`: the stream closes with `00 00` and zero padding to four bytes.
    /// `Some`: these bytes follow the last token verbatim and nothing is added.
    tail: Option<Vec<u8>>,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]))
}
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *bytes.get(at)?,
        *bytes.get(at + 1)?,
        *bytes.get(at + 2)?,
        *bytes.get(at + 3)?,
    ]))
}

fn is_page_record(record: &[u8]) -> bool {
    record.first() == Some(&0x0f) && record.get(1).is_some_and(|sub| sub & 0x0f == 5)
}
fn is_choice_record(record: &[u8]) -> bool {
    record.first() == Some(&0x0f) && record.get(1).is_some_and(|sub| sub & 0x0f == 4)
}
fn option_count(record: &[u8]) -> usize {
    usize::from(record.get(4).copied().unwrap_or(0) & 0x7f).min(MAX_CHOICE_OPTIONS)
}

/// One glyph word or record at `pos`, or `None` when the bytes left do not
/// hold a whole one.
fn next_unit(bytes: &[u8], pos: usize) -> Option<(Token, usize)> {
    let low = *bytes.get(pos)?;
    let high = *bytes.get(pos + 1)?;
    if low >= rmf::RECORD_LOW_BYTE_MAX {
        return Some((Token::Glyph(u16::from_le_bytes([low, high])), pos + 2));
    }
    let size = 2 + usize::from(high >> 4) * 2;
    let record = bytes.get(pos..pos + size)?;
    let token = if low == 0x0f && high == 0x25 && size == 6 {
        Token::Page {
            flags: u16_at(record, 2)?,
            count: Some(u16_at(record, 4)?),
        }
    } else {
        Token::Record(record.to_vec())
    };
    Some((token, pos + size))
}

/// Option strings after a selection record, as `read_options` walks them.
fn parse_options(bytes: &[u8], mut pos: usize, count: usize) -> Option<(Vec<Vec<Token>>, usize)> {
    let mut options = Vec::new();
    for _ in 0..count {
        let mut option = Vec::new();
        loop {
            let (token, next) = next_unit(bytes, pos)?;
            pos = next;
            let ends = matches!(&token, Token::Record(record) if record.first() == Some(&0));
            option.push(token);
            if ends {
                break;
            }
        }
        options.push(option);
    }
    Some((options, pos))
}

fn parse_body(bytes: &[u8]) -> Option<Body> {
    let word_00 = u32_at(bytes, 0)?;
    let count = u32_at(bytes, 4)?;
    let count = usize::try_from(count).ok().filter(|&count| count <= 255)?;
    let stream = 8 + count * 4;
    if stream > bytes.len() {
        return None;
    }
    let mut speakers = Vec::with_capacity(count);
    for entry in 0..count {
        let at = 8 + entry * 4;
        speakers.push((u16_at(bytes, at)?, u16_at(bytes, at + 2)?));
    }
    let end = bytes.len();
    let mut tokens = Vec::new();
    let mut pos = stream;
    let tail = loop {
        if pos == end {
            break Some(Vec::new());
        }
        let Some((token, next)) = next_unit(bytes, pos) else {
            break Some(bytes.get(pos..)?.to_vec());
        };
        match token {
            Token::Record(record) if record.as_slice() == [0, 0] => {
                let clean = end == (next + 3) & !3
                    && bytes
                        .get(next..)
                        .is_some_and(|rest| rest.iter().all(|&b| b == 0));
                if clean {
                    break None;
                }
                tokens.push(Token::Record(record));
                pos = next;
            }
            Token::Record(record) if is_choice_record(&record) => {
                let Some((options, after)) = parse_options(bytes, next, option_count(&record))
                else {
                    break Some(bytes.get(pos..)?.to_vec());
                };
                let named = record.len() == 6
                    && record.get(1) == Some(&0x24)
                    && usize::from(record.get(4).copied().unwrap_or(0) & 0x7f) == options.len();
                tokens.push(Token::Choice {
                    record,
                    named,
                    options,
                });
                pos = after;
            }
            token => {
                tokens.push(token);
                pos = next;
            }
        }
    };
    Some(Body {
        word_00: Some(word_00),
        speakers,
        tokens,
        tail,
    })
}

/// Glyph words in the packet, and per sentence record (in stream order) the
/// glyph words from it to the next one.
#[derive(Default)]
struct Counts {
    total: u32,
    pages: Vec<u32>,
}

fn count_tokens(tokens: &[Token], counts: &mut Counts) {
    for token in tokens {
        match token {
            Token::Glyph(_) => {
                counts.total = counts.total.wrapping_add(1);
                if let Some(page) = counts.pages.last_mut() {
                    *page += 1;
                }
            }
            Token::Page { .. } => counts.pages.push(0),
            Token::Record(record) if is_page_record(record) => counts.pages.push(0),
            Token::Record(_) => {}
            Token::Choice { options, .. } => {
                for option in options {
                    count_tokens(option, counts);
                }
            }
        }
    }
}

fn serialize_tokens(
    tokens: &[Token],
    counts: &[u32],
    page: &mut usize,
    out: &mut Vec<u8>,
) -> io::Result<()> {
    for token in tokens {
        match token {
            Token::Glyph(word) => out.extend_from_slice(&word.to_le_bytes()),
            Token::Page { flags, count } => {
                let counted = counts.get(*page).copied().unwrap_or(0);
                *page += 1;
                let count = match count {
                    Some(count) => *count,
                    None => u16::try_from(counted)
                        .map_err(|_| invalid("a page holds more than 65535 glyphs"))?,
                };
                out.extend_from_slice(&[0x0f, 0x25]);
                out.extend_from_slice(&flags.to_le_bytes());
                out.extend_from_slice(&count.to_le_bytes());
            }
            Token::Record(record) => {
                if is_page_record(record) {
                    *page += 1;
                }
                out.extend_from_slice(record);
            }
            Token::Choice {
                record, options, ..
            } => {
                out.extend_from_slice(record);
                for option in options {
                    serialize_tokens(option, counts, page, out)?;
                }
            }
        }
    }
    Ok(())
}

fn serialize_body(body: &Body) -> io::Result<Vec<u8>> {
    let mut counts = Counts::default();
    count_tokens(&body.tokens, &mut counts);
    let mut out = Vec::new();
    out.extend_from_slice(&body.word_00.unwrap_or(counts.total).to_le_bytes());
    let speakers =
        u32::try_from(body.speakers.len()).map_err(|_| invalid("speaker table too long"))?;
    out.extend_from_slice(&speakers.to_le_bytes());
    for &(character, variant) in &body.speakers {
        out.extend_from_slice(&character.to_le_bytes());
        out.extend_from_slice(&variant.to_le_bytes());
    }
    let mut page = 0usize;
    serialize_tokens(&body.tokens, &counts.pages, &mut page, &mut out)?;
    match &body.tail {
        None => out.extend_from_slice(&[0, 0]),
        Some(tail) => out.extend_from_slice(tail),
    }
    out.resize(out.len().next_multiple_of(4), 0);
    Ok(out)
}

// ---------------------------------------------------------------- decoding --

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn halfwords(payload: &[u8]) -> Vec<String> {
    payload
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| i16::from_le_bytes(pair).to_string())
        .collect()
}

fn callback_name(opcode: u8, nibble: u8) -> Option<&'static str> {
    CALLBACK_NAMES
        .iter()
        .find(|&&(op, low, _)| op == opcode && low == nibble)
        .map(|&(_, _, name)| name)
        .filter(|name| !matches!(*name, "choice" | "page"))
}

/// The tag (or character) for one record other than a page or choice.
fn record_text(record: &[u8]) -> String {
    let (Some(&opcode), Some(&sub)) = (record.first(), record.get(1)) else {
        return format!("{{raw:{}}}", hex(record));
    };
    let payload = record.get(2..).unwrap_or_default();
    let pair = |at: usize| u16_at(record, at).unwrap_or(0);
    let signed = |at: usize| pair(at) as i16;
    match (opcode, sub, record.len()) {
        (0x00, 0x00, 2) => "{end}".into(),
        (0x01, 0x00, 2) => " ".into(),
        (0x0a, 0x00, 2) => "\n".into(),
        (0x02, 0x20, 6) => format!("{{color:{}}}", hex(payload)),
        (0x02, 0x21, 6) => format!("{{shadow:{}}}", hex(payload)),
        (0x03, 0x20, 6) => format!("{{size:{},{}}}", pair(2), pair(4)),
        (0x03, 0x21, 6) => format!("{{scale:{},{}}}", pair(2), pair(4)),
        (0x04, 0x20, 6) => format!("{{pos:{},{}}}", signed(2), signed(4)),
        (0x04, 0x21, 6) => format!("{{move:{},{}}}", signed(2), signed(4)),
        (0x05, 0x00..=0x0f, 2) => format!("{{font:{sub}}}"),
        (0x06, 0x10, 4) => format!("{{signal:{}}}", pair(2)),
        (0x07, 0x10, 4) if pair(2) % 256 == 0 => format!("{{speed:{}}}", pair(2) / 256),
        (0x09, 0x10, 4) => format!("{{ruby:{:#x}}}", pair(2)),
        (0x09, 0x11, 4) => format!("{{/ruby:{:#x}}}", pair(2)),
        (0x0e | 0x0f, _, _) => match callback_name(opcode, sub & 0x0f) {
            Some(name) if payload.is_empty() => format!("{{{name}}}"),
            Some(name) => format!("{{{name}:{}}}", halfwords(payload).join(",")),
            None => format!("{{raw:{}}}", hex(record)),
        },
        _ => format!("{{raw:{}}}", hex(record)),
    }
}

struct Renderer<'a> {
    codec: &'a GlyphCodec,
    pages: Vec<u32>,
    page: usize,
    out: String,
}

impl Renderer<'_> {
    fn glyph(&mut self, word: u16) {
        match self.codec.character(word) {
            Some(character) if self.codec.canonical_word(character) == Some(word) => {
                match character {
                    '{' => self.out.push_str("{{"),
                    '}' => self.out.push_str("}}"),
                    character => self.out.push(character),
                }
            }
            _ => self.out.push_str(&format!("{{glyph:{word:04x}}}")),
        }
    }

    fn tokens(&mut self, tokens: &[Token], in_option: bool) {
        let last = tokens.len().saturating_sub(1);
        for (index, token) in tokens.iter().enumerate() {
            match token {
                Token::Glyph(word) => self.glyph(*word),
                Token::Page { flags, count } => {
                    let counted = self.pages.get(self.page).copied().unwrap_or(0);
                    self.page += 1;
                    let mut args = Vec::new();
                    if *flags != 0 || count.is_some_and(|c| u32::from(c) != counted) {
                        args.push(flags.to_string());
                    }
                    if let Some(count) = count
                        && u32::from(*count) != counted
                    {
                        args.push(format!("count={count}"));
                    }
                    if args.is_empty() {
                        self.out.push_str("{page}");
                    } else {
                        self.out.push_str(&format!("{{page:{}}}", args.join(",")));
                    }
                }
                Token::Record(record) => {
                    if is_page_record(record) {
                        self.page += 1;
                    }
                    // An option's own `00 00` terminator is implicit.
                    if in_option && index == last && record.as_slice() == [0, 0] {
                        continue;
                    }
                    self.out.push_str(&record_text(record));
                }
                Token::Choice {
                    record,
                    named,
                    options,
                } => {
                    if *named {
                        let mut args = Vec::new();
                        if record.get(4).is_some_and(|b| b & 0x80 != 0) {
                            args.push("cancel".to_owned());
                        }
                        let time = u16_at(record, 2).unwrap_or(0);
                        if time != 0 {
                            args.push(format!("time={}", time as i16));
                        }
                        let byte5 = record.get(5).copied().unwrap_or(0);
                        if byte5 != 0 {
                            args.push(format!("byte5={byte5}"));
                        }
                        if args.is_empty() {
                            self.out.push_str("{choice}");
                        } else {
                            self.out.push_str(&format!("{{choice:{}}}", args.join(",")));
                        }
                    } else {
                        self.out
                            .push_str(&format!("{{choice:record={}}}", hex(record)));
                    }
                    for option in options {
                        self.out.push_str("{option}");
                        self.tokens(option, true);
                    }
                    self.out.push_str("{/choice}");
                }
            }
        }
    }
}

fn render(body: &Body, codec: &GlyphCodec) -> String {
    let mut counts = Counts::default();
    count_tokens(&body.tokens, &mut counts);
    let mut renderer = Renderer {
        codec,
        pages: counts.pages,
        page: 0,
        out: String::new(),
    };
    if body.speakers.is_empty() {
        renderer.out.push_str("{speakers}");
    } else {
        let list: Vec<String> = body
            .speakers
            .iter()
            .map(|(character, variant)| format!("{character}.{variant}"))
            .collect();
        renderer
            .out
            .push_str(&format!("{{speakers:{}}}", list.join(",")));
    }
    if let Some(word_00) = body.word_00
        && word_00 != counts.total
    {
        renderer.out.push_str(&format!("{{count:{word_00}}}"));
    }
    renderer.tokens(&body.tokens, false);
    if let Some(tail) = &body.tail {
        renderer.out.push_str(&format!("{{tail:{}}}", hex(tail)));
    }
    renderer.out
}

/// The text form of one packet: its bytes from the packet offset to the next
/// packet (or the end of the packet area). `encode_packet` of the result gives
/// `bytes` back exactly, padded to four bytes; a packet the structured form
/// cannot reproduce comes back as `{packet:HEX}`.
pub fn decode_packet(bytes: &[u8], codec: &GlyphCodec) -> io::Result<String> {
    if let Some(body) = parse_body(bytes) {
        let text = render(&body, codec);
        let mut padded = bytes.to_vec();
        padded.resize(padded.len().next_multiple_of(4), 0);
        if encode_packet(&text, codec).is_ok_and(|again| again == padded) {
            return Ok(text);
        }
    }
    Ok(format!("{{packet:{}}}", hex(bytes)))
}

// ---------------------------------------------------------------- encoding --

fn parse_hex(text: &str) -> io::Result<Vec<u8>> {
    let digits: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() % 2 != 0 {
        return Err(invalid(format!("hex `{text}` has an odd number of digits")));
    }
    digits
        .chunks(2)
        .map(|pair| {
            let pair: String = pair.iter().collect();
            u8::from_str_radix(&pair, 16).map_err(|_| invalid(format!("`{pair}` is not hex")))
        })
        .collect()
}

fn parse_number(text: &str) -> io::Result<i64> {
    let text = text.trim();
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let value = match digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        Some(hex) => i64::from_str_radix(hex, 16),
        None => digits.parse::<i64>(),
    }
    .map_err(|_| invalid(format!("`{text}` is not a number")))?;
    Ok(if negative { -value } else { value })
}

/// A halfword argument: -32768..=65535, stored as its low 16 bits.
fn parse_half(text: &str) -> io::Result<u16> {
    let value = parse_number(text)?;
    if !(-0x8000..=0xffff).contains(&value) {
        return Err(invalid(format!("`{text}` does not fit a halfword")));
    }
    Ok(value as u16)
}

fn parse_unsigned<T: TryFrom<i64>>(text: &str) -> io::Result<T> {
    let value = parse_number(text)?;
    T::try_from(value).map_err(|_| invalid(format!("`{text}` is out of range")))
}

fn args_of(text: &str) -> Vec<&str> {
    if text.trim().is_empty() {
        Vec::new()
    } else {
        text.split(',').map(str::trim).collect()
    }
}

fn halves_record(opcode: u8, sub: u8, values: &[u16]) -> Vec<u8> {
    let mut out = vec![opcode, sub];
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn fixed_halves(name: &str, args: &[&str], count: usize) -> io::Result<Vec<u16>> {
    if args.len() != count {
        return Err(invalid(format!("{{{name}}} takes {count} arguments")));
    }
    args.iter().map(|arg| parse_half(arg)).collect()
}

/// A named record tag (not page, choice or the structural tags).
fn record_from_tag(name: &str, args: &[&str]) -> io::Result<Vec<u8>> {
    match name {
        "end" if args.is_empty() => Ok(vec![0, 0]),
        "color" | "shadow" => {
            let [arg] = args else {
                return Err(invalid(format!("{{{name}}} takes one rrggbbaa argument")));
            };
            let bytes = parse_hex(arg)?;
            if bytes.len() != 4 {
                return Err(invalid(format!("{{{name}}} takes four bytes")));
            }
            let mut out = vec![0x02, if name == "color" { 0x20 } else { 0x21 }];
            out.extend_from_slice(&bytes);
            Ok(out)
        }
        "size" => Ok(halves_record(0x03, 0x20, &fixed_halves(name, args, 2)?)),
        "scale" => Ok(halves_record(0x03, 0x21, &fixed_halves(name, args, 2)?)),
        "pos" => Ok(halves_record(0x04, 0x20, &fixed_halves(name, args, 2)?)),
        "move" => Ok(halves_record(0x04, 0x21, &fixed_halves(name, args, 2)?)),
        "font" => {
            let [arg] = args else {
                return Err(invalid("{font} takes one argument"));
            };
            let page: u8 = parse_unsigned(arg)?;
            if page > 0x0f {
                return Err(invalid("{font} takes 0..=15"));
            }
            Ok(vec![0x05, page])
        }
        "signal" => Ok(halves_record(0x06, 0x10, &fixed_halves(name, args, 1)?)),
        "speed" => {
            let [arg] = args else {
                return Err(invalid("{speed} takes one argument"));
            };
            let frames: u8 = parse_unsigned(arg)?;
            Ok(halves_record(0x07, 0x10, &[u16::from(frames) << 8]))
        }
        "ruby" => Ok(halves_record(0x09, 0x10, &fixed_halves(name, args, 1)?)),
        "/ruby" => Ok(halves_record(0x09, 0x11, &fixed_halves(name, args, 1)?)),
        _ => {
            let Some(&(opcode, nibble, _)) = CALLBACK_NAMES
                .iter()
                .find(|&&(_, _, known)| known == name)
                .filter(|&&(_, _, known)| !matches!(known, "choice" | "page"))
            else {
                return Err(invalid(format!("unknown tag {{{name}}}")));
            };
            if args.len() > 15 {
                return Err(invalid(format!("{{{name}}} takes at most 15 arguments")));
            }
            let values = args
                .iter()
                .map(|arg| parse_half(arg))
                .collect::<io::Result<Vec<u16>>>()?;
            let sub = ((args.len() as u8) << 4) | nibble;
            Ok(halves_record(opcode, sub, &values))
        }
    }
}

fn check_raw_record(bytes: &[u8], in_choice: bool) -> io::Result<()> {
    let (Some(&low), Some(&high)) = (bytes.first(), bytes.get(1)) else {
        return Err(invalid("{raw} needs a whole record"));
    };
    if low >= rmf::RECORD_LOW_BYTE_MAX {
        return Err(invalid(
            "{raw} is a record; use {glyph:XXXX} for a glyph word",
        ));
    }
    if bytes.len() != 2 + usize::from(high >> 4) * 2 {
        return Err(invalid(format!(
            "{{raw:{}}} is not one record of its declared size",
            hex(bytes)
        )));
    }
    if !in_choice && low == 0x0f && high & 0x0f == 4 {
        return Err(invalid("a selection record is written {choice:record=HEX}"));
    }
    Ok(())
}

struct ChoiceBuilder {
    record: Vec<u8>,
    named: bool,
    options: Vec<Vec<Token>>,
}

#[derive(Default)]
struct Parser {
    body_tokens: Vec<Token>,
    choice: Option<ChoiceBuilder>,
    started: bool,
    speakers: Vec<(u16, u16)>,
    word_00: Option<u32>,
    tail: Option<Vec<u8>>,
}

impl Parser {
    fn push(&mut self, token: Token) -> io::Result<()> {
        if self.tail.is_some() {
            return Err(invalid("{tail} must be the last thing in a packet"));
        }
        self.started = true;
        match &mut self.choice {
            Some(choice) => {
                let option = choice
                    .options
                    .last_mut()
                    .ok_or_else(|| invalid("text inside {choice} before its first {option}"))?;
                if option
                    .last()
                    .is_some_and(|last| matches!(last, Token::Record(r) if r.first() == Some(&0)))
                {
                    return Err(invalid(
                        "an end record must be the last thing in its option",
                    ));
                }
                if matches!(token, Token::Choice { .. }) {
                    return Err(invalid("a {choice} cannot sit inside an option"));
                }
                option.push(token);
            }
            None => self.body_tokens.push(token),
        }
        Ok(())
    }

    fn close_option(&mut self) {
        if let Some(choice) = &mut self.choice
            && let Some(option) = choice.options.last_mut()
            && !option
                .last()
                .is_some_and(|last| matches!(last, Token::Record(r) if r.first() == Some(&0)))
        {
            option.push(Token::Record(vec![0, 0]));
        }
    }

    fn tag(&mut self, content: &str) -> io::Result<()> {
        let (name, rest) = match content.split_once(':') {
            Some((name, rest)) => (name.trim(), rest),
            None => (content.trim(), ""),
        };
        let args = args_of(rest);
        match name {
            "speakers" => {
                if self.started {
                    return Err(invalid("{speakers} must open the packet"));
                }
                for arg in &args {
                    let (character, variant) = arg.split_once('.').ok_or_else(|| {
                        invalid(format!("speaker `{arg}` is not character.variant"))
                    })?;
                    self.speakers
                        .push((parse_half(character)?, parse_half(variant)?));
                }
                if self.speakers.len() > 255 {
                    return Err(invalid("more than 255 speakers"));
                }
                self.started = true;
                Ok(())
            }
            "count" => {
                if !self.body_tokens.is_empty() || self.choice.is_some() || self.word_00.is_some() {
                    return Err(invalid("{count} must follow {speakers}"));
                }
                let [arg] = args.as_slice() else {
                    return Err(invalid("{count} takes one argument"));
                };
                self.word_00 = Some(parse_unsigned(arg)?);
                self.started = true;
                Ok(())
            }
            "glyph" => {
                let [arg] = args.as_slice() else {
                    return Err(invalid("{glyph} takes one hex word"));
                };
                let word = u16::from_str_radix(arg, 16)
                    .map_err(|_| invalid(format!("`{arg}` is not a hex glyph word")))?;
                if (word & 0xff) < u16::from(rmf::RECORD_LOW_BYTE_MAX) {
                    return Err(invalid(format!(
                        "{{glyph:{word:04x}}} has a low byte below 0x10: the engine reads it as a record"
                    )));
                }
                self.push(Token::Glyph(word))
            }
            "raw" => {
                let [arg] = args.as_slice() else {
                    return Err(invalid("{raw} takes one hex record"));
                };
                let bytes = parse_hex(arg)?;
                check_raw_record(&bytes, self.choice.is_some())?;
                self.push(Token::Record(bytes))
            }
            "page" => {
                let mut flags = 0u16;
                let mut count = None;
                for (index, arg) in args.iter().enumerate() {
                    if let Some(value) = arg.strip_prefix("count=") {
                        count = Some(parse_half(value)?);
                    } else if index == 0 {
                        flags = parse_half(arg)?;
                    } else {
                        return Err(invalid(format!("{{page}} does not take `{arg}`")));
                    }
                }
                self.push(Token::Page { flags, count })
            }
            "choice" => {
                if self.choice.is_some() {
                    return Err(invalid("{choice} inside a {choice}"));
                }
                let mut record = vec![0x0f, 0x24, 0, 0, 0, 0];
                let mut named = true;
                for arg in &args {
                    if *arg == "cancel" {
                        record[4] |= 0x80;
                    } else if let Some(value) = arg.strip_prefix("time=") {
                        record[2..4].copy_from_slice(&parse_half(value)?.to_le_bytes());
                    } else if let Some(value) = arg.strip_prefix("byte5=") {
                        record[5] = parse_unsigned(value)?;
                    } else if let Some(value) = arg.strip_prefix("record=") {
                        let bytes = parse_hex(value)?;
                        let (Some(&0x0f), Some(&high)) = (bytes.first(), bytes.get(1)) else {
                            return Err(invalid("{choice:record=..} needs a 0F x4 record"));
                        };
                        if high & 0x0f != 4 || bytes.len() != 2 + usize::from(high >> 4) * 2 {
                            return Err(invalid("{choice:record=..} needs a 0F x4 record"));
                        }
                        record = bytes;
                        named = false;
                    } else {
                        return Err(invalid(format!("{{choice}} does not take `{arg}`")));
                    }
                }
                if !named && args.len() != 1 {
                    return Err(invalid("{choice:record=..} takes nothing else"));
                }
                if self.tail.is_some() {
                    return Err(invalid("{tail} must be the last thing in a packet"));
                }
                self.started = true;
                self.choice = Some(ChoiceBuilder {
                    record,
                    named,
                    options: Vec::new(),
                });
                Ok(())
            }
            "option" => {
                if !args.is_empty() {
                    return Err(invalid("{option} takes no arguments"));
                }
                self.close_option();
                let choice = self
                    .choice
                    .as_mut()
                    .ok_or_else(|| invalid("{option} outside a {choice}"))?;
                choice.options.push(Vec::new());
                Ok(())
            }
            "/choice" => {
                self.close_option();
                let mut choice = self
                    .choice
                    .take()
                    .ok_or_else(|| invalid("{/choice} without a {choice}"))?;
                if choice.named {
                    if choice.options.len() > MAX_CHOICE_OPTIONS {
                        return Err(invalid(format!(
                            "a choice holds at most {MAX_CHOICE_OPTIONS} options"
                        )));
                    }
                    if let Some(byte) = choice.record.get_mut(4) {
                        *byte = (*byte & 0x80) | choice.options.len() as u8;
                    }
                } else if option_count(&choice.record) != choice.options.len() {
                    return Err(invalid(
                        "{choice:record=..} declares a different number of options",
                    ));
                }
                self.push(Token::Choice {
                    record: choice.record,
                    named: choice.named,
                    options: choice.options,
                })
            }
            "tail" => {
                if self.choice.is_some() {
                    return Err(invalid("{tail} inside a {choice}"));
                }
                let bytes = match args.as_slice() {
                    [] => Vec::new(),
                    [arg] => parse_hex(arg)?,
                    _ => return Err(invalid("{tail} takes one hex string")),
                };
                if self.tail.is_some() {
                    return Err(invalid("two {tail} tags"));
                }
                self.started = true;
                self.tail = Some(bytes);
                Ok(())
            }
            "packet" => Err(invalid("{packet} must be the whole packet text")),
            _ => {
                let record = record_from_tag(name, &args)?;
                self.push(Token::Record(record))
            }
        }
    }
}

/// The packet bytes for `text` (see the module documentation), padded with
/// zeros to a multiple of four. The `+0x00` glyph count and every `{page}`
/// count are computed unless the text overrides them.
pub fn encode_packet(text: &str, codec: &GlyphCodec) -> io::Result<Vec<u8>> {
    if let Some(rest) = text.trim().strip_prefix("{packet:")
        && let Some(hex_text) = rest.strip_suffix('}')
    {
        return parse_hex(hex_text);
    }
    let mut parser = Parser::default();
    let mut characters = text.char_indices().peekable();
    while let Some((at, character)) = characters.next() {
        let located = |error: io::Error| invalid(format!("at byte {at} of the text: {error}"));
        match character {
            '{' if characters.peek().map(|&(_, next)| next) == Some('{') => {
                characters.next();
                let word = codec
                    .word('{')
                    .ok_or_else(|| located(invalid("the font has no `{`")))?;
                parser.push(Token::Glyph(word)).map_err(located)?;
            }
            '{' => {
                let mut content = String::new();
                loop {
                    match characters.next() {
                        Some((_, '}')) => break,
                        Some((_, '{')) | None => {
                            return Err(located(invalid("a tag is not closed with `}`")));
                        }
                        Some((_, inner)) => content.push(inner),
                    }
                }
                parser.tag(&content).map_err(located)?;
            }
            '}' => {
                if characters.peek().map(|&(_, next)| next) != Some('}') {
                    return Err(located(invalid("a lone `}` (write `}}` for the glyph)")));
                }
                characters.next();
                let word = codec
                    .word('}')
                    .ok_or_else(|| located(invalid("the font has no `}`")))?;
                parser.push(Token::Glyph(word)).map_err(located)?;
            }
            '\r' if characters.peek().map(|&(_, next)| next) == Some('\n') => {}
            '\n' => parser.push(Token::Record(vec![0x0a, 0])).map_err(located)?,
            ' ' => parser.push(Token::Record(vec![0x01, 0])).map_err(located)?,
            '\u{3000}' if codec.word('\u{3000}').is_none() => {
                parser.push(Token::Record(vec![0x01, 0])).map_err(located)?;
            }
            character => {
                let word = codec.word(character).ok_or_else(|| {
                    located(invalid(format!(
                        "the {} codec has no glyph for {character:?} (U+{:04X})",
                        codec.name(),
                        u32::from(character)
                    )))
                })?;
                parser.push(Token::Glyph(word)).map_err(located)?;
            }
        }
    }
    if parser.choice.is_some() {
        return Err(invalid("a {choice} is not closed with {/choice}"));
    }
    serialize_body(&Body {
        word_00: parser.word_00,
        speakers: parser.speakers,
        tokens: parser.body_tokens,
        tail: parser.tail,
    })
}
