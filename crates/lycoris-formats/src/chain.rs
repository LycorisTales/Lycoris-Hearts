//! Borrowed traversal of 16-byte package headers. Unknown tags are retained.
use crate::reader::Reader;
use std::io;
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
#[derive(Debug, Clone, Copy)]
pub struct Segment<'a> {
    pub magic: [u8; 4],
    pub offset: usize,
    pub previous_size: u32,
    pub next_delta: u32,
    pub data: &'a [u8],
}
impl<'a> Segment<'a> {
    /// Bytes after the 16-byte header. A segment built with fewer than sixteen
    /// bytes of `data` has an empty payload rather than an out-of-range index
    /// (robustness finding RB-001); `segments` never builds such a segment.
    pub fn payload(&self) -> &'a [u8] {
        self.data.get(16..).unwrap_or(&[])
    }
}
/// Forward-only traversal, bounded by both the input and an explicit segment cap.
/// The previous-size field is exposed but not used as a backwards link.
pub fn segments(bytes: &[u8], limit: usize) -> io::Result<Vec<Segment<'_>>> {
    let reader = Reader::new(bytes);
    let mut offset = 0usize;
    let mut result = Vec::new();
    loop {
        if result.len() >= limit {
            return Err(invalid("package segment limit exceeded"));
        }
        let header = Reader::new(
            reader
                .bytes(offset, 16)
                .map_err(|e| invalid(e.to_string()))?,
        );
        let magic = header.array(0).map_err(|e| invalid(e.to_string()))?;
        let size = header.u32(4).map_err(|e| invalid(e.to_string()))? as usize;
        let previous_size = header.u32(8).map_err(|e| invalid(e.to_string()))?;
        let next_delta = header.u32(12).map_err(|e| invalid(e.to_string()))?;
        let length = size
            .checked_add(16)
            .ok_or_else(|| invalid("package size overflow"))?;
        let data = reader
            .bytes(offset, length)
            .map_err(|e| invalid(e.to_string()))?;
        result.try_reserve(1).map_err(io::Error::other)?;
        result.push(Segment {
            magic,
            offset,
            previous_size,
            next_delta,
            data,
        });
        if next_delta == 0 {
            return Ok(result);
        }
        if (next_delta as usize) < length {
            return Err(invalid("package link overlaps current segment"));
        }
        offset = offset
            .checked_add(next_delta as usize)
            .ok_or_else(|| invalid("package link overflow"))?;
    }
}
