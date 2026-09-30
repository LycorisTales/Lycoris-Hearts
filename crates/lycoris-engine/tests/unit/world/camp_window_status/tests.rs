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
    send(&mut world, 9, message::START);
    send(&mut world, 9, message::SHOW);
    send(&mut world, OBI_WINDOW, message::START);
    send(&mut world, OBI_WINDOW, message::HIDE);
    send(&mut world, OBI_WINDOW, message::SUSPEND);
    send(&mut world, 2, message::START);
    send(&mut world, 2, message::SHOW);
    assert_eq!(world.messages.open_windows, [9, OBI_WINDOW, 2]);
    let saved = CampWindowStatus::push(&mut world);
    assert_eq!(
        saved.statuses.iter().map(|s| s.0).collect::<Vec<_>>(),
        [9, OBI_WINDOW, 2]
    );
    assert!(!world.messages.obi.visible());
    send(&mut world, 9, message::WINDOW_STATUS);
    assert_eq!(world.messages.obi_window_result & 3, 3);
    send(&mut world, OBI_WINDOW, message::SHOW);
    send(&mut world, OBI_WINDOW, message::RESUME);
    saved.restore(&mut world);
    assert!(!world.messages.obi.visible());
    assert!(world.messages.obi.suspended());
    send(&mut world, 9, message::WINDOW_STATUS);
    assert_eq!(world.messages.obi_window_result & 3, 1);
}

#[test]
fn pop_does_not_resurrect_deleted_process_or_restore_obi_stage() {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    world
        .messages
        .windows
        .set_overlay_running(Overlay::Field, true);
    send(&mut world, OBI_WINDOW, message::START);
    world.messages.obi.stage = 1;
    assert_eq!(world.messages.obi.window_status(), 5);
    let saved = CampWindowStatus::push(&mut world);
    world.messages.obi.stage = 3;
    saved.clone().restore(&mut world);
    assert_eq!(world.messages.obi.stage, 3);
    assert_eq!(world.messages.obi.window_status(), 1);
    send(&mut world, OBI_WINDOW, message::STOP);
    saved.restore(&mut world);
    assert!(!world.messages.obi.running);
    assert_eq!(world.messages.obi_window_result, -1);
}
