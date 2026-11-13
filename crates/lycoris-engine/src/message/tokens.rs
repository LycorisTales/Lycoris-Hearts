use std::io;

/// `sltiu $at, $s1, 0x10`.
pub const RECORD_LOW_BYTE_MAX: u8 = 0x10;

/// What one stream token is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TokenKind {
    /// A drawn character id, the whole 16-bit word.
    Glyph(u16),
    /// A control record.
    Record {
        opcode: u8,
        /// `raw[1]`.
        subcode: u8,

        dispatch: u8,
        /// The record declared more bytes than the stream holds. The walk keeps
        /// the short record and stops, as the reader does.
        truncated: bool,
    },
}

/// One token, with its offset inside the packet and its raw bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token<'a> {
    /// Byte offset inside the packet, so it compares directly with the
    /// message's read position.
    pub offset: usize,
    pub raw: &'a [u8],
    pub kind: TokenKind,
}

impl<'a> Token<'a> {
    #[must_use]
    pub fn glyph(&self) -> Option<u16> {
        match self.kind {
            TokenKind::Glyph(word) => Some(word),
            TokenKind::Record { .. } => None,
        }
    }
    #[must_use]
    pub fn opcode(&self) -> Option<u8> {
        match self.kind {
            TokenKind::Record { opcode, .. } => Some(opcode),
            TokenKind::Glyph(_) => None,
        }
    }
    #[must_use]
    pub fn subcode(&self) -> Option<u8> {
        match self.kind {
            TokenKind::Record { subcode, .. } => Some(subcode),
            TokenKind::Glyph(_) => None,
        }
    }
    #[must_use]
    pub fn dispatch(&self) -> Option<u8> {
        match self.kind {
            TokenKind::Record { dispatch, .. } => Some(dispatch),
            TokenKind::Glyph(_) => None,
        }
    }
    #[must_use]
    pub fn is_end(&self) -> bool {
        self.opcode() == Some(0x00)
    }
    #[must_use]
    pub fn truncated(&self) -> bool {
        matches!(
            self.kind,
            TokenKind::Record {
                truncated: true,
                ..
            }
        )
    }
    /// A record's halfword at `raw[at]`, little-endian, or `None` when the
    /// record is shorter than the engine's handler would read.
    #[must_use]
    pub fn half(&self, at: usize) -> Option<u16> {
        let bytes = self.raw.get(at..at + 2)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    #[must_use]
    pub fn signed_half(&self, at: usize) -> Option<i16> {
        self.half(at).map(|value| value as i16)
    }
    /// A record's byte at `raw[at]`.
    #[must_use]
    pub fn byte(&self, at: usize) -> Option<u8> {
        self.raw.get(at).copied()
    }
}

#[must_use]
pub const fn dispatch_index(opcode: u8, subcode: u8) -> u8 {
    match opcode {
        0x0e => 0x10 + (subcode & 0x0f),
        0x0f => 0x20 + (subcode & 0x0f),
        other => other,
    }
}

#[must_use]
pub fn callback_name(dispatch: u8) -> &'static str {
    lycoris_formats::rmf::callback_name(dispatch)
}

pub fn walk_tokens<'a>(stream: &'a [u8], base: usize, limit: usize) -> io::Result<Vec<Token<'a>>> {
    let mut out: Vec<Token<'a>> = Vec::new();
    let mut pos = 0usize;
    while pos + 1 < stream.len() {
        if out.len() >= limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("message stream exceeds {limit} tokens"),
            ));
        }
        let low = stream[pos];
        if low >= RECORD_LOW_BYTE_MAX {
            let raw = stream.get(pos..pos + 2).ok_or_else(short)?;
            let word = u16::from_le_bytes([raw[0], raw[1]]);
            out.try_reserve(1).map_err(io::Error::other)?;
            out.push(Token {
                offset: base + pos,
                raw,
                kind: TokenKind::Glyph(word),
            });
            pos += 2;
            continue;
        }
        let second = stream[pos + 1];
        let size = 2 + usize::from((second >> 4) & 0x0f) * 2;
        let end = pos.checked_add(size).ok_or_else(short)?;
        let truncated = end > stream.len();
        let raw = stream.get(pos..end.min(stream.len())).ok_or_else(short)?;
        out.try_reserve(1).map_err(io::Error::other)?;
        out.push(Token {
            offset: base + pos,
            raw,
            kind: TokenKind::Record {
                opcode: low,
                subcode: second,
                dispatch: dispatch_index(low, second),
                truncated,
            },
        });
        if truncated || low == 0x00 {
            return Ok(out);
        }
        pos = end;
    }
    Ok(out)
}

fn short() -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "message stream ended inside a token",
    )
}
