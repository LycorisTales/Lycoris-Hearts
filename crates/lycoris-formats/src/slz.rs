use crate::reader::Reader;
use std::io;
const KEY: [u8; 16] = [
    0x66, 0x66, 0x54, 0x42, 0xb3, 0x79, 0xf0, 0xc7, 0xe7, 0xd5, 0x1e, 0x4b, 0x7b, 0xa4, 0x1c, 0x7d,
];
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Header {
    pub encrypted: bool,
    pub mode: u8,
    pub compressed_size: u32,
    pub raw_size: u32,
    pub next_delta: u32,
}
impl Header {
    pub fn parse(data: &[u8]) -> io::Result<Self> {
        let r = Reader::new(data);
        let bytes = r.bytes(0, 16).map_err(|e| invalid(e.to_string()))?;
        let encrypted = match bytes.get(..3) {
            Some(b"SLZ") => false,
            Some(b"SLE") => true,
            _ => return Err(invalid("missing SLZ/SLE magic")),
        };
        let mode = *bytes.get(3).ok_or_else(|| invalid("missing SLZ mode"))?;
        if mode > 3 {
            return Err(invalid(format!("unsupported SLZ mode {mode}")));
        }
        Ok(Self {
            encrypted,
            mode,
            compressed_size: r.u32(4).map_err(|e| invalid(e.to_string()))?,
            raw_size: r.u32(8).map_err(|e| invalid(e.to_string()))?,
            next_delta: r.u32(12).map_err(|e| invalid(e.to_string()))?,
        })
    }
}
pub fn decrypt(payload: &mut [u8]) {
    let mut modifier = 3u8;
    for (byte, key) in payload.iter_mut().zip(KEY.iter().cycle()) {
        *byte = byte.wrapping_sub(modifier) ^ key;
        modifier = modifier.wrapping_add(3);
    }
}
pub fn encrypt(payload: &mut [u8]) {
    let mut modifier = 3u8;
    for (byte, key) in payload.iter_mut().zip(KEY.iter().cycle()) {
        *byte = (*byte ^ key).wrapping_add(modifier);
        modifier = modifier.wrapping_add(3);
    }
}
fn reserve(length: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(length).map_err(io::Error::other)?;
    Ok(out)
}
fn output_buffer(mode: u8, raw_size: usize, limit: usize) -> io::Result<Vec<u8>> {
    if raw_size > limit {
        return Err(invalid("SLZ output exceeds allocation budget"));
    }
    if mode > 3 {
        return Err(invalid("unsupported SLZ mode"));
    }
    reserve(raw_size)
}
pub fn decode_payload(
    payload: &[u8],
    mode: u8,
    raw_size: usize,
    limit: usize,
) -> io::Result<Vec<u8>> {
    let mut out = output_buffer(mode, raw_size, limit)?;
    if !decode_into(payload, mode, raw_size, &mut out)? {
        let message = if mode == 0 {
            "truncated stored SLZ payload"
        } else {
            "truncated SLZ token"
        };
        return Err(invalid(message));
    }
    Ok(out)
}
/// [`decode_payload`] for a `payload` that the end of the loaded bytes cut
/// short (see [`stream_runs_past`]). The console decoders read on from there
/// into memory nothing loaded, so what they write from that point is
/// unknowable: the output ends with the last byte the loaded input decodes
/// to. A fault inside the loaded input is still an error.
pub fn decode_loaded_prefix(
    payload: &[u8],
    mode: u8,
    raw_size: usize,
    limit: usize,
) -> io::Result<Vec<u8>> {
    let mut out = output_buffer(mode, raw_size, limit)?;
    decode_into(payload, mode, raw_size, &mut out)?;
    Ok(out)
}
/// Decode `payload` into the empty `out`. `Ok(false)` is input that ran out
/// before the stream ended; `out` then holds everything decoded before that
/// point.
fn decode_into(payload: &[u8], mode: u8, raw_size: usize, out: &mut Vec<u8>) -> io::Result<bool> {
    debug_assert!(out.is_empty());
    if mode == 0 {
        let available = payload.len().min(raw_size);
        out.extend_from_slice(&payload[..available]);
        return Ok(available == raw_size);
    }
    // Written in place over zeroes, which are also the history before the
    // first byte; the unwritten tail is cut off on return.
    out.resize(raw_size, 0);
    let mut written = 0;
    let result = decode_tokens(payload, mode, out, &mut written);
    out.truncate(written);
    result
}

