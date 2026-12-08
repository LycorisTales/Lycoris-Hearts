//! SAC input structures. Frame reconstruction requires an explicit arithmetic backend and entry
//! state. arithmetic::Portable provides the host arithmetic profile.
use std::io::{self, ErrorKind};
pub mod arithmetic;
pub mod builtin;
pub mod comparison;
pub mod conversion;
pub mod decoder;
pub mod gain;
pub mod idct;
pub mod output;
pub mod pass1;
pub mod pass3;
pub mod pcm_window;
pub mod recovery;
pub mod synthesis;
pub mod window;
pub mod work;

/// Number of quantiles initialized by Csd 0x3174..0x31d0.
pub const QUANTILES: usize = 16_383;

/// Half of the 0x9c000-byte IOP input ring (Csd 0x14d0 and 0x16d8).
pub const INPUT_CHUNK_BYTES: usize = 0x4e000;

/// One physical pass through encoded frames in an extracted SAC stream.
///
/// This handles chunk padding and the header's final sequence number. Playback
/// loop jumps, read-ahead and checksum-error recovery are separate policies.
#[derive(Clone)]
pub struct EncodedStream<'a> {
    input: &'a [u8],
    model: ProbabilityModel,
    position: usize,
    final_sequence: u16,
    finished: bool,
}

/// Numeric state of a physical stream. The prepared source owner validates the
/// frame boundary and source identity before importing this cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StreamCursor {
    pub offset: u32,
    pub finished: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoopEntry {
    pub sequence: u16,
    pub sample_offset: usize,
}

