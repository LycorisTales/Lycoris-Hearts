use super::{PlaybackPolicy, World};
use crate::{actors::CreateOutcome, checkpoint::WorldState, dynamics::NodeChannels};
use lycoris_core::GameBuild;

#[test]
fn direct_world_digest_tracks_final_scale_after_manager_cache_diverges() -> std::io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!("fresh actor was not created");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.applied.prepare_nodes(
        &[[0; 16]],
        &[NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: crate::dynamics::IDENTITY,
            runtime_root: false,
        }],
    )?;
    actor.auto_rate.sync_node_scale_value(0, [1.0; 3]);
    let checkpoint = WorldState::capture(&world);
    let initial = world.seeded_digest("same-published-snapshot".into());

    // SAF may write the hierarchy after AutoRate's cached last value.
    assert!(
        world
            .actors
            .get_mut(id)
            .unwrap()
            .animation
            .set_node_scale(0, [2.0, 3.0, 4.0])
    );
    assert_eq!(
        world.actors.get(id).unwrap().auto_rate.node_scales()[0].value,
        [1.0; 3]
    );
    assert_ne!(
        world.seeded_digest("same-published-snapshot".into()),
        initial
    );

    checkpoint.restore(&mut world)?;
    assert_eq!(
        world.seeded_digest("same-published-snapshot".into()),
        initial
    );
    assert_eq!(
        world.actors.get(id).unwrap().animation.node_scale(0),
        Some([1.0; 3])
    );
    Ok(())
}
