use super::*;

#[test]
fn nested_volty_lifts_steps_rows_drops_and_rebuilds_sections() {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    menu.page = CampPage::PersonalStatus;
    menu.status_personal = Some(StatusPersonalChild {
        info: Default::default(),
        character: 1,
        party_index: 0,
        returning: false,
        command_page: 0,
        command_scroll: 0,
        entry_clock_bits: 0.0f32.to_bits(),
        focus: 13,
        remembered_right: [None; 2],
        focus_move_bits: 0.0f32.to_bits(),
        face_change: None,
        volty: None,
        tec: None,
        abilities: None,
        customize: None,
        equipment: None,
        list: None,
        switch_target: None,
        rebuilt_target: None,
        sections_exit_bits: None,
        sections_rebuild_bits: None,
        rebuild_countdown: -1,
    });
    let personal = menu.status_personal.as_mut().unwrap();
    assert!(personal.open_volty());
    assert!(!personal.open_volty());
    assert_eq!(personal.sections_exit_clock(), Some(0.0));
    menu.tick_animation(8.0);
    assert!(!menu.status_personal.unwrap().volty.unwrap().accepts_input());
    menu.tick_animation(1.0);
    let personal = menu.status_personal.as_mut().unwrap();
    assert!(personal.volty.unwrap().accepts_input());
    personal.move_volty_row(true, false);
    assert_eq!(
        personal.volty.unwrap().row,
        1,
        "row 2 exists only for the hero"
    );
    personal.move_volty_row(true, true);
    assert_eq!(personal.volty.unwrap().row, 2);
    assert!(
        !personal.volty.unwrap().accepts_input(),
        "a six-frame move runs between rows"
    );
    menu.tick_animation(6.0);
    let personal = menu.status_personal.as_mut().unwrap();
    personal.move_volty_row(true, true);
    assert_eq!(personal.volty.unwrap().row, 2, "no wrap below row 2");
    personal.close_volty();
    assert_eq!(personal.rebuild_countdown, 2);
    for expected in [1, 0] {
        menu.status_personal.as_mut().unwrap().run_rebuild();
        assert_eq!(menu.status_personal.unwrap().rebuild_countdown, expected);
        assert!(
            menu.status_personal
                .unwrap()
                .sections_exit_clock()
                .is_some()
        );
    }
    menu.status_personal.as_mut().unwrap().run_rebuild();
    let personal = menu.status_personal.unwrap();
    assert_eq!(personal.rebuild_countdown, -1);
    assert_eq!(personal.sections_exit_clock(), None);
    assert_eq!(personal.sections_rebuild_clock(), Some(0.0));
    menu.tick_animation(9.0);
    assert!(
        menu.status_personal.unwrap().volty.is_none(),
        "PAF218 ended"
    );
}

#[test]
fn camp_idle_listener_shows_ctrl_info_after_300_frames_and_hides_on_input() {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    for _ in 0..299 {
        menu.run_idle(0, 1.0);
    }
    assert!(menu.ctrl_info.is_none());
    assert_eq!(menu.idle_clock(), 299.0);
    // A held button before the threshold only restarts the count.
    menu.run_idle(crate::pad::UP, 1.0);
    assert_eq!(menu.idle_clock(), 0.0);
    assert!(menu.ctrl_info_exit.is_none());
    for _ in 0..300 {
        menu.run_idle(0, 1.0);
    }
    assert!(menu.ctrl_info.is_some());
    assert_eq!(menu.idle_clock(), f32::MAX);
    menu.tick_animation(5.0);
    menu.run_idle(0, 1.0);
    assert_eq!(
        menu.ctrl_info.map(|window| window.clock()),
        Some(5.0),
        "the latched timer does not recreate the window"
    );
    menu.run_idle(crate::pad::CROSS, 1.0);
    assert!(menu.ctrl_info.is_none());
    assert_eq!(
        menu.ctrl_info_exit
            .map(|window| (window.clock(), window.exit_clock())),
        Some((5.0, Some(0.0))),
        "the ticker keeps its clock under the exit PAF"
    );
    assert_eq!(menu.idle_clock(), 0.0);
    let digest = menu.clone();
    menu.run_idle(0, 1.0);
    assert_ne!(menu, digest);
}