impl<'a> EncodedStream<'a> {
    pub fn parse(input: &'a [u8]) -> io::Result<Self> {
        let header = input.get(..25).ok_or_else(|| {
            io::Error::new(ErrorKind::UnexpectedEof, "truncated SAC stream header")
        })?;
        let offset = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
        if offset < header.len() {
            return Err(invalid("SAC model overlaps stream header"));
        }
        let bytes = input
            .get(offset..)
            .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "SAC model outside stream"))?;
        let (model, consumed) = ProbabilityModel::parse(bytes)?;
        Ok(Self {
            input,
            model,
            position: offset + consumed,
            final_sequence: u16::from_le_bytes([header[12], header[13]]),
            finished: false,
        })
    }

    pub fn model(&self) -> &ProbabilityModel {
        &self.model
    }

    pub fn cursor(&self) -> io::Result<StreamCursor> {
        Ok(StreamCursor {
            offset: u32::try_from(self.position)
                .map_err(|_| invalid("SAC cursor exceeds portable input range"))?,
            finished: self.finished,
        })
    }

    /// Restore a portable cursor. Only the range is checked here; work::PreparedSource
    /// checks that the cursor sits on a frame boundary.
    pub fn restore_cursor(&mut self, cursor: StreamCursor) -> io::Result<()> {
        let position = cursor.offset as usize;
        if position > self.input.len() {
            return Err(invalid("SAC portable cursor outside source"));
        }
        self.position = position;
        self.finished = cursor.finished;
        Ok(())
    }

    /// Whether the recovered output tail selects joint stereo (header byte 24).
    pub fn joint_stereo(&self) -> bool {
        self.input[24] != 0
    }

    /// Read loop metadata from the header; this does not perform loop jumps or resets.
    pub fn loop_entry(&self) -> io::Result<Option<LoopEntry>> {
        let sequence = u16::from_le_bytes([self.input[8], self.input[9]]);
        let offset = u16::from_le_bytes([self.input[10], self.input[11]]) as usize;
        if sequence == 0 {
            return Ok(None);
        }
        if offset >= 1024 {
            return Err(invalid("SAC loop sample offset exceeds frame capacity"));
        }
        Ok(Some(LoopEntry {
            sequence,
            sample_offset: offset,
        }))
    }

    /// Final frame sequence metadata; no history or loop policy is applied.
    pub fn final_sequence(&self) -> u16 {
        self.final_sequence
    }

    /// Number of PCM samples in the final decoded frame, from Csd 0x33c0..33cc.
    /// The consumer loads a zero-based final-sample index at header offset 14,
    /// so the public count is one greater. This metadata is validated here and
    /// makes no playback-duration promise.
    pub fn final_frame_samples(&self) -> io::Result<usize> {
        let index = u16::from_le_bytes([self.input[14], self.input[15]]);
        if index > 1023 {
            return Err(invalid("SAC final sample index exceeds frame capacity"));
        }
        Ok(usize::from(index) + 1)
    }

    /// Errors leave the cursor unchanged. EOF is established by the final frame,
    /// not by padding bytes or an incomplete file.
    pub fn next_frame(&mut self) -> io::Result<Option<Frame<'a>>> {
        if self.finished {
            return Ok(None);
        }
        let (position, input) = self.frame_input()?;
        let (frame, consumed) = Frame::parse(input)?;
        self.position = position + consumed;
        self.finished = frame.sequence == self.final_sequence;
        Ok(Some(frame))
    }

    /// Apply recovery and transactional decoding to one physical frame.
    /// A callback error preserves the cursor and recovery state. `None` means
    /// a checksum-verified final frame was decoded or skipped previously.
    /// Incomplete files report NeedMore; this borrowed stream cannot refill itself.
    /// Damage that consumes zero bytes leaves the cursor in place: callers must
    /// stop or retry explicitly.
    pub fn process_next<T>(
        &mut self,
        recovery: &mut recovery::Recovery,
        damaged: recovery::DamagedInput,
        decode: impl FnOnce(&ProbabilityModel, Frame<'a>) -> io::Result<T>,
    ) -> io::Result<Option<recovery::Outcome<T>>> {
        use recovery::Outcome;
        if self.finished {
            return Ok(None);
        }
        let (position, input) = self.frame_input()?;
        let mut sequence = None;
        let outcome = recovery.process(input, damaged, |frame| {
            sequence = Some(frame.sequence);
            decode(&self.model, frame)
        })?;
        let consumed = match &outcome {
            Outcome::NeedMore { .. } => 0,
            Outcome::Damaged { consumed, .. } => *consumed,
            Outcome::Skipped {
                sequence: skipped,
                consumed,
            } => {
                sequence = Some(*skipped);
                *consumed
            }
            Outcome::Decoded { consumed, .. } => *consumed,
        };
        if consumed != 0 {
            self.position = position + consumed;
            self.finished = sequence == Some(self.final_sequence);
        }
        Ok(Some(outcome))
    }

    /// Position at the header's loop target after reaching verified EOF.
    /// This bounded physical-file scan validates checksums and commits only on
    /// success. It does not reset caller-owned entropy/synthesis histories.
    /// Decode the whole target frame before applying the returned PCM offset.
    /// Live IOP refill and arbitrary timeline seeking remain separate operations.
    pub fn rewind_to_loop(&mut self) -> io::Result<Option<LoopEntry>> {
        let Some(entry) = self.loop_entry()? else {
            return Ok(None);
        };
        if !self.finished {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "SAC loop requires verified EOF",
            ));
        }
        let mut scan = Self::parse(self.input)?;
        for _ in 0..32768 {
            if scan.finished {
                break;
            }
            let (position, _) = scan.frame_input()?;
            let Some(frame) = scan.next_frame()? else {
                break;
            };
            if frame.sequence == entry.sequence {
                self.position = position;
                self.finished = false;
                return Ok(Some(entry));
            }
        }
        Err(invalid("SAC loop target missing or scan bound exceeded"))
    }

    fn frame_input(&self) -> io::Result<(usize, &'a [u8])> {
        frame_input_at(self.input, self.position)
    }
}

/// The physical frame at `position`: where it starts once chunk padding is
/// skipped, the parsed frame, and the position after it. The same step as
/// [`EncodedStream::next_frame`], without a probability model, so playback
/// can walk a stream as it plays instead of indexing it first.
pub fn frame_at(input: &[u8], position: usize) -> io::Result<(usize, Frame<'_>, usize)> {
    let (start, bytes) = frame_input_at(input, position)?;
    let (frame, consumed) = Frame::parse(bytes)?;
    Ok((start, frame, start + consumed))
}

