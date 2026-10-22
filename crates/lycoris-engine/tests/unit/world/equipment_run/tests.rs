use super::*;

fn actor(world: &mut World, number: u32) -> ActorId {
    let crate::actors::CreateOutcome::Created(id) =
        world.actors.create(number, 0, None, 0).unwrap()
    else {
        panic!("expected fresh actor")
    };
    id
}

#[test]
fn manager_order_uses_original_signed_slot_priorities_and_cleared_holes() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let a = actor(&mut world, 1);
    let b = actor(&mut world, 2);
    let c = actor(&mut world, 3);
    world.actors.get_mut(a).unwrap().run_priority = 2;
    world.actors.get_mut(b).unwrap().run_priority = 0;
    world.actors.get_mut(c).unwrap().run_priority = 1;
    // This is intentionally not a stable sort: native compares slot2's
    // priority against original slot0 first and inserts before it.
    assert_eq!(world.actors.manager_run_order(), [c, b, a]);
    world.actors.remove(b);
    assert_eq!(world.actors.manager_run_order(), [c, a]);
    world.actors.get_mut(c).unwrap().run_priority = -1;
    assert_eq!(world.actors.manager_run_order(), [c, a]);
}
