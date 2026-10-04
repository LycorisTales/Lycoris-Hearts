use super::*;

fn node(index: usize, label: &[u8], particle: bool) -> ColourModelNode {
    let mut name = [0; TRACK_NAME_BYTES];
    name[..label.len()].copy_from_slice(label);
    let object = ColourObjectId {
        tree_offset: 0,
        node: index,
    };
    ColourModelNode {
        source_node_type: 1,
        source_group_shadow_volume: false,
        render_flags: 0,
        name_hash: native_name_hash(&name),
        name,
        object,
        destination: if particle {
            ColourDestination::ParticleEngine(object)
        } else {
            ColourDestination::Mesh(object)
        },
    }
}

#[test]
fn clone_uses_first_source_pointer_and_first_destination_name() -> io::Result<()> {
    let nodes = vec![
        node(0, b"join", true),
        node(1, b"host", true),
        node(2, b"duplicate", false),
        node(3, b"duplicate", false),
    ];
    let mut state = ModelColourState::new(Arc::new(ColourModelLayout { nodes }))?;
    state.particle_targets = Some(vec![Some(1), Some(1), None, None]);

    assert_eq!(
        state.clone_auto_rate_node_mapping(&[(1, 3), (3, 3)]),
        Ok(vec![(1, 1), (3, 2)])
    );
    state.particle_targets = Some(vec![None, Some(1), None, None]);
    assert_eq!(
        state.clone_auto_rate_node_mapping(&[(1, 3), (3, 3)]),
        Ok(vec![(1, 1), (3, 2)])
    );
    state.particle_targets = Some(vec![None, None, None, None]);
    assert_eq!(
        state.clone_auto_rate_node_mapping(&[(1, 3), (3, 3)]),
        Ok(vec![(3, 2)])
    );
    Ok(())
}

#[test]
fn clone_name_collision_with_unqualified_destination_stops() -> io::Result<()> {
    let mut nodes = vec![node(0, b"duplicate", false), node(1, b"duplicate", false)];
    nodes[0].destination = ColourDestination::Unqualified {
        category: 0,
        node_type: 3,
    };
    let state = ModelColourState::new(Arc::new(ColourModelLayout { nodes }))?;

    assert_eq!(
        state.clone_auto_rate_node_mapping(&[(1, 3)]),
        Err("AutoRate clone renderer name resolves a different object class")
    );
    Ok(())
}
