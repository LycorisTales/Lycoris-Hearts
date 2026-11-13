//! File-backed Kods addressing. Internal pointers have no inferred size. RAM absolute addresses
//! require a separate address-space reader and are rejected here.
use crate::reader::Reader;
use std::{io, ops::Range};

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// One internal slot sized to the next distinct live offset. Zero-size slots
/// stay addressable: the engine tells "no such entry" from "empty span".
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Slice {
    pub slot: usize,
    pub offset: usize,
    pub bytes: usize,
    /// Highest slot of the aliased run that shares this offset.
    pub canonical: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct Kods<'a> {
    bytes: &'a [u8],
    base: usize,
    pub count: usize,
    pub shift: u32,
    pub width: usize,
    pub has_second_table: bool,
    pub payload_offset: usize,
}
impl<'a> Kods<'a> {
    pub fn parse(bytes: &'a [u8], base: usize) -> io::Result<Self> {
        let tail = bytes
            .get(base..)
            .ok_or_else(|| invalid("Kods base outside buffer"))?;
        let reader = Reader::new(tail);
        if reader.bytes(0, 4).map_err(|e| invalid(&e.to_string()))? != b"Kods" {
            return Err(invalid("missing Kods magic"));
        }
        let control = reader.u32(4).map_err(|e| invalid(&e.to_string()))?;
        if control & 0x8000_0000 != 0 {
            return Err(invalid("absolute Kods addresses are not file offsets"));
        }
        let width = match (control >> 20) & 3 {
            0 => 4,
            1 => 2,
            _ => return Err(invalid("unsupported Kods table width")),
        };
        let count = (control & 0xffff) as usize;
        let has_second_table = control & 0x2000_0000 != 0;
        let table_end = 8 + count * width * if has_second_table { 2 } else { 1 };
        reader
            .bytes(0, table_end)
            .map_err(|e| invalid(&e.to_string()))?;
        Ok(Self {
            bytes,
            base,
            count,
            shift: (control >> 16) & 15,
            width,
            has_second_table,
            payload_offset: base + table_end,
        })
    }

    /// Raw first/second table value. Second-table semantics remain caller-owned.
    pub fn raw(&self, index: usize, second: bool) -> io::Result<u32> {
        if index >= self.count || (second && !self.has_second_table) {
            return Err(invalid("Kods table slot out of range"));
        }
        let offset = self.base + 8 + (index + if second { self.count } else { 0 }) * self.width;
        let reader = Reader::new(self.bytes);
        if self.width == 2 {
            reader
                .u16(offset)
                .map(u32::from)
                .map_err(|e| invalid(&e.to_string()))
        } else {
            reader.u32(offset).map_err(|e| invalid(&e.to_string()))
        }
    }
    fn sentinel(&self) -> u32 {
        if self.width == 2 { 0xffff } else { u32::MAX }
    }
    /// `GetKodsAddress` (USA `0x304DD0`): the table end plus `raw << shift`
    /// (`0x304E80`..`0x304E90`, `0x304EE0`..`0x304EF0`), with no bound of any
    /// kind on the pointer it returns. `None` is the sentinel slot, and a slot
    /// number at or past the count: `0x304DFC`..`0x304E10` compares the number
    /// with the count and answers -1, the sentinel's answer, without reading
    /// the table. A packer that leaves trailing sentinel slots out of the count
    /// (ReMiX's datacenter groups 3 and 4 end eight and two slots short) leaves
    /// those slots absent; the bytes after the table are payload, never more
    /// pointers.
    fn unbounded_address(&self, index: usize) -> io::Result<Option<u64>> {
        if index >= self.count {
            return Ok(None);
        }
        let raw = self.raw(index, false)?;
        if raw == self.sentinel() {
            return Ok(None);
        }
        let delta = u64::from(raw) << self.shift;
        u64::try_from(self.payload_offset)
            .map_err(|_| invalid("Kods offset overflow"))?
            .checked_add(delta)
            .map(Some)
            .ok_or_else(|| invalid("Kods offset overflow"))
    }

