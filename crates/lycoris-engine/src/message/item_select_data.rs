use super::item_select_window::{ItemSelectKind, ItemSelectRow};
use crate::personal::PersonalData;
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

/// Consume one stack unit, or the selected individual possession slot. The
/// present's recipient is a validity guard, not a transfer.
pub fn give_present(
    table: &ItemParameters<'_>,
    donor: &mut PersonalData,
    item: u16,
    source_slot: u32,
) -> io::Result<()> {
    if table.record(u32::from(item))?.bytes()[0x16] & 0x10 != 0 {
        donor.inventory.delete_possession_item(source_slot);
    } else {
        donor
            .inventory
            .set_possession_item(table, u32::from(item), -1)?;
    }
    Ok(())
}

pub fn can_receive(
    table: &ItemParameters<'_>,
    person: &PersonalData,
    item: u16,
) -> io::Result<bool> {
    if item == 0 {
        return Ok(false);
    }
    let owned = person.inventory.one_item_num(table, u32::from(item))?;
    let individual = table.record(u32::from(item))?.bytes()[0x16] & 0x10 != 0;
    let special = crate::inventory::special_bank(table, u32::from(item))?;
    Ok(if individual {
        person.inventory.free_slots(special) > 0
    } else {
        owned < crate::inventory::MAX_STACK
            && (owned > 0 || person.inventory.free_slots(special) > 0)
    })
}

/// The possession slots that count against the normal bank: every entry
/// whose item is not in the special bank.
pub fn carried_count(table: &ItemParameters<'_>, person: &PersonalData) -> io::Result<u32> {
    let mut count = 0u32;
    for entry in person.inventory.entries() {
        if table.record(u32::from(entry.item()))?.bytes()[0x15] & 1 == 0 {
            count += 1;
        }
    }
    Ok(count)
}

pub fn purchase_maximum(
    table: &ItemParameters<'_>,
    buyer: &PersonalData,
    item: u16,
    price: u32,
) -> io::Result<u8> {
    let individual = table.record(u32::from(item))?.bytes()[0x16] & 0x10 != 0;
    let special = crate::inventory::special_bank(table, u32::from(item))?;
    let free = buyer.inventory.free_slots(special) as u32;
    let capacity = if individual {
        free.min(crate::inventory::MAX_STACK)
    } else {
        let owned = buyer.inventory.one_item_num(table, u32::from(item))?;
        if free == 0 && owned == 0 {
            0
        } else {
            crate::inventory::MAX_STACK.saturating_sub(owned)
        }
    };
    let affordable = if price == 0 {
        capacity
    } else {
        buyer.money() / price
    };
    Ok(capacity.min(affordable) as u8)
}

/// Characters are supplied by the caller after abstraction. `source` is always
/// parameter A; `recipient` is B. The owned-count label reads config's current
/// character, which can differ from the Shop customer.
pub struct ItemSelectData<'a> {
    pub source: &'a PersonalData,
    pub recipient: Option<&'a PersonalData>,
    pub owned_by: Option<&'a PersonalData>,
    pub subtype: u8,
    pub variant: u8,
    /// 100 minus the protagonist's type-2 special-effect 0x72 values.
    pub discount_percent: i32,
}

