use lycoris_core::GameBuild;
use lycoris_engine::{
    actors::CreateOutcome,
    animation_driver::ActorPose,
    checkpoint::WorldState,
    dynamics::{IDENTITY, NodeChannels},
    world::{PlaybackPolicy, World},
};
use std::io;

#[test]
fn same_model_new_clip_keeps_link_and_world_restore_recovers_prior_candidate() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(285, 0, None, 0)? else {
        panic!("actor slot needed");
    };
    let mut moving = [0u8; 16];
    moving[..7].copy_from_slice(b"MoveBox");
    let mut parent_a = [0u8; 16];
    parent_a[..7].copy_from_slice(b"ParentA");
    let mut parent_b = [0u8; 16];
    parent_b[..7].copy_from_slice(b"ParentB");
    let authored = NodeChannels {
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        pivot: IDENTITY,
        runtime_root: false,
    };
    let names = [moving, parent_a, parent_b];
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .applied
        .prepare_nodes(&names, &[authored; 3])?;
    let mut first = ActorPose::default();
    first.prepare(1)?;
    first.set_name(0, b"MoveBox");
    first.row_mut(0).unwrap().link_parent_name = Some(parent_a);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .applied
        .apply_pose(&first);
    let original_digest = world.seeded_digest("snapshot".to_owned());
    let checkpoint = WorldState::capture(&world);

    // A later same-model clip has no SetValue26. The native object retains
    // the last valid +0x208 link rather than restoring its authored parent.
    let mut next = ActorPose::default();
    next.prepare(1)?;
    next.set_name(0, b"MoveBox");
    let applied = &mut world.actors.get_mut(id).unwrap().animation.applied;
    applied.prepare_nodes(&names, &[authored; 3])?;
    applied.apply_pose(&next);
    assert_eq!(applied.link_candidates().next().unwrap().2, &[parent_a][..],);
    assert_eq!(world.seeded_digest("snapshot".to_owned()), original_digest);

    // A subsequent write changes the live topology and ordinary-actor digest.
    next.row_mut(0).unwrap().link_parent_name = Some(parent_b);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .applied
        .apply_pose(&next);
    assert_ne!(world.seeded_digest("snapshot".to_owned()), original_digest);
    checkpoint.restore(&mut world)?;
    assert_eq!(world.seeded_digest("snapshot".to_owned()), original_digest);
    assert_eq!(
        world
            .actors
            .get(id)
            .unwrap()
            .animation
            .applied
            .link_candidates()
            .next()
            .unwrap()
            .2,
        &[parent_a][..],
    );
    Ok(())
}