#[test]
fn camp_idle_bar_waits_while_the_book_is_open() {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    for _ in 0..200 {
        menu.run_idle(0, 1.0);
    }
    menu.items_book = super::super::camp_book::CampBook::open(0x2A1, 4, true).map(|(book, _)| book);
    for _ in 0..400 {
        menu.run_idle(0, 1.0);
    }
    assert!(menu.ctrl_info.is_none(), "the book hides every camp window");
    menu.items_book = None;
    menu.run_idle(0, 1.0);
    assert_eq!(
        menu.idle_clock(),
        1.0,
        "the wait starts over once it closes"
    );
}

#[test]
fn camp_saves_hero_only_with_live_field_task_then_restores() {
    // A battle Camp has no live field task: no hero save, same progression.
    let mut app = ApplicationTasks::default();
    let mut battle = GameMode::default();
    assert_eq!(battle.request(3, &mut app, 0), ModeRequest::Accepted);
    let battle_input = ModeInputs {
        task_2_ready: 0,
        task_3_ready: 0,
        fade_running: true,
    };
    assert_eq!(
        battle.advance(battle_input),
        vec![ModeEffect::SaveAndHalt, ModeEffect::BeginCamp]
    );
    assert_eq!(battle.stage, 2);

    let mut app = ApplicationTasks::default();
    app.flags_176 = 0x20;
    let mut mode = GameMode::default();
    assert_eq!(mode.request(3, &mut app, 0), ModeRequest::Accepted);
    assert_eq!(app.flags_176 & 0x20, 0);
    let mut input = ModeInputs {
        task_2_ready: 4,
        task_3_ready: 0,
        fade_running: true,
    };
    assert_eq!(
        mode.advance(input),
        vec![
            ModeEffect::SaveAndHalt,
            ModeEffect::BeginCamp,
            ModeEffect::StopMapNameAndLoadCampAssets
        ]
    );
    assert_eq!(mode.stage, 2);
    assert!(mode.advance(input).is_empty());
    input.fade_running = false;
    assert_eq!(mode.advance(input), vec![ModeEffect::RunCampTask]);
    assert_eq!(mode.stage, 3);
    input.task_3_ready = 4;
    assert!(mode.advance(input).is_empty());
    input.task_3_ready = 6;
    assert_eq!(mode.advance(input), vec![ModeEffect::RestoreField]);
    assert_eq!(mode, GameMode::default());
}

#[test]
fn six_tag_menu_enters_its_pages_and_settings_requires_child_completion() {
    let mut menu = CampMenu::default();
    assert!(!menu.start(4));
    assert!(menu.start(3));
    assert_eq!(menu.selection, 1);
    assert!(!menu.select_tag(0));
    assert!(menu.confirm());
    assert_eq!(menu.page, CampPage::Status);
    assert!(menu.cancel());
    assert_eq!(menu.page, CampPage::Top);
    assert!(menu.select_tag(2));
    assert!(menu.confirm());
    assert_eq!(menu.page, CampPage::Items);
    assert!(menu.cancel());
    assert!(menu.select_tag(3));
    assert!(menu.confirm());
    assert_eq!(menu.page, CampPage::Link);
    assert!(menu.cancel());
    assert!(menu.select_tag(4));
    assert!(menu.confirm());
    assert_eq!(menu.page, CampPage::Dictionary);
    assert!(menu.cancel());
    assert!(menu.select_tag(6));
    assert!(menu.confirm());
    assert_eq!(menu.request, Some(CampRequest::Load));
    assert!(menu.cancel());
    assert!(menu.cancel());
    assert_eq!(menu.request, Some(CampRequest::Exit));

    assert!(menu.start(3));
    assert!(menu.select_tag(5));
    assert!(menu.confirm());
    assert_eq!(menu.request, Some(CampRequest::Settings));
    assert!(!menu.cancel());
    assert!(menu.admit_settings(20, 1).is_none());
    let request = menu.admit_settings(21, 3).unwrap();
    assert!(!menu.cancel());
    menu.complete_settings(request, CampSettingsOutcome::Back)
        .unwrap();
    assert_eq!(menu.request, None);
    assert!(!menu.cancel());
    assert!(menu.initialize_settings_return());
    assert_eq!(menu.selection, 5);
    assert_eq!(menu.settings_stage, Some(CampSettingsStage::Returning));
}

