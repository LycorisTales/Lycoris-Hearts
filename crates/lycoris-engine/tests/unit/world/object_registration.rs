use super::*;

#[test]
fn usa_manager_append_order_survives_handler_retirement_and_checkpoint() -> io::Result<()> {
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
    // USA 0x275F24 re-develops retained data. Its file identity survives, but
    // the new object tree is appended after intervening filters/characters.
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
fn usa_new_map_tree_reappends_ordinary_character_objects_in_physical_slot_order() -> io::Result<()>
{
    let mut registrations = ObjectRegistration::default();
    let old = ActorId {
        index: 0,
        generation: 1,
    };
    let later_slot = ActorId {
        index: 3,
        generation: 1,
    };
    let reused = ActorId {
        index: 0,
        generation: 2,
    };
    registrations.register_actor(old)?;
    registrations.register_actor(later_slot)?;
    registrations.retire_actor(old);
    registrations.register_actor(reused)?;
    assert!(registrations.actor(later_slot) < registrations.actor(reused));
    let retained_mosaic = registrations.allocate()?;
    let map = MapResource {
        map: 97,
        disk: None,
        serial: 1,
    };
    let map_serial = registrations.register_map_tree(map, true)?;
    assert!(retained_mosaic < map_serial);
    assert!(map_serial < registrations.actor(reused));
    assert!(registrations.actor(reused) < registrations.actor(later_slot));
    let saved = registrations.clone();
    let ordinary = registrations.actor(reused);
    assert_eq!(registrations.register_map_tree(map, false)?, map_serial);
    assert_eq!(registrations.actor(reused), ordinary);
    let resumed_tree = registrations.register_map_tree(map, true)?;
    assert!(resumed_tree > saved.actor(later_slot));
    assert!(resumed_tree < registrations.actor(reused));
    assert!(registrations.actor(reused) < registrations.actor(later_slot));
    let mut restored = saved;
    assert_eq!(restored.register_map_tree(map, true)?, resumed_tree);
    let mut digest = Vec::new();
    let mut restored_digest = Vec::new();
    registrations.fold_digest(&mut |word| digest.push(word));
    restored.fold_digest(&mut |word| restored_digest.push(word));
    assert_eq!(digest, restored_digest);
    Ok(())
}

#[test]
fn retail_map_renderer_birth_changes_only_for_new_tree_and_is_checkpointed() -> io::Result<()> {
    let mut state = ObjectRegistration::default();
    let map = MapResource {
        map: 241,
        disk: None,
        serial: 1,
    };
    state.register_map_tree(map, true)?;
    state.capture_map_renderer_constructor_flags(map, true, 0x09)?;
    assert_eq!(state.map_renderer_constructor_flags(map), Some(0x09));
    let saved = state.clone();
    state.register_map_tree(map, false)?;
    state.capture_map_renderer_constructor_flags(map, false, 0x0b)?;
    assert_eq!(state.map_renderer_constructor_flags(map), Some(0x09));
    state.register_map_tree(map, true)?;
    state.capture_map_renderer_constructor_flags(map, true, 0x0b)?;
    assert_eq!(state.map_renderer_constructor_flags(map), Some(0x0b));
    assert_eq!(saved.map_renderer_constructor_flags(map), Some(0x09));
    let mut before = Vec::new();
    let mut after = Vec::new();
    saved.fold_digest(&mut |word| before.push(word));
    state.fold_digest(&mut |word| after.push(word));
    assert_ne!(before, after);
    state.retain_maps(&[]);
    assert_eq!(state.map_renderer_constructor_flags(map), None);
    assert_eq!(state.retained_bytes(), 0);
    Ok(())
}

#[test]
fn retail_shadow_sort_birth_and_slot_generation_are_distinct() -> io::Result<()> {
    let mut state = ObjectRegistration::default();
    let actor = ActorId {
        index: 1,
        generation: 1,
    };
    state.register_actor(actor)?;
    assert!(!state.actor_shadow_sorted(actor));
    let map = MapResource {
        map: 241,
        disk: None,
        serial: 1,
    };
    state.register_map_tree(map, true)?;
    assert!(state.actor_shadow_sorted(actor));
    let fresh = ActorId {
        generation: 2,
        ..actor
    };
    state.register_actor(fresh)?;
    assert!(!state.actor_shadow_sorted(fresh));
    assert!(!state.actor_shadow_sorted(actor));
    Ok(())
}
