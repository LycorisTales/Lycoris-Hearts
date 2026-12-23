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
    // Same-Run Cross on an equipped row only warns, so the bound list (bound
    // from eight rows) still pages after it.
    assert_eq!(step(&mut world, CROSS | R2, CROSS | R2)?, (8, 10));
    assert!(!list(&mut world).commit_pending);
    // The camp cursor pages on the repeat word; only a fresh R2 wraps.
    assert_eq!(step(&mut world, 0, R2)?, (12, 14));
    assert_eq!(step(&mut world, 0, R2)?, (12, 19));
    assert_eq!(step(&mut world, 0, R2)?, (12, 19));
    assert_eq!(step(&mut world, R2, R2)?, (0, 0));
    Ok(())
}

#[test]
fn camp_armor_reload_retries_selector_one_after_a_failed_load() -> io::Result<()> {
    // A nonzero model load result retries: selector 1 ends the loop, and
    // anything else loops with selector 1.
    let run = |model: u16, worn: u8, codes: &[i32]| -> io::Result<(Vec<u16>, bool)> {
        let mut tried = Vec::new();
        let mut codes = codes.iter().copied();
        let loaded = camp_armor_selectors(model, worn, |selector| {
            tried.push(selector);
            Ok(codes.next().expect("one code per load"))
        })?;
        Ok((tried, loaded))
    };
    // The file has no selection 4 (-1): model 1 is loaded instead.
    assert_eq!(run(4, 2, &[-1, 0])?, (vec![4, 1], true));
    // A resident model returns 1, which takes the same arm.
    assert_eq!(run(4, 2, &[1, 0])?, (vec![4, 1], true));
    // The retry is compared with the model worn before the commit.
    assert_eq!(run(4, 1, &[-1])?, (vec![4], false));
    // Selector 1 itself failing ends the loop.
    assert_eq!(run(4, 2, &[-1, -1])?, (vec![4, 1], false));
    assert_eq!(run(1, 2, &[-2])?, (vec![1], false));
    assert_eq!(run(5, 2, &[0])?, (vec![5], true));
    Ok(())
}

#[test]
fn equipment_commit_leaves_out_an_unowned_effect_and_equips() -> io::Result<()> {
    // The commit reads no result of disarming or applying the effects, and
    // both skip a missing manager.
    struct Assets;
    impl super::super::EventAssets for Assets {}
    let mut world = fixture()?;
    {
        let seed = world.session_seed.as_mut().unwrap();
        let items = Arc::make_mut(&mut seed.resources.item_parameters);
        // Worn accessory 3 and candidate 4 both carry an effect word.
        items[3 * 28 + 6..3 * 28 + 8].copy_from_slice(&0x2019u16.to_le_bytes());
        items[4 * 28 + 6..4 * 28 + 8].copy_from_slice(&0x201au16.to_le_bytes());
    }
    world.special_effects = None;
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
    assert!(world.special_effects.is_none());
    Ok(())
}

