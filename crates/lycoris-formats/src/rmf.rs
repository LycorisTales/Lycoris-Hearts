//! Bounded RMF1 message-container reading. Bytes outside packet ranges are retained in Header::raw,
//! Gap and Rmf::trailing for exact reconstruction.
//!
//! The glyph table is an explicit input. The bundled English table is generated from native font
//! codes and reviewed project-authored display aliases. Callers pass a GlyphTable;
//! GlyphTable::empty decodes structure only.

use crate::reader::Reader;
use serde::{Serialize, Serializer, ser::SerializeMap};
use std::{collections::BTreeMap, io};

pub const MAGIC: [u8; 4] = *b"RMF1";
/// Fixed header of the USA/debug layout; the Japanese layout is four bytes
/// shorter because its offset table starts at 0x14.
pub const HEADER_SIZE: usize = 0x18;
pub const JAPANESE_HEADER_SIZE: usize = 0x14;
pub const MISSING_PACKET: u32 = 0xffff_ffff;

pub const RECORD_LOW_BYTE_MAX: u8 = 0x10;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn read_error(error: crate::reader::ReadError) -> io::Error {
    invalid(error.to_string())
}

// ---------------------------------------------------------------- dispatch --

/// `ms_pCommandFuncTable` labels as the legacy inspector records them. These are
/// regression labels, not proven engine semantics.
const COMMAND_DISPATCH: [&str; 0x30] = [
    "End",
    "Nop",
    "Nop",
    "Nop",
    "Nop",
    "Nop",
    "Signal",
    "Nop",
    "Nop",
    "Nop",
    "Nop",
    "Nop",
    "Nop",
    "Nop",
    "Nop",
    "Nop",
    "Speaker",
    "BupVisible",
    "BupDirection",
    "BupPosition",
    "Face",
    "Speak",
    "SpeakingCycle",
    "Emotion",
    "Err",
    "Err",
    "EyeMove",
    "Err",
    "EyeNumber",
    "BupReleaseCount",
    "NameWindow",
    "Err",
    "WaitTime",
    "Err",
    "WaitSelect",
    "ProhibitSkip",
    "WaitSelect2",
    "Sentence",
    "Proper",
    "Jump",
    "PlaySe",
    "Err",
    "Err",
    "Err",
    "Err",
    "Err",
    "Err",
    "Err",
];

const TEXT_RECORDS: [(u8, u8, &str); 15] = [
    (0x02, 0x20, "LineColor"),
    (0x02, 0x21, "ShadowColor"),
    (0x03, 0x20, "Dimensions"),
    (0x04, 0x20, "Position"),
    (0x05, 0x01, "Opcode0501"),
    (0x07, 0x10, "TextSpeed"),
    (0x09, 0x10, "RubyStart"),
    (0x09, 0x11, "RubyEnd"),
    (0x0e, 0x20, "BustupSpeaker"),
    (0x0e, 0x24, "Expression"),
    (0x0e, 0x4e, "NameWindow"),
    (0x0f, 0x20, "Wait"),
    (0x0f, 0x24, "Choice"),
    (0x0f, 0x25, "Sentence"),
    (0x0f, 0x28, "Voice"),
];

/// `0x0e` selects `0x10 + low nibble`, `0x0f` selects `0x20 + low nibble`, and
/// every other opcode indexes the table directly.
pub fn dispatch_index(command: &[u8]) -> Option<u8> {
    let opcode = *command.first()?;
    match (opcode, command.get(1)) {
        (0x0e, Some(second)) => Some(0x10 + (second & 0x0f)),
        (0x0f, Some(second)) => Some(0x20 + (second & 0x0f)),
        _ => Some(opcode),
    }
}

pub fn callback_name(dispatch: u8) -> &'static str {
    COMMAND_DISPATCH
        .get(usize::from(dispatch))
        .copied()
        .unwrap_or("Unknown")
}

pub fn text_record_name(raw: &[u8]) -> Option<&'static str> {
    let (&first, &second) = (raw.first()?, raw.get(1)?);
    TEXT_RECORDS
        .iter()
        .find(|&&(a, b, _)| a == first && b == second)
        .map(|&(_, _, name)| name)
        .or_else(|| (first == 0x06).then_some("Opcode06"))
}

/// `(word >> 14) & 3`: 0/1 are the attached font page's halves, 2 is the RMF's
/// own trailing glyph block and 3 is font-file member 0. Sources 2 and 3 have no
/// character identity anywhere on the disc.
pub fn glyph_source(word: u16) -> u8 {
    ((word >> 14) & 3) as u8
}

// ------------------------------------------------------------- glyph table --

/// Reviewed English glyph data bundled with the format reader.
/// Callers still pass a parsed [`GlyphTable`] explicitly.
pub const EN_GLYPH_TABLE_JSON: &str = include_str!("../data/text-glyph-table-en.json");

/// Glyph id to character. See `provenance` for the recorded source and review.
#[derive(Debug, Clone, Default, Serialize)]
pub struct GlyphTable {
    provenance: String,
    build_coverage: String,
    source_sha256: String,
    #[serde(skip_serializing)]
    glyphs: BTreeMap<u16, String>,
}

impl GlyphTable {
    /// Structure-only decoding: every stream word stays a raw token. This is the
    /// correct table for the Japanese release, whose character identities are a
    /// different table that this module does not guess at.
    pub fn empty() -> Self {
        Self {
            provenance: "empty table: structure only, no character identity claimed".into(),
            build_coverage: "none".into(),
            source_sha256: String::new(),
            glyphs: BTreeMap::new(),
        }
    }

    pub fn from_entries(
        provenance: impl Into<String>,
        entries: impl IntoIterator<Item = (u16, String)>,
    ) -> Self {
        Self {
            provenance: provenance.into(),
            build_coverage: "caller supplied".into(),
            source_sha256: String::new(),
            glyphs: entries.into_iter().collect(),
        }
    }

