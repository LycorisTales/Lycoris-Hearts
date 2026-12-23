//! BAR archives.

use crate::{Reader, bad};
use std::io;

#[derive(Clone, Debug)]
pub struct BarEntry {
    pub kind: u16,
    pub duplicate: u16,
    pub name: String,
    pub offset: u32,
    pub size: u32,
}

impl BarEntry {
    /// The entry's bytes inside `bar` (the archive it was listed from).
    pub fn data<'a>(&self, bar: &'a [u8]) -> io::Result<&'a [u8]> {
        let s = self.offset as usize;
        let e = s + self.size as usize;
        bar.get(s..e)
            .ok_or_else(|| bad(format!("BAR entry {} out of range", self.name)))
    }
}

pub fn is_bar(data: &[u8]) -> bool {
    data.len() >= 16 && &data[..4] == b"BAR\x01"
}

pub fn entries(data: &[u8]) -> io::Result<Vec<BarEntry>> {
    if !is_bar(data) {
        return Err(bad("not a BAR archive"));
    }
    let mut r = Reader::at(data, 4)?;
    let n = r.u32()? as usize;
    let mut r = Reader::at(data, 16)?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let kind = r.u16()?;
        let duplicate = r.u16()?;
        let raw = r.bytes(4)?;
        let end = raw.iter().position(|&c| c == 0).unwrap_or(4);
        let name = String::from_utf8_lossy(&raw[..end]).into_owned();
        let offset = r.u32()?;
        let size = r.u32()?;
        out.push(BarEntry {
            kind,
            duplicate,
            name,
            offset,
            size,
        });
    }
    Ok(out)
}
