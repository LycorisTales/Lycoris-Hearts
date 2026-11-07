use std::{fmt, ops::Range};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReadError {
    pub offset: usize,
    pub length: usize,
    pub available: usize,
}
impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid byte range at {} of length {} (buffer {})",
            self.offset, self.length, self.available
        )
    }
}
impl std::error::Error for ReadError {}

pub fn checked_range(
    offset: usize,
    length: usize,
    available: usize,
) -> Result<Range<usize>, ReadError> {
    match offset.checked_add(length) {
        Some(end) if end <= available => Ok(offset..end),
        _ => Err(ReadError {
            offset,
            length,
            available,
        }),
    }
}

#[derive(Clone, Copy)]
pub struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }
    pub fn bytes(self, offset: usize, length: usize) -> Result<&'a [u8], ReadError> {
        let range = checked_range(offset, length, self.0.len())?;
        self.0.get(range).ok_or(ReadError {
            offset,
            length,
            available: self.0.len(),
        })
    }
    pub fn array<const N: usize>(self, offset: usize) -> Result<[u8; N], ReadError> {
        let mut result = [0; N];
        result.copy_from_slice(self.bytes(offset, N)?);
        Ok(result)
    }
    pub fn u16(self, offset: usize) -> Result<u16, ReadError> {
        Ok(u16::from_le_bytes(self.array(offset)?))
    }
    pub fn u32(self, offset: usize) -> Result<u32, ReadError> {
        Ok(u32::from_le_bytes(self.array(offset)?))
    }
}

#[cfg(test)]
#[path = "../tests/unit/reader/tests.rs"]
mod tests;
