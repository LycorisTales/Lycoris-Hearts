use super::*;

#[test]
fn manager_append_order_survives_handler_retirement_and_checkpoint() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(first) = world.actors.create(1, 0, None, 0)? else {
        panic!("first actor");
    };
    let first_serial = world.object_registration.register_actor(first)?;
    let mosaic = world.object_registration.allocate()?;
    let CreateOutcome::Created(second) = world.actors.create(2, 0, None, 0)? else {
        panic!("second actor");
    };
    let second_serial = world.object_registration.register_actor(second)?;
    assert!(first_serial < mosaic && mosaic < second_serial);
    let saved = crate::checkpoint::WorldState::capture(&world);
    let digest = world.seeded_digest(String::new());
    world.object_registration.retire_actor(first);
    world.actors.remove(first);
    let CreateOutcome::Created(reused) = world.actors.create(3, 0, None, 0)? else {
        panic!("reused actor");
    };
    assert_eq!(reused.index, first.index);
    assert_ne!(reused.generation, first.generation);
    let reuse_serial = world.object_registration.register_actor(reused)?;
    assert!(reuse_serial > second_serial);
    let mut receivers = [reused, second];
    world.object_registration.order_receivers(&mut receivers);
    assert_eq!(receivers, [second, reused]);
    assert_eq!(world.object_registration.actor(first), 0);
    let mut restored = World::new(GameBuild::Usa, PlaybackPolicy::default());
    saved.restore(&mut restored)?;
    assert_eq!(restored.seeded_digest(String::new()), digest);
    assert_eq!(restored.object_registration.actor(first), first_serial);
    assert_eq!(restored.object_registration.allocate()?, reuse_serial);
    Ok(())
}

#[test]
fn registration_bounds_map_lifetimes_without_recycling_serials() -> io::Result<()> {
    let mut registrations = ObjectRegistration::default();
    let maps = std::array::from_fn::<_, 4, _>(|index| MapResource {
        map: index as u32,
        disk: None,
        serial: index as u64 + 1,
    });
    for (index, map) in maps.into_iter().enumerate() {
        assert_eq!(registrations.register_map(map)?, index as u64 + 1);
        assert_eq!(registrations.register_map(map)?, index as u64 + 1);
    }
    let next = MapResource {
        map: 5,
        disk: None,
        serial: 5,
    };
    assert!(registrations.register_map(next).is_err());
    registrations.retain_maps(&maps[1..]);
    assert_eq!(registrations.map(maps[0]), 0);
    assert_eq!(registrations.register_map(next)?, 5);
    // Re-developing kept data keeps its file identity, but the new
    // object tree is appended after intervening filters/characters.
    let intervening_filter = registrations.allocate()?;
    let recreated = registrations.register_map_tree(maps[1], true)?;
    assert!(recreated > intervening_filter);
    assert_eq!(registrations.register_map(maps[1])?, recreated);
    assert_eq!(registrations.map(maps[1]), recreated);
    registrations.next = u64::MAX;
    assert!(registrations.allocate().is_err());
    assert_eq!(registrations.next, u64::MAX);
    Ok(())
}

#[test]
fn shadow_sort_does_not_change_dynamic_task_admission() -> std::io::Result<()> {
    use crate::{
        actors::ActorId,
        world::{MapResource, object_registration::ObjectRegistration},
    };
    let mut tasks = ObjectRegistration::default();
    let actor = ActorId {
        index: 0,
        generation: 1,
    };
    tasks.register_actor(actor)?;
    tasks.begin_dispatch();
    tasks.register_map_tree(
        MapResource {
            map: 1,
            serial: 1,
            disk: None,
        },
        true,
    )?;
    assert!(tasks.admitted(tasks.actor_task(actor)));
    assert!(!tasks.admitted(tasks.actor(actor)));
    tasks.retire_actor(actor);
    tasks.register_actor(actor)?;
    assert!(!tasks.admitted(tasks.actor_task(actor)));
    tasks.begin_dispatch();
    assert!(tasks.admitted(tasks.actor_task(actor)));
    Ok(())
}
