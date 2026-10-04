use super::*;
use crate::{
    animation_colour::{
        ColourDestination, ColourModelLayout, ColourModelNode, ColourObjectId, ControllerChannel,
    },
    animation_precreate::modifiers::ModifierModelLayout,
};
use std::sync::Arc;

#[test]
fn null_modifier_rgb_skips_but_morph_scalar_stamps_zero() -> io::Result<()> {
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"mesh");
    let object = ColourObjectId {
        tree_offset: 0,
        node: 0,
    };
    let mut model = crate::animation_colour::ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name,
            name_hash: 429,
            object,
            destination: ColourDestination::Mesh(object),
        }],
    }))?;
    let channel = |type_id| ControllerChannel {
        type_id,
        selector: 0,
        axis: 0,
        per_object_flag: 0,
        parameter_kind: 0,
        key_count: 1,
        parameter: Vec::new(),
    };
    model.bind_tracks(
        &[ColourControllerTrack {
            name,
            name_hash: 0,
            lookup_name: true,
            channels: vec![channel(68), channel(71), channel(62), channel(73)],
        }],
        false,
    );
    let mut snapshot = PoseSnapshot::default();
    snapshot.prepare_nodes(
        &[name],
        &[crate::dynamics::NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: crate::dynamics::IDENTITY,
            runtime_root: false,
        }],
    )?;
    snapshot.set_capture_bindings(&model, &[Some(0); 4])?;
    let state = ModifierRuntimeState::from_layout(&ModifierModelLayout { owners: Vec::new() })?;
    AnimationDriver::freeze_modifier_stamps(&state, &model, &mut snapshot, false)?;
    assert_eq!(
        snapshot.capture_bindings().unwrap()[0],
        [None, None, Some(0), Some(0)]
    );
    assert_eq!(
        snapshot.capture_stamps().unwrap()[0],
        [
            None,
            None,
            Some(super::super::CapturedEntryStamp::Scalar(0.0)),
            None
        ]
    );
    Ok(())
}