    /// Parse the generated `text-glyph-table-*.json` shape. The
    /// document must carry a `provenance` string; a table without recorded
    /// provenance is refused rather than used silently.
    pub fn from_inventory_json(text: &str) -> io::Result<Self> {
        let mut json = Json::new(text.as_bytes());
        let mut table = Self::default();
        let mut seen_glyphs = false;
        json.object(0, |json, key| {
            match key.as_str() {
                "provenance" => table.provenance = json.string()?,
                "build_coverage" => table.build_coverage = json.string()?,
                "source_sha256" => table.source_sha256 = json.string()?,
                "glyphs" => {
                    seen_glyphs = true;
                    json.object(1, |json, id| {
                        let id: u16 = id
                            .parse()
                            .map_err(|_| invalid("glyph table id is not a u16"))?;
                        let character = json.string()?;
                        if table.glyphs.len() >= 65536 {
                            return Err(invalid("glyph table exceeds its entry cap"));
                        }
                        table.glyphs.insert(id, character);
                        Ok(())
                    })?;
                }
                _ => json.skip_value(0)?,
            }
            Ok(())
        })?;
        if !seen_glyphs {
            return Err(invalid("glyph table document has no `glyphs` object"));
        }
        if table.provenance.is_empty() {
            return Err(invalid("glyph table document has no `provenance` string"));
        }
        Ok(table)
    }

    /// Glyph id 0 is never a character; it is the terminating record's first
    /// word, and the legacy decoder relies on that.
    pub fn get(&self, word: u16) -> Option<&str> {
        if word == 0 {
            return None;
        }
        self.glyphs.get(&word).map(String::as_str)
    }
    pub fn len(&self) -> usize {
        self.glyphs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.glyphs.is_empty()
    }
    pub fn provenance(&self) -> &str {
        &self.provenance
    }
    pub fn build_coverage(&self) -> &str {
        &self.build_coverage
    }
    pub fn source_sha256(&self) -> &str {
        &self.source_sha256
    }
}

/// The reviewed English table, regenerated with `tools/glyph-map/regenerate.py`.
pub fn english_glyph_table() -> io::Result<GlyphTable> {
    GlyphTable::from_inventory_json(EN_GLYPH_TABLE_JSON)
}

// --------------------------------------------------------- minimal JSON in --

