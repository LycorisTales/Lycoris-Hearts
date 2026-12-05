use super::*;

/// Jack in the main camp: class 1, capacity 9, configured [0,3,0,3,15]
/// with costs 1/2.
#[test]
fn tec_edit_follows_add_sub_decide() {
    let mut costs = [0xffu8; 12];
    costs[0] = 1;
    costs[1] = 1;
    costs[2] = 3;
    costs[3] = 2;
    costs[9] = 5;
    let requirements = [0, 0, 15, 40, 75, 120, 165, 210, 255, 300, 350];
    let mut edit = TecEdit::open([0, 3, 0, 3, 15], 9);
    assert_eq!(edit.pending, [true, true, true, true, false]);
    assert_eq!((edit.count, edit.committed, edit.total), (0, 4, 0));
    assert!(!edit.add(9, &costs, &requirements, 299), "level 299 < 300");
    assert!(
        !edit.add(10, &costs, &requirements, 999),
        "Volty ID is not a pick"
    );
    assert!(edit.add(2, &costs, &requirements, 15));
    assert!(edit.add(9, &costs, &requirements, 300));
    assert_eq!((edit.count, edit.total), (2, 8));
    assert!(!edit.add(3, &costs, &requirements, 300), "2 > remaining 1");
    assert!(edit.add(1, &costs, &requirements, 300));
    assert_eq!(edit.working, [2, 9, 1, 3, 15]);
    assert_eq!(edit.pending, [false, false, false, true, false]);
    assert_eq!(edit.sub(&costs), (true, None));
    assert_eq!((edit.count, edit.total), (2, 8));
    assert_eq!(edit.working[2], 0, "restored original");
    assert!(edit.pending[2]);
    assert_eq!(edit.decide(&costs), Some([2, 9, 15, 15, 15]));
    // Deciding charges each decided slot with slot 2 (original 0, cost 1),
    // not with its own technique.
    assert_eq!((edit.committed, edit.total), (2, 2));
    // The window shows the decided slots' own costs instead.
    assert_eq!(
        edit.shown_total(&costs),
        i32::from(costs[2]) + i32::from(costs[9])
    );
    assert_eq!(edit.pending, [false; 5]);
    // Circle with nothing picked re-decides the originals: slot 4 holds 15,
    // whose cost reads 0xFF (no table byte past 11).
    let mut cancel = TecEdit::open([0, 3, 0, 3, 15], 9);
    assert_eq!(cancel.sub(&costs), (false, Some([0, 3, 0, 3, 15])));
    assert_eq!(cancel.total, 4 * 0xff);
    // Five picks read the cleared pending byte: technique 0.
    let mut full = TecEdit::open([0, 1, 0, 1, 0], 20);
    full.count = 5;
    assert_eq!(full.decide(&costs), Some([0, 1, 0, 1, 0]));
    assert_eq!(full.total, 5);
    let mut empty = TecEdit::open([15; 5], 9);
    assert_eq!(empty.decide(&costs), None, "DecideTec refuses zero picks");
    assert_eq!(empty.sub(&costs), (false, None));
}

/// Two gear rows and two Tec slots left: the personal-data update moves a
/// vanished focus down, and u2's rebuilt right link is the first Tec point.
#[test]
fn personal_cursor_settles_and_relinks_on_fewer_points() {
    let points = [1, 2, 3, 4, 7, 8];
    assert_eq!(personal_focus_settle(&points, 11), 8);
    assert_eq!(personal_focus_settle(&points, 6), 4);
    assert_eq!(personal_focus_settle(&points, 7), 7);
    assert_eq!(personal_focus_settle(&[], 11), 2);
    assert_eq!(
        personal_focus_step(&points, [None; 2], 2, crate::pad::RIGHT),
        Some(7)
    );
}

use crate::{
    checkpoint::WorldState,
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    world::PlaybackPolicy,
};
use lycoris_core::GameBuild;
use std::sync::Arc;

