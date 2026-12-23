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
    assert_eq!(s.row, 13);
    s.run(edge(pad::R1), false, &live());
    assert_eq!((s.page, s.row), (0, 0));
}

/// Add Item (page 2's last row but one, above Add Keyblade) takes an item id like the other number rows
/// and closes the menu on Cross, so its window shows over the field.
#[test]
fn add_item_sends_its_id_and_closes_the_menu() {
    let mut s = open();
    s.run(edge(pad::L1), false, &live());
    for _ in 0..2 {
        s.run(edge(pad::UP), false, &live());
        s.run(neutral(), false, &live());
    }
    assert_eq!(s.selected(), DebugMenuItem::AddItem);
    s.run(edge(pad::CROSS), false, &live());
    assert_eq!(s.mode, Mode::Number(DebugMenuItem::AddItem));
    assert_eq!(s.number, 1, "the first id offered is 1");
    for _ in 0..2 {
        s.run(edge(pad::UP), false, &live());
        s.run(neutral(), false, &live());
    }
    let step = s.run(edge(pad::CROSS), false, &live());
    assert!(matches!(
        step.actions.as_slice(),
        [Action::Runtime(DebugMenuCommand::AddItem(3))]
    ));
    assert!(!s.is_open());
    // Down from the first id wraps to the top: the last show-only card
    // number.
    let mut s = open();
    s.run(edge(pad::L1), false, &live());
    for _ in 0..2 {
        s.run(edge(pad::UP), false, &live());
        s.run(neutral(), false, &live());
    }
    s.run(edge(pad::CROSS), false, &live());
    s.run(edge(pad::DOWN), false, &live());
    assert_eq!(s.number, 4999);
}

/// Outside the overworld Add Item starts no window and gives nothing.
#[test]
fn add_item_does_nothing_outside_the_overworld() -> io::Result<()> {
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        crate::world::PlaybackPolicy::default(),
    );
    world.field_active = false;
    world.debug_add_item(1)?;
    assert!(world.debug_runtime.item_event.is_none());
    assert!(world.messages.windows.get(24).is_none());
    Ok(())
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
