use super::*;

struct FormNames {
    day: Option<[u8; 32]>,
    night: Option<[u8; 32]>,
}

impl EventAssets for FormNames {
    fn person_form_name(&self, form: u32) -> Option<[u8; 32]> {
        match form {
            1 => self.day,
            2 => self.night,
            _ => None,
        }
    }
}

fn name_bytes(words: &[u16]) -> [u8; 32] {
    let mut name = [0; 32];
    for (target, word) in name.chunks_exact_mut(2).zip(words) {
        target.copy_from_slice(&word.to_le_bytes());
    }
    name
}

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
    let host = &mut crate::world::equipment_effects::FieldEffectHost::default();
    effects.execute_equipment_effect(&mut ready.state, 45, 0x2082, 0, host)?;
    if trailing {
        effects.execute_equipment_effect(&mut ready.state, 45, 0x5001, 0, host)?;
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
fn field_form_switches_use_the_matching_name_and_clear_the_previous_tail() -> io::Result<()> {
    let mut world = form_world(false, 0x201c)?;
    let flags = world.session_seed.as_ref().unwrap().state.flags.clone();
    let day = name_bytes(&[100, 200, 300]);
    let night = name_bytes(&[400]);
    let mut names = FormNames {
        day: Some(day),
        night: Some(night),
    };
    for (time, model, expected) in [(0x13c680, 1, day), (0x3b5380, 3, night), (0x13c680, 1, day)] {
        world.map.world_clock.counters[0] = time;
        world.run_field_equipment_effects(&flags, &mut names)?;
        let person = world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(45)
            .unwrap();
        assert_eq!(person.armor_model(), model);
        assert_eq!(&person.prefix()[0x2c..0x4c], &expected);
    }
    Ok(())
}

#[test]
fn night_only_override_leaves_the_day_name_unchanged() -> io::Result<()> {
    let mut world = form_world(false, 0x201c)?;
    let flags = world.session_seed.as_ref().unwrap().state.flags.clone();
    world.run_field_equipment_effects(&flags, &mut super::super::NoAssets)?;
    let day = world.live_proper_character_words(45).unwrap();
    assert!(!day.is_empty());
    let mut names = FormNames {
        day: None,
        night: Some(name_bytes(&[321])),
    };
    world.map.world_clock.counters[0] = 0x3b5380;
    world.run_field_equipment_effects(&flags, &mut names)?;
    assert_eq!(world.live_proper_character_words(45), Some(vec![321]));
    world.map.world_clock.counters[0] = 0x13c680;
    world.run_field_equipment_effects(&flags, &mut names)?;
    assert_eq!(world.live_proper_character_words(45), Some(day));
    Ok(())
}

#[test]
fn normal_save_preserves_the_original_name_without_changing_the_live_form() -> io::Result<()> {
    let mut world = form_world(false, 0x201c)?;
    world.field_active = true;
    world.application.installed = true;
    world.map.displayed = Some(366);
    world.playtime = Some(crate::playtime::PlayTime::new(1));
    let seed = world.session_seed.as_mut().unwrap();
    let flags = seed.state.flags.clone();
    let person = seed.state.people.get_mut(45).unwrap();
    person.set_armor_model(3);
    let original = name_bytes(&[777, 888]);
    person.prefix_mut()[0x2c..0x4c].copy_from_slice(&original);
    let saved = |world: &World| -> io::Result<Vec<u16>> {
        let save = world.capture_normal_save()?;
        Ok(save.state.people.get(45).unwrap().proper_name_words())
    };

    world.install_person_form_names(&mut super::super::NoAssets)?;
    assert_eq!(saved(&world)?, [777, 888]);
    let mut names = FormNames {
        day: Some(name_bytes(&[111])),
        night: Some(name_bytes(&[222])),
    };
    world.install_person_form_names(&mut names)?;
    assert_eq!(world.live_proper_character_words(45), Some(vec![222]));
    assert_eq!(saved(&world)?, [777, 888]);
    assert_eq!(world.live_proper_character_words(45), Some(vec![222]));

    // The other form had no saved name, so its save uses the normal conversion.
    world.run_field_equipment_effects(&flags, &mut names)?;
    let default_day = encode_form_name(&mut super::super::NoAssets, USA_CORNELIA)?;
    let save = world.capture_normal_save()?;
    let person = save.state.people.get(45).unwrap();
    assert_eq!(person.armor_model(), 1);
    assert_eq!(&person.prefix()[0x2c..0x4c], &default_day);
    assert_eq!(world.live_proper_character_words(45), Some(vec![111]));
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
fn form_equipment_callback_grows_by_the_shared_random() -> io::Result<()> {
    // Item 383's 0x9034 reaches the stat-growth row inside the form; it draws a
    // random open stat from the one global random table, in 2C/2E/2F/30 order,
    // like a script's D5.
    let mut world = form_world(false, 0x9034)?;
    let mut random = crate::rng::EngineRandom::from_seed(7);
    let mut expected = random.clone();
    let pick = expected.draw_modulo(4) as usize;
    world.apply_person_form_effect(&mut super::super::NoAssets, 45, 1, Some(&mut random))?;
    assert_eq!(random, expected);
    let p = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(45)
        .unwrap();
    assert_eq!(p.armor_model(), 1);
    let stats =
        [0x14, 0x18, 0x1c, 0x20].map(|o| i16::from_le_bytes([p.prefix()[o], p.prefix()[o + 1]]));
    assert_eq!(stats[pick], 999);
    assert_eq!(stats.iter().filter(|&&stat| stat == 999).count(), 1);
    Ok(())
}

#[test]
fn an_item_form_value_transforms_person_45() -> io::Result<()> {
    // A form value on another character's item: value 1 transforms person 45.
    let world = form_world(false, 0x201c)?;
    let mut state = world.session_seed.as_ref().unwrap().state.clone();
    let mut effects = world.special_effects.clone().unwrap();
    let mut assets = super::super::NoAssets;
    let mut random = crate::rng::EngineRandom::from_seed(3);
    let mut host = world.field_effect_host(&mut assets, Some(&mut random));
    effects.execute_equipment_effect(&mut state, 1, 0x2082, 1, &mut host)?;
    let p = state.people.get(45).unwrap();
    assert_eq!(p.armor_model(), 1);
    assert!(p.inventory.first[0].equipped());
    Ok(())
}
