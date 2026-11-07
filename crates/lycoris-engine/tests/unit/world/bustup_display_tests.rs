use super::*;
use crate::message::bustup::{BustupCamera, DISPLAY_BUFFER};
use lycoris_core::GameBuild;

#[test]
fn the_bust_up_camera_follows_a_live_aspect_switch() {
    let policy = PlaybackPolicy {
        widescreen: true,
        ..PlaybackPolicy::default()
    };
    let mut world = World::new(GameBuild::Usa, policy);
    let (width, height) = DISPLAY_BUFFER;

    world.run_bustup(1.0);
    assert_eq!(
        world.messages.bustup.camera,
        Some(BustupCamera::configure(width, height, true))
    );

    // Settings switches 16:9 to 4:3 while the launch policy still says 16:9.
    world.set_wide_display(false);
    world.run_bustup(1.0);
    assert_eq!(
        world.messages.bustup.camera,
        Some(BustupCamera::configure(width, height, false))
    );
}
