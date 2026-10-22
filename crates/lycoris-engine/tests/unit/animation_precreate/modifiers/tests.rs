use super::*;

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
