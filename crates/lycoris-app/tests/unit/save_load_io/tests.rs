use super::*;

struct StorageFixture(std::path::PathBuf);

impl StorageFixture {
    fn new() -> io::Result<Self> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let base = workspace.join("target").join("save-storage-tests");
        std::fs::create_dir_all(&base)?;
        let path = base.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for StorageFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn region_storage_isolated_slots_never_fall_back_to_flat_or_other_region_files() -> io::Result<()> {
    use lycoris_core::GameBuild;
    let fixture = StorageFixture::new()?;
    let root = fixture.0.join("Lycoris Hearts").join("saves");
    std::fs::create_dir_all(&root)?;
    let unclassified = root.join("slot-03.lycorissave");
    std::fs::write(&unclassified, b"unclassified legacy save")?;
    let english = store_for_build(&root, GameBuild::Usa)?;
    let japanese = store_for_build(&root, GameBuild::Japan)?;
    assert_eq!(english.directory(), root.join("eng"));
    assert_eq!(japanese.directory(), root.join("jpn"));
    assert!(english.list_slots()?.is_empty());
    assert!(japanese.list_slots()?.is_empty());
    let state = lycoris_engine::game_state::PersistentGameState::blank()?;
    assert_eq!(
        english.save(3, GameBuild::Usa, &state, 123, SaveDecision::SaveIfEmpty)?,
        SaveOutcome::Saved
    );
    assert_eq!(
        japanese.load(3).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(japanese.list_slots()?.is_empty());
    assert_eq!(
        japanese.save(3, GameBuild::Japan, &state, 456, SaveDecision::SaveIfEmpty)?,
        SaveOutcome::Saved
    );
    assert_eq!(english.load(3)?.playtime, 123);
    // Even manually copying a slot across directories cannot cross editions.
    let regular = SaveStore::new(fixture.0.join("Lycoris Tales/saves/eng"));
    regular.save(1, GameBuild::Usa, &state, 99, SaveDecision::SaveIfEmpty)?;
    std::fs::copy(regular.slot_path(1)?, english.slot_path(2)?)?;
    std::fs::copy(english.slot_path(3)?, regular.slot_path(2)?)?;
    assert!(english.load(2).is_err());
    assert!(regular.load(2).is_err());
    assert_eq!(regular.load(1)?.playtime, 99);
    assert_eq!(japanese.load(3)?.playtime, 456);
    assert_eq!(
        english.save(3, GameBuild::Usa, &state, 789, SaveDecision::SaveIfEmpty)?,
        SaveOutcome::NeedsOverwrite
    );
    assert_eq!(english.load(3)?.playtime, 123);
    assert_eq!(std::fs::read(&unclassified)?, b"unclassified legacy save");
    Ok(())
}

#[test]
fn final_mix_native_slots_are_isolated_and_keep_their_summary() -> io::Result<()> {
    use lycoris_core::GameBuild;
    use lycoris_engine::normal_save_native::{NativeSaveMetadata, encode_for_build};
    use lycoris_formats::save::SaveEncoding;
    let fixture = StorageFixture::new()?;
    let mut state = lycoris_engine::game_state::PersistentGameState::blank()?;
    state.config.set_current_character(1);
    state.config.set_party([1, 0, 0, 0, 0]);
    state.config.set_field_map_and_stand(150, 3);
    let meta = NativeSaveMetadata {
        slot: 1,
        playtime: 9876,
        timestamp: native_save_timestamp_utc()?,
        bgm_bank: 2,
        bgm_bank2_track: 17,
        place: None,
    };
    for build in [GameBuild::Usa, GameBuild::Japan] {
        let store = store_for_build(&fixture.0, build)?;
        let payload = encode_for_build(&state, &meta, build, &mut 123, SaveEncoding::Native)?;
        store.save_native(1, &payload, SaveDecision::SaveIfEmpty)?;
        let bytes = std::fs::read(store.slot_path(1)?)?;
        assert!(bytes.ends_with(&payload));
        assert!(lycoris_engine::normal_save::decode(&bytes).is_err());
        assert_eq!(store.load(1)?.playtime, meta.playtime);
        assert!(matches!(
            store.list_slots()?.as_slice(),
            [SlotStatus::Ready(_)]
        ));
        std::fs::write(store.slot_path(2)?, &payload)?;
        assert!(store.load(2).is_err());
        store.save_native(1, &payload, SaveDecision::ConfirmOverwrite)?;
        assert_eq!(store.load(1)?.build, build);
    }
    Ok(())
}

#[test]
fn region_storage_rejects_unidentified_sources_without_creating_directories() -> io::Result<()> {
    let fixture = StorageFixture::new()?;
    let root = fixture.0.join("saves");
    for build in [
        lycoris_core::GameBuild::Unknown,
        lycoris_core::GameBuild::Debug,
    ] {
        assert_eq!(
            store_for_build(&root, build).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert!(!root.exists());
    Ok(())
}

#[test]
fn disconnected_job_reports_original_sequence_and_releases_busy_state() {
    let (sender, receiver) = mpsc::sync_channel(1);
    let mut owner = SaveLoadIo::new(SaveStore::new("unused-save-io-test"));
    owner.pending = Some(Pending {
        sequence: 91,
        receiver,
    });
    assert!(owner.poll().is_none());
    assert_eq!(
        owner.start(92, Operation::Catalog).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(owner.pending_sequence(), Some(91));
    drop(sender);
    let reply = owner.poll().expect("disconnection completion");
    assert_eq!(reply.sequence, 91);
    assert_eq!(reply.result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(owner.pending_sequence(), None);
    assert!(owner.poll().is_none());
}

#[test]
fn unconsumed_completion_cannot_be_replaced() {
    let (sender, receiver) = mpsc::sync_channel(1);
    sender
        .send(Ok(Output::Saved(SaveOutcome::NeedsOverwrite)))
        .unwrap();
    let mut owner = SaveLoadIo::new(SaveStore::new("unused-save-io-test"));
    owner.pending = Some(Pending {
        sequence: 17,
        receiver,
    });
    assert_eq!(
        owner
            .start(18, Operation::Load { slot: 1 })
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    let reply = owner.poll().unwrap();
    assert_eq!(reply.sequence, 17);
    assert!(matches!(
        reply.result,
        Ok(Output::Saved(SaveOutcome::NeedsOverwrite))
    ));
    assert!(owner.poll().is_none());
}

#[test]
fn hearts_slot_travels_alone_and_ignores_stale_companions() -> io::Result<()> {
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        combat::{kh2_abilities::Ability, kh2_combo::Keyblades, kh2_magic::Mp},
        inventory::ItemInfo,
        keyblade_save::{self, SORA_MODEL, SaveEquipment},
        normal_save::SlotExtras,
        normal_save_native::{NativeSaveMetadata, encode_for_build},
    };
    use lycoris_formats::save::SaveEncoding;
    use std::fs;
    let fixture = StorageFixture::new()?;
    let equipment = SaveEquipment {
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
    };
    let mut state = lycoris_engine::game_state::PersistentGameState::blank()?;
    state.config.set_current_character(1);
    state.config.set_party([1, 0, 0, 0, 0]);
    state.config.set_field_map_and_stand(150, 3);
    let mut flags = state.flags.clone();
    flags.set(7644, true);
    state.update_script_domains(&flags, state.global_values);
    let jack = state.people.get_mut(1).unwrap();
    jack.set_armor_model(SORA_MODEL);
    jack.inventory.first[0] = ItemInfo([33, 0, 1, 1]);
    let [lo, hi] = keyblade_save::SORA_ARMOR[2].to_le_bytes();
    jack.inventory.second[0] = ItemInfo([lo, hi, 1, 1]);
    let baseline = *state.people.digest();
    let jack = state.people.get_mut(1).unwrap();
    jack.inventory.first[1..].fill(ItemInfo([7, 0, 1, 0]));
    jack.inventory.second[1..].fill(ItemInfo([82, 0, 1, 0]));
    jack.inventory.first[19] = ItemInfo([8, 0, 99, 0]);
    jack.inventory.second[199] = ItemInfo([34, 0, 1, 1]);
    let other = state.people.get_mut(2).unwrap();
    other.inventory.second.fill(ItemInfo([82, 0, 1, 0]));
    other.inventory.second[199] = ItemInfo([85, 0, 99, 0]);
    assert_ne!(*state.people.digest(), baseline);
    state.kh2_abilities.raise(Ability::Guard);
    state.kh2_mp = Some(Mp {
        mp: 17,
        ..Mp::full(120)
    });
    assert!(state.kh2_shortcuts.step(0, true));
    let meta = NativeSaveMetadata {
        slot: 1,
        playtime: 9876,
        timestamp: native_save_timestamp_utc()?,
        bgm_bank: 2,
        bgm_bank2_track: 17,
        place: None,
    };
    for build in [GameBuild::Usa, GameBuild::Japan] {
        let store = store_for_build(&fixture.0, build)?;
        let payload = encode_for_build(&state, &meta, build, &mut 123, SaveEncoding::Native)?;
        let extras = SlotExtras::from_state(&state, "finalmix-combo\t0.3\n".into());
        store.save_native_with_extras(1, &payload, SaveDecision::SaveIfEmpty, &extras)?;
        assert_eq!(fs::read_dir(store.directory())?.count(), 1);
        let path = store.slot_path(1)?;
        let original = fs::read(&path)?;
        let verify = |slot| -> io::Result<()> {
            let (loaded, mods) = store.load_with_mods(slot, Some(&equipment))?;
            assert_eq!(mods.as_deref(), Some(extras.mods.as_str()));
            assert_eq!(loaded.state.kh2_mp, extras.mp);
            assert_eq!(loaded.state.kh2_abilities, extras.abilities);
            assert_eq!(loaded.state.kh2_shortcuts, extras.shortcuts);
            let restored = loaded.state.people.get(1).unwrap();
            assert_eq!(restored.armor_model(), SORA_MODEL);
            assert_eq!(restored.inventory, state.people.get(1).unwrap().inventory);
            assert_eq!(
                loaded.state.people.get(2).unwrap().inventory,
                state.people.get(2).unwrap().inventory
            );
            assert_eq!(restored.inventory.entries().count(), 220);
            Ok(())
        };
        verify(1)?;
        let catalog = store.list_slots_with_equipment(Some(&equipment))?;
        assert!(
            matches!(&catalog[0],SlotStatus::Ready(row) if row.party[0]==1 | ((SORA_MODEL as u32)<<24))
        );
        store.save_with_mods(
            2,
            build,
            &state,
            9876,
            SaveDecision::SaveIfEmpty,
            extras.mods.clone(),
        )?;
        verify(2)?;
        // A v1 fixture with substituted equipment and its old mapping.
        assert!(original.ends_with(&payload));
        let mut legacy_state = state.clone();
        let jack = legacy_state.people.get_mut(1).unwrap();
        jack.inventory.first[0] = ItemInfo([81, 0, 1, 1]);
        jack.inventory.second[0] = ItemInfo([65, 1, 1, 1]);
        jack.set_armor_model(9);
        let old = encode_for_build(&legacy_state, &meta, build, &mut 123, SaveEncoding::Native)?;
        fs::write(&path, [b"LYCOFM\0\x01".as_slice(), &old].concat())?;
        fs::write(
            store.keyblades_path(1)?,
            [
                b"KBL1".as_slice(),
                &[1, 0, 0, 0, 33, 0, 1, 0, 10, 0, lo, hi],
            ]
            .concat(),
        )?;
        fs::write(store.mp_path(1)?, Mp::full(42).to_bytes())?;
        let (legacy, mods) = store.load_with_mods(1, Some(&equipment))?;
        assert!(mods.is_none());
        let inventory = &legacy.state.people.get(1).unwrap().inventory;
        assert_eq!(
            (inventory.special_count(), inventory.normal_count()),
            (10, 100)
        );
        assert_eq!(inventory.first[0].item(), 33);
        assert_eq!(inventory.second[0].item(), keyblade_save::SORA_ARMOR[2]);
        assert_eq!(legacy.state.kh2_mp, Some(Mp::full(42)));
        assert_eq!(
            legacy.state.people.get(1).unwrap().armor_model(),
            SORA_MODEL
        );
        store.save_native_with_extras(1, &payload, SaveDecision::ConfirmOverwrite, &extras)?;
        verify(1)?;
        assert_eq!(
            store.save_native(1, &payload, SaveDecision::Cancel)?,
            SaveOutcome::Cancelled
        );
        assert_eq!(fs::read(&path)?, original);
        let mut corrupt = original;
        corrupt[45] ^= 1;
        fs::write(&path, corrupt)?;
        assert!(store.load(1).is_err());
        assert!(matches!(
            store.list_slots()?[0],
            SlotStatus::Damaged { slot: 1, .. }
        ));
    }
    Ok(())
}