fn decode_tokens(input: &[u8], mode: u8, out: &mut [u8], pos: &mut usize) -> io::Result<bool> {
    let raw_size = out.len();
    let wide = mode == 3;
    let mut at = 0;
    macro_rules! next {
        () => {
            match input.get(at) {
                Some(&byte) => {
                    at += 1;
                    byte
                }
                None => return Ok(false),
            }
        };
    }
    while *pos < raw_size {
        let mut flags = u16::from(next!());
        if wide {
            flags |= u16::from(next!()) << 8;
        }
        for _ in 0..if wide { 16 } else { 8 } {
            if *pos == raw_size {
                return Ok(true);
            }
            if flags & 1 != 0 {
                out[*pos] = next!();
                *pos += 1;
                if wide && *pos < raw_size {
                    out[*pos] = next!();
                    *pos += 1;
                }
            } else {
                let lo = next!();
                let hi = next!();
                let p = *pos;
                if mode == 2 && hi >= 0xf0 {
                    let (length, value) = if hi == 0xf0 {
                        (usize::from(lo) + 19, next!())
                    } else {
                        (usize::from(hi & 15) + 3, lo)
                    };
                    let n = length.min(raw_size - p);
                    out[p..p + n].fill(value);
                    *pos += n;
                } else {
                    let distance =
                        ((usize::from(hi & 15) << 8) | usize::from(lo)) * if wide { 2 } else { 1 };
                    let length = if wide {
                        (usize::from(hi >> 4) + 2) * 2
                    } else {
                        usize::from(hi >> 4) + 3
                    };
                    if distance == 0 {
                        return Err(invalid("SLZ terminates before declared output size"));
                    }
                    let n = length.min(raw_size - p);
                    // References before the beginning read initialized zero history.
                    let zeros = distance.saturating_sub(p).min(n);
                    out[p..p + zeros].fill(0);
                    if distance >= n && zeros == 0 {
                        out.copy_within(p - distance..p - distance + n, p);
                    } else {
                        // Overlapping copies repeat what they have just written.
                        for i in p + zeros..p + n {
                            out[i] = out[i - distance];
                        }
                    }
                    *pos += n;
                }
            }
            flags >>= 1;
        }
    }
    Ok(true)
}
/// Whether a block of the chain at the start of `data` (at most `max_blocks`
/// of them) declares more stream than `data` holds: its header, its
/// `compressed_size` bytes, or the block its `next_delta` names lies past the
/// end. The console decoders take no input length (`CDecompress::Decode`, USA
/// 0x12B480, hands `DecodeLZWord` 0x12A440, `DecodeLZRun` or `DecodeLZOnly`
/// a source pointer; `DecodeLZWord` stops only on its zero-distance token,
/// 0x12A49C..0x12A4A0), and `CFileObject::LoadFile` (0x304850) reads exactly
/// the bytes asked for and leaves what follows them unwritten (it zeroes only
/// the first 0x40 bytes of its allocation, 0x3048E0..0x3048E8), so such a block
/// decodes bytes that were never loaded: undefined on the console. A block
/// without the magic is a different fault and answers false.
pub fn stream_runs_past(data: &[u8], max_blocks: usize) -> bool {
    let mut offset = 0usize;
    for _ in 0..max_blocks {
        let Some(tail) = data.get(offset..).filter(|tail| tail.len() >= 16) else {
            return true;
        };
        let Ok(header) = Header::parse(tail) else {
            return false;
        };
        if 16 + u64::from(header.compressed_size) > tail.len() as u64 {
            return true;
        }
        if header.next_delta == 0 {
            return false;
        }
        let Some(next) = usize::try_from(header.next_delta)
            .ok()
            .and_then(|delta| offset.checked_add(delta))
        else {
            return true;
        };
        offset = next;
    }
    false
}
pub fn decode_chain(
    data: &[u8],
    output_limit: usize,
    max_blocks: usize,
) -> io::Result<Vec<Vec<u8>>> {
    if data.len() > 128 * 1024 * 1024 {
        return Err(invalid("SLZ encoded chain exceeds input budget"));
    }
    let mut blocks = Vec::new();
    let mut offset = 0usize;
    let mut remaining = output_limit;
    loop {
        if blocks.len() >= max_blocks {
            return Err(invalid("SLZ chain exceeds block budget"));
        }
        let tail = data
            .get(offset..)
            .ok_or_else(|| invalid("SLZ chain offset out of bounds"))?;
        let header = Header::parse(tail)?;
        let compressed = usize::try_from(header.compressed_size)
            .map_err(|_| invalid("SLZ input length overflow"))?;
        let raw_size =
            usize::try_from(header.raw_size).map_err(|_| invalid("SLZ output length overflow"))?;
        if raw_size > remaining {
            return Err(invalid("SLZ chain exceeds output budget"));
        }
        let encoded = Reader::new(tail)
            .bytes(16, compressed)
            .map_err(|e| invalid(e.to_string()))?;
        // Encrypted scratch is bounded by the supplied input slice; no decompressed
        // allocation occurs until the declared aggregate output has passed its cap.
        let mut decrypted;
        let payload = if header.encrypted {
            decrypted = reserve(encoded.len())?;
            decrypted.extend_from_slice(encoded);
            decrypt(&mut decrypted);
            &decrypted[..]
        } else {
            encoded
        };
        blocks.push(decode_payload(payload, header.mode, raw_size, remaining)?);
        remaining -= raw_size;
        if header.next_delta == 0 {
            return Ok(blocks);
        }
        let delta =
            usize::try_from(header.next_delta).map_err(|_| invalid("SLZ chain delta overflow"))?;
        if delta
            < 16usize
                .checked_add(compressed)
                .ok_or_else(|| invalid("SLZ length overflow"))?
        {
            return Err(invalid("SLZ next block overlaps current payload"));
        }
        offset = offset
            .checked_add(delta)
            .ok_or_else(|| invalid("SLZ chain offset overflow"))?;
    }
}

