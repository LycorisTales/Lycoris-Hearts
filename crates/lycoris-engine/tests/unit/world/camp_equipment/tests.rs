use super::*;
use crate::{game_state::SessionSeed, inventory::ItemInfo};
use lycoris_core::GameBuild;
use std::sync::Arc;

#[path = "skill_tests.rs"]
mod skills;

fn battle_fixture() -> io::Result<(World, crate::actors::ActorId)> {
    use crate::combat::{
        action::ActionState,
        assets::BattleSourceTables,
        character::{BattleCharacter, CharacterParameters},
        parameters::BattleParameters,
        runtime::BattleRuntime,
        setup::{BattleOrder, BattleSetup, OrderFlags},
    };
    let mut world = fixture()?;
    let seed = world.session_seed.as_mut().unwrap();
    seed.state.flags.set(220, true);
    let person = seed.state.people.get_mut(1).unwrap();
    for (at, value) in [(0, 73i32), (4, 100), (12, 9999)] {
        person.prefix_mut()[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    person.prefix_mut()[0x14..0x16].copy_from_slice(&25i16.to_le_bytes());
    person.prefix_mut()[0x24] = 80;
    person.prefix_mut()[0x54] = 3;
    person.set_armor_model(1);
    let items = Arc::make_mut(&mut seed.resources.item_parameters);
    items[28 + 0x18..28 + 0x1c].copy_from_slice(&(8u32 << 11).to_le_bytes());
    items[5 * 28 + 0x18..5 * 28 + 0x1c].copy_from_slice(&(44u32 << 11).to_le_bytes());
    let tables = Arc::new(BattleSourceTables {
        item_parameters: seed.resources.item_parameters.clone(),
        ..Default::default()
    });
    let order = BattleOrder {
        character: 1,
        instance: 0,
        stand: 0,
        placement_a: 0,
        placement_b: 0,
        placement_c: 0,
        flags: OrderFlags(0),
    };
    let parameters = BattleParameters::initialize(order, seed.state.people.get(1), &tables)?;
    world
        .actors
        .create(1, 0, crate::placement::character_file(1, GameBuild::Usa), 0)?;
    let actor = world.actors.find(1, 0).unwrap();
    world.equipment_character_created(actor)?;
    // Modelled battle fixture: numeric-only equipment changes retain this
    // body while the independent Standard loader performs its no-change run.
    world.actors.get_mut(actor).unwrap().modelling_selector = Some(1);
    world.actors.get_mut(actor).unwrap().data_attached = true;
    world.actors.get_mut(actor).unwrap().shared_model_load = Some(0);
    let mut character = BattleCharacter::new(
        actor,
        order,
        CharacterParameters {
            hp: parameters.hp(),
            hp_max: parameters.hp_max(),
            damage: parameters.damage_stats(),
            volty: parameters.volty(),
            ailment: parameters.ailment(),
        },
        ActionState::new(true, [0, 1, 2, 3, 4], 4),
    )?;
    character.attach_status = 4;
    world.battle.characters.push(character);
    world.battle.parameters.insert(actor, parameters);
    world.battle.plugins.insert(
        actor,
        super::super::battle_actors::BattlePlugins {
            ids: [0x101, 0x201, 0x301, 0x401, 0x501, 0x600],
            attached: true,
            loader_started: true,
            loader_action_stage: 3,
            ..Default::default()
        },
    );
    world.battle.progression.attached.insert(actor);
    world.battle.tables = Some(tables);
    world.battle.runtime = Some(BattleRuntime::new(BattleSetup::default(), false));
    world.battle.managers_present = true;
    // Equipment replacement runs against live battle Param/SE callbacks. The
    // field-only fixture below deliberately retains its original task state.
    world.application.records[0] = super::super::application::ProcessTask {
        status: 7,
        number: 4,
        task_present: true,
        task_ready_byte: 1,
        flags: 0,
    };
    world.refresh_camp_presentations(None)?;
    Ok((world, actor))
}

fn select_alternative(world: &mut World, focus: u8) -> io::Result<()> {
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = focus;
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
    list.selected = list.rows[..usize::from(list.count)]
        .iter()
        .position(|row| !row.equipped)
        .unwrap() as u8;
    list.commit_pending = true;
    Ok(())
}

fn set_item_effect(world: &mut World, item: usize, id: u16, value: u32) {
    let source = &mut world
        .session_seed
        .as_mut()
        .unwrap()
        .resources
        .item_parameters;
    let bytes = Arc::make_mut(source);
    bytes[item * 28 + 6..item * 28 + 8].copy_from_slice(&id.to_le_bytes());
    bytes[item * 28 + 8..item * 28 + 12].copy_from_slice(&value.to_le_bytes());
    Arc::make_mut(world.battle.tables.as_mut().unwrap()).item_parameters = source.clone();
}

fn equipment_interpreter(world: &World) -> crate::interpreter::Interpreter {
    crate::interpreter::Interpreter::new(
        world.session_seed.as_ref().unwrap().state.flags.clone(),
        crate::rng::EngineRandom::from_seed(91),
    )
}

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
fn status_detail_uses_each_members_equipment_slots_and_rejects_empty_slots() -> io::Result<()> {
    for in_battle in [false, true] {
        for hero in [true, false] {
            for (focus, expected) in [(3, 1), (4, 2), (5, 3), (6, 3)] {
                let mut world = if in_battle {
                    battle_fixture()?.0
                } else {
                    fixture()?
                };
                if !hero {
                    // Jack is the inspected companion; the active hero is another
                    // party member. Even the equip lock must not prevent inspection.
                    let state = &mut world.session_seed.as_mut().unwrap().state;
                    state.config.set_party([1, 2, 0, 0, 0]);
                    state.config.set_current_character(2);
                    state.flags.set(530, true);
                    world.refresh_camp_presentations(None)?;
                }
                assert_eq!(
                    world.game_mode.menu.personal_facts.unwrap().current_hero,
                    hero
                );
                let state = world.session_seed.as_ref().unwrap().state.clone();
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
                world.game_mode.menu.tick_animation(9.0);
                assert!(world.run_camp_personal_detail(crate::pad::CIRCLE));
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
                assert!(!world.game_mode.menu.status_personal.unwrap().returning);
                assert!(
                    world
                        .game_mode
                        .menu
                        .status_personal
                        .unwrap()
                        .equipment
                        .is_none()
                );
                assert_eq!(world.session_seed.as_ref().unwrap().state, state);
            }
        }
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
fn field_and_battle_weapon_commits_pass_native_hidden_and_visible_modes() -> io::Result<()> {
    struct Assets;
    impl super::super::EventAssets for Assets {
        fn character_file_source_owned(&self) -> bool {
            true
        }
        fn character_file_span(
            &mut self,
            character: u16,
            kind: u8,
            selector: u16,
        ) -> io::Result<Option<crate::character_files::SourceSpan>> {
            Ok((character == 3001 && kind == 0 && selector == 1).then_some(
                crate::character_files::SourceSpan {
                    disk: 2038,
                    offset: 0,
                    length: 40,
                },
            ))
        }
    }
    for in_battle in [false, true] {
        let (mut world, actor) = if in_battle {
            battle_fixture()?
        } else {
            // Field equipment has neither flag220 nor a live battle
            // task. Clearing only the flag on a battle fixture makes
            // field effect admission correctly refuse the mixed state.
            let mut world = fixture()?;
            world
                .actors
                .create(1, 0, crate::placement::character_file(1, GameBuild::Usa), 0)?;
            let actor = world.actors.find(1, 0).unwrap();
            world.equipment_character_created(actor)?;
            (world, actor)
        };
        let bytes = Arc::make_mut(
            &mut world
                .session_seed
                .as_mut()
                .unwrap()
                .resources
                .item_parameters,
        );
        bytes[5 * 28..5 * 28 + 2].copy_from_slice(&3001u16.to_le_bytes());
        select_alternative(&mut world, 3)?;
        let previous = in_battle.then(|| world.battle.parameters[&actor].clone());
        if in_battle {
            let plugin = world.battle.plugins.get_mut(&actor).unwrap();
            plugin.attack_keys = [7, 8, 9];
            plugin.runtime_set_flags.insert(14, 0x71);
            plugin.ai_aux.revenge = [19; 13];
        }
        world.commit_camp_equipment(&mut Assets)?;
        let person = world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap();
        assert!(!person.inventory.get(0).unwrap().equipped());
        assert!(person.inventory.get(5).unwrap().equipped());
        let list = world.equipment_lists.get(usize::from(actor.index)).unwrap();
        let element = list
            .elements()
            .iter()
            .find(|element| element.item == 5)
            .unwrap();
        assert_eq!(element.models[0].number, 3001);
        assert_eq!(element.models[0].character.is_some(), in_battle);
        if !in_battle {
            continue;
        }
        let previous = previous.unwrap();
        let child = element.models[0].character.unwrap();
        assert_eq!(world.actors.get(child).unwrap().shared_model_load, Some(1));
        assert!(!world.actors.get(child).unwrap().data_attached);
        assert_eq!(world.battle.parameters[&actor], previous);
        world.game_mode.menu.exit_stage = 1;
        world.prepare_camp_equipment_return(&mut Assets)?;
        let refreshed = &world.battle.parameters[&actor];
        assert_eq!(refreshed.equipment[0], Some(5));
        assert_eq!(refreshed.status2.attack, 69);
        assert_eq!(refreshed.life, previous.life);
        assert_eq!(world.battle.plugins[&actor].attack_keys, [7, 8, 9]);
        assert_eq!(world.battle.plugins[&actor].runtime_set_flags[&14], 0x71);
        assert_eq!(world.battle.plugins[&actor].ai_aux.revenge, [19; 13]);
        assert!(!world.battle_camp_equipment_return_ready());
        world.prepare_camp_equipment_return(&mut Assets)?;
        assert!(
            !world.battle_camp_equipment_return_ready(),
            "weapon read is pending"
        );
        // Advance only the fixture's explicit read receipt, not a game Run.
        world.actors.get_mut(child).unwrap().shared_model_load = Some(0);
        world.actors.get_mut(child).unwrap().model_load = crate::actors::ModelLoadState::Idle;
        for _ in 0..4 {
            world.prepare_camp_equipment_return(&mut Assets)?;
        }
        assert!(world.battle_camp_equipment_return_ready());
        world
            .battle
            .character_mut(actor)
            .unwrap()
            .action
            .pending_kind = Some(7);
        world.prepare_camp_equipment_return(&mut Assets)?;
        assert_eq!(
            world.battle.character(actor).unwrap().action.pending_kind,
            Some(7)
        );
    }
    Ok(())
}

#[test]
fn battle_preview_uses_live_equipment_effects_without_leaking_hp_then_commit_and_exit_replay()
-> io::Result<()> {
    struct Assets;
    impl super::super::EventAssets for Assets {}
    let (mut world, actor) = battle_fixture()?;
    set_item_effect(&mut world, 1, 0x2019, 0xffff_000a);
    set_item_effect(&mut world, 5, 0x2019, 0xffff_001e);
    let mut interpreter = equipment_interpreter(&world);
    world.camp_battle_equipment_effect(
        1,
        0x2019,
        0xffff_000a,
        false,
        Some(&mut interpreter.random),
    )?;
    world.battle_flush_effects_with_scripts(&mut Assets, &mut interpreter)?;
    world.refresh_camp_presentations(None)?;
    assert_eq!(world.battle.parameters[&actor].status2.attack, 43);
    let previous = world.session_seed.as_ref().unwrap().state.clone();
    let effects = format!("{:?}", world.battle.effects);
    let parameter = world.battle.parameters[&actor].clone();
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 3;
    world.open_camp_equipment_with_scripts(&mut interpreter)?;
    assert_eq!(world.session_seed.as_ref().unwrap().state, previous);
    assert_eq!(world.battle.parameters[&actor], parameter);
    assert_eq!(format!("{:?}", world.battle.effects), effects);
    let list = world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .equipment
        .as_mut()
        .unwrap();
    assert_eq!(list.rows[1].delta.unwrap()[1], 56);
    list.selected = 1;
    list.commit_pending = true;
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let saved_interpreter = interpreter.transaction_snapshot();
    let trace_len = interpreter.trace().len();
    let mut expected = None;
    for _ in 0..2 {
        world.commit_camp_equipment_with_scripts(&mut Assets, Some(&mut interpreter))?;
        let parameter = &world.battle.parameters[&actor];
        assert_eq!(
            i16::from_le_bytes(parameter.life[0x16..0x18].try_into().unwrap()),
            30
        );
        assert_eq!(
            parameter.equipment[0],
            Some(1),
            "SetEquipment is deferred to Exit2"
        );
        assert_eq!(parameter.status2.attack, 63);
        let owner = world
            .battle
            .effects
            .owner(super::super::battle_effects::effect_identity(
                world.battle.character(actor).unwrap(),
            ))
            .unwrap();
        assert_eq!(owner.elements.len(), 1);
        assert_eq!(owner.elements[0].value, 0xffff_001e);
        world.game_mode.menu.exit_stage = 1;
        world.prepare_camp_equipment_return_with_scripts(&mut Assets, Some(&mut interpreter))?;
        assert_eq!(world.battle.parameters[&actor].status2.attack, 99);
        let live = world.battle.character(actor).unwrap();
        assert_eq!((live.hp, live.volty.value, live.ailment), (73, 80, 3));
        let outcome = (
            world.seeded_digest("battle-equipment".into()),
            interpreter.random.state(),
        );
        if let Some(expected) = &expected {
            assert_eq!(&outcome, expected);
        } else {
            expected = Some(outcome);
        }
        checkpoint.restore(&mut world)?;
        interpreter.rollback(saved_interpreter.transaction_snapshot(), trace_len);
    }
    Ok(())
}

#[test]
fn battle_equipment_failure_after_old_abort_restores_inventory_effects_hp_and_rng() -> io::Result<()>
{
    struct Assets;
    impl super::super::EventAssets for Assets {}
    let (mut world, actor) = battle_fixture()?;
    let mut interpreter = equipment_interpreter(&world);
    select_alternative(&mut world, 3)?;
    // Native source cannot contain this marker type. Admission failure occurs
    // after the old compact index/effect phase, so host rollback is essential.
    set_item_effect(&mut world, 1, 0x2019, 0xffff_000a);
    set_item_effect(&mut world, 5, 0x5083, 0);
    world.camp_battle_equipment_effect(
        1,
        0x2019,
        0xffff_000a,
        false,
        Some(&mut interpreter.random),
    )?;
    world.battle_flush_effects_with_scripts(&mut Assets, &mut interpreter)?;
    let before = world.seeded_digest("battle-equipment-failure".into());
    let random = interpreter.random.clone();
    let trace = interpreter.trace().len();
    let error = world
        .commit_camp_equipment_with_scripts(&mut Assets, Some(&mut interpreter))
        .unwrap_err();
    assert!(error.to_string().contains("outside the retail switch"));
    assert_eq!(
        world.seeded_digest("battle-equipment-failure".into()),
        before
    );
    assert_eq!(interpreter.random, random);
    assert_eq!(interpreter.trace().len(), trace);
    assert_eq!(world.battle.character(actor).unwrap().hp, 73);
    assert_eq!(
        world
            .battle
            .effects
            .owner(super::super::battle_effects::effect_identity(
                world.battle.character(actor).unwrap()
            ))
            .unwrap()
            .elements[0]
            .value,
        0xffff_000a
    );
    Ok(())
}

#[test]
fn battle_armor_commit_changes_saved_selector_without_field_reload_or_motion_replacement()
-> io::Result<()> {
    struct NoReload;
    impl super::super::EventAssets for NoReload {
        fn model_selection_exists(
            &mut self,
            _: lycoris_core::DiskIndex,
            _: u8,
        ) -> io::Result<Option<bool>> {
            panic!("battle armor must skip the native field model-read branch");
        }
    }
    let (mut world, actor) = battle_fixture()?;
    let seed = world.session_seed.as_mut().unwrap();
    let bytes = Arc::make_mut(&mut seed.resources.item_parameters);
    bytes[6 * 28..6 * 28 + 2].copy_from_slice(&3u16.to_le_bytes());
    bytes[6 * 28 + 0x14] = 2 << 4;
    bytes[6 * 28 + 0x16] = 8;
    seed.state.people.get_mut(1).unwrap().inventory.second[6] = ItemInfo([6, 0, 1, 0]);
    let before = format!("{:?}", world.actors.get(actor).unwrap().anim);
    select_alternative(&mut world, 4)?;
    world.commit_camp_equipment(&mut NoReload)?;
    assert_eq!(
        world
            .session_seed
            .as_ref()
            .unwrap()
            .state
            .people
            .get(1)
            .unwrap()
            .armor_model(),
        3
    );
    assert_eq!(
        format!("{:?}", world.actors.get(actor).unwrap().anim),
        before
    );
    assert!(!world.game_mode.equipment_return_pending);
    assert_eq!(world.battle.parameters[&actor].equipment[1], Some(2));
    Ok(())
}

#[test]
fn battle_exit2_refreshes_once_without_a_commit_and_waits_only_for_the_hero_attach_range()
-> io::Result<()> {
    struct Assets;
    impl super::super::EventAssets for Assets {}
    let (mut world, actor) = battle_fixture()?;
    // Isolate Exit2's selected-hero gate with native LoaderBase (Reload=0).
    // The Standard loader's retained task is covered in battle_actors tests.
    world.battle.plugins.get_mut(&actor).unwrap().ids[1] = 0x200;
    // SieveByHero uses the configured identity, not its Pad/Action selection.
    world.battle.character_mut(actor).unwrap().controlled_hero = false;
    world.battle.character_mut(actor).unwrap().attach_status = 2;
    world
        .battle
        .character_mut(actor)
        .unwrap()
        .action
        .pending_kind = Some(7);
    world.game_mode.menu.exit_stage = 1;
    world.prepare_camp_equipment_return(&mut Assets)?;
    assert!(world.game_mode.menu.battle_equipment_refreshed);
    assert!(!world.battle_camp_equipment_return_ready());
    assert_eq!(
        world.battle.character(actor).unwrap().action.pending_kind,
        Some(7)
    );
    assert!(!world.battle.character(actor).unwrap().action.motion_locked);
    world
        .battle
        .character_mut(actor)
        .unwrap()
        .action
        .pending_kind = Some(8);
    let saved = crate::checkpoint::WorldState::capture(&world);
    world.prepare_camp_equipment_return(&mut Assets)?;
    assert_eq!(
        world.battle.character(actor).unwrap().action.pending_kind,
        Some(8)
    );
    world.battle.character_mut(actor).unwrap().attach_status = 4;
    assert!(world.battle_camp_equipment_return_ready());
    saved.restore(&mut world)?;
    assert!(world.game_mode.menu.battle_equipment_refreshed);
    assert!(!world.battle_camp_equipment_return_ready());
    // A missing configured character does not create an owner or set+187.
    world.battle.characters.clear();
    world.game_mode.menu.battle_equipment_refreshed = false;
    world.prepare_camp_equipment_return(&mut Assets)?;
    assert!(!world.game_mode.menu.battle_equipment_refreshed);
    assert!(world.battle_camp_equipment_return_ready());
    Ok(())
}

#[test]
fn battle_camp_item_dispatch_waits_for_exit2_reset_and_attach_gate() -> io::Result<()> {
    use crate::combat::action::ItemUse;
    struct Assets;
    impl super::super::EventAssets for Assets {
        fn character_file_span(
            &mut self,
            character: u16,
            kind: u8,
            selector: u16,
        ) -> io::Result<Option<crate::character_files::SourceSpan>> {
            Ok((character == 1 && kind == 1 && selector == 1).then_some(
                crate::character_files::SourceSpan {
                    disk: 2038,
                    offset: 0,
                    length: 40,
                },
            ))
        }
    }
    let (mut world, actor) = battle_fixture()?;
    let item = ItemUse {
        number: 1,
        target_type: 3,
        motion_variant: 0,
        target: Some(actor),
        revive_identity: None,
    };
    world
        .battle
        .character_mut(actor)
        .unwrap()
        .action
        .base_status = 1;
    world
        .battle
        .progression
        .pending_camp_item_uses
        .push(super::super::battle_effects::BattleCampItemUse { actor, item });
    let mut interpreter = equipment_interpreter(&world);
    let before = world.seeded_digest("camp-ask-item".into());
    // Ask Work stores the request; repeated Runs before Exit2 do not invoke
    // DoUseItem or consume a possession row.
    for _ in 0..2 {
        world.battle_flush_camp_item_use(&mut Assets, &mut interpreter)?;
        assert_eq!(world.seeded_digest("camp-ask-item".into()), before);
        assert!(world.battle.character(actor).unwrap().action.item.is_none());
    }
    world.game_mode.stage = 3;
    world.game_mode.pending = 3;
    world.application.records[0] = super::super::application::ProcessTask {
        number: 3,
        status: 7,
        task_present: true,
        task_ready_byte: 1,
        ..Default::default()
    };
    world.game_mode.menu.request = Some(super::super::game_mode::CampRequest::Exit);
    world.game_mode.menu.exit_stage = 1;
    world.battle.character_mut(actor).unwrap().attach_status = 2;
    world.prepare_camp_equipment_return(&mut Assets)?;
    assert!(world.game_mode.menu.battle_equipment_refreshed);
    assert!(world.battle.character(actor).unwrap().action.motion_locked);
    world.advance_application_mode(false);
    world.battle_flush_camp_item_use(&mut Assets, &mut interpreter)?;
    assert_eq!(world.game_mode.menu.exit_stage, 1);
    assert_eq!(world.battle.progression.pending_camp_item_uses.len(), 1);
    assert!(world.battle.character(actor).unwrap().action.item.is_none());

    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    let saved_interpreter = interpreter.transaction_snapshot();
    let trace_len = interpreter.trace().len();
    let mut expected = None;
    for _ in 0..2 {
        world.battle.character_mut(actor).unwrap().attach_status = 4;
        world.advance_application_mode(false);
        assert_eq!(world.game_mode.menu.exit_stage, 2);
        world.battle_flush_camp_item_use(&mut Assets, &mut interpreter)?;
        let action = &world.battle.character(actor).unwrap().action;
        assert_eq!((action.item, action.item_state), (Some(item), 2));
        // ResetMotion's +29 latch, not the separate freeze flag, admits the
        // native DoUseItem request immediately after the reset.
        assert!(action.motion_locked && !action.frozen);
        assert_eq!(action.pending_kind, Some(0));
        assert!(world.battle.progression.pending_camp_item_uses.is_empty());
        let outcome = (
            world.seeded_digest("camp-item-exit2".into()),
            interpreter.random.state(),
        );
        world.battle_flush_camp_item_use(&mut Assets, &mut interpreter)?;
        assert_eq!(world.seeded_digest("camp-item-exit2".into()), outcome.0);
        if let Some(expected) = &expected {
            assert_eq!(&outcome, expected);
        } else {
            expected = Some(outcome);
        }
        checkpoint.restore(&mut world)?;
        interpreter.rollback(saved_interpreter.transaction_snapshot(), trace_len);
    }
    Ok(())
}

#[test]
fn held_r2_repeats_equipment_pages_after_a_warning_cross() -> io::Result<()> {
    use crate::pad::{CROSS, R2};
    let mut world = fixture()?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 3;
    world.open_camp_equipment()?;
    world.game_mode.menu.tick_animation(9.0);
    fn list(world: &mut World) -> &mut PersonalEquipment {
        world
            .game_mode
            .menu
            .status_personal
            .as_mut()
            .unwrap()
            .equipment
            .as_mut()
            .unwrap()
    }
    {
        let list = list(&mut world);
        list.count = 20;
        list.selected = 2;
        list.top = 0;
        list.rows[2].equipped = true;
    }
    let step = |world: &mut World, pressed: u16, repeat: u16| -> io::Result<(u8, u8)> {
        world.run_camp_equipment(pressed, repeat, pressed & 0x00f0)?;
        world.game_mode.menu.tick_animation(6.0);
        let list = list(world);
        Ok((list.top, list.selected))
    };
    // Same-Run Cross on an equipped row only warns (3FEA54), so the bound
    // list (SetScrollParam from eight rows, 3FF2A0) still pages after it.
    assert_eq!(step(&mut world, CROSS | R2, CROSS | R2)?, (8, 10));
    assert!(!list(&mut world).commit_pending);
    // CCampCursor::Run pages on the repeat word (31F238); only a fresh R2
    // wraps (31D1D8).
    assert_eq!(step(&mut world, 0, R2)?, (12, 14));
    assert_eq!(step(&mut world, 0, R2)?, (12, 19));
    assert_eq!(step(&mut world, 0, R2)?, (12, 19));
    assert_eq!(step(&mut world, R2, R2)?, (0, 0));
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