/// Just enough JSON to read the inventory glyph document without adding a
/// dependency to this crate. Every failure is `InvalidData`; nothing recurses
/// without a depth bound.
struct Json<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Json<'a> {
    const MAX_DEPTH: usize = 8;
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }
    fn peek(&mut self) -> io::Result<u8> {
        while matches!(self.bytes.get(self.pos), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
        self.bytes
            .get(self.pos)
            .copied()
            .ok_or_else(|| invalid("JSON ended early"))
    }
    fn take(&mut self, expected: u8) -> io::Result<()> {
        if self.peek()? != expected {
            return Err(invalid(format!(
                "JSON expected `{}` at byte {}",
                char::from(expected),
                self.pos
            )));
        }
        self.pos += 1;
        Ok(())
    }
    fn string(&mut self) -> io::Result<String> {
        self.take(b'"')?;
        let mut out = Vec::new();
        loop {
            let byte = *self
                .bytes
                .get(self.pos)
                .ok_or_else(|| invalid("unterminated JSON string"))?;
            self.pos += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    let escape = *self
                        .bytes
                        .get(self.pos)
                        .ok_or_else(|| invalid("unterminated JSON escape"))?;
                    self.pos += 1;
                    match escape {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let value = self.hex4()?;
                            let value = match value {
                                0xd800..=0xdbff => {
                                    if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                        return Err(invalid("unpaired JSON surrogate"));
                                    }
                                    self.pos += 2;
                                    let low = self.hex4()?;
                                    if !(0xdc00..=0xdfff).contains(&low) {
                                        return Err(invalid("invalid JSON surrogate pair"));
                                    }
                                    0x1_0000
                                        + ((u32::from(value) - 0xd800) << 10)
                                        + (u32::from(low) - 0xdc00)
                                }
                                _ => u32::from(value),
                            };
                            let character = char::from_u32(value)
                                .ok_or_else(|| invalid("invalid JSON code point"))?;
                            let mut buffer = [0u8; 4];
                            out.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
                        }
                        _ => return Err(invalid("unsupported JSON escape")),
                    }
                }
                _ => out.push(byte),
            }
        }
        String::from_utf8(out).map_err(|_| invalid("JSON string is not UTF-8"))
    }
    fn hex4(&mut self) -> io::Result<u16> {
        let digits = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| invalid("short JSON \\u escape"))?;
        let text = std::str::from_utf8(digits).map_err(|_| invalid("invalid JSON \\u escape"))?;
        let value =
            u16::from_str_radix(text, 16).map_err(|_| invalid("invalid JSON \\u escape"))?;
        self.pos += 4;
        Ok(value)
    }
    /// Walk one object, handing each key to `entry`, which must consume exactly
    /// that key's value.
    fn object(
        &mut self,
        depth: usize,
        mut entry: impl FnMut(&mut Self, String) -> io::Result<()>,
    ) -> io::Result<()> {
        if depth > Self::MAX_DEPTH {
            return Err(invalid("JSON nesting exceeds its depth budget"));
        }
        self.take(b'{')?;
        if self.peek()? == b'}' {
            self.pos += 1;
            return Ok(());
        }
        loop {
            let key = self.string()?;
            self.take(b':')?;
            entry(self, key)?;
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return Err(invalid("JSON object expected `,` or `}`")),
            }
        }
    }
    fn skip_value(&mut self, depth: usize) -> io::Result<()> {
        if depth > Self::MAX_DEPTH {
            return Err(invalid("JSON nesting exceeds its depth budget"));
        }
        match self.peek()? {
            b'"' => {
                self.string()?;
            }
            b'{' => self.object(depth + 1, |json, _| json.skip_value(depth + 1))?,
            b'[' => {
                self.pos += 1;
                if self.peek()? == b']' {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_value(depth + 1)?;
                    match self.peek()? {
                        b',' => self.pos += 1,
                        b']' => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err(invalid("JSON array expected `,` or `]`")),
                    }
                }
            }
            _ => {
                let start = self.pos;
                while matches!(
                    self.bytes.get(self.pos),
                    Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9' | b'a'..=b'z')
                ) {
                    self.pos += 1;
                }
                if self.pos == start {
                    return Err(invalid("unrecognised JSON value"));
                }
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------- byte output --

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let packed = (u32::from(chunk.first().copied().unwrap_or(0)) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for slot in 0..4usize {
            if slot <= chunk.len() {
                let index = (packed >> (18 - 6 * slot)) & 63;
                out.push(char::from(
                    ALPHABET.get(index as usize).copied().unwrap_or(b'='),
                ));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn hex_spaced(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (index, byte) in bytes.iter().enumerate() {
        if index != 0 {
            out.push(' ');
        }
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn hex_plain(bytes: &[u8]) -> String {
    let mut out = String::new();
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn serialize_b64<S: Serializer>(bytes: &&[u8], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&base64(bytes))
}
fn serialize_hex<S: Serializer>(bytes: &&[u8], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&hex_spaced(bytes))
}

// ------------------------------------------------------------------ tokens --

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum FieldValue<'a> {
    Unsigned(u64),
    Signed(i64),
    Flag(bool),
    Text(String),
    Words(Vec<u16>),
    Tokens(Vec<Token<'a>>),
}

/// Decoded record fields in declaration order, serialised as a JSON object so
/// the key names match the legacy inspection output.
#[derive(Debug, Clone, Default)]
pub struct FieldMap<'a>(pub Vec<(&'static str, FieldValue<'a>)>);

impl Serialize for FieldMap<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

impl<'a> FieldMap<'a> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    fn put_u8(&mut self, name: &'static str, raw: &[u8], at: usize) {
        if let Some(&value) = raw.get(at) {
            self.0.push((name, FieldValue::Unsigned(u64::from(value))));
        }
    }
    fn put_u16(&mut self, name: &'static str, raw: &[u8], at: usize) {
        if let Some(value) = word_at(raw, at) {
            self.0.push((name, FieldValue::Unsigned(u64::from(value))));
        }
    }
    fn put_i16(&mut self, name: &'static str, raw: &[u8], at: usize) {
        if let Some(value) = word_at(raw, at) {
            self.0
                .push((name, FieldValue::Signed(i64::from(value as i16))));
        }
    }
    fn put_flag(&mut self, name: &'static str, value: bool) {
        self.0.push((name, FieldValue::Flag(value)));
    }
    fn put_text(&mut self, name: &'static str, value: String) {
        self.0.push((name, FieldValue::Text(value)));
    }
    fn put_words(&mut self, name: &'static str, value: Vec<u16>) {
        self.0.push((name, FieldValue::Words(value)));
    }
    fn put_tokens(&mut self, name: &'static str, value: Vec<Token<'a>>) {
        self.0.push((name, FieldValue::Tokens(value)));
    }
    pub fn get(&self, name: &str) -> Option<&FieldValue<'a>> {
        self.0
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
    }
}

fn word_at(raw: &[u8], at: usize) -> Option<u16> {
    let pair = raw.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([*pair.first()?, *pair.get(1)?]))
}

#[derive(Debug, Clone, Serialize)]
pub struct Glyph<'a> {
    pub offset: usize,
    pub size: usize,
    pub word: u16,
    pub text: String,
    pub glyph_source: u8,
    /// True when the engine's own rule (low byte below 0x10 is a record) would
    /// have read this word as a control record instead. Space (1) and newline
    /// (10) are the only shipped English ids that do this.
    pub shadows_record: bool,
    #[serde(rename = "raw_hex", serialize_with = "serialize_hex")]
    pub raw: &'a [u8],
}

#[derive(Debug, Clone, Serialize)]
pub struct WordToken<'a> {
    pub offset: usize,
    pub size: usize,
    pub word: u16,
    pub glyph_source: u8,
    #[serde(rename = "raw_hex", serialize_with = "serialize_hex")]
    pub raw: &'a [u8],
}

#[derive(Debug, Clone, Serialize)]
pub struct TrailingByte<'a> {
    pub offset: usize,
    pub size: usize,
    #[serde(rename = "raw_hex", serialize_with = "serialize_hex")]
    pub raw: &'a [u8],
}

#[derive(Debug, Clone, Serialize)]
pub struct Record<'a> {
    pub offset: usize,
    /// Bytes actually available; below `declared_size` when truncated.
    pub size: usize,
    pub opcode: u8,
    pub subcode: u8,
    pub payload_words: u8,
    pub declared_size: usize,
    pub truncated: bool,
    pub dispatch_index: Option<u8>,
    pub callback_name: Option<&'static str>,
    pub text_name: Option<&'static str>,
    #[serde(skip_serializing_if = "FieldMap::is_empty")]
    pub text_fields: FieldMap<'a>,
    #[serde(skip_serializing_if = "FieldMap::is_empty")]
    pub callback_fields: FieldMap<'a>,
    #[serde(rename = "raw_hex", serialize_with = "serialize_hex")]
    pub raw: &'a [u8],
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Token<'a> {
    Glyph(Glyph<'a>),
    Record(Record<'a>),
    Word(WordToken<'a>),
    TrailingByte(TrailingByte<'a>),
}

impl<'a> Token<'a> {
    pub fn offset(&self) -> usize {
        match self {
            Token::Glyph(token) => token.offset,
            Token::Record(token) => token.offset,
            Token::Word(token) => token.offset,
            Token::TrailingByte(token) => token.offset,
        }
    }
    pub fn size(&self) -> usize {
        match self {
            Token::Glyph(token) => token.size,
            Token::Record(token) => token.size,
            Token::Word(token) => token.size,
            Token::TrailingByte(token) => token.size,
        }
    }
    pub fn as_record(&self) -> Option<&Record<'a>> {
        match self {
            Token::Record(record) => Some(record),
            _ => None,
        }
    }
    /// Concatenated glyph text of this token and, for a sentence record, of its
    /// payload. Inspection output: it is the legacy tool's notion of text, not
    /// the engine's page layout.
    pub fn text(&self) -> String {
        match self {
            Token::Glyph(glyph) => glyph.text.clone(),
            Token::Record(record) => match record.callback_fields.get("payload_tokens") {
                Some(FieldValue::Tokens(tokens)) => tokens.iter().map(Token::text).collect(),
                _ => String::new(),
            },
            _ => String::new(),
        }
    }
}

// ------------------------------------------------------------------ limits --

/// Host bounds. None of them is an engine rule: a speaker table is read only
/// when it fits its packet, so `max_payload_bytes` already bounds it, and
/// `max_packets` bounds the offset-table slots this reader materialises, not
/// the count the file declares.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    pub max_payload_bytes: usize,
    pub max_packets: usize,
    /// Tokens decoded per packet, counting nested sentence payloads.
    pub max_tokens: usize,
    pub max_sentence_depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_payload_bytes: 64 * 1024 * 1024,
            max_packets: 65536,
            max_tokens: 1 << 20,
            max_sentence_depth: 8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableBase {
    English,
    /// 0x14 — Japanese release.
    Japanese,
}

impl TableBase {
    pub fn offset(self) -> usize {
        match self {
            TableBase::English => HEADER_SIZE,
            TableBase::Japanese => JAPANESE_HEADER_SIZE,
        }
    }
}

/// Where the last packet ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PacketEnd {
    /// End of the payload, as the legacy structural decoder does.
    PayloadEnd,

    LocalGlyphBlock,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Options {
    pub table_base: TableBase,
    pub packet_end: PacketEnd,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            table_base: TableBase::English,
            packet_end: PacketEnd::PayloadEnd,
        }
    }
}

// ------------------------------------------------------------------ header --

#[derive(Debug, Clone, Serialize)]
pub struct Header<'a> {
    pub table_base: TableBase,
    pub unknown_04: u32,
    pub unknown_08: u32,
    pub unknown_0c: u32,
    /// As declared at `+0x10`; zero when the payload ends before it.
    pub packet_count: u32,
    /// Only the 0x18 layout has this word; in the 0x14 layout the same bytes are
    /// already `packet_offsets[0]`.
    pub unknown_14: Option<u32>,
    /// The table slots the payload holds: `packet_count` of them unless the
    /// table runs past the payload end.
    pub packet_offsets: Vec<u32>,
    /// First byte after the slots in `packet_offsets`.
    pub table_end: usize,
    #[serde(rename = "raw_header_b64", serialize_with = "serialize_b64")]
    pub raw: &'a [u8],
}

