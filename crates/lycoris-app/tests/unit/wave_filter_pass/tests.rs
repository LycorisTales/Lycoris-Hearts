use super::*;

/// The frame filter's TEST (0x5000B, then 0x3000B) is GEQUAL with reference
/// 0, which never fails: a zero vertex alpha still draws. Its RGB pass adds
/// nothing at As 0, and the alpha pass writes the 0.
#[test]
fn a_zero_alpha_filter_still_writes_its_alpha() -> Result<(), Box<dyn std::error::Error>> {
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
    let source = texture(
        crate::scene_pass::COLOUR_FORMAT,
        wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let target = texture(
        crate::scene_pass::COLOUR_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
    );
    let depth = texture(
        crate::scene_pass::DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let pixels: Vec<u8> = (0..16).flat_map(|_| [10, 20, 30, 0x80]).collect();
    queue.write_texture(
        target.as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(16),
            rows_per_image: None,
        },
        size,
    );
    let mut pass = WaveFilterPass::new(&device, &source.create_view(&Default::default()), 1, 0)?;
    // One triangle over the target: position, UV, then RGBA in GS bytes.
    let corners = [[-1.0, -1.0], [3.0, -1.0], [-1.0, 3.0]];
    let vertices = floats(
        corners
            .into_iter()
            .flat_map(|[x, y]| [x, y, 0.5, 1.0, 0.0, 0.0, 128.0, 128.0, 128.0, 0.0]),
    );
    pass.vertices = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: vertices.len() as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    pass.indices = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 12,
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&pass.vertices, 0, &vertices);
    let indices: Vec<u8> = [0u32, 1, 2].iter().flat_map(|i| i.to_le_bytes()).collect();
    queue.write_buffer(&pass.indices, 0, &indices);
    pass.draws = vec![Draw {
        indices: 0..3,
        always: true,
    }];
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
        pass.encode(&mut render, 0)?;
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
fn manager_capture_precedes_bucket_eight_and_preserves_mixed_creation_order() {
    // The frame is captured just before sorted bucket 8 and restored after
    // it. Sorted buckets other than 8 remain untouched.
    let objects = [
        (0, 0, 2),
        (7, 3, 9),
        (8, 0, 2),
        (8, 0, 2),
        (8, 0, 6),
        (8, 1, 1),
        (9, 0, 0),
    ];
    assert_eq!(
        order_keys(&objects, &[(0, 4), (0, 1), (1, 3)]),
        Order {
            capture_at: 2,
            after: vec![
                Command::Filter(1),
                Command::Scene(2..4),
                Command::Filter(0),
                Command::Scene(4..6),
                Command::Filter(2),
                Command::Scene(6..7)
            ]
        }
    );
}
