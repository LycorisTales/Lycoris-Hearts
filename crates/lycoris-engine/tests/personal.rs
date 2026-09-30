use lycoris_core::GameBuild;
use lycoris_engine::personal::{PersonalData, PersonalStore};
use lycoris_formats::save::{JAPAN_LAYOUT, PERSONAL_OFFSET};

#[test]
fn japanese_personal_mapping_preserves_every_native_byte_and_both_inventory_banks()
-> std::io::Result<()> {
    let native: Vec<u8> = (0..JAPAN_LAYOUT.personal_stride)
        .map(|index| ((index * 37 + index / 256) % 256) as u8)
        .collect();
    let person = PersonalData::from_native_bytes(&native, GameBuild::Japan)?;
    let canonical = person.to_bytes();
    assert_eq!(&canonical[..0x3c], &native[..0x3c]);
    assert_eq!(&canonical[0x3c..0x4c], &[0; 16]);
    assert_eq!(&canonical[0x4c..], &native[0x3c..]);
    assert_eq!(&canonical[0x84..0xac], &native[0x74..0x9c]);
    assert_eq!(&canonical[0xac..], &native[0x9c..]);
    assert_eq!(
        person.money(),
        u32::from_le_bytes(native[0x4c..0x50].try_into().unwrap())
    );
    assert_eq!(person.armor_model(), native[0x67]);
    let mut encoded = vec![0xa5; JAPAN_LAYOUT.personal_stride];
    person.write_native_bytes(GameBuild::Japan, &mut encoded)?;
    assert_eq!(encoded, native);
    assert!(
        PersonalData::from_native_bytes(&native[..native.len() - 1], GameBuild::Japan).is_err()
    );
    assert!(PersonalData::from_native_bytes(&canonical, GameBuild::Japan).is_err());

    let mut person = person;
    for name_offset in [0x3c, 0x4b] {
        person.prefix_mut()[name_offset] = 1;
        encoded.fill(0xa5);
        assert!(
            person
                .write_native_bytes(GameBuild::Japan, &mut encoded)
                .is_err()
        );
        assert!(
            encoded.iter().all(|&byte| byte == 0xa5),
            "failed export must not write part of a record"
        );
        person.prefix_mut()[name_offset] = 0;
    }
    Ok(())
}

#[test]
fn japanese_personal_restore_uses_each_record_boundary_and_preserves_zero_record()
-> std::io::Result<()> {
    let stride = JAPAN_LAYOUT.personal_stride;
    let mut image = vec![0; PERSONAL_OFFSET + 305 * stride];
    for id in 0..305 {
        let record = &mut image[PERSONAL_OFFSET + id * stride..PERSONAL_OFFSET + (id + 1) * stride];
        for (offset, byte) in record.iter_mut().enumerate() {
            *byte = ((id * 17 + offset * 29 + offset / 256) % 256) as u8;
        }
    }
    let mut store = PersonalStore::cleared()?;
    store.get_mut(0).unwrap().set_money(517);
    let zero_record = store.get(0).unwrap().clone();
    store.restore_title_personal_copy_for_build(&image, GameBuild::Japan)?;
    assert_eq!(store.get(0), Some(&zero_record));
    for id in 1..305 {
        let mut record = vec![0; stride];
        store
            .get(id as u32)
            .unwrap()
            .write_native_bytes(GameBuild::Japan, &mut record)?;
        assert_eq!(
            record,
            image[PERSONAL_OFFSET + id * stride..PERSONAL_OFFSET + (id + 1) * stride]
        );
    }
    let before = store.clone();
    assert!(
        store
            .restore_title_personal_copy_for_build(&image[..image.len() - 1], GameBuild::Japan)
            .is_err()
    );
    assert_eq!(
        store, before,
        "truncated input must not partially restore the store"
    );
    store.get_mut(304).unwrap().prefix_mut()[0x11] = 0xe7;
    let mut expected = store.get(304).unwrap().to_bytes();
    expected[0x11] =
        (expected[0x11] & !0x18) | (image[PERSONAL_OFFSET + 304 * stride + 0x11] & 0x18);
    store.restore_title_personal_mode_bits_for_build(&image, GameBuild::Japan)?;
    assert_eq!(store.get(304).unwrap().to_bytes(), expected);
    assert_eq!(store.digest(), &direct_digest(&store));
    Ok(())
}

fn direct_digest(store: &PersonalStore) -> [u8; 32] {
    let mut hasher = lycoris_core::sha256::Sha256::new();
    for person in store.iter() {
        hasher.update(&person.to_bytes());
    }
    hasher.finish()
}

