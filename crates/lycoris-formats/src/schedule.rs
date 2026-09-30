use crate::{kods::Kods, reader::Reader, slz, source::AssetSource};
use lycoris_core::DiskIndex;
use serde::Serialize;
use std::io;

pub const SELECT_FILE: DiskIndex = DiskIndex(184);
pub const LIST_FILE: DiskIndex = DiskIndex(185);

pub const INDEX_FILE: DiskIndex = DiskIndex(5);
/// File 5's top-level slot whose external table indexes file 185.
pub const LIST_INDEX_SLOT: usize = 7;

pub const PERSON_COUNT: usize = 0x131;

pub const NO_LIST_NUMBER: usize = 0;

pub const ACT_SUB_MODE4: usize = 0;
pub const ACT_SUB_RMF: usize = 1;
pub const ACT_SUB_MODE2: usize = 2;
pub const ACT_SUB_MODE_D: usize = 4;
pub const ACT_SUB_MODE_C: usize = 5;
/// A schedule list must open with the EVD container magic.
pub const EVD_MAGIC: [u8; 4] = *b"EVD\x01";

pub const MARKER_OPCODE: u8 = 0xf0;

pub const SCHEDULE_MARKER_MODE: u8 = 1;
/// The marker mode an action script uses for its 0..10000 percent labels.
pub const PERCENT_MARKER_MODE: u8 = 2;

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Marker {
    pub offset: usize,
    pub word: u32,
    pub mode: u8,
    pub seconds: u32,
    pub ticks: u32,
    /// Bit 19: `person+0x331` bit 0.
    pub restart_flag: bool,
}

/// Decode one word as a marker, or `None` when it is an ordinary command.
pub fn marker(offset: usize, word: u32) -> Option<Marker> {
    if word as u8 != MARKER_OPCODE {
        return None;
    }
    let value = word >> 8;
    let seconds = value & 0x1_ffff;
    Some(Marker {
        offset,
        word,
        mode: ((word >> 28) & 7) as u8,
        seconds,
        ticks: seconds.saturating_mul(60),
        restart_flag: (value >> 19) & 1 != 0,
    })
}

pub fn markers(list: &[u8], budget: usize) -> io::Result<Vec<Marker>> {
    let reader = Reader::new(list);
    let mut result = Vec::new();
    let mut cursor = 0x0c;
    let mut walked = 0usize;
    while let Ok(word) = reader.u32(cursor) {
        if walked == budget {
            return Err(invalid("EVD command budget exceeded"));
        }
        walked += 1;
        let opcode = word as u8;
        let next = if opcode >= 0xf0 {
            cursor.checked_add(4)
        } else {
            usize::try_from((word >> 8) & 0xff)
                .ok()
                .and_then(|count| count.checked_mul(4))
                .and_then(|operands| operands.checked_add(4))
                .and_then(|length| cursor.checked_add(length))
        }
        .ok_or_else(|| invalid("EVD cursor overflow"))?;
        if next > list.len() {
            return Ok(result);
        }
        if let Some(marker) = marker(cursor, word) {
            result.try_reserve(1).map_err(io::Error::other)?;
            result.push(marker);
        }
        if opcode == 0xff {
            return Ok(result);
        }
        cursor = next;
    }
    Ok(result)
}

/// `lycoris_vfs.is_compressed` / `decompress[0]`: an SLZ/SLE block decodes to
/// its first block, anything else is already the payload. The chain's further
/// blocks are deliberately not joined; a caller that needs them addresses them.
fn unwrap_block(bytes: &[u8], limit: usize) -> io::Result<Vec<u8>> {
    if !matches!(bytes.get(..3), Some(b"SLZ") | Some(b"SLE")) {
        let mut copy = Vec::new();
        copy.try_reserve_exact(bytes.len())
            .map_err(io::Error::other)?;
        copy.extend_from_slice(bytes);
        return Ok(copy);
    }
    let header = slz::Header::parse(bytes)?;
    let payload = Reader::new(bytes)
        .bytes(16, header.compressed_size as usize)
        .map_err(invalid)?;
    let mut scratch = Vec::new();
    let payload = if header.encrypted {
        scratch
            .try_reserve_exact(payload.len())
            .map_err(io::Error::other)?;
        scratch.extend_from_slice(payload);
        slz::decrypt(&mut scratch);
        &scratch
    } else {
        payload
    };
    slz::decode_payload(payload, header.mode, header.raw_size as usize, limit)
}

