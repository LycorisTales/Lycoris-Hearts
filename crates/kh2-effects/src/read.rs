//! Bounds-checked little-endian reads.

use crate::Error;

pub(crate) fn slice<'a>(d: &'a [u8], at: usize, len: usize, what: &str) -> Result<&'a [u8], Error> {
    at.checked_add(len)
        .and_then(|end| d.get(at..end))
        .ok_or_else(|| {
            Error::new(format!(
                "{what}: {len} bytes at {at:#x} past end {:#x}",
                d.len()
            ))
        })
}

pub(crate) fn u8_at(d: &[u8], at: usize, what: &str) -> Result<u8, Error> {
    Ok(slice(d, at, 1, what)?[0])
}

pub(crate) fn u16_at(d: &[u8], at: usize, what: &str) -> Result<u16, Error> {
    let b = slice(d, at, 2, what)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

pub(crate) fn i16_at(d: &[u8], at: usize, what: &str) -> Result<i16, Error> {
    Ok(u16_at(d, at, what)? as i16)
}

pub(crate) fn u32_at(d: &[u8], at: usize, what: &str) -> Result<u32, Error> {
    let b = slice(d, at, 4, what)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub(crate) fn i32_at(d: &[u8], at: usize, what: &str) -> Result<i32, Error> {
    Ok(u32_at(d, at, what)? as i32)
}

pub(crate) fn f32_at(d: &[u8], at: usize, what: &str) -> Result<f32, Error> {
    Ok(f32::from_bits(u32_at(d, at, what)?))
}

pub(crate) fn u64_at(d: &[u8], at: usize, what: &str) -> Result<u64, Error> {
    let lo = u32_at(d, at, what)? as u64;
    let hi = u32_at(d, at + 4, what)? as u64;
    Ok(lo | hi << 32)
}

/// A count followed by that many u32 offsets.
pub(crate) fn offset_list(d: &[u8], at: usize, what: &str) -> Result<(Vec<u32>, usize), Error> {
    let n = u32_at(d, at, what)? as usize;
    // Every offset needs four bytes, so a count larger than the data is corrupt.
    if n > d.len() / 4 {
        return Err(Error::new(format!(
            "{what}: list of {n} at {at:#x} cannot fit"
        )));
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        out.push(u32_at(d, at + 4 + 4 * i, what)?);
    }
    Ok((out, at + 4 + 4 * n))
}
