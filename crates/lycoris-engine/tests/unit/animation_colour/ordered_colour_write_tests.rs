use super::*;

fn owner(second_is_particle: bool) -> ModelColourState {
    let name = {
        let mut name = [0; TRACK_NAME_BYTES];
        name[..4].copy_from_slice(b"mesh");
        name
    };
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
                name_hash: 429,
                name,
                object,
                destination: if node == 1 && second_is_particle {
                    ColourDestination::ParticleEngine(object)
                } else {
                    ColourDestination::Mesh(object)
                },
            }
        })
        .collect();
    let mut state = ModelColourState::new(Arc::new(ColourModelLayout { nodes })).unwrap();
    let channels = [37, 42, 39]
        .into_iter()
        .map(|type_id| ControllerChannel {
            type_id,
            selector: 0,
            axis: 0,
            per_object_flag: 0,
            parameter_kind: 0,
            key_count: 1,
            parameter: Vec::new(),
        })
        .collect();
    state.bind_tracks(
        &[ColourControllerTrack {
            name,
            name_hash: 429,
            lookup_name: true,
            channels,
        }],
        false,
    );
    state
}
fn writes() -> [ColourWrite; 3] {
    [
        ColourWrite {
            track: 0,
            channel: 0,
            value: [0.2, 0.3, 0.4, 1.0],
            lanes: 7,
        },
        ColourWrite {
            track: 0,
            channel: 1,
            value: [1.0, 1.0, 1.0, 0.5],
            lanes: 8,
        },
        ColourWrite {
            track: 0,
            channel: 2,
            value: [0.7, 0.8, 0.9, 1.0],
            lanes: 7,
        },
    ]
}
#[test]
fn per_entry_targets_and_channel_order_survive_checkpoint() {
    let mut state = owner(true);
    state.particle_targets = Some(vec![None, Some(1)]);
    let entries = state.main_entries.as_mut().unwrap();
    entries[1].target = ControllerTarget::Node(1);
    state.apply_writes(&writes(), false).unwrap();
    assert_eq!(state.values.renderers()[0].value, [0.7, 0.8, 0.9, 1.0]);
    assert_eq!(state.values.renderers()[1].value, [1.0, 1.0, 1.0, 0.5]);
    let mut state = owner(false);
    state.main_entries.as_mut().unwrap()[1].target = ControllerTarget::Node(1);
    let mut pose = ActorPose::default();
    pose.prepare(1).unwrap();
    pose.set_name(0, b"mesh");
    // The merged row has only the final RGB and alpha. Individual native
    // calls still address different retained objects.
    let row = pose.row_mut(0).unwrap();
    row.colour_rate = [0.7, 0.8, 0.9, 0.5];
    row.colour_rate_written = true;
    row.colour_rate_lanes = 15;
    for write in writes() {
        pose.push_colour_write(write).unwrap();
    }
    state.apply_sample(&pose, false).unwrap();
    assert_eq!(state.values.renderers()[0].value, [0.7, 0.8, 0.9, 1.0]);
    assert_eq!(state.values.renderers()[1].value, [1.0, 1.0, 1.0, 0.5]);
    let saved = state.clone();
    let mut first = Vec::new();
    saved.fold_digest(&mut |word| first.push(word));
    state
        .apply_writes(
            &[ColourWrite {
                channel: 1,
                value: [1.0, 1.0, 1.0, 0.25],
                ..writes()[1]
            }],
            false,
        )
        .unwrap();
    let mut second = Vec::new();
    state.fold_digest(&mut |word| second.push(word));
    assert_ne!(first, second);
    assert_eq!(saved.values.renderers()[1].value[3], 0.5);
}
#[test]
fn component_handler_updates_only_runtime_axis_and_keeps_other_lanes() {
    let mut state = owner(false);
    let channel = &mut state.main_tracks.as_mut().unwrap()[0].channels[1];
    channel.type_id = 40;
    channel.axis = 2;
    let writes = [
        ColourWrite {
            track: 0,
            channel: 0,
            value: [0.2, 0.3, 0.4, 1.0],
            lanes: 7,
        },
        ColourWrite {
            track: 0,
            channel: 1,
            value: [1.0, 1.0, 0.0, 1.0],
            lanes: 4,
        },
        ColourWrite {
            track: 0,
            channel: 2,
            value: [0.7, 0.8, 0.9, 1.0],
            lanes: 7,
        },
    ];
    state.apply_writes(&writes[..2], false).unwrap();
    assert_eq!(state.values.renderers()[0].value, [0.2, 0.3, 0.0, 1.0]);
    state.apply_writes(&writes[2..], false).unwrap();
    assert_eq!(state.values.renderers()[0].value, [0.7, 0.8, 0.9, 1.0]);
    let before = state.clone();
    state.main_tracks.as_mut().unwrap()[0].channels[1].axis = 4;
    assert!(state.apply_writes(&writes[..2], false).is_err());
    assert_eq!(state.values, before.values);
}

#[test]
fn precreated_binding_is_pure_and_retains_entry_order() {
    let state = owner(false);
    let before = state.clone();
    let tracks = state.main_tracks.as_ref().unwrap();
    let prepared = state.prepare_precreated_row(tracks, false).unwrap();
    assert_eq!(state, before);
    assert_eq!(prepared.entries.len(), 3);
    assert_eq!(
        prepared
            .entries
            .iter()
            .map(|entry| entry.channel)
            .collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert_eq!(prepared.targets, vec![Some(0)]);
    assert_eq!(prepared.final_cursor, 0);
    assert!(prepared.retained_bytes() > 0);
    let mut saved_words = Vec::new();
    prepared.fold_digest(&mut |word| saved_words.push(word));
    let mut changed = prepared.clone();
    changed.entries[1].target = ControllerTarget::Node(1);
    let mut changed_words = Vec::new();
    changed.fold_digest(&mut |word| changed_words.push(word));
    assert_ne!(saved_words, changed_words);
}

#[test]
fn absent_interface_skips_write_and_bad_late_mask_is_atomic() {
    let mut state = owner(false);
    state.main_entries.as_mut().unwrap()[1].interface = ControllerInterface::Absent;
    let before = state.clone();
    let mut writes = writes();
    writes[2].lanes = 8;
    assert!(state.apply_writes(&writes, false).is_err());
    assert_eq!(state, before);
    writes[2].lanes = 7;
    state.apply_writes(&writes, false).unwrap();
    assert_eq!(state.values.renderers()[0].value, [0.7, 0.8, 0.9, 1.0]);
    assert_eq!(state.values.renderers()[1], RendererColour::default());
}
