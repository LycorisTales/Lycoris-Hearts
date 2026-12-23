use super::*;
use crate::{
    game_state::ConfigState,
    inventory::ItemInfo,
    normal_save_native::{NativeSaveMetadata, NativeSaveTimestamp, encode},
    personal::PersonalStore,
};

fn equipment() -> SaveEquipment {
    SaveEquipment {
        sora_armor: true,
        legacy_weapon: 81,
        keyblades: Keyblades {
            class: 9,
            set: 9,
            outfit_set: 10,
            first_item: 33,
            last_item: 80,
            base_class: 1,
        },
    }
}

fn state() -> io::Result<PersistentGameState> {
    let mut config = ConfigState::cleared()?;
    config.set_current_character(1);
    config.set_party([1, 0, 0, 0, 0]);
    let mut state = PersistentGameState {
        flags: config.flags(),
        global_values: config.global_values(),
        config,
        people: PersonalStore::cleared()?,
        kh2_abilities: Default::default(),
        kh2_mp: None,
        kh2_shortcuts: Default::default(),
    };
    let jack = &mut state.people.get_mut(1).unwrap().inventory;
    jack.first[0] = ItemInfo([33, 0, 1, 1]);
    jack.second[0] = ItemInfo([34, 0, 1, 0]);
    jack.second[1] = ItemInfo([82, 0, 1, 0]);
    Ok(state)
}

fn metadata() -> NativeSaveMetadata {
    NativeSaveMetadata {
        slot: 1,
        playtime: 60,
        timestamp: NativeSaveTimestamp {
            year: 2026,
            month: 11,
            day: 29,
            hour: 12,
            minute: 0,
            second: 0,
        },
        bgm_bank: 0,
        bgm_bank2_track: 0,
        place: None,
    }
}

#[test]
fn a_save_holds_the_fallback_and_the_mod_puts_the_keyblades_back() -> io::Result<()> {
    let mut random = 7;
    let payload = encode(&state()?, &metadata(), &mut random, SaveEncoding::Native)?;
    let (saved, entries) = to_fallback(&payload, &equipment())?;
    assert_eq!(
        entries,
        [
            KeybladeEntry {
                person: 1,
                entry: 0,
                item: 33
            },
            KeybladeEntry {
                person: 1,
                entry: 10,
                item: 34
            }
        ]
    );
    // Without the mod the slot is an ordinary save with the fallback weapon,
    // still equipped.
    let mut loaded = crate::normal_save::decode(&saved)?;
    let jack = &loaded.state.people.get(1).unwrap().inventory;
    assert_eq!(jack.first[0].item(), 81);
    assert!(jack.first[0].equipped());
    assert_eq!(jack.second[0].item(), 81);
    assert_eq!(jack.second[1].item(), 82);
    assert_eq!(from_bytes(&to_bytes(&entries))?, entries);
    restore(&mut loaded.state, &entries, &equipment());
    let jack = &loaded.state.people.get(1).unwrap().inventory;
    assert_eq!(jack.first[0].item(), 33);
    assert!(jack.first[0].equipped());
    assert_eq!(jack.second[0].item(), 34);
    assert_eq!(jack.second[1].item(), 82);
    Ok(())
}

#[test]
fn a_save_without_keyblades_is_unchanged_and_a_moved_entry_is_left_alone() -> io::Result<()> {
    let mut plain = state()?;
    let jack = &mut plain.people.get_mut(1).unwrap().inventory;
    jack.first[0] = ItemInfo([81, 0, 1, 1]);
    jack.second[0] = ItemInfo([82, 0, 1, 0]);
    let mut random = 7;
    let payload = encode(&plain, &metadata(), &mut random, SaveEncoding::Native)?;
    let (saved, entries) = to_fallback(&payload, &equipment())?;
    assert!(entries.is_empty());
    assert_eq!(saved, payload);
    // An entry no longer holding the fallback weapon keeps what it holds.
    let entry = KeybladeEntry {
        person: 1,
        entry: 10,
        item: 33,
    };
    restore(&mut plain, &[entry], &equipment());
    assert_eq!(plain.people.get(1).unwrap().inventory.second[0].item(), 82);
    Ok(())
}

