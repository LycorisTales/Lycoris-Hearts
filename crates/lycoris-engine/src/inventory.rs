use lycoris_formats::item_parameters::ItemParameters;
use std::io;

pub const SPECIAL_BANK_CAPACITY: usize = 20;

pub const NORMAL_BANK_CAPACITY: usize = 200;
pub const TOTAL_CAPACITY: usize = SPECIAL_BANK_CAPACITY + NORMAL_BANK_CAPACITY;

// Disc records have fixed offsets even when the runtime banks are larger.
pub(crate) const NATIVE_SPECIAL: usize = 10;
pub(crate) const NATIVE_NORMAL: usize = 100;
pub(crate) const EXTRA_BYTES: usize = 4 * (TOTAL_CAPACITY - NATIVE_SPECIAL - NATIVE_NORMAL);

pub const MAX_STACK: u32 = 99;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ItemInfo(pub [u8; 4]);

impl ItemInfo {
    pub fn item(&self) -> u16 {
        u16::from_le_bytes([self.0[0], self.0[1]])
    }

    pub fn quantity(&self) -> u8 {
        self.0[2]
    }

    pub fn flags(&self) -> u8 {
        self.0[3]
    }

    pub fn equipped(&self) -> bool {
        self.0[3] & 1 != 0
    }

    pub fn set_quantity(&mut self, quantity: u8) {
        self.0[2] = quantity;
    }

    pub fn set_flags(&mut self, flags: u8) {
        self.0[3] = flags;
    }

    fn empty() -> Self {
        Self([0; 4])
    }
}

pub fn special_bank(table: &ItemParameters<'_>, item: u32) -> io::Result<bool> {
    Ok(table.record(item)?.bytes()[0x15] & 1 != 0)
}

fn item_kind(table: &ItemParameters<'_>, item: u32) -> io::Result<u8> {
    Ok(table.record(item)?.kind())
}

