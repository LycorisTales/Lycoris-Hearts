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
