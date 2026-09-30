use lycoris_core::GameBuild;
use lycoris_engine::{
    game_state::{CONFIG_BYTES, ConfigState, PersistentGameState, ReturnLocation},
    inventory::ItemInfo,
    normal_save::{SaveDecision, SaveOutcome, SaveStore, SlotStatus},
};
use std::{
    fs, io,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);
impl TestDir {
    fn new() -> io::Result<Self> {
        let path = std::env::temp_dir().join(format!(
            "lycoris-normal-save-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn representative_state() -> io::Result<PersistentGameState> {
    let mut state = PersistentGameState::blank()?;
    let mut config = vec![0; CONFIG_BYTES];
    config[0x84c..0x84e].copy_from_slice(&802u16.to_le_bytes());
    config[0x84e..0x850].copy_from_slice(&7u16.to_le_bytes());
    config[0x860] = 0xa5;
    state.config = ConfigState::from_bytes(&config)?;
    state.config.set_current_character(1);
    state.config.set_party([1, 42, 0, 0, 0]);
    state.config.set_field_map_and_stand(150, 3);

    state.flags.set(8191, true);
    state.flags.set(930, true);
    state.global_values[0] = 0xfedc_ba98;
    state.global_values[255] = 0x1234_5678;
    let flags = state.flags.clone();
    state.update_script_domains(&flags, state.global_values);
    state.config.set_return_location(ReturnLocation {
        map: 754,
        position: [17, -3, 55],
    });
    for index in 247..=250 {
        let offset = 0x410 + index * 4;
        state.global_values[index] =
            u32::from_le_bytes(state.config.bytes()[offset..offset + 4].try_into().unwrap());
    }
    let jack = state.people.get_mut(1).unwrap();
    jack.set_money(123_456);
    jack.prefix_mut()[0x10] = 0x10;
    jack.inventory.first[0] = ItemInfo([0x52, 0x00, 0x03, 0x80]);
    state.people.get_mut(304).unwrap().prefix_mut()[0x83] = 0x7b;
    Ok(state)
}

#[test]
fn save_round_trip_keeps_game_domains_and_startup_script() -> io::Result<()> {
    let temp = TestDir::new()?;
    let store = SaveStore::new(&temp.0);
    let state = representative_state()?;
    assert_eq!(
        store.save(
            3,
            GameBuild::Usa,
            &state,
            0x89ab_cdef,
            SaveDecision::SaveIfEmpty
        )?,
        SaveOutcome::Saved
    );
    let loaded = store.load(3)?;
    assert_eq!(loaded.build, GameBuild::Usa);
    assert_eq!(loaded.playtime, 0x89ab_cdef);
    assert_eq!(loaded.state.flags, state.flags);
    assert_eq!(loaded.state.global_values, state.global_values);
    assert_eq!(
        &loaded.state.config.bytes()[0x84c..0x850],
        &[0x22, 0x03, 7, 0]
    );
    assert_eq!(
        loaded.state.config.return_location(),
        state.config.return_location()
    );
    assert_eq!(loaded.state.people, state.people);
    assert!(
        matches!(&store.list_slots()?[..], [SlotStatus::Ready(summary)]
        if summary.slot == 3 && summary.map == 150 && summary.current_character == 1)
    );
    Ok(())
}

#[test]
fn cancel_refusal_and_overwrite_have_explicit_results() -> io::Result<()> {
    let temp = TestDir::new()?;
    let store = SaveStore::new(&temp.0);
    let original = representative_state()?;
    assert_eq!(
        store.save(4, GameBuild::Usa, &original, 1, SaveDecision::Cancel)?,
        SaveOutcome::Cancelled
    );
    assert!(!store.slot_path(4)?.exists());
    store.save(4, GameBuild::Usa, &original, 1, SaveDecision::SaveIfEmpty)?;
    let original_bytes = fs::read(store.slot_path(4)?)?;
    let mut replacement = original.clone();
    replacement.global_values[12] = 99;
    let flags = replacement.flags.clone();
    replacement.update_script_domains(&flags, replacement.global_values);
    assert_eq!(
        store.save(
            4,
            GameBuild::Usa,
            &replacement,
            2,
            SaveDecision::SaveIfEmpty
        )?,
        SaveOutcome::NeedsOverwrite
    );
    assert_eq!(
        store.save(4, GameBuild::Usa, &replacement, 2, SaveDecision::Cancel)?,
        SaveOutcome::Cancelled
    );
    assert_eq!(fs::read(store.slot_path(4)?)?, original_bytes);
    assert_eq!(
        store.save(
            4,
            GameBuild::Usa,
            &replacement,
            2,
            SaveDecision::ConfirmOverwrite
        )?,
        SaveOutcome::Saved
    );
    assert_eq!(store.load(4)?.state.global_values[12], 99);
    assert_eq!(store.load(4)?.playtime, 2);
    assert!(!temp.0.read_dir()?.any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")
    }));
    Ok(())
}

#[test]
fn regional_native_saves_round_trip_through_storage_and_catalog() -> io::Result<()> {
    use lycoris_engine::normal_save_native::{
        NativeSaveMetadata, NativeSaveTimestamp, encode_for_build,
    };
    use lycoris_formats::save::{SaveEncoding, SaveLayout, TitleSave};

    let mut state = representative_state()?;
    state.people.get_mut(1).unwrap().prefix_mut()[0x25] = 42;
    state.people.get_mut(1).unwrap().set_armor_model(3);
    let metadata = NativeSaveMetadata {
        slot: 1,
        playtime: 9876,
        timestamp: NativeSaveTimestamp {
            year: 2026,
            month: 9,
            day: 29,
            hour: 12,
            minute: 34,
            second: 56,
        },
        bgm_bank: 2,
        bgm_bank2_track: 17,
    };
    for build in [GameBuild::Usa, GameBuild::Japan] {
        let directory = TestDir::new()?;
        let store = SaveStore::new(&directory.0);
        let mut first_loaded = None;
        for (slot, encoding) in [(1, SaveEncoding::Native), (2, SaveEncoding::Plaintext)] {
            let payload = encode_for_build(&state, &metadata, build, &mut 123, encoding)?;
            assert_eq!(
                payload.len(),
                SaveLayout::for_build(build).unwrap().total_size
            );
            assert_eq!(
                store.save_native(slot, &payload, SaveDecision::SaveIfEmpty)?,
                SaveOutcome::Saved
            );
            assert_eq!(fs::read(store.slot_path(slot)?)?, payload);
            let loaded = store.load(slot)?;
            assert_eq!(loaded.build, build);
            assert_eq!(loaded.playtime, metadata.playtime);
            assert!(loaded.native_header_crc.is_some());
            assert_eq!(loaded.state.config.field_map_and_stand(), (150, 3));
            assert_eq!(loaded.state.people.get(1).unwrap().money(), 123_456);
            assert_eq!(
                loaded.state.people.get(1).unwrap().inventory,
                state.people.get(1).unwrap().inventory
            );
            assert_eq!(loaded.state.people.get(304).unwrap().prefix()[0x83], 0x7b);
            if let Some(first) = &first_loaded {
                assert_eq!(&loaded, first);
            } else {
                first_loaded = Some(loaded);
            }
            let image = TitleSave::decode_with_encoding(&payload, encoding)?;
            assert_eq!(image.build(), build);
            assert_eq!(image.reencode(encoding), payload);

            let mut damaged = payload.clone();
            damaged[0x100] ^= 1;
            assert!(
                store
                    .save_native(slot, &damaged, SaveDecision::ConfirmOverwrite)
                    .is_err()
            );
            assert_eq!(fs::read(store.slot_path(slot)?)?, payload);
        }
        let catalog = store.list_slots()?;
        assert_eq!(catalog.len(), 2);
        for entry in catalog {
            let SlotStatus::Ready(summary) = entry else {
                panic!("validated regional save must have a catalog entry");
            };
            assert_eq!(summary.build, build);
            assert_eq!(summary.playtime, metadata.playtime);
            assert_eq!(summary.level, 42);
            assert_eq!(summary.party[0], 0x0300_0001);
        }
        let mut damaged = fs::read(store.slot_path(1)?)?;
        damaged[0x100] ^= 1;
        fs::write(store.slot_path(3)?, &damaged)?;
        assert!(store.load(3).is_err());
        assert!(
            store
                .list_slots()?
                .iter()
                .any(|entry| { matches!(entry, SlotStatus::Damaged { slot: 3, .. }) })
        );
        damaged.pop();
        assert!(
            store
                .save_native(4, &damaged, SaveDecision::SaveIfEmpty)
                .is_err()
        );
        assert!(!store.slot_path(4)?.exists());
    }
    Ok(())
}

#[test]
fn corruption_version_and_host_errors_are_not_empty_slots() -> io::Result<()> {
    let temp = TestDir::new()?;
    let store = SaveStore::new(&temp.0);
    let state = representative_state()?;
    store.save(7, GameBuild::Usa, &state, 3, SaveDecision::SaveIfEmpty)?;
    let path = store.slot_path(7)?;
    let mut bytes = fs::read(&path)?;
    bytes[64 + 0x84c] ^= 1;
    fs::write(&path, &bytes)?;
    assert_eq!(
        store.load(7).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(matches!(
        &store.list_slots()?[..],
        [SlotStatus::Damaged { slot: 7, .. }]
    ));
    bytes[64 + 0x84c] ^= 1;
    bytes[12..16].copy_from_slice(&2u32.to_le_bytes());
    fs::write(&path, &bytes)?;
    assert_eq!(
        store.load(7).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(store.load(8).unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(
        store.slot_path(100).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    let blocked = SaveStore::new(temp.0.join("not-a-directory"));
    fs::write(blocked.directory(), b"x")?;
    assert!(
        blocked
            .save(1, GameBuild::Usa, &state, 0, SaveDecision::SaveIfEmpty)
            .is_err()
    );
    Ok(())
}

#[test]
fn native_signature_collision_still_loads_as_encoded_data() -> io::Result<()> {
    use lycoris_formats::save::{SaveEncoding, SaveLayout, TitleSave, seal_checksums};
    for build in [GameBuild::Usa, GameBuild::Japan] {
        let layout = SaveLayout::for_build(build).unwrap();
        let mut plain = vec![0; layout.total_size];
        plain[0x40..0x44].copy_from_slice(&0x5253_7364u32.to_le_bytes());
        plain[0x44..0x48].copy_from_slice(&5u32.to_le_bytes());
        // Make the XOR key zero at word 16: the encoded signature then looks
        // like plaintext, while the rest of the payload remains scrambled.
        let seed = 0u32.wrapping_sub(16u32.wrapping_mul(0x04c1_1db7));
        plain[0x70..0x74].copy_from_slice(&seed.to_le_bytes());
        seal_checksums(&mut plain)?;
        let encoded = TitleSave::decode_with_encoding(&plain, SaveEncoding::Plaintext)?
            .reencode(SaveEncoding::Native);
        assert_eq!(&encoded[0x40..0x44], &plain[0x40..0x44]);
        assert!(TitleSave::decode_with_encoding(&encoded, SaveEncoding::Plaintext).is_err());
        let directory = TestDir::new()?;
        let store = SaveStore::new(&directory.0);
        assert_eq!(
            store.save_native(1, &encoded, SaveDecision::SaveIfEmpty)?,
            SaveOutcome::Saved
        );
        assert_eq!(store.load(1)?.build, build);
        assert!(
            matches!(&store.list_slots()?[..], [SlotStatus::Ready(summary)] if summary.build == build)
        );
    }
    Ok(())
}
#[test]
fn inconsistent_config_alias_is_rejected_before_any_file_write() -> io::Result<()> {
    let temp = TestDir::new()?;
    let store = SaveStore::new(&temp.0);
    let mut state = representative_state()?;
    state.global_values[249] ^= 1;
    assert_eq!(
        store
            .save(2, GameBuild::Usa, &state, 0, SaveDecision::SaveIfEmpty)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!store.slot_path(2)?.exists());
    let valid = representative_state()?;
    store.save(2, GameBuild::Usa, &valid, 8, SaveDecision::SaveIfEmpty)?;
    let old_bytes = fs::read(store.slot_path(2)?)?;
    assert_eq!(
        store
            .save(2, GameBuild::Usa, &state, 9, SaveDecision::ConfirmOverwrite)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(fs::read(store.slot_path(2)?)?, old_bytes);
    Ok(())
}
#[test]
fn live_field_capture_uses_current_map_and_hero_pose() -> io::Result<()> {
    use lycoris_engine::{
        actors::CreateOutcome,
        game_state::SessionSeed,
        placement::{Posture, Vector3},
        playtime::PlayTime,
        world::application::ProcessTask,
        world::{PlaybackPolicy, World},
    };
    use std::sync::Arc;

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let SessionSeed::Ready(mut seed) =
        SessionSeed::blank(GameBuild::Usa, "save-test".into(), Arc::from(vec![0u8; 28]))?
    else {
        unreachable!()
    };
    seed.state = representative_state()?;
    seed.state.set_hero_speed_setting(37);
    for character in [1, 304] {
        let person = seed.state.people.get_mut(character).unwrap();
        for (offset, value) in [(0, 150i32), (4, 100), (8, 75), (12, 999)] {
            person.prefix_mut()[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        for offset in [0x16, 0x1a, 0x1e, 0x22] {
            person.prefix_mut()[offset..offset + 2].copy_from_slice(&(-12i16).to_le_bytes());
        }
    }
    let live_people = seed.state.people.clone();
    world.install_session_seed(*seed);
    world.field_active = true;
    world.application.installed = true;
    world.application.records[0] = ProcessTask {
        status: 7,
        number: 2,
        task_present: true,
        task_ready_byte: 1,
        flags: 0,
    };
    world.map.displayed = Some(366);
    world.playtime = Some(PlayTime::new(111));
    let CreateOutcome::Created(hero_id) = world.actors.create(1, 0, None, 0)? else {
        panic!("hero actor not created")
    };
    let hero = world.actors.get_mut(hero_id).unwrap();
    hero.placement.position = Vector3::new(12.5, -3.0, 44.25);
    hero.placement.posture = Posture::from_yaw(1.25);
    hero.rotate
        .set_chara_posture_smooth(Posture::from_yaw(1.25));
    world.application.records[0].task_ready_byte = 0;
    assert_eq!(
        world.prepare_normal_save().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    world.application.records[0].task_ready_byte = 1;
    world.map.transition = Some(lycoris_engine::world::MapTransition {
        from_slot: 0,
        to_slot: 1,
        map: 366,
        started_tick: 1,
        fade_frames: 1,
        state: 1,
        flags: 0,
        script_file_wait_remaining: 0,
        saved_model_fast: false,
    });
    assert_eq!(
        world.prepare_normal_save().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    world.map.transition = None;
    let saved = world.capture_normal_save()?;
    assert_eq!(saved.playtime, 111);
    assert_eq!(saved.state.global_values[52], 0);
    assert_eq!(saved.state.config.hero_speed_setting(), 0);
    for character in [1, 304] {
        let p = saved.state.people.get(character).unwrap();
        assert_eq!(
            i32::from_le_bytes(p.prefix()[0..4].try_into().unwrap()),
            150,
            "USA final store preserves HP above unmodified base HP"
        );
        assert_eq!(&p.prefix()[8..12], &[0; 4]);
        for offset in [0x16, 0x1a, 0x1e, 0x22] {
            assert_eq!(&p.prefix()[offset..offset + 2], &[0; 2]);
        }
    }
    assert_eq!(
        world.session_seed.as_ref().unwrap().state.people,
        live_people
    );
    assert_eq!(saved.state.config.field_map_and_stand(), (366, 0));
    assert_eq!(saved.state.config.hero_position()[0], 12.5f32.to_bits());
    assert_eq!(saved.state.config.hero_position()[2], 44.25f32.to_bits());
    assert!((f32::from_bits(saved.state.config.hero_posture()[1]) - 1.25).abs() < 1.0e-5);
    assert_eq!(saved.state.config.hero_posture()[3], 0.0f32.to_bits());
    // The save-window getter uses local object position and the rotate
    // controller's target, even while the displayed world/current posture is
    // elsewhere. Its fourth Euler lane is undefined natively; host policy 0.
    let mut alternate = world.clone();
    let actor = alternate.actors.get_mut(hero_id).unwrap();
    actor.placement.position = Vector3::new(900.0, 800.0, 700.0);
    actor.placement.posture = Posture::from_yaw(-0.5);
    actor.attachment = Some(lycoris_engine::placement::Attachment::BackgroundRoot {
        name: [0; 16],
        transform: lycoris_engine::placement::AttachedTransform {
            local: lycoris_engine::placement::Placement {
                position: Vector3::new(-7.0, 2.5, 19.0),
                posture: Posture::from_yaw(0.25),
            },
            world: actor.placement,
            resolved: true,
            ..Default::default()
        },
    });
    actor
        .rotate
        .set_chara_posture_smooth(Posture::from_yaw(2.1));
    assert_ne!(actor.rotate.target, actor.rotate.current);
    let world_yaw = actor.placement.posture.yaw.to_bits();
    let local_yaw = actor.local_posture().yaw.to_bits();
    let alternate_save = alternate.capture_normal_save()?;
    let position = alternate_save.state.config.hero_position();
    assert_eq!(position[0], (-7.0f32).to_bits());
    assert_eq!(position[1], 2.5f32.to_bits());
    assert_eq!(position[2], 19.0f32.to_bits());
    assert_eq!(position[3], 1.0f32.to_bits());
    let posture = alternate_save.state.config.hero_posture();
    assert!((f32::from_bits(posture[1]) - 2.1).abs() < 1.0e-5);
    assert_ne!(posture[1], world_yaw);
    assert_ne!(posture[1], local_yaw);
    assert_eq!(posture[3], 0.0f32.to_bits());
    assert_eq!(saved.state.config.return_location().map, 754);
    assert_eq!(saved.state.config.startup_script(), Some((802, 7)));
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .field_map_and_stand(),
        (150, 3)
    );
    let before_admission = world.clone();
    let admitted = world.prepare_normal_save()?;
    assert_eq!(admitted, saved);
    assert_eq!(
        world.session_seed.as_ref().unwrap().state.people,
        live_people
    );
    assert_eq!(
        world.session_seed.as_ref().unwrap().state.global_values[52],
        37
    );
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .hero_speed_setting(),
        37
    );
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .field_map_and_stand(),
        (366, 0)
    );
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .hero_position()[0],
        12.5f32.to_bits()
    );
    assert_eq!(world.entry_context.map(), 366);
    assert_eq!(world.entry_context.stand(), 0);
    assert_eq!(world.entry_context.position[0].to_bits(), 12.5f32.to_bits());
    use lycoris_engine::normal_save_native::{NativeSaveRequest, NativeSaveTimestamp};
    use lycoris_formats::save::{SaveEncoding, TitleSave};
    world.audio.bgm_playing_bank = Some(2);
    world.audio.bgm[2].staged_music = Some(73);
    let request = NativeSaveRequest {
        slot: 99,
        timestamp: NativeSaveTimestamp {
            year: 2026,
            month: 9,
            day: 27,
            hour: 12,
            minute: 34,
            second: 56,
        },
        encoding: SaveEncoding::Native,
        bgm_state: world.native_save_bgm_state(),
    };
    let initial_seed = world.particles.random().parts().0.seed();
    let expected_seed = (0..53).fold(initial_seed, |seed, _| {
        seed.wrapping_mul(1664525).wrapping_add(1013904223)
    });
    let payload = world.encode_native_save(&request)?;
    assert_eq!(world.particles.random().parts().0.seed(), expected_seed);
    assert_eq!(world.faces.fast_random_state().seed(), expected_seed);
    let image = TitleSave::decode(&payload)?;
    assert_eq!(&image.bytes()[0x50..0x54], &99u32.to_le_bytes());
    assert_eq!(&image.bytes()[0x8d0..0x8d4], &[2, 0, 73, 0]);
    assert_eq!(
        world.session_seed.as_ref().unwrap().state.people,
        live_people
    );
    let mut invalid = request;
    invalid.timestamp.month = 0;
    assert!(world.encode_native_save(&invalid).is_err());
    assert_eq!(world.particles.random().parts().0.seed(), expected_seed);
    world = before_admission;
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .field_map_and_stand(),
        (150, 3)
    );
    let temp = TestDir::new()?;
    let store = SaveStore::new(&temp.0);
    store.save(
        1,
        saved.build,
        &saved.state,
        saved.playtime,
        SaveDecision::SaveIfEmpty,
    )?;
    let resumed = store.load(1)?;
    assert_eq!(resumed.state.config.field_map_and_stand(), (366, 0));
    assert_eq!(resumed.state.config.hero_position()[0], 12.5f32.to_bits());
    let SessionSeed::Ready(continue_seed) = SessionSeed::from_normal_save(
        resumed.build,
        "save-test".into(),
        resumed.state,
        Arc::from(vec![0u8; 28]),
    )?
    else {
        unreachable!()
    };
    assert_eq!(continue_seed.entry.active_map, Some(366));
    assert_eq!(continue_seed.entry.return_location.unwrap().map, 754);
    assert_eq!(continue_seed.entry.hero_position[0], 12.5f32.to_bits());
    Ok(())
}

#[test]
fn refused_save_admission_is_reported_without_a_replay_marker() -> io::Result<()> {
    use crate::common::{self, command, evd};
    use lycoris_engine::{session::PlaybackSession, world::NoAssets};
    let mut words = vec![0, 0];
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = PlaybackSession::start(
        common::prepared(evd(&words)),
        Box::new(NoAssets),
        common::session_options(),
    )?;
    session.request_prepare_normal_save()?;
    assert_eq!(
        session.request_prepare_normal_save().unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    session.run()?;
    let result = session
        .take_normal_save_result()
        .expect("completed Run must reply");
    assert!(result.is_err());
    assert!(
        session
            .export_replay_transcript()
            .boundaries
            .iter()
            .all(|row| !row.prepare_normal_save)
    );
    session.request_prepare_normal_save()?;
    session.cancel_prepare_normal_save();
    assert!(session.take_normal_save_result().is_none());
    Ok(())
}

#[test]
#[ignore = "requires supplied USA native save"]
fn supplied_native_save_loads_through_ordinary_store() -> io::Result<()> {
    use lycoris_formats::save::{SaveEncoding, TitleSave};
    let source = crate::common::references::path("native-save.bin")?;
    let original = fs::read(source)?;
    let dir = TestDir::new()?;
    let store = SaveStore::new(&dir.0);
    assert_eq!(
        store.save_native(1, &original, SaveDecision::SaveIfEmpty)?,
        SaveOutcome::Saved
    );
    assert_eq!(fs::read(store.slot_path(1)?)?, original);
    assert_eq!(
        store.save_native(1, b"invalid", SaveDecision::Cancel)?,
        SaveOutcome::Cancelled
    );
    assert_eq!(
        store.save_native(1, b"invalid", SaveDecision::SaveIfEmpty)?,
        SaveOutcome::NeedsOverwrite
    );
    assert!(
        store
            .save_native(1, b"invalid", SaveDecision::ConfirmOverwrite)
            .is_err()
    );
    assert_eq!(fs::read(store.slot_path(1)?)?, original);
    let native = store.load(1)?;
    assert_eq!(native.build, GameBuild::Usa);
    assert_eq!(native.playtime, 380611);
    assert_eq!(native.state.config.field_map_and_stand(), (328, 0));
    assert_eq!(native.state.config.current_character(), 1);
    let decoded = TitleSave::decode(&original)?;
    assert_eq!(
        store.save_native(
            99,
            &decoded.reencode(SaveEncoding::Plaintext),
            SaveDecision::SaveIfEmpty
        )?,
        SaveOutcome::Saved
    );
    assert_eq!(store.load(99)?, native);
    let catalog = store.list_slots()?;
    assert_eq!(catalog.len(), 2);
    let SlotStatus::Ready(header) = &catalog[0] else {
        panic!("native slot must be ready")
    };
    assert_eq!(header.level, 52);
    assert_eq!(header.playtime, 380611);
    assert_eq!(
        header.party.map(|packed| packed & 0x00ff_ffff),
        [1, 247, 218, 2, 0]
    );
    assert_eq!(
        header.progress,
        u16::from_le_bytes(decoded.bytes()[0x58..0x5a].try_into().unwrap())
    );
    let mut damaged = original.clone();
    damaged[0x100] ^= 1;
    fs::write(store.slot_path(2)?, damaged)?;
    assert_eq!(
        store.load(2).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(
        store
            .list_slots()?
            .iter()
            .any(|slot| matches!(slot, SlotStatus::Damaged { slot: 2, .. }))
    );
    Ok(())
}
