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
#[test]
fn native_pop_restores_reused_and_previously_empty_slots() -> std::io::Result<()> {
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(old) = world.actors.create(1, 0, None, 0)? else {
        panic!()
    };
    world.actors.get_mut(old).unwrap().data_attached = true;
    let saved = CampDisplay::push(&mut world);
    assert!(world.actors.remove(old));
    let CreateOutcome::Created(replacement) = world.actors.create(2, 0, None, 0)? else {
        panic!()
    };
    let CreateOutcome::Created(new_slot) = world.actors.create(3, 0, None, 0)? else {
        panic!()
    };
    assert_eq!(old.index, replacement.index);
    assert_ne!(old.generation, replacement.generation);
    world.actors.get_mut(replacement).unwrap().render.no_render = true;
    world.actors.get_mut(new_slot).unwrap().render.no_render = true;
    saved.restore(&mut world);
    assert!(!world.actors.get(replacement).unwrap().render.no_render);
    assert!(!world.actors.get(new_slot).unwrap().render.no_render);
    assert_eq!(world.map.visibility.display(0), None);
    Ok(())
}