#[test]
fn selected_personal_stats_use_existing_party_formula_and_checkpoint() -> io::Result<()> {
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "personal-status".into(),
        Arc::from(vec![0u8; ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("missing ready seed"))?;
    ready.state.config.set_party([1, 2, 0, 0, 0]);
    ready.state.config.set_current_character(2);
    ready.state.flags.set(319, true);
    for (base, id) in [(146u32, 0u8), (150, 3), (154, 0), (158, 3), (162, 15)] {
        for bit in 0..4 {
            ready.state.flags.set(base + bit, id & (1 << bit) != 0);
        }
    }
    for id in [1u32, 8, 9] {
        ready.state.flags.set(950 + id, true);
    }
    let mut item_table = vec![0u8; ITEM_PARAMETER_BYTES];
    for (item, kind) in [(1usize, 1u8), (2, 1), (3, 2), (4, 3), (5, 3), (6, 2)] {
        item_table[item * 28 + 0x14] = kind << 4;
    }
    item_table[28 + 0x18] = (1 << 7) | (9 << 3);
    ready.resources.item_parameters = Arc::from(item_table);
    let person = ready
        .state
        .people
        .get_mut(2)
        .ok_or_else(|| io::Error::other("person 2"))?;
    person.prefix_mut()[0x25] = 12;
    person.prefix_mut()[0x77] = 17;
    person.prefix_mut()[0x14..0x16].copy_from_slice(&34i16.to_le_bytes());
    for (index, item) in [1u8, 2, 3, 4, 5, 6].into_iter().enumerate() {
        person.inventory.second[index] = crate::inventory::ItemInfo([item, 0, 1, 1]);
    }
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.game_mode.menu.start(3));
    assert!(!world.game_mode.menu.start_status_party(2, 1));
    assert!(world.game_mode.menu.confirm());
    assert!(world.game_mode.menu.start_status_party(2, 1));
    assert!(world.game_mode.menu.start_status_personal(2));
    let first = world
        .camp_personal_presentation()?
        .ok_or_else(|| io::Error::other("no personal facts"))?;
    assert_eq!(first.character, 2);
    assert_eq!(first.stats.level, 12);
    assert_eq!(first.stats.strength, 34);
    assert_eq!(
        first.attacks,
        CampAttackFacts {
            style: 17,
            weapon_class: 1,
            capacity: 9,
            configured: Some([0, 3, 0, 3, 15])
        }
    );

    assert_eq!(first.equipment, [Some(1), Some(2), Some(3), Some(4)]);
    assert_eq!(
        &first.commands.ids[..usize::from(first.commands.count)],
        &[1, 8]
    );
    world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .command_page = 1;
    let second = world.camp_personal_presentation()?.unwrap();
    assert_eq!(
        &second.commands.ids[..usize::from(second.commands.count)],
        &[9]
    );
    assert_ne!(first, second);
    world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .command_page = 0;
    let checkpoint = WorldState::capture(&world);
    world.game_mode.menu.status_personal = None;
    checkpoint.restore(&mut world)?;
    assert_eq!(world.camp_personal_presentation()?, Some(first));
    world.refresh_camp_presentations(None)?;
    assert_eq!(world.game_mode.menu.personal_facts, Some(first));
    let mut interpreter = crate::interpreter::Interpreter::new(
        world.session_seed.as_ref().unwrap().state.flags.clone(),
        crate::rng::EngineRandom::from_seed(1),
    );
    let cross = crate::pad::Ps2PadState {
        connected: true,
        pressed: crate::pad::CROSS,
        ..Default::default()
    };

    world.run_application_mode(&mut interpreter, cross, 1.)?;
    assert_eq!(
        world.game_mode.menu.page,
        crate::world::game_mode::CampPage::PersonalStatus
    );
    // Skills and Commands admit their child windows in both policies.
    // Opening either list must preserve the character's inventory.
    let parent_checkpoint = WorldState::capture(&world);
    let original_policy = world.policy.accuracy;
    for accuracy in [
        crate::accuracy::AccuracyPolicy::Strict,
        crate::accuracy::AccuracyPolicy::Preview,
    ] {
        for focus in [2, 12] {
            parent_checkpoint.restore(&mut world)?;
            world.policy.accuracy = accuracy;
            world.game_mode.menu.status_personal.as_mut().unwrap().focus = focus;
            let inventory = world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(2)
                .unwrap()
                .inventory
                .clone();
            world.run_application_mode(&mut interpreter, cross, 1.)?;
            let parent = world.game_mode.menu.status_personal.unwrap();
            assert_eq!(parent.focus, focus);
            assert!(parent.equipment.is_none() && parent.tec.is_none() && parent.volty.is_none());
            assert_eq!(parent.list.unwrap().skills, focus == 2);
            assert_eq!(
                world
                    .session_seed
                    .as_ref()
                    .unwrap()
                    .state
                    .people
                    .get(2)
                    .unwrap()
                    .inventory,
                inventory
            );
        }
    }
    parent_checkpoint.restore(&mut world)?;
    world.policy.accuracy = original_policy;
    interpreter.flags.set(319, false);
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .flags
        .set(319, false);
    let press = |pressed| crate::pad::Ps2PadState {
        connected: true,
        pressed,
        ..Default::default()
    };
    // The focus graph needs the source Tec record for row validity.
    let unowned = world
        .run_application_mode_with_repeat(&mut interpreter, press(0), crate::pad::DOWN, 0, 1.)
        .unwrap_err();
    assert!(unowned.to_string().contains("Tec record"));
    let mut costs = [0xffu8; 12];
    costs[0] = 1;
    costs[3] = 2;
    world.camp_technique_costs.insert((2, 17, 1), costs);
    world.refresh_camp_presentations(None)?;
    let facts = world.game_mode.menu.personal_facts.clone().unwrap();
    assert_eq!(facts.technique_rows()?, Some([0, 3, 0, 3, 15]));
    assert_eq!(facts.volty_available(), Some(false));
    assert!(!facts.commands_available);
    assert_eq!(
        personal_focus_points(&facts)?,
        Some(vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10])
    );
    world.run_application_mode_with_repeat(&mut interpreter, press(0), crate::pad::DOWN, 0, 1.)?;
    assert_eq!(world.game_mode.menu.status_personal.unwrap().focus, 2);

    world.run_application_mode_with_repeat(&mut interpreter, press(0), crate::pad::RIGHT, 0, 1.)?;
    assert_eq!(world.game_mode.menu.status_personal.unwrap().focus, 2);
    for _ in 0..5 {
        world.run_application_mode(&mut interpreter, press(0), 1.)?;
    }
    world.run_application_mode_with_repeat(&mut interpreter, press(0), crate::pad::RIGHT, 0, 1.)?;
    // u2 right is list position 6: the first Tec row.
    assert_eq!(world.game_mode.menu.status_personal.unwrap().focus, 7);
    for _ in 0..6 {
        world.run_application_mode(&mut interpreter, press(0), 1.)?;
    }

    let unowned = world
        .run_application_mode(&mut interpreter, press(crate::pad::CROSS), 1.)
        .unwrap_err();
    assert!(
        unowned.to_string().contains("hero skill table"),
        "{unowned}"
    );
    world.camp_hero_skill_requirements =
        Some([[0, 0, 15, 40, 75, 120, 165, 210, 255, 300, 350]; 4]);
    world.refresh_camp_presentations(None)?;
    let sound_ids = |world: &mut World| {
        world
            .take_audio_publication(1, 1.)
            .requests
            .iter()
            .filter_map(|request| match request.kind {
                crate::world::audio::AudioRequestKind::SePlay { bank: 0, id, .. } => Some(id),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let _ = sound_ids(&mut world);
    // Edit from slot 4; the one-slot Decide below removes it.
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 10;
    world.run_application_mode(&mut interpreter, press(crate::pad::CROSS), 1.)?;
    assert_eq!(
        sound_ids(&mut world),
        [crate::world::game_mode::CampSound::Ok.id()]
    );
    let tec = world.game_mode.menu.status_personal.unwrap().tec.unwrap();
    assert_eq!(tec.edit.pending, [true, true, true, true, false]);
    assert_eq!(
        world.game_mode.menu.status_personal.unwrap().switch_target,
        Some(crate::world::game_mode::PersonalSection::Tec)
    );
    // Row 0 (cost 1, level requirement 0) fills slot 0.
    world.run_application_mode(&mut interpreter, press(crate::pad::CROSS), 1.)?;
    assert_eq!(
        sound_ids(&mut world),
        [crate::world::game_mode::CampSound::Ok.id()]
    );
    let tec = world.game_mode.menu.status_personal.unwrap().tec.unwrap();
    assert_eq!(
        (tec.edit.count, tec.edit.total, tec.edit.working[0]),
        (1, 1, 0)
    );
    // Up rings to Decide.
    world.run_application_mode_with_repeat(&mut interpreter, press(0), crate::pad::UP, 0, 1.)?;
    assert_eq!(
        sound_ids(&mut world),
        [crate::world::game_mode::CampSound::Cursor.id()]
    );
    assert_eq!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .tec
            .unwrap()
            .row,
        10
    );
    for _ in 0..6 {
        world.run_application_mode(&mut interpreter, press(0), 1.)?;
    }
    world.run_application_mode(&mut interpreter, press(crate::pad::CROSS), 1.)?;
    assert!(
        !world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .tec
            .unwrap()
            .list_working
    );

    let nibble = |base: u32| {
        (0..4).fold(0u8, |value, bit| {
            value | (u8::from(interpreter.flags.get(base + bit)) << bit)
        })
    };
    assert_eq!([146, 150, 154, 158, 162].map(nibble), [0, 15, 15, 15, 15]);
    world.refresh_camp_presentations(None)?;
    assert_eq!(
        world
            .game_mode
            .menu
            .personal_facts
            .clone()
            .unwrap()
            .attacks
            .configured,
        Some([0, 15, 15, 15, 15])
    );

    world.run_application_mode(&mut interpreter, press(0), 1.)?;
    let child = world.game_mode.menu.status_personal.unwrap();
    assert_eq!(child.tec.unwrap().list_exit_clock(), Some(0.0));
    for _ in 0..10 {
        world.run_application_mode(&mut interpreter, press(0), 1.)?;
    }
    let child = world.game_mode.menu.status_personal.unwrap();
    assert!(child.tec.is_none());
    assert_eq!(child.rebuild_countdown, -1);
    assert_eq!(child.sections_exit_clock(), None);
    assert_eq!(
        child.rebuilt_target,
        Some(crate::world::game_mode::PersonalSection::Tec)
    );
    assert_eq!(child.focus, 7, "UpdatPersonalData steps down to slot 1");
    // Volty owns open/move/close sounds after its entry clock settles.
    costs[10] = 1;
    world.camp_technique_costs.insert((2, 17, 1), costs);
    world.refresh_camp_presentations(None)?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 13;
    let _ = sound_ids(&mut world);
    world.run_application_mode(&mut interpreter, press(crate::pad::CROSS), 1.)?;
    assert_eq!(
        sound_ids(&mut world),
        [crate::world::game_mode::CampSound::Ok.id()]
    );
    for _ in 0..10 {
        world.run_application_mode(&mut interpreter, press(0), 1.)?;
    }
    world.run_application_mode_with_repeat(&mut interpreter, press(0), crate::pad::DOWN, 0, 1.)?;
    assert_eq!(
        sound_ids(&mut world),
        [crate::world::game_mode::CampSound::Cursor.id()]
    );
    for _ in 0..6 {
        world.run_application_mode(&mut interpreter, press(0), 1.)?;
    }
    world.run_application_mode(&mut interpreter, press(crate::pad::CIRCLE), 1.)?;
    assert_eq!(
        sound_ids(&mut world),
        [crate::world::game_mode::CampSound::Cancel.id()]
    );
    for _ in 0..12 {
        world.run_application_mode(&mut interpreter, press(0), 1.)?;
    }
    assert!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .volty
            .is_none()
    );
    // L1 wraps the two-member party to index 0, character 1.
    world.run_application_mode(&mut interpreter, press(crate::pad::L1), 1.)?;
    let child = world.game_mode.menu.status_personal.unwrap();
    assert_eq!((child.party_index, child.character), (0, 1));
    world.run_application_mode(&mut interpreter, press(crate::pad::R1), 1.)?;
    let child = world.game_mode.menu.status_personal.unwrap();
    assert_eq!((child.party_index, child.character), (1, 2));
    let circle = press(crate::pad::CIRCLE);
    world.run_application_mode(&mut interpreter, circle, 1.)?;
    assert!(world.game_mode.menu.status_personal.unwrap().returning);
    assert_eq!(
        world.game_mode.menu.page,
        crate::world::game_mode::CampPage::PersonalStatus
    );
    world.run_application_mode(&mut interpreter, crate::pad::Ps2PadState::default(), 1.)?;
    assert_eq!(
        world.game_mode.menu.page,
        crate::world::game_mode::CampPage::Status
    );
    assert!(world.game_mode.menu.status_personal.is_none());
    assert_eq!(world.game_mode.menu.status_party.unwrap().selected, 1);
    world.refresh_camp_presentations(None)?;
    assert!(world.game_mode.menu.personal_facts.is_none());
    Ok(())
}