/// One list number a block answers, and the payload it answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ListNumber {
    pub number: usize,
    /// Highest number sharing this payload. This is an archive alias label,
    /// not a replacement for the selected kind-7 action number.
    pub canonical: usize,
    /// Index into [`PersonBlock::payloads`].
    pub payload: usize,
    pub bytes: usize,
}
impl ListNumber {
    pub fn aliased(&self) -> bool {
        self.number != self.canonical
    }
}

/// One person's file-185 block: distinct list payloads plus every number the
/// block answers with one of them. Numbers are never renumbered.
#[derive(Debug)]
pub struct PersonBlock {
    pub person: usize,
    pub offset: u64,
    pub bytes: u64,
    pub numbers: Vec<ListNumber>,
    payloads: Vec<Vec<u8>>,
}
impl PersonBlock {
    pub fn list(&self, number: usize) -> Option<&[u8]> {
        self.numbers
            .iter()
            .find(|entry| entry.number == number)
            .and_then(|entry| self.payloads.get(entry.payload))
            .map(Vec::as_slice)
    }
    pub fn payloads(&self) -> &[Vec<u8>] {
        &self.payloads
    }
    pub fn aliases(&self) -> impl Iterator<Item = &ListNumber> {
        self.numbers.iter().filter(|entry| entry.aliased())
    }
}

/// One file-185 slot-7 entry, kept whether or not it holds anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BlockEntry {
    pub person: usize,
    pub offset: u64,
    pub bytes: u64,
}

#[derive(Debug)]
pub struct SelectScript {
    pub number: usize,
    pub canonical: usize,
    pub payload: Vec<u8>,
}

/// Owns files 184, 185 and the slot-7 block table for one source. Load it in
/// preparation; nothing here reads the source again.
pub struct ScheduleData {
    select: Vec<u8>,
    lists: Vec<u8>,
    entries: Vec<BlockEntry>,
    limit: usize,
}

impl ScheduleData {
    pub fn load(source: &dyn AssetSource, limit: usize) -> io::Result<Self> {
        let read = |file: DiskIndex| -> io::Result<Vec<u8>> {
            let bytes = source.size(file)?;
            if bytes > limit as u64 {
                return Err(invalid("schedule file exceeds byte limit"));
            }
            source.read_range(file, 0, bytes)
        };
        let index = read(INDEX_FILE)?;
        let table = Kods::parse(&index, 0)?
            .internal_address(LIST_INDEX_SLOT)?
            .ok_or_else(|| invalid("datacenter index has no schedule-list slot"))?;
        let table = unwrap_block(index.get(table..).unwrap_or(&[]), limit)?;
        let lists = read(LIST_FILE)?;
        let external = Kods::parse(&table, 0)?;
        let mut entries = Vec::new();
        // The final slot bounds the last entry and is not itself an entry, as
        // GetKodsDataOffset's `idx < count - 1` test says.
        for person in 0..external.count.saturating_sub(1) {
            let Some(span) = external.external_span(person, lists.len() as u64)? else {
                continue;
            };
            entries.try_reserve(1).map_err(io::Error::other)?;
            entries.push(BlockEntry {
                person,
                offset: span.start,
                bytes: span.end.saturating_sub(span.start),
            });
        }
        Ok(Self {
            select: read(SELECT_FILE)?,
            lists,
            entries,
            limit,
        })
    }

    /// Every slot-7 entry, including the empty spans that still hold a number.
    pub fn entries(&self) -> &[BlockEntry] {
        &self.entries
    }

    /// The entries that actually address bytes of file 185.
    pub fn blocks(&self) -> impl Iterator<Item = &BlockEntry> {
        self.entries.iter().filter(|entry| entry.bytes != 0)
    }

    pub fn select_scripts(&self) -> io::Result<Vec<SelectScript>> {
        let mut result = Vec::new();
        for slice in Kods::parse(&self.select, 0)?.internal_slices()? {
            let span = self
                .select
                .get(slice.offset..slice.offset.saturating_add(slice.bytes))
                .ok_or_else(|| invalid("file 184 slot outside the archive"))?;

            if span.get(..4) != Some(&EVD_MAGIC[..]) {
                return Err(invalid(format!(
                    "file 184 member {} is not a direct EVD",
                    slice.slot
                )));
            }
            let payload = span.to_vec();
            result.try_reserve(1).map_err(io::Error::other)?;
            result.push(SelectScript {
                number: slice.slot,
                canonical: slice.canonical,
                payload,
            });
        }
        Ok(result)
    }

