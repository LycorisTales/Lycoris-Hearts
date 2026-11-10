use super::*;

fn published_widescreen(world: &World) -> bool {
    camera(
        &world.camera,
        &world.camera_system.system,
        world.display_option(),
        false,
    )
    .widescreen
}

#[test]
fn the_picture_publishes_the_live_wide_display_bit_not_the_camera_frame_copy() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    // A switch no camera frame has run since: the frame's copy still says
    // 4:3, the live configuration byte says 16:9.
    world.camera.widescreen = false;
    world.set_wide_display(true);
    assert!(world.display_option().widescreen());
    assert!(published_widescreen(&world));

    // The other way, e.g. a title reset cleared nothing the picture reads.
    world.camera.widescreen = true;
    world.set_wide_display(false);
    assert!(!published_widescreen(&world));
}