// ----------------------------------------------------------------- packets --

#[derive(Debug, Clone, Serialize)]
pub struct FirstRecord<'a> {
    pub offset: usize,
    #[serde(rename = "bytes_hex", serialize_with = "serialize_hex")]
    pub bytes: &'a [u8],
    pub dispatch_index: Option<u8>,
    pub text_name: Option<&'static str>,
    pub callback_name: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Body<'a> {
    pub word_00: u32,
    pub table_count: u32,
    pub table: Vec<u32>,
    /// False when the declared table does not fit in the packet; the legacy
    /// decoder silently reported an empty table in that case.
    pub table_complete: bool,
    /// `8 + (table_count << 2)` in the engine's 32-bit arithmetic, relative
    /// to the packet. When the table does not fit, this is wherever that sum
    /// lands, and the packet has tokens only if it lands inside the packet.
    pub command_stream_offset: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_record: Option<FirstRecord<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<Vec<Token<'a>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Packet<'a> {
    pub index: usize,
    pub offset: Option<u32>,
    pub end: Option<u32>,
    pub size: usize,
    /// Lowest index whose offset is identical to this one. Duplicate offsets
    /// alias one range; the aliasing is recorded, never collapsed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias_of: Option<usize>,
    #[serde(rename = "raw_b64", serialize_with = "serialize_b64")]
    pub raw: &'a [u8],
    #[serde(skip_serializing_if = "Option::is_none", flatten)]
    pub body: Option<Body<'a>>,
}

/// Bytes between the header and payload end that no packet covers, preserved for exact reconstruction.
#[derive(Debug, Clone, Serialize)]
pub struct Gap<'a> {
    pub offset: usize,
    pub size: usize,
    #[serde(rename = "bytes_b64", serialize_with = "serialize_b64")]
    pub bytes: &'a [u8],
}

#[derive(Debug, Clone, Serialize)]
pub struct Rmf<'a> {
    pub format: &'static str,
    pub version_magic: &'static str,
    pub header: Header<'a>,
    pub packets: Vec<Packet<'a>>,
    pub gaps: Vec<Gap<'a>>,
    pub trailing_offset: usize,
    #[serde(rename = "trailing_b64", serialize_with = "serialize_b64")]
    pub trailing: &'a [u8],
    /// Non-fatal structural observations; an empty list is the ordinary case.
    pub diagnostics: Vec<String>,
    /// Header words and offset-table slots the engine reads at or past the
    /// end of this payload. Empty for every shipped file. See [`Rmf::parse`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reads_past_payload: Vec<String>,
}

/// Offset of the first `RMF1` magic, for inputs that carry a prefix.
pub fn find_magic(data: &[u8]) -> Option<usize> {
    data.windows(MAGIC.len()).position(|window| window == MAGIC)
}