fn frame_input_at(input: &[u8], mut position: usize) -> io::Result<(usize, &[u8])> {
    loop {
        let remaining = input
            .get(position..)
            .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "SAC chunk outside stream"))?;
        let chunk_end = (position / INPUT_CHUNK_BYTES + 1)
            .checked_mul(INPUT_CHUNK_BYTES)
            .ok_or_else(|| invalid("SAC chunk offset overflow"))?;
        if remaining.get(..4) == Some(&[0xff; 4]) {
            position = chunk_end;
            continue;
        }
        let available = (chunk_end - position).min(remaining.len());
        return Ok((position, &remaining[..available]));
    }
}

/// Fixed probability model loaded by Csd 0x3080..0x31dc.
#[serde_with::serde_as]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProbabilityModel {
    #[serde_as(as = "[_; 256]")]
    frequencies: [u16; 256],
    #[serde_as(as = "[_; 257]")]
    cumulative: [u16; 257],
    symbols: Box<[u8]>,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

impl ProbabilityModel {
    /// Parse 256 one- or two-byte values and return the number of bytes consumed.
    ///
    /// The first byte's high bit enables one additional byte (all eight bits);
    /// this is not an arbitrarily long variable-length integer. Validated input
    /// must fill the engine's 16,383-entry lookup without overflow or gaps.
    pub fn parse(input: &[u8]) -> io::Result<(Self, usize)> {
        let mut frequencies = [0_u16; 256];
        let mut cumulative = [0_u16; 257];
        let mut position = 0;
        for (index, frequency) in frequencies.iter_mut().enumerate() {
            let first = *input.get(position).ok_or_else(|| {
                io::Error::new(ErrorKind::UnexpectedEof, "truncated SAC frequency model")
            })?;
            position += 1;
            *frequency = u16::from(first);
            if first & 0x80 != 0 {
                let second = *input.get(position).ok_or_else(|| {
                    io::Error::new(ErrorKind::UnexpectedEof, "truncated SAC frequency value")
                })?;
                position += 1;
                *frequency = u16::from(first & 0x7f) | (u16::from(second) << 7);
            }
            let total = u32::from(cumulative[index]) + u32::from(*frequency);
            if total > QUANTILES as u32 {
                return Err(invalid("SAC frequency total exceeds lookup capacity"));
            }
            cumulative[index + 1] = total as u16;
        }
        if usize::from(cumulative[256]) != QUANTILES {
            return Err(invalid("SAC frequency total does not fill lookup"));
        }
        let mut symbols = vec![0; QUANTILES];
        for index in 0..256 {
            symbols[usize::from(cumulative[index])..usize::from(cumulative[index + 1])]
                .fill(index as u8);
        }
        Ok((
            Self {
                frequencies,
                cumulative,
                symbols: symbols.into_boxed_slice(),
            },
            position,
        ))
    }

    pub fn frequency(&self, symbol: u8) -> u16 {
        self.frequencies[usize::from(symbol)]
    }

    pub fn cumulative(&self, symbol: u8) -> u16 {
        self.cumulative[usize::from(symbol)]
    }

    /// Reject out-of-table quantiles rather than reproducing the IOP's unbounded read.
    pub fn symbol(&self, quantile: u32) -> io::Result<u8> {
        self.symbols
            .get(quantile as usize)
            .copied()
            .ok_or_else(|| invalid("SAC quantile outside probability model"))
    }
}

/// One checksum-verified contiguous frame, excluding IOP ring-buffer management.
#[derive(Debug, Clone, Copy)]
pub struct Frame<'a> {
    pub dependent: bool,
    pub sequence: u16,
    /// Preserve the two header bytes whose meaning has not yet been established.
    pub unknown: [u8; 2],
    pub entropy: &'a [u8],
}

