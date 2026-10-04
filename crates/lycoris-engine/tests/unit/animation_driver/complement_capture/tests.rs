use super::*;
use crate::{
    actors::CreateOutcome,
    animation_colour::{
        ColourControllerTrack, ColourDestination, ColourModelLayout, ColourModelNode,
        ColourObjectId, ColourWrite, ControllerChannel,
    },
    checkpoint::WorldState,
    dynamics::{IDENTITY, NodeChannels},
    world::{PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
use std::sync::Arc;

#[test]
fn renderer_entry_stamp_restores_with_world_and_changes_digest() -> io::Result<()> {
    let mut name = [0u8; 16];
    name[0] = b'R';
    let object = ColourObjectId {
        tree_offset: 0,
        node: 0,
    };
    let mut state = ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name_hash: u32::from(b'R'),
            name,
            object,
            destination: ColourDestination::Mesh(object),
        }],
    }))?;
    state.bind_tracks(
        &[ColourControllerTrack {
            name,
            name_hash: 0,
            lookup_name: true,
            channels: vec![ControllerChannel {
                type_id: 37,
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
    state
        .apply_writes(
            &[ColourWrite {
                track: 0,
                channel: 0,
                value: [0.25, 0.5, 0.75, 1.0],
                lanes: 0b0111,
            }],
            false,
        )
        .map_err(io::Error::other)?;
    let authored = NodeChannels {
        position: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        pivot: IDENTITY,
        runtime_root: false,
    };
    let mut snapshot = PoseSnapshot::default();
    snapshot.prepare_nodes(&[name], &[authored])?;
    snapshot.set_capture_bindings(&state, &[Some(0)])?;
    snapshot.freeze_renderer_stamps(&state, &[Some(0)])?;
    assert_eq!(
        snapshot.capture_stamps(),
        Some([vec![Some(CapturedEntryStamp::Vector([0.25, 0.5, 0.75]))]].as_slice())
    );
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!("actor");
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.colours = Some(state);
    actor.animation.complement = snapshot.clone();
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("am10-entry-stamp".into());
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .complement
        .set_capture_stamp(0, 0, CapturedEntryStamp::Vector([0.1, 0.2, 0.3]))?;
    assert_ne!(world.seeded_digest("am10-entry-stamp".into()), digest);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("am10-entry-stamp".into()), digest);
    assert_eq!(world.actors.get(id).unwrap().animation.complement, snapshot);
    Ok(())
}
