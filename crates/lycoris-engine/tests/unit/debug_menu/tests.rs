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
