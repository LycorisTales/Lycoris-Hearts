use super::*;
#[test]
fn channel_order_raw_fields_and_parameters_survive_owner_clone() -> io::Result<()> {
    let mut state = ModelColourState::new(Arc::new(ColourModelLayout { nodes: Vec::new() }))?;
    let channel = ControllerChannel {
        type_id: 37,
        selector: 0,
        axis: 2,
        per_object_flag: 7,
        parameter_kind: 2,
        key_count: 3,
        parameter: vec![0, 255, 12, 0],
    };
    let tracks = vec![ColourControllerTrack {
        name: [0; 16],
        name_hash: 0,
        lookup_name: true,
        channels: vec![
            channel.clone(),
            ControllerChannel {
                type_id: 42,
                selector: 0xf1,
                ..channel
            },
        ],
    }];
    let before_bytes = state.retained_bytes();
    state.bind_tracks(&tracks, false);
    assert_eq!(state.main_tracks.as_ref(), Some(&tracks));
    assert!(state.retained_bytes() > before_bytes);
    let saved = state.clone();
    let digest = |state: &ModelColourState| {
        let mut words = Vec::new();
        state.fold_digest(&mut |w| words.push(w));
        words
    };
    let before = digest(&saved);
    state.main_tracks.as_mut().unwrap()[0].channels[1].parameter[1] = 1;
    assert_ne!(digest(&state), before);
    assert_eq!(saved.main_tracks.as_ref(), Some(&tracks));
    state = saved;
    state.main_tracks.as_mut().unwrap()[0].channels.reverse();
    assert_ne!(digest(&state), before);
    Ok(())
}
