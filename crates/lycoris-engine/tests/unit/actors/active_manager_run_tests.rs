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

#[test]
fn duplicate_check_reaches_the_high_water_mark_after_a_hole() -> io::Result<()> {
    // USA 282E40/2827C0: deleting slot 0 leaves +0x10 at 2 while one actor is live.
    let mut store = ActorStore::new();
    let hole = create(&mut store, 1);
    let kept = create(&mut store, 2);
    store.remove(hole);
    assert!(matches!(
        store.create(2, 0, None, 0)?,
        CreateOutcome::Existing(id) if id == kept
    ));
    Ok(())
}