#[test]
fn title_restore_copies_personal_blocks_then_only_selected_mode_bits() -> std::io::Result<()> {
    let mut image = vec![0u8; 0x8f4 + 305 * 0x23c];
    for id in 0..305 {
        let record = &mut image[0x8f4 + id * 0x23c..0x8f4 + (id + 1) * 0x23c];
        for (offset, byte) in record.iter_mut().enumerate() {
            *byte = (offset as u8).wrapping_add(id as u8);
        }
    }
    let mut store = PersonalStore::cleared()?;
    store.restore_title_personal_copy(&image)?;
    assert_eq!(store.digest(), &direct_digest(&store));
    assert_eq!(
        store
            .get(0)
            .ok_or_else(|| std::io::Error::other("missing zero"))?
            .to_bytes(),
        [0; 0x23c]
    );
    for id in [1, 3, 304] {
        let bytes = store
            .get(id as u32)
            .ok_or_else(|| std::io::Error::other("missing record"))?
            .to_bytes();
        assert_eq!(
            bytes.as_slice(),
            &image[0x8f4 + id * 0x23c..0x8f4 + (id + 1) * 0x23c]
        );
    }
    let mut before = store
        .get(3)
        .ok_or_else(|| std::io::Error::other("missing record"))?
        .to_bytes();
    before[0x11] = 0xe7;
    *store
        .get_mut(3)
        .ok_or_else(|| std::io::Error::other("missing record"))? =
        PersonalData::from_bytes(&before)?;
    assert_eq!(store.digest(), &direct_digest(&store));
    let before_mode_restore = *store.digest();
    store.restore_title_personal_mode_bits(&image)?;
    assert_ne!(store.digest(), &before_mode_restore);
    assert_eq!(store.digest(), &direct_digest(&store));
    before[0x11] = (before[0x11] & !0x18) | (image[0x8f4 + 3 * 0x23c + 0x11] & 0x18);
    assert_eq!(
        store
            .get(3)
            .ok_or_else(|| std::io::Error::other("missing record"))?
            .to_bytes(),
        before
    );
    assert!(
        store
            .restore_title_personal_copy(&image[..image.len() - 1])
            .is_err()
    );
    assert_eq!(
        store
            .get(3)
            .ok_or_else(|| std::io::Error::other("missing record"))?
            .to_bytes(),
        before
    );
    Ok(())
}

#[test]
fn personal_snapshot_preserves_all_bytes_and_cleared_slot_extent() -> std::io::Result<()> {
    let mut bytes = [0xa5; 0x23c];
    bytes[0x57] = 7;
    bytes[0x77] = 2;
    let mut personal = PersonalData::from_bytes(&bytes)?;
    assert_eq!(personal.to_bytes(), bytes);
    assert_eq!(personal.ranking_key(), 7);
    personal.set_armor_model(9);
    bytes[0x77] = 9;
    assert_eq!(personal.armor_model(), 9);
    assert_eq!(personal.to_bytes(), bytes);
    assert!(PersonalData::from_bytes(&bytes[..571]).is_err());
    let mut store = PersonalStore::cleared()?;
    for id in [0, 3, 304] {
        let person = store
            .get(id)
            .ok_or_else(|| std::io::Error::other("missing initialized person"))?;
        assert_eq!(person.to_bytes(), [0; 0x23c]);
    }
    assert!(store.get(305).is_none());
    assert!(store.get_mut(u32::MAX).is_none());
    Ok(())
}
#[test]
fn synthetic_personal_record_preserves_inventory() -> std::io::Result<()> {
    let bytes = crate::common::equipment::person().to_bytes();
    let person = lycoris_engine::personal::PersonalData::from_bytes(&bytes)?;
    assert_eq!(person.to_bytes(), bytes);
    assert_eq!(person.ranking_key(), 17);
    assert_eq!(person.armor_model(), 9);
    assert_eq!(
        person
            .inventory
            .entries()
            .map(|item| item.item())
            .collect::<Vec<_>>(),
        [2, 5, 7, 9, 11]
    );
    let (index, item) = person
        .inventory
        .search(2, 0)
        .ok_or_else(|| std::io::Error::other("fixture item absent"))?;
    assert_eq!(index, 0);
    assert_eq!(item.0, [2, 0, 5, 0x81]);
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_TEST_PERSONAL_RECORD pointing to a local personal-data record"]
fn local_personal_record_preserves_every_byte() -> std::io::Result<()> {
    let path = std::env::var_os("LYCORIS_TEST_PERSONAL_RECORD")
        .ok_or_else(|| std::io::Error::other("LYCORIS_TEST_PERSONAL_RECORD is not set"))?;
    let bytes = std::fs::read(path)?;
    assert_eq!(bytes.len(), lycoris_engine::personal::PERSONAL_BYTES);
    let person = PersonalData::from_bytes(&bytes)?;
    assert_eq!(person.to_bytes().as_slice(), bytes.as_slice());
    Ok(())
}

#[test]
fn personal_store_digest_is_cached_content_and_every_mutation_invalidates_it() -> std::io::Result<()>
{
    let mut store = PersonalStore::cleared()?;
    let cleared = *store.digest();
    assert_eq!(cleared, direct_digest(&store));
    assert_eq!(store.digest(), &cleared, "a read reuses the cached digest");

    // The cache is not logical state: a clone compares equal whether or not
    // either side has populated it.
    let untouched = store.clone();
    assert_eq!(store, untouched);

    let record = store
        .get_mut(304)
        .ok_or_else(|| std::io::Error::other("missing final record"))?;
    record.prefix_mut()[0x83] = 0x80;
    let changed_prefix = *store.digest();
    assert_eq!(changed_prefix, direct_digest(&store));
    assert_ne!(changed_prefix, cleared, "the final prefix byte enters");

    let record = store
        .get_mut(304)
        .ok_or_else(|| std::io::Error::other("missing final record"))?;
    record.inventory.second[99].0[3] = 0x7f;
    let changed_inventory = *store.digest();
    assert_eq!(changed_inventory, direct_digest(&store));
    assert_ne!(
        changed_inventory, changed_prefix,
        "the final inventory byte enters"
    );

    // Restoring exact logical content restores the exact content digest. This
    // also proves that cache population and invalidation do not enter equality
    // or the digest itself.
    store = untouched.clone();
    assert_eq!(store.digest(), &cleared);
    assert_eq!(store, untouched);
    Ok(())
}
