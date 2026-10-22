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
