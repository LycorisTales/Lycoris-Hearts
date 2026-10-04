use super::*;
use crate::{game_state::SessionSeed, inventory::ItemInfo};
use lycoris_core::GameBuild;
use std::sync::Arc;

fn fixture() -> io::Result<World> {
    let mut parameters = vec![0u8; crate::game_state::ITEM_PARAMETER_BYTES];
    for (item, kind) in [(1, 1), (2, 2), (3, 3), (4, 3), (5, 1)] {
        parameters[item * 28 + 0x14] = kind << 4;
        parameters[item * 28 + 0x16] = 8;
    }
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "camp-equipment".into(),
        Arc::from(parameters),
    )?;
    let seed = seed.ready_mut().unwrap();
    seed.state.config.set_party([1, 0, 0, 0, 0]);
    seed.state.config.set_current_character(1);
    let person = seed.state.people.get_mut(1).unwrap();
    for (i, (item, flag)) in [(1, 1), (2, 1), (3, 1), (3, 0x81), (4, 0), (5, 0)]
        .into_iter()
        .enumerate()
    {
        person.inventory.second[i] = ItemInfo([item, 0, 1, flag]);
    }
    let mut world = World::new_session(GameBuild::Usa, super::super::PlaybackPolicy::default());
    world.install_session_seed(seed.clone());
    assert!(world.game_mode.menu.start(3));
    assert!(world.game_mode.menu.confirm());
    assert!(world.game_mode.menu.start_status_party(1, 0));
    assert!(world.game_mode.menu.start_status_personal(1));
    world.refresh_camp_presentations(None)?;
    Ok(world)
}

#[test]
fn status_square_opens_equipped_item_detail_and_consumes_its_closing_input() -> io::Result<()> {
    let mut world = fixture()?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 3;
    assert!(world.run_camp_personal_detail(crate::pad::SQUARE));
    let detail = world
        .game_mode
        .menu
        .status_personal
        .unwrap()
        .info
        .detail
        .unwrap();
    assert_eq!(detail.item, 1);
    assert_eq!(detail.entry_clock(), 0.0);
    assert!(world.run_camp_personal_detail(crate::pad::CIRCLE));
    assert_eq!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .info
            .detail
            .unwrap()
            .exit_clock(),
        None
    );
    world.game_mode.menu.tick_animation(9.0);
    assert!(world.run_camp_personal_detail(crate::pad::CIRCLE));
    assert_eq!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .info
            .detail
            .unwrap()
            .exit_clock(),
        Some(0.0)
    );
    assert!(!world.game_mode.menu.status_personal.unwrap().returning);
    assert!(world.run_camp_personal_detail(crate::pad::CROSS));
    world.game_mode.menu.tick_animation(9.0);
    assert!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .info
            .detail
            .is_none()
    );
    assert!(!world.run_camp_personal_detail(crate::pad::CIRCLE));
    Ok(())
}

#[test]
fn status_detail_uses_each_equipment_slot_and_rejects_empty_or_other_members() -> io::Result<()> {
    for (focus, expected) in [(3, 1), (4, 2), (5, 3), (6, 3)] {
        let mut world = fixture()?;
        world.game_mode.menu.status_personal.as_mut().unwrap().focus = focus;
        assert!(world.run_camp_personal_detail(crate::pad::SQUARE));
        assert_eq!(
            world
                .game_mode
                .menu
                .status_personal
                .unwrap()
                .info
                .detail
                .unwrap()
                .item,
            expected
        );
    }
    let mut world = fixture()?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 3;
    world
        .game_mode
        .menu
        .personal_facts
        .as_mut()
        .unwrap()
        .equipment[0] = None;
    assert!(world.run_camp_personal_detail(crate::pad::SQUARE));
    assert!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .info
            .detail
            .is_none()
    );
    world
        .game_mode
        .menu
        .personal_facts
        .as_mut()
        .unwrap()
        .equipment[0] = Some(1);
    world
        .game_mode
        .menu
        .personal_facts
        .as_mut()
        .unwrap()
        .current_hero = false;
    assert!(world.run_camp_personal_detail(crate::pad::SQUARE));
    assert!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .info
            .detail
            .is_none()
    );
    Ok(())
}

