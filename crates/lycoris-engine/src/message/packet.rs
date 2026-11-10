use super::layout::{
    Dimensions, GlyphMetrics, LaidPage, PageStyle, SavedTextState, layout_page,
    layout_page_dropping,
};
use super::tokens::{Token, walk_tokens};
use crate::message::MessageDiagnostic;
use std::io;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SpeakerEntry {
    pub character: u16,
    pub variant: u16,
}

pub const CHARACTER_ABSTRACTION_BASE: u16 = 0x26AC;

/// `RmfStart` refuses a packet whose speaker-count byte is this or more,
/// before it reads any speaker (`sltiu at, s7, 0xb` at `0x002EC304`).
pub const MAX_SPEAKERS: u32 = 11;

/// The decoded per-page records `_split_pages` would report, none of which the
/// layout needs.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PageRecords {
    pub speaker_selector: Option<u16>,

    pub speaker_mode: Option<u16>,

    pub face: Option<(u8, u8)>,

    pub name_mode: Option<u16>,
    pub name_y: Option<i16>,
    pub name_message: Option<u16>,

    pub voice: Option<(u8, u16)>,

    pub wait: Option<(u16, u16)>,

    pub signals: Vec<u16>,
    /// True when the page carries a `0F 24` / `0F 62` selection record.
    pub selection: bool,
}

/// One `0F x5` page.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PageSpec {
    pub index: usize,
    /// Byte offset of the `0F x5` record inside the packet.
    pub offset: usize,

    pub flags: u16,
    /// `0F x5` `+4`, the page's own glyph count.
    pub glyph_count: u16,
    /// Index of the sentence record in the packet's token vector.
    pub record: usize,
    /// The page's body tokens, exclusive of its own sentence record.
    pub tokens: Range<usize>,

    pub style: PageStyle,
    pub records: PageRecords,
}

impl PageSpec {
    #[must_use]
    pub fn auto_centres(&self) -> bool {
        self.flags & 3 != 0
    }
}

/// A packet ready to be played or laid out.
#[derive(Debug, Clone)]
pub struct MessagePacket<'a> {
    pub index: usize,
    /// The packet's own bytes, header included.
    ///
    /// Selection option strings stay here, while `tokens` follows the
    /// message stream around them to the native continuation offset.
    pub raw: &'a [u8],
    /// `packet+0x00`.
    pub glyph_count: u32,
    /// `packet+0x04` as stored. `RmfStart` keeps only its low byte for the
    /// speaker loop and refuses 11 or more ([`MAX_SPEAKERS`]); the stream
    /// offset uses the whole word.
    pub speaker_word: u32,
    /// The entries `RmfStart` reads: the low byte of `speaker_word`, as far
    /// as the packet's bytes go.
    pub speakers: Vec<SpeakerEntry>,
    /// `8 + (speaker_word << 2)` in 32-bit arithmetic; past the packet when
    /// the stream lies outside it.
    pub stream_offset: usize,
    pub tokens: Vec<Token<'a>>,
    pub pages: Vec<PageSpec>,

    pub preamble: Range<usize>,
    pub diagnostics: Vec<MessageDiagnostic>,
}

impl<'a> MessagePacket<'a> {
    pub fn parse(
        index: usize,
        raw: &'a [u8],
        initial: PageStyle,
        max_tokens: usize,
    ) -> io::Result<Self> {
        Self::parse_stream(index, raw, initial, max_tokens, None)
    }

