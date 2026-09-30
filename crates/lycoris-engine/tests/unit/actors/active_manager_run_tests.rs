use super::*;
fn create(store: &mut ActorStore, number: u32) -> ActorId {
    let CreateOutcome::Created(id) = store.create(number, 0, None, 0).unwrap() else {
        panic!("fresh actor")
    };
    id
}
fn digest(store: &ActorStore) -> Vec<u8> {
    let mut bytes = Vec::new();
    store.fold_manager_run_digest(&mut |part| bytes.extend_from_slice(part));
    bytes
}

#[test]
fn creation_in_initial_empty_slot_keeps_original_pointer_and_appends_duplicate() -> io::Result<()> {
    let mut store = ActorStore::new();
    let a = create(&mut store, 1);
    let hole = create(&mut store, 2);
    let c = create(&mut store, 3);
    store.remove(hole);
    store.begin_manager_run()?;
    assert_eq!(store.next_manager_actor()?, Some(a));
    let inserted = create(&mut store, 4);
    assert_eq!(inserted.index, hole.index);
    assert_eq!(store.next_manager_actor()?, Some(inserted));
    assert_eq!(store.next_manager_actor()?, Some(c));
    assert_eq!(store.next_manager_actor()?, Some(inserted));
    assert_eq!(store.next_manager_actor()?, None);
    store.finish_manager_run();
    assert!(!store.manager_run_active());
    Ok(())
}

#[test]
fn deleted_pointer_replacement_behind_cursor_is_not_revisited_and_future_one_is() -> io::Result<()>
{
    let mut store = ActorStore::new();
    let a = create(&mut store, 1);
    let b = create(&mut store, 2);
    let c = create(&mut store, 3);
    store.begin_manager_run()?;
    assert_eq!(store.next_manager_actor()?, Some(a));
    store.remove(a);
    let earlier = create(&mut store, 4);
    assert_eq!(earlier.index, a.index);
    store.remove(c);
    let future = create(&mut store, 5);
    assert_eq!(future.index, c.index);
    assert_eq!(store.next_manager_actor()?, Some(b));
    assert_eq!(store.next_manager_actor()?, Some(future));
    assert_eq!(store.next_manager_actor()?, None);
    Ok(())
}

#[test]
fn deletion_nulls_every_alias_and_active_checkpoint_retains_cursor_and_failure() -> io::Result<()> {
    let mut world = crate::world::World::new(
        lycoris_core::GameBuild::Usa,
        crate::world::PlaybackPolicy::default(),
    );
    let a = create(&mut world.actors, 1);
    let hole = create(&mut world.actors, 2);
    let c = create(&mut world.actors, 3);
    world.actors.remove(hole);
    let baseline = world.actors.retained_bytes();
    world.actors.begin_manager_run()?;
    assert!(world.actors.retained_bytes() > baseline);
    assert_eq!(world.actors.next_manager_actor()?, Some(a));
    let inserted = create(&mut world.actors, 4);
    let bytes = digest(&world.actors);
    let saved = crate::checkpoint::WorldState::capture(&world);
    world.actors.remove(inserted);
    assert_eq!(world.actors.next_manager_actor()?, Some(c));
    assert_eq!(
        world.actors.next_manager_actor()?,
        None,
        "all aliases were nulled"
    );
    saved.restore(&mut world)?;
    assert_eq!(digest(&world.actors), bytes);
    assert_eq!(world.actors.next_manager_actor()?, Some(inserted));
    assert_eq!(world.actors.next_manager_actor()?, Some(c));
    assert_eq!(world.actors.next_manager_actor()?, Some(inserted));
    world.actors.fail_manager_run();
    let failed = digest(&world.actors);
    assert_ne!(failed, bytes);
    assert!(world.actors.next_manager_actor().is_err());
    assert!(
        world.actors.begin_manager_run().is_err(),
        "cannot silently restart partial callbacks"
    );
    Ok(())
}
