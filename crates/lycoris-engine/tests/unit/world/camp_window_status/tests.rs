use super::*;
use crate::{message::window::Overlay, world::PlaybackPolicy};
use lycoris_core::GameBuild;

#[test]
fn status_push_preserves_visibility_and_pop_restores_flags_in_process_order() {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world
        .messages
        .windows
        .set_overlay_running(Overlay::Field, true);
    send(&mut world, 9, message::START).unwrap();
    send(&mut world, 9, message::SHOW).unwrap();
    send(&mut world, OBI_WINDOW, message::START).unwrap();
    send(&mut world, OBI_WINDOW, message::HIDE).unwrap();
    send(&mut world, OBI_WINDOW, message::SUSPEND).unwrap();
    send(&mut world, 2, message::START).unwrap();
    send(&mut world, 2, message::SHOW).unwrap();
    assert_eq!(world.messages.open_windows, [9, OBI_WINDOW, 2]);
    let saved = CampWindowStatus::push(&mut world).unwrap();
    assert_eq!(
        saved.statuses.iter().map(|s| s.0).collect::<Vec<_>>(),
        [9, OBI_WINDOW, 2]
    );
    assert!(!world.messages.obi.visible());
    send(&mut world, 9, message::WINDOW_STATUS).unwrap();
    assert_eq!(world.messages.obi_window_result & 3, 3);
    send(&mut world, OBI_WINDOW, message::SHOW).unwrap();
    send(&mut world, OBI_WINDOW, message::RESUME).unwrap();
    saved.restore(&mut world).unwrap();
    assert!(!world.messages.obi.visible());
    assert!(world.messages.obi.suspended());
    send(&mut world, 9, message::WINDOW_STATUS).unwrap();
    assert_eq!(world.messages.obi_window_result & 3, 1);
}

#[test]
fn pop_does_not_resurrect_deleted_process_or_restore_obi_stage() {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world
        .messages
        .windows
        .set_overlay_running(Overlay::Field, true);
    send(&mut world, OBI_WINDOW, message::START).unwrap();
    world.messages.obi.stage = 1;
    assert_eq!(world.messages.obi.window_status(), 5);
    let saved = CampWindowStatus::push(&mut world).unwrap();
    world.messages.obi.stage = 3;
    saved.clone().restore(&mut world).unwrap();
    assert_eq!(world.messages.obi.stage, 3);
    assert_eq!(world.messages.obi.window_status(), 1);
    send(&mut world, OBI_WINDOW, message::STOP).unwrap();
    saved.restore(&mut world).unwrap();
    assert!(!world.messages.obi.running);
    assert_eq!(world.messages.obi_window_result, -1);
}

#[test]
fn camp_suspends_native_battle_facades_in_the_shared_process_order_and_restores_survivors()
-> std::io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    for id in [0xe, 8, 0x10, 0x15] {
        world.battle_window_message(id, 1)?;
        world.battle_window_message(id, 3)?;
    }
    world.battle_window_message(0x10, 8)?;
    assert_eq!(world.messages.open_windows, [0xe, 8, 0x10, 0x15]);
    let saved = CampWindowStatus::push(&mut world)?;
    assert_eq!(saved.statuses, [(0xe, 1), (8, 1), (0x10, 3), (0x15, 1)]);
    for id in [0xe, 8, 0x10, 0x15] {
        assert_eq!(world.battle_window_message(id, 13)? & 3, 3);
    }
    let checkpoint = crate::checkpoint::WorldState::capture(&world);
    for _ in 0..2 {
        world.battle_window_message(0xe, 2)?;
        saved.clone().restore(&mut world)?;
        assert!(!world.messages.open_windows.contains(&0xe));
        assert_eq!(world.battle_window_message(8, 13)? & 3, 1);
        assert_eq!(world.battle_window_message(0x10, 13)? & 3, 3);
        assert_eq!(world.battle_window_message(0x15, 13)? & 3, 1);
        checkpoint.restore(&mut world)?;
    }
    Ok(())
}