impl<'a> Frame<'a> {
    /// Return a frame and its encoded length; trailing data belongs to later frames.
    pub fn parse(input: &'a [u8]) -> io::Result<(Self, usize)> {
        let header = input.get(..8).ok_or_else(|| {
            io::Error::new(ErrorKind::UnexpectedEof, "truncated SAC frame header")
        })?;
        let length_flags = u16::from_le_bytes([header[2], header[3]]);
        let length = usize::from(length_flags & 0x7fff) + 8;
        let bytes = input.get(..length).ok_or_else(|| {
            io::Error::new(ErrorKind::UnexpectedEof, "truncated SAC frame payload")
        })?;
        let expected = u16::from_le_bytes([header[0], header[1]]);
        if frame_crc(&bytes[4..]) != expected {
            return Err(invalid("SAC frame checksum mismatch"));
        }
        Ok((
            Self {
                dependent: length_flags & 0x8000 != 0,
                sequence: u16::from_le_bytes([header[4], header[5]]),
                unknown: [header[6], header[7]],
                entropy: &bytes[8..],
            },
            length,
        ))
    }
}

/// Entropy-expanded channel values, before the VU transforms and PCM conversion.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExpandedChannels {
    pub channels: [Vec<i16>; 2],
    /// Includes the initial four-byte range code, excludes the eight-byte frame header.
    pub entropy_bytes_consumed: usize,
}

/// One original Pass1_sub1 call; a zero selector consumes no input coefficients.
#[derive(Debug, Clone, Copy)]
pub struct Pass1Group<'a> {
    pub selector: i16,
    pub coefficients: &'a [i16],
}

/// Borrowed inputs in VU Pass1 call order, before floating-point reconstruction.
#[derive(Debug)]
pub struct Pass1Channel<'a> {
    /// VU data 0x101.x, used for the initial table lookup at program 0xdc.
    pub initial_table_index: i16,
    pub groups: [Pass1Group<'a>; 27],
}

impl ExpandedChannels {
    /// Map the entropy output to the recovered VU input consumers. Reject an
    /// inconsistent expansion instead of supplying zeroes for missing groups.
    pub fn pass1_channel(&self, channel: usize) -> io::Result<Pass1Channel<'_>> {
        let values = self
            .channels
            .get(channel)
            .ok_or_else(|| invalid("SAC channel outside stereo pair"))?;
        let selectors = values
            .get(..28)
            .ok_or_else(|| invalid("SAC channel lacks Pass1 selectors"))?;
        let mut groups = [Pass1Group {
            selector: 0,
            coefficients: &[],
        }; 27];
        let mut cursor = 28;
        for (group, &selector) in groups.iter_mut().zip(&selectors[1..]) {
            let count = if selector == 0 { 0 } else { 32 };
            let coefficients = values
                .get(cursor..cursor + count)
                .ok_or_else(|| invalid("SAC channel lacks Pass1 coefficients"))?;
            *group = Pass1Group {
                selector,
                coefficients,
            };
            cursor += count;
        }
        if cursor != values.len() {
            return Err(invalid("SAC channel has unconsumed Pass1 coefficients"));
        }
        Ok(Pass1Channel {
            initial_table_index: selectors[0],
            groups,
        })
    }
}

/// First 28 values per channel persist across dependent frames (Csd 0x2b90).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EntropyHistory {
    values: [[i16; 28]; 2],
}

impl EntropyHistory {
    pub fn snapshot(&self) -> [[i16; 28]; 2] {
        self.values
    }

    /// Histories are raw signed16 producer registers. Supported transforms
    /// validate selectors when the next expanded frame is reconstructed.
    pub fn from_snapshot(values: [[i16; 28]; 2]) -> Self {
        Self { values }
    }

