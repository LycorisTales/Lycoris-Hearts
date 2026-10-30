use super::*;
use crate::{
    actors::CreateOutcome,
    animation_colour::{
        ColourControllerTrack, ColourDestination, ColourModelLayout, ColourModelNode,
        ColourObjectId, ControllerChannel, ControllerEntry,
    },
    animation_driver::ObjectWrite,
    checkpoint::WorldState,
    dynamics::{IDENTITY, NodeChannels},
    world::{PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
use std::sync::Arc;

#[test]
fn object_fields_follow_exact_node_at_write_and_independent_capture() -> io::Result<()> {
    let mut names = [[0u8; 16]; 2];
    names[0][0] = b'A';
    names[1][0] = b'B';
    let nodes = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let object = ColourObjectId {
                tree_offset: 0,
                node: index,
            };
            ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name: *name,
                name_hash: u32::from(name[0]),
                object,
                destination: ColourDestination::Mesh(object),
            }
        })
        .collect();
    let mut model = ModelColourState::new(Arc::new(ColourModelLayout { nodes }))?;
    let types = [22, 16, 45];
    model.main_tracks = Some(
        names
            .iter()
            .map(|name| ColourControllerTrack {
                name: *name,
                name_hash: u32::from(name[0]),
                lookup_name: true,
                channels: types
                    .iter()
                    .map(|type_id| ControllerChannel {
                        type_id: *type_id,
                        selector: 0,
                        axis: 0,
                        per_object_flag: 0,
                        parameter_kind: 0,
                        key_count: 1,
                        parameter: Vec::new(),
                    })
                    .collect(),
            })
            .collect(),
    );
    model.main_entries = Some(
        (0..2)
            .flat_map(|track| {
                (0..3).map(move |channel| ControllerEntry {
                    track,
                    channel,
                    interface: ControllerInterface::Present,
                    target: ControllerTarget::Node(track),
                })
            })
            .collect(),
    );
    let authored = NodeChannels {
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        pivot: IDENTITY,
        runtime_root: false,
    };
    let mut applied = PoseSnapshot::default();
    applied.prepare_nodes(&names, &[authored; 2])?;
    let mut pose = ActorPose::default();
    pose.prepare(2)?;
    for track in 0..2 {
        for (channel, type_id) in types.iter().enumerate() {
            pose.push_object_write(ObjectWrite {
                track,
                channel,
                type_id: *type_id,
                value: (track * 3 + channel + 1) as f32 / 10.0,
            })?;
        }
    }
    applied.apply_object_writes(&pose, &model, false)?;
    assert_eq!(
        applied.object_fields(0).unwrap(),
        ObjectFieldValues {
            target_roll_214: Some(0.2),
            visibility_200: Some(0.1),
            object_260: Some(0.3),
            ..ObjectFieldValues::default()
        }
    );
    assert_eq!(
        applied.object_fields(1).unwrap(),
        ObjectFieldValues {
            target_roll_214: Some(0.5),
            visibility_200: Some(0.4),
            object_260: Some(0.6),
            ..ObjectFieldValues::default()
        }
    );
    let mut frozen = PoseSnapshot::default();
    frozen.prepare_nodes(&names, &[authored; 2])?;
    frozen.copy_from(&applied)?;
    let reversed = [Some(1), Some(1), Some(1), Some(0), Some(0), Some(0)];
    frozen.set_capture_bindings(&model, &reversed)?;
    frozen.freeze_object_stamps(&model, &reversed)?;
    assert_eq!(
        frozen.capture_stamps(),
        Some(
            [
                vec![
                    Some(CapturedEntryStamp::Scalar(0.4)),
                    Some(CapturedEntryStamp::Scalar(0.5)),
                    Some(CapturedEntryStamp::Scalar(0.6))
                ],
                vec![
                    Some(CapturedEntryStamp::Scalar(0.1)),
                    Some(CapturedEntryStamp::Scalar(0.2)),
                    Some(CapturedEntryStamp::Scalar(0.3))
                ],
            ]
            .as_slice()
        )
    );
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.colours = Some(model);
    actor.animation.applied = applied.clone();
    actor.animation.complement = frozen.clone();
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("am10-object-fields".into());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .complement
        .object_fields[0]
        .visibility_200 = Some(0.9);
    assert_ne!(world.seeded_digest("am10-object-fields".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("am10-object-fields".into()), digest);
    assert_eq!(world.actors.get(id).unwrap().animation.complement, frozen);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .applied
        .object_fields[0]
        .target_roll_214 = Some(0.9);
    assert_ne!(
        world.seeded_digest("am10-object-fields".into()),
        digest,
        "an applied target-roll change must affect the world digest"
    );
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("am10-object-fields".into()), digest);
    assert_eq!(world.actors.get(id).unwrap().animation.applied, applied);
    Ok(())
}