#[test]
fn castle_floor_steps_skip_zero_wrap_on_press_and_stop_on_repeat() {
    let mut map = MapCamp::new(0);
    map.floor = 1;
    assert!(map.step_floor(false, true));
    assert_eq!(map.floor, -1, "floor 0 does not exist");
    assert!(map.step_floor(false, false));
    assert_eq!(map.floor, -2);
    assert!(
        !map.step_floor(false, false),
        "a repeat stops at the bottom"
    );
    assert_eq!(map.floor, -2);
    assert!(map.step_floor(false, true), "a fresh press wraps");
    assert_eq!(map.floor, 6);
    assert!(!map.step_floor(true, false), "a repeat stops at the top");
    assert!(map.step_floor(true, true));
    assert_eq!(map.floor, -2);
    assert!(map.step_floor(true, true));
    assert!(map.step_floor(true, true));
    assert_eq!(map.floor, 1, "-1 steps past 0 to 1");
}

#[test]
fn castle_floor_number_slides_out_then_in_and_recreates_the_plan() {
    let mut number = FloorNumber::new(1);
    assert_eq!(number.plan().map(|(floor, _)| floor), Some(1));
    number.run(1.0);
    assert_eq!(number.slide(), None);

    // Floor number up: exit slide 0x2A4, plan deleted at once.
    number.set_floor(2);
    assert_eq!(number.slide(), Some((0x2A4, 0.0)));
    assert_eq!(number.plan(), None);
    assert_eq!(number.shown, 1);
    for _ in 0..7 {
        number.run(1.0);
        assert_eq!(number.shown, 1);
    }
    // The exit slide reached 7 frames: the entry slide starts on this Run.
    number.run(1.0);
    assert_eq!(number.shown, 2);
    assert_eq!(number.settled_slide, Some(0x2A4));
    assert_eq!(number.slide(), Some((0x2A2, 1.0)));
    assert_eq!(number.plan(), Some((2, 1.0)));

    for _ in 0..7 {
        number.run(1.0);
    }
    // Down: 0x2A8 out, then 0x2A6 in.
    number.set_floor(1);
    assert_eq!(number.slide(), Some((0x2A8, 0.0)));
    for _ in 0..8 {
        number.run(1.0);
    }
    assert_eq!(number.slide().map(|(id, _)| id), Some(0x2A6));
    assert_eq!(number.shown, 1);
}

#[test]
fn castle_floor_stepped_back_mid_slide_leaves_the_plan_deleted() {
    let mut number = FloorNumber::new(1);
    number.set_floor(2);
    number.run(1.0);
    number.set_floor(1);
    for _ in 0..10 {
        number.run(1.0);
    }
    assert_eq!(number.shown, 1);
    assert_eq!(number.plan(), None);
    assert_eq!(number.slide().map(|(id, _)| id), Some(0x2A4));
}

#[test]
fn castle_floor_step_drives_the_number_display() {
    let mut map = MapCamp::new(0);
    map.floor = 1;
    map.floor_number = Some(FloorNumber::new(1));
    assert!(map.step_floor(true, true));
    let number = map.floor_number.unwrap();
    assert_eq!(number.wanted, 2);
    assert_eq!(number.slide().map(|(id, _)| id), Some(0x2A4));
}

