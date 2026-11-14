use egui_wgpu::wgpu;

fn validate(source: &str, name: &str) {
    use wgpu::naga;
    let module = naga::front::wgsl::parse_str(source)
        .unwrap_or_else(|error| panic!("{}", error.emit_to_string_with_path(source, name)));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|error| panic!("{}", error.emit_to_string_with_path(source, name)));
}

#[test]
fn fxaa_shader_parses_and_validates() {
    validate(include_str!("../../../src/fxaa.wgsl"), "fxaa.wgsl");
}

#[test]
fn blend_shader_parses_and_validates() {
    validate(
        include_str!("../../../src/host_aa_pass.wgsl"),
        "host_aa_pass.wgsl",
    );
}

#[test]
fn display_check_reads_the_seal_alpha() {
    // A sealed copy is opaque whatever its colour; a texture that kept
    // nothing reads zero in every channel.
    assert!(super::sealed(&[0, 0, 0, 255, 90, 80, 70, 255]));
    assert!(!super::sealed(&[0, 0, 0, 0, 0, 0, 0, 0]));
    assert!(!super::sealed(&[90, 80, 70, 255, 90, 80, 70, 38]));
}

/// The GS blend of one texel: `(source - previous) * coefficient >> 7 +
/// previous`, floored, with the coefficient as alpha; 128 keeps the source.
fn blended(source: &[u8; 4], previous: &[u8; 4], enabled: bool, coefficient: u8) -> [u8; 4] {
    if !enabled {
        return *source;
    }
    let mix = |index: usize| {
        if coefficient == 128 {
            return source[index];
        }
        let destination = i32::from(previous[index]);
        let difference = i32::from(source[index]) - destination;
        (((difference * i32::from(coefficient)) >> 7) + destination).clamp(0, 255) as u8
    };
    [mix(0), mix(1), mix(2), coefficient]
}

#[test]
fn blend_keeps_raw_history_and_stores_an_opaque_shown_copy()
-> Result<(), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    // One 256-byte row of RGBA texels.
    const WIDTH: u32 = 64;
    let size = wgpu::Extent3d {
        width: WIDTH,
        height: 1,
        depth_or_array_layers: 1,
    };
    let row = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(256),
        rows_per_image: None,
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
    let upload = |pixels: &[u8]| {
        let input = texture(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        queue.write_texture(input.as_image_copy(), pixels, row, size);
        input
    };
    let read = |output: &wgpu::Texture| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            output.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: row,
            },
            size,
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device.poll(wgpu::PollType::wait_indefinitely())?;
        receiver.recv()??;
        let bytes = buffer.slice(..).get_mapped_range()?.to_vec();
        Ok(bytes)
    };
    // Both signs of difference, and both ends of the channel range.
    let source: Vec<u8> = (0..WIDTH as u8)
        .flat_map(|i| [i.wrapping_mul(37), 255 - i * 3, i * 4, i.wrapping_mul(91)])
        .collect();
    let previous: Vec<u8> = (0..WIDTH as u8)
        .flat_map(|i| [255 - i * 4, i.wrapping_mul(53), 128, i])
        .collect();
    let current = upload(&source);
    let preceding = upload(&previous);
    let parameters = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut blend = super::Blend::new(&device);
    for (enabled, coefficient) in [(false, 128), (true, 128), (true, 77), (true, 0)] {
        let mut words = Vec::new();
        for value in [WIDTH, 1, u32::from(enabled), u32::from(coefficient)] {
            words.extend_from_slice(&value.to_le_bytes());
        }
        queue.write_buffer(&parameters, 0, &words);
        let expected: Vec<u8> = source
            .as_chunks::<4>()
            .0
            .iter()
            .zip(previous.as_chunks::<4>().0)
            .flat_map(|(source, previous)| blended(source, previous, enabled, coefficient))
            .collect();
        for shown_copy in [false, true] {
            let output = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC;
            let (raw, shown) = (texture(output), texture(output));
            let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &blend.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(
                            &current.create_view(&Default::default()),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(
                            &preceding.create_view(&Default::default()),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(
                            &raw.create_view(&Default::default()),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: parameters.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(
                            &shown.create_view(&Default::default()),
                        ),
                    },
                ],
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(blend.pipeline(&device, shown_copy));
                pass.set_bind_group(0, &bindings, &[]);
                pass.dispatch_workgroups(WIDTH.div_ceil(8), 1, 1);
            }
            queue.submit([encoder.finish()]);
            assert_eq!(read(&raw)?, expected, "raw history, {coefficient}");
            if shown_copy {
                let opaque: Vec<u8> = expected
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|texel| [texel[0], texel[1], texel[2], 255])
                    .collect();
                assert_eq!(read(&shown)?, opaque, "shown copy, {coefficient}");
            }
        }
    }
    Ok(())
}
