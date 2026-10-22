use super::*;
use crate::{actors::CreateOutcome, world::PlaybackPolicy};
use lycoris_core::GameBuild;

#[test]
fn camp_display_restores_visible_hidden_and_detached_actors() -> std::io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(visible) = world.actors.create(1, 0, None, 0)? else {
        panic!()
    };
    let CreateOutcome::Created(hidden) = world.actors.create(2, 0, None, 0)? else {
        panic!()
    };
    let CreateOutcome::Created(detached) = world.actors.create(3, 0, None, 0)? else {
        panic!()
    };
    world.actors.get_mut(visible).unwrap().data_attached = true;
    world.actors.get_mut(hidden).unwrap().data_attached = true;
    world.actors.get_mut(hidden).unwrap().render.no_render = true;
    world
        .actors
        .get_mut(visible)
        .unwrap()
        .render
        .differential_motion = true;
    world.map.visibility.set_display(0, true);
    let saved = CampDisplay::push(&mut world);
    assert_eq!(world.map.visibility.display(0), Some(false));
    assert!(world.actors.iter().all(|actor| actor.render.no_render));
    saved.clone().restore(&mut world);
    assert!(!world.actors.get(visible).unwrap().render.no_render);
    assert!(world.actors.get(hidden).unwrap().render.no_render);
    assert!(world.actors.get(detached).unwrap().render.no_render);
    assert!(
        world
            .actors
            .get(visible)
            .unwrap()
            .render
            .differential_motion
    );
    assert_eq!(world.map.visibility.display(0), Some(true));
    Ok(())
}
