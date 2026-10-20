use lycoris_engine::inventory::PersonalInventory;

#[test]
fn inventory_indices_cross_bank_sentinels_and_preserve_record_bytes() -> std::io::Result<()> {
    let mut bytes = vec![0; 0x23c];
    for (offset, item) in [
        (0x84, 210u16),
        (0x88, 7),
        (0x90, 999),
        (0xac, 210),
        (0xb0, 8),
        (0xb4, 210),
        (0xbc, 999),
    ] {
        bytes[offset..offset + 2].copy_from_slice(&item.to_le_bytes());
        bytes[offset + 2..offset + 4].copy_from_slice(&[0xab, 0xfe]);
    }
    let mut inventory = PersonalInventory::from_personal_bytes(&bytes)?;
    assert_eq!(
        inventory
            .entries()
            .map(|item| item.item())
            .collect::<Vec<_>>(),
        [210, 7, 210, 8, 210]
    );
    for (occurrence, expected) in [(0, 0), (1, 2), (2, 4)] {
        assert_eq!(
            inventory.search(210, occurrence).map(|(index, _)| index),
            Some(expected)
        );
    }
    assert!(inventory.search(210, 3).is_none());
    assert!(inventory.search(999, 0).is_none());
    assert!(inventory.search(0x100d2, 0).is_none());
    assert!(inventory.get(u32::MAX).is_none());
    let entry = inventory
        .get_mut(2)
        .ok_or_else(|| std::io::Error::other("missing fixture entry"))?;
    entry.0[3] |= 1;
    assert_eq!(inventory.second[0].0, [210, 0, 0xab, 0xff]);
    assert_eq!(inventory.first[0].0, [210, 0, 0xab, 0xfe]);
    assert!(PersonalInventory::from_personal_bytes(&bytes[..0x23b]).is_err());
    Ok(())
}

fn sort_fixture(special: &[(u16, u8)], normal: &[(u16, u8)]) -> std::io::Result<PersonalInventory> {
    let mut bytes = vec![0; 0x23c];
    for (bank, base) in [(special, 0x84), (normal, 0xac)] {
        for (slot, &(item, quantity)) in bank.iter().enumerate() {
            let at = base + slot * 4;
            bytes[at..at + 2].copy_from_slice(&item.to_le_bytes());
            bytes[at + 2] = quantity;
            bytes[at + 3] = item as u8 | 0x80;
        }
    }
    PersonalInventory::from_personal_bytes(&bytes)
}

// CPersonalData::SwapItemInfo 2927C0: a pair in one bank trades its whole
// four-byte entries; across the special/normal boundary or past the end the
// call returns -1 and nothing moves.
#[test]
fn swap_item_info_keeps_each_possession_in_its_own_bank() -> std::io::Result<()> {
    let mut inventory = sort_fixture(&[(1, 3), (2, 4)], &[(3, 5), (4, 6)])?;
    let before = inventory.clone();
    assert!(!inventory.swap_item_info(1, 2));
    assert!(!inventory.swap_item_info(3, 4));
    assert_eq!(inventory, before);
    assert!(inventory.swap_item_info(0, 1));
    assert!(inventory.swap_item_info(2, 3));
    assert_eq!(inventory.first[0], before.first[1]);
    assert_eq!(inventory.second[0], before.second[1]);
    assert_eq!(inventory.second[1], before.second[0]);
    Ok(())
}

// CItemDataSort::ItemSort 3F6FA0 / ShellSortUpper 3F7060 over keys indexed by
// item number. The gap-1 pass meets index1 (special) against index2 (normal);
// the swap is refused, the keys stay, and each bank ends in key order.
#[test]
fn item_data_sort_orders_each_bank_by_its_item_keys() -> std::io::Result<()> {
    let mut keys = vec![0u16; 8];
    for (item, key) in [(1, 30), (2, 10), (3, 50), (4, 20), (5, 40)] {
        keys[item] = key;
    }
    let mut inventory = sort_fixture(&[(1, 1), (2, 2)], &[(3, 3), (4, 4), (5, 5)])?;
    inventory.item_data_sort(&keys)?;
    let items = |bank: &[lycoris_engine::inventory::ItemInfo]| {
        bank.iter()
            .take_while(|entry| entry.item() != 0)
            .map(|entry| (entry.item(), entry.quantity()))
            .collect::<Vec<_>>()
    };
    assert_eq!(items(&inventory.first), [(2, 2), (1, 1)]);
    assert_eq!(items(&inventory.second), [(4, 4), (5, 5), (3, 3)]);
    // Item 9 has no key in an eight-entry table.
    let mut unknown = sort_fixture(&[], &[(9, 1)])?;
    assert!(unknown.item_data_sort(&keys).is_err());
    Ok(())
}
