use crate::{
    chain::Segment,
    reader::Reader,
    texture::{Entry, ImageReference},
};
use std::io;

fn invalid(value: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, value.to_string())
}

pub const TABLE_POINTER: usize = 0x4c;
/// Smallest record that contains every field the engine reads (`+0x00..+0x20`).
pub const MINIMUM_RECORD: usize = 0x20;

pub const MORPH_EPSILON: f32 = f32::from_bits(0x3586_37bd);

/// Traversal budgets. A package needing more than this is a finding.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    pub records: usize,
    pub entries: usize,
    pub textures: usize,
    pub image_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            records: 4096,
            entries: 4096,
            textures: 65536,
            image_bytes: 16 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Record {
    pub index: usize,
    /// Payload-relative offset of the record itself.
    pub offset: usize,

    pub slot: i16,

    pub base_entries: i16,
    /// `+0x14`; morph deltas, and the length of the slot-index byte table.
    pub morph_entries: i16,

    pub variant: i16,
    /// `+0x0C` raw bits; `f32::from_bits` is the morph parameter.
    pub parameter_bits: u32,

    pub word_08: u32,
    /// `+0x1C` record stride.
    pub size: u32,
    /// Payload-relative base float block.
    pub base_at: usize,
    /// Payload-relative morph float block.
    pub morph_at: usize,
    /// Payload-relative slot-index byte table.
    pub index_at: usize,

    pub first_for_slot: bool,
}
impl Record {
    pub fn parameter(&self) -> f32 {
        f32::from_bits(self.parameter_bits)
    }

    #[must_use]
    pub fn morph_index(&self) -> u32 {
        self.word_08
    }
    fn counts(&self) -> io::Result<(usize, usize)> {
        let base = usize::try_from(self.base_entries)
            .map_err(|_| invalid("negative palette-morph base count"))?;
        let morph = usize::try_from(self.morph_entries)
            .map_err(|_| invalid("negative palette-morph morph count"))?;
        Ok((base, morph))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Applied {
    pub entries_written: usize,

    pub entries_past_storage: usize,
    /// Float lanes that are not finite, where `vftoi0` is unspecified.
    pub non_finite_lanes: usize,
}
impl Applied {
    fn absorb(&mut self, other: Self) {
        self.entries_written += other.entries_written;
        self.entries_past_storage += other.entries_past_storage;
        self.non_finite_lanes += other.non_finite_lanes;
    }
}

pub fn records(segment: &Segment<'_>, limit: usize) -> io::Result<Vec<Record>> {
    let payload = segment.payload();
    let reader = Reader::new(payload);
    let table = reader.u32(TABLE_POINTER).map_err(invalid)? as usize;
    if table == 0 {
        return Ok(Vec::new());
    }
    let count = reader.u32(table).map_err(invalid)? as i32;
    if count <= 0 {
        return Ok(Vec::new());
    }
    let count = count as usize;
    if count > limit {
        return Err(invalid("palette-morph record budget exceeded"));
    }
    let mut output = Vec::new();
    output.try_reserve_exact(count).map_err(io::Error::other)?;
    let mut at = table
        .checked_add(4)
        .ok_or_else(|| invalid("palette-morph table overflow"))?;
    let mut previous: Option<i16> = None;
    for index in 0..count {
        let r = Reader::new(reader.bytes(at, MINIMUM_RECORD).map_err(invalid)?);
        let size = r.u32(0x1c).map_err(invalid)?;
        if (size as usize) < MINIMUM_RECORD {
            return Err(invalid(format!(
                "palette-morph record {index} stride {size} cannot advance"
            )));
        }
        let slot = r.u16(0x10).map_err(invalid)? as i16;
        let base_entries = r.u16(0x12).map_err(invalid)? as i16;
        let morph_entries = r.u16(0x14).map_err(invalid)? as i16;
        let parameter = r.u32(0x0c).map_err(invalid)?;
        let base_at = at
            .checked_add(r.u32(0x18).map_err(invalid)? as usize)
            .ok_or_else(|| invalid("palette-morph base block overflow"))?;
        let base_bytes = usize::try_from(base_entries)
            .ok()
            .and_then(|n| n.checked_mul(16))
            .ok_or_else(|| invalid("negative palette-morph base count"))?;
        let morph_at = base_at
            .checked_add(base_bytes)
            .ok_or_else(|| invalid("palette-morph morph block overflow"))?;
        let morph_bytes = usize::try_from(morph_entries)
            .ok()
            .and_then(|n| n.checked_mul(16))
            .ok_or_else(|| invalid("negative palette-morph morph count"))?;
        let index_at = morph_at
            .checked_add(morph_bytes)
            .ok_or_else(|| invalid("palette-morph index block overflow"))?;
        // Bounds are checked once here so later readers cannot fabricate zeros.
        reader.bytes(base_at, base_bytes).map_err(invalid)?;
        reader.bytes(morph_at, morph_bytes).map_err(invalid)?;
        reader.bytes(index_at, morph_bytes / 16).map_err(invalid)?;
        output.push(Record {
            index,
            offset: at,
            slot,
            base_entries,
            morph_entries,
            variant: r.u16(0x16).map_err(invalid)? as i16,
            parameter_bits: parameter,
            word_08: r.u32(8).map_err(invalid)?,
            size,
            base_at,
            morph_at,
            index_at,
            first_for_slot: previous != Some(slot),
        });
        previous = Some(slot);
        at = at
            .checked_add(size as usize)
            .ok_or_else(|| invalid("palette-morph record overflow"))?;
    }
    Ok(output)
}

fn floats(payload: &[u8], at: usize, entries: usize, limit: usize) -> io::Result<Vec<[f32; 4]>> {
    if entries > limit {
        return Err(invalid("palette-morph entry budget exceeded"));
    }
    let bytes = entries
        .checked_mul(16)
        .ok_or_else(|| invalid("palette-morph block overflow"))?;
    let block = Reader::new(payload).bytes(at, bytes).map_err(invalid)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(entries)
        .map_err(io::Error::other)?;
    for entry in block.as_chunks::<16>().0 {
        let lanes = entry.as_chunks::<4>().0;
        let mut colour = [0f32; 4];
        for (slot, lane) in colour.iter_mut().zip(lanes) {
            *slot = f32::from_bits(u32::from_le_bytes(*lane));
        }
        output.push(colour);
    }
    Ok(output)
}

pub fn base_palette(payload: &[u8], record: &Record, limits: Limits) -> io::Result<Vec<[f32; 4]>> {
    let (base, _) = record.counts()?;
    floats(payload, record.base_at, base, limits.entries)
}
/// The record's morph deltas, added scaled by the morph parameter.
pub fn morph_palette(payload: &[u8], record: &Record, limits: Limits) -> io::Result<Vec<[f32; 4]>> {
    let (_, morph) = record.counts()?;
    floats(payload, record.morph_at, morph, limits.entries)
}

pub fn morph_slots<'a>(payload: &'a [u8], record: &Record) -> io::Result<&'a [u8]> {
    let (_, morph) = record.counts()?;
    Reader::new(payload)
        .bytes(record.index_at, morph)
        .map_err(invalid)
}

