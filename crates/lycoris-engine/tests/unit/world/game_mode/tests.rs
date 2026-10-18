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
        volty: None,
        tec: None,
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
        "SetMove(6) between rows"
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
fn camp_saves_hero_only_with_live_field_task_then_restores() {
    // A battle Camp has no live field task: no hero save, same progression.
    let mut app = ApplicationTasks::default();
    let mut battle = GameMode::default();
    assert_eq!(battle.request(3, &mut app, Some(0)), ModeRequest::Accepted);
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
    assert_eq!(mode.request(3, &mut app, Some(0)), ModeRequest::Accepted);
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
fn six_tag_menu_enters_native_pages_and_settings_requires_child_completion() {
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
fn settings_clear_preserves_provider_indices_and_top_init_only_falls_back_if_tag_missing() {
    for missing in [false, true] {
        let mut menu = CampMenu::default();
        assert!(menu.start(3));
        let mut flags = crate::flags::EventFlags::from_words([0; 256]);
        menu.refresh_tag_states(Some(&flags));
        assert!(menu.select_tag(5));
        menu.party_provider_selection = 2;
        menu.party_card_selection = 1;
        menu.run_idle(0, CAMP_IDLE_START_FRAMES);
        assert!(menu.ctrl_info.is_some());
        menu.native_cursor.run(Some((5, [30.0, 80.0])), 1.0);
        assert!(menu.confirm());
        let request = menu.admit_settings(21, 3).unwrap();
        assert_eq!(menu.selection, 5);
        assert_eq!(menu.party_provider_selection, 2);
        assert_eq!(menu.party_card_selection, 1);
        assert!(menu.ctrl_info.is_none());
        assert!(menu.native_cursor.position().is_none());
        assert!(menu.cursor_point().is_none());
        menu.complete_settings(request, CampSettingsOutcome::End)
            .unwrap();
        if missing {
            flags.set(447, true); // Settings tag5 state1: now omitted.
        }
        menu.refresh_tag_states(Some(&flags));
        assert!(!menu.row_points_initialized, "state_Init precedes TopInit");
        assert!(menu.initialize_settings_return());
        assert_eq!(menu.selection, if missing { 1 } else { 5 });
        assert_eq!(menu.party_provider_selection, 2);
        assert_eq!(
            menu.party_card_selection, 2,
            "recreated list reads its provider"
        );
        assert!(menu.row_points_initialized);
        assert_eq!(menu.entry_clock(), 0.0);
        assert_eq!(menu.selection_clock(), 0.0);
        assert_eq!(menu.idle_clock(), 0.0);
        assert!(menu.cursor_point().is_some());
        assert!(!menu.confirm());
        assert!(!menu.exit_shortcut());
    }
}

#[test]
fn top_paf_clocks_follow_sync_and_reset_on_cursor_and_child_return() {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    menu.tick_animation(2.0);
    assert_eq!((menu.entry_clock(), menu.selection_clock()), (2.0, 2.0));
    let mut before = Vec::new();
    menu.fold_digest(&mut |word| before.push(word));
    assert!(menu.select_tag(2));
    assert_eq!((menu.entry_clock(), menu.selection_clock()), (2.0, 0.0));
    let mut after = Vec::new();
    menu.fold_digest(&mut |word| after.push(word));
    assert_ne!(after, before);
    menu.tick_animation(20.0);
    assert_eq!((menu.entry_clock(), menu.selection_clock()), (19.0, 6.0));
    assert!(menu.confirm());
    assert_eq!(menu.page, CampPage::Items);
    assert!(menu.cancel());
    assert_eq!((menu.entry_clock(), menu.selection_clock()), (0.0, 0.0));
}
#[test]
fn tag_menu_state_uses_live_flag_pairs_and_only_state_two_denies() {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    let mut flags = crate::flags::EventFlags::from_words([0; 256]);
    flags.set(440, true);
    menu.refresh_tag_states(Some(&flags));
    assert_eq!(menu.selected_tag_state(), Some(2));
    assert!(!menu.confirm());
    assert_eq!(menu.page, CampPage::Top);
    flags.set(439, true);
    menu.refresh_tag_states(Some(&flags));
    assert_eq!(menu.selected_tag_state(), Some(3));
    assert!(menu.confirm());
    assert_eq!(menu.page, CampPage::Status);
}
#[test]
fn top_init_omits_state_one_and_flag220_special_tags() {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    let mut flags = crate::flags::EventFlags::from_words([0; 256]);
    flags.set(439, true); // tag1 state1: omitted
    flags.set(220, true); // tags4 and6 omitted
    menu.refresh_tag_states(Some(&flags));
    assert_eq!(menu.tag_visible(1), Some(false));
    assert_eq!(menu.tag_visible(4), Some(false));
    assert_eq!(menu.tag_visible(6), Some(false));
    assert_eq!(menu.selection, 2);
    assert!(!menu.select_tag(1));
    assert!(menu.move_selection(true));
    assert_eq!(menu.selection, 3);
    assert!(menu.move_selection(true));
    assert_eq!(menu.selection, 5);

    assert!(menu.move_selection(true));
    assert_eq!(menu.selection, 2);
    flags.set(439, false);
    flags.set(440, true); // tag1 state2: visible but denied
    flags.set(220, false);
    menu.refresh_tag_states(Some(&flags));
    assert_eq!(menu.tag_visible(1), Some(false));
    menu.reset_top_row_points();
    assert_eq!(menu.tag_visible(1), Some(true));
    assert!(menu.select_tag(1));
    assert!(!menu.confirm());
}
#[test]
fn top_init_sets_all_visible_row_points_and_checkpoints_clear() {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    let mut flags = crate::flags::EventFlags::from_words([0; 256]);
    menu.refresh_tag_states(Some(&flags));
    assert!(menu.row_points_initialized);
    assert!(
        menu.row_points
            .iter()
            .all(|point| point.phase == CampRowPhase::Set)
    );
    menu.tick_animation(2.);
    assert!(menu.row_points.iter().all(|point| point.clock() == 2.));
    assert!(menu.select_tag(2));
    assert_eq!(menu.selection_clock(), 0.);
    assert!(menu.row_points.iter().all(|point| point.clock() == 2.));
    flags.set(439, true); // tag1 becomes omitted at the next TopInit
    menu.refresh_tag_states(Some(&flags));
    assert_eq!(menu.row_point(1).unwrap().phase, CampRowPhase::Set);
    let mut before = Vec::new();
    menu.fold_digest(&mut |word| before.push(word));
    menu.reset_top_row_points();
    assert_eq!(menu.row_point(1).unwrap().phase, CampRowPhase::Clear);
    assert_eq!(menu.row_point(1).unwrap().clock(), 0.);
    assert_eq!(menu.row_point(2).unwrap().phase, CampRowPhase::Set);
    let mut after = Vec::new();
    menu.fold_digest(&mut |word| after.push(word));
    assert_ne!(before, after);
}

#[test]
fn map_icon_members_follow_their_region_and_class() {
    assert_eq!(MapIcon::ids(0, 136), (694, 698));
    assert_eq!(MapIcon::ids(1, 1003), (692, 698));
    assert_eq!(MapIcon::ids(2, 2001), (740, 742));
    assert_eq!(MapIcon::ids(3, 999), (746, 750));
    assert_eq!(MapIcon::ids(3, 1000), (744, 750));
}

#[test]
fn tag_state_three_has_no_row_and_state_one_no_point() {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    let mut flags = crate::flags::EventFlags::from_words([0; 256]);
    flags.set(441, true); // tag2 state1
    flags.set(443, true); // tag3 state3
    flags.set(444, true);
    menu.refresh_tag_states(Some(&flags));
    assert_eq!(menu.tag_row_exists(2), Some(true));
    assert_eq!(menu.tag_visible(2), Some(false));
    assert_eq!(menu.tag_row_exists(3), Some(false));
    assert_eq!(menu.tag_visible(3), Some(false));
    assert_eq!(menu.tag_row_exists(4), Some(true));
    assert_eq!(menu.tag_visible(4), Some(true));
    assert!(menu.select_tag(1));
    assert!(menu.move_selection(true));
    assert_eq!(menu.selection, 4, "the cursor skips both missing points");
}
#[test]
fn items_action_count_and_ask_keep_native_child_phases() {
    let mut menu = CampMenu::default();
    assert!(menu.start(3));
    assert!(menu.select_tag(2));
    assert!(menu.confirm());
    menu.items_focus = Some(CampItemsFocus::List);
    let facts = super::super::camp_item_actions::CampItemActions {
        item: 7,
        inventory_index: 3,
        quantity: 18,
        can_discard: true,
        can_use: false,
        kind: 1,
        target_mode: 0,
        effect: 0,
    };
    assert!(menu.start_items_action(facts));
    assert_eq!(menu.items_action.unwrap().selected, 1);
    menu.items_action.as_mut().unwrap().select_action(true);
    assert!(menu.start_items_count());
    assert_eq!(menu.items_action.unwrap().count, 1);
    menu.items_action
        .as_mut()
        .unwrap()
        .adjust_count(false, true);
    assert_eq!(menu.items_action.unwrap().count, 18);
    menu.items_action.as_mut().unwrap().adjust_count(true, true);
    assert_eq!(menu.items_action.unwrap().count, 1);
    menu.items_action.as_mut().unwrap().select_digit(true);
    menu.items_action.as_mut().unwrap().adjust_count(true, true);
    assert_eq!(menu.items_action.unwrap().count, 11);
    menu.items_action.as_mut().unwrap().adjust_count(true, true);
    assert_eq!(menu.items_action.unwrap().count, 18);
    assert!(menu.start_items_last_ask());
    assert!(!menu.items_action.unwrap().ask_yes);
    let mut before = Vec::new();
    menu.fold_digest(&mut |word| before.push(word));
    assert!(menu.finish_items_last_ask(true));
    assert_eq!(menu.items_focus, Some(CampItemsFocus::AskResult));
    assert_eq!(menu.items_action.unwrap().result, 2);
    let mut after = Vec::new();
    menu.fold_digest(&mut |word| after.push(word));
    assert_ne!(before, after);
}
#[test]
fn refused_requests_leave_state_untouched() {
    let mut mode = GameMode::default();
    let mut app = ApplicationTasks::default();
    assert_eq!(mode.request(0, &mut app, Some(0)), ModeRequest::Invalid);
    assert_eq!(
        mode.request(3, &mut app, Some(1)),
        ModeRequest::BackgroundBusy
    );
    app.flags_174 = 4;
    assert_eq!(
        mode.request(3, &mut app, Some(0)),
        ModeRequest::AppTransitionBusy
    );
    app.flags_174 = 0;
    assert_eq!(
        mode.request(5, &mut app, Some(0)),
        ModeRequest::UnsupportedMode
    );
    assert_eq!(mode, GameMode::default());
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
