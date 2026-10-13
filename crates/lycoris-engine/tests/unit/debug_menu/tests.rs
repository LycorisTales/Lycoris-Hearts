use super::*;

fn live() -> DebugRuntimeSnapshot {
    DebugRuntimeSnapshot {
        map: 754,
        map_change_pending: false,
        hero_speed_fast: false,
        free_camera: false,
        walk_freely: false,
        avoid_enemies: false,
        show_all_friends: false,
        show_processing_status: false,
        time: TimeParts {
            day: 114,
            hour: 7,
            minute: 13,
            second: 0,
            frame: 0,
        },
        time_running: true,
        script_file: Some(800),
        stand_positions: None,
    }
}
fn edge(bits: u16) -> Ps2PadState {
    Ps2PadState {
        connected: true,
        held: bits,
        pressed: bits,
        ..Ps2PadState::default()
    }
}
fn neutral() -> Ps2PadState {
    Ps2PadState {
        connected: true,
        ..Ps2PadState::default()
    }
}
fn open() -> DebugMenuState {
    let mut state = DebugMenuState::default();
    assert!(state.run(edge(pad::SELECT), true, &live()).frozen);
    state
}
fn select(state: &mut DebugMenuState, item: DebugMenuItem) {
    let (page, row) = DEBUG_MENU_PAGES
        .iter()
        .enumerate()
        .find_map(|(page, items)| items.iter().position(|&i| i == item).map(|row| (page, row)))
        .unwrap();
    while usize::from(state.page) != page {
        state.run(edge(pad::RIGHT), false, &live());
    }
    for _ in 0..row {
        state.run(edge(pad::DOWN), false, &live());
        state.run(neutral(), false, &live());
    }
}