impl<'a> Rmf<'a> {
    /// The engine never bounds a header read by the payload size.
    /// `CTalk::AttachData` (`0x002EC790`) checks only the magic and the
    /// version word (`0x002EC900`-`0x002EC940`); `GetPacketAddress`
    /// (`0x002EB180`) reads the count at `+0x10` and the one table slot it is
    /// asked for (`0x002EB1D4`-`0x002EB1F8`); `RmfStart` reads `+0x08`, and
    /// `+0x0C`/`+0x14` when that is non-zero (`0x002EC270`-`0x002EC2C8`).
    /// A word or slot past the end of `data` is therefore read from whatever
    /// memory follows the loaded buffer. For an event script that is the
    /// heap: `GetScriptAddress` decodes the script into an exact-size
    /// `operator new[]` block (`0x002C6134`-`0x002C6188`), so the bytes after
    /// it are allocator padding and the next block's header, which no file
    /// determines. Each such word reads as zero and each such slot as an
    /// absent packet, so no packet resolves there: `GetPacketAddress`'s NULL,
    /// on which `RmfStart` opens no window. Every one is listed in
    /// [`Rmf::reads_past_payload`]; nothing is refused for it.
    pub fn parse(
        data: &'a [u8],
        options: Options,
        limits: Limits,
        glyphs: &GlyphTable,
    ) -> io::Result<Self> {
        if data.len() > limits.max_payload_bytes {
            return Err(invalid("RMF payload exceeds its byte budget"));
        }
        let reader = Reader::new(data);
        if reader.bytes(0, 4).map_err(read_error)? != MAGIC {
            return Err(invalid(
                "input must be a decompressed payload beginning RMF1",
            ));
        }
        let table_base = options.table_base.offset();
        let mut reads_past_payload = Vec::new();
        let mut read = |at: usize, name: &str| header_word(data, at, name, &mut reads_past_payload);
        let unknown_04 = read(0x04, "the version word");
        let unknown_08 = read(0x08, "the local glyph block flag");
        let unknown_0c = read(0x0c, "the local glyph block offset");
        let packet_count = read(0x10, "the packet count; no packet resolves");
        let unknown_14 = match options.table_base {
            TableBase::English => Some(read(0x14, "the second local glyph block word")),
            TableBase::Japanese => None,
        };
        let count = usize::try_from(packet_count).map_err(|_| invalid("packet count overflow"))?;
        // Only the slots the payload holds are read here; the engine reads one
        // slot per lookup and never compares the count with the file.
        let slots = count.min(data.len().saturating_sub(table_base) / 4);
        if slots > limits.max_packets {
            return Err(invalid("RMF packet count exceeds its budget"));
        }
        if slots < count {
            reads_past_payload.push(format!(
                "packet offset table slots {slots}..{count} lie past the {}-byte payload; \
                 each reads as an absent packet",
                data.len()
            ));
        }
        let table_end = table_base + slots * 4;

        let mut offsets = Vec::new();
        offsets.try_reserve(slots).map_err(io::Error::other)?;
        for index in 0..slots {
            offsets.push(reader.u32(table_base + index * 4).map_err(read_error)?);
        }
        let mut diagnostics = Vec::new();
        for (index, &offset) in offsets.iter().enumerate() {
            if offset == MISSING_PACKET {
                continue;
            }
            if usize::try_from(offset).is_ok_and(|offset| offset <= data.len()) {
                if usize::try_from(offset).is_ok_and(|offset| offset < table_end) {
                    diagnostics.push(format!(
                        "packet {index} offset {offset:#x} lies inside the header"
                    ));
                }
                continue;
            }
            return Err(invalid(format!(
                "packet {index} offset {offset:#x} lies past the {} byte payload",
                data.len()
            )));
        }

        let header = Header {
            table_base: options.table_base,
            unknown_04,
            unknown_08,
            unknown_0c,
            packet_count,
            unknown_14,
            packet_offsets: offsets.clone(),
            table_end,
            raw: data
                .get(..table_end.min(data.len()))
                .ok_or_else(|| invalid("short header"))?,
        };

        let payload_end = match options.packet_end {
            PacketEnd::PayloadEnd => data.len(),
            PacketEnd::LocalGlyphBlock => local_glyph_block(data, &header).unwrap_or(data.len()),
        };

        let mut present: Vec<u32> = offsets
            .iter()
            .copied()
            .filter(|&offset| offset != MISSING_PACKET)
            .collect();
        present.sort_unstable();
        present.dedup();

        // Lowest index per offset, so recording the aliasing stays linear even
        // for a file that declares tens of thousands of packets.
        let mut first_index: BTreeMap<u32, usize> = BTreeMap::new();
        for (index, &offset) in offsets.iter().enumerate() {
            first_index.entry(offset).or_insert(index);
        }
        let mut packets = Vec::new();
        packets.try_reserve(slots).map_err(io::Error::other)?;
        let mut covered = vec![false; data.len()];
        for (index, &offset) in offsets.iter().enumerate() {
            if offset == MISSING_PACKET {
                packets.push(Packet {
                    index,
                    offset: None,
                    end: None,
                    size: 0,
                    alias_of: None,
                    raw: &[],
                    body: None,
                });
                continue;
            }
            let start = usize::try_from(offset).map_err(|_| invalid("packet offset overflow"))?;
            let end = present
                .get(present.partition_point(|&candidate| candidate <= offset))
                .copied()
                .map(|candidate| usize::try_from(candidate).unwrap_or(payload_end))
                .unwrap_or(payload_end)
                .max(start)
                .min(data.len());
            let raw = data
                .get(start..end)
                .ok_or_else(|| invalid("packet range outside payload"))?;
            if let Some(flags) = covered.get_mut(start..end) {
                flags.fill(true);
            }
            let alias_of = first_index
                .get(&offset)
                .copied()
                .filter(|&first| first != index);
            let body = parse_body(raw, &limits, glyphs)?;
            packets.push(Packet {
                index,
                offset: Some(offset),
                end: u32::try_from(end).ok(),
                size: raw.len(),
                alias_of,
                raw,
                body,
            });
        }

        let scan_start = table_end.min(data.len());
        let last_covered = covered
            .iter()
            .rposition(|&flag| flag)
            .map_or(scan_start, |index| index + 1)
            .max(scan_start);
        let mut gaps = Vec::new();
        let mut cursor = scan_start;
        while cursor < last_covered {
            if covered.get(cursor).copied().unwrap_or(true) {
                cursor += 1;
                continue;
            }
            let start = cursor;
            while cursor < last_covered && !covered.get(cursor).copied().unwrap_or(true) {
                cursor += 1;
            }
            let bytes = data
                .get(start..cursor)
                .ok_or_else(|| invalid("gap outside payload"))?;
            gaps.push(Gap {
                offset: start,
                size: bytes.len(),
                bytes,
            });
        }
        let trailing = data
            .get(last_covered..)
            .ok_or_else(|| invalid("trailing bytes outside payload"))?;

        Ok(Self {
            format: "RMF",
            version_magic: "RMF1",
            header,
            packets,
            gaps,
            trailing_offset: last_covered,
            trailing,
            diagnostics,
            reads_past_payload,
        })
    }

