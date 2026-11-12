//! Rebuilding an RMF1 message container with packets replaced or appended.
//!
//! The file is the header (with its offset table at 0x18, or 0x14 in the
//! Japanese layout), the packets back to back, and a tail that starts at the
//! `+0x0C` word: the file-local glyph block (`+0x08` bytes of 32x32 tiles)
//! and, in the 0x18 layout, the block's spacing bytes that `+0x14` points at.
//! [`rebuild_rmf`] keeps the header words, the table base, absent and aliased
//! slots and the tail as a unit, moves the tail to the new end of the packets
//! and updates `+0x0C`, `+0x10`, `+0x14` (when it points into the tail) and
//! every offset. With no edits it gives the input back byte for byte.
use crate::rmf::{self, GlyphTable, Limits, MISSING_PACKET, Options, PacketEnd, Rmf, TableBase};
use lycoris_core::GameBuild;
use std::{collections::BTreeMap, io, ops::Range};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *data.get(at)?,
        *data.get(at + 1)?,
        *data.get(at + 2)?,
        *data.get(at + 3)?,
    ]))
}

fn put_u32(data: &mut [u8], at: usize, value: u32) -> io::Result<()> {
    data.get_mut(at..at + 4)
        .ok_or_else(|| invalid("RMF header word outside the file"))?
        .copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// The offset-table base the game's loader picks for `data` on `build`: the
/// build's own layout first (0x14 for Japan, 0x18 otherwise), then the other,
/// taking the first under which the table validates (no packet offset inside
/// the header, every present packet long enough for its header). This is the
/// choice `lycoris-session-assets`' `message_asset_from_rmf` makes, so packet
/// numbers mean what the running game reads.
pub fn table_base_for(data: &[u8], build: GameBuild) -> io::Result<TableBase> {
    let order = match build {
        GameBuild::Japan => [TableBase::Japanese, TableBase::English],
        GameBuild::Usa | GameBuild::Debug | GameBuild::Unknown => {
            [TableBase::English, TableBase::Japanese]
        }
    };
    let mut last_error = None;
    for table_base in order {
        match Rmf::parse(
            data,
            Options {
                table_base,
                packet_end: PacketEnd::LocalGlyphBlock,
            },
            Limits::default(),
            &GlyphTable::empty(),
        ) {
            Ok(parsed)
                if parsed.diagnostics.is_empty()
                    && parsed
                        .packets
                        .iter()
                        .all(|packet| packet.offset.is_none() || packet.body.is_some()) =>
            {
                return Ok(table_base);
            }
            Ok(_) => {
                last_error = Some(invalid(format!(
                    "RMF {table_base:?} packet table failed structural validation"
                )));
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| invalid("RMF has no valid packet table")))
}

/// Where an RMF1 file's packets sit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// Where the offset table starts (0x18 or 0x14).
    pub table_base: TableBase,
    /// The `+0x10` packet count.
    pub count: usize,
    /// First byte after the offset table.
    pub table_end: usize,
    /// Each slot's offset; `None` for [`MISSING_PACKET`].
    pub offsets: Vec<Option<usize>>,
    /// Where the packets end and the tail begins: `+0x0C` when it lies
    /// between the table and the file end with every packet at or before it
    /// (every USA and Japanese file), the file end otherwise.
    pub area_end: usize,
    /// Whether `+0x0C` is [`Self::area_end`] (and so moves with it).
    pub area_end_from_header: bool,
    /// The first packet's offset ([`Self::area_end`] when there is none); the
    /// bytes from [`Self::table_end`] to here are kept as they are.
    pub first: usize,
}

impl Layout {
    /// Read the header of `data` under `table_base`. Fails for a file whose
    /// header or table runs past its end, or whose packet offsets fall
    /// outside the table end..packet area end span: such a file can only be
    /// kept as it is.
    pub fn parse(data: &[u8], table_base: TableBase) -> io::Result<Self> {
        if data.get(..4) != Some(&rmf::MAGIC[..]) {
            return Err(invalid("not an RMF1 file"));
        }
        let base = table_base.offset();
        let count = u32_at(data, 0x10).ok_or_else(|| invalid("RMF shorter than its header"))?;
        let count = usize::try_from(count).map_err(|_| invalid("RMF packet count overflow"))?;
        let table_end = count
            .checked_mul(4)
            .and_then(|bytes| bytes.checked_add(base))
            .filter(|&end| end <= data.len())
            .ok_or_else(|| invalid("RMF offset table runs past the file"))?;
        let mut offsets = Vec::with_capacity(count);
        for slot in 0..count {
            let offset = u32_at(data, base + slot * 4).unwrap_or(MISSING_PACKET);
            offsets.push(
                (offset != MISSING_PACKET)
                    .then(|| usize::try_from(offset))
                    .transpose()
                    .map_err(|_| invalid("RMF packet offset overflow"))?,
            );
        }
        let last = offsets.iter().flatten().copied().max();
        let declared = u32_at(data, 0x0c).and_then(|value| usize::try_from(value).ok());
        let area_end_from_header = declared.is_some_and(|end| {
            end >= table_end && end <= data.len() && last.is_none_or(|last| last <= end)
        });
        let area_end = match declared {
            Some(end) if area_end_from_header => end,
            _ => data.len(),
        };
        let first = offsets.iter().flatten().copied().min().unwrap_or(area_end);
        if let Some(bad) = offsets
            .iter()
            .flatten()
            .find(|&&offset| offset < table_end || offset > area_end)
        {
            return Err(invalid(format!(
                "RMF packet offset {bad:#x} lies outside the packet area {table_end:#x}..{area_end:#x}"
            )));
        }
        Ok(Self {
            table_base,
            count,
            table_end,
            offsets,
            area_end,
            area_end_from_header,
            first,
        })
    }

    /// The bytes of packet `index`: from its offset to the next greater offset
    /// or [`Self::area_end`]. `None` for an absent slot or one past the count.
    pub fn packet_range(&self, index: usize) -> Option<Range<usize>> {
        let start = (*self.offsets.get(index)?)?;
        let end = self
            .offsets
            .iter()
            .flatten()
            .copied()
            .filter(|&offset| offset > start)
            .min()
            .unwrap_or(self.area_end);
        Some(start..end)
    }

    /// [`Self::packet_range`]'s bytes in `data`.
    pub fn packet<'a>(&self, data: &'a [u8], index: usize) -> Option<&'a [u8]> {
        data.get(self.packet_range(index)?)
    }
}

