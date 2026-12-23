//! Read-only compatibility with old slots that stored substitutions in the
//! native payload. Current saves keep the actual item IDs and armor model.
use crate::{combat::kh2_combo::Keyblades, game_state::PersistentGameState};
#[cfg(test)]
use lycoris_formats::save::{self, SaveEncoding, TitleSave};
use std::io;

const MAGIC: &[u8; 4] = b"KBL1";
/// Inventory entries per person: the special bank's 10, then the 100 others.
const ENTRIES: usize = 110;
/// The inventory's bytes in a native personal record: its last 110 entries.
#[cfg(test)]
const INVENTORY_BYTES: usize = ENTRIES * 4;

/// Shared by the packer and the save reader. The three items use one model.
pub const SORA_ARMOR: [u16; 3] = [979, 980, 981];
pub const SORA_MODEL: u8 = 45;
/// Iron Breastplate. A game without the pack must also find the model
/// selected by the personal record and the save screen's party summary.
const ARMOR_FALLBACK: u16 = 321;
const MODEL_FALLBACK: u8 = 9;
pub(crate) const JACK_FALLBACK: u32 = 1 | ((MODEL_FALLBACK as u32) << 24);

#[derive(Debug, Clone, Copy)]
pub struct SaveEquipment {
    pub keyblades: Keyblades,
    pub legacy_weapon: u16,
    pub sora_armor: bool,
}

impl SaveEquipment {
    fn fallback(&self, person: u16, item: u16) -> Option<u16> {
        if self.sora_armor && person == 1 && SORA_ARMOR.contains(&item) {
            Some(ARMOR_FALLBACK)
        } else if item != 0 && self.keyblades.holds(item) {
            Some(self.legacy_weapon)
        } else {
            None
        }
    }
}

/// A mod item's place in a personal inventory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeybladeEntry {
    pub person: u16,
    /// The raw inventory entry: 0 to 9 the special bank, 10 to 109 the rest.
    pub entry: u16,
    pub item: u16,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// The native image with fallback items, plus the entries to restore.
#[cfg(test)]
fn to_fallback(
    payload: &[u8],
    equipment: &SaveEquipment,
) -> io::Result<(Vec<u8>, Vec<KeybladeEntry>)> {
    let (image, encoding) = match TitleSave::decode(payload) {
        Ok(image) => (image, SaveEncoding::Native),
        Err(_) => (
            TitleSave::decode_with_encoding(payload, SaveEncoding::Plaintext)?,
            SaveEncoding::Plaintext,
        ),
    };
    let layout = image.layout();
    let mut bytes = image.bytes().to_vec();
    let mut entries = Vec::new();
    for person in 1..save::PERSONAL_COUNT {
        let record = save::PERSONAL_OFFSET + person * layout.personal_stride;
        let inventory = record + layout.personal_stride - INVENTORY_BYTES;
        for entry in 0..ENTRIES {
            let at = inventory + entry * 4;
            let item = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
            if let Some(fallback) = equipment.fallback(person as u16, item) {
                bytes[at..at + 2].copy_from_slice(&fallback.to_le_bytes());
                if fallback == ARMOR_FALLBACK && bytes[at + 3] & 1 != 0 {
                    // Both layouts put the model byte 13 bytes before the inventory.
                    let model = inventory - (0x84 - 0x77);
                    if bytes[model] == SORA_MODEL {
                        bytes[model] = MODEL_FALLBACK;
                        for slot in 0..5 {
                            let at = save::SUMMARY_PARTY_OFFSET + slot * 4;
                            if bytes[at..at + 4] == [1, 0, 0, SORA_MODEL] {
                                bytes[at + 3] = MODEL_FALLBACK;
                            }
                        }
                    }
                }
                entries.push(KeybladeEntry {
                    person: person as u16,
                    entry: entry as u16,
                    item,
                });
            }
        }
    }
    if entries.is_empty() {
        return Ok((payload.to_vec(), entries));
    }
    save::seal_checksums(&mut bytes)?;
    let image = TitleSave::decode_with_encoding(&bytes, SaveEncoding::Plaintext)?;
    Ok((image.reencode(encoding), entries))
}

/// Only restore a slot that still holds its expected fallback.
pub fn restore(
    state: &mut PersistentGameState,
    entries: &[KeybladeEntry],
    equipment: &SaveEquipment,
) {
    for entry in entries {
        let Some(fallback) = equipment.fallback(entry.person, entry.item) else {
            continue;
        };
        let Some(person) = state.people.get_mut(u32::from(entry.person)) else {
            continue;
        };
        let inventory = &mut person.inventory;
        let slot = match usize::from(entry.entry) {
            index @ 0..10 => inventory.first.get_mut(index),
            index => inventory.second.get_mut(index - 10),
        };
        if let Some(slot) = slot
            && slot.item() == fallback
        {
            slot.0[..2].copy_from_slice(&entry.item.to_le_bytes());
            if fallback == ARMOR_FALLBACK
                && slot.equipped()
                && person.armor_model() == MODEL_FALLBACK
            {
                person.set_armor_model(SORA_MODEL);
            }
        }
    }
}

/// The side file also records unequipped armor. Apply the same slot and
/// equipped-bit checks as a full load before changing Jack's portrait.
pub(crate) fn restore_portrait(
    party: &mut [u32; 5],
    state: &mut PersistentGameState,
    entries: &[KeybladeEntry],
    equipment: &SaveEquipment,
) {
    if !state
        .people
        .get(1)
        .is_some_and(|p| p.armor_model() == MODEL_FALLBACK)
    {
        return;
    }
    restore(state, entries, equipment);
    if state
        .people
        .get(1)
        .is_some_and(|p| p.armor_model() == SORA_MODEL)
    {
        for member in party.iter_mut().filter(|m| **m == JACK_FALLBACK) {
            *member = 1 | (u32::from(SORA_MODEL) << 24);
        }
    }
}

/// The side file's bytes.
#[cfg(test)]
pub(crate) fn to_bytes(entries: &[KeybladeEntry]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    for entry in entries {
        for word in [entry.person, entry.entry, entry.item] {
            out.extend_from_slice(&word.to_le_bytes());
        }
    }
    out
}

pub fn from_bytes(bytes: &[u8]) -> io::Result<Vec<KeybladeEntry>> {
    let body = bytes
        .strip_prefix(MAGIC.as_slice())
        .ok_or_else(|| invalid("not a Keyblade side file"))?;
    if body.len() % 6 != 0 {
        return Err(invalid("Keyblade side file is truncated"));
    }
    Ok(body
        .chunks_exact(6)
        .map(|chunk| {
            let word = |at: usize| u16::from_le_bytes([chunk[at], chunk[at + 1]]);
            KeybladeEntry {
                person: word(0),
                entry: word(2),
                item: word(4),
            }
        })
        .filter(|entry| usize::from(entry.entry) < ENTRIES)
        .collect())
}

#[cfg(test)]
#[path = "../tests/unit/keyblade_save/tests.rs"]
mod tests;