#[test]
fn select_is_gated_and_start_circle_do_not_open_or_close_main() {
    let mut s = DebugMenuState::default();
    assert!(!s.run(edge(pad::SELECT), false, &live()).frozen);
    assert!(!s.run(edge(pad::START), true, &live()).frozen);
    assert!(s.run(edge(pad::SELECT), true, &live()).frozen);
    s.run(edge(pad::CIRCLE), false, &live());
    assert!(s.is_open());
    assert!(s.run(edge(pad::SELECT), false, &live()).frozen);
    assert!(!s.is_open());
    assert!(!s.run(neutral(), true, &live()).frozen);
}
#[test]
fn rows_pages_wrap_and_cursor_lags_one_run() {
    let mut s = open();
    s.run(edge(pad::UP), false, &live());
    assert_eq!(s.row, 13);
    assert_eq!(s.cursor_row, 0);
    s.run(neutral(), false, &live());
    assert_eq!(s.cursor_row, 13);
    s.run(edge(pad::L1), false, &live());
    assert_eq!((s.page, s.row), (1, 0));
    s.run(edge(pad::UP), false, &live());
    assert_eq!(s.row, 6);
    s.run(edge(pad::R1), false, &live());
    assert_eq!((s.page, s.row), (0, 0));
}
#[test]
fn numeric_wrap_modifiers_cancel_draft_and_confirm_action() {
    let mut s = open();
    s.run(edge(pad::DOWN), false, &live());
    s.run(neutral(), false, &live());
    s.run(edge(pad::CROSS), false, &live());
    assert_eq!(s.mode, Mode::Number(DebugMenuItem::ChangeMap));
    s.run(edge(pad::DOWN), false, &live());
    assert_eq!(s.number, 999);
    s.run(edge(pad::UP | pad::R1 | pad::R2), false, &live());
    assert_eq!(s.number, 0);
    s.run(edge(pad::UP | pad::R1), false, &live());
    assert_eq!(s.number, 10);
    s.run(edge(pad::CIRCLE), false, &live());
    assert_eq!(s.mode, Mode::Main);
    assert_eq!(s.map_number, 10);
    s.run(edge(pad::CROSS), false, &live());
    let result = s.run(edge(pad::CROSS), false, &live());
    assert_eq!(
        result.actions,
        vec![Action::Runtime(DebugMenuCommand::ChangeMap(10))]
    );
    assert!(!s.is_open());
}
#[test]
fn numeric_clock_draft_is_committed_only_on_cross() {
    let mut s = open();
    select(&mut s, DebugMenuItem::Day);
    assert_eq!((s.page, s.row), (0, 7));
    s.run(edge(pad::CROSS), false, &live());
    assert_eq!(s.number, 114);
    assert!(s.run(edge(pad::UP), false, &live()).actions.is_empty());
    assert!(s.run(edge(pad::CIRCLE), false, &live()).actions.is_empty());
    assert_eq!(s.draft(DebugMenuItem::Day, &live()), 115);
    s.run(edge(pad::CROSS), false, &live());
    assert_eq!(s.number, 114);
    s.run(edge(pad::UP), false, &live());
    assert_eq!(
        s.run(edge(pad::CROSS), false, &live()).actions,
        vec![Action::Runtime(DebugMenuCommand::SetClockComponent {
            component: DebugClockComponent::Day,
            value: 115
        })]
    );
}
#[test]
fn stand_grid_and_restore_decisions_match_native() {
    let mut s = open();
    select(&mut s, DebugMenuItem::StandPositions);
    s.run(edge(pad::CROSS), false, &live());
    assert_eq!(
        s.run(neutral(), false, &live()).actions,
        vec![Action::Runtime(DebugMenuCommand::BeginStandPositions)]
    );
    s.run(edge(pad::LEFT), false, &live());
    assert_eq!(s.stand, 240);
    s.run(edge(pad::UP), false, &live());
    assert_eq!(s.stand, 239);
    s.run(edge(pad::RIGHT | pad::DOWN), false, &live());
    assert_eq!(s.stand, 0);
    let result = s.run(edge(pad::CIRCLE), false, &live());
    assert!(
        result
            .actions
            .contains(&Action::Runtime(DebugMenuCommand::EndStandPositions {
                restore: true
            }))
    );
    assert!(!s.is_open());
}
#[test]
fn repeat_delay_and_interval_are_native12_3() {
    let mut r = Repeat::default();
    assert_eq!(r.sample(pad::UP, pad::UP), pad::UP);
    for _ in 0..12 {
        assert_eq!(r.sample(pad::UP, 0), 0);
    }
    assert_eq!(r.sample(pad::UP, 0), pad::UP);
    for _ in 0..3 {
        assert_eq!(r.sample(pad::UP, 0), 0);
    }
    assert_eq!(r.sample(pad::UP, 0), pad::UP);
}
#[test]
fn subset_has_no_inert_heal_placeholders_and_processing_projection_is_pristine() {
    assert_eq!(DEBUG_MENU_PAGES.iter().map(|p| p.len()).sum::<usize>(), 21);
    assert_eq!(DEBUG_MENU_PAGES.len(), 2);
    assert_eq!(DEBUG_MENU_PAGES[0].len(), DEBUG_MENU_ROWS_PER_PAGE);
    assert_eq!(DEBUG_MENU_PAGES[1].len(), 7);
    for &item in DEBUG_MENU_PAGES.iter().flat_map(|p| p.iter()) {
        let mut state = open();
        select(&mut state, item);
        assert_eq!(state.selected(), item);
    }
    let mut s = DebugMenuState::default();
    s.processing_map_location = Some(1072);
    s.processing_script = Some(5);
    s.processing_field_step = Some((3, 307));
    assert!(s.is_pristine());
    let mut original = Vec::new();
    DebugMenuState::default().fold_digest(&mut |v| original.push(v));
    let mut actual = Vec::new();
    s.fold_digest(&mut |v| actual.push(v));
    assert_eq!(original, actual);
}