#[test]
fn sora_armor_restores_only_the_worn_model_and_only_with_the_pack() -> io::Result<()> {
    for worn in [None, Some(0), Some(1), Some(2)] {
        let mut current = state()?;
        let jack = current.people.get_mut(1).unwrap();
        jack.set_armor_model(if worn.is_some() { SORA_MODEL } else { 37 });
        for (i, item) in SORA_ARMOR.into_iter().enumerate() {
            let [lo, hi] = item.to_le_bytes();
            jack.inventory.second[i + 2] = ItemInfo([lo, hi, 1, u8::from(worn == Some(i))]);
        }
        let payload = encode(&current, &metadata(), &mut 7, SaveEncoding::Native)?;
        let (saved, entries) = to_fallback(&payload, &equipment())?;
        let entries = from_bytes(&to_bytes(&entries))?;
        let mut loaded = crate::normal_save::decode(&saved)?;
        let expected = if worn.is_some() { MODEL_FALLBACK } else { 37 };
        assert_eq!(
            TitleSave::decode(&saved)?.bytes()[save::SUMMARY_PARTY_OFFSET + 3],
            expected
        );
        let mut old = equipment();
        old.sora_armor = false;
        restore(&mut loaded.state, &entries, &old);
        let jack = loaded.state.people.get(1).unwrap();
        assert_eq!(jack.armor_model(), expected);
        assert!(
            jack.inventory.second[2..5]
                .iter()
                .all(|slot| slot.item() == ARMOR_FALLBACK)
        );
        restore(&mut loaded.state, &entries, &equipment());
        let jack = loaded.state.people.get(1).unwrap();
        let original = current.people.get(1).unwrap();
        assert_eq!(jack.inventory, original.inventory);
        assert_eq!(jack.armor_model(), original.armor_model());
    }
    Ok(())
}

#[test]
fn reopened_catalog_uses_equipped_armor_and_preserves_native_saves() -> io::Result<()> {
    use crate::normal_save::{SaveDecision, SaveStore, SlotStatus};
    let dir = std::env::temp_dir().join(format!(
        "lycoris-portrait-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir)?;
    let store = SaveStore::new(&dir);
    for (i, item) in SORA_ARMOR.into_iter().chain([ARMOR_FALLBACK]).enumerate() {
        let mut current = state()?;
        current.config.set_party([2, 1, 0, 0, 0]);
        let jack = current.people.get_mut(1).unwrap();
        jack.set_armor_model(if item == ARMOR_FALLBACK {
            MODEL_FALLBACK
        } else {
            SORA_MODEL
        });
        for (index, number) in [item, SORA_ARMOR[0]].into_iter().enumerate() {
            let [lo, hi] = number.to_le_bytes();
            jack.inventory.second[index + 2] = ItemInfo([lo, hi, 1, u8::from(index == 0)]);
        }
        let mut meta = metadata();
        let slot = i as u8 + 1;
        meta.slot = slot.into();
        let payload = encode(&current, &meta, &mut 7, SaveEncoding::Native)?;
        let (saved, entries) = to_fallback(&payload, &equipment())?;
        store.save_native(slot, &saved, SaveDecision::SaveIfEmpty)?;
        store.save_keyblades(slot, &entries)?;
    }
    let plain = store.list_slots()?;
    assert_eq!(plain.len(), 4);
    let reopened = SaveStore::new(&dir).list_slots_with_equipment(Some(&equipment()))?;
    for (i, (native, shown)) in plain.iter().zip(&reopened).enumerate() {
        let (SlotStatus::Ready(native), SlotStatus::Ready(shown)) = (native, shown) else {
            panic!("damaged")
        };
        assert_eq!(native.party[1], JACK_FALLBACK);
        let mut expected = native.clone();
        if i < 3 {
            expected.party[1] = 1 | (u32::from(SORA_MODEL) << 24);
        }
        assert_eq!(shown, &expected);
    }
    store.save_keyblades(1, &[])?;
    std::fs::write(store.keyblades_path(2)?, b"bad")?;
    let missing = store.list_slots_with_equipment(Some(&equipment()))?;
    assert_eq!(&missing[..2], &plain[..2]);
    assert_eq!(store.list_slots()?, plain);
    for slot in 1..=4 {
        store.save_keyblades(slot, &[])?;
        std::fs::remove_file(store.slot_path(slot)?)?;
    }
    std::fs::remove_dir(dir)?;
    Ok(())
}

#[test]
fn every_keyblade_row_round_trips() -> io::Result<()> {
    let mut all = state()?;
    let jack = &mut all.people.get_mut(1).unwrap().inventory;
    jack.first[0] = ItemInfo([56, 0, 1, 1]);
    for (slot, item) in (33u16..=56).enumerate() {
        let [low, high] = item.to_le_bytes();
        jack.second[slot] = ItemInfo([low, high, 1, 0]);
    }
    let mut random = 7;
    let payload = encode(&all, &metadata(), &mut random, SaveEncoding::Native)?;
    let (saved, entries) = to_fallback(&payload, &equipment())?;
    assert_eq!(entries.len(), 25);
    let mut loaded = crate::normal_save::decode(&saved)?;
    let jack = &loaded.state.people.get(1).unwrap().inventory;
    assert!(jack.second[..24].iter().all(|entry| entry.item() == 81));
    restore(&mut loaded.state, &entries, &equipment());
    let jack = &loaded.state.people.get(1).unwrap().inventory;
    assert_eq!(jack.first[0].item(), 56);
    assert!(jack.first[0].equipped());
    assert!(
        (33u16..=56)
            .zip(&jack.second)
            .all(|(item, entry)| entry.item() == item)
    );
    Ok(())
}