#[test]
fn last_ask_yes_blocks_the_triangle_exit_until_the_action_child_is_deleted() {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    menu.active = true;
    menu.page = CampPage::Items;
    menu.items_focus = Some(CampItemsFocus::Count);
    menu.items_action = Some(CampItemsAction::new(
        crate::world::camp_item_actions::CampItemActions {
            item: 1,
            inventory_index: 0,
            quantity: 2,
            can_discard: true,
            can_use: false,
            kind: 0,
            target_mode: 0,
            effect: 0,
        },
    ));
    assert!(menu.start_items_last_ask());
    assert!(menu.finish_items_last_ask(true));
    assert!(menu.no_exit_shortcut);
    assert!(!menu.exit_shortcut(), "the menu skips Triangle");
    assert_eq!(menu.request, None);

    // No leaves the flag alone; starting the camp clears it (its loading state).
    assert!(menu.start(3));
    assert!(!menu.no_exit_shortcut);
}

/// The point cursor: the arrow (object 2) is hidden when the record's arrow
/// byte is zero and when the current character slot finds no character;
/// otherwise it is rotated.
#[test]
fn point_cursor_arrow_hides_without_the_current_character() {
    let point = crate::message::warp::WarpPoint {
        id: 1,
        map: 7,
        x: 10,
        y: 20,
        radius: 8,
        kind: 0,
        bearing: 0,
        floor: 0,
        arrow: 1,
        cover: 0,
    };
    let region = crate::message::warp::WarpRegion {
        points: vec![point],
        name_rmf: std::sync::Arc::from(Vec::new()),
    };
    let mut map = MapCamp::new(7);
    map.attach_source(&region, 0, None, [0; 4], |_| false);
    assert_eq!(map.marker.unwrap().arrow_bits, None);
    let mut map = MapCamp::new(7);
    map.attach_source(&region, 0, Some(0.0), [0; 4], |_| false);
    assert_eq!(map.marker.unwrap().arrow(), Some(0.0));
}

/// The world map display: each flagged kind-1
/// record makes its own warp icon in record order, so two records with the
/// same id give two icons at their own positions.
#[test]
fn world_map_warp_icons_follow_the_records() {
    let warp = |id, x| crate::message::warp::WarpPoint {
        id,
        map: 900,
        x,
        y: 5,
        radius: 1,
        kind: 1,
        bearing: 0,
        floor: 0,
        arrow: 0,
        cover: 0,
    };
    let region = crate::message::warp::WarpRegion {
        points: vec![warp(3, 10), warp(26, 20), warp(3, 30), warp(4, 40)],
        name_rmf: std::sync::Arc::from(Vec::new()),
    };
    let mut map = MapCamp::new(7);
    assert_eq!(map.region, Some(1));
    map.attach_source(&region, 0, None, [0; 4], |flag| flag == 0x63F + 3);
    assert_eq!(&map.warp_icons[..3], &[Some([10, 5]), Some([30, 5]), None]);
}

