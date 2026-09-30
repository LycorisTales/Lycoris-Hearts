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
fn idle_slot_zero_detach_clears_parked_requests() -> io::Result<()> {
    let (mut world, id) = fixture()?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .anim
        .set_animation(crate::complement::AnimationRequest {
            index: 3,
            slot: 2,
            ..Default::default()
        })
        .unwrap();
    assert!(world.actors.get(id).unwrap().anim.running().is_none());
    assert_eq!(world.actors.get(id).unwrap().anim.parked(), 1);
    world.detach_local_animation_slots_with_scripts(&mut EmptyAssets, None, id, 1)?;
    assert_eq!(world.actors.get(id).unwrap().anim.parked(), 0);
    Ok(())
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

#[test]
fn source_null_pending_selector_survives_local_detach() -> io::Result<()> {
    let (mut world, id) = fixture()?;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .set_animation_slot(3, 0x123);
    world.detach_local_animation_slots_with_scripts(&mut EmptyAssets, None, id, 1 << 3)?;
    assert_eq!(world.actors.get(id).unwrap().animation_slot(3), Some(0x123));
    world.actors.get_mut(id).unwrap().animation.loaded_sources[3] =
        Some(std::sync::Arc::from([0u8; 16]));
    world.detach_local_animation_slots_with_scripts(&mut EmptyAssets, None, id, 1 << 3)?;
    assert_eq!(world.actors.get(id).unwrap().animation_slot(3), None);
    Ok(())
}
