use super::*;

fn camera(yaw: f32) -> lycoris_render::view::GameCamera {
    let world = lycoris_engine::dynamics::root_matrix([0.0, yaw, 0.0], [10.0, 20.0, 30.0]);
    lycoris_render::view::GameCamera::new(
        &lycoris_assets::camera::CameraProjectionState::background_defaults(576, 416),
        lycoris_render::view::ScreenPlacement::default(),
        &world,
    )
    .unwrap()
}
#[test]
fn usa_myopia_rectangle_keeps_world_xy_and_native_strip_rejection() {
    let frame = MyopiaFrame::single(0.5);
    let (front, indices) = geometry(&camera(0.0), frame, 1).unwrap();
    let (side, side_indices) = geometry(&camera(std::f32::consts::FRAC_PI_2), frame, 1).unwrap();
    assert_eq!(front.len(), 128);
    assert_eq!(indices.len(), 24);
    assert_ne!(
        front, side,
        "Run translates the identity PRS; it never billboards the rectangle"
    );
    assert!(
        side_indices.len() < indices.len(),
        "native ADC rejects corners crossing the camera depth bounds"
    );
    let words = front
        .chunks_exact(4)
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(f32::from_bits(words[6]), 64.0);
    assert_eq!(words[7], 0x101);
    assert!(geometry(&camera(0.0), MyopiaFrame::single(f32::NAN), 1).is_err());
}

#[test]
fn usa_manager_append_order_interleaves_retained_mosaics_with_later_bucket8_objects() {
    use crate::wave_filter_pass::{Command, Order, registered_order};
    let mut frame = MyopiaFrame::single(0.5);
    frame.registration = 5;
    frame.extra_count = 1;
    frame.extra_intensities[0] = 1.0;
    frame.extra_registrations[0] = 9;
    let objects = [(0, 1, 0), (8, 3, 2), (8, 3, 2), (8, 7, 0), (9, 2, 0)];
    let filters = [(4, 5), (8, 1)];
    assert_eq!(
        registered_order(&objects, &filters, Some(&frame)),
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
fn usa_mosaic_region_repeat_samples_eight_texel_cells_and_signed_alpha_shift()
-> Result<(), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let make = |width, height, format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::TEXTURE_BINDING
        | wgpu::TextureUsages::COPY_SRC
        | wgpu::TextureUsages::COPY_DST;
    let captured = make(512, 512, crate::scene_pass::COLOUR_FORMAT, usage);
    let colours = (0..512u32)
        .flat_map(|y| (0..512u32).flat_map(move |x| [(x & 248) as u8, 40, (y & 248) as u8, 255]))
        .collect::<Vec<_>>();
    queue.write_texture(
        captured.as_image_copy(),
        &colours,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(2048),
            rows_per_image: Some(512),
        },
        captured.size(),
    );
    let target = make(64, 8, crate::scene_pass::COLOUR_FORMAT, usage);
    let target_view = target.create_view(&Default::default());
    let depth = make(
        64,
        8,
        crate::scene_pass::DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let depth_view = depth.create_view(&Default::default());
    let layout = crate::scene_feedback::layout(&device, 1);
    let feedback = crate::scene_feedback::GsBlendSnapshot::new(&device, &layout, [64, 8], 1)?;
    let source = feedback.source_bind(&device, &target_view)?;
    let pass = MyopiaPass::new(
        &device,
        &captured.create_view(&Default::default()),
        &layout,
        1,
        1,
    );
    let mut vertices = Vec::new();
    for (position, uv) in [
        ([-1.0, 1.0, 0.0, 1.0], [0.501, 0.501]),
        ([1.0, 1.0, 0.0, 1.0], [0.530, 0.501]),
        ([-1.0, -1.0, 0.0, 1.0], [0.501, 0.501]),
        ([1.0, -1.0, 0.0, 1.0], [0.530, 0.501]),
    ] {
        vertices.extend(
            position
                .into_iter()
                .chain(uv)
                .chain([64.0])
                .flat_map(f32::to_le_bytes),
        );
        vertices.extend(0x101u32.to_le_bytes());
    }
    queue.write_buffer(&pass.vertices, 0, &vertices);
    queue.write_buffer(
        &pass.indices,
        0,
        &[0u32, 1, 2, 2, 1, 3]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let pass = MyopiaPass {
        draws: vec![0..6, 0..6],
        ..pass
    };
    let initial = [101u8, 71, 41, 255]
        .into_iter()
        .cycle()
        .take(64 * 8 * 4)
        .collect::<Vec<_>>();
    queue.write_texture(
        target.as_image_copy(),
        &initial,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(256),
            rows_per_image: Some(8),
        },
        target.size(),
    );
    let first_output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 2048,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    for index in 0..2 {
        // All native mosaic objects use the same bucket8 source capture, but
        // each blend reads the preceding object's completed destination.
        feedback.capture(&mut encoder, &source, None)?;
        {
            let mut draw = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.encode(&mut draw, feedback.feedback_bind(), index)?;
        }
        if index == 0 {
            encoder.copy_texture_to_buffer(
                target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &first_output,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(256),
                        rows_per_image: Some(8),
                    },
                },
                target.size(),
            );
        }
    }
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 2048,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &output,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(8),
            },
        },
        target.size(),
    );
    queue.submit([encoder.finish()]);
    let (first_sender, first_receiver) = std::sync::mpsc::channel();
    first_output
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = first_sender.send(result);
        });
    let (sender, receiver) = std::sync::mpsc::channel();
    output
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    first_receiver.recv()??;
    receiver.recv()??;
    let first_bytes = first_output.slice(..).get_mapped_range()?;
    let first_colours = first_bytes
        .chunks_exact(4)
        .map(|pixel| <[u8; 4]>::try_from(pixel).unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert!(
        first_bytes
            .chunks_exact(4)
            .all(|pixel| (50..=54).contains(&pixel[0]) && pixel[1..] == [55, 20, 64]),
        "first native signed blend produced {first_colours:?}"
    );
    assert!(first_bytes.chunks_exact(4).any(|pixel| pixel[0] == 50));
    assert!(first_bytes.chunks_exact(4).any(|pixel| pixel[0] == 54));
    assert!(
        first_bytes
            .chunks_exact(4)
            .any(|pixel| (51..=53).contains(&pixel[0])),
        "native linear filtering blends the two REGION_REPEAT cells at their edge"
    );
    let bytes = output.slice(..).get_mapped_range()?;
    let second_colours = bytes
        .chunks_exact(4)
        .map(|pixel| <[u8; 4]>::try_from(pixel).unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert!(
        bytes
            .chunks_exact(4)
            .all(|pixel| (25..=31).contains(&pixel[0]) && pixel[1..] == [47, 10, 64]),
        "the second filter must use completed destination feedback: {second_colours:?}"
    );
    // Captured Cs=0..8, Cd=101. The GS signed shifts give these exact
    // first/second pairs, including the bilinear contributors at cell edges.
    let pairs = [
        (50, 25),
        (51, 26),
        (52, 27),
        (52, 28),
        (53, 29),
        (54, 30),
        (54, 31),
    ];
    assert!(
        first_bytes
            .chunks_exact(4)
            .zip(bytes.chunks_exact(4))
            .all(|(first, second)| pairs.contains(&(first[0], second[0])))
    );
    Ok(())
}
