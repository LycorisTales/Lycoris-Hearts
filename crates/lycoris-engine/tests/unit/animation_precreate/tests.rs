use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    world::{PlaybackPolicy, World},
};
fn bytes() -> Arc<[u8]> {
    // Five members => three controller rows: two aliased nonnull entries
    // and a missing last even member. Odd script members are not controllers.
    let mut b = b"Kods".to_vec();
    b.extend_from_slice(&5u32.to_le_bytes());
    for word in [0u32, u32::MAX, 0, u32::MAX, u32::MAX] {
        b.extend_from_slice(&word.to_le_bytes());
    }
    b.extend_from_slice(b"FAS\0");
    b.into()
}
/// A cached sub's stop frees its own row (StopSubAnimation 28DB90). Mode
/// 2 -> 1 keeps it deleted (DeleteControllers returns on the zeroed +0x40),
/// and mode 1 -> 2 builds every other row and leaves it deleted.
#[test]
fn a_row_a_cached_sub_freed_stays_deleted_through_mode_changes() -> io::Result<()> {
    let mut table = PrecreatedSourceTable::new(bytes())?;
    table.prepare_mode2(|_, _, _| Ok(true))?;
    table.delete_cached_sub(0)?;
    table.downgrade_to_mode1()?;
    assert_eq!(table.mode(), 1);
    assert_eq!(table.row_state(0), Some(PrecreatedRowState::Deleted));
    assert_eq!(table.row_state(1), Some(PrecreatedRowState::Bare));
    let mut built = Vec::new();
    table.prepare_mode2_native(|index, _, _| {
        built.push(index);
        Ok(None)
    })?;
    assert_eq!(built, [1]);
    assert_eq!(table.mode(), 2);
    assert_eq!(table.row_state(0), Some(PrecreatedRowState::Deleted));
    assert_eq!(table.row_state(1), Some(PrecreatedRowState::Missing));
    Ok(())
}

#[test]
fn model_invalidation_clears_modifier_layout_values_and_bindings_then_restores() -> io::Result<()> {
    use crate::animation_colour::{
        ColourControllerTrack, ColourDestination, ColourModelLayout, ColourModelNode,
        ColourObjectId, ControllerChannel, ModelColourState,
    };
    use crate::animation_precreate::collision::{
        CollisionControllerLayout, CollisionNode, CollisionRuntimeState, CollisionWrite,
        CollisionWriteValue,
    };
    use crate::animation_precreate::modifiers::{
        ModifierModelLayout, ModifierOwner, ModifierRuntimeState, ModifierValue,
    };
    use crate::animation_texture_modifier::{
        TextureModifierLayout, TextureModifierOwner, TextureModifierRuntimeState,
        TextureModifierValue,
    };
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(1141, 0, None, 0)? else {
        unreachable!()
    };
    let mesh = ColourObjectId {
        tree_offset: 12,
        node: 3,
    };
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Same");
    let mut colours = ModelColourState::new(Arc::new(ColourModelLayout {
        nodes: vec![ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name,
            name_hash: 390,
            object: mesh,
            destination: ColourDestination::Mesh(mesh),
        }],
    }))?;
    let channel = |type_id, parameter: Vec<u8>| ControllerChannel {
        type_id,
        selector: 1,
        axis: 0,
        per_object_flag: 0,
        parameter_kind: 2,
        key_count: 1,
        parameter,
    };
    let texture_name = [0x1234u32, 0x5678u32];
    colours.bind_tracks(
        &[ColourControllerTrack {
            name,
            name_hash: 390,
            lookup_name: true,
            channels: vec![
                channel(62, 12u32.to_le_bytes().to_vec()),
                channel(
                    30,
                    texture_name
                        .into_iter()
                        .flat_map(u32::to_le_bytes)
                        .collect(),
                ),
                ControllerChannel {
                    type_id: 331,
                    selector: 0xf3,
                    axis: 0,
                    per_object_flag: 0,
                    parameter_kind: 0,
                    key_count: 1,
                    parameter: 0i32.to_le_bytes().to_vec(),
                },
            ],
        }],
        false,
    );
    colours.main_entries.as_mut().unwrap()[2].target =
        crate::animation_colour::ControllerTarget::Collision {
            node: 0,
            volume: 0,
            field_offset: 28,
        };
    let modifier_layout = ModifierModelLayout {
        owners: vec![ModifierOwner {
            mesh,
            modifier: ColourObjectId {
                tree_offset: 12,
                node: 4,
            },
            value: ModifierValue::Morph {
                id: 12,
                initial: 0.5f32.to_bits(),
                low: 0.0f32.to_bits(),
                high: 1.0f32.to_bits(),
            },
        }],
    };
    let texture_layout = TextureModifierLayout {
        owners: vec![TextureModifierOwner {
            mesh,
            segment_offset: 0x100,
            record_offset: 0x40,
            slot: 2,
            id: 0,
            name: texture_name,
            value: TextureModifierValue::Scroll { counters: [3, 7] },
            scroll_record: None,
        }],
        unresolved_names: Vec::new(),
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.animation.modifiers = ModifierRuntimeState::from_layout(&modifier_layout)?;
    actor.animation.texture_modifiers = TextureModifierRuntimeState::from_layout(texture_layout)?;
    actor.animation.collision_fields =
        CollisionRuntimeState::from_layout(CollisionControllerLayout {
            handler_present: true,
            nodes: vec![CollisionNode {
                name,
                volume_index: 0,
                ..CollisionNode::default()
            }],
            volume_count: 1,
            volume_words: vec![[0, 0, 0, 0, 0, 0, 0, 400.0f32.to_bits()]],
        })?;
    actor
        .animation
        .modifiers
        .bind_current(&colours, false)
        .map_err(io::Error::other)?;
    actor
        .animation
        .texture_modifiers
        .bind_current(&colours, false)
        .map_err(io::Error::other)?;
    actor
        .animation
        .collision_fields
        .bind_current(&colours, false)
        .map_err(io::Error::other)?;
    actor
        .animation
        .collision_fields
        .apply_write(
            CollisionWrite {
                track: 0,
                channel: 2,
                value: CollisionWriteValue::Scalar(2.5),
            },
            false,
        )
        .map_err(io::Error::other)?;
    assert_eq!(
        actor.animation.collision_fields.volumes()[0][7],
        2.5f32.to_bits()
    );
    assert_eq!(actor.animation.collision_fields.bindings(false).len(), 1);
    assert_eq!(actor.animation.modifiers.bindings(false).len(), 1);
    assert_eq!(actor.animation.texture_modifiers.bindings(false).len(), 1);
    actor.animation.colours = Some(colours);
    let saved = WorldState::capture(&world);
    let before = world.seeded_digest("modifier-invalidate".into());
    world.actors.get_mut(id).unwrap().invalidate_model_facts();
    let actor = world.actors.get(id).unwrap();
    assert!(actor.animation.colours.is_none());
    assert!(!actor.animation.modifiers.installed());
    assert!(!actor.animation.texture_modifiers.installed());
    assert!(!actor.animation.collision_fields.installed());
    assert!(actor.animation.collision_fields.bindings(false).is_empty());
    assert!(actor.animation.modifiers.bindings(false).is_empty());
    assert!(actor.animation.texture_modifiers.bindings(false).is_empty());
    assert_ne!(world.seeded_digest("modifier-invalidate".into()), before);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("modifier-invalidate".into()), before);
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.animation.modifiers.bindings(false).len(), 1);
    assert_eq!(actor.animation.texture_modifiers.bindings(false).len(), 1);
    assert_eq!(actor.animation.collision_fields.bindings(false).len(), 1);
    assert_eq!(
        actor.animation.collision_fields.volumes()[0][7],
        2.5f32.to_bits()
    );
    Ok(())
}

