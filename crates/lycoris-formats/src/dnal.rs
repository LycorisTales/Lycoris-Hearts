use crate::{chain::Segment, reader::Reader};
use std::io;

pub const MAGIC: [u8; 4] = *b"DNAL";

pub const NO_SAMPLE: i16 = 0x7fff;
/// Header words before the sample array.
pub const HEADER_BYTES: usize = 0x20;

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

/// Borrowed grid. Samples stay little-endian bytes so an unfilled cell keeps
/// its authored `0x7FFF` rather than becoming a decoded height.
#[derive(Debug, Clone, Copy)]
pub struct Grid<'a> {
    /// `+0x00`/`+0x04`: cell size. Authored as read; a zero divisor is the
    /// runtime query's problem, not a container error.
    pub cell_x: i32,
    pub cell_z: i32,
    /// `+0x08`: samples per row.
    pub stride: i32,

    pub rows: i32,
    pub min_x: i32,
    pub min_z: i32,
    pub max_x: i32,
    pub max_z: i32,
    samples: &'a [u8],
    /// Bytes after `stride * rows` samples: the authored 16-byte padding.
    pub trailing: &'a [u8],
}

impl<'a> Grid<'a> {
    pub fn sample_count(&self) -> usize {
        self.samples.len() / 2
    }
    pub fn samples(&self) -> &'a [u8] {
        self.samples
    }
    /// `index = xi + zi * stride`, checked against the authored array.
    pub fn sample(&self, xi: usize, zi: usize) -> io::Result<i16> {
        let stride = usize::try_from(self.stride).map_err(invalid)?;
        if xi >= stride {
            return Err(invalid("DNAL column outside row stride"));
        }
        let index = zi
            .checked_mul(stride)
            .and_then(|base| base.checked_add(xi))
            .ok_or_else(|| invalid("DNAL sample index overflow"))?;
        let offset = index
            .checked_mul(2)
            .ok_or_else(|| invalid("DNAL sample offset overflow"))?;
        Reader::new(self.samples)
            .u16(offset)
            .map(|value| value as i16)
            .map_err(invalid)
    }
}

/// Parse a DNAL payload (the chain segment's bytes after its 16-byte header).
pub fn parse(payload: &[u8], max_samples: usize) -> io::Result<Grid<'_>> {
    let reader = Reader::new(payload);
    let word = |offset| {
        reader
            .u32(offset)
            .map(|value| value as i32)
            .map_err(invalid)
    };
    let (stride, rows) = (word(8)?, word(0xc)?);
    if stride < 0 || rows < 0 {
        return Err(invalid("negative DNAL grid dimensions"));
    }
    let count = usize::try_from(stride)
        .ok()
        .zip(usize::try_from(rows).ok())
        .and_then(|(stride, rows)| stride.checked_mul(rows))
        .ok_or_else(|| invalid("DNAL sample count overflow"))?;
    if count > max_samples {
        return Err(invalid("DNAL sample budget exceeded"));
    }
    let bytes = count
        .checked_mul(2)
        .ok_or_else(|| invalid("DNAL sample extent overflow"))?;
    let samples = reader.bytes(HEADER_BYTES, bytes).map_err(invalid)?;
    let end = HEADER_BYTES
        .checked_add(bytes)
        .ok_or_else(|| invalid("DNAL sample extent overflow"))?;
    let trailing = payload
        .get(end..)
        .ok_or_else(|| invalid("DNAL payload shorter than its samples"))?;
    Ok(Grid {
        cell_x: word(0)?,
        cell_z: word(4)?,
        stride,
        rows,
        min_x: word(0x10)?,
        min_z: word(0x14)?,
        max_x: word(0x18)?,
        max_z: word(0x1c)?,
        samples,
        trailing,
    })
}

/// Parse one chain segment, rejecting any tag other than `DNAL`.
pub fn from_segment<'a>(segment: &Segment<'a>, max_samples: usize) -> io::Result<Grid<'a>> {
    if segment.magic != MAGIC {
        return Err(invalid("not a DNAL segment"));
    }
    parse(segment.payload(), max_samples)
}
