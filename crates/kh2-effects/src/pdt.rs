//! PDT: one effect's header and its program body (entries, items, records).

use crate::Error;
use crate::read::*;

/// Frame word that ends an item's record list.
pub const RECORD_END: u32 = 0xffff_f000;
/// Frame counters count in 1/4096 of a frame.
pub const FRAME_ONE: i32 = 0x1000;
/// Largest frame a counter holds; reaching it means "never ends".
pub const FRAME_INFINITE: i32 = 0x6fff_f000;

#[derive(Clone, Debug, PartialEq)]
pub struct PdtHeader {
    pub bbox: [f32; 32],
    pub offset: [f32; 4],
    pub angle: [i32; 4],
    pub scale: [f32; 4],
    /// 128-bit masks of the DPD textures, shapes, models and VSFs used.
    pub use_texture: [u8; 16],
    pub use_shape: [u8; 16],
    pub use_model: [u8; 16],
    pub use_vsf: [u8; 16],
    pub work_size: i32,
    pub packet_size: i32,
    pub view_clip_stop: u8,
    pub chr_scale: u8,
    pub bind_pos_only: u8,
    pub non_ambient: u8,
    pub se_number: u16,
    pub se_volume_add: u16,
    pub se_wait: f32,
    pub bone: i32,
    pub wait: f32,
    pub reserve: i32,
}

impl PdtHeader {
    pub const SIZE: usize = 0x110;

    fn parse(d: &[u8]) -> Result<Self, Error> {
        let w = "PDT header";
        slice(d, 0, Self::SIZE, w)?;
        let f4 = |at: usize| -> Result<[f32; 4], Error> {
            Ok([
                f32_at(d, at, w)?,
                f32_at(d, at + 4, w)?,
                f32_at(d, at + 8, w)?,
                f32_at(d, at + 12, w)?,
            ])
        };
        let mask = |at: usize| -> [u8; 16] { d[at..at + 16].try_into().expect("16 bytes") };
        let mut bbox = [0.0; 32];
        for (i, b) in bbox.iter_mut().enumerate() {
            *b = f32_at(d, 4 * i, w)?;
        }
        Ok(Self {
            bbox,
            offset: f4(0x80)?,
            angle: [
                i32_at(d, 0x90, w)?,
                i32_at(d, 0x94, w)?,
                i32_at(d, 0x98, w)?,
                i32_at(d, 0x9c, w)?,
            ],
            scale: f4(0xa0)?,
            use_texture: mask(0xb0),
            use_shape: mask(0xc0),
            use_model: mask(0xd0),
            use_vsf: mask(0xe0),
            work_size: i32_at(d, 0xf0, w)?,
            packet_size: i32_at(d, 0xf4, w)?,
            view_clip_stop: d[0xf8],
            chr_scale: d[0xf9],
            bind_pos_only: d[0xfa],
            non_ambient: d[0xfb],
            se_number: u16_at(d, 0xfc, w)?,
            se_volume_add: u16_at(d, 0xfe, w)?,
            se_wait: f32_at(d, 0x100, w)?,
            bone: i32_at(d, 0x104, w)?,
            wait: f32_at(d, 0x108, w)?,
            reserve: i32_at(d, 0x10c, w)?,
        })
    }
}

/// Indices set in a 128-bit use mask.
pub fn mask_bits(m: &[u8; 16]) -> Vec<u8> {
    (0..128u8)
        .filter(|&i| m[i as usize / 8] >> (i % 8) & 1 != 0)
        .collect()
}

/// One program call of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    pub program: u32,
    /// Bytes per record.
    pub stride: u16,
    /// Number of records before the end marker.
    pub count: u16,
    /// Body offsets of the first record and of the variable-offset list.
    pub records: u32,
    pub vars: u32,
}

/// One record: its frame (in 1/4096 units) and its bytes after the frame word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub frame: i32,
    pub data: Vec<u8>,
}

/// One part template: when it lives, how it loops and what it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Body offset of this entry.
    pub offset: u32,
    pub next: u32,
    pub cv_offset: u32,
    pub flag: u32,
    pub status: u32,
    pub start: i32,
    pub total: i32,
    pub loop_start: i32,
    pub loop_end: i32,
    /// Part size before its record-pointer table; state lives at 0xa0..this.
    pub value_bytes: i32,
    pub prio: i16,
    pub items: Vec<Item>,
}

