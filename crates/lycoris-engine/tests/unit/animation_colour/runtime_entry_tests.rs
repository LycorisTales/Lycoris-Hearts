use super::*;
fn name(value: &[u8]) -> [u8; 16] {
    let mut out = [0; 16];
    out[..value.len()].copy_from_slice(value);
    out
}
fn owner() -> ModelColourState {
    let nodes = [
        b"Same".as_slice(),
        b"Same".as_slice(),
        b"MoveBox".as_slice(),
    ]
    .iter()
    .enumerate()
    .map(|(i, n)| {
        let name = name(n);
        let object = ColourObjectId {
            tree_offset: 0,
            node: i,
        };
        ColourModelNode {
            source_node_type: 1,
            source_group_shadow_volume: false,
            render_flags: 0,
            name,
            name_hash: native_name_hash(&name),
            object,
            destination: ColourDestination::Mesh(object),
        }
    })
    .collect();
    ModelColourState::new(Arc::new(ColourModelLayout { nodes })).unwrap()
}
fn track(value: &[u8], selector: u8) -> ColourControllerTrack {
    ColourControllerTrack {
        name: name(value),
        name_hash: 0,
        lookup_name: selector < 0xf0,
        channels: vec![ControllerChannel {
            type_id: 37,
            selector,
            axis: 0,
            per_object_flag: 0,
            parameter_kind: 0,
            key_count: 1,
            parameter: Vec::new(),
        }],
    }
}
#[test]
fn clone_rebinds_against_destination_cursor_and_keeps_its_values() {
    let mut source = owner();
    source.bind_tracks(&[track(b"Same", 0)], false);
    source.main_flags = Some([0, 0]);
    let mut destination = owner();
    destination.name_cursor = 1;
    let values = destination.values.clone();
    destination.clone_controller_from(&source, false).unwrap();
    assert_eq!(source.main_targets, Some(vec![Some(0)]));
    assert_eq!(destination.main_targets, Some(vec![Some(1)]));
    assert_eq!(destination.values, values);
    let before = destination.clone();
    source.main_flags = None;
    assert!(destination.clone_controller_from(&source, false).is_err());
    assert_eq!(destination, before);
    source.main_flags = Some([0, 128]);
    destination.clone_controller_from(&source, false).unwrap();
    assert_eq!(destination.main_targets, Some(vec![Some(1)]));
}