    /// One internal slot's byte offset. `GetKodsAddress` never bounds the
    /// pointer, so the buffer's own end is a valid answer: an empty member
    /// with nothing behind it, which is what a packer writes for a trailing
    /// empty slot. A pointer past the end addresses bytes this buffer does not
    /// hold; reading them is undefined on the console too, so the slot that
    /// asks for one is refused. Other slots are never affected. A slot number
    /// at or past the count is absent, like a sentinel slot.
    pub fn internal_address(&self, index: usize) -> io::Result<Option<usize>> {
        let Some(address) = self.unbounded_address(index)? else {
            return Ok(None);
        };
        match usize::try_from(address) {
            Ok(address) if address <= self.bytes.len() => Ok(Some(address)),
            _ => Err(invalid(&format!(
                "Kods pointer outside payload: slot {index} addresses byte {address:#x} \
                 of a {}-byte buffer",
                self.bytes.len()
            ))),
        }
    }
    /// Internal slots sized to the next *distinct* live offset, in slot order.
    ///
    /// Sizing a slot from the next live slot in *slot* order gives the lower
    /// slot of an aliased run a zero size, and every `if size` caller then
    /// drops it. `GetKodsAddress` answers with a pointer and no size, so every
    /// number of the run is a valid address for one payload; sizing to the next
    /// distinct offset hands that payload to all of them. Slots are never
    /// renumbered and no slot that addresses this buffer is removed, because
    /// the number is the address.
    /// `canonical` is the run's highest slot, which is the number the rest of
    /// the shipped data uses for it.
    ///
    /// A slot whose pointer lies past the buffer has no bytes here and is left
    /// out, and it does not size anyone else: `GetKodsAddress` resolves only
    /// the slot it is asked for, so one damaged entry (a modded archive's,
    /// say) never takes its neighbours down with it.
    pub fn internal_slices(&self) -> io::Result<Vec<Slice>> {
        let mut live = Vec::new();
        live.try_reserve(self.count).map_err(io::Error::other)?;
        for slot in 0..self.count {
            if let Some(offset) = self.unbounded_address(slot)?
                && let Ok(offset) = usize::try_from(offset)
                && offset <= self.bytes.len()
            {
                live.push((slot, offset));
            }
        }
        let mut offsets = Vec::new();
        offsets
            .try_reserve_exact(live.len())
            .map_err(io::Error::other)?;
        offsets.extend(live.iter().map(|&(_, offset)| offset));
        offsets.sort_unstable();
        offsets.dedup();
        let mut canonical = Vec::new();
        canonical
            .try_reserve_exact(offsets.len())
            .map_err(io::Error::other)?;
        canonical.resize(offsets.len(), 0usize);
        // Ascending slot order, so the last write to a run is its highest slot.
        for &(slot, offset) in &live {
            let position = offsets
                .binary_search(&offset)
                .map_err(|_| invalid("Kods alias run lost its offset"))?;
            if let Some(entry) = canonical.get_mut(position) {
                *entry = slot;
            }
        }
        let mut result = Vec::new();
        result
            .try_reserve_exact(live.len())
            .map_err(io::Error::other)?;
        for &(slot, offset) in &live {
            let position = offsets
                .binary_search(&offset)
                .map_err(|_| invalid("Kods alias run lost its offset"))?;
            let end = offsets
                .get(position + 1)
                .copied()
                .unwrap_or(self.bytes.len());
            result.push(Slice {
                slot,
                offset,
                bytes: end.saturating_sub(offset),
                canonical: canonical.get(position).copied().unwrap_or(slot),
            });
        }
        Ok(result)
    }
    /// Offset relative to the external region. Empty ranges are meaningful aliases.
    pub fn external_span(&self, index: usize, region_bytes: u64) -> io::Result<Option<Range<u64>>> {
        if index.checked_add(1).is_none_or(|next| next >= self.count) {
            return Err(invalid("Kods external terminator is not an entry"));
        }
        let value = self.raw(index, false)?;
        if value == self.sentinel() {
            return Ok(None);
        }
        let next = self.raw(index + 1, false)?;
        if next == self.sentinel() || next < value {
            return Err(invalid("invalid Kods external end slot"));
        }
        let start = u64::from(value) << self.shift;
        let end = u64::from(next) << self.shift;
        if end > region_bytes {
            // `GetKodsDataOffset` sizes slot i from slot i+1 unconditionally
            // and the regions it describes tile their container exactly, so an
            // end past the container is a wrong container, not a long entry.
            // The bound stays; the message names the numbers that broke it.
            return Err(invalid(&format!(
                "Kods span {start}..{end} outside {region_bytes}-byte external region"
            )));
        }
        Ok(Some(start..end))
    }
}