pub fn to_clut_bytes(colour: [f32; 4]) -> [u8; 4] {
    colour.map(|value| ((value as i32) as u32 & 0xff) as u8)
}

fn clamp_lane(value: f32) -> f32 {
    // `f32::clamp` keeps a NaN input, which is what these two VU instructions
    // leave unspecified; `Applied::non_finite_lanes` counts that case.
    value.clamp(0.0, 255.0)
}
fn clamped(colour: [f32; 4]) -> [f32; 4] {
    colour.map(clamp_lane)
}
fn non_finite(colour: [f32; 4]) -> usize {
    colour.iter().filter(|v| !v.is_finite()).count()
}
fn store(storage: &mut [u8], entry: usize, value: [u8; 4], applied: &mut Applied) {
    match entry
        .checked_mul(4)
        .and_then(|at| storage.get_mut(at..at + 4))
    {
        Some(slice) => {
            slice.copy_from_slice(&value);
            applied.entries_written += 1;
        }
        None => applied.entries_past_storage += 1,
    }
}

pub fn apply(
    payload: &[u8],
    record: &Record,
    storage: &mut [u8],
    limits: Limits,
) -> io::Result<Applied> {
    apply_with_parameter(payload, record, record.parameter(), storage, limits)
}

pub fn apply_with_parameter(
    payload: &[u8],
    record: &Record,
    parameter: f32,
    storage: &mut [u8],
    limits: Limits,
) -> io::Result<Applied> {
    let (base_count, morph_count) = record.counts()?;
    let base = base_palette(payload, record, limits)?;
    let morph = morph_palette(payload, record, limits)?;
    let slots = morph_slots(payload, record)?;
    let t = parameter;
    let mut applied = Applied::default();
    if record.first_for_slot {
        if t < MORPH_EPSILON {
            for (entry, colour) in base.iter().enumerate().take(base_count) {
                applied.non_finite_lanes += non_finite(*colour);
                store(storage, entry, to_clut_bytes(*colour), &mut applied);
            }
            return Ok(applied);
        }
        let mut cursor = 0usize;
        for (entry, colour) in base.iter().enumerate().take(base_count) {
            let matched =
                cursor < morph_count && slots.get(cursor).is_some_and(|s| usize::from(*s) == entry);
            let value = if matched {
                let delta = morph.get(cursor).copied().unwrap_or([0.0; 4]);
                cursor += 1;
                let mut sum = *colour;
                for (lane, add) in sum.iter_mut().zip(delta) {
                    *lane += add * t;
                }
                clamped(sum)
            } else {
                *colour
            };
            applied.non_finite_lanes += non_finite(value);
            store(storage, entry, to_clut_bytes(value), &mut applied);
        }
        return Ok(applied);
    }

    if t <= MORPH_EPSILON {
        return Ok(applied);
    }
    for (cursor, delta) in morph.iter().enumerate().take(morph_count) {
        let entry = usize::from(
            *slots
                .get(cursor)
                .ok_or_else(|| invalid("short index table"))?,
        );
        let Some(current) = entry
            .checked_mul(4)
            .and_then(|at| storage.get(at..at + 4))
            .and_then(|slice| <[u8; 4]>::try_from(slice).ok())
        else {
            applied.entries_past_storage += 1;
            continue;
        };
        let mut sum = [0f32; 4];
        for (lane, (byte, add)) in sum.iter_mut().zip(current.iter().zip(delta)) {
            *lane = f32::from(*byte) + add * t;
        }
        let value = clamped(sum);
        applied.non_finite_lanes += non_finite(value);
        store(storage, entry, to_clut_bytes(value), &mut applied);
    }
    Ok(applied)
}

