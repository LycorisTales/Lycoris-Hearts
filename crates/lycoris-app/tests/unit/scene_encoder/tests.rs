use super::{
    ColourEncoder, FinishHistory, FinishPool, MAX_CHUNKS, MIN_GROUPS_PER_CHUNK, OrderedResults,
    OrderedSceneEncoder, Split, TARGET_CHUNKS, closes_at_pass, groups_per_chunk, max_segments,
    rotates,
};
use egui_wgpu::wgpu;
use std::io;

#[test]
fn completion_order_never_changes_submission_order() -> io::Result<()> {
    let mut results = OrderedResults::new(8);
    for sequence in (0..8).rev() {
        results.insert(sequence, Ok(sequence * 17));
    }
    assert_eq!(
        results.complete()?,
        (0..8).map(|sequence| sequence * 17).collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn missing_duplicate_and_worker_errors_reject_the_whole_segment() {
    let mut missing = OrderedResults::new(2);
    missing.insert(1, Ok(7));
    assert!(missing.complete().is_err());
    let mut duplicate = OrderedResults::new(2);
    duplicate.insert(0, Ok(3));
    duplicate.insert(0, Ok(4));
    duplicate.insert(1, Ok(5));
    assert!(duplicate.complete().is_err());
    let mut error = OrderedResults::new(2);
    error.insert(1, Err(io::Error::other("worker validation failure")));
    error.insert(0, Ok(3));
    assert!(error.complete().is_err());
}

/// Segment sizes of a scene of `groups` colour groups after one of `previous`.
fn split_after(previous: usize, groups: usize, target: usize) -> Vec<usize> {
    let chunk = groups_per_chunk(previous, target, MIN_GROUPS_PER_CHUNK);
    let mut sizes = Vec::new();
    let mut open = 0;
    for _ in 0..groups {
        if rotates(open, chunk, sizes.len(), max_segments(target)) {
            sizes.push(open);
            open = 0;
        }
        open += 1;
    }
    sizes.push(open);
    sizes
}

#[test]
fn a_scene_the_size_of_the_last_splits_into_the_target_segments() {
    for target in [1, 5, TARGET_CHUNKS, MAX_CHUNKS] {
        for groups in [1, 7, 8, 40, 64, 65, 150, 256, 1000] {
            let chunk = groups_per_chunk(groups, target, MIN_GROUPS_PER_CHUNK);
            let sizes = split_after(groups, groups, target);
            assert!(chunk >= MIN_GROUPS_PER_CHUNK);
            assert!(sizes.len() <= target, "{target}/{groups}: {sizes:?}");
            assert!(
                sizes.iter().all(|&size| size <= chunk),
                "{target}/{groups}: {sizes:?}"
            );
            assert_eq!(sizes.iter().sum::<usize>(), groups);
        }
    }
    assert_eq!(split_after(7, 7, TARGET_CHUNKS), [7]);
    assert_eq!(split_after(40, 40, TARGET_CHUNKS), [8; 5]);
    assert_eq!(
        split_after(150, 150, TARGET_CHUNKS),
        [19, 19, 19, 19, 19, 19, 19, 17]
    );
    assert_eq!(split_after(150, 150, 5), [30; 5]);
}

#[test]
fn a_scene_larger_than_the_last_takes_the_spare_segments() {
    let sizes = split_after(40, 150, TARGET_CHUNKS);
    assert_eq!(max_segments(TARGET_CHUNKS), MAX_CHUNKS);
    assert_eq!(sizes.len(), MAX_CHUNKS);
    assert_eq!(sizes[..MAX_CHUNKS - 1], [8; MAX_CHUNKS - 1]);
    assert_eq!(sizes[MAX_CHUNKS - 1], 150 - 8 * (MAX_CHUNKS - 1));
    let five = split_after(40, 150, 5);
    assert_eq!(five.len(), 10);
    assert_eq!(five[..9], [8; 9]);
    assert_eq!(five[9], 150 - 8 * 9);
}

#[test]
fn a_pass_boundary_closes_only_a_segment_with_colour_groups() {
    assert!(closes_at_pass(1, 0, MAX_CHUNKS));
    assert!(!closes_at_pass(0, 0, MAX_CHUNKS));
    assert!(!closes_at_pass(5, MAX_CHUNKS - 1, MAX_CHUNKS));
}

const GROUPS: usize = 10;
const ROW: u64 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64;

/// Each group copies the target, which holds the previous group's clear, then
/// clears it to its own shade, as a snapshot capture precedes its draw. A
/// pass boundary follows group four. The read-back holds every predecessor
/// only in recording order.
fn record(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mut encoder: OrderedSceneEncoder,
) -> Result<(usize, Vec<u8>), Box<dyn std::error::Error>> {
    let pixel = wgpu::Extent3d {
        width: 1,
        height: 1,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: pixel,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: ROW * GROUPS as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    for group in 0..GROUPS {
        encoder.before_colour_group()?;
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: ROW * group as u64,
                    bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                    rows_per_image: None,
                },
            },
            pixel,
        );
        let shade = f64::from(u8::try_from(group * 20)?) / 255.0;
        // The pass ends with the statement.
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: shade,
                        g: 0.0,
                        b: 1.0 - shade,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        if group == 4 {
            encoder.pass_boundary()?;
        }
    }
    let commands = encoder.finish(&FinishHistory::default())?;
    let segments = commands.len();
    queue.submit(commands);
    let (tx, rx) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |value| {
            let _ = tx.send(value);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    rx.recv()??;
    let bytes = readback.slice(..).get_mapped_range()?.to_vec();
    Ok((segments, bytes))
}

#[test]
fn a_split_scene_reads_back_what_one_encoder_does() -> Result<(), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let pool: &'static FinishPool = Box::leak(Box::new(FinishPool::new(2)?));
    let split = Split {
        groups_per_chunk: 3,
        max_segments: MAX_CHUNKS,
        pass_boundaries: true,
    };
    let (serial_segments, serial) = record(
        &device,
        &queue,
        OrderedSceneEncoder::with_pool(&device, "scene_encoder_test", None, split),
    )?;
    let (split_segments, split_back) = record(
        &device,
        &queue,
        OrderedSceneEncoder::with_pool(&device, "scene_encoder_test", Some(pool), split),
    )?;
    assert_eq!(serial_segments, 1);
    // Groups 0-2 and 3-4 close at a colour group and at the pass boundary,
    // 5-7 at a colour group; 8-9 finish on this thread.
    assert_eq!(split_segments, 4);
    for group in 1..GROUPS {
        let red = serial[usize::try_from(ROW)? * group];
        assert_eq!(red, u8::try_from((group - 1) * 20)?);
    }
    assert_eq!(split_back, serial);
    Ok(())
}