#[test]
fn skill_selection_saves_old_progress_clamps_new_rank_and_replaces_effects() -> io::Result<()> {
    use super::super::special_effects::SpecialEffectCollection;
    use crate::{flags::EventFlags, interpreter::Interpreter, rng::EngineRandom};
    let mut world = fixture()?;
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .people
        .get_mut(1)
        .unwrap()
        .prefix_mut()[0x58..0x5b]
        .copy_from_slice(&[1, 2, 47]);
    let mut effects = SpecialEffectCollection {
        equipment_owned: true,
        skill_parameters: vec![[0x18, 0, 0, 0, 0, 0], [0x19, 0, 0, 0, 0, 0]],
        ..Default::default()
    };
    effects.install_character_skill(&mut world.session_seed.as_mut().unwrap().state, 1)?;
    world.special_effects = Some(effects);
    let mut flags = EventFlags::from_words([0; 256]);
    for bit in 0..3 {
        flags.set(1803 + bit, true);
    }
    for bit in 0..8 {
        flags.set(4008 + bit, true);
    }
    let mut interpreter = Interpreter::new(flags, EngineRandom::from_seed(1));
    world.equip_camp_skill(&mut interpreter, 2)?;
    let person = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap();
    assert_eq!(&person.prefix()[0x58..0x5b], &[2, 5, 160]);
    let read = |base: u32, count: u32| {
        (0..count).fold(0u8, |v, bit| {
            v | (u8::from(interpreter.flags.get(base + bit)) << bit)
        })
    };
    assert_eq!(read(1800, 3), 2);
    assert_eq!(read(4000, 8), 47);
    let effects = world
        .special_effects
        .as_ref()
        .unwrap()
        .for_character(1, 0)
        .unwrap();
    assert!(!effects.contains(0xc018, 0xffff));
    assert!(effects.contains(0xc019, 0xffff));
    Ok(())
}

#[test]
fn commands_use_native_unlock_flags_and_empty_pages_remain_cancellable() {
    use super::super::camp_status_lists::PersonalList;
    let mut flags = crate::flags::EventFlags::from_words([0; 256]);
    flags.set(951, true);
    flags.set(958, true);
    flags.set(959, true);
    let first = PersonalList::new(false, 0, &flags);
    let second = PersonalList::new(false, 1, &flags);
    assert_eq!(&first.ids[..usize::from(first.count)], &[1, 8]);
    assert_eq!(&second.ids[..usize::from(second.count)], &[9]);
    let mut empty = PersonalList::new(true, 0, &flags);
    assert_eq!(empty.id(), None);
    assert!(!empty.accepts_input());
    empty.tick(9.0);
    assert!(empty.accepts_input());
}

#[test]
fn missing_host_effect_manager_is_not_evidence_of_no_native_effect() -> io::Result<()> {
    struct Assets;
    impl super::super::EventAssets for Assets {}
    let mut world = fixture()?;
    assert!(world.special_effects.is_none());
    let bytes = Arc::make_mut(
        &mut world
            .session_seed
            .as_mut()
            .unwrap()
            .resources
            .item_parameters,
    );
    bytes[5 * 28 + 6..5 * 28 + 8].copy_from_slice(&0x2012u16.to_le_bytes());
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 3;
    world.open_camp_equipment()?;
    let list = world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .equipment
        .as_mut()
        .unwrap();
    assert_eq!(list.rows[1].delta, None);
    list.selected = 1;
    list.commit_pending = true;
    let before = world.session_seed.as_ref().unwrap().state.clone();
    assert!(
        world
            .commit_camp_equipment(&mut Assets)
            .unwrap_err()
            .to_string()
            .contains("P24 equipment")
    );
    assert_eq!(world.session_seed.as_ref().unwrap().state, before);
    Ok(())
}

#[test]
fn equipment_asset_failure_rolls_back_inventory_children_and_events() -> io::Result<()> {
    struct FailingAssets {
        calls: usize,
    }
    impl super::super::EventAssets for FailingAssets {
        fn character_file_source_owned(&self) -> bool {
            true
        }
        fn character_file_span(
            &mut self,
            _: u16,
            _: u8,
            _: u16,
        ) -> io::Result<Option<crate::character_files::SourceSpan>> {
            self.calls += 1;
            Err(io::Error::other("injected equipment shared source failure"))
        }
    }
    let mut world = fixture()?;
    let seed = world.session_seed.as_mut().unwrap();
    Arc::make_mut(&mut seed.resources.item_parameters)[5 * 28..5 * 28 + 2]
        .copy_from_slice(&3001u16.to_le_bytes());
    world
        .actors
        .create(1, 0, crate::placement::character_file(1, GameBuild::Usa), 0)?;
    world.equipment_character_created(world.actors.find(1, 0).unwrap())?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 3;
    world.open_camp_equipment()?;
    let list = world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .equipment
        .as_mut()
        .unwrap();
    list.selected = 1;
    list.commit_pending = true;
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let before = (
        world.session_seed.as_ref().unwrap().state.clone(),
        format!("{:?}", world.actors),
        format!("{:?}", world.stats),
        format!("{:?}", world.events),
        format!("{:?}", world.audio_requests),
    );
    let mut assets = FailingAssets { calls: 0 };
    assert!(
        world
            .commit_camp_equipment(&mut assets)
            .unwrap_err()
            .to_string()
            .contains("injected equipment")
    );
    assert_eq!(
        assets.calls, 1,
        "failure must occur in element resource admission before child creation"
    );
    assert_eq!(world.equipment_lists, checkpoint.equipment_lists);
    assert_eq!(world.model_resources, checkpoint.model_resources);
    assert_eq!(
        before,
        (
            world.session_seed.as_ref().unwrap().state.clone(),
            format!("{:?}", world.actors),
            format!("{:?}", world.stats),
            format!("{:?}", world.events),
            format!("{:?}", world.audio_requests)
        )
    );
    assert!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .equipment
            .unwrap()
            .commit_pending
    );
    Ok(())
}

