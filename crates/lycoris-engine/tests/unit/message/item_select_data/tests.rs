use super::*;

#[test]
fn gift_membership_uses_retail_permission_and_variant_not_recipient_capacity() -> io::Result<()> {
    let mut bytes = parameters();
    bytes[28 + 0x16] = 4;
    bytes[56 + 0x16] = 4;
    bytes[56 + 0x14] = 0x40;
    let table = ItemParameters::parse(&bytes, 4)?;
    let mut source = PersonalData::cleared();
    for (slot, item) in [1, 2, 3].into_iter().enumerate() {
        source.inventory.second[slot] = ItemInfo([item, 0, 2, 0]);
    }
    let rows = build_rows(
        &table,
        ItemSelectData {
            source: &source,
            recipient: None,
            owned_by: None,
            subtype: 7,
            variant: 3,
            discount_percent: 100,
        },
    )?;
    assert_eq!(rows.iter().map(|row| row.item).collect::<Vec<_>>(), [1]);
    assert!(rows[0].enabled);
    give_present(&table, &mut source, 1, 0)?;
    assert_eq!(source.inventory.one_item_num(&table, 1)?, 1);
    assert_eq!(source.inventory.one_item_num(&table, 2)?, 2);
    Ok(())
}

#[test]
fn individual_gift_removes_selected_slot_without_removing_its_sibling() -> io::Result<()> {
    let mut bytes = parameters();
    bytes[28 + 0x16] = 0x14;
    let table = ItemParameters::parse(&bytes, 4)?;
    let mut source = PersonalData::cleared();
    source.inventory.second[0] = ItemInfo([1, 0, 1, 0]);
    source.inventory.second[1] = ItemInfo([1, 0, 1, 4]);
    give_present(&table, &mut source, 1, 1)?;
    let remaining = source.inventory.entries().collect::<Vec<_>>();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].flags(), 0);
    Ok(())
}
use crate::inventory::ItemInfo;

fn parameters() -> Vec<u8> {
    let mut bytes = vec![0; 4 * 28];
    for item in 1..4 {
        bytes[item * 28 + 0x14] = 0x30;
        bytes[item * 28 + 0x16] = 1;
        bytes[item * 28 + 12..item * 28 + 16].copy_from_slice(&10u32.to_le_bytes());
        bytes[item * 28 + 16..item * 28 + 20].copy_from_slice(&4u32.to_le_bytes());
    }
    bytes
}

#[test]
fn catalog_quantity_does_not_limit_purchase_or_get_mutated() -> io::Result<()> {
    let bytes = parameters();
    let table = ItemParameters::parse(&bytes, 4)?;
    let mut seller = PersonalData::cleared();
    seller.inventory.second[0] = ItemInfo([1, 0, 1, 0]);
    seller.inventory.second[1] = ItemInfo([1, 0, 1, 0]);
    let before = seller.clone();
    let mut player = PersonalData::cleared();
    player.inventory.second[0] = ItemInfo([1, 0, 2, 0]);
    player.set_money(150);
    let rows = build_rows(
        &table,
        ItemSelectData {
            source: &seller,
            recipient: Some(&player),
            owned_by: Some(&player),
            subtype: 8,
            variant: 0,
            discount_percent: 100,
        },
    )?;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].count, rows[0].maximum_quantity, rows[0].owned),
        (1, 15, 2)
    );
    shop_transaction(
        &table,
        &mut player,
        true,
        1,
        3,
        rows[0].price,
        rows[0].source_slot,
    )?;
    assert_eq!(player.money(), 120);
    assert_eq!(player.inventory.one_item_num(&table, 1)?, 5);
    assert_eq!(seller, before);
    player.inventory.second[0].set_quantity(98);
    assert_eq!(purchase_maximum(&table, &player, 1, 10)?, 1);
    assert_eq!(purchase_maximum(&table, &player, 1, 0)?, 1);
    Ok(())
}

#[test]
fn individual_sale_deletes_selected_slot_and_caps_money() -> io::Result<()> {
    let mut bytes = parameters();
    bytes[28 + 0x16] |= 0x10;
    let table = ItemParameters::parse(&bytes, 4)?;
    let mut person = PersonalData::cleared();
    person.inventory.second[0] = ItemInfo([1, 0, 1, 0]);
    person.inventory.second[1] = ItemInfo([2, 0, 1, 0]);
    person.inventory.second[2] = ItemInfo([1, 0, 1, 8]);
    person.set_money(99_999_998);
    shop_transaction(&table, &mut person, false, 1, 1, 4, 2)?;
    assert_eq!(person.money(), 99_999_999);
    assert_eq!(person.inventory.second[0].0, [1, 0, 1, 0]);
    assert_eq!(person.inventory.normal_count(), 2);
    Ok(())
}

#[test]
fn record_membership_keeps_music_zero_but_skips_equipped() -> io::Result<()> {
    let mut bytes = parameters();
    for item in 1..4 {
        bytes[item * 28 + 0x14] = 0x50;
    }
    let table = ItemParameters::parse(&bytes, 4)?;
    let mut source = PersonalData::cleared();
    source.inventory.second[0] = ItemInfo([1, 0, 1, 0]);
    source.inventory.second[1] = ItemInfo([2, 0, 1, 1]);
    let rows = build_rows(
        &table,
        ItemSelectData {
            source: &source,
            recipient: None,
            owned_by: None,
            subtype: 6,
            variant: 0,
            discount_percent: 100,
        },
    )?;
    assert_eq!(rows.iter().map(|r| r.item).collect::<Vec<_>>(), [1]);
    assert!(rows[0].enabled);
    Ok(())
}
#[test]
fn collection_badge_is_independent_of_customer_item_count() -> io::Result<()> {
    let mut bytes = parameters();
    bytes[28 + 0x14] = 0x50;
    bytes[56 + 0x14] = 0x60;
    bytes[56 + 0x18] = 12;
    let table = ItemParameters::parse(&bytes, 4)?;
    let mut seller = PersonalData::cleared();
    seller.inventory.second[0] = ItemInfo([1, 0, 1, 0]);
    seller.inventory.second[1] = ItemInfo([2, 0, 1, 0]);
    let mut player = PersonalData::cleared();
    player.set_money(100);
    let mut collection = PersonalData::cleared();
    collection.inventory.second[0] = ItemInfo([1, 0, 1, 0]);
    let mut rows = build_rows(
        &table,
        ItemSelectData {
            source: &seller,
            recipient: Some(&player),
            owned_by: Some(&player),
            subtype: 8,
            variant: 0,
            discount_percent: 100,
        },
    )?;
    set_collection_markers(&mut rows, &table, Some(&collection), |flag| flag == 962)?;
    assert_eq!(rows.iter().map(|row| row.owned).collect::<Vec<_>>(), [0, 0]);
    assert!(rows.iter().all(|row| row.owned_marker));
    set_collection_markers(&mut rows, &table, None, |_| false)?;
    assert!(rows.iter().all(|row| !row.owned_marker));
    Ok(())
}
