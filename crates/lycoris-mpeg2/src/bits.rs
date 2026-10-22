//! Bit-level reading and start-code framing (ITU-T H.262 §5.2 and §6.2.1).
//!
//! [`StartCodeScanner`] cuts an elementary stream that arrives in arbitrary
//! chunks into start-code units, including a start code split across two
//! pushes. [`BitReader`] then reads one unit's payload MSB-first through a
//! 64-bit cache.

use std::fmt;

/// A read ran past the end of the unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfData;

impl fmt::Display for OutOfData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bitstream ended inside a syntax element")
    }
}

impl std::error::Error for OutOfData {}

/// MSB-first reader over one unit's payload.
#[derive(Debug, Clone)]
pub struct BitReader<'a> {
    data: &'a [u8],
    /// The first byte of `data` not yet loaded into `cache`.
    next: usize,
    /// Unread bits, left-aligned. Every bit below the top `cached` is zero.
    cache: u64,
    cached: u32,
}

impl<'a> BitReader<'a> {
    pub const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            next: 0,
            cache: 0,
            cached: 0,
        }
    }

    /// Tops the cache up to at least 57 bits, or to the end of the data.
    fn refill(&mut self) {
        if self.cached > 56 {
            return;
        }
        if let Some(chunk) = self.data.get(self.next..self.next + 8) {
            let mut word = [0_u8; 8];
            word.copy_from_slice(chunk);
            // Load only the bytes that fit whole, so the zero invariant on
            // the cache's low bits holds.
            let whole_bytes = (64 - self.cached) / 8;
            let loaded = whole_bytes * 8;
            let word = u64::from_be_bytes(word) & (u64::MAX << (64 - loaded));
            self.cache |= word >> self.cached;
            self.cached += loaded;
            self.next += whole_bytes as usize;
        } else {
            while self.cached <= 56 {
                let Some(&byte) = self.data.get(self.next) else {
                    break;
                };
                self.cache |= u64::from(byte) << (56 - self.cached);
                self.cached += 8;
                self.next += 1;
            }
        }
    }

    /// Reads `bits` (at most 32) bits as an unsigned value. A failed read
    /// consumes nothing.
    pub fn read(&mut self, bits: u32) -> Result<u32, OutOfData> {
        debug_assert!(bits <= 32);
        if bits == 0 {
            return Ok(0);
        }
        if self.cached < bits {
            self.refill();
            if self.cached < bits {
                return Err(OutOfData);
            }
        }
        let value = (self.cache >> (64 - bits)) as u32;
        self.cache <<= bits;
        self.cached -= bits;
        Ok(value)
    }

    pub fn read_bool(&mut self) -> Result<bool, OutOfData> {
        Ok(self.read(1)? == 1)
    }

    /// The next `bits` (at most 32) bits without consuming them. Bits past
    /// the end of the data read as zero.
    pub fn peek(&mut self, bits: u32) -> u32 {
        debug_assert!(bits <= 32);
        if bits == 0 {
            return 0;
        }
        if self.cached < bits {
            self.refill();
        }
        (self.cache >> (64 - bits)) as u32
    }

    /// Skips `bits` bits, or none if fewer remain.
    pub fn skip(&mut self, bits: u64) -> Result<(), OutOfData> {
        if bits > self.remaining() {
            return Err(OutOfData);
        }
        let mut left = bits;
        while left > 0 {
            let step = left.min(32) as u32;
            self.read(step)?;
            left -= u64::from(step);
        }
        Ok(())
    }

    /// Bits consumed so far.
    pub fn position(&self) -> u64 {
        self.next as u64 * 8 - u64::from(self.cached)
    }

    /// Bits left to read.
    pub fn remaining(&self) -> u64 {
        self.data.len() as u64 * 8 - self.position()
    }

    pub fn is_byte_aligned(&self) -> bool {
        self.position().is_multiple_of(8)
    }

    /// Skips to the next byte boundary and returns the skipped bits.
    pub fn align_to_byte(&mut self) -> u32 {
        let padding = ((8 - self.position() % 8) % 8) as u32;
        // A partial byte is always present in full, so this cannot fail.
        self.read(padding).unwrap_or(0)
    }

    /// Whether every unread bit is zero, as `next_start_code()` stuffing
    /// requires after a header.
    pub fn rest_is_zero(&self) -> bool {
        self.cache == 0
            && self
                .data
                .get(self.next..)
                .is_some_and(|rest| rest.iter().all(|&byte| byte == 0))
    }
}