/// An owned Kods table: the control word's flags (shift, width and the
/// second-table bit, exactly as stored) and the slot values. Writers rebuild
/// a table from this; the count is the length of `first`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KodsTable {
    /// The control word without its count (bits 16..32).
    pub flags: u32,
    pub first: Vec<u32>,
    /// The second (alias) table, present exactly when bit 29 is set.
    pub second: Option<Vec<u32>>,
}

impl KodsTable {
    /// Read the table of the Kods at `base`, with the same checks as
    /// [`Kods::parse`].
    pub fn read(bytes: &[u8], base: usize) -> io::Result<Self> {
        let kods = Kods::parse(bytes, base)?;
        let control = Reader::new(bytes)
            .u32(base + 4)
            .map_err(|e| invalid(&e.to_string()))?;
        let column = |second: bool| -> io::Result<Vec<u32>> {
            let mut values = Vec::new();
            values
                .try_reserve_exact(kods.count)
                .map_err(io::Error::other)?;
            for slot in 0..kods.count {
                values.push(kods.raw(slot, second)?);
            }
            Ok(values)
        };
        Ok(Self {
            flags: control & 0xffff_0000,
            first: column(false)?,
            second: if kods.has_second_table {
                Some(column(true)?)
            } else {
                None
            },
        })
    }
    pub fn shift(&self) -> u32 {
        (self.flags >> 16) & 15
    }
    pub fn width(&self) -> usize {
        if (self.flags >> 20) & 3 == 1 { 2 } else { 4 }
    }
    pub fn sentinel(&self) -> u32 {
        if self.width() == 2 { 0xffff } else { u32::MAX }
    }
    /// Header and table(s): where an internal Kods' payload starts.
    pub fn byte_len(&self) -> usize {
        8 + self.first.len() * self.width() * if self.second.is_some() { 2 } else { 1 }
    }
    /// The header and table(s). Refuses a count or value the stored width
    /// cannot hold, and a second table that does not match the flags or the
    /// first table's length.
    pub fn to_bytes(&self) -> io::Result<Vec<u8>> {
        let count = u16::try_from(self.first.len())
            .map_err(|_| invalid("Kods count does not fit sixteen bits"))?;
        if self.flags & 0x8000_0000 != 0 {
            return Err(invalid("absolute Kods addresses are not file offsets"));
        }
        if !matches!((self.flags >> 20) & 3, 0 | 1) {
            return Err(invalid("unsupported Kods table width"));
        }
        if (self.flags & 0x2000_0000 != 0) != self.second.is_some() {
            return Err(invalid("Kods second table does not match its flag"));
        }
        if self
            .second
            .as_ref()
            .is_some_and(|second| second.len() != self.first.len())
        {
            return Err(invalid("Kods second table length differs from the first"));
        }
        let mut out = Vec::new();
        out.try_reserve_exact(self.byte_len())
            .map_err(io::Error::other)?;
        out.extend_from_slice(b"Kods");
        out.extend_from_slice(&(self.flags | u32::from(count)).to_le_bytes());
        for value in self.first.iter().chain(self.second.iter().flatten()) {
            if self.width() == 2 {
                let value = u16::try_from(*value)
                    .map_err(|_| invalid("Kods value does not fit a sixteen-bit table"))?;
                out.extend_from_slice(&value.to_le_bytes());
            } else {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        Ok(out)
    }
}

/// One edit of a byte buffer: bytes `start..end` become `len` bytes long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Splice {
    pub start: u64,
    pub end: u64,
    pub len: u64,
}

/// Where `position` lands once `splices` (sorted by `start`, not
/// overlapping) are applied. A position at a splice's start stays at its
/// start, one at or past its end moves by the splice's growth, and one strictly
/// inside it keeps its distance from the start. Positions past the end of the
/// buffer move with the end, so a pointer that addressed nothing still does.
pub fn relocate(position: u64, splices: &[Splice]) -> u64 {
    let mut moved = i128::from(position);
    for splice in splices {
        if position <= splice.start || position < splice.end {
            break;
        }
        moved += i128::from(splice.len) - i128::from(splice.end - splice.start);
    }
    u64::try_from(moved).unwrap_or(0)
}

/// `bytes` with `splices` applied, each replaced by the matching entry of
/// `contents` (one per splice, `len` bytes each).
pub fn apply_splices(bytes: &[u8], splices: &[Splice], contents: &[&[u8]]) -> io::Result<Vec<u8>> {
    if splices.len() != contents.len() {
        return Err(invalid("splice and content counts differ"));
    }
    let grown = splices
        .iter()
        .try_fold(bytes.len() as u64, |total, splice| {
            total
                .checked_add(splice.len)
                .and_then(|total| total.checked_sub(splice.end - splice.start))
        });
    let total = grown
        .and_then(|total| usize::try_from(total).ok())
        .ok_or_else(|| invalid("spliced buffer length overflow"))?;
    let mut out = Vec::new();
    out.try_reserve_exact(total).map_err(io::Error::other)?;
    let mut at = 0usize;
    for (splice, content) in splices.iter().zip(contents) {
        let start = usize::try_from(splice.start).map_err(|_| invalid("splice start overflow"))?;
        let end = usize::try_from(splice.end).map_err(|_| invalid("splice end overflow"))?;
        if start < at || end < start || end > bytes.len() || content.len() as u64 != splice.len {
            return Err(invalid("splices are unsorted, overlapping or out of range"));
        }
        out.extend_from_slice(&bytes[at..start]);
        out.extend_from_slice(content);
        at = end;
    }
    out.extend_from_slice(&bytes[at..]);
    Ok(out)
}

/// The lowest set bit of `value`, capped at `cap` (`cap` for zero).
fn alignment_of(value: u64, cap: u64) -> u64 {
    if value == 0 {
        cap
    } else {
        (1u64 << value.trailing_zeros()).min(cap)
    }
}

/// Zero-pad `member` to a whole number of `granule`s unless it is exactly
/// `original` bytes long, which moves nothing.
fn pad_member(member: &[u8], original: u64, granule: u64) -> io::Result<Vec<u8>> {
    let mut out = member.to_vec();
    if out.len() as u64 != original {
        let rounded = (out.len() as u64).div_ceil(granule) * granule;
        out.resize(
            usize::try_from(rounded).map_err(|_| invalid("member length overflow"))?,
            0,
        );
    }
    Ok(out)
}

/// Replace whole members of the internal Kods that fills `bytes` (header at
/// byte 0) and move every member after them.
///
/// A member is a live slot's bytes up to the next distinct live offset (or
/// the end), as [`Kods::internal_slices`] sizes it, so an aliased run is one
/// member and replacing it replaces it for every slot of the run. Untouched
/// members keep their bytes exactly, and so do any gap bytes stored between
/// them (they belong to the member before). A changed member is zero-padded so
/// every member after it keeps a representable offset (`value << shift`) and
/// the alignment all member offsets share, up to 64 bytes. A slot pointing past the
/// buffer keeps pointing past it; sentinel slots and the second table are
/// kept. Replacing an absent slot is refused: adding members is not a
/// replacement.
pub fn replace_members(bytes: &[u8], replacements: &[(usize, Vec<u8>)]) -> io::Result<Vec<u8>> {
    let (splices, contents) = replace_members_splices(bytes, replacements)?;
    let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    apply_splices(bytes, &splices, &contents)
}

/// [`replace_members`] as edits instead of a new buffer: the rewritten table
/// (`0..table length`) and each changed member, sorted, relative to `bytes`.
/// With nothing replaced the list is empty.
pub fn replace_members_splices(
    bytes: &[u8],
    replacements: &[(usize, Vec<u8>)],
) -> io::Result<(Vec<Splice>, Vec<Vec<u8>>)> {
    let kods = Kods::parse(bytes, 0)?;
    let mut table = KodsTable::read(bytes, 0)?;
    let slices = kods.internal_slices()?;
    let mut edits: Vec<(u64, u64, &[u8])> = Vec::new();
    for (slot, content) in replacements {
        let slice = slices
            .iter()
            .find(|slice| slice.slot == *slot)
            .ok_or_else(|| invalid("replaced Kods slot is absent"))?;
        let (start, end) = (slice.offset as u64, (slice.offset + slice.bytes) as u64);
        match edits.iter().find(|edit| edit.0 == start) {
            Some(edit) if edit.2 != content.as_slice() => {
                return Err(invalid("two replacements for one aliased Kods member"));
            }
            Some(_) => {}
            None => edits.push((start, end, content.as_slice())),
        }
    }
    edits.sort_by_key(|edit| edit.0);
    if edits.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    // `GetKodsAddress` can only address `value << shift`, so the table's unit
    // is the one hard rule. Beyond it, moved members keep the alignment every
    // stored member offset shares (a power of two, at most 64).
    let unit = 1u64 << table.shift();
    let granule = slices
        .iter()
        .map(|slice| alignment_of(slice.offset as u64, 64))
        .min()
        .map_or(unit, |alignment| alignment.max(unit));
    let mut padded = Vec::new();
    let mut splices = Vec::new();
    for &(start, end, content) in &edits {
        let member = pad_member(content, end - start, granule)?;
        splices.push(Splice {
            start,
            end,
            len: member.len() as u64,
        });
        padded.push(member);
    }
    let payload = kods.payload_offset as u64;
    let sentinel = table.sentinel();
    let shift = table.shift();
    for value in &mut table.first {
        if *value == sentinel {
            continue;
        }
        let position = payload + (u64::from(*value) << shift);
        let moved = relocate(position, &splices) - payload;
        if moved & (unit - 1) != 0 {
            return Err(invalid("relocated Kods member is not representable"));
        }
        *value = u32::try_from(moved >> shift)
            .ok()
            .filter(|&value| value != sentinel)
            .ok_or_else(|| invalid("relocated Kods offset overflows its table"))?;
    }
    let header = table.to_bytes()?;
    if header.len() != kods.payload_offset {
        return Err(invalid("rebuilt Kods table changed length"));
    }
    let mut all_splices = vec![Splice {
        start: 0,
        end: header.len() as u64,
        len: header.len() as u64,
    }];
    let mut contents = vec![header];
    all_splices.extend(splices);
    contents.extend(padded);
    Ok((all_splices, contents))
}

/// Add a member under internal slot `slot` of the Kods that fills `bytes`
/// (header at byte 0): a slot past the table (the table grows, with sentinel
/// slots for the numbers between and zeros in a second table), a sentinel
/// slot, or a slot pointing at the buffer's end (an empty member with nothing
/// behind it).
///
/// The member goes after the buffer's last byte, zero-padded to the members'
/// alignment like [`replace_slot_splices`]; every other member keeps its bytes
/// and its value (a value is relative to the payload, which moves as a whole
/// when the table grows), and a slot that pointed at the old end moves to the
/// new end. A slot holding bytes, or pointing past the buffer, is refused.
/// Edits are relative to `bytes`.
pub fn add_slot_splices(
    bytes: &[u8],
    slot: usize,
    content: &[u8],
) -> io::Result<(Vec<Splice>, Vec<Vec<u8>>)> {
    let kods = Kods::parse(bytes, 0)?;
    let mut table = KodsTable::read(bytes, 0)?;
    let (shift, sentinel) = (table.shift(), table.sentinel());
    let unit = 1u64 << shift;
    let payload = kods.payload_offset as u64;
    let end = bytes.len() as u64;
    if slot < table.first.len() && table.first[slot] != sentinel {
        let position = payload + (u64::from(table.first[slot]) << shift);
        if position > end {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("slot {slot} points past its Kods; it cannot be filled"),
            ));
        }
        if position < end {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("slot {slot} already holds a member; replace it instead"),
            ));
        }
    }
    let slices = kods.internal_slices()?;
    let granule = slices
        .iter()
        .map(|slice| alignment_of(slice.offset as u64, 64))
        .min()
        .map_or(unit, |alignment| alignment.max(unit));
    let relative_start = (end - payload).div_ceil(granule) * granule;
    let start = payload + relative_start;
    let pad = usize::try_from(start - end).map_err(|_| invalid("Kods pad overflow"))?;
    let content_len = (content.len() as u64).div_ceil(granule) * granule;
    let new_end = relative_start + content_len;
    let value_of = |relative: u64| -> io::Result<u32> {
        if relative & (unit - 1) != 0 {
            return Err(invalid("added Kods member is not representable"));
        }
        u32::try_from(relative >> shift)
            .ok()
            .filter(|&value| value < sentinel)
            .ok_or_else(|| invalid("added Kods offset overflows its table"))
    };
    for (index, value) in table.first.iter_mut().enumerate() {
        if *value == sentinel || index == slot {
            continue;
        }
        if payload + (u64::from(*value) << shift) == end {
            *value = value_of(new_end)?;
        }
    }
    while table.first.len() <= slot {
        table.first.push(sentinel);
        if let Some(second) = &mut table.second {
            second.push(0);
        }
    }
    table.first[slot] = value_of(relative_start)?;
    let header = table.to_bytes()?;
    let mut appended = vec![0u8; pad];
    appended.extend_from_slice(content);
    appended.resize(
        pad + usize::try_from(content_len).map_err(|_| invalid("Kods member overflow"))?,
        0,
    );
    Ok((
        vec![
            Splice {
                start: 0,
                end: payload,
                len: header.len() as u64,
            },
            Splice {
                start: end,
                end,
                len: appended.len() as u64,
            },
        ],
        vec![header, appended],
    ))
}