#[test]
fn callbacks_that_return_one_close_and_stop_time_never_toggles_running() {
    for (item, expected) in [
        (DebugMenuItem::HeroSpeed, DebugMenuCommand::ToggleHeroSpeed),
        (
            DebugMenuItem::FreeCamera,
            DebugMenuCommand::ToggleFreeCamera,
        ),
        (DebugMenuItem::StartNewDay, DebugMenuCommand::StartNewDay),
        (
            DebugMenuItem::StopTime,
            DebugMenuCommand::SetTimeRunning(false),
        ),
    ] {
        let mut s = open();
        s.mode = Mode::Action(item);
        let step = s.run(neutral(), false, &live());
        assert_eq!(step.actions, vec![Action::Runtime(expected)]);
        assert!(!s.is_open());
    }
    let mut s = open();
    s.mode = Mode::Number(DebugMenuItem::ExecuteScript);
    s.script_file = 800;
    s.number = 5;
    assert_eq!(
        s.run(edge(pad::CROSS), false, &live()).actions,
        vec![Action::Runtime(DebugMenuCommand::ExecuteScript {
            file: 800,
            script: 5
        })]
    );
    assert!(!s.is_open());
}

#[test]
fn processing_packet_retains_rmf_start_identity_across_packet_jumps() {
    let mut world = World::new(
        lycoris_core::GameBuild::Debug,
        crate::world::PlaybackPolicy::default(),
    );
    world.debug_runtime.native_flags = crate::debug_actions::PROCESSING_STATUS_FLAG;
    assert!(world.debug_menu_frame().is_none());
    world.field_active = true;
    world.talk.packet_index = 12;
    world.talk.stream_packet_index = 44;
    world.talk.snapshot.file_slot = 2;
    assert_eq!(
        world
            .debug_menu_frame()
            .unwrap()
            .processing
            .unwrap()
            .talk_packet,
        Some(12)
    );
    world.talk.snapshot.file_slot = -1;
    assert_eq!(
        world
            .debug_menu_frame()
            .unwrap()
            .processing
            .unwrap()
            .talk_packet,
        None
    );
    world.debug_menu_enabled = false;
    assert!(world.debug_menu_frame().is_none());
}

#[test]
fn japanese_event_check_entries_dispatch_their_live_editors() {
    for (item, kind) in [
        (DebugMenuItem::EventFlags, DebugEditorKind::EventFlags),
        (DebugMenuItem::EventValues, DebugEditorKind::EventValues),
    ] {
        let mut state = open();
        select(&mut state, item);
        assert_eq!(state.page, 1);
        state.run(edge(pad::CROSS), false, &live());
        assert_eq!(
            state.run(neutral(), false, &live()).actions,
            vec![Action::Editor(kind)]
        );
        assert_eq!(state.mode, Mode::Editor);
        assert!(
            item.label_shift_jis()
                .is_some_and(|words| !words.is_empty())
        );
    }
}

#[test]
fn processing_field_step_projection_and_digest_follow_the_live_owner() {
    let mut world = World::new(
        lycoris_core::GameBuild::Debug,
        crate::world::PlaybackPolicy::default(),
    );
    world.field_active = true;
    world.debug_runtime.native_flags = crate::debug_actions::PROCESSING_STATUS_FLAG;
    world.debug_menu_latch_field_step();
    let mut frame = world.debug_menu_frame().unwrap();
    assert_eq!(
        frame.processing.as_ref().unwrap().field_step,
        world.debug_processing_field_step()
    );
    let mut normal = Vec::new();
    frame.fold_digest(&mut |word| normal.push(word));
    frame.processing.as_mut().unwrap().field_step = Some((3, 307));
    let mut transitioning = Vec::new();
    frame.fold_digest(&mut |word| transitioning.push(word));
    assert_ne!(normal, transitioning);
    frame.processing.as_mut().unwrap().field_step = Some((3, 308));
    let mut next_detail = Vec::new();
    frame.fold_digest(&mut |word| next_detail.push(word));
    assert_ne!(transitioning, next_detail);
    world.debug_menu.processing_field_step = Some((3, 307));
    assert_eq!(world.debug_processing_field_step(), None);
    assert_eq!(
        world
            .debug_menu_frame()
            .unwrap()
            .processing
            .unwrap()
            .field_step,
        Some((3, 307)),
        "publication retains the pre-dispatch field step"
    );
}
