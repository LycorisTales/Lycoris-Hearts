//! Lycoris Hearts slot envelope. A single checksum covers the metadata and
//! the original host/native payload. Each section carries a tag and byte length.
use super::{Digest, invalid};
use crate::combat::{kh2_abilities::Abilities, kh2_magic::Mp, kh2_shortcuts::Shortcuts};
use std::io;

pub(super) const MAGIC: &[u8; 8] = b"LYCOFM\0\x02";
pub(super) const MAX_BYTES: usize = 2 * 1024 * 1024;

use crate::{game_state::PersistentGameState, inventory::EXTRA_BYTES, personal::PERSONAL_COUNT};

// The original game payload has room for only 10 special and 100 normal
// items per person. BAGS holds the remaining slots in bank order, only
// for people using them. Old saves omit the entire section.
const RECORD: usize = 2 + EXTRA_BYTES;

#[derive(Debug, Default, Clone)]
pub struct SlotExtras {
    pub abilities: Abilities,
    pub mp: Option<Mp>,
    pub shortcuts: Shortcuts,
    pub mods: String,
    bags: Vec<u8>,
}

impl SlotExtras {
    pub fn from_state(state: &PersistentGameState, mods: String) -> Self {
        let mut bags = Vec::new();
        for (person, data) in state.people.iter().enumerate() {
            if data.inventory.has_extra_slots() {
                bags.extend_from_slice(&(person as u16).to_le_bytes());
                data.inventory.append_extra_slots(&mut bags);
            }
        }
        Self {
            abilities: state.kh2_abilities,
            mp: state.kh2_mp,
            shortcuts: state.kh2_shortcuts,
            mods,
            bags,
        }
    }

    pub(super) fn restore_inventory(&self, state: &mut PersistentGameState) -> io::Result<()> {
        for record in self.bags.chunks_exact(RECORD) {
            let id = u16::from_le_bytes([record[0], record[1]]);
            let inventory = &mut state
                .people
                .get_mut(u32::from(id))
                .ok_or_else(|| invalid("Missing inventory owner"))?
                .inventory;
            inventory.restore_extra_slots(&record[2..])?;
        }
        Ok(())
    }
}

fn checksum(body: &[u8]) -> [u8; 32] {
    let mut digest = Digest::new();
    digest.update(body);
    digest.finish()
}

pub(super) fn pack(payload: &[u8], extras: &SlotExtras) -> io::Result<Vec<u8>> {
    let mut out = MAGIC.to_vec();
    out.extend([0; 32]);
    let mut section = |tag: &[u8; 4], bytes: &[u8]| -> io::Result<()> {
        if out.len() + 8 + bytes.len() > MAX_BYTES {
            return Err(invalid("Lycoris Hearts slot exceeds size limit"));
        }
        out.extend_from_slice(tag);
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(bytes);
        Ok(())
    };
    section(b"ABIL", &extras.abilities.to_bytes())?;
    section(
        b"MP  ",
        &extras.mp.map(|v| v.to_bytes()).unwrap_or_default(),
    )?;
    section(b"KEYS", &extras.shortcuts.to_bytes())?;
    section(b"MODS", extras.mods.as_bytes())?;
    if !extras.bags.is_empty() {
        section(b"BAGS", &extras.bags)?;
    }
    section(b"GAME", payload)?;
    let hash = checksum(&out[40..]);
    out[8..40].copy_from_slice(&hash);
    Ok(out)
}

fn section<'a>(rest: &mut &'a [u8], tag: &[u8; 4]) -> io::Result<&'a [u8]> {
    let bad = || invalid("Invalid Lycoris Hearts save section");
    let bytes = rest.strip_prefix(tag).ok_or_else(bad)?;
    let (size, data) = bytes.split_first_chunk::<4>().ok_or_else(bad)?;
    let (value, tail) = data
        .split_at_checked(u32::from_le_bytes(*size) as usize)
        .ok_or_else(bad)?;
    *rest = tail;
    Ok(value)
}

pub(super) fn unpack(bytes: &[u8]) -> io::Result<(Vec<u8>, Option<SlotExtras>)> {
    let (expected, mut rest) = bytes
        .strip_prefix(MAGIC)
        .and_then(|b| b.split_first_chunk::<32>())
        .ok_or_else(|| invalid("Invalid Lycoris Hearts save header"))?;
    if &checksum(rest) != expected {
        return Err(invalid("Lycoris Hearts save checksum mismatch"));
    }
    let abilities = Abilities::from_bytes(section(&mut rest, b"ABIL")?)?;
    let mp = section(&mut rest, b"MP  ")?;
    let mp = (!mp.is_empty()).then(|| Mp::from_bytes(mp)).transpose()?;
    let shortcuts = Shortcuts::from_bytes(section(&mut rest, b"KEYS")?)?;
    let mods = std::str::from_utf8(section(&mut rest, b"MODS")?)
        .map_err(|_| invalid("Invalid save mod list"))?
        .to_owned();
    let bags = if rest.starts_with(b"BAGS") {
        let data = section(&mut rest, b"BAGS")?;
        if !data.len().is_multiple_of(RECORD) || data.len() > PERSONAL_COUNT * RECORD {
            return Err(invalid("Invalid inventory section length"));
        }
        let mut previous = None;
        for record in data.chunks_exact(RECORD) {
            let id = usize::from(u16::from_le_bytes([record[0], record[1]]));
            if id >= PERSONAL_COUNT || previous.is_some_and(|prev| prev >= id) {
                return Err(invalid("Invalid inventory owner"));
            }
            previous = Some(id);
        }
        data.to_vec()
    } else {
        Vec::new()
    };
    let payload = section(&mut rest, b"GAME")?;
    if !rest.is_empty() {
        return Err(invalid("Unexpected data after save payload"));
    }
    Ok((
        payload.to_vec(),
        Some(SlotExtras {
            abilities,
            mp,
            shortcuts,
            mods,
            bags,
        }),
    ))
}
