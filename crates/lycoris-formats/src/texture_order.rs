//! FISA texture-order payload from InitializeDirect27F8E0; owner addresses are offsets.
use crate::{chain::Segment, reader::Reader};
use std::io;

#[derive(Debug)]
pub struct TextureOrder {
    pub mode: u16,
    pub span: i32,
    pub textures: Vec<usize>,
    pub durations: Vec<i32>,
}

pub const ORDER_TABLE_POINTER: usize = 0x48;

pub const SCROLL_TABLE_POINTER: usize = 0x44;
pub const ORDER_RECORD_SIZE: usize = 16;
pub const SCROLL_RECORD_SIZE: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OrderRecord {
    pub index: usize,
    /// Payload-relative offset of the record.
    pub offset: usize,

    pub slot: i32,

    pub id: u32,
    /// `+0x00`/`+0x04`, carried without a reader.
    pub unread: [u32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScrollRecord {
    pub index: usize,
    pub offset: usize,

    pub slot: i32,

    pub window: [i32; 4],

    pub far: [i32; 2],

    pub mode: u8,
    /// `+0x28` -> `anim+0x3C`, the identifier.
    pub id: u32,

    pub rate_bits: u32,
}
impl ScrollRecord {
    pub fn rate(&self) -> f32 {
        f32::from_bits(self.rate_bits)
    }
}

pub const SCROLL_INVERSE_TAU: f32 = f32::from_bits(0x3E22_F9A5);

pub fn camera_scroll_counters(
    record: &ScrollRecord,
    axis: [f32; 3],
    to_camera: [f32; 3],
) -> io::Result<[i32; 2]> {
    let unsupported = |reason| io::Error::new(io::ErrorKind::Unsupported, reason);
    if record.mode != 2 {
        return Err(unsupported("texture scroll is not camera driven"));
    }
    let normalize = |v: [f32; 3]| -> io::Result<[f32; 3]> {
        if !v.iter().all(|value| value.is_finite()) {
            return Err(unsupported("nonfinite vector into Normalize3"));
        }
        let length = ((v[0] * v[0] + v[1] * v[1]) + v[2] * v[2]).sqrt();
        if length <= 0.0 || !length.is_finite() {
            return Err(unsupported("zero or nonfinite vector into Normalize3"));
        }
        Ok([v[0] / length, v[1] / length, v[2] / length])
    };
    let a = normalize(axis)?;
    let b = normalize(to_camera)?;
    let dot = (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2];
    let scale = 2.0 * dot;
    let r: [f32; 3] = std::array::from_fn(|i| scale * a[i] - b[i]);
    let u_fraction = 0.5 - r[2].abs().atan2(r[0]) * SCROLL_INVERSE_TAU;
    let v_fraction = 0.5 - r[1].atan2(r[2]) * SCROLL_INVERSE_TAU;
    let span = [
        record.window[2].wrapping_sub(record.window[0]),
        record.window[3].wrapping_sub(record.window[1]),
    ];
    if span[0] <= 0 || span[1] <= 0 {
        return Err(unsupported("texture scroll window has no positive span"));
    }
    let rate = record.rate();
    let counters = [
        rate * (u_fraction * span[0] as f32),
        rate * (v_fraction * span[1] as f32),
    ];
    if !counters.iter().all(|value| value.is_finite()) {
        return Err(unsupported("nonfinite texture scroll counter"));
    }
    Ok([counters[0] as i32, counters[1] as i32])
}
fn table(payload: &[u8], pointer: usize, limit: usize) -> io::Result<Option<(usize, usize)>> {
    let reader = Reader::new(payload);
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "invalid SPF attachment table");
    let at = reader.u32(pointer).map_err(|_| bad())? as usize;
    if at == 0 {
        return Ok(None);
    }

    let count = reader.u32(at).map_err(|_| bad())? as i32;
    if count <= 0 {
        return Ok(None);
    }
    let count = count as usize;
    if count > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SPF attachment record budget exceeded",
        ));
    }
    Ok(Some((at.checked_add(4).ok_or_else(bad)?, count)))
}

/// The FISA flip-book attachment records of one SPF payload, in table order.
pub fn order_records(segment: &Segment<'_>, limit: usize) -> io::Result<Vec<OrderRecord>> {
    let payload = segment.payload();
    let Some((mut at, count)) = table(payload, ORDER_TABLE_POINTER, limit)? else {
        return Ok(Vec::new());
    };
    let reader = Reader::new(payload);
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "invalid FISA attachment record");
    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(io::Error::other)?;
    for index in 0..count {
        let r = Reader::new(reader.bytes(at, ORDER_RECORD_SIZE).map_err(|_| bad())?);
        out.push(OrderRecord {
            index,
            offset: at,
            slot: r.u32(8).map_err(|_| bad())? as i32,
            id: r.u32(12).map_err(|_| bad())?,
            unread: [r.u32(0).map_err(|_| bad())?, r.u32(4).map_err(|_| bad())?],
        });
        at = at.checked_add(ORDER_RECORD_SIZE).ok_or_else(bad)?;
    }
    Ok(out)
}

