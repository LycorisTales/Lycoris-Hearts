use super::*;
#[test]
fn authored_hash_gate_and_native_string_termination_preserve_targets() -> io::Result<()> {
    let mut name = [0; 16];
    name[..4].copy_from_slice(b"mesh");
    let mut particle = [0; 16];
    particle[..4].copy_from_slice(b"part");
    let model = Arc::new(ColourModelLayout {
        nodes: vec![
            ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name,
                name_hash: 429,
                object: ColourObjectId {
                    tree_offset: 0,
                    node: 0,
                },
                destination: ColourDestination::Mesh(ColourObjectId {
                    tree_offset: 0,
                    node: 0,
                }),
            },
            ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name: particle,
                name_hash: 439,
                object: ColourObjectId {
                    tree_offset: 0,
                    node: 1,
                },
                destination: ColourDestination::ParticleEngine(ColourObjectId {
                    tree_offset: 0,
                    node: 1,
                }),
            },
            ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name,
                name_hash: 429,
                object: ColourObjectId {
                    tree_offset: 0,
                    node: 2,
                },
                destination: ColourDestination::Mesh(ColourObjectId {
                    tree_offset: 0,
                    node: 2,
                }),
            },
        ],
    });
    let mut state = ModelColourState::new(model)?;
    name[8] = 99; // StrnCmp stops at the shared NUL, not all16 bytes.
    state.bind_tracks(
        &[
            ColourControllerTrack {
                name: particle,
                name_hash: 0,
                lookup_name: false,
                channels: Vec::new(),
            },
            ColourControllerTrack {
                name,
                name_hash: 999,
                lookup_name: true,
                channels: Vec::new(),
            },
            ColourControllerTrack {
                name,
                name_hash: 0,
                lookup_name: true,
                channels: Vec::new(),
            },
            ColourControllerTrack {
                name: particle,
                name_hash: 439,
                lookup_name: true,
                channels: Vec::new(),
            },
            ColourControllerTrack {
                name,
                name_hash: 429,
                lookup_name: true,
                channels: Vec::new(),
            },
        ],
        false,
    );
    assert_eq!(
        state.main_targets,
        Some(vec![None, None, Some(0), Some(1), Some(2)])
    );
    assert_eq!(state.name_cursor, 2);
    let saved = state.clone();
    state.bind_tracks(
        &[ColourControllerTrack {
            name,
            name_hash: 429,
            lookup_name: true,
            channels: Vec::new(),
        }],
        true,
    );
    assert_eq!(
        state.sub_targets,
        Some(vec![Some(2)]),
        "sub binding inherits the handler cursor"
    );
    assert_eq!(
        state.main_targets, saved.main_targets,
        "a second binding cannot rewrite first controller pointers"
    );
    let mut before = Vec::new();
    saved.fold_digest(&mut |w| before.push(w));
    let mut after = Vec::new();
    state.fold_digest(&mut |w| after.push(w));
    assert_ne!(
        before, after,
        "retained bindings are checkpoint/digest state"
    );
    Ok(())
}
