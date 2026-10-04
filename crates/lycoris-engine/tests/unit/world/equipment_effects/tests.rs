use super::*;
#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn authored_skills_all_ranks_install_remove_and_reconstruct() -> io::Result<()> {
    let bytes = crate::test_references::read("skill-effects.bin")?;
    let rows: Vec<[u32; 6]> = bytes
        .chunks_exact(24)
        .map(|b| {
            std::array::from_fn(|i| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()))
        })
        .collect();
    assert_eq!(rows.len(), 39);
    for (skill, row) in rows.iter().enumerate() {
        for rank in 1..=5 {
            let (mut state, mut effects) = setup()?;
            state.config.set_party([1, 0, 0, 0, 0]);
            let mut clock = state.config.world_clock();
            clock.counters = [0x13c680, 0];
            clock.selected = 0;
            state.config.set_world_clock(clock);
            let p = state.people.get_mut(1).unwrap();
            p.prefix_mut()[0..4].copy_from_slice(&80i32.to_le_bytes());
            p.prefix_mut()[4..8].copy_from_slice(&100i32.to_le_bytes());
            p.prefix_mut()[12..16].copy_from_slice(&999i32.to_le_bytes());
            p.prefix_mut()[0x58] = (skill + 1) as u8;
            p.prefix_mut()[0x59] = rank as u8;
            let original = state.clone();
            let id = 0xc000 | row[0];
            let value = row[rank];
            effects.execute_equipment_effect(&mut state, 1, id, value)?;
            let expected = match row[0] {
                0x19 | 0x1a => [value as i32, 0, 0, 0],
                0x1f => [0, value as i32, 0, 0],
                0x1c => [0, 0, value as i32, 0],
                0x20 => [0, 0, 0, value as i32],
                0x23 | 0x81 => [value as i32; 4],
                _ => [0; 4],
            };
            let p = state.people.get(1).unwrap();
            assert_eq!(
                [0x16, 0x1a, 0x1e, 0x22].map(|o| i16_at(p, o)),
                expected,
                "skill {} rank {rank}",
                skill + 1
            );
            assert_eq!(
                i32_at(p, 8),
                if matches!(row[0], 0x6c | 0x81) {
                    value as i32
                } else {
                    0
                }
            );
            assert_eq!(i32_at(p, 0), 80);
            let normalized = crate::game_state::SessionSeed::from_normal_save(
                lycoris_core::GameBuild::Usa,
                "skills".into(),
                state.clone(),
                vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
            )?;
            let mut restored = normalized.ready().unwrap().state.clone();
            let raw = vec![0; crate::game_state::ITEM_PARAMETER_BYTES];
            let table = lycoris_formats::item_parameters::ItemParameters::parse(&raw, 1024)?;
            let mut rebuilt = SpecialEffectCollection {
                equipment_owned: true,
                skill_parameters: rows.clone(),
                ..Default::default()
            };
            rebuilt.install_character_equipment(&mut restored, 1, &table)?;
            assert_eq!(restored.people, state.people);
            assert_eq!(rebuilt.owners, effects.owners);
            effects.abort_equipment_effect(&mut state, 1, id, value)?;
            assert_eq!(state.people, original.people);
        }
    }
    Ok(())
}