/// Replace the member of internal slot `slot` for that slot alone.
///
/// When other live slots share the slot's payload (an aliased run), the new
/// member is appended after the buffer's last byte (zero-padded to the
/// members' alignment) and only `slot` is pointed at it; the shared payload
/// and the other slots stay as they were, and a slot that pointed at the
/// buffer's end (an empty member) is moved to the new end. Otherwise this is
/// [`replace_members_splices`] for the one slot. Edits are relative to
/// `bytes`.
pub fn replace_slot_splices(
    bytes: &[u8],
    slot: usize,
    content: Vec<u8>,
) -> io::Result<(Vec<Splice>, Vec<Vec<u8>>)> {
    let kods = Kods::parse(bytes, 0)?;
    let slices = kods.internal_slices()?;
    let target = slices
        .iter()
        .find(|slice| slice.slot == slot)
        .ok_or_else(|| invalid("replaced Kods slot is absent"))?;
    let shared = target.bytes > 0
        && slices
            .iter()
            .any(|other| other.slot != slot && other.offset == target.offset);
    if !shared {
        return replace_members_splices(bytes, &[(slot, content)]);
    }
    let mut table = KodsTable::read(bytes, 0)?;
    let (shift, sentinel) = (table.shift(), table.sentinel());
    let unit = 1u64 << shift;
    let granule = slices
        .iter()
        .map(|slice| alignment_of(slice.offset as u64, 64))
        .min()
        .map_or(unit, |alignment| alignment.max(unit));
    let payload = kods.payload_offset as u64;
    let end = bytes.len() as u64;
    let relative_start = (end - payload).div_ceil(granule) * granule;
    let start = payload + relative_start;
    let pad = (start - end) as usize;
    // The new end is padded too, so a slot pointing at the end stays
    // representable.
    let content_len = (content.len() as u64).div_ceil(granule) * granule;
    let new_end = start + content_len;
    for (index, value) in table.first.iter_mut().enumerate() {
        if *value == sentinel {
            continue;
        }
        let position = payload + (u64::from(*value) << shift);
        let moved = if index == slot {
            relative_start
        } else if position == end {
            new_end - payload
        } else {
            continue;
        };
        if moved & (unit - 1) != 0 {
            return Err(invalid("appended Kods member is not representable"));
        }
        *value = u32::try_from(moved >> shift)
            .ok()
            .filter(|&value| value != sentinel)
            .ok_or_else(|| invalid("appended Kods offset overflows its table"))?;
    }
    let header = table.to_bytes()?;
    let mut appended = vec![0u8; pad];
    appended.extend(content);
    appended.resize(pad + content_len as usize, 0);
    Ok((
        vec![
            Splice {
                start: 0,
                end: header.len() as u64,
                len: header.len() as u64,
            },
            Splice {
                start: end,
                end,
                len: appended.len() as u64,
            },
        ],
        vec![header, appended],
    ))
}