    /// Decode one person's block, or `None` when the person has no block.
    pub fn person_block(&self, person: usize) -> io::Result<Option<PersonBlock>> {
        let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.person == person && entry.bytes != 0)
        else {
            return Ok(None);
        };
        let start = usize::try_from(entry.offset).map_err(invalid)?;
        let end = usize::try_from(entry.offset.saturating_add(entry.bytes)).map_err(invalid)?;
        let span = self
            .lists
            .get(start..end)
            .ok_or_else(|| invalid("schedule block outside file 185"))?;
        let block = unwrap_block(span, self.limit)?;
        let mut numbers = Vec::new();
        let mut payloads: Vec<Vec<u8>> = Vec::new();
        let mut sources: Vec<usize> = Vec::new();
        for slice in Kods::parse(&block, 0)?.internal_slices()? {
            if slice.slot == NO_LIST_NUMBER {
                continue;
            }
            let index = match sources.iter().position(|offset| *offset == slice.offset) {
                Some(index) => index,
                None => {
                    let payload = unwrap_block(
                        block
                            .get(slice.offset..slice.offset.saturating_add(slice.bytes))
                            .ok_or_else(|| invalid("schedule slot outside its block"))?,
                        self.limit,
                    )?;
                    if payload.get(..4) != Some(&EVD_MAGIC[..]) {
                        continue;
                    }
                    sources.try_reserve(1).map_err(io::Error::other)?;
                    payloads.try_reserve(1).map_err(io::Error::other)?;
                    sources.push(slice.offset);
                    payloads.push(payload);
                    sources.len().saturating_sub(1)
                }
            };
            let bytes = payloads.get(index).map_or(0, Vec::len);
            numbers.try_reserve(1).map_err(io::Error::other)?;
            numbers.push(ListNumber {
                number: slice.slot,
                canonical: slice.canonical,
                payload: index,
                bytes,
            });
        }
        Ok(Some(PersonBlock {
            person,
            offset: entry.offset,
            bytes: entry.bytes,
            numbers,
            payloads,
        }))
    }
}

/// One kind-7 action entry split by sub-slot. Sub-slots are addressed with the
/// same distinct-offset rule, so an aliased sub-slot keeps its own number.
#[derive(Debug, Default)]
pub struct ActData {
    pub mode4: Vec<(usize, Vec<u8>)>,
    /// Sub-slot 2: mode 2.
    pub mode2: Vec<(usize, Vec<u8>)>,
    /// Sub-slot 1: the person's RMF1 dialogue.
    pub rmf: Option<Vec<u8>>,
    /// Sub-slot 4 / 5: modes `0xD` and `0xC`, taken whole.
    pub mode_d: Option<Vec<u8>>,
    pub mode_c: Option<Vec<u8>>,
}

fn members(blob: &[u8], limit: usize) -> io::Result<Vec<(usize, Vec<u8>)>> {
    if blob.get(..4) != Some(b"Kods") {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for slice in Kods::parse(blob, 0)?.internal_slices()? {
        let span = blob
            .get(slice.offset..slice.offset.saturating_add(slice.bytes))
            .ok_or_else(|| invalid("Kods member outside its owner"))?;
        result.try_reserve(1).map_err(io::Error::other)?;
        result.push((slice.slot, unwrap_block(span, limit)?));
    }
    Ok(result)
}

/// Split one decoded kind-7 entry. `entry` is the archive bytes the datacenter
/// region names, before or after compression.
pub fn act_data(entry: &[u8], limit: usize) -> io::Result<ActData> {
    let blob = unwrap_block(entry, limit)?;
    let subs = members(&blob, limit)?;
    let take = |slot: usize| -> Option<&Vec<u8>> {
        subs.iter()
            .find(|(index, _)| *index == slot)
            .map(|(_, bytes)| bytes)
    };
    let mut data = ActData {
        rmf: take(ACT_SUB_RMF).cloned(),
        mode_d: take(ACT_SUB_MODE_D).cloned(),
        mode_c: take(ACT_SUB_MODE_C).cloned(),
        ..ActData::default()
    };
    if let Some(bytes) = take(ACT_SUB_MODE4) {
        data.mode4 = members(bytes, limit)?;
    }
    if let Some(bytes) = take(ACT_SUB_MODE2) {
        data.mode2 = members(bytes, limit)?;
    }
    Ok(data)
}