/// Unchecked MSB-first reader for slice data, the decoder's hot path.
///
/// Reads past the end yield zero bits instead of failing; no valid
/// macroblock syntax is all zeros, so a truncated slice ends in an invalid
/// code, and [`overran`](Self::overran) confirms it.
#[derive(Debug, Clone)]
pub struct SliceReader<'a> {
    data: &'a [u8],
    /// Bits consumed.
    pos: usize,
}

impl<'a> SliceReader<'a> {
    pub const fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// The next 32 bits, MSB first.
    #[inline(always)]
    pub fn peek32(&self) -> u32 {
        let byte = self.pos >> 3;
        let word = match self.data.get(byte..byte + 8) {
            Some(chunk) => {
                let mut word = [0_u8; 8];
                word.copy_from_slice(chunk);
                u64::from_be_bytes(word)
            }
            None => {
                let mut word = [0_u8; 8];
                if let Some(tail) = self.data.get(byte..) {
                    word[..tail.len()].copy_from_slice(tail);
                }
                u64::from_be_bytes(word)
            }
        };
        ((word << (self.pos & 7)) >> 32) as u32
    }

    /// The next `bits` (1..=32) bits.
    #[inline(always)]
    pub fn peek(&self, bits: u32) -> u32 {
        self.peek32() >> (32 - bits)
    }

    #[inline(always)]
    pub fn skip(&mut self, bits: u32) {
        self.pos += bits as usize;
    }

    /// Reads `bits` (1..=32) bits.
    #[inline(always)]
    pub fn read(&mut self, bits: u32) -> u32 {
        let value = self.peek(bits);
        self.skip(bits);
        value
    }

    #[inline(always)]
    pub fn read_bool(&mut self) -> bool {
        self.read(1) == 1
    }

    /// Whether more bits were consumed than the data holds.
    pub const fn overran(&self) -> bool {
        self.pos > self.data.len() * 8
    }

    pub const fn position(&self) -> usize {
        self.pos
    }
}

/// One start-code unit: the code byte after a `00 00 01` prefix and every
/// byte up to the next prefix, trailing zero stuffing included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawUnit<'a> {
    pub code: u8,
    /// Stream offset of the unit's `00 00 01` prefix.
    pub offset: u64,
    pub payload: &'a [u8],
}

/// A unit grew past [`StartCodeScanner`]'s limit without another start code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitTooLarge {
    pub offset: u64,
    pub limit: usize,
}

impl fmt::Display for UnitTooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "start-code unit at byte {} exceeds {} bytes",
            self.offset, self.limit
        )
    }
}

impl std::error::Error for UnitTooLarge {}

/// Default payload limit for one unit. A Main Level slice or header is far
/// smaller; the limit only bounds memory on a stream with no start codes.
pub const DEFAULT_MAX_UNIT_BYTES: usize = 1 << 20;

/// Splits a pushed elementary stream into start-code units.
///
/// Push bytes in any chunking, then drain [`next_unit`](Self::next_unit)
/// until it returns `None`. A unit is complete only when the next prefix
/// arrives, so the last unit is released by [`finish`](Self::finish).
/// Bytes before the first start code are discarded and counted.
#[derive(Debug, Clone)]
pub struct StartCodeScanner {
    buffer: Vec<u8>,
    /// Bytes at the front of `buffer` already returned or discarded.
    consumed: usize,
    /// The first index of `buffer` not yet tested as the `01` of a prefix.
    search_from: usize,
    /// `buffer[consumed..]` starts with a start code.
    synced: bool,
    ended: bool,
    /// Stream offset of `buffer[0]`.
    base: u64,
    discarded: u64,
    max_unit_bytes: usize,
}

