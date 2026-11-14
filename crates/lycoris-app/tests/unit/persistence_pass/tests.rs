use super::*;

#[test]
fn descriptor_preserves_or_alpha_and_signed_offsets() {
    let mut state = PersistenceState::ordinary_main_loop();
    state.layer_count = 2;
    state.layer_rgba[0] = 0x8080_8080;
    state.layer_offsets[0] = [(-1.25f32).to_bits(), 2.5f32.to_bits()];
    let bytes = parameter_bytes(state.compile(false, 0x61).unwrap(), [31, 55, 1152, 832]);
    assert_eq!(bytes.len(), 240);
    let word =
        |index: usize| u32::from_le_bytes(bytes[index * 4..index * 4 + 4].try_into().unwrap());
    assert_eq!(word(0), 1);
    assert_eq!(word(6), 23);
    assert_eq!(word(7), 2);
    assert_eq!(word(8) as i32, -3);
    assert_eq!(word(9) as i32, -14);
    assert_eq!(
        [word(16), word(17), word(18), word(19)],
        [31, 55, 1152, 832]
    );
    assert_eq!(word(20), 0xd580_8080);
    assert_eq!(word(21) as i32, -20);
    assert_eq!(word(22), 40);
}

#[test]
fn a_checkpoint_undoes_one_advance_only() -> Result<(), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut pass = PersistencePass::new(&device, [64, 32])?;
    let mut other = PersistencePass::new(&device, [64, 32])?;
    let advance = |pass: &mut PersistencePass| {
        pass.active ^= 1;
        pass.initialized = true;
        pass.advances += 1;
    };
    let before = pass.checkpoint();
    advance(&mut pass);
    assert!(pass.rewind(before));
    assert_eq!(pass.checkpoint(), before);
    // Two advances overwrote the earlier image; another pass is not this one.
    advance(&mut pass);
    advance(&mut pass);
    assert!(!pass.rewind(before));
    assert!(!other.rewind(pass.checkpoint()));
    // An import replaces the history the checkpoint named.
    let before = other.checkpoint();
    other.import_history(&queue, None, 0)?;
    assert!(!other.rewind(before));
    Ok(())
}

#[test]
fn a_new_size_replaces_only_the_scene_copy() -> Result<(), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, _queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut pass = PersistencePass::new(&device, [64, 32])?;
    pass.active = 1;
    pass.initialized = true;
    pass.advances = 3;
    let before = pass.checkpoint();
    let history = pass.history.clone();
    let composite = pass.composite_pipeline.clone();
    pass.configure_target(&device, [80, 32], 1)?;
    assert_eq!(pass.target, [80, 32]);
    assert_eq!([pass.scene.width(), pass.scene.height()], [80, 32]);
    // The game's history and the pipelines stay.
    assert_eq!(pass.checkpoint(), before);
    assert_eq!(pass.history, history);
    assert_eq!(pass.composite_pipeline, composite);
    assert!(pass.configure_target(&device, [0, 32], 1).is_err());
    Ok(())
}
