//! Native result data shared by acquisition and the results window.
//!
//! USA2AE470 writes one six-byte growth record per gained level. The five
//! baseline stats copied by GetParameter are HpMax, Atk, Def, Avd and Luk.

use crate::{
    inventory::{ItemInfo, PersonalInventory, special_bank},
    personal::PersonalData,
};
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LevelGrowth {
    pub level: u8,
    pub growth: [u8; 5],
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReflectionRecord {
    pub character: u32,
    pub initial_stats: [i16; 5],
    pub levels: Vec<LevelGrowth>,
    pub initial_level: u8,
    pub initial_experience: u32,
    pub final_level: u8,
    pub final_experience: u32,
}

impl ReflectionRecord {
    pub fn before(character: u32, person: &PersonalData) -> Self {
        let bytes = person.prefix();
        let i32_at = |at: usize| {
            i32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let hp_max = i32_at(4).wrapping_add(i32_at(8)).max(0).min(i32_at(12));
        let stat = |at: usize| {
            let base = i16::from_le_bytes([bytes[at], bytes[at + 1]]);
            let bonus = i16::from_le_bytes([bytes[at + 2], bytes[at + 3]]);
            (i32::from(base) + i32::from(bonus)).clamp(0, 999) as i16
        };
        let experience = u32::from_le_bytes([bytes[0x50], bytes[0x51], bytes[0x52], bytes[0x53]]);
        Self {
            character,
            initial_stats: [
                hp_max as i16,
                stat(0x14),
                stat(0x18),
                stat(0x1c),
                stat(0x20),
            ],
            levels: Vec::new(),
            initial_level: bytes[0x25],
            initial_experience: experience,
            final_level: bytes[0x25],
            final_experience: experience,
        }
    }

    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.levels.capacity() * std::mem::size_of::<LevelGrowth>()
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.character);
        for stat in self.initial_stats {
            fold(stat as u16 as u32);
        }
        fold(u32::from(self.initial_level));
        fold(self.initial_experience);
        fold(u32::from(self.final_level));
        fold(self.final_experience);
        fold(self.levels.len() as u32);
        for row in &self.levels {
            fold(u32::from(row.level));
            for value in row.growth {
                fold(u32::from(value));
            }
        }
    }
}

/// CMyItemListWindow's twelve-byte source row: four original possession bytes,
/// the physical GetItemInfo index, and the source selection-disable flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResultInventoryRow {
    pub item: ItemInfo,
    pub inventory_index: u32,
    pub unavailable: bool,
}

/// USA3FE438..530: preserve inventory order, exclude the special bank, and
/// retain unavailable rows so cursor layout has the same source indices.
pub fn result_inventory_rows(
    inventory: &PersonalInventory,
    table: &ItemParameters<'_>,
) -> io::Result<Vec<ResultInventoryRow>> {
    let mut rows = Vec::new();
    for (index, item) in inventory.entries().enumerate() {
        let record = table.record(u32::from(item.item()))?;
        if record.bytes()[0x15] & 1 != 0 {
            continue;
        }
        rows.push(ResultInventoryRow {
            item: *item,
            inventory_index: index as u32,
            unavailable: item.equipped() || record.bytes()[0x15] & 0x80 == 0,
        });
    }
    Ok(rows)
}