    /// Rebuild the exact input bytes from the preserved parts.
    pub fn reconstruct(&self) -> io::Result<Vec<u8>> {
        let mut length = self.header.raw.len();
        for packet in &self.packets {
            if let Some(offset) = packet.offset {
                let start = usize::try_from(offset).map_err(|_| invalid("offset overflow"))?;
                length = length.max(start.saturating_add(packet.raw.len()));
            }
        }
        for gap in &self.gaps {
            length = length.max(gap.offset.saturating_add(gap.size));
        }
        length = length.max(self.trailing_offset.saturating_add(self.trailing.len()));
        let mut out = Vec::new();
        out.try_reserve_exact(length).map_err(io::Error::other)?;
        out.resize(length, 0);
        let mut place = |offset: usize, bytes: &[u8]| -> io::Result<()> {
            let end = offset
                .checked_add(bytes.len())
                .ok_or_else(|| invalid("reconstruction overflow"))?;
            out.get_mut(offset..end)
                .ok_or_else(|| invalid("reconstruction range outside buffer"))?
                .copy_from_slice(bytes);
            Ok(())
        };
        place(0, self.header.raw)?;
        for gap in &self.gaps {
            place(gap.offset, gap.bytes)?;
        }
        for packet in &self.packets {
            if let Some(offset) = packet.offset {
                let start = usize::try_from(offset).map_err(|_| invalid("offset overflow"))?;
                place(start, packet.raw)?;
            }
        }
        place(self.trailing_offset, self.trailing)?;
        Ok(out)
    }
}

/// One little-endian header word, or zero with a note when any of its bytes
/// lies past the payload (see [`Rmf::parse`]).
fn header_word(data: &[u8], at: usize, name: &str, past: &mut Vec<String>) -> u32 {
    match data.get(at..at + 4) {
        Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]),
        _ => {
            past.push(format!(
                "header word {at:#04x} ({name}) lies past the {}-byte payload and reads as zero",
                data.len()
            ));
            0
        }
    }
}

fn local_glyph_block(data: &[u8], header: &Header<'_>) -> Option<usize> {
    if header.unknown_08 == 0 {
        return None;
    }
    let offset = usize::try_from(header.unknown_0c).ok()?;
    if offset > data.len() {
        return None;
    }
    if data.get(offset..offset.checked_add(3)?) == Some(b"SLZ") {
        return None;
    }
    Some(offset)
}

fn parse_body<'a>(
    raw: &'a [u8],
    limits: &Limits,
    glyphs: &GlyphTable,
) -> io::Result<Option<Body<'a>>> {
    if raw.len() < 8 {
        return Ok(None);
    }
    let reader = Reader::new(raw);
    let word_00 = reader.u32(0).map_err(read_error)?;
    let table_count = reader.u32(4).map_err(read_error)?;
    let entries =
        usize::try_from(table_count).map_err(|_| invalid("packet table count overflow"))?;
    // `RmfStart` (`0x002EC450`-`0x002EC464`) and `RmfStartSimple`
    // (`0x002EC0B8`-`0x002EC0D8`) put the stream at `packet + 8 + (count << 2)`
    // with 32-bit `sll`/`addu` and never compare the count with the packet,
    // so no count is refused: a table that does not fit is not read, and the
    // stream is wherever that sum lands.
    let stream_offset = usize::try_from(8u32.wrapping_add(table_count.wrapping_mul(4)))
        .map_err(|_| invalid("packet stream offset overflow"))?;
    let table_complete = u64::from(table_count) * 4 + 8 <= raw.len() as u64;
    let mut table = Vec::new();
    if table_complete {
        table.try_reserve(entries).map_err(io::Error::other)?;
        for index in 0..entries {
            table.push(reader.u32(8 + index * 4).map_err(read_error)?);
        }
    }
    let (first_record, tokens) = match raw.get(stream_offset..) {
        Some(stream) if !stream.is_empty() => {
            let window = stream.get(..stream.len().min(16)).unwrap_or(stream);
            let dispatch = dispatch_index(window);
            let first = FirstRecord {
                offset: stream_offset,
                bytes: window,
                dispatch_index: dispatch,
                text_name: text_record_name(window),
                callback_name: dispatch.map(callback_name),
            };
            let mut budget = limits.max_tokens;
            let tokens = decode_tokens(stream, stream_offset, glyphs, limits, 0, &mut budget)?;
            (Some(first), Some(tokens))
        }
        _ => (None, None),
    };
    Ok(Some(Body {
        word_00,
        table_count,
        table,
        table_complete,
        command_stream_offset: stream_offset,
        first_record,
        tokens,
    }))
}