    /// [`Self::parse`] with the record walk started at `stream` rather than
    /// the header's stream offset. `CTalk::_CbJump` (USA 2F1728) stores its
    /// target address in MES_DATA+0x34, and the text reader decodes records
    /// from there whether or not the header's walk has a record boundary at
    /// that byte.
    pub fn parse_stream(
        index: usize,
        raw: &'a [u8],
        initial: PageStyle,
        max_tokens: usize,
        stream: Option<usize>,
    ) -> io::Result<Self> {
        let mut packet = Self {
            index,
            raw,
            glyph_count: 0,
            speaker_word: 0,
            speakers: Vec::new(),
            stream_offset: 0,
            tokens: Vec::new(),
            pages: Vec::new(),
            preamble: 0..0,
            diagnostics: Vec::new(),
        };
        if raw.len() < 8 {
            return Ok(packet);
        }
        packet.glyph_count = word(raw, 0)?;
        let count = word(raw, 4)?;
        packet.speaker_word = count;
        // `RmfStart` stores the count with `sb` and loops over the byte it
        // reads back (`0x002EC2F8`-`0x002EC444`), then finds the stream at
        // `packet + 8 + (count << 2)` with 32-bit `sll`/`addu`
        // (`0x002EC450`-`0x002EC464`; `RmfStartSimple` `0x002EC0B8`-
        // `0x002EC0D8`). Neither compares the count with the packet, so no
        // count is refused here.
        let speakers = usize::from(count.to_le_bytes()[0]);
        packet
            .speakers
            .try_reserve_exact(speakers.min(raw.len() / 4))
            .map_err(io::Error::other)?;
        for entry in 0..speakers {
            let at = 8 + entry * 4;
            let (Ok(character), Ok(variant)) = (half(raw, at), half(raw, at + 2)) else {
                break;
            };
            packet.speakers.push(SpeakerEntry { character, variant });
        }
        let stream_offset =
            usize::try_from(8u32.wrapping_add(count.wrapping_mul(4))).map_err(io::Error::other)?;
        packet.stream_offset = stream_offset;
        if stream_offset > raw.len() {
            // Memory this packet does not hold: for a mid-stream offset like
            // ReMiX `999/3`'s, tens of megabytes away. No token is read from
            // it, so the packet is empty and `start` opens no window.
            packet
                .diagnostics
                .push(MessageDiagnostic::StreamOutsidePacket {
                    code: "message.packet.stream_outside",
                    packet: index,
                    speaker_word: count,
                    packet_bytes: raw.len(),
                });
        }
        packet.tokens = walk_message_tokens(raw, stream.unwrap_or(stream_offset), max_tokens)?;
        for token in &packet.tokens {
            if token.truncated() {
                packet.diagnostics.push(MessageDiagnostic::RecordTruncated {
                    code: "message.record.truncated",
                    offset: token.offset,
                    declared_size: 2 + usize::from((token.subcode().unwrap_or(0) >> 4) & 0x0f) * 2,
                    available: token.raw.len(),
                });
            }
        }
        packet.split_pages(initial);
        Ok(packet)
    }