/// Rebuild `original` with the packets at `replace`'s slot indexes swapped
/// for new bytes and `append`'s packets added as new slots after the last.
/// Returns the new file and the appended packets' slot indexes.
///
/// Packets keep their order. A replaced slot that shares its offset with
/// slots not replaced gets its own range right after the shared one, so the
/// others keep their message; a replaced absent slot and the appended packets
/// go after the last packet. New packets are zero-padded to four bytes. Header
/// words other than `+0x0C`, `+0x10` and `+0x14` are kept, as are the bytes
/// between the table and the first packet.
pub fn rebuild_rmf(
    original: &[u8],
    table_base: TableBase,
    replace: &[(usize, Vec<u8>)],
    append: &[Vec<u8>],
) -> io::Result<(Vec<u8>, Vec<usize>)> {
    let layout = Layout::parse(original, table_base)?;
    let mut replacements: BTreeMap<usize, &[u8]> = BTreeMap::new();
    for (index, bytes) in replace {
        if *index >= layout.count {
            return Err(invalid(format!(
                "packet {index} is past the {} packets; append it instead",
                layout.count
            )));
        }
        if replacements.insert(*index, bytes).is_some() {
            return Err(invalid(format!("packet {index} is replaced twice")));
        }
    }
    let new_count = layout
        .count
        .checked_add(append.len())
        .filter(|&count| u32::try_from(count).is_ok())
        .ok_or_else(|| invalid("RMF packet count overflow"))?;
    let base = table_base.offset();
    let new_table_end = base + new_count * 4;
    let pre_gap = original
        .get(layout.table_end..layout.first)
        .ok_or_else(|| invalid("RMF first packet lies before its table end"))?;
    let start = new_table_end + pre_gap.len();

    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (slot, offset) in layout.offsets.iter().enumerate() {
        if let Some(offset) = offset {
            groups.entry(*offset).or_default().push(slot);
        }
    }
    let starts: Vec<usize> = groups.keys().copied().collect();

    let mut body: Vec<u8> = Vec::new();
    let mut new_offsets: Vec<Option<usize>> = vec![None; new_count];
    let place_new = |body: &mut Vec<u8>, bytes: &[u8]| -> usize {
        let misalign = (start + body.len()) % 4;
        if misalign != 0 {
            body.resize(body.len() + 4 - misalign, 0);
        }
        let at = start + body.len();
        body.extend_from_slice(bytes);
        body.resize(body.len().next_multiple_of(4), 0);
        at
    };
    for (position, (&offset, slots)) in groups.iter().enumerate() {
        let end = starts.get(position + 1).copied().unwrap_or(layout.area_end);
        let range = original
            .get(offset..end)
            .ok_or_else(|| invalid("RMF packet range outside the file"))?;
        let (replaced, kept): (Vec<usize>, Vec<usize>) = slots
            .iter()
            .partition(|slot| replacements.contains_key(slot));
        if !kept.is_empty() {
            let at = start + body.len();
            body.extend_from_slice(range);
            for slot in kept {
                new_offsets[slot] = Some(at);
            }
        }
        for slot in replaced {
            let bytes = replacements.get(&slot).copied().unwrap_or_default();
            new_offsets[slot] = Some(place_new(&mut body, bytes));
        }
    }
    for (&slot, bytes) in &replacements {
        if layout.offsets.get(slot).copied().flatten().is_none() {
            new_offsets[slot] = Some(place_new(&mut body, bytes));
        }
    }
    let mut appended = Vec::with_capacity(append.len());
    for (index, bytes) in append.iter().enumerate() {
        let slot = layout.count + index;
        new_offsets[slot] = Some(place_new(&mut body, bytes));
        appended.push(slot);
    }
    let new_area_end = start + body.len();
    let tail = original
        .get(layout.area_end..)
        .ok_or_else(|| invalid("RMF tail outside the file"))?;

    let mut out = Vec::new();
    out.try_reserve_exact(new_area_end + tail.len())
        .map_err(io::Error::other)?;
    out.extend_from_slice(
        original
            .get(..base)
            .ok_or_else(|| invalid("RMF shorter than its header"))?,
    );
    let word = |value: usize| u32::try_from(value).map_err(|_| invalid("RMF grew past 4 GiB"));
    put_u32(&mut out, 0x10, word(new_count)?)?;
    if layout.area_end_from_header {
        put_u32(&mut out, 0x0c, word(new_area_end)?)?;
    }
    if table_base == TableBase::English
        && let Some(spacing) = u32_at(original, 0x14).and_then(|v| usize::try_from(v).ok())
        && spacing >= layout.area_end
        && spacing <= original.len()
    {
        put_u32(
            &mut out,
            0x14,
            word(spacing - layout.area_end + new_area_end)?,
        )?;
    }
    for offset in &new_offsets {
        let value = match offset {
            Some(offset) => word(*offset)?,
            None => MISSING_PACKET,
        };
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(pre_gap);
    out.extend_from_slice(&body);
    out.extend_from_slice(tail);
    Ok((out, appended))
}