/// Walk one command stream.
///
/// The glyph table is consulted first, exactly as the legacy inspector does;
/// otherwise a low byte below `RECORD_LOW_BYTE_MAX` starts a record of
/// `2 + 2 * (second_byte >> 4)` bytes, and anything else is a raw word. A record
/// cut short by the end of the stream is retained with `truncated` set and its
/// `declared_size` reported, and the walk stops there.
pub fn decode_tokens<'a>(
    stream: &'a [u8],
    base_offset: usize,
    glyphs: &GlyphTable,
    limits: &Limits,
    depth: usize,
    budget: &mut usize,
) -> io::Result<Vec<Token<'a>>> {
    if depth > limits.max_sentence_depth {
        return Err(invalid("sentence payloads exceed their nesting budget"));
    }
    let mut tokens = Vec::new();
    let mut pos = 0usize;
    while pos < stream.len() {
        if *budget == 0 {
            return Err(invalid("command stream exceeds its token budget"));
        }
        *budget -= 1;
        let absolute = base_offset
            .checked_add(pos)
            .ok_or_else(|| invalid("token offset overflow"))?;
        let Some(word) = word_at(stream, pos) else {
            let raw = stream.get(pos..).unwrap_or(&[]);
            tokens.push(Token::TrailingByte(TrailingByte {
                offset: absolute,
                size: raw.len(),
                raw,
            }));
            break;
        };
        let first = word as u8;
        if let Some(text) = glyphs.get(word) {
            let raw = stream.get(pos..pos + 2).unwrap_or(&[]);
            tokens.push(Token::Glyph(Glyph {
                offset: absolute,
                size: 2,
                word,
                text: text.to_owned(),
                glyph_source: glyph_source(word),
                shadows_record: first < RECORD_LOW_BYTE_MAX,
                raw,
            }));
            pos += 2;
            continue;
        }
        if first < RECORD_LOW_BYTE_MAX {
            let second = (word >> 8) as u8;
            let payload_words = (second >> 4) & 0x0f;
            let declared_size = 2 + usize::from(payload_words) * 2;
            let available = stream.len() - pos;
            let raw = stream
                .get(pos..pos + declared_size.min(available))
                .unwrap_or(&[]);
            let truncated = raw.len() < declared_size;
            let dispatch = dispatch_index(raw);
            let text_name = text_record_name(raw);
            let record = Record {
                offset: absolute,
                size: raw.len(),
                opcode: first,
                subcode: second,
                payload_words,
                declared_size,
                truncated,
                dispatch_index: dispatch,
                callback_name: dispatch.map(callback_name),
                text_name,
                text_fields: decode_text_fields(raw, text_name),
                callback_fields: decode_callback_fields(
                    raw, absolute, dispatch, glyphs, limits, depth, budget,
                )?,
                raw,
            };
            tokens.push(Token::Record(record));
            pos += raw.len();
            if truncated {
                break;
            }
            continue;
        }
        let raw = stream.get(pos..pos + 2).unwrap_or(&[]);
        tokens.push(Token::Word(WordToken {
            offset: absolute,
            size: 2,
            word,
            glyph_source: glyph_source(word),
            raw,
        }));
        pos += 2;
    }
    Ok(tokens)
}

fn decode_text_fields<'a>(raw: &[u8], name: Option<&'static str>) -> FieldMap<'a> {
    let mut fields = FieldMap::default();
    let Some(name) = name else {
        return fields;
    };
    match name {
        "LineColor" | "ShadowColor" => {
            fields.put_text("rgba_or_raw_hex", hex_plain(raw.get(2..).unwrap_or(&[])));
            if raw == [0x02, 0x20, 0x6a, 0x69, 0x5f, 0x80] {
                fields.put_flag("auto", true);
            }
        }
        "Dimensions" if raw.len() >= 6 => {
            fields.put_u8("width", raw, 3);
            fields.put_u8("height", raw, 5);
            fields.put_words(
                "raw_words",
                [word_at(raw, 2), word_at(raw, 4)]
                    .into_iter()
                    .flatten()
                    .collect(),
            );
        }
        "Position" if raw.len() >= 6 => {
            fields.put_i16("x", raw, 2);
            fields.put_i16("y", raw, 4);
        }
        "TextSpeed" if raw.len() >= 4 => fields.put_u8("speed", raw, 3),
        "BustupSpeaker" if raw.len() >= 6 => {
            fields.put_u16("character_index", raw, 2);
            let mode = word_at(raw, 4).unwrap_or(0);
            fields.put_flag("bustup", mode == 0);
            fields.put_u16("speaker_mode", raw, 4);
        }
        "Expression" if raw.len() >= 6 => {
            fields.put_u16("character_index", raw, 2);
            fields.put_u16("expression", raw, 4);
        }
        "NameWindow" if raw.len() >= 10 => {
            fields.put_u16("character_index", raw, 2);
            fields.put_u16("name_mode", raw, 4);
            fields.put_i16("name_height", raw, 6);
            fields.put_u16("custom_name", raw, 8);
        }
        "Wait" if raw.len() >= 4 => {
            fields.put_i16("duration", raw, 2);
            if raw.len() >= 6 {
                fields.put_u16("wait_mode", raw, 4);
                fields.put_flag("wait_dialogue", word_at(raw, 4) == Some(2));
            }
        }
        "Choice" if raw.len() >= 6 => fields.put_u16("choice_count", raw, 4),
        "Sentence" if raw.len() >= 6 => {
            fields.put_u16("flags", raw, 2);
            fields.put_u16("visible_char_count", raw, 4);
        }
        "Voice" if raw.len() >= 6 => fields.put_u16("voice", raw, 4),
        "RubyStart" | "RubyEnd" | "Opcode0501" | "Opcode06" => {
            fields.put_text("payload_hex", hex_plain(raw.get(2..).unwrap_or(&[])));
        }
        _ => {}
    }
    fields
}

