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
#[test]
fn clone_shared_collision_targets_clear_and_unqualified_recreation_is_atomic() {
    let mut source = owner();
    source.bind_tracks(&[track(b"Same", 0xf0)], true);
    source.sub_flags = Some([0, 0]);
    let mut destination = owner();
    destination.name_cursor = 1;
    destination.clone_controller_from(&source, true).unwrap();
    assert_eq!(destination.sub_targets, Some(vec![None]));
    assert_eq!(destination.name_cursor, 1);
    let before = destination.clone();
    source.sub_flags = Some([0, 1]);
    assert!(destination.clone_controller_from(&source, true).is_err());
    assert_eq!(destination, before);
}
#[test]
fn complement_resolves_independently_but_preserves_application_pointers() {
    let mut state = owner();
    let mut first = track(b"Same", 0);
    first.channels.push(first.channels[0].clone());
    state.bind_tracks(&[first, track(b"Same", 0)], false);
    assert_eq!(state.main_targets, Some(vec![Some(0), Some(0)]));
    state.name_cursor = 1; // another native handler caller changed the shared cursor
    let before = state.main_entries.clone();
    assert_eq!(
        state.complement_targets(false),
        Ok(vec![Some(1), Some(1), Some(1)])
    );
    assert_eq!(state.name_cursor, 1);
    assert_eq!(state.main_entries, before);
    assert_eq!(state.main_targets, Some(vec![Some(0), Some(0)]));
}
#[test]
fn absent_interfaces_and_initial_null_targets_do_not_search() {
    let mut state = owner();
    state.bind_tracks(&[track(b"Missing", 0), track(b"Missing", 0xe0)], false);
    let entries = state.main_entries.as_ref().unwrap();
    assert_eq!(entries[0].interface, ControllerInterface::Absent);
    assert_eq!(entries[1].interface, ControllerInterface::Present);
    assert_eq!(entries[1].target, ControllerTarget::Absent);
    state.name_cursor = 2;
    assert_eq!(state.complement_targets(false), Ok(vec![None, None]));
    assert_eq!(state.name_cursor, 2);
}
#[test]
fn movebox_retargets_only_live_main_interfaces() {
    let mut state = owner();
    state.bind_tracks(&[track(b"MoveBox", 0)], false);
    assert_eq!(
        state.main_entries.as_ref().unwrap()[0].target,
        ControllerTarget::Differential
    );
    state.bind_tracks(&[track(b"MoveBox", 0)], true);
    assert_eq!(
        state.sub_entries.as_ref().unwrap()[0].target,
        ControllerTarget::Node(2)
    );
    assert_eq!(state.complement_targets(false), Ok(vec![Some(2)]));
}
#[test]
fn unqualified_later_entry_refuses_without_partial_cursor_change() {
    let mut state = owner();
    state.bind_tracks(&[track(b"Same", 0), track(b"Same", 0xf0)], false);
    state.name_cursor = 2;
    let before = state.clone();
    assert!(state.complement_targets(false).is_err());
    assert_eq!(state, before);
    let mut modifier = track(b"Same", 0);
    modifier.channels[0].type_id = 70;
    modifier.channels[0].parameter_kind = 2;
    state.bind_tracks(&[modifier], false);
    assert_eq!(
        state.main_entries.as_ref().unwrap()[0].interface,
        ControllerInterface::Unqualified
    );
    assert!(state.complement_targets(false).is_err());
}