/// CPersonalData::ChangeItemInfo USA292690. Unlike adding an item, this writes
/// all four possession bytes into an existing physical row. A normal item
/// without byte16 bit4 may not replace a row when that item is already held.
/// Native refusal leaves the inventory untouched and does not lose leftovers.
pub fn replace_inventory_item(
    inventory: &mut PersonalInventory,
    table: &ItemParameters<'_>,
    index: u32,
    incoming: ItemInfo,
) -> io::Result<Option<ItemInfo>> {
    let Some(previous) = inventory.get(index).copied() else {
        return Ok(None);
    };
    if special_bank(table, u32::from(previous.item()))?
        || special_bank(table, u32::from(incoming.item()))?
    {
        return Ok(None);
    }
    if table.record(u32::from(incoming.item()))?.bytes()[0x16] & 0x10 == 0
        && inventory.search(u32::from(incoming.item()), 0).is_some()
    {
        return Ok(None);
    }
    *inventory
        .get_mut(index)
        .ok_or_else(|| io::Error::other("validated inventory replacement row is absent"))? =
        incoming;
    Ok(Some(previous))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn inventory() -> PersonalInventory {
        PersonalInventory {
            first: [ItemInfo([0; 4]); 10],
            second: [ItemInfo([0; 4]); 100],
        }
    }
    fn table() -> Vec<u8> {
        let mut bytes = vec![0; 4 * 28];
        bytes[28 + 0x15] = 1;
        bytes[56 + 0x15] = 0x80;
        bytes[84 + 0x15] = 0x80;
        bytes[84 + 0x16] = 0x10;
        bytes
    }
    #[test]
    fn result_rows_preserve_source_indices_and_equipped_unavailable_entries() {
        let bytes = table();
        let table = ItemParameters::parse(&bytes, 4).unwrap();
        let mut inventory = inventory();
        inventory.first[0] = ItemInfo([1, 0, 1, 0]);
        inventory.second[0] = ItemInfo([2, 0, 9, 1]);
        inventory.second[1] = ItemInfo([3, 0, 1, 0]);
        let rows = result_inventory_rows(&inventory, &table).unwrap();
        assert_eq!(
            rows,
            [
                ResultInventoryRow {
                    item: ItemInfo([2, 0, 9, 1]),
                    inventory_index: 1,
                    unavailable: true
                },
                ResultInventoryRow {
                    item: ItemInfo([3, 0, 1, 0]),
                    inventory_index: 2,
                    unavailable: false
                },
            ]
        );
    }
    #[test]
    fn replacement_refuses_duplicate_stacks_and_special_items_without_losing_either_row() {
        let bytes = table();
        let table = ItemParameters::parse(&bytes, 4).unwrap();
        let mut inventory = inventory();
        inventory.first[0] = ItemInfo([1, 0, 1, 0]);
        inventory.second[0] = ItemInfo([2, 0, 99, 0]);
        inventory.second[1] = ItemInfo([3, 0, 1, 0]);
        let before = inventory.clone();
        assert_eq!(
            replace_inventory_item(&mut inventory, &table, 2, ItemInfo([2, 0, 4, 0])).unwrap(),
            None
        );
        assert_eq!(
            replace_inventory_item(&mut inventory, &table, 2, ItemInfo([1, 0, 1, 0])).unwrap(),
            None
        );
        assert_eq!(inventory, before);
        let old =
            replace_inventory_item(&mut inventory, &table, 1, ItemInfo([3, 0, 2, 6])).unwrap();
        assert_eq!(old, Some(ItemInfo([2, 0, 99, 0])));
        assert_eq!(inventory.get(1), Some(&ItemInfo([3, 0, 2, 6])));
    }
    #[test]
    fn baseline_captures_clamped_bonus_stats_and_preserves_hp_max_cap() {
        let mut person = PersonalData::cleared();
        for (at, value) in [(0, 15i32), (4, 95), (8, 20), (12, 110)] {
            person.prefix_mut()[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        person.prefix_mut()[0x14..0x16].copy_from_slice(&995i16.to_le_bytes());
        person.prefix_mut()[0x16..0x18].copy_from_slice(&20i16.to_le_bytes());
        person.prefix_mut()[0x18..0x1a].copy_from_slice(&(-10i16).to_le_bytes());
        person.prefix_mut()[0x25] = 8;
        person.prefix_mut()[0x50..0x54].copy_from_slice(&1234u32.to_le_bytes());
        let record = ReflectionRecord::before(7, &person);
        assert_eq!(record.initial_stats, [110, 999, 0, 0, 0]);
        assert_eq!((record.initial_level, record.initial_experience), (8, 1234));
        assert!(record.levels.is_empty());
    }
}
