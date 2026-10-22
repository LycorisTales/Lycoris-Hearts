//! MPEG-2 video (ITU-T H.262 | ISO/IEC 13818-2) for the Lycoris Tales FMVs.
//!
//! Written from the specification alone; every table and syntax element
//! cites its clause. The crate takes elementary-stream bytes in arbitrary
//! chunks and does no I/O.
//!
//! [`Decoder`] decodes Main Profile 4:2:0 frame pictures to display-order
//! `yuv420p`. Below it sit start-code framing ([`bits`]), every header and
//! extension a Main Profile stream carries ([`headers`]), the Annex B code
//! tables ([`vlc`]), coefficient reconstruction ([`block`]), the inverse
//! DCT ([`idct`]), motion compensation ([`motion`]) and the macroblock
//! layer ([`slice`]). [`StreamParser`] is a header-level pass on its own.

pub mod bits;
pub mod block;
pub mod decoder;
pub mod frames;
pub mod headers;
pub mod idct;
pub mod motion;
pub mod slice;
pub mod vlc;

pub use bits::{BitReader, DEFAULT_MAX_UNIT_BYTES, OutOfData, StartCodeScanner, UnitTooLarge};
pub use decoder::{DecodeError, DecodeErrorKind, Decoder, DecoderLimits, Picture};
pub use headers::{HeaderError, PictureCodingType, Unit};

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxError {
    UnitTooLarge(UnitTooLarge),
    /// A header in the unit whose start code is at `offset` is malformed.
    Header {
        offset: u64,
        code: u8,
        error: HeaderError,
    },
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnitTooLarge(error) => error.fmt(f),
            Self::Header {
                offset,
                code,
                error,
            } => write!(f, "start code {code:#04x} at byte {offset}: {error}"),
        }
    }
}

impl std::error::Error for SyntaxError {}

impl From<UnitTooLarge> for SyntaxError {
    fn from(error: UnitTooLarge) -> Self {
        Self::UnitTooLarge(error)
    }
}

/// One unit with its position in the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedUnit<'a> {
    /// Stream offset of the unit's `00 00 01` prefix.
    pub offset: u64,
    pub code: u8,
    pub unit: Unit<'a>,
}

/// Header-level pass over an elementary stream.
///
/// Push bytes, then drain [`next_unit`](Self::next_unit) until it returns
/// `None`; call [`finish`](Self::finish) at end of stream and drain once
/// more. A malformed header is reported once and parsing resumes at the next
/// unit.
#[derive(Debug, Clone, Default)]
pub struct StreamParser {
    scanner: StartCodeScanner,
}

impl StreamParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub const fn with_max_unit_bytes(max_unit_bytes: usize) -> Self {
        Self {
            scanner: StartCodeScanner::new(max_unit_bytes),
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.scanner.push(bytes);
    }

    pub fn finish(&mut self) {
        self.scanner.finish();
    }

    pub fn reset(&mut self) {
        self.scanner.reset();
    }

    /// Bytes discarded because no start code preceded them.
    pub const fn discarded_bytes(&self) -> u64 {
        self.scanner.discarded_bytes()
    }

    pub fn next_unit(&mut self) -> Result<Option<ParsedUnit<'_>>, SyntaxError> {
        let Some(raw) = self.scanner.next_unit()? else {
            return Ok(None);
        };
        match Unit::parse(raw.code, raw.payload) {
            Ok(unit) => Ok(Some(ParsedUnit {
                offset: raw.offset,
                code: raw.code,
                unit,
            })),
            Err(error) => Err(SyntaxError::Header {
                offset: raw.offset,
                code: raw.code,
                error,
            }),
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/support.rs"]
mod test_support;

#[cfg(test)]
#[path = "../tests/unit/lib/tests.rs"]
mod tests;