pub const PARAMETER_QUANTISATION: f32 = 1024.0;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(default)]
pub struct LiveParameters {
    entries: [(u32, i32); Self::CAPACITY],
    len: u8,
    dropped: u16,
}

impl LiveParameters {
    /// Indices one object can drive at once before [`Self::dropped`] counts.
    pub const CAPACITY: usize = 4;

    #[must_use]
    pub fn quantise(value: f32) -> i32 {
        (value * PARAMETER_QUANTISATION) as i32
    }

    /// The parameter a quantised step stands for. Exact for whole units.
    #[must_use]
    pub fn dequantise(step: i32) -> f32 {
        step as f32 / PARAMETER_QUANTISATION
    }

    pub fn set(&mut self, index: u32, value: f32) {
        let step = Self::quantise(value);
        let len = usize::from(self.len);
        if let Some(slot) = self
            .entries
            .iter_mut()
            .take(len)
            .find(|entry| entry.0 == index)
        {
            slot.1 = step;
            return;
        }
        match self.entries.get_mut(len) {
            Some(slot) => {
                *slot = (index, step);
                self.len = self.len.saturating_add(1);
            }
            None => self.dropped = self.dropped.saturating_add(1),
        }
    }

    /// The published `(index, quantised parameter)` pairs, in publication order.
    #[must_use]
    pub fn entries(&self) -> &[(u32, i32)] {
        self.entries.get(..usize::from(self.len)).unwrap_or(&[])
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[must_use]
    pub fn dropped(&self) -> u16 {
        self.dropped
    }

    /// The parameter a record with this morph index is blended at, or `None`
    /// when nothing has written one and its authored `+0x0C` stands.
    #[must_use]
    pub fn parameter(&self, index: u32) -> Option<f32> {
        self.entries()
            .iter()
            .find(|entry| entry.0 == index)
            .map(|entry| Self::dequantise(entry.1))
    }

    #[must_use]
    pub fn any_nonzero(&self) -> bool {
        self.entries().iter().any(|entry| entry.1 != 0)
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct RecordLiveValue {
    pub offset: usize,
    pub value_bits: u32,
}
impl RecordLiveValue {
    pub fn new(offset: usize, value: f32) -> Self {
        Self {
            offset,
            value_bits: value.to_bits(),
        }
    }
    pub fn value(self) -> f32 {
        f32::from_bits(self.value_bits)
    }
}

pub fn effective_clut(
    payload: &[u8],
    all: &[Record],
    slot: i16,
    stored: &[u8],
    limits: Limits,
) -> io::Result<(Vec<u8>, Applied)> {
    effective_clut_with_values(
        payload,
        all,
        slot,
        stored,
        limits,
        &LiveParameters::default(),
    )
}

pub fn effective_clut_with_values(
    payload: &[u8],
    all: &[Record],
    slot: i16,
    stored: &[u8],
    limits: Limits,
    live: &LiveParameters,
) -> io::Result<(Vec<u8>, Applied)> {
    effective_clut_with_record_values(payload, all, slot, stored, limits, live, &[])
}

/// Apply each record's own current parameter (`+0x5C`) when given; otherwise fall back to the
/// live value for its morph index, then to the stored parameter.
/// The caller scopes record offsets to this FPS payload.
pub fn effective_clut_with_record_values(
    payload: &[u8],
    all: &[Record],
    slot: i16,
    stored: &[u8],
    limits: Limits,
    live: &LiveParameters,
    records: &[RecordLiveValue],
) -> io::Result<(Vec<u8>, Applied)> {
    let mut storage = Vec::new();
    storage
        .try_reserve_exact(stored.len())
        .map_err(io::Error::other)?;
    storage.extend_from_slice(stored);
    let mut applied = Applied::default();
    for record in all.iter().filter(|r| r.slot == slot) {
        let parameter = records
            .iter()
            .find(|value| value.offset == record.offset)
            .copied()
            .map(RecordLiveValue::value)
            .or_else(|| live.parameter(record.morph_index()))
            .unwrap_or_else(|| record.parameter());
        applied.absorb(apply_with_parameter(
            payload,
            record,
            parameter,
            &mut storage,
            limits,
        )?);
    }
    Ok((storage, applied))
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClutOverride {
    pub slot: i16,
    pub records: usize,
    /// Package offset of the SPFTEXTURE entry the slot resolves to.
    pub texture_offset: Option<usize>,
    /// Package offset of the FIS the entry references.
    pub fis_offset: Option<usize>,
    pub storage_entries: usize,
    pub applied: Applied,
    /// Entries whose four stored bytes the write-back changes.
    pub changed_entries: usize,

    pub unresolved: Option<String>,
}

fn resolve<'a>(list: &'a [Entry<'_>], slot: i16) -> Result<&'a Entry<'a>, String> {
    let mut matches = list.iter().filter(|entry| entry.id == slot);
    let entry = matches
        .next()
        .ok_or_else(|| format!("no SPFTEXTURE entry with id {slot}"))?;
    if matches.next().is_some() {
        return Err(format!("ambiguous SPFTEXTURE id {slot}"));
    }
    Ok(entry)
}

pub fn package_overrides(
    package: &[u8],
    segment: &Segment<'_>,
    limits: Limits,
) -> io::Result<Vec<ClutOverride>> {
    let payload = segment.payload();
    let all = records(segment, limits.records)?;
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let list = crate::texture::entries(package, segment, limits.textures)?;
    let mut slots: Vec<i16> = Vec::new();
    for record in &all {
        if !slots.contains(&record.slot) {
            slots.try_reserve(1).map_err(io::Error::other)?;
            slots.push(record.slot);
        }
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(slots.len())
        .map_err(io::Error::other)?;
    for slot in slots {
        let count = all.iter().filter(|r| r.slot == slot).count();
        let mut row = ClutOverride {
            slot,
            records: count,
            texture_offset: None,
            fis_offset: None,
            storage_entries: 0,
            applied: Applied::default(),
            changed_entries: 0,
            unresolved: None,
        };
        match resolve(&list, slot) {
            Err(message) => row.unresolved = Some(message),
            Ok(entry) => {
                row.texture_offset = Some(entry.package_offset);
                match entry.image {
                    ImageReference::ClutHeader { package_offset } => {
                        match package_offset.checked_sub(16) {
                            None => row.unresolved = Some("FIS reference underflow".into()),
                            Some(start) => {
                                row.fis_offset = Some(start);
                                let image = crate::fis::parse(package, start, limits.image_bytes)?;
                                row.storage_entries = image.palette_storage.len() / 4;
                                let (after, applied) = effective_clut(
                                    payload,
                                    &all,
                                    slot,
                                    image.palette_storage,
                                    limits,
                                )?;
                                row.applied = applied;
                                row.changed_entries = after
                                    .as_chunks::<4>()
                                    .0
                                    .iter()
                                    .zip(image.palette_storage.as_chunks::<4>().0)
                                    .filter(|(new, old)| new != old)
                                    .count();
                            }
                        }
                    }
                    ImageReference::Named(name) => {
                        row.unresolved = Some(format!(
                            "slot resolves to named target {:?}",
                            crate::texture::NamedTarget::from_name(name)
                        ));
                    }
                    ImageReference::Unsupported { kind, .. } => {
                        row.unresolved = Some(format!("unsupported reference kind {kind}"));
                    }
                }
            }
        }
        output.push(row);
    }
    Ok(output)
}
