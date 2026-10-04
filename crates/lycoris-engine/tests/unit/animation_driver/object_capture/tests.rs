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
fn category_three_root_constructor_visibility_is_live_and_reseed_retains_write() -> io::Result<()> {
    let mut payload = Vec::new();
    for word in [2u32, 1, 1, 3] {
        payload.extend_from_slice(&word.to_le_bytes());
    }
    let mut node = [0u8; 160];
    node[..2].copy_from_slice(&160u16.to_le_bytes());
    node[2..4].copy_from_slice(&144u16.to_le_bytes());
    node[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    node[14] = 3;
    node[15] = 0;
    node[144..148].copy_from_slice(b"root");
    payload.extend_from_slice(&node);
    payload.extend_from_slice(&1u32.to_le_bytes());
    let mut package = b"FSS\0".to_vec();
    package.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    package.extend_from_slice(&[0; 8]);
    package.extend_from_slice(&payload);
    let layout = ObjectFieldLayout::from_package(&package)?;
    assert_eq!(layout.seeds.len(), 1);
    assert_eq!(layout.seeds[0].values.visibility_200, Some(1.0));
    let model = ModelColourState::new(Arc::new(ColourModelLayout::from_package(&package)?))?;
    let mut name = [0u8; 16];
    name[..4].copy_from_slice(b"root");
    let authored = NodeChannels {
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        pivot: IDENTITY,
        runtime_root: true,
    };
    let mut applied = PoseSnapshot::default();
    applied.prepare_nodes(&[name], &[authored])?;
    applied.seed_object_fields(&layout, &model)?;
    assert_eq!(applied.object_visibility(&model, 0)?, Some(1.0));
    applied.write_visibility_for_node(&model, 0, 0.3)?;
    applied.seed_object_fields(&layout, &model)?;
    assert_eq!(applied.object_visibility(&model, 0)?, Some(0.3));
    Ok(())
}

#[test]
fn authored_visibility_and_named_write_share_the_complement_field() -> io::Result<()> {
    let mut name = [0u8; 16];
    name[..4].copy_from_slice(b"mesh");
    let object = ColourObjectId {
        tree_offset: 0,
        node: 0,
    };
    let model = ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name,
            name_hash: 1,
            object,
            destination: ColourDestination::Mesh(object),
        }],
    }))?;
    let authored = NodeChannels {
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        pivot: IDENTITY,
        runtime_root: false,
    };
    let mut applied = PoseSnapshot::default();
    applied.prepare_nodes(&[name], &[authored])?;
    let layout = ObjectFieldLayout {
        seeds: vec![ObjectFieldSeed {
            object,
            values: ObjectFieldValues {
                visibility_200: Some(0.6),
                ..Default::default()
            },
        }],
    };
    applied.seed_object_fields(&layout, &model)?;
    assert_eq!(applied.object_visibility(&model, 0)?, Some(0.6));
    let checkpoint = applied.clone();
    applied.write_visibility_for_node(&model, 0, 0.25)?;
    assert_eq!(applied.object_visibility(&model, 0)?, Some(0.25));
    applied.seed_object_fields(&layout, &model)?;
    assert_eq!(
        applied.object_visibility(&model, 0)?,
        Some(0.25),
        "model preparation cannot clobber the live Command32 write"
    );
    assert_eq!(checkpoint.object_visibility(&model, 0)?, Some(0.6));
    Ok(())
}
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
        }
    );
    assert_eq!(
        applied.object_fields(1).unwrap(),
        ObjectFieldValues {
            target_roll_214: Some(0.5),
            visibility_200: Some(0.4),
            object_260: Some(0.6),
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
