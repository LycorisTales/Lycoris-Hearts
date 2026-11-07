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
