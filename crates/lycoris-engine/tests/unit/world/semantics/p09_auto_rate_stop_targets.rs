use super::*;
use crate::{
    actors::{CloneOutcome, CreateOutcome},
    commands::actor_requests::{AutoRateAction, AutoRateChannel, AutoRateStop},
    placement::{AttachedTransform, Attachment},
    world::PlaybackPolicy,
};

struct NoAssets;
impl EventAssets for NoAssets {}

#[test]
fn stop_scale_reaches_each_primary_clone_but_not_clone_only_children() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let make = |world: &mut World, number| -> io::Result<ActorId> {
        let CreateOutcome::Created(id) = world.actors.create(number, 0, None, 0)? else {
            return Err(io::Error::other("actor creation failed"));
        };
        world.actors.get_mut(id).unwrap().data_attached = true;
        Ok(id)
    };
    let root = make(&mut world, 1061)?;
    let CloneOutcome::Created(root_clone) = world.actors.create_clone(root, 0, 0xF0, 0)? else {
        return Err(io::Error::other("root clone creation failed"));
    };
    let child = make(&mut world, 1062)?;
    world.actors.get_mut(child).unwrap().attachment = Some(Attachment::CharacterBone {
        parent: root,
        bone: [0; 16],
        transform: AttachedTransform::default(),
    });
    let CloneOutcome::Created(child_clone) = world.actors.create_clone(child, 0, 0xF1, 0)? else {
        return Err(io::Error::other("child clone creation failed"));
    };
    let clone_child = make(&mut world, 1063)?;
    world.actors.get_mut(clone_child).unwrap().attachment = Some(Attachment::CharacterBone {
        parent: root_clone,
        bone: [0; 16],
        transform: AttachedTransform::default(),
    });
    assert_eq!(
        world.auto_rate_targets(root, true, true),
        [root, root_clone, child, child_clone]
    );
    for id in [root, root_clone, child, child_clone, clone_child] {
        let actor = world.actors.get_mut(id).unwrap();
        actor.auto_rate.sync_node_scale_value(0, [1.0; 3]);
        assert!(
            actor
                .auto_rate
                .play_scale_nodes(&[0], 0, 8.0, Some([1.0; 3]), [2.0; 3])
        );
    }
    let changed = world.apply_auto_rate(
        &mut NoAssets,
        ActorRef {
            index: root.index,
            number: 1061,
            variant: 0,
        },
        &[AutoRateAction::Stop(AutoRateStop {
            channel: AutoRateChannel::Scale,
            with_child: true,
            mode: None,
        })],
        None,
    )?;
    assert!(changed);
    for id in [root, root_clone, child, child_clone] {
        assert!(!world.actors.get(id).unwrap().auto_rate.scale_is_working());
    }
    assert!(
        world
            .actors
            .get(clone_child)
            .unwrap()
            .auto_rate
            .scale_is_working()
    );
    Ok(())
}