impl Entry {
    /// Size of the part's variable block (part+0xa0 onward).
    pub fn state_len(&self) -> usize {
        (self.value_bytes - 0xa0).max(0) as usize
    }
}

#[derive(Clone, Debug)]
pub struct Pdt {
    pub header: PdtHeader,
    /// Whole-effect length (1/4096 units) and loop word (bit 0 = loops).
    pub length: i32,
    pub loop_word: u32,
    /// Program ids the manager runs per-effect hooks for.
    pub programs: Vec<u32>,
    pub entry_offsets: Vec<u32>,
    pub entries: Vec<Entry>,
    /// The body: everything after the header; all offsets index this.
    pub body: Vec<u8>,
}

impl Pdt {
    pub fn parse(d: &[u8]) -> Result<Self, Error> {
        let header = PdtHeader::parse(d)?;
        let body = d[PdtHeader::SIZE..].to_vec();
        let b = &body[..];
        let w = "PDT body";
        let length = i32_at(b, 0, w)?;
        let loop_word = u32_at(b, 4, w)?;
        let (programs, _) = offset_list(b, u32_at(b, 8, w)? as usize, "PDT program list")?;
        let (entry_offsets, _) = offset_list(b, u32_at(b, 12, w)? as usize, "PDT entry list")?;

        // An entry counts only while its next link is set; the last link
        // points at an end marker.
        let mut entries: Vec<Entry> = Vec::new();
        let mut at = 0x10usize;
        loop {
            let next = u32_at(b, at, "PDT entry")?;
            if next == 0 {
                break;
            }
            if entries.iter().any(|e| e.offset as usize == at) || entries.len() > b.len() / 0x28 {
                return Err(Error::new(format!("PDT: entry chain loops at {at:#x}")));
            }
            entries.push(Self::parse_entry(b, at)?);
            at = next as usize;
        }
        Ok(Self {
            header,
            length,
            loop_word,
            programs,
            entry_offsets,
            entries,
            body,
        })
    }

    fn parse_entry(b: &[u8], a: usize) -> Result<Entry, Error> {
        let w = "PDT entry";
        let n = i16_at(b, a + 0x26, w)?;
        if n < 0 || n as usize > b.len() / 16 {
            return Err(Error::new(format!("PDT entry at {a:#x}: {n} items")));
        }
        let mut items = Vec::with_capacity(n as usize);
        for i in 0..n as usize {
            let q = a + 0x28 + i * 16;
            items.push(Item {
                program: u32_at(b, q, w)?,
                stride: u16_at(b, q + 4, w)?,
                count: u16_at(b, q + 6, w)?,
                records: u32_at(b, q + 8, w)?,
                vars: u32_at(b, q + 12, w)?,
            });
        }
        Ok(Entry {
            offset: a as u32,
            next: u32_at(b, a, w)?,
            cv_offset: u32_at(b, a + 4, w)?,
            flag: u32_at(b, a + 8, w)?,
            status: u32_at(b, a + 12, w)?,
            start: i32_at(b, a + 0x10, w)?,
            total: i32_at(b, a + 0x14, w)?,
            loop_start: i32_at(b, a + 0x18, w)?,
            loop_end: i32_at(b, a + 0x1c, w)?,
            value_bytes: i32_at(b, a + 0x20, w)?,
            prio: i16_at(b, a + 0x24, w)?,
            items,
        })
    }

    pub fn loops(&self) -> bool {
        self.loop_word & 1 != 0
    }

    /// The `i`th variable offset of an item.
    pub fn var(&self, item: &Item, i: usize) -> Result<i32, Error> {
        i32_at(&self.body, item.vars as usize + 4 * i, "PDT variable list")
    }

    /// An item's records up to the end marker (at most `count + 1` are read).
    pub fn records(&self, item: &Item) -> Result<Vec<Record>, Error> {
        let stride = item.stride as usize;
        let mut out = Vec::new();
        let mut at = item.records as usize;
        for _ in 0..=item.count {
            let frame = u32_at(&self.body, at, "PDT record")?;
            if frame == RECORD_END || stride < 4 {
                break;
            }
            out.push(Record {
                frame: frame as i32,
                data: slice(&self.body, at + 4, stride - 4, "PDT record")?.to_vec(),
            });
            at += stride;
        }
        Ok(out)
    }
}