// ---------------------------------------------------------------------------
// Encoder. The console decoders (`CDecompress::Decode`, USA 0x12B480) define
// what a stream must hold:
//
// - mode 0: `memcpy` of `raw_size` bytes;
// - mode 1: `DecodeLZOnly` (0x12ADF0) takes no length and stops only on a
//   zero-distance token (0x12AE5C), so the stream ends with one;
// - mode 2: `DecodeLZRun` (0x12A8E0) stops when the output reaches
//   `raw_size` (0x12ADD0) and has no zero-distance check;
// - mode 3: `DecodeLZWord` (0x12A440) takes no length, reads every literal
//   as a whole halfword (0x12A484..0x12A48C) and stops only on a
//   zero-distance token (0x12A4A0), so an odd last byte is a full literal
//   with a zero pad byte, and the stream ends with a zero token.
//
// None of them bounds a token by `raw_size`, so no token here reaches past
// it. Copies with a distance under 18 (mode 1: 19) units go unit by unit
// forwards (0x12A898, 0x12AC70, 0x12B1B0) and longer distances cannot overlap
// the longest token, so a match may overlap its own output exactly as in
// [`decode_payload`]. Distances never reach before the first output byte.

/// Hash-chain probes per position; bounds the work on degenerate input.
const SEARCH_DEPTH: usize = 128;
const HASH_BITS: u32 = 15;
/// Largest distance a token holds, in units (bytes; halfwords in mode 3).
const MAX_DISTANCE: usize = 4095;

#[derive(Clone, Copy)]
enum Token {
    Literal,
    Match {
        units: usize,
        distance: usize,
    },
    /// Mode 2 only: `units` bytes of `value`.
    Run {
        units: usize,
        value: u8,
    },
}
impl Token {
    fn units(self) -> usize {
        match self {
            Self::Literal => 1,
            Self::Match { units, .. } | Self::Run { units, .. } => units,
        }
    }
}