/// Mod feature `camp-save`: Load opens the Save/Load choice only when the
/// switch is on; the choice moves without wrapping, closes, and turns into
/// the Save or Load request.
#[test]
fn camp_save_choice_opens_from_load_only_when_switched_on() {
    let digest = |menu: &CampMenu| {
        let mut words = Vec::new();
        menu.fold_digest(&mut |word| words.push(word));
        words
    };
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    assert!(menu.select_tag(6));
    let before = digest(&menu);
    let mut off = menu.clone();
    assert!(off.confirm_with_camp_save(false));
    assert_eq!(off.request, Some(CampRequest::Load));
    assert!(off.save_load_choice.is_none());

    assert!(menu.confirm_with_camp_save(true));
    assert_eq!(menu.request, None);
    assert_eq!(menu.save_load_choice, Some(CampSaveLoadChoice::new()));
    assert_eq!(menu.cursor_point(), Some(CampCursorPoint::TopSaveLoad(1)));
    assert_ne!(digest(&menu), before);
    assert!(!menu.confirm_with_camp_save(true), "already open");
    menu.tick_animation(20.0);
    assert_eq!(
        menu.save_load_choice.unwrap().clock(),
        CAMP_SAVE_LOAD_CHOICE_FRAMES
    );
    assert!(!menu.move_save_load_choice(false), "Save is the top");
    assert!(menu.move_save_load_choice(true));
    assert!(!menu.move_save_load_choice(true), "Load is the bottom");
    assert_eq!(menu.cursor_point(), Some(CampCursorPoint::TopSaveLoad(2)));
    assert!(menu.close_save_load_choice());
    assert!(!menu.close_save_load_choice());
    assert_eq!(menu.request, None);
    assert_eq!(menu.page, CampPage::Top);
    assert_eq!(menu.cursor_point(), Some(CampCursorPoint::TopTag(6)));

    assert!(menu.confirm_with_camp_save(true));
    let mut load = menu.clone();
    assert_eq!(menu.choose_save_load(), Some(CampRequest::Save));
    assert_eq!(menu.request, Some(CampRequest::Save));
    assert!(menu.save_load_choice.is_none());
    assert!(!menu.exit_shortcut(), "no Triangle exit while saving");
    assert!(load.move_save_load_choice(true));
    assert_eq!(load.choose_save_load(), Some(CampRequest::Load));
    assert_eq!(load.request, Some(CampRequest::Load));

    // Circle through `cancel` also closes the choice without leaving.
    let mut cancelled = CampMenu::default();
    assert!(cancelled.start(3));
    assert!(cancelled.select_tag(6));
    assert!(cancelled.confirm_with_camp_save(true));
    assert!(cancelled.cancel());
    assert!(cancelled.save_load_choice.is_none());
    assert_eq!(cancelled.request, None);
    // Triangle leaves the camp from the choice, which goes with it.
    assert!(cancelled.confirm_with_camp_save(true));
    assert!(cancelled.exit_shortcut());
    assert!(cancelled.save_load_choice.is_none());
    assert_eq!(cancelled.request, Some(CampRequest::Exit));
}

/// Mod feature `kh2-combo`: the Abilities screen opened from the Status page
/// sends every section out, takes the cursor, and on Cancel plays its exit
/// before the sections come back with the cursor on point 13.
#[test]
fn personal_abilities_screen_opens_and_returns_to_its_entry() {
    let abilities = crate::combat::kh2_abilities::Abilities::default();
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    assert!(menu.select_tag(1));
    assert!(menu.confirm_with_camp_save(false));
    assert_eq!(menu.page, CampPage::Status);
    assert!(menu.start_status_party(1, 0));
    assert!(menu.start_status_personal(1));
    let personal = menu.status_personal.as_mut().unwrap();
    personal.focus = 13;
    let owned = crate::combat::kh2_progress::Owned::derive(
        &crate::flags::EventFlags::from_words([0; 256]),
        1,
    );
    assert!(personal.open_abilities(&abilities, &owned));
    assert!(!personal.open_abilities(&abilities, &owned), "already open");
    assert!(!personal.open_volty());
    assert_eq!(personal.switch_target, Some(PersonalSection::Abilities));
    assert!(
        personal
            .section_exit_clock(PersonalSection::Volty)
            .is_some()
    );
    assert_eq!(menu.cursor_point(), Some(CampCursorPoint::AbilityRow(0)));
    let personal = menu.status_personal.as_mut().unwrap();
    assert!(personal.close_abilities());
    assert!(!personal.close_abilities(), "already leaving");
    for _ in 0..10 {
        menu.tick_animation(1.0);
        if let Some(personal) = menu.status_personal.as_mut() {
            personal.run_rebuild();
        }
    }
    let personal = menu.status_personal.unwrap();
    assert!(personal.abilities.is_none());
    assert_eq!(personal.rebuilt_target, Some(PersonalSection::Abilities));
    assert_eq!(menu.cursor_point(), Some(CampCursorPoint::Personal(13)));
}