fn decode_callback_fields<'a>(
    raw: &'a [u8],
    absolute: usize,
    dispatch: Option<u8>,
    glyphs: &GlyphTable,
    limits: &Limits,
    depth: usize,
    budget: &mut usize,
) -> io::Result<FieldMap<'a>> {
    let mut fields = FieldMap::default();
    let Some(dispatch) = dispatch else {
        return Ok(fields);
    };
    match dispatch {
        0x06 => fields.put_u16("signal", raw, 2),
        0x10 => {
            fields.put_u16("speaker_slot_raw", raw, 2);
            fields.put_u16("speaker_mode", raw, 4);
        }
        0x11 => {
            fields.put_u16("bup_slot_raw", raw, 2);
            fields.put_u8("visible_mode", raw, 4);
        }
        0x12 | 0x13 => fields.put_u16("bup_slot_raw", raw, 2),
        0x14 => {
            fields.put_u16("bup_slot_raw", raw, 2);
            fields.put_u8("face_id", raw, 4);
            fields.put_u8("face_mode", raw, 5);
        }
        0x15 => {
            fields.put_u16("bup_slot_raw", raw, 2);
            fields.put_u16("speak_flags", raw, 4);
        }
        0x16 => {
            fields.put_u16("bup_slot_raw", raw, 2);
            fields.put_u8("cycle_a", raw, 4);
            fields.put_u8("cycle_b", raw, 5);
        }
        0x17 => {
            fields.put_u16("bup_slot_raw", raw, 2);
            fields.put_u8("emotion_flags", raw, 4);
            fields.put_i16("emotion_delta", raw, 5);
        }
        0x1a => {
            fields.put_u16("bup_slot_raw", raw, 2);
            fields.put_u8("eye_target", raw, 4);
            fields.put_u8("eye_time", raw, 5);
            fields.put_u8("eye_x", raw, 6);
            fields.put_u8("eye_y", raw, 7);
        }
        0x1c => {
            fields.put_u16("bup_slot_raw", raw, 2);
            fields.put_u8("eye_number", raw, 4);
        }
        0x1d => {
            fields.put_u16("bup_slot_raw", raw, 2);
            fields.put_u16("release_count", raw, 4);
        }
        0x1e => {
            fields.put_u16("speaker_slot_raw", raw, 2);
            fields.put_u8("window_mode_flags", raw, 4);
            fields.put_u16("field_06", raw, 6);
            fields.put_u16("field_08", raw, 8);
        }
        0x20 => {
            fields.put_u16("time", raw, 2);
            fields.put_u16("flags", raw, 4);
        }
        0x22 | 0x24 => {
            fields.put_u16("time", raw, 2);
            fields.put_u8("selection_count", raw, 4);
        }
        0x23 => fields.put_u8("enabled", raw, 2),
        0x25 => {
            fields.put_u16("flags", raw, 2);
            fields.put_u16("visible_char_count", raw, 4);
            if let Some(payload) = raw.get(6..).filter(|payload| !payload.is_empty()) {
                let tokens = decode_tokens(
                    payload,
                    absolute.saturating_add(6),
                    glyphs,
                    limits,
                    depth + 1,
                    budget,
                )?;
                fields.put_tokens("payload_tokens", tokens);
            }
        }
        0x26 => {
            fields.put_u8("proper_count", raw, 1);
            let count = usize::from(raw.get(1).copied().unwrap_or(0));
            let end = 2usize
                .checked_add(count * 2)
                .unwrap_or(raw.len())
                .min(raw.len());
            let payload = raw.get(2..end).unwrap_or(&[]);
            fields.put_words(
                "proper_words",
                payload
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&pair| u16::from_le_bytes(pair))
                    .collect(),
            );
        }
        0x27 => {
            fields.put_u8("jump_mode", raw, 2);
            for (name, at) in [
                ("field_04", 4),
                ("field_06", 6),
                ("field_08", 8),
                ("field_0a", 0x0a),
                ("field_0c", 0x0c),
                ("field_0e", 0x0e),
            ] {
                fields.put_u16(name, raw, at);
            }
        }
        0x28 => {
            fields.put_u8("sound_slot", raw, 2);
            fields.put_u16("sound_id", raw, 4);
        }
        _ => {}
    }
    Ok(fields)
}

// -------------------------------------------------------------- inspection --

/// A guessed run of consecutive glyph words. Inspection output only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TextRun {
    pub offset: usize,
    pub byte_length: usize,
    pub text: String,
    pub words: Vec<u16>,
}

/// Heuristic text-run discovery, ported from the legacy decoder unchanged: scan
/// both byte alignments, keep runs of at least `min_chars` recognised glyphs,
/// sort by offset then descending length and drop overlapping guesses.
///
/// This is an inspection aid. It is **not** message semantics: the engine reads
/// the command stream, which says exactly where text is, and a run found here
/// may be any other structure that happens to look like glyph ids.
pub fn inspect_text_runs(data: &[u8], glyphs: &GlyphTable, min_chars: usize) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = Vec::new();
    for alignment in 0..2usize {
        let mut start: Option<usize> = None;
        let mut text = String::new();
        let mut words: Vec<u16> = Vec::new();
        let mut offset = alignment;
        while offset + 2 <= data.len() {
            let word = word_at(data, offset).unwrap_or(0);
            match glyphs.get(word) {
                Some(character) => {
                    if start.is_none() {
                        start = Some(offset);
                    }
                    text.push_str(character);
                    words.push(word);
                }
                None => {
                    if let Some(begin) = start
                        && words.len() >= min_chars
                    {
                        runs.push(TextRun {
                            offset: begin,
                            byte_length: offset - begin,
                            text: std::mem::take(&mut text),
                            words: std::mem::take(&mut words),
                        });
                    }
                    start = None;
                    text.clear();
                    words.clear();
                }
            }
            offset += 2;
        }
        if let Some(begin) = start
            && words.len() >= min_chars
        {
            runs.push(TextRun {
                offset: begin,
                byte_length: data.len() - begin,
                text: std::mem::take(&mut text),
                words: std::mem::take(&mut words),
            });
        }
    }
    runs.sort_by(|left, right| {
        left.offset
            .cmp(&right.offset)
            .then(right.byte_length.cmp(&left.byte_length))
    });
    let mut covered = vec![false; data.len()];
    let mut kept = Vec::new();
    for run in runs {
        let end = run.offset.saturating_add(run.byte_length).min(data.len());
        let overlaps = covered
            .get(run.offset..end)
            .is_none_or(|span| span.iter().any(|&flag| flag));
        if overlaps {
            continue;
        }
        if let Some(span) = covered.get_mut(run.offset..end) {
            span.fill(true);
        }
        kept.push(run);
    }
    kept
}

#[cfg(test)]
#[path = "../tests/unit/rmf/tests.rs"]
mod tests;
