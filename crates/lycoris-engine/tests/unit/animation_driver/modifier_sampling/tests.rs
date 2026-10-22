use super::*;
use crate::{
    actors::CreateOutcome,
    animation_colour::{
        ColourControllerTrack, ColourDestination, ColourModelLayout, ColourModelNode,
        ColourObjectId, ControllerChannel, ModelColourState,
    },
    world::{PlaybackPolicy, World},
};
use lycoris_core::GameBuild;
use std::sync::Arc;

#[test]
fn normal_morph_uses_one_cached_name_cursor_and_installs_live_owner() -> io::Result<()> {
    use crate::animation_colour::{ControllerInterface, ControllerTarget};
    use crate::animation_precreate::modifiers::{
        ModifierModelLayout, ModifierOwner, ModifierValue,
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = crate::placement::character_file(1141, GameBuild::Usa);
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, file, 0)? else {
        unreachable!()
    };
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Same");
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
    let mut model = ModelColourState::new(Arc::new(ColourModelLayout { nodes }))?;
    model.name_cursor = 1;
    let owner = ModifierOwner {
        mesh: ColourObjectId {
            tree_offset: 0,
            node: 1,
        },
        modifier: ColourObjectId {
            tree_offset: 0,
            node: 2,
        },
        value: ModifierValue::Morph {
            id: 9,
            initial: 0.25f32.to_bits(),
            low: 0.0f32.to_bits(),
            high: 1.0f32.to_bits(),
        },
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.colours = Some(model);
    actor.animation.modifiers = ModifierRuntimeState::from_layout(&ModifierModelLayout {
        owners: vec![owner],
    })?;
    let tracks = [ColourControllerTrack {
        name,
        name_hash: 390,
        lookup_name: true,
        channels: vec![ControllerChannel {
            type_id: 62,
            selector: 1,
            axis: 0,
            per_object_flag: 0,
            parameter_kind: 2,
            key_count: 1,
            parameter: 9u32.to_le_bytes().to_vec(),
        }],
    }];
    AnimationDriver::bind_normal_controller(&mut world.actors, id, &tracks, Some([1, 0]), false)?;
    let actor = world.actors.get(id).unwrap();
    let colours = actor.animation.colours.as_ref().unwrap();
    assert_eq!(colours.name_cursor, 1);
    assert_eq!(colours.main_targets.as_deref(), Some([Some(1)].as_slice()));
    let entries = colours.main_entries.as_ref().unwrap();
    assert_eq!(entries[0].interface, ControllerInterface::Present);
    assert_eq!(entries[0].target, ControllerTarget::Node(1));
    assert_eq!(actor.animation.modifiers.bindings(false).len(), 1);
    assert_eq!(actor.animation.modifiers.bindings(false)[0].owner, owner);
    Ok(())
}
