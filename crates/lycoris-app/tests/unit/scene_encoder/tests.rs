use super::{
    ColourEncoder, FinishHistory, FinishPool, MAX_CHUNKS, MIN_GROUPS_PER_CHUNK, OrderedResults,
    OrderedSceneEncoder, Split, TARGET_CHUNKS, closes_at_pass, groups_per_chunk, growth_from,
    max_segments, rotates, segment_groups,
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
fn a_scene_keeps_its_segments_between_the_smallest_size_and_twice_it() {
    for target in [1, 5, TARGET_CHUNKS, MAX_CHUNKS] {
        let max = max_segments(target);
        for groups in [1, 7, 8, 40, 64, 65, 150, 256, 1000] {
            let chunk = groups_per_chunk(groups, target, MIN_GROUPS_PER_CHUNK);
            let sizes = split_after(groups, groups, target);
            assert!(
                (MIN_GROUPS_PER_CHUNK..=2 * MIN_GROUPS_PER_CHUNK).contains(&chunk),
                "{target}/{groups}: {chunk}"
            );
            assert!(sizes.len() <= max, "{target}/{groups}: {sizes:?}");
            assert_eq!(sizes.iter().sum::<usize>(), groups);
            // Closed segments hold their full size: the chunk until the
            // growth segments, which double.
            let (last, closed) = sizes.split_last().unwrap_or((&0, &[]));
            for (index, &size) in closed.iter().enumerate() {
                assert_eq!(size, segment_groups(chunk, index, max), "{target}/{groups}");
                if index < growth_from(max) {
                    assert!(size <= 2 * MIN_GROUPS_PER_CHUNK, "{target}/{groups}");
                }
            }
            if sizes.len() < max {
                assert!(*last <= segment_groups(chunk, closed.len(), max));
            }
        }
    }
    assert_eq!(split_after(7, 7, TARGET_CHUNKS), [7]);
    assert_eq!(split_after(40, 40, TARGET_CHUNKS), [8; 5]);
    let heavy = [&[16; 9][..], &[6][..]].concat();
    assert_eq!(split_after(150, 150, TARGET_CHUNKS), heavy);
    assert_eq!(split_after(150, 150, 5), heavy);
}

#[test]
fn a_scene_larger_than_the_last_takes_the_spare_segments() {
    assert_eq!(max_segments(TARGET_CHUNKS), MAX_CHUNKS);
    assert_eq!(
        split_after(40, 150, TARGET_CHUNKS),
        [&[8; 18][..], &[6][..]].concat()
    );
    // A heavy picture after a light one: the last segments double, so the
    // tail left to this thread stays short.
    assert_eq!(
        split_after(44, 223, TARGET_CHUNKS),
        [&[8; 24][..], &[16, 15][..]].concat()
    );
}

#[test]
fn a_light_scene_after_a_heavy_one_keeps_short_segments() {
    assert_eq!(split_after(224, 44, TARGET_CHUNKS), [16, 16, 12]);
}

#[test]
fn no_scene_exceeds_the_segment_cap() {
    for target in 1..=MAX_CHUNKS {
        let max = max_segments(target);
        assert!(max <= MAX_CHUNKS);
        assert!(growth_from(max) > 0 && growth_from(max) < max, "{target}");
        for previous in [0, 1, 8, 44, 224, 10_000] {
            for groups in [0, 1, 7, 8, 9, 16, 17, 100, 223, 1000, 4096, 10_000] {
                let sizes = split_after(previous, groups, target);
                assert!(sizes.len() <= max, "{target}/{previous}/{groups}");
                assert_eq!(sizes.iter().sum::<usize>(), groups);
            }
        }
    }
}

#[test]
fn segment_growth_saturates() {
    let max = max_segments(TARGET_CHUNKS);
    assert_eq!(growth_from(max), 24);
    assert_eq!(segment_groups(8, 23, max), 8);
    assert_eq!(segment_groups(8, 24, max), 16);
    assert_eq!(segment_groups(8, 25, max), 32);
    assert_eq!(segment_groups(1, 86, max), 1 << 63);
    assert_eq!(segment_groups(1, 87, max), usize::MAX);
    assert_eq!(segment_groups(8, 200, max), usize::MAX);
    assert_eq!(segment_groups(8, usize::MAX, max), usize::MAX);
    assert_eq!(segment_groups(usize::MAX, 30, max), usize::MAX);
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
/// pass boundary follows group four. The read-back holds every earlier group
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
    // One group a segment up to the growth segments: groups 0-4 close one
    // each (the pass boundary closes 4), 5 alone, then 6-7 at the doubled
    // size; 8-9 finish on this thread.
    let growing = Split {
        groups_per_chunk: 1,
        max_segments: 8,
        pass_boundaries: true,
    };
    let (grown_segments, grown_back) = record(
        &device,
        &queue,
        OrderedSceneEncoder::with_pool(&device, "scene_encoder_test", Some(pool), growing),
    )?;
    assert_eq!(grown_segments, 8);
    assert_eq!(grown_back, serial);
    Ok(())
}
