//! Packing files: disc `2425 + n` (`CRadiDataCenter::LoadPackingFile`).
//!
//! A pack is a Kods with a second table. Each first-table slot but the last
//! (a terminator) is a member running from its offset to the next slot's;
//! the second table names it by alias `(kind & 15) << 28 | entry << 16 |
//! entity`. `GetKodsIndexFromAlias` takes the first slot whose alias matches
//! exactly, and a packed member wins over the entity file's own entry
//! (`lycoris-engine` `world::packing_files`). On the shipped discs a member is
//! normally a byte copy of the entity entry its alias names; some are not.
use crate::{
    kods::{self, Kods, KodsTable, Splice},
    source::AssetSource,
};
use lycoris_core::DiskIndex;
use std::{collections::BTreeMap, io};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Pack `n` is disc `DISK_BASE + n`; pack 1 is disc 2426.
pub const DISK_BASE: u32 = 2425;

/// The alias `GetDataFromPackingFile` searches for an entity entry.
pub fn alias(kind: u8, entry: u8, entity: u16) -> u32 {
    (u32::from(kind & 15) << 28) | (u32::from(entry) << 16) | u32::from(entity)
}

/// `(kind, entry, entity)` of an alias, the inverse of [`alias`].
pub fn alias_parts(alias: u32) -> (u8, u8, u16) {
    (
        (alias >> 28) as u8,
        ((alias >> 16) & 0xff) as u8,
        (alias & 0xffff) as u16,
    )
}

/// One member as the engine reads it: `start..end` in the pack file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member {
    pub slot: usize,
    pub alias: u32,
    pub start: usize,
    pub end: usize,
}

/// Every member `character_member` can return, in slot order. A slot whose
/// span the engine would refuse (sentinel, descending, past the file) is
/// left out.
pub fn members(file: &[u8]) -> io::Result<Vec<Member>> {
    let kods = Kods::parse(file, 0)?;
    if !kods.has_second_table {
        return Err(invalid("packing file has no alias table"));
    }
    let sentinel = if kods.width == 2 { 0xffff } else { u32::MAX };
    let offset = |slot: usize| -> io::Result<Option<usize>> {
        let raw = kods.raw(slot, false)?;
        if raw == sentinel {
            return Ok(None);
        }
        let position = (kods.payload_offset as u64).checked_add(u64::from(raw) << kods.shift);
        Ok(position
            .and_then(|position| usize::try_from(position).ok())
            .filter(|&position| position <= file.len()))
    };
    let mut out = Vec::new();
    for slot in 0..kods.count.saturating_sub(1) {
        let (Some(start), Some(end)) = (offset(slot)?, offset(slot + 1)?) else {
            continue;
        };
        if end < start {
            continue;
        }
        out.push(Member {
            slot,
            alias: kods.raw(slot, true)?,
            start,
            end,
        });
    }
    Ok(out)
}

/// The member the engine returns for `alias`: the first slot that has it.
pub fn find(file: &[u8], alias: u32) -> io::Result<Option<Member>> {
    Ok(members(file)?
        .into_iter()
        .find(|member| member.alias == alias))
}

/// Replace members `(slot, bytes)` and move the ones after them; aliases,
/// the terminator and every other member's bytes are kept. A replaced member
/// is zero-padded to the alignment the pack's members share (at least four
/// bytes, the table's unit). Refused: a slot that is not a member, and a
/// member whose span is not its own (an empty member before it shares its
/// start, so the bytes would belong to both).
pub fn replace_members(file: &[u8], replacements: &[(usize, Vec<u8>)]) -> io::Result<Vec<u8>> {
    let (splices, contents) = replace_members_splices(file, replacements)?;
    let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    kods::apply_splices(file, &splices, &contents)
}

/// [`replace_members`] as edits relative to `file` (see
/// [`kods::replace_members_splices`]).
pub fn replace_members_splices(
    file: &[u8],
    replacements: &[(usize, Vec<u8>)],
) -> io::Result<(Vec<Splice>, Vec<Vec<u8>>)> {
    let list = members(file)?;
    let slices = Kods::parse(file, 0)?.internal_slices()?;
    for (slot, _) in replacements {
        let member = list
            .iter()
            .find(|member| member.slot == *slot)
            .ok_or_else(|| invalid(format!("pack slot {slot} is not a member")))?;
        let own = slices
            .iter()
            .find(|slice| slice.slot == *slot)
            .is_some_and(|slice| {
                slice.offset == member.start && slice.offset + slice.bytes == member.end
            });
        // Another slot starting at the same bytes would change too, unless
        // it is being replaced with the same bytes.
        let shared = list.iter().any(|other| {
            other.slot != *slot
                && other.start == member.start
                && !replacements.iter().any(|(s, c)| {
                    *s == other.slot
                        && Some(c) == replacements.iter().find(|(r, _)| r == slot).map(|(_, c)| c)
                })
        });
        if !own || shared {
            return Err(invalid(format!(
                "pack slot {slot} shares its bytes with another slot"
            )));
        }
    }
    kods::replace_members_splices(file, replacements)
}

/// Every pack slot by alias, read from the packs' tables alone (no member
/// bytes): where the copies of an entity entry are.
#[derive(Debug, Clone, Default)]
pub struct PackIndex {
    copies: BTreeMap<u32, Vec<(DiskIndex, usize)>>,
}

/// The last disc a pack can be (the TOC holds 0x1200 files).
const LAST_DISK: u32 = 0x1200;

impl PackIndex {
    /// Read every pack's table through `source`. Discs that are missing,
    /// empty or not a Kods with an alias table are not packs.
    pub fn build(source: &dyn AssetSource) -> io::Result<Self> {
        let mut copies: BTreeMap<u32, Vec<(DiskIndex, usize)>> = BTreeMap::new();
        for number in DISK_BASE + 1..LAST_DISK {
            let disk = DiskIndex(number);
            let Ok(size) = source.size(disk) else {
                continue;
            };
            if size < 8 {
                continue;
            }
            let head = source.read_range(disk, 0, 8)?;
            if head.get(..4) != Some(b"Kods") {
                continue;
            }
            let control = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
            let count = u64::from(control & 0xffff);
            let width = if (control >> 20) & 3 == 1 { 2 } else { 4 };
            if control & 0x2000_0000 == 0 || control & 0x8000_0000 != 0 {
                continue;
            }
            let table_len = 8 + count * width * 2;
            if table_len > size {
                continue;
            }
            let table_bytes = source.read_range(disk, 0, table_len)?;
            let Ok(table) = KodsTable::read(&table_bytes, 0) else {
                continue;
            };
            let Some(aliases) = &table.second else {
                continue;
            };
            for (slot, alias) in aliases
                .iter()
                .enumerate()
                .take(aliases.len().saturating_sub(1))
            {
                copies.entry(*alias).or_default().push((disk, slot));
            }
        }
        Ok(Self { copies })
    }

    /// Every `(pack disc, slot)` whose alias is `alias`, in disc then slot
    /// order.
    pub fn copies(&self, alias: u32) -> &[(DiskIndex, usize)] {
        self.copies.get(&alias).map_or(&[], Vec::as_slice)
    }

    /// Packs indexed.
    pub fn is_empty(&self) -> bool {
        self.copies.is_empty()
    }
}