pub fn build_rows(
    table: &ItemParameters<'_>,
    data: ItemSelectData<'_>,
) -> io::Result<Vec<ItemSelectRow>> {
    let mut rows = Vec::<ItemSelectRow>::new();
    let kind = ItemSelectKind::from_subtype(data.subtype);
    for (source_slot, entry) in data.source.inventory.entries().enumerate() {
        let item = entry.item();
        let record = table.record(u32::from(item))?;
        let bytes = record.bytes();
        if kind
            .required_item_kind()
            .is_some_and(|required| record.kind() != required)
        {
            continue;
        }
        match data.subtype {
            // Only gift-enabled items, optionally restricted to
            // the parameter's item kind. This is membership, not capacity.
            7 if bytes[0x16] & 4 == 0 || (data.variant != 0 && record.kind() != data.variant) => {
                continue;
            }
            8 if entry.flags() & 7 != 0
                || (data.variant != 0 && record.kind() != data.variant)
                || rows.iter().any(|row| row.item == item) =>
            {
                continue;
            }
            9 if bytes[0x16] & 1 == 0 => continue,
            0..=7 if entry.flags() & 1 != 0 => continue,
            _ => {}
        }
        if matches!(data.subtype, 2 | 3) && bytes[0x18] & 1 == 0 {
            continue;
        }
        let price = match data.subtype {
            // Multiplied as a 32-bit word before unsigned widening/division.
            8 => {
                u32::from_le_bytes(bytes[12..16].try_into().unwrap())
                    .wrapping_mul(data.discount_percent as u32)
                    / 100
            }
            9 => u32::from_le_bytes(bytes[16..20].try_into().unwrap()),
            _ => 0,
        };
        let maximum_quantity = if data.subtype == 8 {
            data.recipient
                .map(|buyer| purchase_maximum(table, buyer, item, price))
                .transpose()?
                .unwrap_or(0)
        } else {
            entry.quantity()
        };
        let enabled = match data.subtype {
            6 | 7 => true,
            8 => {
                maximum_quantity != 0
                    && data
                        .recipient
                        .map(|buyer| can_receive(table, buyer, item))
                        .transpose()?
                        .unwrap_or(false)
            }
            9 => entry.flags() & 1 == 0,
            _ => data
                .recipient
                .map(|person| can_receive(table, person, item))
                .transpose()?
                .unwrap_or(false),
        };
        // Whether the shop row can be bought.
        let purchasable = data.subtype != 8
            || data.recipient.is_some_and(|buyer| {
                buyer.money() >= u32::from_le_bytes(bytes[12..16].try_into().unwrap())
            });
        let owned = data
            .owned_by
            .map(|person| person.inventory.one_item_num(table, u32::from(item)))
            .transpose()?
            .unwrap_or(0);
        rows.push(ItemSelectRow {
            item,
            count: entry.quantity(),
            maximum_quantity,
            source_slot: source_slot as u32,
            kind: record.kind(),
            price,
            owned: owned.min(u32::from(u16::MAX)) as u16,
            owned_marker: false,
            enabled,
            purchasable,
        });
    }
    Ok(rows)
}

pub fn set_collection_markers(
    rows: &mut [ItemSelectRow],
    table: &ItemParameters<'_>,
    records: Option<&PersonalData>,
    event_flag: impl Fn(u32) -> bool,
) -> io::Result<()> {
    for row in rows {
        // With no personal records, every marker stays clear.
        if records.is_none() {
            row.owned_marker = false;
            continue;
        }
        row.owned_marker = match row.kind {
            5 => records.is_some_and(|person| {
                person
                    .inventory
                    .entries()
                    .any(|entry| entry.item() == row.item)
            }),
            6 => {
                let index = table.record(u32::from(row.item))?.bytes()[0x18];
                index < 50 && event_flag(950 + u32::from(index))
            }
            _ => false,
        };
    }
    Ok(())
}

/// One shop purchase or sale. The merchant is not an input: its possession
/// list is a catalog, never stock received or consumed by a trade.
pub fn shop_transaction(
    table: &ItemParameters<'_>,
    customer: &mut PersonalData,
    buying: bool,
    item: u16,
    quantity: u8,
    unit_price: u32,
    source_slot: u32,
) -> io::Result<()> {
    let total = i64::from(unit_price.wrapping_mul(u32::from(quantity)) as i32);
    let money = i64::from(customer.money()) + if buying { -total } else { total };
    customer.set_money((money as i32).clamp(0, 99_999_999) as u32);
    if buying {
        customer
            .inventory
            .set_possession_item(table, u32::from(item), i32::from(quantity))?;
    } else if table.record(u32::from(item))?.bytes()[0x16] & 0x10 != 0 {
        customer.inventory.delete_possession_item(source_slot);
    } else {
        customer
            .inventory
            .set_possession_item(table, u32::from(item), -i32::from(quantity))?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/unit/message/item_select_data/tests.rs"]
mod tests;
