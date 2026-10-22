use super::*;
struct EmptyAssets;
impl EventAssets for EmptyAssets {}

fn fixture() -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(1, 100, None, 0)? else {
        panic!("actor creation");
    };
    world.actors.get_mut(id).unwrap().anim.set_data_attached();
    Ok((world, id))
}

#[test]
fn manager_clone_after_animator_unlink_still_detaches_all_local_slots() -> io::Result<()> {
    let (mut world, id) = fixture()?;
    let CreateOutcome::Created(source) = world.actors.create(2, 0, None, 0)? else {
        panic!("source");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.clone_of = Some(source);
    actor.animation.clone_source = None;
    actor.set_animation_slot(3, 0x123);
    actor.animation.loaded_sources[3] = Some(std::sync::Arc::from([0u8; 16]));
    world.detach_animation_slots_with_scripts(&mut EmptyAssets, None, id, 1)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(
        actor.animation_slot(3),
        None,
        "manager clone arm passes all slots"
    );
    assert_eq!(
        actor.clone_of,
        Some(source),
        "local detach preserves model clone marker"
    );
    Ok(())
}
