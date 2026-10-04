use super::*;
use crate::{
    animation_colour::*,
    checkpoint::WorldState,
    world::{PlaybackPolicy, World},
};
use std::sync::Arc;
#[test]
fn duplicate_node_application_and_capture_bindings_restore_together() -> io::Result<()> {
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Same");
    let mut snapshot = PoseSnapshot::default();
    snapshot.prepare_nodes(
        &[name, name],
        &[crate::dynamics::NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: crate::dynamics::IDENTITY,
            runtime_root: false,
        }; 2],
    )?;
    let mut pose = ActorPose::default();
    pose.prepare(1)?;
    pose.set_name(0, b"Same");
    pose.row_mut(0).unwrap().position = Some([10.0, 20.0, 30.0]);
    snapshot.apply_pose_bound(&pose, None, None, Some(&[Some(1)]));
    assert_eq!(snapshot.point(0).unwrap().position, [0.0; 3]);
    assert_eq!(snapshot.point(1).unwrap().position, [10.0, 20.0, 30.0]);
    let nodes = (0..2)
        .map(|node| {
            let object = ColourObjectId {
                tree_offset: 0,
                node,
            };
            ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name,
                name_hash: 390,
                object,
                destination: ColourDestination::Mesh(object),
            }
        })
        .collect();
    let mut state = ModelColourState::new(Arc::new(ColourModelLayout { nodes }))?;
    state.bind_tracks(
        &[ColourControllerTrack {
            name,
            name_hash: 0,
            lookup_name: true,
            channels: vec![ControllerChannel {
                type_id: 1,
                selector: 0,
                axis: 0,
                per_object_flag: 0,
                parameter_kind: 0,
                key_count: 1,
                parameter: Vec::new(),
            }],
        }],
        false,
    );
    snapshot.set_capture_bindings(&state, &[Some(1)])?;
    assert_eq!(
        snapshot.capture_bindings(),
        Some([vec![Some(1)]].as_slice())
    );
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.colours = Some(state);
    actor.animation.complement = snapshot.clone();
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("capture".into());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .complement
        .invalidate_nodes();
    assert_ne!(world.seeded_digest("capture".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.actors.get(id).unwrap().animation.complement, snapshot);
    assert_eq!(world.seeded_digest("capture".into()), digest);
    let state = world
        .actors
        .get(id)
        .unwrap()
        .animation
        .colours
        .as_ref()
        .unwrap();
    let before = snapshot.clone();
    assert!(snapshot.set_capture_bindings(state, &[Some(2)]).is_err());
    assert_eq!(snapshot, before);
    let mut wrong = state.clone();
    Arc::make_mut(&mut wrong.layout).nodes[1].name[0] = b'X';
    assert!(snapshot.set_capture_bindings(&wrong, &[Some(1)]).is_err());
    assert_eq!(snapshot, before);
    Ok(())
}