#[test]
fn slot_table_is_checkpointed_hashed_budgeted_and_detached() -> io::Result<()> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        unreachable!()
    };
    let baseline = world.seeded_digest("table".into());
    let before = world.actors.get(id).unwrap().animation.retained_bytes();
    let table = PrecreatedSourceTable::new(bytes())?;
    let size = table.retained_bytes();
    let source = table.source().clone();
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .precreated_sources[3] = Some(table);
    assert_eq!(
        world.actors.get(id).unwrap().animation.retained_bytes(),
        before + size
    );
    let digest = world.seeded_digest("table".into());
    assert_ne!(digest, baseline);
    let saved = WorldState::capture(&world);
    let mut changed = source.to_vec();
    *changed.last_mut().unwrap() = 1;
    world
        .actors
        .get_mut(id)
        .unwrap()
        .animation
        .precreated_sources[3] = Some(PrecreatedSourceTable::new(changed.into())?);
    assert_ne!(
        world.seeded_digest("table".into()),
        digest,
        "retained bytes participate in state identity"
    );
    saved.restore(&mut world)?;
    world
        .animation
        .stop_animation_slots(&mut world.actors, id, 1 << 2);
    assert_eq!(
        world.seeded_digest("table".into()),
        digest,
        "unselected slot survives"
    );
    world
        .animation
        .stop_animation_slots(&mut world.actors, id, 1 << 3);
    assert_eq!(world.seeded_digest("table".into()), baseline);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("table".into()), digest);
    let restored = world.actors.get(id).unwrap().animation.precreated_sources[3]
        .as_ref()
        .unwrap();
    assert!(Arc::ptr_eq(restored.source(), &source));
    world.actors.get_mut(id).unwrap().data_attached = true;
    let crate::actors::CloneOutcome::Created(clone) = world.actors.create_clone(id, 0, 100, 0)?
    else {
        unreachable!()
    };
    assert!(
        world
            .actors
            .get(clone)
            .unwrap()
            .animation
            .precreated_sources
            .iter()
            .all(Option::is_none)
    );
    Ok(())
}
