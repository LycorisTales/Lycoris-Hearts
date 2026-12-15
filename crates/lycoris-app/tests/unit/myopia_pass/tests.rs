use super::*;

/// The mosaic inherits the frame filter's TEST 0x3000B, GEQUAL with
/// reference 0, so a zero alpha is drawn: blended, RGB keeps the destination
/// and the 0 is written as its alpha.
#[test]
fn a_zero_alpha_mosaic_still_writes_its_alpha() -> Result<(), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let size = wgpu::Extent3d {
        width: 4,
        height: 4,
        depth_or_array_layers: 1,
    };
    let texture = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let colour_usage = wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::TEXTURE_BINDING
        | wgpu::TextureUsages::COPY_DST
        | wgpu::TextureUsages::COPY_SRC;
    let source = texture(crate::scene_pass::COLOUR_FORMAT, colour_usage);
    let target = texture(crate::scene_pass::COLOUR_FORMAT, colour_usage);
    let feedback = texture(crate::scene_pass::COLOUR_FORMAT, colour_usage);
    let depth = texture(
        crate::scene_pass::DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let pixels: Vec<u8> = (0..16).flat_map(|_| [10, 20, 30, 0x80]).collect();
    for texture in [&target, &feedback] {
        queue.write_texture(
            texture.as_image_copy(),
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(16),
                rows_per_image: None,
            },
            size,
        );
    }
    let feedback_layout = crate::scene_feedback::layout(&device, 1);
    let feedback_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &feedback_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(
                &feedback.create_view(&Default::default()),
            ),
        }],
    });
    let mut pass = MyopiaPass::new(
        &device,
        &source.create_view(&Default::default()),
        &feedback_layout,
        1,
        0,
    );
    // One triangle over the target: position, UV, alpha 0, then the flags
    // (blended, mode 0, the Myopia mask) and the frame origin.
    let mut vertices = Vec::new();
    for [x, y] in [[-1.0f32, -1.0], [3.0, -1.0], [-1.0, 3.0]] {
        for value in [x, y, 0.5, 1.0, 0.0, 0.0, 0.0] {
            vertices.extend(value.to_le_bytes());
        }
        vertices.extend((1u32 | (MYOPIA_MASK << 16)).to_le_bytes());
        vertices.extend([0i32, 0].iter().flat_map(|value| value.to_le_bytes()));
    }
    queue.write_buffer(&pass.vertices, 0, &vertices);
    let indices: Vec<u8> = [0u32, 1, 2].iter().flat_map(|i| i.to_le_bytes()).collect();
    queue.write_buffer(&pass.indices, 0, &indices);
    pass.draws = vec![
        (0..3, false, true),
        (3..3, false, true),
        (0..3, true, false),
    ];
    assert!(pass.needs_snapshot(0));
    assert!(!pass.needs_snapshot(1));
    assert!(!pass.needs_snapshot(2));
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let colour = target.create_view(&Default::default());
        let depth = depth.create_view(&Default::default());
        let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &colour,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.encode(&mut render, &feedback_bind, 0)?;
    }
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 256 * 4,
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
    for row in bytes.chunks_exact(256) {
        for texel in row[..16].as_chunks::<4>().0 {
            assert_eq!(texel, &[10, 20, 30, 0]);
        }
    }
    Ok(())
}

#[test]
fn manager_append_order_interleaves_retained_mosaics_with_later_bucket8_objects() {
    use crate::wave_filter_pass::{Command, Order, registered_order};
    let mut frame = MyopiaFrame::single(0.5);
    frame.registration = 5;
    frame.extra_count = 1;
    frame.extra_intensities[0] = 1.0;
    frame.extra_registrations[0] = 9;
    let objects = [(0, 1, 0), (8, 3, 2), (8, 3, 2), (8, 7, 0), (9, 2, 0)];
    let filters = [(4, 5), (8, 1)];
    assert_eq!(
        registered_order(
            &objects,
            &filters,
            &frame.registrations().collect::<Vec<_>>()
        ),
        Order {
            capture_at: 1,
            after: vec![
                Command::Scene(1..3),
                Command::Filter(0),
                Command::Myopia(0),
                Command::Scene(3..4),
                Command::Filter(1),
                Command::Myopia(1),
                Command::Scene(4..5)
            ]
        }
    );
}

#[test]
fn fit_canvas_mask_keeps_block_bits_and_stops_the_512_texel_wrap() {
    assert_eq!(canvas_mask(MYOPIA_MASK), 0xfff8);
    assert_eq!(canvas_mask(0x1fd), 0xfffd);
    assert_eq!(canvas_mask(0x3f0), 0xfff0);
}
