use super::*;

fn create(store: &mut ActorStore, number: u32) -> io::Result<ActorId> {
    match store.create(number, 0, None, 0)? {
        CreateOutcome::Created(id) => Ok(id),
        other => Err(io::Error::other(format!("create: {other:?}"))),
    }
}

#[test]
fn hidden_clock_selector_and_option_qualification_enter_world_digest_and_checkpoint()
-> io::Result<()> {
    let mut world = crate::world::World::new(lycoris_core::GameBuild::Usa, Default::default());
    let id = create(&mut world.actors, 1)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .attach_move_collision_classes()
        .unwrap();
    let saved = crate::checkpoint::WorldState::capture(&world);
    let pose = world.actors.get(id).unwrap().placement;
    let digest = world.seeded_digest("identical visible publication".to_owned());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .fall
        .as_mut()
        .unwrap()
        .clock_bits = (-0.0f32).to_bits();
    let clock_digest = world.seeded_digest("identical visible publication".to_owned());
    assert_ne!(
        clock_digest, digest,
        "raw signed-zero clock future must be retained"
    );
    world
        .actors
        .get_mut(id)
        .unwrap()
        .fall
        .as_mut()
        .unwrap()
        .set_selector(3);
    let selector_digest = world.seeded_digest("identical visible publication".to_owned());
    assert_ne!(
        selector_digest, clock_digest,
        "selector aliases the raw inertia W lane"
    );
    world.actors.get_mut(id).unwrap().option_qualified = false;
    assert_ne!(
        world.seeded_digest("identical visible publication".to_owned()),
        selector_digest
    );
    assert_eq!(world.actors.get(id).unwrap().placement, pose);
    saved.restore(&mut world)?;
    assert_eq!(
        world.seeded_digest("identical visible publication".to_owned()),
        digest
    );
    assert_eq!(
        world.actors.get(id).unwrap().fall,
        Some(FallController::fresh())
    );
    assert!(world.actors.get(id).unwrap().option_qualified);
    Ok(())
}

#[test]
fn collision_allocation_generation_enters_checkpoint_digest_and_refuses_overflow() -> io::Result<()>
{
    let mut world = crate::world::World::new(lycoris_core::GameBuild::Usa, Default::default());
    let id = create(&mut world.actors, 1)?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .attach_move_collision_classes()?;
    let saved = crate::checkpoint::WorldState::capture(&world);
    let original = world.seeded_digest("native collision allocation".into());
    let generation = world.actors.get(id).unwrap().collision_generation;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .attach_move_collision_classes()?;
    assert_ne!(
        world.seeded_digest("native collision allocation".into()),
        original
    );
    saved.restore(&mut world)?;
    assert_eq!(
        world.actors.get(id).unwrap().collision_generation,
        generation
    );
    assert_eq!(
        world.seeded_digest("native collision allocation".into()),
        original
    );
    let actor = world.actors.get_mut(id).unwrap();
    actor.collision_generation = u32::MAX;
    let before = actor.clone();
    assert!(actor.attach_move_collision_classes().is_err());
    assert!(actor.detach_move_collision_option_classes().is_err());
    assert_eq!(actor.collision_generation, u32::MAX);
    assert_eq!(actor.fall, before.fall);
    assert_eq!(actor.floor, before.floor);
    assert_eq!(actor.collision_present, before.collision_present);
    Ok(())
}