fn item_individual(table: &ItemParameters<'_>, item: u32) -> io::Result<bool> {
    Ok(table.record(item)?.bytes()[0x16] & 0x10 != 0)
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersonalInventory {
    pub first: [ItemInfo; SPECIAL_BANK_CAPACITY],
    #[serde_as(as = "[_; NORMAL_BANK_CAPACITY]")]
    pub second: [ItemInfo; NORMAL_BANK_CAPACITY],
}

impl Default for PersonalInventory {
    fn default() -> Self {
        Self {
            first: [ItemInfo::empty(); SPECIAL_BANK_CAPACITY],
            second: [ItemInfo::empty(); NORMAL_BANK_CAPACITY],
        }
    }
}

impl PersonalInventory {
    pub(crate) fn extra_slots(&self) -> impl Iterator<Item = &ItemInfo> {
        self.first[NATIVE_SPECIAL..]
            .iter()
            .chain(&self.second[NATIVE_NORMAL..])
    }

    pub(crate) fn has_extra_slots(&self) -> bool {
        self.extra_slots().any(|entry| entry.0 != [0; 4])
    }

    pub(crate) fn append_extra_slots(&self, out: &mut Vec<u8>) {
        for entry in self.extra_slots() {
            out.extend_from_slice(&entry.0);
        }
    }

    pub(crate) fn restore_extra_slots(&mut self, data: &[u8]) -> io::Result<()> {
        if data.len() != EXTRA_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid extended inventory size",
            ));
        }
        for (slot, bytes) in self.first[NATIVE_SPECIAL..]
            .iter_mut()
            .chain(&mut self.second[NATIVE_NORMAL..])
            .zip(data.as_chunks::<4>().0)
        {
            slot.0 = *bytes;
        }
        Ok(())
    }

    /// Character battle copies can carry extra slots after the disc layout.
    pub(crate) fn from_battle_bytes(bytes: &[u8]) -> io::Result<Self> {
        let mut inventory = Self::from_personal_bytes(bytes)?;
        if bytes.len() > crate::personal::PERSONAL_BYTES {
            inventory.restore_extra_slots(&bytes[crate::personal::PERSONAL_BYTES..])?;
        }
        Ok(inventory)
    }

    pub fn free_slots(&self, special: bool) -> usize {
        if special {
            SPECIAL_BANK_CAPACITY - self.special_count()
        } else {
            NORMAL_BANK_CAPACITY - self.normal_count()
        }
    }

    /// Copy only the inventory banks, retaining every byte in each record.
    /// The caller keeps the surrounding personal-data record and source identity.
    pub fn from_personal_bytes(bytes: &[u8]) -> io::Result<Self> {
        let banks = bytes.get(0x84..0x23c).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "personal inventory banks truncated",
            )
        })?;
        let mut inventory = Self::default();
        for (slot, bytes) in inventory.first[..NATIVE_SPECIAL]
            .iter_mut()
            .chain(&mut inventory.second[..NATIVE_NORMAL])
            .zip(banks.as_chunks::<4>().0)
        {
            slot.0 = *bytes;
        }
        Ok(inventory)
    }

    pub fn entries(&self) -> impl Iterator<Item = &ItemInfo> {
        self.first
            .iter()
            .take_while(|item| item.item() != 0)
            .chain(self.second.iter().take_while(|item| item.item() != 0))
    }

    pub fn get(&self, index: u32) -> Option<&ItemInfo> {
        self.entries().nth(index as usize)
    }

    pub fn get_mut(&mut self, index: u32) -> Option<&mut ItemInfo> {
        self.first
            .iter_mut()
            .take_while(|item| item.item() != 0)
            .chain(self.second.iter_mut().take_while(|item| item.item() != 0))
            .nth(index as usize)
    }

    /// Occurrence is zero-based and decremented only on matching item IDs.
    /// Full-width item comparisons intentionally do not truncate the request.
    pub fn search(&self, item: u32, mut occurrence: u32) -> Option<(usize, &ItemInfo)> {
        for (index, entry) in self.entries().enumerate() {
            if u32::from(entry.item()) == item {
                if occurrence == 0 {
                    return Some((index, entry));
                }
                occurrence -= 1;
            }
        }
        None
    }

    pub fn clear(&mut self) {
        self.first.fill(ItemInfo::empty());
        self.second.fill(ItemInfo::empty());
    }

    pub fn special_count(&self) -> usize {
        self.first.iter().take_while(|e| e.item() != 0).count()
    }

    pub fn normal_count(&self) -> usize {
        self.second.iter().take_while(|e| e.item() != 0).count()
    }

    /// Puts `info` right after entry `index` (counted as [`Self::entries`]
    /// counts) in that entry's bank, the later entries moving down one; fails
    /// when there is no such entry or the bank is full.
    pub fn insert_after(&mut self, index: usize, info: ItemInfo) -> io::Result<()> {
        let special = self.special_count();
        let (bank, at) = if index < special {
            (&mut self.first[..], index)
        } else {
            (&mut self.second[..], index - special)
        };
        let count = bank.iter().take_while(|e| e.item() != 0).count();
        if at >= count || count >= bank.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no entry to insert after, or the bank is full",
            ));
        }
        bank.copy_within(at + 1..count, at + 2);
        bank[at + 1] = info;
        Ok(())
    }

    fn bank_mut(&mut self, special: bool) -> &mut [ItemInfo] {
        if special {
            &mut self.first
        } else {
            &mut self.second
        }
    }

    pub fn one_item_num(&self, table: &ItemParameters<'_>, item: u32) -> io::Result<u32> {
        let special = special_bank(table, item)?;
        let bank: &[ItemInfo] = if special { &self.first } else { &self.second };
        Ok(bank
            .iter()
            .filter(|entry| u32::from(entry.item()) == item)
            .map(|entry| u32::from(entry.quantity()))
            .sum())
    }

    /// Swaps two possessions over the combined index. An index below the occupied
    /// special prefix is special; a pair across the two banks (or past the end) is
    /// refused (-1) and nothing moves. Otherwise the two whole four-byte entries
    /// trade places (0).
    pub fn swap_item_info(&mut self, a: u32, b: u32) -> bool {
        let special = self.special_count();
        let normal = self.normal_count();
        let locate = |index: u32| {
            let index = index as usize;
            if index < special {
                Some((true, index))
            } else if index - special < normal {
                Some((false, index - special))
            } else {
                None
            }
        };
        let (Some((a_special, a_slot)), Some((b_special, b_slot))) = (locate(a), locate(b)) else {
            return false;
        };
        if a_special != b_special {
            return false;
        }
        self.bank_mut(a_special).swap(a_slot, b_slot);
        true
    }

    /// Sorts the possessions: every possession (special then normal) takes its
    /// item's u16 key from other-data 1 member 9, then a gap-halving shell sort
    /// swaps each pair whose later key is lower. A refused cross-bank swap leaves
    /// the keys unswapped and the inner walk continues.
    pub fn item_data_sort(&mut self, keys: &[u16]) -> io::Result<()> {
        let mut sort: Vec<u32> = self
            .entries()
            .map(|entry| {
                keys.get(usize::from(entry.item()))
                    .map(|&key| u32::from(key))
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("item {} has no OtherData 1 sort key", entry.item()),
                        )
                    })
            })
            .collect::<io::Result<_>>()?;
        let last = sort.len() as i32 - 1;
        let mut gap = (last + 1) >> 1;
        while gap != 0 {
            let mut i = gap;
            while i <= last {
                let mut j = i - gap;
                while j >= 0 {
                    let k = j + gap;
                    if sort[k as usize] >= sort[j as usize] {
                        break;
                    }
                    if self.swap_item_info(j as u32, k as u32) {
                        sort.swap(j as usize, k as usize);
                    }
                    j -= gap;
                }
                i += 1;
            }
            gap >>= 1;
        }
        Ok(())
    }

    pub fn delete_possession_item(&mut self, index: u32) -> bool {
        let mut remaining = index;
        for special in [true, false] {
            let capacity = if special {
                SPECIAL_BANK_CAPACITY
            } else {
                NORMAL_BANK_CAPACITY
            };
            let bank = self.bank_mut(special);
            let mut slot = 0usize;
            while slot < capacity && bank[slot].item() != 0 {
                if remaining == 0 {
                    // The engine shifts every later entry down one and always
                    // clears the bank's last entry, whether or not the shift ran.
                    for index in slot..capacity - 1 {
                        bank[index] = bank[index + 1];
                    }
                    bank[capacity - 1] = ItemInfo::empty();
                    return true;
                }
                remaining -= 1;
                slot += 1;
            }
        }
        false
    }

    pub fn set_possession_item(
        &mut self,
        table: &ItemParameters<'_>,
        item: u32,
        count: i32,
    ) -> io::Result<i32> {
        if count == 0 {
            return Ok(-1);
        }
        if item_kind(table, item)? == 0 {
            return Ok(-count);
        }
        let special = special_bank(table, item)?;
        let capacity = if special {
            SPECIAL_BANK_CAPACITY
        } else {
            NORMAL_BANK_CAPACITY
        };
        if item_individual(table, item)? {
            self.set_individual(item, count, special, capacity)
        } else {
            Ok(self.set_stacked(item, count, special, capacity))
        }
    }

    fn set_individual(
        &mut self,
        item: u32,
        count: i32,
        special: bool,
        capacity: usize,
    ) -> io::Result<i32> {
        let steps = count.unsigned_abs();
        let mut remaining = count;
        let mut occurrence = 0u32;
        for step in 0..steps {
            if count >= 0 {
                let bank = self.bank_mut(special);
                let Some(free) = (0..capacity).find(|&slot| bank[slot].item() == 0) else {
                    return Ok(-(count - step as i32));
                };
                bank[free] = ItemInfo([(item & 0xff) as u8, ((item >> 8) & 0xff) as u8, 1, 0]);
            } else {
                let found = self.search(item, occurrence).map(|(index, e)| (index, *e));
                let Some((index, entry)) = found else {
                    return Ok(remaining);
                };
                if entry.equipped() {
                    occurrence += 1;
                    continue;
                }
                self.delete_possession_item(index as u32);
                remaining += 1;
            }
        }
        Ok(0)
    }

    pub fn mark_first_row(&mut self, item: u32) -> bool {
        let Some(index) = self.search(item, 0).map(|(index, _)| index as u32) else {
            return false;
        };
        let Some(entry) = self.get_mut(index) else {
            return false;
        };
        entry.set_flags((entry.flags() & !7) | 2);
        true
    }

    fn set_stacked(&mut self, item: u32, count: i32, special: bool, capacity: usize) -> i32 {
        let found = self.search(item, 0).map(|(index, entry)| (index, *entry));
        if count >= 0 {
            match found {
                Some((index, entry)) => {
                    let total = i32::from(entry.quantity()) + count;
                    let (stored, overflow) = if total > MAX_STACK as i32 {
                        (MAX_STACK as i32, MAX_STACK as i32 - total)
                    } else {
                        (total, 0)
                    };
                    if let Some(slot) = self.get_mut(index as u32) {
                        slot.set_quantity(stored as u8);
                    }
                    overflow
                }
                None => {
                    let bank = self.bank_mut(special);
                    let Some(free) = (0..capacity).find(|&slot| bank[slot].item() == 0) else {
                        return -count;
                    };
                    let (stored, overflow) = if count > MAX_STACK as i32 {
                        (MAX_STACK as i32, MAX_STACK as i32 - count)
                    } else {
                        (count, 0)
                    };
                    bank[free] = ItemInfo([
                        (item & 0xff) as u8,
                        ((item >> 8) & 0xff) as u8,
                        stored as u8,
                        0,
                    ]);
                    overflow
                }
            }
        } else {
            let Some((index, entry)) = found else {
                return count;
            };
            let total = i32::from(entry.quantity()) + count;
            if total > 0 {
                if let Some(slot) = self.get_mut(index as u32) {
                    slot.set_quantity(total as u8);
                }
                0
            } else {
                self.delete_possession_item(index as u32);
                total
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Command19Mode {
    Add,

    Remove,

    Query,

    Clear,

    NoArm(u8),
}

impl Command19Mode {
    #[must_use]
    pub fn from_argument(argument: u8) -> Self {
        match (argument >> 1) & 3 {
            0 => Self::Add,
            1 => Self::Remove,
            2 => Self::Query,
            _ => Self::Clear,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Command19Fields {
    pub character_word: u32,
    pub mode: Command19Mode,

    pub item_word: u32,

    pub count_word: u32,
    pub item_from_value: bool,
    pub count_from_value: bool,

    pub mark: u32,
}

#[must_use]
pub fn decode_command_19(argument: u8, operands: &[u32], slot_character: u16) -> Command19Fields {
    let mut cursor = operands.iter().copied();
    let character_word = if argument & 1 != 0 {
        cursor.next().unwrap_or(0) & 0xffff
    } else {
        u32::from(slot_character)
    };
    let mode = Command19Mode::from_argument(argument);

    let (item_word, count_word, mark) = if matches!(mode, Command19Mode::Clear) {
        (0, 0, 0)
    } else {
        let word = cursor.next().unwrap_or(0);
        let mark = if argument & 0x20 != 0 {
            cursor.next().unwrap_or(0) & 0xffff
        } else {
            0
        };
        (word & 0xffff, word >> 16, mark)
    };
    Command19Fields {
        character_word,
        mode,
        item_word,
        count_word,
        item_from_value: argument & 0x40 != 0 && !matches!(mode, Command19Mode::Query),
        count_from_value: argument & 0x80 != 0,
        mark,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Command19Outcome {
    pub result: i32,

    pub publish: Option<(i32, u32)>,
}

pub fn apply_command_19(
    inventory: &mut PersonalInventory,
    table: &ItemParameters<'_>,
    fields: Command19Fields,
    item: u32,
    count: u32,
) -> io::Result<Command19Outcome> {
    let mut publish = None;
    let result = match fields.mode {
        Command19Mode::Clear => {
            inventory.clear();
            0
        }
        Command19Mode::Add => {
            let before = inventory.one_item_num(table, item)?;
            inventory.set_possession_item(table, item, count as i32)?;
            let after = inventory.one_item_num(table, item)?;
            if fields.mark & 1 != 0 {
                inventory.mark_first_row(item);
            }
            after as i32 - before as i32
        }
        Command19Mode::Remove => {
            let before = inventory.one_item_num(table, item)?;

            inventory.set_possession_item(table, item, (count as i32).wrapping_neg())?;
            let after = inventory.one_item_num(table, item)?;
            before as i32 - after as i32
        }
        Command19Mode::Query => {
            let entry = inventory.get(count).copied();
            publish = Some((
                item as i32,
                entry.map_or(0, |entry| u32::from(entry.item())),
            ));

            if entry.is_some() { 0 } else { -2 }
        }
        Command19Mode::NoArm(_) => 0,
    };
    Ok(Command19Outcome { result, publish })
}

pub const COMMAND_19_NO_PERSON: i32 = -1;

pub const COMMAND_19_RESULT_VALUE: i32 = 17;

#[cfg(test)]
mod insert_tests {
    use super::*;

    fn info(item: u16, count: u8) -> ItemInfo {
        let [lo, hi] = item.to_le_bytes();
        ItemInfo([lo, hi, count, 0])
    }

    #[test]
    fn expanded_inventory_battle_copy_keeps_native_offsets() -> io::Result<()> {
        let mut person = crate::personal::PersonalData::cleared();
        person.inventory.first.fill(info(5, 1));
        person.inventory.second.fill(info(823, 2));
        person.inventory.first[19] = info(6, 3);
        person.inventory.second[199] = info(824, 99);
        let mut bytes = person.to_bytes().to_vec();
        let native = PersonalInventory::from_battle_bytes(&bytes)?;
        assert_eq!((native.special_count(), native.normal_count()), (10, 100));
        assert_eq!(native.second[0], info(823, 2));
        person.inventory.append_extra_slots(&mut bytes);
        assert_eq!(
            PersonalInventory::from_battle_bytes(&bytes)?,
            person.inventory
        );
        Ok(())
    }

    #[test]
    fn insert_after_shifts_the_rest_of_its_bank() {
        let mut inventory = PersonalInventory::default();
        inventory.first[0] = info(5, 1);
        for (slot, item) in [823u16, 826, 832].into_iter().enumerate() {
            inventory.second[slot] = info(item, 9);
        }
        // Entry 2 is the normal bank's second row (826).
        inventory.insert_after(2, info(974, 9)).unwrap();
        let items: Vec<u16> = inventory.entries().map(ItemInfo::item).collect();
        assert_eq!(items, [5, 823, 826, 974, 832]);
        // Past the last entry there is nothing to follow.
        assert!(inventory.insert_after(5, info(974, 1)).is_err());
        // A full bank refuses.
        inventory.first.fill(info(5, 1));
        assert!(inventory.insert_after(0, info(6, 1)).is_err());
    }
}
