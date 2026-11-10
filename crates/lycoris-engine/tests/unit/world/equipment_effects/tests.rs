use super::*;

#[test]
fn all_stat_skill_full_word_wrapping_and_hp_clamp() -> io::Result<()> {
    let (mut state, mut effects) = setup()?;
    let p = state.people.get_mut(1).unwrap();
    for (o, v) in [(0, 120i32), (4, 100), (12, 999)] {
        p.prefix_mut()[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    let host = &mut FieldEffectHost::default();
    effects.execute_equipment_effect(&mut state, 1, 0xc081, 0x10001, host)?;
    assert_eq!(i32_at(state.people.get(1).unwrap(), 8), 65537);
    assert_eq!(i16_at(state.people.get(1).unwrap(), 0x16), 1);
    assert_eq!(i32_at(state.people.get(1).unwrap(), 0), 120);
    effects.abort_equipment_effect(&mut state, 1, 0xc081, 0x10001)?;
    assert_eq!(i32_at(state.people.get(1).unwrap(), 0), 100);
    effects.execute_equipment_effect(&mut state, 1, 0xc081, (-20i32) as u32, host)?;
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
        let random = &mut crate::rng::EngineRandom::from_seed(0);
        let result = if failure == 3 {
            world.initialize_fresh_equipment_effects(&mut super::super::NoAssets, random)
        } else {
            world.initialize_fresh_equipment_effects(&mut Assets, random)
        };
        // USA2DFC18: saved byte 10 is cleared and reaches the 900A cure row;
        // skill C061 fails the 0x61 group test (2E3010). Neither creates.
        if failure == 3 {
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
            let person = world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap();
            assert_eq!(person.prefix()[0x54], 0);
        }
    }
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
    effects.execute_equipment_effect(
        state,
        1,
        0x2078,
        60f32.to_bits(),
        &mut FieldEffectHost::default(),
    )?;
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
fn party_speed_config_survives_publication_and_failed_replacement_rolls_back() -> io::Result<()> {
    use crate::{
        game_state::SessionSeed,
        inventory::ItemInfo,
        message::event_party::Action,
        world::{PlaybackPolicy, World, party::PartyMutation},
    };
    let mut raw = vec![0; crate::game_state::ITEM_PARAMETER_BYTES];
    // 0x20FF returns -1 at type table 372D50 (no failure); grow 0x34 draws
    // the global Random (2E1808), which this caller does not pass.
    for (item, effect, value) in [(1usize, 0x2039u16, 30u32), (2, 0x9034, 1)] {
        let row = &mut raw[item * 28..(item + 1) * 28];
        row[6..8].copy_from_slice(&effect.to_le_bytes());
        row[8..12].copy_from_slice(&value.to_le_bytes());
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
    effects.install_character_equipment(
        &mut ready.state,
        1,
        &table,
        &mut FieldEffectHost::default(),
    )?;
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world.special_effects = Some(effects);
    let before = world.session_seed.as_ref().unwrap().state.clone();
    let before_effects = world.special_effects.clone();
    assert!(
        world
            .apply_event_party(
                Action::InOut {
                    incoming: 2,
                    outgoing: 1,
                    force: false
                },
                &mut super::super::NoAssets,
                None,
            )
            .is_err()
    );
    assert_eq!(world.session_seed.as_ref().unwrap().state, before);
    assert_eq!(world.special_effects, before_effects);
    world.apply_party_mutation(
        PartyMutation::Release {
            character: 1,
            compact: true,
            force: false,
        },
        &mut super::super::NoAssets,
        None,
    )?;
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
    world.apply_party_mutation(
        PartyMutation::Add {
            character: 1,
            protected: false,
        },
        &mut super::super::NoAssets,
        None,
    )?;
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
fn removing_hp_bonus_clamps_current_hp_and_retained_weapon_effect_does_not_poison_owner()
-> io::Result<()> {
    let (mut state, mut effects) = setup()?;
    let p = state.people.get_mut(1).unwrap();
    for (offset, value) in [(0, 100i32), (4, 100), (12, 9999)] {
        p.prefix_mut()[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let host = &mut FieldEffectHost::default();
    effects.execute_equipment_effect(&mut state, 1, 0x206c, 500, host)?;
    state.people.get_mut(1).unwrap().prefix_mut()[0..4].copy_from_slice(&600i32.to_le_bytes());
    effects.abort_equipment_effect(&mut state, 1, 0x206c, 500)?;
    assert_eq!(i32_at(state.people.get(1).unwrap(), 0), 100);
    effects.execute_equipment_effect(&mut state, 1, 0x5001, 1f32.to_bits(), host)?;
    assert_eq!(state.people.get(1).unwrap().prefix()[0x54], 0);
    assert!(
        effects
            .for_character(1, 0)
            .unwrap()
            .contains(0x5001, 0xffff)
    );
    Ok(())
}

/// CCampEquipListWindow::OnPush USA3FEBE0/3FEC0C never refuses an effect:
/// every ID the field ExecuteSpecialEffect_Main admits (220 clear) is an
/// immediate row, a status or an owned element class.
#[test]
fn every_admitted_field_effect_is_owned() {
    for id in 0..=0xffffu32 {
        assert!(supported(id), "{id:#06x}");
    }
}

/// ExecuteSkillSpecialEffect 2DF8CC..2DF908: value = row + rank * 4 with no
/// bound, so the 3-bit ranks 6 and 7 read the next row's first two words.
#[test]
fn skill_rank_past_five_reads_into_the_next_row() {
    let rows = [[0x1a, 3, 6, 10, 15, 20], [0x20, 4, 7, 11, 16, 21]];
    assert_eq!(skill_rank_value(&rows, 1, 5), Some(20));
    assert_eq!(skill_rank_value(&rows, 1, 6), Some(0x20));
    assert_eq!(skill_rank_value(&rows, 1, 7), Some(4));
    assert_eq!(skill_rank_value(&rows, 2, 6), None);
}