// A detail deleted mid-entry keeps the entry pose it reached; its exit plays
// on from there.
#[test]
fn items_detail_exit_starts_from_the_entry_pose_it_cut() {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    menu.page = CampPage::Items;
    menu.items_focus = Some(CampItemsFocus::List);
    assert!(menu.start_items_detail(5));
    menu.tick_animation(3.0);
    assert!(menu.finish_items_detail());
    assert_eq!(menu.items_view.detail_exits()[1], Some((5, 0.0)));
    assert_eq!(menu.items_view.detail_exit_entries()[1], 3.0);
    assert!(menu.start_items_detail(6));
    menu.tick_animation(9.0);
    assert!(menu.finish_items_detail());
    assert_eq!(menu.items_view.detail_exit_entries(), [3.0, 9.0]);
}

// The bank switch holds the list for its seven frames, not the entry's nine.
#[test]
fn items_bank_switch_moves_for_seven_frames() {
    let mut view = CampItemsView {
        icons_armed: true,
        ..CampItemsView::default()
    };
    view.switch_bank(true);
    view.tick(6.0, true);
    assert_eq!(view.icons_clock(), None);
    view.tick(1.0, true);
    assert_eq!(view.icons_clock(), Some(0.0));
}

// A command detail still entering does not hold the list: a press closes it,
// and its exit plays on from the entry pose it reached.
#[test]
fn command_detail_closes_mid_entry_from_its_pose() {
    let flags = crate::flags::EventFlags::from_words([0; 256]);
    let mut list = crate::world::camp_status_lists::PersonalList::new(false, 0, &flags);
    list.tick(9.0);
    list.detail_bits = Some(0);
    list.tick(2.0);
    assert!(list.accepts_input());
    list.close_detail();
    assert_eq!(list.detail_bits, None);
    assert_eq!(list.detail_exit_bits, Some(0));
    assert_eq!(list.detail_exit_entries(), [0.0, 2.0]);
}

// Returning to Top deletes the Items windows: they keep the pose their entry
// reached and play their exits, and go once the longest exit ends.
#[test]
fn items_return_plays_the_page_exits_over_top() {
    use crate::message::window_items::{CampItemsChild, ItemTab, ItemsPhase};
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    menu.page = CampPage::Items;
    menu.items = Some(CampItemsChild {
        tab: ItemTab::All,
        selected_row: 0,
        first_visible_row: 0,
        special_bank: false,
        phase: ItemsPhase::Returning,
        hand: Default::default(),
    });
    menu.items_rows = Some(Vec::new());
    menu.items_normal_usage = Some((0, 40));
    menu.tick_animation(4.0);
    assert!(menu.finish_items_return());
    assert_eq!(menu.page, CampPage::Top);
    assert!(menu.items.is_none());
    let closing = menu.items_closing.as_ref().unwrap();
    assert_eq!((closing.entry_clock(), closing.clock()), (4.0, 0.0));
    menu.tick_animation(ITEMS_BACK_EXIT_FRAMES);
    let closing = menu.items_closing.as_ref().unwrap();
    assert_eq!((closing.entry_clock(), closing.clock()), (4.0, 4.0));
    assert!(!closing.back_live() && closing.list_live() && closing.tabs_live());
    menu.tick_animation(ITEMS_LIST_EXIT_FRAMES - ITEMS_BACK_EXIT_FRAMES - 1.0);
    assert!(menu.items_closing.is_some());
    menu.tick_animation(1.0);
    assert!(menu.items_closing.is_none());
}

// A Cross into Items deletes the status controller: its exit runs from where
// its entry stood and ends after four frames; the return clears it.
#[test]
fn status_controller_exits_on_the_cross_into_items() {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    menu.tick_animation(2.0);
    menu.selection = 2;
    assert!(menu.confirm());
    assert_eq!(menu.page, CampPage::Items);
    assert_eq!(menu.party_back_exit_clock(), Some(0.0));
    menu.tick_animation(3.0);
    assert_eq!(menu.party_back_clock(), 2.0);
    assert_eq!(menu.party_back_exit_clock(), Some(3.0));
    menu.tick_animation(1.0);
    assert_eq!(menu.party_back_exit_clock(), None);
}
