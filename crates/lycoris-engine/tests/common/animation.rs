//! The three synthetic tracks used by animation and publication fixtures.
//! Specialized asset providers retain their own sampling/recording policies;
//! shared pose and clip structures have one construction site.

use super::{command, selector};
use lycoris_engine::{
    animation_driver::{ActorPose, PoseOutcome, ResolvedClip},
    complement::ClipFacts,
};
use std::io;

pub const TRACKS: usize = 3;
pub const TRACK_NAMES: [&[u8]; TRACKS] = [b"root", b"Bip01 Head", b"lantern"];

macro_rules! controller_fixture {
    () => {
        fn actor_node_tree(
            &mut self,
            _: lycoris_core::DiskIndex,
            _: Option<u8>,
        ) -> std::io::Result<Option<std::sync::Arc<lycoris_engine::particles::tree::Hierarchy>>> {
            let layout = crate::common::animation::model_layout();
            let names = layout.nodes.iter().map(|node| node.name).collect();
            let nodes = (0..3)
                .map(|i| lycoris_engine::dynamics::NodeChannels {
                    position: [0.; 3],
                    rotation: [0., 0., 0., 1.],
                    scale: [1.; 3],
                    pivot: lycoris_engine::dynamics::IDENTITY,
                    runtime_root: i == 0,
                })
                .collect();
            Ok(Some(std::sync::Arc::new((
                names,
                nodes,
                vec![None, Some(0), Some(0)],
                vec![0; 3],
            ))))
        }
        fn actor_colour_layout(
            &mut self,
            _: lycoris_core::DiskIndex,
            _: Option<u8>,
        ) -> std::io::Result<
            Option<std::sync::Arc<lycoris_engine::animation_colour::ColourModelLayout>>,
        > {
            Ok(Some(crate::common::animation::model_layout()))
        }
        fn animation_binding_tracks(
            &mut self,
            _: lycoris_engine::animation_driver::ClipAddress,
        ) -> std::io::Result<Option<Vec<lycoris_engine::animation_colour::ColourControllerTrack>>> {
            Ok(Some(crate::common::animation::controller_tracks()))
        }
        fn animation_controller_flags(
            &mut self,
            _: lycoris_engine::animation_driver::ClipAddress,
        ) -> std::io::Result<Option<[u8; 2]>> {
            Ok(Some([0, 0]))
        }
    };
}
pub(crate) use controller_fixture;

pub fn model_layout() -> std::sync::Arc<lycoris_engine::animation_colour::ColourModelLayout> {
    use lycoris_engine::animation_colour::*;
    std::sync::Arc::new(ColourModelLayout {
        nodes: TRACK_NAMES
            .iter()
            .enumerate()
            .map(|(node, label)| {
                let mut name = [0; 16];
                name[..label.len()].copy_from_slice(label);
                let object = ColourObjectId {
                    tree_offset: 0,
                    node,
                };
                ColourModelNode {
                    source_node_type: 1,
                    source_group_shadow_volume: false,
                    render_flags: 0,
                    name,
                    name_hash: label.iter().map(|b| u32::from(*b)).sum(),
                    object,
                    destination: ColourDestination::Mesh(object),
                }
            })
            .collect(),
    })
}

pub fn controller_tracks() -> Vec<lycoris_engine::animation_colour::ColourControllerTrack> {
    use lycoris_engine::animation_colour::*;
    TRACK_NAMES
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let mut name = [0; 16];
            name[..label.len()].copy_from_slice(label);
            ColourControllerTrack {
                name,
                name_hash: label.iter().map(|b| u32::from(*b)).sum(),
                lookup_name: index != 0,
                channels: vec![ControllerChannel {
                    type_id: [1, 3, 7][index],
                    selector: 0,
                    axis: u8::from(index == 2),
                    per_object_flag: 0,
                    parameter_kind: 0,
                    key_count: 1,
                    parameter: Vec::new(),
                }],
            }
        })
        .collect()
}

/// The original fixtures' modelling request plus animation-set slot 3.
pub fn create_with_set(id: u16, variant: u8, set_word: u32) -> Vec<u32> {
    command(
        0x20,
        0x01,
        &[selector(id, variant), 0x0000_0021, 0x0001_0101, set_word],
    )
}

pub fn animate(id: u16, variant: u8, behaviour_word: u32, slot: u8, index: u32) -> Vec<u32> {
    command(
        0x23,
        0x01,
        &[
            selector(id, variant),
            behaviour_word,
            (u32::from(slot) + 1) << 24 | index,
        ],
    )
}

pub fn resolved_clip(length: f32, root_velocity: [f32; 3], had_controller: bool) -> ResolvedClip {
    ResolvedClip {
        clip: ClipFacts {
            length,
            root_position_type: Some(1),
            root_rotation_type: Some(3),
            root_velocity,
            had_controller,
        },
        tracks: TRACKS,
        root_track: Some(0),
        root_rotation_track: None,
        last_key_frame: length,
    }
}

pub fn prepare_pose(pose: &mut ActorPose) -> io::Result<()> {
    pose.prepare(TRACKS)?;
    for (index, name) in TRACK_NAMES.iter().enumerate() {
        pose.set_name(index, name);
    }
    Ok(())
}

/// Complete the shared head/axis lanes after the provider writes its own root.
pub fn finish_pose(pose: &mut ActorPose, frame: f32, blended: bool) -> PoseOutcome {
    if let Some(row) = pose.row_mut(1) {
        row.rotation = Some([0.0, frame / 100.0, 0.0, 1.0]);
        row.visibility = Some(1.0);
    }
    if let Some(row) = pose.row_mut(2) {
        row.position_axis[1] = Some(frame * 2.0);
    }
    PoseOutcome {
        tracks: TRACKS,
        refusals: 0,
        blended: usize::from(blended),
        unbound: 0,
        cuts: 0,
        confirmed_cuts: 0,
        unsupported_channel: None,
    }
}
