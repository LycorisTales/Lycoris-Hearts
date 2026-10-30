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
fn palette_value_reaches_every_record_with_that_index_on_the_mesh() -> io::Result<()> {
    let palette = |record_offset, variant| {
        owner(
            TextureModifierValue::Palette {
                parameter_bits: 0f32.to_bits(),
                variant,
            },
            3,
            record_offset,
        )
    };
    let mut other_index = palette(0x60, 0);
    other_index.id = 1;
    let mut state = TextureModifierRuntimeState::from_layout(TextureModifierLayout {
        owners: vec![palette(0x20, 2), other_index, palette(0x40, 3)],
        unresolved_names: vec![],
    })?;
    let mesh = ColourObjectId {
        tree_offset: 16,
        node: 3,
    };
    assert!(state.set_palette_value(mesh, 17, 1.0).unwrap());
    let values: Vec<_> = state
        .palette_values_for_mesh(mesh)
        .map(|row| (row.id, row.value))
        .collect();
    assert_eq!(values, vec![(17, 1.0), (1, 0.0), (17, 1.0)]);
    Ok(())
}
