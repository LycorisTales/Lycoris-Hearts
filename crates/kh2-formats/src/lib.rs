//! KH2 disc and file readers.

pub mod anb;
pub mod bar;
pub mod mdlx;
pub mod mset;
mod read;
pub mod seqd;

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

pub(crate) use read::{Reader, bad};

const SECTOR: u64 = 2048;

/// One file inside KH2.IMG, as listed by KH2.IDX.
#[derive(Clone, Copy, Debug)]
pub struct IdxEntry {
    pub hash32: u32,
    pub hash16: u16,
    pub block_description: u16,
    pub offset: u32,
    pub length: u32,
}

impl IdxEntry {
    pub fn is_compressed(&self) -> bool {
        self.block_description & 0x4000 != 0
    }
    pub fn is_streamed(&self) -> bool {
        self.block_description & 0x8000 != 0
    }
    pub fn block_length(&self) -> u32 {
        (self.block_description & 0x3fff) as u32
    }
}

/// Read-only access to KH2.IMG files of an ISO image.
pub struct Kh2Disc {
    iso: File,
    img_lba: u64,
    entries: HashMap<(u32, u16), IdxEntry>,
}

impl Kh2Disc {
    pub fn open(iso: &Path) -> io::Result<Self> {
        let mut file = File::open(iso)?;
        let root = iso_root(&mut file)?;
        let (idx_lba, idx_size) = *root
            .get("KH2.IDX")
            .ok_or_else(|| bad("KH2.IDX not in the ISO root"))?;
        let (img_lba, _) = *root
            .get("KH2.IMG")
            .ok_or_else(|| bad("KH2.IMG not in the ISO root"))?;
        let idx = read_at(&mut file, idx_lba as u64 * SECTOR, idx_size as usize)?;
        let entries = parse_idx(&idx)?
            .into_iter()
            .map(|e| ((e.hash32, e.hash16), e))
            .collect();
        Ok(Self {
            iso: file,
            img_lba: img_lba as u64,
            entries,
        })
    }

    pub fn entry(&self, name: &str) -> Option<IdxEntry> {
        let b = name.as_bytes();
        self.entries.get(&(hash32(b), hash16(b))).copied()
    }

    pub fn read(&mut self, name: &str) -> io::Result<Vec<u8>> {
        let e = self.entry(name).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("{name} not in KH2.IDX"))
        })?;
        let pos = (self.img_lba + e.offset as u64) * SECTOR;
        if e.is_compressed() {
            let len = (e.block_length() as usize + 1) * SECTOR as usize;
            let data = decompress(&read_at(&mut self.iso, pos, len)?);
            if data.len() != e.length as usize {
                return Err(bad(format!(
                    "{name}: decompressed {} bytes, IDX says {}",
                    data.len(),
                    e.length
                )));
            }
            Ok(data)
        } else {
            read_at(&mut self.iso, pos, e.length as usize)
        }
    }
}

fn read_at(f: &mut File, pos: u64, len: usize) -> io::Result<Vec<u8>> {
    f.seek(SeekFrom::Start(pos))?;
    let mut buf = Vec::with_capacity(len);
    f.take(len as u64).read_to_end(&mut buf)?;
    Ok(buf)
}

/// Root directory of an ISO9660 image: name (without ";1") to (LBA, size).
pub fn iso_root(f: &mut File) -> io::Result<HashMap<String, (u32, u32)>> {
    let pvd = read_at(f, 16 * SECTOR, SECTOR as usize)?;
    if pvd.len() < 190 || pvd[0] != 1 || &pvd[1..6] != b"CD001" {
        return Err(bad("no ISO9660 primary volume descriptor"));
    }
    let root = &pvd[156..190];
    let lba = u32::from_le_bytes(root[2..6].try_into().unwrap());
    let size = u32::from_le_bytes(root[10..14].try_into().unwrap());
    let dir = read_at(f, lba as u64 * SECTOR, size as usize)?;
    let mut out = HashMap::new();
    let mut i = 0usize;
    while i < dir.len() {
        let len = dir[i] as usize;
        if len == 0 {
            i = (i / SECTOR as usize + 1) * SECTOR as usize;
            continue;
        }
        if len < 33 || i + len > dir.len() {
            break;
        }
        let r = &dir[i..i + len];
        let lba = u32::from_le_bytes(r[2..6].try_into().unwrap());
        let size = u32::from_le_bytes(r[10..14].try_into().unwrap());
        let nl = r[32] as usize;
        if 33 + nl <= r.len() {
            let name = String::from_utf8_lossy(&r[33..33 + nl]);
            let name = name.split(';').next().unwrap_or("").to_string();
            out.insert(name, (lba, size));
        }
        i += len;
    }
    Ok(out)
}

pub fn parse_idx(idx: &[u8]) -> io::Result<Vec<IdxEntry>> {
    let mut r = Reader::new(idx);
    let n = r.u32()? as usize;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        out.push(IdxEntry {
            hash32: r.u32()?,
            hash16: r.u16()?,
            block_description: r.u16()?,
            offset: r.u32()?,
            length: r.u32()?,
        });
    }
    Ok(out)
}

/// CRC32 (poly 0x04C11DB7, MSB first, init and final xor all ones) of a file name.
pub fn hash32(name: &[u8]) -> u32 {
    let mut c: u32 = 0xffff_ffff;
    for &x in name {
        c ^= (x as u32) << 24;
        for _ in 0..8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ 0x04c1_1db7
            } else {
                c << 1
            };
        }
    }
    !c
}

/// CRC16 (poly 0x1021, init and final xor all ones) over the reversed file name.
pub fn hash16(name: &[u8]) -> u16 {
    let mut s: u16 = 0xffff;
    for &x in name.iter().rev() {
        s ^= (x as u16) << 8;
        for _ in 0..8 {
            s = if s & 0x8000 != 0 {
                (s << 1) ^ 0x1021
            } else {
                s << 1
            };
        }
    }
    !s
}

/// KH2.IMG decompression: backwards LZ with a key byte; the size sits before the trailing key.
pub fn decompress(src: &[u8]) -> Vec<u8> {
    if src.is_empty() {
        return Vec::new();
    }
    let mut si = src.len() as isize - 1;
    let mut key = 0u8;
    while si > 0 {
        key = src[si as usize];
        si -= 1;
        if key != 0 {
            break;
        }
    }
    if si < 3 {
        return Vec::new();
    }
    let at = |i: isize| src[i as usize] as usize;
    let size = at(si) | (at(si - 1) << 8) | (at(si - 2) << 16) | (at(si - 3) << 24);
    si -= 4;
    let mut dst = vec![0u8; size];
    let mut di = size as isize - 1;
    while di >= 0 && si >= 0 {
        let x = src[si as usize];
        si -= 1;
        if x == key && si >= 0 {
            let ci = src[si as usize] as isize;
            si -= 1;
            if ci > 0 && si >= 0 {
                let cl = src[si as usize] as usize;
                si -= 1;
                for _ in 0..cl + 3 {
                    if di < 0 {
                        break;
                    }
                    let from = (di + ci) as usize;
                    dst[di as usize] = if from < size { dst[from] } else { 0 };
                    di -= 1;
                }
            } else {
                dst[di as usize] = x;
                di -= 1;
            }
        } else {
            dst[di as usize] = x;
            di -= 1;
        }
    }
    dst
}