#[test]
fn hand_waits_for_entry_then_tracks_inclusive_row_endpoints() {
    let mut hand = EquipmentScrollHand::default();
    for _ in 0..9 {
        hand.tick(9, 0, true, true, 1.0);
    }
    assert_eq!(f32::from_bits(hand.x_bits), -42.0);
    for _ in 0..11 {
        hand.tick(9, 0, false, true, 1.0);
    }
    assert_eq!(f32::from_bits(hand.x_bits), 0.0);
    assert_eq!(f32::from_bits(hand.y_bits), 0.0);
    for _ in 0..11 {
        hand.tick(9, 8, false, true, 1.0);
    }
    assert_eq!(f32::from_bits(hand.y_bits), 225.0);
    assert_eq!(hand.animation, 4);
    for _ in 0..11 {
        hand.tick(9, 0, false, true, 1.0);
    }
    assert_eq!(f32::from_bits(hand.y_bits), 0.0);
    for _ in 0..11 {
        hand.tick(9, 0, false, false, 1.0);
    }
    assert_eq!(f32::from_bits(hand.x_bits), -42.0);
}

#[test]
fn accessory_commit_preserves_the_other_identical_copy_and_returns() -> io::Result<()> {
    struct Assets;
    impl super::super::EventAssets for Assets {}
    let mut world = fixture()?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 6;
    world.open_camp_equipment()?;
    let list = world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .equipment
        .as_mut()
        .unwrap();
    assert_eq!(list.count, 3);
    assert_eq!(
        list.rows[..3].iter().map(|r| r.index).collect::<Vec<_>>(),
        [2, 3, 4]
    );
    list.selected = 2;
    list.move_bits = 0;
    world.run_camp_equipment(crate::pad::CROSS, 0, 0)?;
    world.commit_camp_equipment(&mut Assets)?;
    let inventory = &world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .inventory;
    assert!(inventory.get(2).unwrap().equipped());
    assert!(!inventory.get(3).unwrap().equipped());
    assert_eq!(inventory.get(4).unwrap().0[3], 0x81);
    assert!(
        !world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .equipment
            .unwrap()
            .working
    );
    world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .run_equipment_work();
    world.game_mode.menu.tick_animation(9.0);
    assert!(
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .equipment
            .is_none()
    );
    Ok(())
}

#[test]
fn battle_commit_stops_before_inventory_or_audio_mutation() -> io::Result<()> {
    struct Assets;
    impl super::super::EventAssets for Assets {}
    let mut world = fixture()?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 3;
    world.open_camp_equipment()?;
    let list = world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .equipment
        .as_mut()
        .unwrap();
    list.selected = 1;
    list.commit_pending = true;
    world
        .session_seed
        .as_mut()
        .unwrap()
        .state
        .flags
        .set(220, true);
    let audio_before = world.audio_requests.len();
    let before = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap()
        .clone();
    let error = world.commit_camp_equipment(&mut Assets).unwrap_err();
    assert!(error.to_string().contains("inventory unchanged"));
    assert_eq!(
        &before,
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
    );
    assert_eq!(world.audio_requests.len(), audio_before);
    Ok(())
}

#[test]
fn list_wrap_requires_fresh_edges_and_detail_consumes_cancel() -> io::Result<()> {
    let mut world = fixture()?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 3;
    world.open_camp_equipment()?;
    world.game_mode.menu.tick_animation(9.0);
    world.run_camp_equipment(crate::pad::SQUARE, 0, 0)?;
    world.run_camp_equipment(crate::pad::CIRCLE, 0, 0)?;
    let list = world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .equipment
        .as_mut()
        .unwrap();
    assert!(list.working);
    assert!(list.detail_bits.is_none());
    list.count = 9;
    list.selected = 8;
    list.top = 1;
    assert!(!list.move_row(true, false));
    assert!(list.move_row(true, true));
    assert_eq!((list.selected, list.top), (0, 0));
    assert!(list.page(true, true));
    assert_eq!((list.selected, list.top), (1, 1));
    assert!(list.page(true, true));
    assert_eq!(list.selected, 8);
    assert!(list.page(true, true));
    assert_eq!((list.selected, list.top), (0, 0));
    Ok(())
}