// The equipment slot window reads Cross before Square; Square on an empty
// slot returns silently and only a created detail plays OK.
#[test]
fn equip_slot_square_is_silent_on_an_empty_slot_and_yields_to_cross() -> io::Result<()> {
    use super::super::game_mode::CampSound;
    let mut world = fixture()?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 3;
    world
        .game_mode
        .menu
        .personal_facts
        .as_mut()
        .unwrap()
        .equipment[0] = None;
    let sounds = world.audio_requests.len();
    assert!(world.run_camp_personal_detail(crate::pad::SQUARE));
    assert_eq!(world.audio_requests.len(), sounds);
    let personal = world.game_mode.menu.status_personal.unwrap();
    assert!(personal.info.detail.is_none());
    world
        .game_mode
        .menu
        .personal_facts
        .as_mut()
        .unwrap()
        .equipment[0] = Some(1);
    assert!(!world.run_camp_personal_detail(crate::pad::SQUARE | crate::pad::CROSS));
    assert_eq!(world.audio_requests.len(), sounds);
    assert!(world.run_camp_personal_detail(crate::pad::SQUARE));
    let ids: Vec<u32> = world.audio_requests[sounds..]
        .iter()
        .filter_map(|request| match &request.kind {
            super::super::audio::AudioRequestKind::SePlay { bank: 0, id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(ids, vec![CampSound::Ok.id()]);
    Ok(())
}

// The equipment list on an empty list: the one kept point reads row 0, all
// zeros, so Cross does not warn; equipping by index (character, 0, mode 2,
// result unread) sets the equipped bit of inventory row 0 when it is
// equippable, the accessory slot bit goes to that same row, and the list
// closes with OK.
#[test]
fn empty_equip_list_cross_commits_row_zero() -> io::Result<()> {
    use super::super::game_mode::CampSound;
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
    list.rows = [EquipRow::default(); crate::inventory::TOTAL_CAPACITY];
    list.count = 0;
    list.selected = 0;
    list.top = 0;
    list.old_item = 0;
    list.move_bits = 0;
    let sounds = world.audio_requests.len();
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
    assert_eq!(inventory.get(0).unwrap().0[3], 0x81);
    let list = world
        .game_mode
        .menu
        .status_personal
        .unwrap()
        .equipment
        .unwrap();
    assert!(!list.working && !list.commit_pending);
    let ids: Vec<u32> = world.audio_requests[sounds..]
        .iter()
        .filter_map(|request| match &request.kind {
            super::super::audio::AudioRequestKind::SePlay { bank: 0, id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(ids, vec![CampSound::Ok.id()]);
    Ok(())
}

// Swapping in skill id 0 (an empty skill list's zero row) saves the old
// skill's rank and progress, aborts the 0xC000 skill effect, writes personal
// bytes 0x58..0x5A = 0 and returns 1; skill 0 installs no skill effect.
#[test]
fn skill_zero_clears_the_skill_and_its_effect() -> io::Result<()> {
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
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    world.equip_camp_skill(&mut interpreter, 0)?;
    let person = world
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(1)
        .unwrap();
    assert_eq!(&person.prefix()[0x58..0x5b], &[0, 0, 0]);
    let read = |base: u32, count: u32| {
        (0..count).fold(0u8, |v, bit| {
            v | (u8::from(interpreter.flags.get(base + bit)) << bit)
        })
    };
    assert_eq!(read(1800, 3), 2);
    assert_eq!(read(4000, 8), 47);
    let effects = world.special_effects.as_ref().unwrap().for_character(1, 0);
    assert!(effects.is_none_or(|effects| !effects.contains(0xc018, 0xffff)));
    Ok(())
}

// In the equipment list, Square opens a detail only while fewer than two
// detail windows are in the window list; a closed one still counts while its
// exit plays.
#[test]
fn equip_list_square_waits_for_two_detail_windows() -> io::Result<()> {
    let mut world = fixture()?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 6;
    world.open_camp_equipment()?;
    fn list(world: &World) -> PersonalEquipment {
        world
            .game_mode
            .menu
            .status_personal
            .unwrap()
            .equipment
            .unwrap()
    }
    world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .equipment
        .as_mut()
        .unwrap()
        .move_bits = 0;
    for _ in 0..2 {
        world.run_camp_equipment(crate::pad::SQUARE, 0, 0)?;
        assert!(list(&world).detail_bits.is_some());
        world.run_camp_equipment(crate::pad::CIRCLE, 0, 0)?;
        assert!(list(&world).detail_bits.is_none());
    }
    assert_eq!(list(&world).detail_windows(), 2);
    assert_eq!(world.game_mode.menu.camp_detail_windows(), 2);
    let sounds = world.audio_requests.len();
    world.run_camp_equipment(crate::pad::SQUARE, 0, 0)?;
    assert!(list(&world).detail_bits.is_none());
    assert_eq!(world.audio_requests.len(), sounds);
    Ok(())
}

// Each detail window gets the item of the row it opened on; a closing detail
// keeps showing that item.
#[test]
fn equip_list_details_keep_their_own_items() -> io::Result<()> {
    let mut world = fixture()?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 6;
    world.open_camp_equipment()?;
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
    list(&mut world).move_bits = 0;
    list(&mut world).selected = 0;
    world.run_camp_equipment(crate::pad::SQUARE, 0, 0)?;
    world.run_camp_equipment(crate::pad::CIRCLE, 0, 0)?;
    list(&mut world).selected = 2;
    world.run_camp_equipment(crate::pad::SQUARE, 0, 0)?;
    assert_eq!(list(&mut world).detail_items, [4, 3, 0]);
    world.run_camp_equipment(crate::pad::CIRCLE, 0, 0)?;
    assert_eq!(list(&mut world).detail_items, [0, 4, 3]);
    Ok(())
}

// While the character manager reports any pending data read, the equipment
// list does not take Cross (no commit, no Warning) and stays open.
#[test]
fn equip_list_cross_waits_for_character_loads() -> io::Result<()> {
    let mut world = fixture()?;
    world.game_mode.menu.status_personal.as_mut().unwrap().focus = 6;
    world.open_camp_equipment()?;
    let file = crate::placement::character_file(1, GameBuild::Usa).unwrap();
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(1, 0, Some(file), 0)?
    else {
        panic!("character slot required");
    };
    world.actors.get_mut(id).unwrap().model_load = crate::actors::ModelLoadState::Requested;
    let list = world
        .game_mode
        .menu
        .status_personal
        .as_mut()
        .unwrap()
        .equipment
        .as_mut()
        .unwrap();
    list.selected = 2;
    list.move_bits = 0;
    let sounds = world.audio_requests.len();
    world.run_camp_equipment(crate::pad::CROSS, 0, 0)?;
    let list = world
        .game_mode
        .menu
        .status_personal
        .unwrap()
        .equipment
        .unwrap();
    assert!(list.working && !list.commit_pending);
    assert_eq!(world.audio_requests.len(), sounds);
    world.actors.get_mut(id).unwrap().model_load = crate::actors::ModelLoadState::Idle;
    world.run_camp_equipment(crate::pad::CROSS, 0, 0)?;
    let list = world
        .game_mode
        .menu
        .status_personal
        .unwrap()
        .equipment
        .unwrap();
    assert!(list.commit_pending);
    Ok(())
}

// A nonzero old item that no equipped row holds leaves the row index at 0,
// so inventory row 0 is unequipped.
#[test]
fn equip_commit_unequips_row_zero_when_the_old_item_has_no_row() -> io::Result<()> {
    struct Assets;
    impl super::super::EventAssets for Assets {}
    let mut world = fixture()?;
    world.special_effects = None;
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
    list.selected = 2;
    list.move_bits = 0;
    list.old_item = 5;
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
    assert!(!inventory.get(0).unwrap().equipped(), "row 0 unequipped");
    assert!(
        inventory.get(3).unwrap().equipped(),
        "the worn accessory stays"
    );
    assert!(inventory.get(4).unwrap().equipped());
    Ok(())
}

// A deleted list stops its entry clock; a detail closed mid-entry keeps the
// entry pose it reached for its exit.
#[test]
fn equipment_exits_start_from_the_entry_pose_they_cut() {
    let mut list = PersonalEquipment::navigation(3, 0, 0);
    list.detail_bits = Some(0);
    list.tick(4.0);
    list.close_detail();
    assert_eq!(list.detail_bits, None);
    assert_eq!(list.detail_exit_bits, Some(0));
    assert_eq!(list.detail_exit_entries(), [0.0, 4.0]);

    list.exit_bits = Some(0);
    list.tick(2.0);
    assert_eq!(list.clock(), 4.0);
    assert_eq!(list.exit_clock(), Some(2.0));
}
