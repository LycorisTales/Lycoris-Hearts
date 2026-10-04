use super::*;
#[test]
fn texture_constructor_accepts_exact_owner_or_native_null_target() -> io::Result<()> {
    use crate::animation_colour::{
        ColourDestination, ColourModelLayout, ColourModelNode, ControllerChannel,
    };
    use crate::animation_texture_modifier::{TextureModifierOwner, TextureModifierValue};
    use std::sync::Arc;
    let mesh = ColourObjectId {
        tree_offset: 12,
        node: 3,
    };
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Same");
    let model = ModelColourState::new(Arc::new(ColourModelLayout {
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
    let texture = TextureModifierLayout {
        owners: vec![TextureModifierOwner {
            mesh,
            segment_offset: 0x100,
            record_offset: 0x40,
            slot: 2,
            id: 0,
            name: [0x1234, 0x5678],
            value: TextureModifierValue::Scroll { counters: [0, 0] },
            scroll_record: None,
        }],
        unresolved_names: Vec::new(),
    };
    let channel = |name_words: [u32; 2]| ControllerChannel {
        type_id: 30,
        selector: 1,
        axis: 0,
        per_object_flag: 0,
        parameter_kind: 2,
        key_count: 1,
        parameter: name_words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };
    let track = ColourControllerTrack {
        name,
        name_hash: 390,
        lookup_name: true,
        channels: vec![channel([0x1234, 0x5678])],
    };
    let matched = prepare_native_modifier_row(
        &model,
        &[track.clone()],
        &ModifierModelLayout::default(),
        &texture,
        &CollisionControllerLayout::default(),
        false,
    )
    .unwrap();
    assert_eq!(
        matched.controller.entries[0].interface,
        ControllerInterface::Present
    );
    assert_eq!(
        matched.controller.entries[0].target,
        ControllerTarget::Node(0)
    );
    let mut absent = track;
    absent.channels[0] = channel([0x1234, 0x5679]);
    let null = prepare_native_modifier_row(
        &model,
        &[absent],
        &ModifierModelLayout::default(),
        &texture,
        &CollisionControllerLayout::default(),
        false,
    )
    .unwrap();
    assert_eq!(
        null.controller.entries[0].interface,
        ControllerInterface::Present
    );
    assert!(null.modifiers.is_empty());
    Ok(())
}

#[test]
fn collision_constructor_preserves_rta_volume_and_field_identity() -> io::Result<()> {
    use crate::animation_colour::{ColourModelLayout, ControllerChannel};
    use crate::animation_precreate::collision::CollisionNode;
    use std::sync::Arc;
    let model = ModelColourState::new(Arc::new(ColourModelLayout { nodes: vec![] }))?;
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"Body");
    let track = ColourControllerTrack {
        name,
        name_hash: 0,
        lookup_name: false,
        channels: vec![ControllerChannel {
            type_id: 1,
            selector: 0xf2,
            axis: 0,
            per_object_flag: 0,
            parameter_kind: 0,
            key_count: 1,
            parameter: 1i32.to_le_bytes().to_vec(),
        }],
    };
    let layout = CollisionControllerLayout {
        handler_present: true,
        nodes: vec![CollisionNode {
            name,
            volume_index: 2,
            ..CollisionNode::default()
        }],
        volume_count: 4,
        volume_words: vec![[0; 8]; 4],
    };
    let qualified = prepare_native_modifier_row(
        &model,
        &[track.clone()],
        &ModifierModelLayout::default(),
        &TextureModifierLayout::default(),
        &layout,
        false,
    )
    .unwrap();
    assert_eq!(
        qualified.controller.entries[0].target,
        ControllerTarget::Collision {
            node: 0,
            volume: 3,
            field_offset: 8
        }
    );
    let absent = prepare_native_modifier_row(
        &model,
        &[track.clone()],
        &ModifierModelLayout::default(),
        &TextureModifierLayout::default(),
        &CollisionControllerLayout::default(),
        false,
    )
    .unwrap();
    assert_eq!(
        absent.controller.entries[0].target,
        ControllerTarget::Absent
    );
    let mut missing = track;
    missing.name[0] = b'N';
    assert!(
        prepare_native_modifier_row(
            &model,
            &[missing],
            &ModifierModelLayout::default(),
            &TextureModifierLayout::default(),
            &layout,
            false
        )
        .is_err(),
        "F2 must not offset a null SearchName result"
    );
    Ok(())
}

#[test]
fn runtime_modifier_value_and_binding_survive_clone_digest() -> io::Result<()> {
    let mesh = ColourObjectId {
        tree_offset: 8,
        node: 2,
    };
    let modifier = ColourObjectId {
        tree_offset: 8,
        node: 3,
    };
    let owner = ModifierOwner {
        mesh,
        modifier,
        value: ModifierValue::Rgba {
            initial: [1.0f32.to_bits(); 4],
        },
    };
    let layout = ModifierModelLayout {
        owners: vec![owner],
    };
    let binding = ModifierEntryBinding {
        track: 1,
        channel: 2,
        owner,
    };
    let mut state = ModifierRuntimeState::from_layout(&layout)?;
    let before = state.clone();
    state.main_bindings.push(binding);
    state
        .apply_rgba_lanes(&binding, [Some(0.25), None, None, Some(0.75)])
        .map_err(io::Error::other)?;
    assert_eq!(
        state.stamp_for_entry(&binding, 68, 0),
        Ok(ModifierEntryStamp::Vector([0.25, 1.0, 1.0]))
    );
    assert_eq!(
        state.stamp_for_entry(&binding, 73, 0),
        Ok(ModifierEntryStamp::Scalar(0.75))
    );
    let digest = |state: &ModifierRuntimeState| {
        let mut words = Vec::new();
        state.fold_digest(&mut |word| words.push(word));
        words
    };
    assert_ne!(digest(&before), digest(&state));
    let restored = state.clone();
    assert_eq!(restored, state);
    assert_eq!(digest(&restored), digest(&state));
    assert!(state.retained_bytes() > before.retained_bytes());
    Ok(())
}
#[test]
fn morph_id_and_clamp_are_exact_owner_fields() -> io::Result<()> {
    let mesh = ColourObjectId {
        tree_offset: 16,
        node: 4,
    };
    let owner = ModifierOwner {
        mesh,
        modifier: ColourObjectId {
            tree_offset: 16,
            node: 5,
        },
        value: ModifierValue::Morph {
            id: 12,
            initial: 0.0f32.to_bits(),
            low: (-0.5f32).to_bits(),
            high: 0.8f32.to_bits(),
        },
    };
    let layout = ModifierModelLayout {
        owners: vec![owner],
    };
    assert_eq!(layout.resolve(mesh, 62, &12u32.to_le_bytes()), Some(owner));
    assert_eq!(layout.resolve(mesh, 62, &13u32.to_le_bytes()), None);
    let binding = ModifierEntryBinding {
        track: 0,
        channel: 0,
        owner,
    };
    let mut state = ModifierRuntimeState::from_layout(&layout)?;
    state.apply_morph(&binding, 1.0).map_err(io::Error::other)?;
    assert_eq!(
        state.stamp_for_entry(&binding, 62, 0),
        Ok(ModifierEntryStamp::Scalar(0.8))
    );
    Ok(())
}
