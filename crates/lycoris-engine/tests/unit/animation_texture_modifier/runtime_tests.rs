use super::*;
use crate::animation_driver::{ModifierWrite, ModifierWriteValue};
fn owner(value: TextureModifierValue, node: usize, record_offset: usize) -> TextureModifierOwner {
    TextureModifierOwner {
        mesh: ColourObjectId {
            tree_offset: 16,
            node,
        },
        segment_offset: 128,
        record_offset,
        slot: 2,
        id: 17,
        name: [3, 4],
        value,
        scroll_record: None,
    }
}
#[test]
fn distinct_live_fields_are_frozen_and_checkpointed_by_exact_owner() -> io::Result<()> {
    let scroll = owner(TextureModifierValue::Scroll { counters: [0, 0] }, 2, 0x20);
    let order = owner(TextureModifierValue::Order { frame: 0 }, 2, 0x30);
    let palette = owner(
        TextureModifierValue::Palette {
            parameter_bits: 0.25f32.to_bits(),
            variant: -2,
        },
        3,
        0x40,
    );
    let mut state = TextureModifierRuntimeState::from_layout(TextureModifierLayout {
        owners: vec![scroll, order, palette],
        unresolved_names: vec![],
    })?;
    state.main_bindings = vec![
        TextureModifierEntryBinding {
            track: 0,
            channel: 0,
            axis: 1,
            owner: scroll,
        },
        TextureModifierEntryBinding {
            track: 0,
            channel: 1,
            axis: 0,
            owner: order,
        },
        TextureModifierEntryBinding {
            track: 1,
            channel: 0,
            axis: 0,
            owner: palette,
        },
    ];
    let saved = state.clone();
    let sample = |track, channel, type_id, value| ModifierWrite {
        track,
        channel,
        type_id,
        value: ModifierWriteValue::Scalar(value),
    };
    state
        .apply_write(sample(0, 0, 30, -2.6), false)
        .map_err(io::Error::other)?;
    state
        .apply_write(sample(0, 1, 33, 4.7), false)
        .map_err(io::Error::other)?;
    state
        .apply_write(sample(1, 0, 76, 50.0), false)
        .map_err(io::Error::other)?;
    assert_eq!(state.stamp(&state.main_bindings[0], 30), Ok(-3.0));
    assert_eq!(state.stamp(&state.main_bindings[1], 33), Ok(5.0));
    state
        .apply_write(sample(0, 1, 34, -4.6), false)
        .map_err(io::Error::other)?;
    assert_eq!(state.stamp(&state.main_bindings[1], 34), Ok(-5.0));
    state
        .apply_write(sample(0, 1, 35, 6.2), false)
        .map_err(io::Error::other)?;
    assert_eq!(state.stamp(&state.main_bindings[1], 35), Ok(6.0));
    state
        .apply_write(sample(0, 1, 36, 7.9), false)
        .map_err(io::Error::other)?;
    assert_eq!(state.stamp(&state.main_bindings[1], 36), Ok(7.0));
    assert_eq!(state.stamp(&state.main_bindings[2], 76), Ok(0.5));
    assert_eq!(saved.stamp(&saved.main_bindings[0], 30), Ok(0.0));
    assert_eq!(saved.stamp(&saved.main_bindings[2], 76), Ok(0.25));
    let mut a = Vec::new();
    let mut b = Vec::new();
    state.fold_digest(&mut |word| a.push(word));
    saved.fold_digest(&mut |word| b.push(word));
    assert_ne!(a, b);
    let live: Vec<_> = state.texture_values_for_mesh(scroll.mesh).collect();
    assert_eq!(live.len(), 2);
    assert_eq!(
        (
            live[0].segment_offset,
            live[0].record_offset,
            live[0].slot,
            live[0].id
        ),
        (128, 0x20, 2, 17)
    );
    assert_eq!(
        live[0].initial,
        TextureModifierValue::Scroll { counters: [0, 0] }
    );
    assert_eq!(
        live[0].value,
        TextureModifierValue::Scroll { counters: [0, -3] }
    );
    assert_eq!(live[1].initial, TextureModifierValue::Order { frame: 0 });
    assert_eq!(live[1].value, TextureModifierValue::Order { frame: 7 });
    assert!(state.retained_bytes() > 0);
    Ok(())
}
#[test]
fn named_palette_write_selects_first_matching_kind_and_id_per_mesh() -> io::Result<()> {
    let first = owner(
        TextureModifierValue::Palette {
            parameter_bits: 0.25f32.to_bits(),
            variant: 1,
        },
        2,
        0x10,
    );
    let second = TextureModifierOwner {
        record_offset: 0x20,
        ..first
    };
    let other_mesh = TextureModifierOwner {
        mesh: ColourObjectId {
            tree_offset: 16,
            node: 3,
        },
        record_offset: 0x30,
        ..first
    };
    let mut state = TextureModifierRuntimeState::from_layout(TextureModifierLayout {
        owners: vec![first, second, other_mesh],
        unresolved_names: Vec::new(),
    })?;
    assert_eq!(
        state.set_palette_value(first.mesh, first.id, 0.75),
        Ok(true)
    );
    let values: Vec<_> = state.palette_values_for_mesh(first.mesh).collect();
    assert_eq!(
        values
            .iter()
            .map(|value| (
                value.record_offset,
                value.slot,
                value.id,
                value.variant,
                value.value
            ))
            .collect::<Vec<_>>(),
        vec![(0x10, 2, 17, 1, 0.75), (0x20, 2, 17, 1, 0.25)]
    );
    assert_eq!(
        state
            .palette_values_for_mesh(other_mesh.mesh)
            .map(|value| value.value)
            .collect::<Vec<_>>(),
        vec![0.25]
    );
    assert_eq!(state.set_palette_value(first.mesh, 999, 0.5), Ok(false));
    Ok(())
}
#[test]
fn camera_set_tag_updates_only_the_exact_retained_scroll_record() -> io::Result<()> {
    let record = texture_order::ScrollRecord {
        index: 0,
        offset: 0x20,
        slot: 2,
        window: [0, 0, 1024, 1024],
        far: [0, 0],
        mode: 2,
        id: 17,
        rate_bits: 10.0f32.to_bits(),
    };
    let first = TextureModifierOwner {
        scroll_record: Some(record),
        ..owner(TextureModifierValue::Scroll { counters: [0, 0] }, 2, 0x20)
    };
    let second = TextureModifierOwner {
        record_offset: 0x50,
        ..first
    };
    let mut state = TextureModifierRuntimeState::from_layout(TextureModifierLayout {
        owners: vec![first, second],
        unresolved_names: Vec::new(),
    })?;
    let before = state.clone();
    let axis = [0.0, 1.0, 0.0];
    let to_camera = [0.0, 0.0, 1.0];
    let expected = texture_order::camera_scroll_counters(&record, axis, to_camera)?;
    assert_ne!(expected, [0, 0]);
    assert!(state.apply_camera_scroll(first.mesh, 128, 0x20, axis, to_camera)?);
    let live: Vec<_> = state.texture_values_for_mesh(first.mesh).collect();
    assert_eq!(
        live[0].value,
        TextureModifierValue::Scroll { counters: expected }
    );
    assert_eq!(live[0].scroll_record, Some(record));
    assert_eq!(
        live[1].value,
        TextureModifierValue::Scroll { counters: [0, 0] }
    );
    assert!(!state.apply_camera_scroll(first.mesh, 128, 0x60, axis, to_camera)?);
    assert!(
        state
            .apply_camera_scroll(first.mesh, 128, 0x20, [0.0; 3], to_camera)
            .is_err()
    );
    assert_eq!(
        live[0].value,
        TextureModifierValue::Scroll { counters: expected }
    );
    assert_eq!(
        before
            .texture_values_for_mesh(first.mesh)
            .next()
            .unwrap()
            .value,
        TextureModifierValue::Scroll { counters: [0, 0] }
    );
    let mut before_digest = Vec::new();
    let mut after_digest = Vec::new();
    before.fold_digest(&mut |word| before_digest.push(word));
    state.fold_digest(&mut |word| after_digest.push(word));
    assert_ne!(before_digest, after_digest);
    Ok(())
}
#[test]
fn unresolved_names_refuse_and_first_duplicate_wins() {
    let scroll = owner(TextureModifierValue::Scroll { counters: [0, 0] }, 2, 0x20);
    let mut layout = TextureModifierLayout {
        owners: vec![scroll],
        unresolved_names: vec![],
    };
    let mut parameter = [0u8; 8];
    parameter[..4].copy_from_slice(&3u32.to_le_bytes());
    parameter[4..].copy_from_slice(&4u32.to_le_bytes());
    layout.unresolved_names.push((scroll.mesh, 9));
    assert_eq!(
        layout.resolve_checked(scroll.mesh, 30, &parameter),
        Err("selected-model relocated texture name unresolved")
    );
    layout.unresolved_names.clear();
    layout.owners.push(TextureModifierOwner {
        record_offset: 0x50,
        ..scroll
    });
    assert_eq!(
        layout.resolve_checked(scroll.mesh, 30, &parameter),
        Ok(Some(scroll))
    );
}