    pub fn proper_tokens(&self) -> io::Result<Vec<Token<'a>>> {
        let mut out: Vec<Token<'a>> = self
            .tokens
            .iter()
            .copied()
            .filter(|token| token.dispatch() == Some(0x26))
            .collect();
        for choice in self
            .tokens
            .iter()
            .filter(|token| token.dispatch() == Some(0x24))
        {
            let after = choice.offset + choice.raw.len();
            let count = usize::from(choice.byte(4).unwrap_or(0) & super::balloon::COUNT_MASK);
            let (options, _) = super::balloon::read_options(self.raw, after, count);
            for range in options {
                let bytes = self.raw.get(range.clone()).unwrap_or_default();
                out.extend(
                    walk_tokens(bytes, range.start, 16_384)?
                        .into_iter()
                        .filter(|token| token.dispatch() == Some(0x26)),
                );
            }
        }
        Ok(out)
    }

    #[must_use]
    pub fn empty(&self) -> bool {
        self.pages.is_empty() && !self.tokens.iter().any(|token| token.glyph().is_some())
    }

    #[must_use]
    pub fn starts_with_sentence(&self) -> bool {
        match self.tokens.first() {
            None => true,
            Some(token) => token.opcode() == Some(0x00) || token.dispatch() == Some(0x25),
        }
    }

    /// Lay one page out at `origin`.
    #[must_use]
    pub fn layout(
        &self,
        page: usize,
        origin: [i32; 2],
        metrics: &dyn GlyphMetrics,
    ) -> Option<LaidPage> {
        let spec = self.pages.get(page)?;
        let tokens = self.tokens.get(spec.tokens.clone())?;
        Some(layout_page(tokens, spec.style, origin, metrics))
    }

    #[must_use]
    pub fn layout_with_proper(
        &self,
        page: usize,
        origin: [i32; 2],
        metrics: &dyn GlyphMetrics,
        proper: &std::collections::BTreeMap<usize, Vec<u16>>,
    ) -> Option<LaidPage> {
        self.layout_span_with_proper(
            page..=page,
            origin,
            metrics,
            proper,
            &std::collections::BTreeSet::new(),
        )
    }

    /// The tokens from the first page's body to the last page's end laid as
    /// one `_MES_DATA` runs them, in the first page's style, with the glyphs
    /// at `dropped` draw indices laid as `PutText` lays a glyph with no cell.
    /// More than one page is the console's message that kept the stream when
    /// `_CbSentence` found no slot for the next page (USA2F1C00..2F1C0C:
    /// result 0xFF, the old message reads on past the sentence record).
    #[must_use]
    pub fn layout_span_with_proper(
        &self,
        pages: std::ops::RangeInclusive<usize>,
        origin: [i32; 2],
        metrics: &dyn GlyphMetrics,
        proper: &std::collections::BTreeMap<usize, Vec<u16>>,
        dropped: &std::collections::BTreeSet<usize>,
    ) -> Option<LaidPage> {
        let spec = self.pages.get(*pages.start())?;
        let last = self.pages.get(*pages.end())?;
        let range = spec.tokens.start..last.tokens.end.max(spec.tokens.start);
        let source = self.tokens.get(range)?;
        let generated: Vec<[u8; 2]> = source
            .iter()
            .flat_map(|token| {
                proper
                    .get(&token.offset)
                    .filter(|_| token.dispatch() == Some(0x26))
                    .into_iter()
                    .flatten()
                    .map(|word| word.to_le_bytes())
            })
            .collect();
        let mut tokens = Vec::with_capacity(source.len() + generated.len());
        let mut index = 0;
        for token in source {
            if token.dispatch() == Some(0x26)
                && let Some(words) = proper.get(&token.offset)
            {
                for _ in words {
                    let raw = &generated[index];
                    tokens.push(Token {
                        offset: token.offset,
                        raw,
                        kind: if *raw == [1, 0] {
                            super::tokens::TokenKind::Record {
                                opcode: 1,
                                subcode: 0,
                                dispatch: 1,
                                truncated: false,
                            }
                        } else {
                            super::tokens::TokenKind::Glyph(u16::from_le_bytes(*raw))
                        },
                    });
                    index += 1;
                }
            } else {
                tokens.push(*token);
            }
        }
        Some(layout_page_dropping(
            &tokens, spec.style, origin, metrics, dropped,
        ))
    }

    #[must_use]
    pub fn simple_page(
        &self,
        origin: [i32; 2],
        dimensions: Dimensions,
        metrics: &dyn GlyphMetrics,
    ) -> LaidPage {
        self.simple_page_with_style(
            origin,
            PageStyle {
                speed: 0,
                dimensions,
                ..PageStyle::default()
            },
            metrics,
        )
    }

    #[must_use]
    pub fn simple_page_with_style(
        &self,
        origin: [i32; 2],
        mut style: PageStyle,
        metrics: &dyn GlyphMetrics,
    ) -> LaidPage {
        let end = self
            .tokens
            .iter()
            .position(Token::is_end)
            .unwrap_or(self.tokens.len());
        style.speed = 0;
        layout_page(
            self.tokens.get(..end).unwrap_or_default(),
            style,
            origin,
            metrics,
        )
    }

    /// [`Self::simple_page_with_style`] with the glyphs at `dropped` draw
    /// indices laid as `PutText` lays a glyph that found no cell (no sprite,
    /// the pen moved one glyph box, USA2B9408 -> 2B9850..2B9860).
    #[must_use]
    pub fn simple_page_dropping(
        &self,
        origin: [i32; 2],
        mut style: PageStyle,
        metrics: &dyn GlyphMetrics,
        dropped: &std::collections::BTreeSet<usize>,
    ) -> LaidPage {
        let end = self
            .tokens
            .iter()
            .position(Token::is_end)
            .unwrap_or(self.tokens.len());
        style.speed = 0;
        layout_page_dropping(
            self.tokens.get(..end).unwrap_or_default(),
            style,
            origin,
            metrics,
            dropped,
        )
    }

    #[must_use]
    pub fn speaker(&self, selector: u16) -> Option<(usize, SpeakerEntry)> {
        if selector == 0 {
            return None;
        }
        let index = usize::from(selector.wrapping_sub(1) & 0xFF);
        self.speakers.get(index).map(|entry| (index, *entry))
    }

    fn split_pages(&mut self, initial: PageStyle) {
        let mut style = initial;
        let mut saved: Option<SavedTextState> = None;
        let mut current: Option<usize> = None;
        let mut first_sentence: Option<usize> = None;
        for (index, token) in self.tokens.iter().enumerate() {
            if token.dispatch() == Some(0x25) {
                if let Some(page) = current
                    && let Some(spec) = self.pages.get_mut(page)
                {
                    spec.tokens.end = index;
                }
                if first_sentence.is_none() {
                    first_sentence = Some(index);
                }
                self.pages.push(PageSpec {
                    index: self.pages.len(),
                    offset: token.offset,
                    flags: token.half(2).unwrap_or(0),
                    glyph_count: token.half(4).unwrap_or(0),
                    record: index,
                    tokens: (index + 1)..self.tokens.len(),
                    style,
                    records: PageRecords::default(),
                });
                current = Some(self.pages.len() - 1);
                continue;
            }
            // Style records take effect in stream order and carry across pages,
            // because the new `_MES_DATA` inherits them from the template.
            if let (Some(opcode), Some(subcode)) = (token.opcode(), token.subcode()) {
                match (opcode, subcode) {
                    // PutText USA2B8FD0..2B9010 (jump table 3728BC; CTalk's
                    // command table entry 3 is the empty 2F32D0): any
                    // subcode, the low bit scaling the live size by the
                    // record's 4.12 factors.
                    (0x03, _) => {
                        if let (Some(width), Some(height)) = (token.half(2), token.half(4)) {
                            style.dimensions =
                                scaled_dimensions(style.dimensions, subcode, width, height);
                        }
                    }
                    (0x07, 0x10) => {
                        if let Some(speed) = token.half(2) {
                            style.speed = u32::from(speed);
                        }
                    }
                    (0x05, _) => style.font_page = (subcode & 0x0F) % 3,
                    (0x02, 0x20) => {
                        if let Some(colour) = raw_word(token, 2) {
                            style.colour = colour;
                        }
                    }
                    (0x02, 0x21) => {
                        if let Some(shadow) = raw_word(token, 2) {
                            style.shadow = shadow;
                        }
                    }
                    (0x09, subcode) if subcode & 1 == 0 => {
                        if let Some(mask) = token.half(2) {
                            saved = Some(SavedTextState::new(mask, style, [0, 0]));
                        }
                    }
                    (0x09, _) => {
                        if let Some(mask) = token.half(2)
                            && let Some(saved) = saved.take()
                        {
                            saved.restore_style(mask, &mut style);
                        }
                    }
                    _ => {}
                }
            }
        }
        self.preamble = 0..first_sentence.unwrap_or(self.tokens.len());
        for page in 0..self.pages.len() {
            let range = match self.pages.get(page) {
                Some(spec) => spec.tokens.clone(),
                None => continue,
            };
            let mut records = PageRecords::default();
            for token in self.tokens.get(range).unwrap_or_default() {
                let (Some(opcode), Some(subcode), Some(dispatch)) =
                    (token.opcode(), token.subcode(), token.dispatch())
                else {
                    continue;
                };
                match (opcode, dispatch) {
                    (0x06, _) => {
                        if let Some(value) = token.half(2) {
                            records.signals.push(value);
                        }
                    }
                    (_, 0x10) => {
                        records.speaker_selector = token.half(2);
                        records.speaker_mode = token.half(4);
                    }
                    (_, 0x14) => {
                        records.face = token
                            .half(4)
                            .map(|word| ((word & 0xFF) as u8, (word >> 8) as u8));
                    }
                    (_, 0x1E) => {
                        records.name_mode = token.half(4);
                        records.name_y = token.signed_half(6);
                        records.name_message = token.half(8);
                    }
                    (_, 0x28) => {
                        if let (Some(channel), Some(id)) = (token.byte(2), token.half(4)) {
                            records.voice = Some((channel, id));
                        }
                    }
                    (_, 0x20) => {
                        records.wait =
                            Some((token.half(2).unwrap_or(0), token.half(4).unwrap_or(0)));
                    }
                    (_, 0x22) | (_, 0x24) => records.selection = true,
                    _ => {
                        let _ = subcode;
                    }
                }
            }
            if let Some(spec) = self.pages.get_mut(page) {
                spec.records = records;
            }
        }
    }
}