#[test]
fn all_stat_skill_full_word_wrapping_and_hp_clamp() -> io::Result<()> {
    let (mut state, mut effects) = setup()?;
    let p = state.people.get_mut(1).unwrap();
    for (o, v) in [(0, 120i32), (4, 100), (12, 999)] {
        p.prefix_mut()[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    effects.execute_equipment_effect(&mut state, 1, 0xc081, 0x10001)?;
    assert_eq!(i32_at(state.people.get(1).unwrap(), 8), 65537);
    assert_eq!(i16_at(state.people.get(1).unwrap(), 0x16), 1);
    assert_eq!(i32_at(state.people.get(1).unwrap(), 0), 120);
    effects.abort_equipment_effect(&mut state, 1, 0xc081, 0x10001)?;
    assert_eq!(i32_at(state.people.get(1).unwrap(), 0), 100);
    effects.execute_equipment_effect(&mut state, 1, 0xc081, (-20i32) as u32)?;
    assert_eq!(i32_at(state.people.get(1).unwrap(), 0), 80);
    assert_eq!(i32_at(state.people.get(1).unwrap(), 8), -20);
    effects.abort_equipment_effect(&mut state, 1, 0xc081, (-20i32) as u32)?;
    assert_eq!(
        i32_at(state.people.get(1).unwrap(), 0),
        80,
        "removal must not heal"
    );
    Ok(())
}

#[test]
fn skill_resistance_field_records_preserve_words_and_exact_removal() -> io::Result<()> {
    let (mut state, mut effects) = setup()?;
    let before = state.clone();
    for id in 0xc062..=0xc06b {
        for value in [7, 0x81234567] {
            effects.execute_equipment_effect(&mut state, 45, id, value)?;
            let record = effects
                .for_character(45, 0)
                .unwrap()
                .elements
                .last()
                .unwrap();
            assert_eq!(
                record.runtime,
                [value, if id == 0xc06b { 255 } else { id - 0xc061 }]
            );
        }
    }
    assert_eq!(state, before);
    let checkpoint = effects.clone();
    effects.abort_equipment_effect(&mut state, 45, 0xc064, 7)?;
    assert_eq!(
        effects
            .for_character(45, 0)
            .unwrap()
            .elements
            .iter()
            .filter(|e| e.id == 0xc064)
            .count(),
        1
    );
    assert_eq!(state, before);
    effects = checkpoint;
    assert_eq!(effects.for_character(45, 0).unwrap().elements.len(), 20);
    for id in [0xc061, 0xc080, 0x2064] {
        assert!(
            effects
                .execute_equipment_effect(&mut state, 45, id, 7)
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn skill_resistance_field_run_and_battle_admission() -> io::Result<()> {
    use crate::{
        game_state::SessionSeed,
        world::{NoAssets, PlaybackPolicy, World, application::ProcessTask},
    };
    let mut seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "skill".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    let (_, mut effects) = setup()?;
    effects.execute_equipment_effect(
        &mut seed.ready_mut().unwrap().state,
        45,
        0xc064,
        0x81234567,
    )?;
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    world.special_effects = Some(effects);
    let flags = world.session_seed.as_ref().unwrap().state.flags.clone();
    let people = world.session_seed.as_ref().unwrap().state.people.clone();
    let owner = world.special_effects.clone();
    for _ in 0..10 {
        world.run_field_equipment_effects(&flags, &mut NoAssets)?;
    }
    assert_eq!(world.session_seed.as_ref().unwrap().state.people, people);
    assert_eq!(world.special_effects, owner);
    world.application.records[0] = ProcessTask {
        number: 4,
        status: 7,
        task_present: true,
        task_ready_byte: 1,
        flags: 0,
    };
    assert!(!flags.get(220));
    assert!(
        world
            .run_field_equipment_effects(&flags, &mut NoAssets)
            .is_err()
    );
    assert_eq!(world.special_effects, owner);
    assert_eq!(world.session_seed.as_ref().unwrap().state.people, people);
    Ok(())
}

#[test]
fn normal_save_reconstructs_duplicates_and_rolls_back_unowned_producers() -> io::Result<()> {
    use crate::{
        game_state::SessionSeed,
        inventory::ItemInfo,
        world::{EventAssets, PlaybackPolicy, World},
    };
    struct Assets;
    impl EventAssets for Assets {
        fn equipment_skill_effects(&mut self) -> io::Result<Option<Vec<[u32; 6]>>> {
            Ok(Some(vec![[0x2061, 3, 3, 3, 3, 3]]))
        }
    }
    let mut raw = vec![0; crate::game_state::ITEM_PARAMETER_BYTES];
    raw[28 + 6..28 + 8].copy_from_slice(&0x2071u16.to_le_bytes());
    raw[28 + 8..28 + 12].copy_from_slice(&5u32.to_le_bytes());
    let blank = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "restore".into(),
        raw.clone().into(),
    )?;
    for failure in 0..4 {
        let mut state = blank.ready().unwrap().state.clone();
        state.config.set_party([1, 0, 0, 0, 0]);
        let p = state.people.get_mut(1).unwrap();
        p.inventory.second[0] = ItemInfo([1, 0, 1, 1]);
        p.inventory.second[1] = ItemInfo([1, 0, 1, 1]);
        p.prefix_mut()[0x22..0x24].copy_from_slice(&99i16.to_le_bytes());
        if failure == 1 {
            p.prefix_mut()[0x54] = 10;
        }
        if failure == 2 {
            p.prefix_mut()[0x58] = 1;
            p.prefix_mut()[0x59] = 1;
        }
        let seed = SessionSeed::from_normal_save(
            lycoris_core::GameBuild::Usa,
            "restore".into(),
            state,
            raw.clone().into(),
        )?;
        let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
        world.install_session_seed(seed.ready().unwrap().clone());
        let before = world.session_seed.as_ref().unwrap().state.clone();
        let result = if failure == 3 {
            world.initialize_fresh_equipment_effects(&mut super::super::NoAssets)
        } else {
            world.initialize_fresh_equipment_effects(&mut Assets)
        };
        if failure != 0 {
            assert!(result.is_err());
            assert_eq!(world.session_seed.as_ref().unwrap().state, before);
            assert!(world.special_effects.is_none());
        } else {
            result?;
            assert_eq!(
                i16_at(
                    world
                        .session_seed
                        .as_ref()
                        .unwrap()
                        .state
                        .people
                        .get(1)
                        .unwrap(),
                    0x22
                ),
                10
            );
            assert_eq!(
                world
                    .special_effects
                    .as_ref()
                    .unwrap()
                    .for_character(1, 0)
                    .unwrap()
                    .elements
                    .len(),
                2
            );
        }
    }
    Ok(())
}

#[test]
fn hunter_duplicates_preserve_script_writes_and_signed_counter_law() -> io::Result<()> {
    let (mut state, mut effects) = setup()?;
    for character in [1, 1, 2] {
        effects.execute_equipment_effect(&mut state, character, 0x2077, 0)?;
    }
    assert_eq!(effects.hunter_count, 3);
    assert!(state.flags.get(914) && state.config.flags().get(914));
    state.set_config_event_flag(914, false); // An independent script write.
    effects.abort_equipment_effect(&mut state, 1, 0x2077, 99)?;
    assert_eq!(
        effects.hunter_count, 3,
        "unmatched authored parameter must not finish"
    );
    effects.abort_equipment_effect(&mut state, 1, 0x2077, 0)?;
    assert_eq!(effects.hunter_count, 2);
    assert!(!state.flags.get(914));
    assert_eq!(
        effects
            .for_character(1, 0)
            .unwrap()
            .elements
            .iter()
            .filter(|e| e.id == 0x2077)
            .count(),
        1
    );
    effects.abort_equipment_effect(&mut state, 1, 0x2077, 0)?;
    state.set_config_event_flag(914, true);
    effects.abort_equipment_effect(&mut state, 2, 0x2077, 0)?;
    assert_eq!(effects.hunter_count, 0);
    assert!(!state.flags.get(914));
    assert!(!state.config.flags().get(914));
    effects.hunter_count = i32::MAX;
    effects.execute_equipment_effect(&mut state, 1, 0x2077, 0)?;
    assert_eq!(effects.hunter_count, i32::MIN);
    effects.abort_equipment_effect(&mut state, 1, 0x2077, 0)?;
    assert_eq!(effects.hunter_count, i32::MAX);
    assert!(state.flags.get(914));
    effects.execute_equipment_effect(&mut state, 1, 0x2077, 0)?;
    effects.hunter_count = -7;
    effects.abort_equipment_effect(&mut state, 1, 0x2077, 0)?;
    assert_eq!(effects.hunter_count, 0);
    assert!(!state.flags.get(914));
    Ok(())
}

#[test]
fn hunter_party_rollback_checkpoint_and_inert_run() -> io::Result<()> {
    use crate::{
        game_state::SessionSeed,
        inventory::ItemInfo,
        message::event_party::Action,
        world::{PlaybackPolicy, World, party::PartyMutation},
    };
    let mut raw = vec![0; crate::game_state::ITEM_PARAMETER_BYTES];
    for (item, effect) in [(1usize, 0x2077u16), (2, 0x20ff)] {
        raw[item * 28 + 6..item * 28 + 8].copy_from_slice(&effect.to_le_bytes());
        raw[item * 28 + 0x14] = 0x30;
        raw[item * 28 + 0x16] = 8;
    }
    let mut seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "hunter-party".into(),
        raw.into(),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_party([1, 0, 0, 0, 0]);
    for character in [1, 2] {
        ready
            .state
            .people
            .get_mut(character)
            .unwrap()
            .inventory
            .second[0] = ItemInfo([character as u8, 0, 1, 1]);
    }
    let mut effects = SpecialEffectCollection {
        equipment_owned: true,
        ..Default::default()
    };
    let table = lycoris_formats::item_parameters::ItemParameters::parse(
        &ready.resources.item_parameters,
        1024,
    )?;
    effects.install_character_equipment(&mut ready.state, 1, &table)?;
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world.special_effects = Some(effects);
    let before = world.clone();
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let before_digest = world.seeded_digest("hunter".into());
    assert!(
        world
            .apply_event_party(Action::InOut {
                incoming: 2,
                outgoing: 1,
                force: false
            })
            .is_err()
    );
    assert_eq!(world.session_seed, before.session_seed);
    assert_eq!(world.special_effects, before.special_effects);
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .set_config_event_flag(914, false);
    let flags = world.session_seed.as_ref().unwrap().state.flags.clone();
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    assert!(
        !world.session_seed.as_ref().unwrap().state.flags.get(914),
        "Run cannot derive flag from count"
    );
    world.apply_party_mutation(PartyMutation::Release {
        character: 1,
        compact: true,
        force: false,
    })?;
    assert_eq!(world.special_effects.as_ref().unwrap().hunter_count, 0);
    world.apply_party_mutation(PartyMutation::Add {
        character: 1,
        protected: false,
    })?;
    assert_eq!(world.special_effects.as_ref().unwrap().hunter_count, 1);
    let state = &world.session_seed.as_ref().unwrap().state;
    assert!(state.flags.get(914) && state.config.flags().get(914));
    let saved = world.seeded_digest("hunter".into());
    world.special_effects.as_mut().unwrap().hunter_count = 2;
    assert_ne!(world.seeded_digest("hunter".into()), saved);
    checkpoint.restore(&mut world)?;
    assert_eq!(world.seeded_digest("hunter".into()), before_digest);
    assert_eq!(world.special_effects.as_ref().unwrap().hunter_count, 1);
    assert!(world.session_seed.as_ref().unwrap().state.flags.get(914));
    Ok(())
}
#[test]
fn walking_hp_obeys_field_flags_party_and_hero_counter_with_single_heals() -> io::Result<()> {
    use crate::{
        game_state::SessionSeed,
        world::{PlaybackPolicy, World, application::ProcessTask},
    };
    let mut seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "walk-hp".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    let state = &mut seed.ready_mut().unwrap().state;
    state.config.set_current_character(2);
    state.config.set_party([1, 2, 0, 0, 0]);
    for (offset, value) in [(0, 10i32), (4, 20), (8, 0), (12, 99)] {
        state.people.get_mut(1).unwrap().prefix_mut()[offset..offset + 4]
            .copy_from_slice(&value.to_le_bytes());
    }
    let mut effects = SpecialEffectCollection {
        equipment_owned: true,
        ..Default::default()
    };
    effects.execute_equipment_effect(state, 1, 0x2078, 60f32.to_bits())?;
    let mut flags = state.flags.clone();
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    world.special_effects = Some(effects);
    world.actors.create(2, 0, None, 0)?;
    let hero = world.actors.find(2, 0).unwrap();
    world.actors.get_mut(hero).unwrap().walking_distance = 55.0;
    let runtime = |w: &World| {
        w.special_effects
            .as_ref()
            .unwrap()
            .for_character(1, 0)
            .unwrap()
            .elements[0]
            .runtime
    };
    let hp = |w: &World| {
        i32_at(
            w.session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap(),
            0,
        )
    };
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    assert_eq!(runtime(&world), [0, 0]);
    world.application.records[0] = ProcessTask {
        number: 2,
        status: 7,
        task_present: true,
        task_ready_byte: 1,
        flags: 0,
    };
    for flag in [0, 99] {
        flags.set(flag, true);
        world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
        assert_eq!(runtime(&world), [0, 0]);
        flags.set(flag, false);
    }
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_party([2, 0, 0, 0, 0]);
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    assert_eq!(
        runtime(&world),
        [0, 0],
        "nonparty Run retains record without updating it"
    );
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_party([1, 2, 0, 0, 0]);
    for (distance, expected_hp, accumulated) in [
        (55.0f32, 10, 55.0f32),
        (70.0, 11, 0.0),
        (10000.0, 12, 0.0),
        (10.0, 12, 10.0),
        (59.0, 12, 59.0),
        (60.0, 13, 0.0),
    ] {
        world.actors.get_mut(hero).unwrap().walking_distance = distance;
        world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
        assert_eq!(hp(&world), expected_hp);
        assert_eq!(runtime(&world), [distance.to_bits(), accumulated.to_bits()]);
    }
    world
        .special_effects
        .as_mut()
        .unwrap()
        .abort_equipment_effect(
            &mut world.session_seed.as_mut().unwrap().state,
            1,
            0x2078,
            60f32.to_bits(),
        )?;
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    assert_eq!(hp(&world), 13);
    assert!(
        world
            .special_effects
            .as_ref()
            .unwrap()
            .for_character(1, 0)
            .is_none()
    );
    Ok(())
}

#[test]
fn walking_hp_clamps_native_signed_hp_and_clears_excess_even_without_person() -> io::Result<()> {
    let (mut state, _) = setup()?;
    let person = state.people.get_mut(1).unwrap();
    let mut effect = SpecialEffectElement {
        id: 0x2078,
        value: 60f32.to_bits(),
        runtime: [0, 0],
    };
    for (hp, base, bonus, cap, expected) in [
        (10i32, 10, 0, 99, 10),
        (0, 10, 0, 99, 1),
        (20, 10, 5, 12, 12),
        (-5, 10, 0, 99, 0),
        (i32::MAX, 10, 0, 99, 0),
        (4, -1, 0, -9, 0),
    ] {
        for (offset, value) in [(0, hp), (4, base), (8, bonus), (12, cap)] {
            person.prefix_mut()[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        effect.runtime = [0, 0];
        update_walking_hp(&mut effect, Some(person), 180.0);
        assert_eq!(i32_at(person, 0), expected);
        assert_eq!(effect.runtime, [180f32.to_bits(), 0]);
    }
    effect.runtime = [0, 0];
    update_walking_hp(&mut effect, None, 180.0);
    assert_eq!(effect.runtime, [180f32.to_bits(), 0]);
    Ok(())
}
#[test]
fn time_windows_follow_unsigned_boundaries_and_finish_the_latched_amount() -> io::Result<()> {
    let (mut state, _) = setup()?;
    let person = state.people.get_mut(1).unwrap();
    for id in [0x2023, 0x2024, 0xc023, 0xc024] {
        let mut effect = SpecialEffectElement {
            id,
            value: 7,
            runtime: [7, 0],
        };
        for (clock, day) in [
            (0, false),
            (0x13c67f, false),
            (0x13c680, true),
            (0x3b537f, true),
            (0x3b5380, false),
            (0x4f1a00, false),
            (0x4f1a00 + 0x13c680, true),
            (-1, true),
        ] {
            update_time_window(&mut effect, Some(person), clock);
            let expected = if day == (id & 0xfff == 0x23) { 7 } else { 0 };
            for offset in [0x16, 0x1a, 0x1e, 0x22] {
                assert_eq!(i16_at(person, offset), expected);
            }
            update_time_window(&mut effect, Some(person), clock);
            assert_eq!(
                i16_at(person, 0x16),
                expected,
                "unchanged window must not add twice"
            );
        }
        // Authored values and clocks can change; Finish uses stored state.
        effect.value = 99;
        finish_time_window(&effect, Some(person));
        for offset in [0x16, 0x1a, 0x1e, 0x22] {
            assert_eq!(i16_at(person, offset), 0);
        }
    }
    Ok(())
}

#[test]
fn time_window_wraps_halfwords_and_latches_even_without_life_data() -> io::Result<()> {
    let (mut state, _) = setup()?;
    let person = state.people.get_mut(1).unwrap();
    let mut effect = SpecialEffectElement {
        id: 0x2023,
        value: 0x8000,
        runtime: [0x8000, 0],
    };
    update_time_window(&mut effect, Some(person), 0x13c680);
    assert_eq!(i16_at(person, 0x16), -32768);
    finish_time_window(&effect, Some(person));
    assert_eq!(i16_at(person, 0x16), 0);
    effect.runtime = [0, 0];
    update_time_window(&mut effect, Some(person), 0x13c680);
    assert_eq!(effect.runtime, [0, 0]);
    effect.runtime = [5, 0];
    update_time_window(&mut effect, None, 0x13c680);
    assert_eq!(effect.runtime, [5, 1]);
    update_time_window(&mut effect, Some(person), 0x13c680);
    assert_eq!(
        i16_at(person, 0x16),
        0,
        "native latch is written before GetLifeData"
    );
    assert!(supported(0x2023) && supported(0x2024));
    Ok(())
}
fn setup() -> io::Result<(PersistentGameState, SpecialEffectCollection)> {
    let seed = crate::game_state::SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "effects".into(),
        std::sync::Arc::from(vec![0; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    Ok((
        seed.ready().unwrap().state.clone(),
        SpecialEffectCollection {
            equipment_owned: true,
            ..Default::default()
        },
    ))
}
#[test]
fn equipment_script_producers_read_live_clock_and_global52_before_return() -> io::Result<()> {
    use crate::{
        flags::EventFlags,
        game_state::SessionSeed,
        interpreter::Interpreter,
        inventory::ItemInfo,
        rng::EngineRandom,
        world::{NoAssets, PlaybackPolicy, World, WorldHost},
    };
    for (effect_id, amount) in [(0x2039u16, 30u32), (0x2023, 7), (0x2077, 0)] {
        for equipment_command in [false, true] {
            let mut raw = vec![0; crate::game_state::ITEM_PARAMETER_BYTES];
            raw[28 + 6..28 + 8].copy_from_slice(&effect_id.to_le_bytes());
            raw[28 + 8..28 + 12].copy_from_slice(&amount.to_le_bytes());
            raw[28 + 0x14] = 0x30;
            raw[28 + 0x16] = 8;
            let mut seed = SessionSeed::blank(
                lycoris_core::GameBuild::Usa,
                "speed-script".into(),
                raw.into(),
            )?;
            let ready = seed.ready_mut().unwrap();
            ready.state.config.set_current_character(1);
            ready.state.config.set_party(if equipment_command {
                [1, 0, 0, 0, 0]
            } else {
                [0; 5]
            });
            ready.state.people.get_mut(1).unwrap().inventory.second[0] =
                ItemInfo([1, 0, 1, u8::from(!equipment_command)]);
            let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
            world.install_session_seed(ready.clone());
            // Only the live selected counter is day; the persistent cfg is night.
            world.map.world_clock.counters = [0, 0x13c680];
            world.map.world_clock.selected = 1;
            world.special_effects = Some(SpecialEffectCollection {
                equipment_owned: true,
                ..Default::default()
            });
            let mut interpreter =
                Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
            // Deliberately newer than the persistent snapshot's zero setting.
            interpreter.values.global[52] = 130;
            let words = if equipment_command {
                vec![0x01445645u32, 0, 0, 0x0003021a, 1, 0x00010001, 0]
            } else {
                vec![0x01445645, 0, 0, 0x00010118, 1, 0]
            };
            let payload = words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into();
            interpreter.set_prepared_script_number(
                &mut WorldHost {
                    world: &mut world,
                    assets: &mut NoAssets,
                },
                payload,
                1,
                1,
                1,
                0,
                0.0,
            )?;
            interpreter.run(&mut WorldHost {
                world: &mut world,
                assets: &mut NoAssets,
            })?;
            let speed = if effect_id == 0x2039 { 160 } else { 130 };
            assert_eq!(
                interpreter.values.global[52], speed,
                "Command1A={equipment_command}"
            );
            assert_eq!(
                interpreter.flags.get(914),
                effect_id == 0x2077,
                "flag must be visible before script-domain sync"
            );
            if effect_id == 0x2023 {
                for offset in [0x16, 0x1a, 0x1e, 0x22] {
                    assert_eq!(
                        i16_at(
                            world
                                .session_seed
                                .as_ref()
                                .unwrap()
                                .state
                                .people
                                .get(1)
                                .unwrap(),
                            offset
                        ),
                        7
                    );
                }
            }
            world.sync_session_seed(&interpreter.flags, interpreter.values.global);
            assert_eq!(
                world
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .config
                    .hero_speed_setting(),
                speed as i32
            );
        }
    }
    Ok(())
}

#[test]
fn field_manager_toggles_duplicates_and_reclaims_while_paused_or_halted() -> io::Result<()> {
    use crate::{
        game_state::SessionSeed,
        world::{PlaybackPolicy, World},
    };
    let seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "time-manager".into(),
        vec![0; crate::game_state::ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    let mut effects = SpecialEffectCollection {
        equipment_owned: true,
        ..Default::default()
    };
    let state = &mut world.session_seed.as_mut().unwrap().state;
    for _ in 0..2 {
        effects.execute_equipment_effect(state, 1, 0x2023, 5)?;
    }
    effects.execute_equipment_effect(state, 2, 0x2024, 7)?;
    world.special_effects = Some(effects);
    let flags = state.flags.clone();
    let bonus = |w: &World, c| {
        i16_at(
            w.session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(c)
                .unwrap(),
            0x16,
        )
    };
    assert_eq!((bonus(&world, 1), bonus(&world, 2)), (0, 7));
    world.map.world_clock.counters[0] = 0x13c680;
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    assert_eq!((bonus(&world, 1), bonus(&world, 2)), (10, 0));
    world
        .special_effects
        .as_mut()
        .unwrap()
        .abort_equipment_effect(
            &mut world.session_seed.as_mut().unwrap().state,
            1,
            0x2023,
            5,
        )?;
    world.special_effects.as_mut().unwrap().run_halt = 1;
    world.map.world_clock.counters[0] = 0;
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    assert_eq!((bonus(&world, 1), bonus(&world, 2)), (5, 0));
    assert_eq!(
        world
            .special_effects
            .as_ref()
            .unwrap()
            .for_character(1, 0)
            .unwrap()
            .elements
            .len(),
        1
    );
    world.special_effects.as_mut().unwrap().run_halt = 0;
    world
        .special_effects
        .as_mut()
        .unwrap()
        .execute_equipment_effect(
            &mut world.session_seed.as_mut().unwrap().state,
            3,
            0x2024,
            9,
        )?;
    world
        .special_effects
        .as_mut()
        .unwrap()
        .abort_equipment_effect(
            &mut world.session_seed.as_mut().unwrap().state,
            3,
            0x2024,
            9,
        )?;
    world.system_parameters =
        super::super::system_parameters::SystemParameterState::from_app_flags_177(0x80);
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    assert_eq!((bonus(&world, 1), bonus(&world, 2)), (5, 0));
    assert!(
        world
            .special_effects
            .as_ref()
            .unwrap()
            .for_character(3, 0)
            .is_none()
    );
    world.system_parameters = Default::default();
    // Timer admission is independently denied while app flags176 has bit5 clear.
    world.application.installed = true;
    world.script_pause = super::super::script_pause::ScriptPauseFloat::from_bits(5f32.to_bits());
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    assert_eq!((bonus(&world, 1), bonus(&world, 2)), (0, 7));
    let order = crate::session::RUN_ORDER;
    let i = order
        .iter()
        .position(|p| *p == crate::session::RunPhase::EquipmentEffects)
        .unwrap();
    assert_eq!(order[i - 2], crate::session::RunPhase::Sync);
    assert_eq!(order[i - 1], crate::session::RunPhase::BattleScene);
    assert_eq!(order[i + 1], crate::session::RunPhase::Script);
    Ok(())
}

#[test]
fn speed_uses_unsigned_low_half_jack_only_and_stored_duplicate_removal() -> io::Result<()> {
    let (mut state, mut effects) = setup()?;
    effects.execute_equipment_effect(&mut state, 2, 0x2039, 30)?;
    assert_eq!(state.config.hero_speed_setting(), 0);
    effects.execute_equipment_effect(&mut state, 1, 0x2039, 0)?;
    assert_eq!(state.config.hero_speed_setting(), 0);
    for value in [30, 30, 20] {
        effects.execute_equipment_effect(&mut state, 1, 0x2039, value)?;
    }
    assert_eq!(state.config.hero_speed_setting(), 200);
    effects.abort_equipment_effect(&mut state, 1, 0x2039, 30)?;
    assert_eq!(state.config.hero_speed_setting(), 170);
    effects.abort_equipment_effect(&mut state, 1, 0x2039, 99)?;
    assert_eq!(state.config.hero_speed_setting(), 170);
    effects.abort_equipment_effect(&mut state, 1, 0x2039, 30)?;
    effects.abort_equipment_effect(&mut state, 1, 0x2039, 20)?;
    assert_eq!(state.config.hero_speed_setting(), 120);
    effects.execute_equipment_effect(&mut state, 1, 0x2039, 0x1234ffff)?;
    assert_eq!(state.config.hero_speed_setting(), 120 + 65535);
    state.config.set_hero_speed_setting(0);
    effects.abort_equipment_effect(&mut state, 1, 0x2039, 0x1234ffff)?;
    assert_eq!(state.config.hero_speed_setting(), 120 - 65535);
    effects.abort_equipment_effect(&mut state, 2, 0x2039, 30)?;
    assert_eq!(state.config.hero_speed_setting(), 120 - 65535);
    Ok(())
}

#[test]
fn party_speed_config_survives_publication_and_failed_replacement_rolls_back() -> io::Result<()> {
    use crate::{
        game_state::SessionSeed,
        inventory::ItemInfo,
        message::event_party::Action,
        world::{PlaybackPolicy, World, party::PartyMutation},
    };
    let mut raw = vec![0; crate::game_state::ITEM_PARAMETER_BYTES];
    for (item, effect) in [(1usize, 0x2039u16), (2, 0x20ff)] {
        let row = &mut raw[item * 28..(item + 1) * 28];
        row[6..8].copy_from_slice(&effect.to_le_bytes());
        row[8..12].copy_from_slice(&30u32.to_le_bytes());
        row[0x14] = 0x30;
        row[0x16] = 8;
    }
    let mut seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "party-speed".into(),
        raw.into(),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_party([1, 0, 0, 0, 0]);
    for character in [1, 2] {
        ready
            .state
            .people
            .get_mut(character)
            .unwrap()
            .inventory
            .first[0] = ItemInfo([character as u8, 0, 1, 1]);
    }
    let mut effects = SpecialEffectCollection {
        equipment_owned: true,
        ..Default::default()
    };
    let table = lycoris_formats::item_parameters::ItemParameters::parse(
        &ready.resources.item_parameters,
        1024,
    )?;
    effects.install_character_equipment(&mut ready.state, 1, &table)?;
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world.special_effects = Some(effects);
    let before = world.session_seed.as_ref().unwrap().state.clone();
    let before_effects = world.special_effects.clone();
    assert!(
        world
            .apply_event_party(Action::InOut {
                incoming: 2,
                outgoing: 1,
                force: false
            })
            .is_err()
    );
    assert_eq!(world.session_seed.as_ref().unwrap().state, before);
    assert_eq!(world.special_effects, before_effects);
    world.apply_party_mutation(PartyMutation::Release {
        character: 1,
        compact: true,
        force: false,
    })?;
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .hero_speed_setting(),
        120
    );
    world.apply_party_mutation(PartyMutation::Add {
        character: 1,
        protected: false,
    })?;
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .config
            .hero_speed_setting(),
        150
    );
    Ok(())
}

#[test]
fn duplicate_records_remove_one_exact_parameter_and_keep_the_other_bonus() -> io::Result<()> {
    let (mut state, mut effects) = setup()?;
    for value in [5, 5, 15] {
        effects.execute_equipment_effect(&mut state, 1, 0x2071, value)?;
    }
    assert_eq!(i16_at(state.people.get(1).unwrap(), 0x22), 25);
    effects.abort_equipment_effect(&mut state, 1, 0x2071, 5)?;
    assert_eq!(i16_at(state.people.get(1).unwrap(), 0x22), 20);
    assert_eq!(
        effects.owners[0]
            .elements
            .iter()
            .filter(|e| e.id != 0)
            .count(),
        2
    );
    effects.abort_equipment_effect(&mut state, 1, 0x2071, 99)?;
    assert_eq!(i16_at(state.people.get(1).unwrap(), 0x22), 20);
    Ok(())
}
#[test]
fn percent_finish_uses_install_amount_and_halfword_store_wraps() -> io::Result<()> {
    let (mut state, mut effects) = setup()?;
    state.people.get_mut(1).unwrap().prefix_mut()[0x14..0x16]
        .copy_from_slice(&101i16.to_le_bytes());
    effects.execute_equipment_effect(&mut state, 1, 0xc01b, 15)?;
    assert_eq!(i16_at(state.people.get(1).unwrap(), 0x16), 15);
    state.people.get_mut(1).unwrap().prefix_mut()[0x14..0x16]
        .copy_from_slice(&200i16.to_le_bytes());
    effects.abort_equipment_effect(&mut state, 1, 0xc01b, 15)?;
    assert_eq!(i16_at(state.people.get(1).unwrap(), 0x16), 0);
    effects.execute_equipment_effect(&mut state, 1, 0x201a, 32767)?;
    effects.execute_equipment_effect(&mut state, 1, 0x201a, 1)?;
    assert_eq!(i16_at(state.people.get(1).unwrap(), 0x16), -32768);
    Ok(())
}
#[test]
fn removing_hp_bonus_clamps_current_hp_and_retained_weapon_effect_does_not_poison_owner()
-> io::Result<()> {
    let (mut state, mut effects) = setup()?;
    let p = state.people.get_mut(1).unwrap();
    for (offset, value) in [(0, 100i32), (4, 100), (12, 9999)] {
        p.prefix_mut()[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    effects.execute_equipment_effect(&mut state, 1, 0x206c, 500)?;
    state.people.get_mut(1).unwrap().prefix_mut()[0..4].copy_from_slice(&600i32.to_le_bytes());
    effects.abort_equipment_effect(&mut state, 1, 0x206c, 500)?;
    assert_eq!(i32_at(state.people.get(1).unwrap(), 0), 100);
    effects.execute_equipment_effect(&mut state, 1, 0x5001, 1f32.to_bits())?;
    assert_eq!(state.people.get(1).unwrap().prefix()[0x54], 0);
    assert!(
        effects
            .for_character(1, 0)
            .unwrap()
            .contains(0x5001, 0xffff)
    );
    Ok(())
}

#[test]
fn party_replacement_rolls_back_finished_effects_and_rejoin_installs_once() -> io::Result<()> {
    use crate::{
        game_state::SessionSeed,
        inventory::ItemInfo,
        message::event_party::Action,
        world::{PlaybackPolicy, World, party::PartyMutation},
    };
    let mut raw = vec![0; crate::game_state::ITEM_PARAMETER_BYTES];
    for (item, effect) in [(1usize, 0x2071u16), (2, 0x20ff)] {
        let row = &mut raw[item * 28..(item + 1) * 28];
        row[6..8].copy_from_slice(&effect.to_le_bytes());
        row[8..12].copy_from_slice(&5u32.to_le_bytes());
        row[0x14] = 0x30;
        row[0x16] = 8;
    }
    let mut seed = SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "party-effects".into(),
        raw.into(),
    )?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_party([1, 0, 0, 0, 0]);
    for character in [1, 2] {
        ready
            .state
            .people
            .get_mut(character)
            .unwrap()
            .inventory
            .first[0] = ItemInfo([character as u8, 0, 1, 1]);
    }
    let mut effects = SpecialEffectCollection {
        equipment_owned: true,
        ..Default::default()
    };
    let table = lycoris_formats::item_parameters::ItemParameters::parse(
        &ready.resources.item_parameters,
        1024,
    )?;
    effects.install_character_equipment(&mut ready.state, 1, &table)?;
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world.special_effects = Some(effects);
    let before = world.session_seed.as_ref().unwrap().state.clone();
    let before_effects = world.special_effects.clone();
    assert!(
        world
            .apply_event_party(Action::InOut {
                incoming: 2,
                outgoing: 1,
                force: false
            })
            .is_err()
    );
    assert_eq!(world.session_seed.as_ref().unwrap().state, before);
    assert_eq!(world.special_effects, before_effects);
    world.apply_party_mutation(PartyMutation::Release {
        character: 1,
        compact: true,
        force: false,
    })?;
    assert_eq!(
        i16_at(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap(),
            0x22
        ),
        0
    );
    world.apply_party_mutation(PartyMutation::Add {
        character: 1,
        protected: false,
    })?;
    assert_eq!(
        i16_at(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap(),
            0x22
        ),
        5
    );
    assert_eq!(
        world
            .special_effects
            .as_ref()
            .unwrap()
            .for_character(1, 0)
            .unwrap()
            .elements
            .iter()
            .filter(|e| e.id == 0x2071)
            .count(),
        1
    );
    Ok(())
}