struct Matcher<'a> {
    raw: &'a [u8],
    /// Bytes per unit: 1, or 2 in mode 3.
    unit: usize,
    /// Whole units in `raw`.
    units: usize,
    min_units: usize,
    max_units: usize,
    runs: bool,
    /// Last position + 1 per hash; 0 is none.
    head: Vec<u32>,
    /// Previous position + 1 with the same hash, by position modulo 4096.
    prev: Vec<u32>,
}
impl<'a> Matcher<'a> {
    fn new(raw: &'a [u8], mode: u8) -> io::Result<Self> {
        let (unit, min_units, max_units) = match mode {
            1 => (1, 3, 18),
            // A length nibble of 15 reads as a run.
            2 => (1, 3, 17),
            _ => (2, 2, 17),
        };
        let table = |length: usize| -> io::Result<Vec<u32>> {
            let mut table = Vec::new();
            table.try_reserve_exact(length).map_err(io::Error::other)?;
            table.resize(length, 0);
            Ok(table)
        };
        Ok(Self {
            raw,
            unit,
            units: raw.len() / unit,
            min_units,
            max_units,
            runs: mode == 2,
            head: table(1 << HASH_BITS)?,
            prev: table(MAX_DISTANCE + 1)?,
        })
    }
    fn hash(&self, at: usize) -> Option<usize> {
        let start = at * self.unit;
        let key = self.raw.get(start..start + self.min_units * self.unit)?;
        let mut value = 0u32;
        for &byte in key {
            value = (value << 8) | u32::from(byte);
        }
        Some((value.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize)
    }
    fn insert(&mut self, at: usize) {
        if let Some(hash) = self.hash(at) {
            self.prev[at & MAX_DISTANCE] = self.head[hash];
            self.head[hash] = (at + 1) as u32;
        }
    }
    /// The longest match (units, distance) at unit `at`, not inserted yet.
    fn longest_match(&self, at: usize) -> Option<(usize, usize)> {
        let limit = self.max_units.min(self.units - at);
        if limit < self.min_units {
            return None;
        }
        let hash = self.hash(at)?;
        let target = &self.raw[at * self.unit..(at + limit) * self.unit];
        let mut best: Option<(usize, usize)> = None;
        let mut candidate = self.head[hash] as usize;
        for _ in 0..SEARCH_DEPTH {
            let Some(from) = candidate.checked_sub(1) else {
                break;
            };
            let distance = at - from;
            if distance == 0 || distance > MAX_DISTANCE {
                break;
            }
            // Comparing with the input itself gives overlapping matches the
            // forward copy's meaning.
            let bytes = target
                .iter()
                .zip(&self.raw[from * self.unit..])
                .take_while(|(a, b)| a == b)
                .count();
            let units = bytes / self.unit;
            if units >= self.min_units && best.is_none_or(|(length, _)| units > length) {
                best = Some((units, distance));
                if units == limit {
                    break;
                }
            }
            candidate = self.prev[from & MAX_DISTANCE] as usize;
            // A ring slot reused by a later position points forwards.
            if candidate > from {
                break;
            }
        }
        best
    }
    fn best(&self, at: usize) -> Token {
        let mut token = match self.longest_match(at) {
            Some((units, distance)) => Token::Match { units, distance },
            None => Token::Literal,
        };
        if self.runs {
            let value = self.raw[at];
            let limit = (self.units - at).min(274);
            let run = self.raw[at..at + limit]
                .iter()
                .take_while(|&&byte| byte == value)
                .count();
            // Four to 18 bytes take two token bytes, 19 to 274 three; a match
            // of the same length takes two.
            if run >= 4 && run > token.units() {
                token = Token::Run { units: run, value };
            }
        }
        token
    }
}

/// Flag groups: one flag bit per token (1 literal), LSB first, written before
/// the group's tokens; 8 tokens a group, 16 in mode 3.
struct TokenWriter {
    out: Vec<u8>,
    flags_at: usize,
    used: u32,
    group: u32,
}
impl TokenWriter {
    fn flag(&mut self, literal: bool) {
        if self.used == self.group {
            self.flags_at = self.out.len();
            self.out.push(0);
            if self.group == 16 {
                self.out.push(0);
            }
            self.used = 0;
        }
        if literal {
            let bit = 1u16 << self.used;
            self.out[self.flags_at] |= bit as u8;
            if self.group == 16 {
                self.out[self.flags_at + 1] |= (bit >> 8) as u8;
            }
        }
        self.used += 1;
    }
    fn token(&mut self, lo: u8, hi: u8) {
        self.flag(false);
        self.out.extend_from_slice(&[lo, hi]);
    }
}

fn encode_tokens(raw: &[u8], mode: u8) -> io::Result<Vec<u8>> {
    let mut matcher = Matcher::new(raw, mode)?;
    let unit = matcher.unit;
    let group = if mode == 3 { 16 } else { 8 };
    let mut writer = TokenWriter {
        out: reserve(raw.len() / 2 + 64)?,
        flags_at: 0,
        used: group,
        group,
    };
    let units = matcher.units;
    let mut at = 0;
    let mut pending: Option<Token> = None;
    while at < units {
        let token = pending.take().unwrap_or_else(|| matcher.best(at));
        matcher.insert(at);
        if !matches!(token, Token::Literal) && at + 1 < units {
            // One step of lazy evaluation: a longer token one unit on wins.
            let next = matcher.best(at + 1);
            if next.units() > token.units() {
                writer.flag(true);
                writer
                    .out
                    .extend_from_slice(&raw[at * unit..(at + 1) * unit]);
                at += 1;
                pending = Some(next);
                continue;
            }
        }
        match token {
            Token::Literal => {
                writer.flag(true);
                writer
                    .out
                    .extend_from_slice(&raw[at * unit..(at + 1) * unit]);
            }
            Token::Match { units, distance } => {
                let length = (units - matcher.min_units) as u8;
                writer.token(distance as u8, (length << 4) | (distance >> 8) as u8);
            }
            Token::Run { units, value } => {
                if units >= 19 {
                    writer.token((units - 19) as u8, 0xf0);
                    writer.out.push(value);
                } else {
                    writer.token(value, 0xf0 | (units - 3) as u8);
                }
            }
        }
        for covered in at + 1..at + token.units() {
            matcher.insert(covered);
        }
        at += token.units();
    }
    if let (3, [.., last]) = (mode, raw)
        && raw.len() % 2 == 1
    {
        // The console stores a whole halfword: the pad lands one byte past
        // `raw_size` there, and is never read here.
        writer.flag(true);
        writer.out.extend_from_slice(&[*last, 0]);
    }
    if mode != 2 {
        writer.token(0, 0);
    }
    Ok(writer.out)
}

/// Compress `raw` as a payload of `mode` (0 stored, 1 LZ, 2 LZ with runs,
/// 3 LZ in halfwords) that [`decode_payload`] and the console decoders both
/// read back to `raw`. Not encrypted; see [`encrypt`].
pub fn encode_payload(raw: &[u8], mode: u8) -> io::Result<Vec<u8>> {
    match mode {
        0 => {
            let mut out = reserve(raw.len())?;
            out.extend_from_slice(raw);
            Ok(out)
        }
        1..=3 => encode_tokens(raw, mode),
        _ => Err(invalid(format!("unsupported SLZ mode {mode}"))),
    }
}

/// One whole block: header (`next_delta` 0) and payload, without padding.
pub fn encode_block(raw: &[u8], mode: u8, encrypted: bool) -> io::Result<Vec<u8>> {
    let mut payload = encode_payload(raw, mode)?;
    if encrypted {
        encrypt(&mut payload);
    }
    let field = |value: usize| {
        u32::try_from(value)
            .map(u32::to_le_bytes)
            .map_err(|_| invalid("SLZ block size exceeds 32 bits"))
    };
    let mut out = reserve(16 + payload.len())?;
    out.extend_from_slice(if encrypted { b"SLE" } else { b"SLZ" });
    out.push(mode);
    out.extend_from_slice(&field(payload.len())?);
    out.extend_from_slice(&field(raw.len())?);
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Where a chained block starts after a re-encoded one, counted from the
/// chain's first byte. The decoders follow `next_delta` and need no
/// alignment; this copies the retail discs, whose chained blocks all start
/// on four-byte boundaries.
pub const CHAIN_ALIGNMENT: usize = 4;

/// One stored block of a chain: its offset in the chain and its header.
#[derive(Debug, Clone, Copy)]
pub struct ChainBlock {
    pub offset: usize,
    pub header: Header,
}
impl ChainBlock {
    /// End of the stored header and payload; past the end of a chain whose
    /// stream runs past its buffer (see [`stream_runs_past`]).
    pub fn payload_end(&self) -> usize {
        self.offset
            .saturating_add(16)
            .saturating_add(self.header.compressed_size as usize)
    }
}

/// The blocks of the chain at the start of `data`, following `next_delta`
/// as [`decode_chain`] does, without decoding them.
pub fn chain_blocks(data: &[u8], max_blocks: usize) -> io::Result<Vec<ChainBlock>> {
    let mut blocks = Vec::new();
    let mut offset = 0usize;
    loop {
        if blocks.len() >= max_blocks {
            return Err(invalid("SLZ chain exceeds block budget"));
        }
        let tail = data
            .get(offset..)
            .ok_or_else(|| invalid("SLZ chain offset out of bounds"))?;
        let header = Header::parse(tail)?;
        blocks.push(ChainBlock { offset, header });
        if header.next_delta == 0 {
            return Ok(blocks);
        }
        if u64::from(header.next_delta) < 16 + u64::from(header.compressed_size) {
            return Err(invalid("SLZ next block overlaps current payload"));
        }
        offset = usize::try_from(header.next_delta)
            .ok()
            .and_then(|delta| offset.checked_add(delta))
            .ok_or_else(|| invalid("SLZ chain offset overflow"))?;
    }
}

/// Rebuild an SLZ chain: blocks named in `replacements` (block index, new raw
/// bytes) are re-encoded with their original mode and encryption; every other
/// block keeps its stored bytes exactly; `next_delta` links are recomputed;
/// bytes after the last block's payload are kept.
///
/// A re-encoded block that is not the last is followed by zeros up to the
/// next [`CHAIN_ALIGNMENT`] boundary from the chain's start. A stored block
/// keeps its gap bytes too, so with no replacements the output is `data`.
pub fn rebuild_chain(
    data: &[u8],
    replacements: &[(usize, Vec<u8>)],
    max_blocks: usize,
) -> io::Result<Vec<u8>> {
    rebuild_chain_as(data, replacements, max_blocks, None)
}

/// [`rebuild_chain`] with the replaced blocks stored (mode 0) instead of
/// re-encoded: no compression work. Each keeps its block's encryption. The
/// mod layer uses this, since compressing is the mod author's job.
pub fn rebuild_chain_stored(
    data: &[u8],
    replacements: &[(usize, Vec<u8>)],
    max_blocks: usize,
) -> io::Result<Vec<u8>> {
    rebuild_chain_as(data, replacements, max_blocks, Some(0))
}

fn rebuild_chain_as(
    data: &[u8],
    replacements: &[(usize, Vec<u8>)],
    max_blocks: usize,
    mode: Option<u8>,
) -> io::Result<Vec<u8>> {
    let blocks = chain_blocks(data, max_blocks)?;
    if let Some((index, _)) = replacements
        .iter()
        .find(|(index, _)| *index >= blocks.len())
    {
        return Err(invalid(format!(
            "SLZ replacement names block {index} of a {}-block chain",
            blocks.len()
        )));
    }
    let mut out = reserve(data.len())?;
    for (index, block) in blocks.iter().enumerate() {
        let next = blocks.get(index + 1);
        // The last replacement of a block wins.
        let Some((_, raw)) = replacements.iter().rev().find(|(at, _)| *at == index) else {
            // Header, payload and gap as stored; the link is the same length.
            let end = next.map_or(data.len(), |next| next.offset);
            out.extend_from_slice(&data[block.offset..end]);
            continue;
        };
        let start = out.len();
        out.extend_from_slice(&encode_block(
            raw,
            mode.unwrap_or(block.header.mode),
            block.header.encrypted,
        )?);
        if next.is_some() {
            out.resize(out.len().next_multiple_of(CHAIN_ALIGNMENT), 0);
            let delta = u32::try_from(out.len() - start)
                .map_err(|_| invalid("SLZ chain delta exceeds 32 bits"))?;
            out[start + 12..start + 16].copy_from_slice(&delta.to_le_bytes());
        } else {
            out.extend_from_slice(data.get(block.payload_end()..).unwrap_or_default());
        }
    }
    Ok(out)
}