fn walk_message_tokens<'a>(
    raw: &'a [u8],
    stream_offset: usize,
    max_tokens: usize,
) -> io::Result<Vec<Token<'a>>> {
    let mut out = Vec::new();
    let mut at = stream_offset;
    while at < raw.len() {
        let segment = walk_tokens(&raw[at..], at, max_tokens.saturating_sub(out.len()))?;
        let Some(choice_index) = segment
            .iter()
            .position(|token| token.dispatch() == Some(0x24))
        else {
            out.extend(segment);
            break;
        };
        let choice = segment[choice_index];
        let after = choice.offset + choice.raw.len();
        out.extend_from_slice(&segment[..=choice_index]);
        let count = usize::from(choice.byte(4).unwrap_or(0) & super::balloon::COUNT_MASK);
        let (_, resume) = super::balloon::read_options(raw, after, count);
        if resume < after || resume > raw.len() {
            return Err(invalid("selection continuation is outside its packet"));
        }
        if resume == after && count != 0 {
            // A truncated option has no valid continuation. The live handler
            // still reports the option bytes from raw and reaches stream end.
            break;
        }
        at = resume;
    }
    Ok(out)
}

/// PutText USA2B8FD0..2B9010: `03` with the low subcode bit clear stores the
/// record's two halfwords; with it set, `(record * live) >> 12` on each axis
/// (`mult`/`mult1` then `srl 0xc`, 32-bit).
#[must_use]
pub(super) fn scaled_dimensions(
    live: Dimensions,
    subcode: u8,
    width: u16,
    height: u16,
) -> Dimensions {
    if subcode & 1 == 0 {
        Dimensions { width, height }
    } else {
        Dimensions {
            width: ((u32::from(width) * u32::from(live.width)) >> 12) as u16,
            height: ((u32::from(height) * u32::from(live.height)) >> 12) as u16,
        }
    }
}

fn word(raw: &[u8], at: usize) -> io::Result<u32> {
    let bytes = raw
        .get(at..at + 4)
        .ok_or_else(|| invalid("packet header is shorter than eight bytes"))?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn half(raw: &[u8], at: usize) -> io::Result<u16> {
    let bytes = raw
        .get(at..at + 2)
        .ok_or_else(|| invalid("speaker entry outside the packet"))?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn raw_word(token: &Token<'_>, at: usize) -> Option<u32> {
    let bytes = token.raw.get(at..at + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
#[path = "../../tests/unit/message/packet/tests.rs"]
mod tests;
