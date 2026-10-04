use super::*;
use crate::animation_shadow::ShadowClass;

fn layout() -> Arc<ColourModelLayout> {
    Arc::new(ColourModelLayout {
        nodes: [(1, 0), (1, 0x80), (1, 0x4000), (8, 0x4080), (10, 0)]
            .into_iter()
            .enumerate()
            .map(|(index, (kind, flags))| {
                let object = ColourObjectId {
                    tree_offset: 16,
                    node: index,
                };
                ColourModelNode {
                    source_node_type: kind,
                    source_group_shadow_volume: false,
                    render_flags: flags,
                    name_hash: 0,
                    name: [0; 16],
                    object,
                    destination: if kind == 10 {
                        ColourDestination::ParticleEngine(object)
                    } else {
                        ColourDestination::Mesh(object)
                    },
                }
            })
            .collect(),
    })
}

#[test]
fn retail_constructor_and_attachment_preserve_class_specific_bits() -> io::Result<()> {
    assert_eq!(renderer_constructor_flags(false), 0x09);
    assert_eq!(renderer_constructor_flags(true), 0x0b);
    let mut state = ModelColourState::new(layout())?;
    state.initialize_renderer_constructors(RendererConstructors {
        flags_59d: 0x09,
        force_shadow_volume: false,
    });
    state.set_persistence_all(false);
    assert_eq!(
        state.persistence_flags,
        vec![Some(0x0b), Some(0x09), Some(0x09), Some(0x0b), None]
    );
    state.persistence_flags[0] = Some(0xab);
    state.set_persistence_all(true);
    assert_eq!(
        state.persistence_flags,
        vec![Some(0xa9), Some(0x09), Some(0x09), Some(0x09), None]
    );
    state.set_persistence_all(false);
    assert_eq!(state.persistence_flags[0], Some(0xab));
    assert_eq!(
        persistence_flags_for_class(0xb, true, ShadowClass::Volume),
        0xb
    );
    Ok(())
}

#[test]
fn retail_force_volume_and_clone_keep_admitted_flags() -> io::Result<()> {
    let mut source = ModelColourState::new(layout())?;
    source.initialize_renderer_constructors(RendererConstructors {
        flags_59d: 0x0b,
        force_shadow_volume: true,
    });
    source.set_persistence_all(true);
    assert_eq!(
        source.persistence_flags,
        vec![Some(0x09), Some(0x0b), Some(0x0b), Some(0x09), None]
    );
    let clone = source.clone();
    source.set_persistence_all(false);
    assert_eq!(clone.persistence_flags[0], Some(0x09));
    assert!(clone.force_shadow_volume);
    let mut original_digest = Vec::new();
    let mut clone_digest = Vec::new();
    source.fold_digest(&mut |word| original_digest.push(word));
    clone.fold_digest(&mut |word| clone_digest.push(word));
    assert_ne!(original_digest, clone_digest);
    Ok(())
}

#[test]
fn retail_group_command_reads_full_word_before_each_source_node() -> io::Result<()> {
    let mut payload = Vec::new();
    for word in [2u32, 1, 1, 11, 0x100] {
        payload.extend_from_slice(&word.to_le_bytes());
    }
    for (index, toggle) in [None, Some(0u32)].into_iter().enumerate() {
        if let Some(toggle) = toggle {
            payload.extend_from_slice(&11u32.to_le_bytes());
            payload.extend_from_slice(&toggle.to_le_bytes());
        }
        payload.extend_from_slice(&3u32.to_le_bytes());
        let mut node = [0u8; 0x90];
        node[..2].copy_from_slice(&0x90u16.to_le_bytes());
        node[4..8].copy_from_slice(&(-1i32).to_le_bytes());
        node[15] = if index == 0 { 1 } else { 8 };
        payload.extend_from_slice(&node);
    }
    payload.extend_from_slice(&1u32.to_le_bytes());
    let mut package = b"FSS\0".to_vec();
    package.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    package.extend_from_slice(&[0; 8]);
    package.extend_from_slice(&payload);
    let model = ColourModelLayout::from_package(&package)?;
    assert_eq!(model.nodes[0].source_node_type, 1);
    assert_eq!(model.nodes[1].source_node_type, 8);
    assert!(model.nodes[0].source_group_shadow_volume);
    assert!(!model.nodes[1].source_group_shadow_volume);
    assert!(ColourModelLayout::from_package(&package[..package.len() - 1]).is_err());
    Ok(())
}