    /// Expand both channels atomically: an error leaves history unchanged.
    /// The caller owns frame ordering, checksum-error recovery and loop resets.
    pub fn decode(
        &mut self,
        model: &ProbabilityModel,
        frame: Frame<'_>,
    ) -> io::Result<ExpandedChannels> {
        let mut range = RangeDecoder::new(frame.entropy)?;
        let mut next = self.values;
        let mut channels = [Vec::with_capacity(892), Vec::with_capacity(892)];
        for (channel, history) in channels.iter_mut().zip(next.iter_mut()) {
            let mut count = 28;
            while channel.len() < count {
                let index = channel.len();
                let mut value = range.value(model)?;
                if index < 28 {
                    if frame.dependent {
                        value = value.wrapping_add(history[index]);
                    }
                    history[index] = value;
                    if index != 0 && value != 0 {
                        count += 32;
                    }
                }
                channel.push(value);
            }
        }
        self.values = next;
        Ok(ExpandedChannels {
            channels,
            entropy_bytes_consumed: range.position,
        })
    }
}

/// Csd 0x27a4..0x2b90. All coder arithmetic follows unsigned MIPS word wrapping.
struct RangeDecoder<'a> {
    input: &'a [u8],
    position: usize,
    code: u32,
    base: u32,
    interval: u32,
}

impl<'a> RangeDecoder<'a> {
    fn new(input: &'a [u8]) -> io::Result<Self> {
        let bytes = input
            .get(..4)
            .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "missing SAC range code"))?;
        Ok(Self {
            input,
            position: 4,
            code: u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            base: 0,
            interval: u32::MAX,
        })
    }

    fn byte(&mut self) -> io::Result<u32> {
        let value = *self.input.get(self.position).ok_or_else(|| {
            io::Error::new(ErrorKind::UnexpectedEof, "truncated SAC range stream")
        })?;
        self.position += 1;
        Ok(u32::from(value))
    }

    fn normalize(&mut self) -> io::Result<()> {
        while self.base ^ self.base.wrapping_add(self.interval) <= 0x00ff_ffff {
            self.code = (self.code << 8) | self.byte()?;
            self.base <<= 8;
            self.interval <<= 8;
        }
        while self.interval <= 0xffff {
            self.code = (self.code << 8) | self.byte()?;
            self.interval = (self.base.wrapping_neg() & 0xffff) << 8;
            self.base <<= 8;
        }
        Ok(())
    }

    fn unit(&self, bits: u32) -> io::Result<u32> {
        let unit = self.interval >> bits;
        if unit == 0 {
            Err(invalid("SAC range interval exhausted"))
        } else {
            Ok(unit)
        }
    }

    fn uniform(&mut self, bits: u32) -> io::Result<u32> {
        let unit = self.unit(bits)?;
        let value = self.code.wrapping_sub(self.base) / unit;
        if value >= 1 << bits {
            return Err(invalid("SAC uniform value outside interval"));
        }
        self.base = self.base.wrapping_add(value.wrapping_mul(unit));
        self.interval = unit;
        self.normalize()?;
        Ok(value)
    }

    fn value(&mut self, model: &ProbabilityModel) -> io::Result<i16> {
        let unit = self.unit(14)?;
        let symbol = model.symbol(self.code.wrapping_sub(self.base) / unit)?;
        self.base = self
            .base
            .wrapping_add(u32::from(model.cumulative(symbol)).wrapping_mul(unit));
        self.interval = unit.wrapping_mul(u32::from(model.frequency(symbol)));
        self.normalize()?;
        let value = match symbol {
            254 => self.uniform(8)? + 254,
            255 => self.uniform(13)?,
            _ => u32::from(symbol),
        };
        Ok(if value & 1 != 0 {
            (-((i32::from(value as i16) + 1) >> 1)) as i16
        } else {
            (value >> 1) as i16
        })
    }
}

/// Csd 0x14e4 table construction and 0x2f74 frame validation, expressed bitwise.
/// Initial state 0xffff, polynomial 0x1021, MSB first, final low-word complement.
fn frame_crc(bytes: &[u8]) -> u16 {
    let mut crc = 0xffff_u16;
    for &byte in bytes {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 0x8000 != 0 { 0x1021 } else { 0 };
        }
    }
    !crc
}

#[cfg(test)]
#[path = "../tests/unit/sac/tests.rs"]
mod tests;
