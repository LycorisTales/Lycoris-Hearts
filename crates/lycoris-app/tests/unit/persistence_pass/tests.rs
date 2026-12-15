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

/// TEST 0x3C00D is GREATER with reference 0 and AFAIL KEEP: a layer texel
/// whose alpha is 0 writes nothing, so the destination keeps its alpha MSB
/// and the next layer still passes DATE.
#[test]
fn a_zero_alpha_layer_texel_keeps_the_destination() -> Result<(), Box<dyn std::error::Error>> {
    let mut state = PersistenceState::ordinary_main_loop();
    state.layer_count = 2;
    state.layer_rgba[0] = 0x8080_8080;
    state.layer_rgba[1] = 0x8080_8080;
    for tex1 in [0, 0x61] {
        let pixels = composite_history(state, tex1, &[0; HISTORY_BYTES])?;
        for texel in pixels.as_chunks::<4>().0 {
            assert_eq!(texel, &[100, 50, 25, 0x80]);
        }
    }
    Ok(())
}

#[test]
fn the_composite_respects_the_inherited_filter_and_strip_coordinates()
-> Result<(), Box<dyn std::error::Error>> {
    let mut state = PersistenceState::ordinary_main_loop();
    state.image_coefficient_bits = 1.0f32.to_bits();
    let mut history = vec![0; HISTORY_BYTES];
    for (i, texel) in history.chunks_exact_mut(4).enumerate() {
        texel.copy_from_slice(&[if i % 2 == 0 { 0 } else { 192 }, 64, 32, 128]);
    }
    // Host pixel 0 maps to native x=4. Strip zero gives u=6/16,
    // so the linear sample contributes 6/16 of the second red byte.
    let nearest = composite_history(state, 0, &history)?;
    let linear = composite_history(state, 0x61, &history)?;
    assert_eq!(&nearest[..4], &[0, 64, 32, 128]);
    assert_eq!(&linear[..4], &[72, 64, 32, 128]);
    Ok(())
}

fn composite_history(
    state: PersistenceState,
    tex1: u64,
    history: &[u8],
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let size = wgpu::Extent3d {
        width: 64,
        height: 32,
        depth_or_array_layers: 1,
    };
    let texture = |usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage,
            view_formats: &[],
        })
    };
    let source = texture(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
    let target = texture(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
    let pixels: Vec<u8> = (0..64 * 32).flat_map(|_| [100, 50, 25, 0x80]).collect();
    queue.write_texture(
        source.as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(256),
            rows_per_image: None,
        },
        size,
    );
    let mut pass = PersistencePass::new(&device, [64, 32])?;
    pass.import_history(&queue, Some(history), 0)?;
    let mut encoder = device.create_command_encoder(&Default::default());
    pass.encode_target_with_advance(
        &device,
        &mut encoder,
        &source.create_view(&Default::default()),
        &target.create_view(&Default::default()),
        None,
        [0, 0, 64, 32],
        state,
        tex1,
        false,
    )?;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 256 * 32,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: None,
            },
        },
        size,
    );
    queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |value| {
            let _ = tx.send(value);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    rx.recv()??;
    let bytes = readback.slice(..).get_mapped_range()?;
    Ok(bytes.to_vec())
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
    let visible = pass.visible.clone();
    pass.configure_target(&device, [80, 32], 4)?;
    assert_eq!(pass.visible, visible);
    assert_eq!(pass.history, history);
    assert_eq!(pass.checkpoint(), before);
    assert!(pass.configure_target(&device, [0, 32], 4).is_err());
    Ok(())
}