impl Default for StartCodeScanner {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_UNIT_BYTES)
    }
}

impl StartCodeScanner {
    pub const fn new(max_unit_bytes: usize) -> Self {
        Self {
            buffer: Vec::new(),
            consumed: 0,
            search_from: 0,
            synced: false,
            ended: false,
            base: 0,
            discarded: 0,
            max_unit_bytes,
        }
    }

    /// Appends stream bytes. Ignored after [`finish`](Self::finish).
    pub fn push(&mut self, bytes: &[u8]) {
        if self.ended {
            return;
        }
        if self.consumed > 0 {
            self.buffer.drain(..self.consumed);
            self.base += self.consumed as u64;
            self.search_from = self.search_from.saturating_sub(self.consumed);
            self.consumed = 0;
        }
        self.buffer.extend_from_slice(bytes);
    }

    /// Marks the end of the stream, so the buffered tail becomes the last
    /// unit.
    pub fn finish(&mut self) {
        self.ended = true;
    }

    /// Drops all buffered bytes and state, keeping the allocation.
    pub fn reset(&mut self) {
        self.buffer.clear();
        *self = Self {
            buffer: std::mem::take(&mut self.buffer),
            ..Self::new(self.max_unit_bytes)
        };
    }

    /// Bytes discarded because no start code preceded them.
    pub const fn discarded_bytes(&self) -> u64 {
        self.discarded
    }

    /// The next complete unit, or `None` until more bytes arrive.
    pub fn next_unit(&mut self) -> Result<Option<RawUnit<'_>>, UnitTooLarge> {
        if !self.synced && !self.sync() {
            return Ok(None);
        }
        let start = self.consumed;
        let from = self.search_from.max(start + 6);
        let end = match find_prefix(&self.buffer, from) {
            Some(end) => {
                self.search_from = end + 6;
                end
            }
            None if self.ended => {
                self.synced = false;
                self.search_from = self.buffer.len();
                if self.buffer.len() < start + 4 {
                    self.discarded += (self.buffer.len() - start) as u64;
                    self.consumed = self.buffer.len();
                    return Ok(None);
                }
                self.buffer.len()
            }
            None => {
                self.search_from = from.max(self.buffer.len());
                if self.buffer.len() - start > self.max_unit_bytes.saturating_add(4) {
                    return Err(UnitTooLarge {
                        offset: self.base + start as u64,
                        limit: self.max_unit_bytes,
                    });
                }
                return Ok(None);
            }
        };
        self.consumed = end;
        let (Some(&code), Some(payload)) =
            (self.buffer.get(start + 3), self.buffer.get(start + 4..end))
        else {
            return Ok(None);
        };
        Ok(Some(RawUnit {
            code,
            offset: self.base + start as u64,
            payload,
        }))
    }

    /// Finds the first prefix, discarding what precedes it.
    fn sync(&mut self) -> bool {
        let from = self.search_from.max(self.consumed + 2);
        if let Some(start) = find_prefix(&self.buffer, from) {
            self.discarded += (start - self.consumed) as u64;
            self.consumed = start;
            self.search_from = start + 6;
            self.synced = true;
            return true;
        }
        // The last two bytes may begin a prefix, unless the stream ended.
        let keep = if self.ended {
            self.buffer.len()
        } else {
            self.buffer.len().saturating_sub(2).max(self.consumed)
        };
        self.discarded += (keep - self.consumed) as u64;
        self.consumed = keep;
        self.search_from = self.buffer.len();
        false
    }
}

/// Index of the first `00 00 01` whose `01` byte is at or after `from`.
fn find_prefix(buffer: &[u8], from: usize) -> Option<usize> {
    let mut index = from.max(2);
    while let Some(found) = buffer.get(index..)?.iter().position(|&byte| byte == 1) {
        let one = index + found;
        if buffer[one - 1] == 0 && buffer[one - 2] == 0 {
            return Some(one - 2);
        }
        index = one + 1;
    }
    None
}

#[cfg(test)]
#[path = "../tests/unit/bits/tests.rs"]
mod tests;
