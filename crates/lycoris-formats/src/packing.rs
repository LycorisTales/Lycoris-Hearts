//! Packing files: disc `2425 + n` (`CRadiDataCenter::LoadPackingFile`).
//!
//! A pack is a Kods with a second table. Each first-table slot but the last
//! (a terminator) is a member running from its offset to the next slot's;
//! the second table names it by alias `(kind & 15) << 28 | entry << 16 |
//! entity`. `GetKodsIndexFromAlias` takes the first slot whose alias matches
//! exactly, and a packed member wins over the entity file's own entry
//! (`lycoris-engine` `world::packing_files`). On the shipped discs a member is
//! normally a byte copy of the entity entry its alias names; some are not.
use crate::kods::{self, Kods};
use std::io;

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
        let shared = list
            .iter()
            .any(|other| other.slot != *slot && other.start == member.start);
        if !own || shared {
            return Err(invalid(format!(
                "pack slot {slot} shares its bytes with another slot"
            )));
        }
    }
    kods::replace_members(file, replacements)
}
