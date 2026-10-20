use super::*;
fn form_world(trailing: bool, effect: u16) -> io::Result<World> {
    use crate::{
        game_state::SessionSeed,
        inventory::ItemInfo,
        world::{
            PlaybackPolicy, application::ProcessTask, special_effects::SpecialEffectCollection,
        },
    };
    let mut raw = vec![0; crate::game_state::ITEM_PARAMETER_BYTES];
    for (item, id) in [(383usize, effect), (547, 0x2071)] {
        let row = &mut raw[item * 28..(item + 1) * 28];
        row[6..8].copy_from_slice(&id.to_le_bytes());
        row[8..12].copy_from_slice(&1f32.to_bits().to_le_bytes());
        row[0x14] = 0x20;
        row[0x16] = 8;
    }
    let mut seed = SessionSeed::blank(lycoris_core::GameBuild::Usa, "form-run".into(), raw.into())?;
    let ready = seed.ready_mut().unwrap();
    ready.state.config.set_current_character(1);
    ready.state.config.set_party([1, 45, 0, 0, 0]);
    let p = ready.state.people.get_mut(45).unwrap();
    p.set_armor_model(2);
    p.inventory.first[0] = ItemInfo([383u16 as u8, (383u16 >> 8) as u8, 1, 0]);
    p.inventory.first[1] = ItemInfo([547u16 as u8, (547u16 >> 8) as u8, 1, 0]);
    for (offset, value) in [(0, 10i32), (4, 20), (12, 99)] {
        p.prefix_mut()[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let mut effects = SpecialEffectCollection {
        equipment_owned: true,
        ..Default::default()
    };
    effects.execute_equipment_effect(&mut ready.state, 45, 0x2082, 0)?;
    if trailing {
        effects.execute_equipment_effect(&mut ready.state, 45, 0x5001, 0)?;
    }
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    world.special_effects = Some(effects);
    world.map.world_clock.counters = [0x13c680, 0];
    world.map.world_clock.selected = 0;
    world.actors.create(1, 0, None, 0)?;
    let hero = world.actors.find(1, 0).unwrap();
    world.actors.get_mut(hero).unwrap().walking_distance = 5.0;
    world.application.records[0] = ProcessTask {
        number: 2,
        status: 7,
        task_present: true,
        task_ready_byte: 1,
        flags: 0,
    };
    Ok(world)
}

#[test]
fn form_run_preserves_native_saved_next_with_appended_effects() -> io::Result<()> {
    for trailing in [false, true] {
        let mut world = form_world(trailing, 0x2078)?;
        let flags = world.session_seed.as_ref().unwrap().state.flags.clone();
        world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
        let p = world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(45)
            .unwrap();
        assert_eq!(p.armor_model(), 1);
        assert!(p.inventory.first[0].equipped());
        let hp = i32::from_le_bytes(p.prefix()[0..4].try_into().unwrap());
        assert_eq!(
            hp,
            if trailing { 11 } else { 10 },
            "tail callback must defer appended Run"
        );
        world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
        let p = world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(45)
            .unwrap();
        assert_eq!(i32::from_le_bytes(p.prefix()[0..4].try_into().unwrap()), 11);
    }
    Ok(())
}

#[test]
fn form_party_model_gates_transition_finish_and_checkpoint() -> io::Result<()> {
    let mut world = form_world(false, 0x201c)?;
    let flags = world.session_seed.as_ref().unwrap().state.flags.clone();
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_party([1, 0, 0, 0, 0]);
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(45)
            .unwrap()
            .armor_model(),
        2
    );
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .config
        .set_party([1, 45, 0, 0, 0]);
    world.special_effects.as_mut().unwrap().run_halt = 1;
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(45)
            .unwrap()
            .armor_model(),
        2
    );
    world.special_effects.as_mut().unwrap().run_halt = 0;
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    let p = world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(45)
        .unwrap();
    p.prefix_mut()[0x2c] = 99;
    p.inventory.first[0].0[3] = 0; // Same-model Run must not rewrite name/equipment.
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    let p = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(45)
        .unwrap();
    assert_eq!(p.prefix()[0x2c], 99);
    assert!(!p.inventory.first[0].equipped());
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let digest = world.seeded_digest("form".into());
    world.map.world_clock.counters[0] = 0x3b5380;
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    let p = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(45)
        .unwrap();
    assert_eq!(p.armor_model(), 3);
    assert!(p.inventory.first[1].equipped());
    let effects = world.special_effects.as_mut().unwrap();
    effects.abort_equipment_effect(
        &mut world.session_seed.as_mut().unwrap().state,
        45,
        0x2082,
        0,
    )?;
    world.map.world_clock.counters[0] = 0x13c680;
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(45)
            .unwrap()
            .armor_model(),
        3,
        "Finish does not undo form"
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(world.seeded_digest("form".into()), digest);
    Ok(())
}

#[test]
fn form_failed_equipment_callback_rolls_back_model_name_inventory_and_owner() -> io::Result<()> {
    let mut world = form_world(false, 0x20ff)?;
    let state = world.session_seed.as_ref().unwrap().state.clone();
    let effects = world.special_effects.clone();
    assert!(
        world
            .apply_person_form_effect(&mut super::super::NoAssets, 45, 1)
            .is_err()
    );
    assert_eq!(world.session_seed.as_ref().unwrap().state, state);
    assert_eq!(world.special_effects, effects);
    Ok(())
}
#[test]
fn source_form_mutates_shared_model_and_name_without_granting_items() -> io::Result<()> {
    struct Assets;
    impl EventAssets for Assets {}
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        super::super::PlaybackPolicy::default(),
    );
    let seed = crate::game_state::SessionSeed::blank(
        lycoris_core::GameBuild::Usa,
        "form".into(),
        std::sync::Arc::from(vec![0; crate::game_state::ITEM_PARAMETER_BYTES]),
    )?;
    world.install_session_seed(seed.ready().unwrap().clone());
    for (value, model, length) in [(1, 1, 8), (2, 3, 6)] {
        world.apply_person_form_effect(&mut Assets, 1, value)?;
        world.sync_person_record(45);
        let record = world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(45)
            .unwrap();
        assert_eq!(record.armor_model(), model);
        assert_eq!(world.persons.get(45).unwrap().model, model);
        assert!(record.inventory.search(383, 0).is_none());
        assert!(record.inventory.search(547, 0).is_none());
        assert_eq!(
            &record.prefix()[0x2c + length * 2..0x4c],
            &vec![0; 32 - length * 2]
        );
        assert!(
            record.prefix()[0x2c..0x2c + length * 2]
                .chunks_exact(2)
                .all(|word| word == [1, 0])
        );
        // The windows' SetCharaName reads the switched name, not the disc roster.
        assert_eq!(
            world.live_personal_names().words(45),
            Some(&vec![1; length][..])
        );
    }
    Ok(())
}