/// The equipment select window's refresh: with no armour the
/// accessories sit in rows 1 and 2, and the slot-1-first swap exchanges the
/// fixed rows 2 and 3; flag 0x212 greys the slots of the current member.
#[test]
fn equip_select_refresh_swaps_fixed_rows_and_greys_on_flag_530() -> io::Result<()> {
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "equip-select-refresh".into(),
        Arc::from(vec![0u8; ITEM_PARAMETER_BYTES]),
    )?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("missing ready seed"))?;
    ready.state.config.set_party([1, 2, 0, 0, 0]);
    ready.state.config.set_current_character(2);
    let mut item_table = vec![0u8; ITEM_PARAMETER_BYTES];
    for (item, kind) in [(1usize, 1u8), (4, 3), (5, 3)] {
        item_table[item * 28 + 0x14] = kind << 4;
    }
    ready.resources.item_parameters = Arc::from(item_table);
    let person = ready
        .state
        .people
        .get_mut(2)
        .ok_or_else(|| io::Error::other("person 2"))?;
    person.inventory.second[0] = crate::inventory::ItemInfo([1, 0, 1, 1]);
    person.inventory.second[1] = crate::inventory::ItemInfo([4, 0, 1, 0x81]);
    person.inventory.second[2] = crate::inventory::ItemInfo([5, 0, 1, 1]);
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    let facts = world.prepare_camp_personal_presentation(1, 2, 0, 0)?;
    assert_eq!(facts.equipment, [Some(1), Some(4), None, Some(5)]);
    assert!(!facts.equipment_greyed);
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .flags
        .set(0x212, true);
    assert!(
        world
            .prepare_camp_personal_presentation(1, 2, 0, 0)?
            .equipment_greyed
    );
    Ok(())
}

/// The technique list's fits test uses (capacity - total) & 0xFF, so a total
/// past the capacity wraps; five picks grey every row.
#[test]
fn tec_list_rows_grey_on_the_wrapped_remaining_byte() {
    let mut edit = TecEdit::open([15; 5], 9);
    edit.total = 4 * 0xff;
    // (9 - 1020) & 0xFF = 0x0D: a cost of 13 fits, 14 does not.
    assert!(!edit.row_dimmed(13, true));
    assert!(edit.row_dimmed(14, true));
    assert!(edit.row_dimmed(0, false));
    edit.total = 0;
    edit.count = 5;
    assert!(edit.row_dimmed(0, true));
}
