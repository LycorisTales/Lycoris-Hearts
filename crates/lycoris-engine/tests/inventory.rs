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