/// The texture-scroll attachment records of one SPF payload, in table order.
pub fn scroll_records(segment: &Segment<'_>, limit: usize) -> io::Result<Vec<ScrollRecord>> {
    let payload = segment.payload();
    let Some((mut at, count)) = table(payload, SCROLL_TABLE_POINTER, limit)? else {
        return Ok(Vec::new());
    };
    let reader = Reader::new(payload);
    let bad = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid scroll attachment record",
        )
    };
    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(io::Error::other)?;
    for index in 0..count {
        let r = Reader::new(reader.bytes(at, SCROLL_RECORD_SIZE).map_err(|_| bad())?);
        let word = |o: usize| r.u32(o).map_err(|_| bad());
        out.push(ScrollRecord {
            index,
            offset: at,
            slot: word(0x08)? as i32,
            window: [
                word(0x0c)? as i32,
                word(0x10)? as i32,
                word(0x14)? as i32,
                word(0x18)? as i32,
            ],
            far: [word(0x1c)? as i32, word(0x20)? as i32],
            // `sb v0, 0x300(a1)` keeps only the low byte of the stored word.
            mode: (word(0x24)? & 0xff) as u8,
            id: word(0x28)?,
            rate_bits: word(0x2c)?,
        });
        at = at.checked_add(SCROLL_RECORD_SIZE).ok_or_else(bad)?;
    }
    Ok(out)
}

pub fn find_attachment(
    data: &[u8],
    texture_offset: usize,
    linked_payload: Option<usize>,
    force_inline: bool,
    max_chunks: usize,
    max_entries: usize,
) -> io::Result<Option<TextureOrder>> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid texture order attachment chain",
        )
    };
    let reader = Reader::new(data);
    reader.bytes(texture_offset, 0x30).map_err(|_| invalid())?;
    let origin = match linked_payload.filter(|_| !force_inline) {
        Some(payload) => payload.checked_sub(16).ok_or_else(invalid)?,
        None => texture_offset.checked_add(0x30).ok_or_else(invalid)?,
    };
    let mut current = origin;
    for _ in 0..max_chunks {
        if reader.bytes(current, 4).map_err(|_| invalid())? == b"FISA" {
            return parse_at(data, current, origin, max_entries).map(Some);
        }
        let link = reader
            .u32(current.checked_add(12).ok_or_else(invalid)?)
            .map_err(|_| invalid())? as usize;
        if link == 0 {
            return Ok(None);
        }
        // Checked forward offsets diagnose overflow instead of wrapping host
        // addresses and potentially looping on malformed input.
        current = current.checked_add(link).ok_or_else(invalid)?;
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "texture order chunk budget exceeded",
    ))
}

pub fn parse_at(
    data: &[u8],
    chunk_offset: usize,
    attachment_base: usize,
    max_entries: usize,
) -> io::Result<TextureOrder> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid FISA texture order");
    let reader = Reader::new(data);
    if reader.bytes(chunk_offset, 4).map_err(|_| invalid())? != b"FISA"
        || attachment_base >= data.len()
    {
        return Err(invalid());
    }
    let payload = chunk_offset.checked_add(16).ok_or_else(invalid)?;
    let header = Reader::new(reader.bytes(payload, 8).map_err(|_| invalid())?);
    let count = usize::from(header.u16(0).map_err(|_| invalid())?);
    if count > max_entries {
        return Err(invalid());
    }
    let mode = header.u16(2).map_err(|_| invalid())?;
    let span = header.u32(4).map_err(|_| invalid())? as i32;
    let entries = payload.checked_add(8).ok_or_else(invalid)?;
    let bytes = reader
        .bytes(entries, count.checked_mul(8).ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let mut textures = Vec::new();
    let mut durations = Vec::new();
    textures
        .try_reserve_exact(count)
        .map_err(io::Error::other)?;
    durations
        .try_reserve_exact(count)
        .map_err(io::Error::other)?;
    for entry in bytes.as_chunks::<8>().0 {
        let record = Reader::new(entry);
        let relative = record.u32(0).map_err(|_| invalid())? as usize;
        let target = attachment_base
            .checked_add(relative)
            .filter(|&v| v < data.len())
            .ok_or_else(invalid)?;
        textures.push(target);
        durations.push(record.u32(4).map_err(|_| invalid())? as i32);
    }
    Ok(TextureOrder {
        mode,
        span,
        textures,
        durations,
    })
}
