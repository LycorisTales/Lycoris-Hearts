//! Production wrapper/module regressions. These deliberately require the real
//! opt-in qualification gate; falling back to the reference is not a pass.
use super::super::ordered_alpha::{self, gpu as ordered_gpu};
use super::*;

type StoredAndResolved = (Vec<[u8; 4]>, Option<Vec<[u8; 4]>>);

fn receipt(fixture: &Fixture) -> ordered_alpha::TestReceipt {
    assert_eq!(
        std::env::var("LYCORIS_ORDERED_ALPHA").as_deref(),
        Ok("1"),
        "run this opt-in test with LYCORIS_ORDERED_ALPHA=1"
    );
    fixture
        .scene
        .ordered_alpha
        .as_ref()
        .expect("this adapter/driver must pass the production qualification gate")
        .borrow()
        .test_receipt()
}

fn assert_work(
    before: ordered_alpha::TestReceipt,
    after: ordered_alpha::TestReceipt,
    spans: usize,
    batches: usize,
    triangles: usize,
) {
    assert_eq!(after.spans - before.spans, spans);
    assert_eq!(after.batches - before.batches, batches);
    assert_eq!(after.triangles - before.triangles, triangles);
    assert_eq!(after.initializations - before.initializations, spans);
    assert_eq!(after.commits - before.commits, spans);
}

fn render_and_read(
    fixture: &Fixture,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    viewport: Option<[u32; 4]>,
    scissor: Option<[u32; 4]>,
) -> TestResult<StoredAndResolved> {
    let stored = fixture.render_region(device, queue, true, viewport, scissor)?;
    let resolved = fixture
        .resolved
        .as_ref()
        .map(|view| read_samples(device, queue, view, 1))
        .transpose()?;
    Ok((stored, resolved))
}

fn compare_reference(
    fixture: &mut Fixture,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    viewport: Option<[u32; 4]>,
    scissor: Option<[u32; 4]>,
    work: [usize; 3],
    label: &str,
) -> TestResult<StoredAndResolved> {
    fixture.scene.feedback_reference_per_triangle = false;
    let before = receipt(fixture);
    let actual = render_and_read(fixture, device, queue, viewport, scissor)?;
    let after = receipt(fixture);
    assert_work(before, after, work[0], work[1], work[2]);
    fixture.scene.feedback_reference_per_triangle = true;
    let reference = render_and_read(fixture, device, queue, viewport, scissor)?;
    assert_eq!(
        receipt(fixture),
        after,
        "the oracle must bypass ordered Alpha"
    );
    fixture.scene.feedback_reference_per_triangle = false;
    assert_eq!(
        actual, reference,
        "{label}: every stored RGBA sample and resolve"
    );
    Ok(actual)
}

fn assert_touched_and_untouched(stored: &[[u8; 4]], samples: u32) {
    let touched = stored
        .iter()
        .enumerate()
        .filter(|(index, colour)| **colour != SAMPLE_DESTINATIONS[index % samples as usize])
        .count();
    assert!(
        touched > 0,
        "the collector must observe actual source fragments"
    );
    assert!(
        touched < stored.len(),
        "untouched stored samples must retain their seed"
    );
    if samples == 4 {
        assert!(
            stored.chunks_exact(4).any(|pixel| {
                let changed = pixel
                    .iter()
                    .zip(SAMPLE_DESTINATIONS)
                    .filter(|(colour, seed)| **colour != *seed)
                    .count();
                changed > 0 && changed < 4
            }),
            "at least one pixel must mix touched and untouched MSAA samples"
        );
    }
}

fn end_validation(validation: wgpu::ErrorScopeGuard) -> TestResult {
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("production ordered-Alpha fixture validation: {error}").into());
    }
    Ok(())
}

#[test]
#[ignore = "requires qualified GPU and LYCORIS_ORDERED_ALPHA=1; expanded particle bytes at 1x/4x"]
fn ordered_alpha_expanded_particles_preserve_samples_fba_and_rebased_indices() -> TestResult {
    let (device, queue, admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for samples in [1, 4] {
        let mut fixture = Fixture::new(&admission, samples)?;
        let primitives: Vec<_> = (0..96)
            .map(|index| Primitive {
                colour: [
                    31 + (index % 11) as u8,
                    83,
                    111,
                    ALPHAS[index % ALPHAS.len()],
                ],
                depth: 0.5,
                points: [[-0.81, -0.74], [0.78, -0.74], [-0.51, 0.83]],
            })
            .collect();
        fixture.install_at(
            &device,
            &queue,
            &[
                draw(
                    BlendMode::Opaque,
                    true,
                    AlphaTestPolicy::Off,
                    &[Primitive {
                        colour: [13, 97, 71, 33],
                        depth: 0.9,
                        points: [[-3.0, -3.0], [-2.0, -3.0], [-3.0, -2.0]],
                    }],
                ),
                draw(BlendMode::Alpha, false, AlphaTestPolicy::Off, &primitives),
            ],
            18,
            IDENTITY,
        )?;
        let scene = &mut fixture.scene;
        let vertex_base = scene.items[1].vertex_base;
        let mut bytes = scene.builds[0].vertex_bytes.clone();
        for (index, vertex) in bytes[vertex_base * VERTEX_STRIDE_BYTES..]
            .chunks_exact_mut(VERTEX_STRIDE_BYTES)
            .enumerate()
        {
            let flags = if index / 3 % 2 == 0 {
                FLAG_FRAMEBUFFER_ALPHA
            } else {
                0u32
            };
            vertex[24..28].copy_from_slice(&flags.to_le_bytes());
        }
        queue.write_buffer(&scene.vertices, 0, &bytes);
        scene.particle_offset = PackageOffsets {
            item_base: 1,
            vertex_base,
            ..Default::default()
        };
        scene.particles.items = scene.items[1..].to_vec();
        for item in &mut scene.particles.items {
            item.vertex_base -= vertex_base;
            for triangle in &mut item.triangles {
                for index in triangle {
                    *index -= vertex_base as u32;
                }
            }
        }
        *scene.particle_scratch.get_mut() = bytes[vertex_base * VERTEX_STRIDE_BYTES..].to_vec();
        // Sorting centres cannot certify the expanded particle footprint or
        // flags. The planner must read the actual uploaded particle storage.
        scene.positions[vertex_base..].fill([1000.0; 3]);
        scene.builds[0]
            .vertex_bytes
            .truncate(vertex_base * VERTEX_STRIDE_BYTES);
        scene.builds[0].items.truncate(1);
        let actual = compare_reference(
            &mut fixture,
            &device,
            &queue,
            None,
            Some([2, 3, 58, 57]),
            [1, 3, 96],
            "expanded particles with model prefix and index rebase",
        )?;
        assert_touched_and_untouched(&actual.0, samples);
    }
    end_validation(validation)
}

#[test]
#[ignore = "requires qualified GPU and LYCORIS_ORDERED_ALPHA=1; real three-batch span at 1x/4x"]
fn ordered_alpha_three_batches_commit_once_preserves_untouched_samples() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for samples in [1, 4] {
        let mut fixture = Fixture::new(&_admission, samples)?;
        let primitives: Vec<_> = (0..96)
            .map(|index| Primitive {
                colour: [31 + (index % 11) as u8, 83, 111, 1],
                depth: 0.5,
                points: [[-0.81, -0.74], [0.78, -0.74], [-0.51, 0.83]],
            })
            .collect();
        fixture.install_at(
            &device,
            &queue,
            &[draw(
                BlendMode::Alpha,
                false,
                AlphaTestPolicy::Off,
                &primitives,
            )],
            18,
            IDENTITY,
        )?;
        let actual = compare_reference(
            &mut fixture,
            &device,
            &queue,
            None,
            None,
            [1, 3, 96],
            "persistent accumulator across 44+44+8 primitives",
        )?;
        assert_touched_and_untouched(&actual.0, samples);
        // This interior pixel sees every primitive. A batch reinitialization
        // loses earlier integer steps even when the last batch looks plausible.
        let pixel = (40 * SIZE + 24) as usize * samples as usize;
        for sample in 0..samples as usize {
            let mut expected = SAMPLE_DESTINATIONS[sample];
            for primitive in &primitives {
                for (lane, source) in primitive.colour[..3].iter().enumerate() {
                    expected[lane] = (i32::from(expected[lane])
                        + ((i32::from(*source) - i32::from(expected[lane])) >> 7))
                        .clamp(0, 255) as u8;
                }
                expected[3] = 1;
            }
            assert_eq!(
                actual.0[pixel + sample],
                expected,
                "all three batches reach the interior witness"
            );
        }
    }
    end_validation(validation)
}

fn encode_range(
    fixture: &Fixture,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    range: std::ops::Range<usize>,
    viewport: Option<[u32; 4]>,
    scissor: Option<[u32; 4]>,
) -> TestResult {
    fixture.scene.encode_colour_range(
        encoder,
        &fixture.snapshot,
        &fixture.source,
        &SceneColourTarget {
            colour: &fixture.colour_view,
            resolve: fixture.resolved.as_ref(),
            depth: &fixture.depth,
            clear_colour: None,
            clear_depth: false,
            viewport,
            scissor,
        },
        range,
        fixture.samples > 1 && device.adapter_info().backend == wgpu::Backend::Dx12,
    )?;
    Ok(())
}

fn successive_outputs(
    fixture: &Fixture,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> TestResult<Vec<StoredAndResolved>> {
    let mut result = Vec::new();
    // First call contains two Alpha spans with a real ordinary colour/depth
    // producer between them; both immutable spans are preflighted together.
    for (stage, range) in [0..3, 3..5].into_iter().enumerate() {
        let mut encoder = device.create_command_encoder(&Default::default());
        if stage == 0 {
            fixture.seed_samples(device, &mut encoder);
        }
        encode_range(fixture, device, &mut encoder, range, None, None)?;
        queue.submit([encoder.finish()]);
        result.push(finish_fixture_samples(fixture, device, queue)?);
    }
    Ok(result)
}

#[test]
#[ignore = "requires qualified GPU and LYCORIS_ORDERED_ALPHA=1; intervening colour/depth plus actual resolves"]
fn ordered_alpha_successive_spans_preserve_non_alpha_depth_and_resolves() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for samples in [1, 4] {
        let mut fixture = Fixture::new(&_admission, samples)?;
        let left = Primitive {
            points: [[-0.9, -0.8], [0.7, -0.8], [-0.9, 0.9]],
            ..primitive([71, 133, 199, 3], 0.3)
        };
        let right = Primitive {
            points: [[-0.4, -0.7], [0.9, -0.7], [0.9, 0.9]],
            ..primitive([233, 57, 17, 5], 0.4)
        };
        fixture.install_at(
            &device,
            &queue,
            &[
                draw(
                    BlendMode::Alpha,
                    true,
                    AlphaTestPolicy::Off,
                    &vec![left; 45],
                ),
                // This producer must see the first span's committed colour and
                // retained hardware depth. Covered left-hand samples reject it.
                draw(
                    BlendMode::Add,
                    false,
                    AlphaTestPolicy::Off,
                    &[primitive([33, 19, 47, 64], 0.5)],
                ),
                draw(
                    BlendMode::Alpha,
                    true,
                    AlphaTestPolicy::Off,
                    &vec![right; 46],
                ),
                draw(
                    BlendMode::Subtract,
                    false,
                    AlphaTestPolicy::Off,
                    &[primitive([21, 13, 7, 128], 0.6)],
                ),
                draw(
                    BlendMode::Alpha,
                    false,
                    AlphaTestPolicy::Off,
                    &vec![
                        Primitive {
                            depth: 0.2,
                            colour: [19, 101, 217, 2],
                            ..right
                        };
                        45
                    ],
                ),
            ],
            15,
            IDENTITY,
        )?;
        split_alpha_discard_fixture_packages(&mut fixture);
        fixture.scene.feedback_reference_per_triangle = false;
        let before = receipt(&fixture);
        let actual = successive_outputs(&fixture, &device, &queue)?;
        let after = receipt(&fixture);
        assert_work(before, after, 3, 6, 136);
        fixture.scene.feedback_reference_per_triangle = true;
        let reference = successive_outputs(&fixture, &device, &queue)?;
        assert_eq!(receipt(&fixture), after);
        assert_eq!(
            actual, reference,
            "every stage's stored RGBA and real resolve at {samples}x"
        );
        assert_ne!(
            actual[0], actual[1],
            "the later span must affect the retained target"
        );
        // Pixel (8,40) is inside the first triangle and outside the right one.
        // Both ordinary draws are behind its written depth; its RGB must be
        // exactly the first 45 ordered Alpha steps, even after the second call.
        let index = (40 * SIZE + 8) as usize * samples as usize;
        for sample in 0..samples as usize {
            let seed = SAMPLE_DESTINATIONS[sample];
            let expected = expected(
                &[draw(
                    BlendMode::Alpha,
                    true,
                    AlphaTestPolicy::Off,
                    &vec![left; 45],
                )],
                [seed[0], seed[1], seed[2]],
            );
            assert_eq!(&actual[1].0[index + sample][..3], &expected);
        }
    }
    end_validation(validation)
}

fn upload_camera(queue: &wgpu::Queue, buffer: &wgpu::Buffer, rows: [[f32; 4]; 4]) {
    let mut bytes = [0; CAMERA_UNIFORM_BYTES as usize];
    for (index, value) in rows
        .iter()
        .flatten()
        .chain(IDENTITY.iter().flatten())
        .enumerate()
    {
        bytes[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    queue.write_buffer(buffer, 0, &bytes);
}

#[test]
#[ignore = "requires qualified GPU and LYCORIS_ORDERED_ALPHA=1; cropped main/SubCamera and package/index rebases"]
fn ordered_alpha_camera_viewport_scissor_and_index_rebases_match_reference() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for samples in [1, 4] {
        let mut fixture = Fixture::new(&_admission, samples)?;
        let main = [
            [0.5, 0.0, 0.0, 0.25],
            [0.0, 0.5, 0.0, -0.25],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let sub = [
            [0.75, 0.0, 0.0, -0.125],
            [0.0, 0.625, 0.0, 0.125],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let invert = |mut primitive: Primitive, camera: [[f32; 4]; 4]| {
            for point in &mut primitive.points {
                point[0] = (point[0] - camera[0][3]) / camera[0][0];
                point[1] = (point[1] - camera[1][3]) / camera[1][1];
            }
            primitive
        };
        let left = invert(
            Primitive {
                points: [[-0.85, -0.8], [-0.05, -0.7], [-0.65, 0.85]],
                ..primitive([47, 171, 29, 3], 0.5)
            },
            main,
        );
        let right = invert(
            Primitive {
                points: [[0.05, -0.75], [0.85, -0.65], [0.6, 0.8]],
                ..primitive([199, 53, 127, 5], 0.5)
            },
            sub,
        );
        fixture.install_at(
            &device,
            &queue,
            &[
                draw(
                    BlendMode::Alpha,
                    false,
                    AlphaTestPolicy::Off,
                    &vec![left; 45],
                ),
                draw(
                    BlendMode::Alpha,
                    false,
                    AlphaTestPolicy::Off,
                    &vec![right; 45],
                ),
                draw(BlendMode::Alpha, false, AlphaTestPolicy::Off, &[left]),
            ],
            21,
            main,
        )?;
        fixture.scene.sub_camera = Some(lycoris_render::view::ordinary_sub_camera([64, 64])?);
        fixture.scene.list.items[1].screen_locked = true;
        fixture.scene.clip.get_mut().sub_camera_clip_rows = Some(sub);
        upload_camera(&queue, &fixture.scene.sub_camera_buffer, sub);
        split_alpha_discard_fixture_packages(&mut fixture);
        let viewport = Some([7, 9, 48, 44]);
        let scissor = Some([13, 16, 34, 30]);
        let actual = compare_reference(
            &mut fixture,
            &device,
            &queue,
            viewport,
            scissor,
            [1, 3, 91],
            "main/SubCamera switches across all three batches",
        )?;
        assert_touched_and_untouched(&actual.0, samples);
        for y in 0..SIZE {
            for x in 0..SIZE {
                if (13..47).contains(&x) && (16..46).contains(&y) {
                    continue;
                }
                for sample in 0..samples as usize {
                    assert_eq!(
                        actual.0[(y * SIZE + x) as usize * samples as usize + sample],
                        SAMPLE_DESTINATIONS[sample],
                        "outside the exact active scissor"
                    );
                }
            }
        }
    }
    end_validation(validation)
}

fn rewrite_positions(fixture: &mut Fixture, queue: &wgpu::Queue, points: [[f32; 3]; 3]) {
    assert_eq!(fixture.scene.positions.len(), 3);
    fixture.scene.positions.copy_from_slice(&points);
    let build = &mut fixture.scene.builds[0];
    build.positions.copy_from_slice(&points);
    for (vertex, point) in build
        .vertex_bytes
        .chunks_exact_mut(VERTEX_STRIDE_BYTES)
        .zip(points)
    {
        for (lane, value) in point.into_iter().enumerate() {
            vertex[lane * 4..lane * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    queue.write_buffer(&fixture.scene.vertices, 0, &build.vertex_bytes);
}

#[test]
#[ignore = "requires qualified GPU and LYCORIS_ORDERED_ALPHA=1; real clipped fragments and uncertain-W footprint"]
fn ordered_alpha_near_z_and_uncertain_w_preserve_clipped_fragments() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for samples in [1, 4] {
        for uncertain_w in [false, true] {
            let mut fixture = Fixture::new(&_admission, samples)?;
            let mut camera = IDENTITY;
            let positions = if uncertain_w {
                camera[2] = [0.0, 0.0, 0.0, 0.1];
                camera[3] = [0.0, 0.0, 1.0, 0.0];
                [[-0.2, -0.2, -0.25], [0.8, -0.4, 1.0], [-0.4, 0.8, 1.0]]
            } else {
                [
                    [-0.75, -0.75, -0.25],
                    [0.75, -0.75, 0.5],
                    [-0.75, 0.75, 0.5],
                ]
            };
            fixture.install_at(
                &device,
                &queue,
                &[draw(
                    BlendMode::Alpha,
                    true,
                    AlphaTestPolicy::Off,
                    &[primitive([127, 15, 219, 31], 0.5)],
                )],
                9,
                camera,
            )?;
            rewrite_positions(&mut fixture, &queue, positions);
            let viewport = Some([5, 7, 52, 48]);
            let scissor = Some([11, 13, 40, 36]);
            let target = SceneColourTarget {
                colour: &fixture.colour_view,
                resolve: fixture.resolved.as_ref(),
                depth: &fixture.depth,
                clear_colour: None,
                clear_depth: false,
                viewport,
                scissor,
            };
            let state = fixture.scene.clip.borrow();
            let coverage = fixture
                .scene
                .feedback_triangle_coverage(&state, &target, 0, 9);
            if uncertain_w {
                assert!(
                    coverage.is_none(),
                    "nonpositive W requires the whole active scissor"
                );
            } else {
                assert!(
                    coverage
                        .expect("positive-W conservative rectangle")
                        .corners
                        .is_none(),
                    "near-Z crossing cannot use the shared-edge endpoint proof"
                );
            }
            drop(state);
            let actual = compare_reference(
                &mut fixture,
                &device,
                &queue,
                viewport,
                scissor,
                [1, 1, 1],
                "near-Z/W conservative fallback with actual clipped shader output",
            )?;
            assert_touched_and_untouched(&actual.0, samples);
        }
    }
    end_validation(validation)
}

#[test]
#[ignore = "requires qualified GPU and LYCORIS_ORDERED_ALPHA=1; prepared spans retain exact target generations"]
fn ordered_alpha_prepared_spans_survive_target_resource_generations() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for samples in [1, 4] {
        let mut fixtures = Vec::new();
        // C and D deliberately have the same extent but different textures.
        // A and B retain older accumulator/mask generations before any encode.
        for (generation, size) in [64, 80, 64, 64].into_iter().enumerate() {
            let mut fixture = Fixture::with_size(&_admission, samples, size)?;
            receipt(&fixture);
            let primitive = Primitive {
                colour: [29 + generation as u8 * 37, 181, 93, 3 + generation as u8],
                depth: 0.5,
                points: [[-0.83, -0.77], [0.79, -0.71], [-0.47, 0.87]],
            };
            fixture.install_at(
                &device,
                &queue,
                &[draw(
                    BlendMode::Alpha,
                    false,
                    AlphaTestPolicy::Off,
                    &vec![primitive; 90],
                )],
                18,
                IDENTITY,
            )?;
            fixtures.push(fixture);
        }
        let first = &fixtures[0];
        let mut gpu = ordered_gpu::Gpu::new(
            &device,
            &first.scene.camera_layout,
            first.scene.materials.layout(),
            first.scene.feedback_layout(),
            samples,
            front_face(),
            include_str!("../../src/scene_pass.wgsl"),
        )?;
        let mut plans = Vec::new();
        let mut prepared = Vec::new();
        for fixture in &fixtures {
            let extent = fixture.colour_view.texture().size();
            let size = [extent.width, extent.height];
            let plan = ordered_gpu::plan_batches(
                size,
                samples,
                &vec![
                    ordered_gpu::Footprint {
                        rect: [0, 0, size[0], size[1]],
                        fba: false
                    };
                    90
                ],
                ordered_gpu::SOURCE_BYTES,
            )?;
            assert_eq!(plan.len(), 3);
            prepared.push(gpu.prepare(&fixture.colour_view, &plan)?);
            plans.push(plan);
        }
        let mut encoder = device.create_command_encoder(&Default::default());
        // Encode out of preparation order; no queue submission makes old views
        // or buffers safe accidentally before the later generations exist.
        for index in [1, 3, 0, 2] {
            let fixture = &fixtures[index];
            fixture.seed_samples(&device, &mut encoder);
            let mut captures = 0;
            gpu.encode(
                &mut encoder,
                &fixture.colour_view,
                &fixture.depth,
                fixture.resolved.as_ref(),
                None,
                &prepared[index],
                |pass, batch, gpu| {
                    captures += 1;
                    pass.set_pipeline(gpu.pipeline(false, false));
                    pass.set_bind_group(0, &fixture.scene.camera_bind, &[]);
                    pass.set_bind_group(
                        1,
                        fixture.scene.materials.bind(0).expect("fixture material"),
                        &[],
                    );
                    pass.set_bind_group(2, &fixture.source, &[]);
                    pass.set_vertex_buffer(0, fixture.scene.vertices.slice(..));
                    pass.set_index_buffer(
                        fixture.scene.indices.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    let plan = &plans[index][batch];
                    for ordinal in 0..plan.footprints.len() {
                        let start = 18 + ((plan.first + ordinal) * 3) as u32;
                        pass.draw_indexed(start..start + 3, 0, ordinal as u32..ordinal as u32 + 1);
                    }
                    Ok(())
                },
            )?;
            assert_eq!(
                captures, 3,
                "one real Gpu::encode spans all three captures and one commit"
            );
        }
        queue.submit([encoder.finish()]);
        let actual: Vec<_> = fixtures
            .iter()
            .map(|fixture| finish_fixture_samples(fixture, &device, &queue))
            .collect::<TestResult<_>>()?;
        for (generation, fixture) in fixtures.iter_mut().enumerate() {
            fixture.scene.feedback_reference_per_triangle = true;
            let reference = render_and_read(fixture, &device, &queue, None, None)?;
            assert_eq!(
                actual[generation], reference,
                "prepared generation {generation}: every stored sample and resolve at {samples}x"
            );
            assert_touched_and_untouched(&actual[generation].0, samples);
        }
    }
    end_validation(validation)
}

#[test]
#[ignore = "requires qualified GPU and LYCORIS_ORDERED_ALPHA=1; late invalid draw rejects before any clear or depth write"]
fn ordered_alpha_invalid_late_ordinary_draw_cannot_mutate_target() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for samples in [1, 4] {
        for overflow in [false, true] {
            let mut fixture = Fixture::new(&_admission, samples)?;
            fixture.scene.feedback_reference_per_triangle = false;
            fixture.install(
                &device,
                &queue,
                &[
                    draw(
                        BlendMode::Alpha,
                        true,
                        AlphaTestPolicy::Off,
                        &[primitive([231, 19, 7, 127], 0.1)],
                    ),
                    destination([19, 71, 113, 255], 0.25),
                    destination([255, 0, 255, 255], 0.5),
                ],
            )?;
            let mut seed = device.create_command_encoder(&Default::default());
            fixture.seed_samples(&device, &mut seed);
            encode_range(&fixture, &device, &mut seed, 1..2, None, None)?;
            queue.submit([seed.finish()]);
            let original = finish_fixture_samples(&fixture, &device, &queue)?;
            assert!(
                original
                    .0
                    .iter()
                    .all(|colour| *colour == [19, 71, 113, 255])
            );
            let before = receipt(&fixture);
            let saved = fixture.scene.clip.borrow().draws[1];
            if overflow {
                fixture.scene.clip.get_mut().draws[1] = (1, u32::MAX - 1, 6);
            }
            let ranges = if overflow {
                vec![(0..2).into()]
            } else {
                vec![
                    (0..1).into(),
                    ScenePassRange {
                        submissions: 1..2,
                        indices: Some(4..7),
                    },
                ]
            };
            let mut rejected = device.create_command_encoder(&Default::default());
            let result = fixture.scene.encode_colour_draws(
                &mut rejected,
                &fixture.snapshot,
                &fixture.source,
                &SceneColourTarget {
                    colour: &fixture.colour_view,
                    resolve: fixture.resolved.as_ref(),
                    depth: &fixture.depth,
                    clear_colour: Some(wgpu::Color {
                        r: 0.0,
                        g: 1.0,
                        b: 0.0,
                        a: 1.0,
                    }),
                    clear_depth: true,
                    viewport: None,
                    scissor: None,
                },
                &fixture.scene.clip.borrow(),
                &fixture.scene.camera_bind,
                true,
                ranges,
            );
            let error = result.expect_err("invalid later ordinary draw must fail preflight");
            assert_eq!(
                error.to_string(),
                if overflow {
                    "ordered Alpha prepared index range overflow"
                } else {
                    "triangle pass is outside its prepared submission"
                },
                "the malformed later range, rather than an unrelated fixture failure, was rejected"
            );
            assert_eq!(
                receipt(&fixture),
                before,
                "valid Alpha prefix must not have executed"
            );
            fixture.scene.clip.get_mut().draws[1] = saved;
            // An otherwise empty rejected encoder is safe to submit. The
            // following ordinary depth witness is behind the seeded Z=0.25;
            // an accidental depth clear makes its magenta source visible.
            encode_range(&fixture, &device, &mut rejected, 2..3, None, None)?;
            queue.submit([rejected.finish()]);
            assert_eq!(
                finish_fixture_samples(&fixture, &device, &queue)?,
                original,
                "late-invalid preflight retained colour, depth and resolve; overflow={overflow}, samples={samples}"
            );
        }
    }
    end_validation(validation)
}

// These tests request the optional feature themselves. Ordinary fixture gpu()
// deliberately continues to request no optional features and covers fallback.
fn grouped_gpu(
    enabled: bool,
) -> TestResult<(wgpu::Device, wgpu::Queue, ordered_alpha_admission::Owner)> {
    let selected = std::env::var("LYCORIS_GS_BLEND_BACKEND").unwrap_or_else(|_| "dx12".to_owned());
    let (backends, backend) = match selected.to_ascii_lowercase().as_str() {
        "dx12" => (wgpu::Backends::DX12, wgpu::Backend::Dx12),
        "vulkan" => (wgpu::Backends::VULKAN, wgpu::Backend::Vulkan),
        _ => return Err("LYCORIS_GS_BLEND_BACKEND must be dx12 or vulkan".into()),
    };
    let dynamic_dxc_path = if backend == wgpu::Backend::Dx12 {
        crate::configured_dynamic_dxc_path()?
    } else {
        None
    };
    let mut descriptor = wgpu::InstanceDescriptor {
        backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    crate::apply_dynamic_dxc_override(&mut descriptor, dynamic_dxc_path.as_deref());
    let compiler_policy = format!("{:?}", descriptor.backend_options.dx12.shader_compiler);
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    assert_eq!(adapter.get_info().backend, backend);
    let features = if enabled {
        wgpu::Features::PRIMITIVE_INDEX
    } else {
        wgpu::Features::empty()
    };
    assert!(
        adapter.features().contains(features),
        "the selected adapter must support the requested grouping feature"
    );
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        ..Default::default()
    }))?;
    assert_eq!(
        device.features().contains(wgpu::Features::PRIMITIVE_INDEX),
        enabled
    );
    eprintln!(
        "grouped collector enabled={enabled}: {:?}",
        adapter.get_info()
    );
    let admission = ordered_alpha_admission::qualify(&adapter, &device, &queue, compiler_policy);
    Ok((device, queue, admission))
}

fn compare_grouped_reference(
    fixture: &mut Fixture,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    viewport: Option<[u32; 4]>,
    scissor: Option<[u32; 4]>,
    work: [usize; 3],
    draws: u64,
) -> TestResult<StoredAndResolved> {
    fixture.scene.feedback_reference_per_triangle = false;
    fixture.scene.draw_stats.set(SceneDrawStats::default());
    let before = receipt(fixture);
    let actual = render_and_read(fixture, device, queue, viewport, scissor)?;
    let after = receipt(fixture);
    assert_work(before, after, work[0], work[1], work[2]);
    assert_eq!(
        fixture.scene.draw_stats.get().draw_calls,
        draws,
        "actual collector command count, not a predicted group count"
    );
    assert_eq!(fixture.scene.draw_stats.get().logical_draws, work[2] as u64);
    fixture.scene.feedback_reference_per_triangle = true;
    let reference = render_and_read(fixture, device, queue, viewport, scissor)?;
    assert_eq!(
        receipt(fixture),
        after,
        "independent per-triangle feedback oracle bypasses the collector"
    );
    fixture.scene.feedback_reference_per_triangle = false;
    assert_eq!(
        actual, reference,
        "every stored RGBA sample and resolved pixel"
    );
    assert_touched_and_untouched(&actual.0, fixture.samples);
    Ok(actual)
}

#[test]
#[ignore = "requires qualified GPU and LYCORIS_ORDERED_ALPHA=1; requests PRIMITIVE_INDEX and proves actual grouped draws"]
fn ordered_alpha_grouped_collector_keeps_bindings_rebases_and_batch_ordinals() -> TestResult {
    let mut fallback = Vec::new();
    for enabled in [false, true] {
        let (device, queue, admission) = grouped_gpu(enabled)?;
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        for (sample_case, samples) in [1, 4].into_iter().enumerate() {
            let mut fixture = Fixture::new(&admission, samples)?;
            let main = [
                [0.75, 0.0, 0.0, 0.125],
                [0.0, 0.875, 0.0, -0.0625],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ];
            let sub = [
                [0.625, 0.0, 0.0, -0.25],
                [0.0, 0.75, 0.0, 0.125],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ];
            // Batch0: 9+8 share one draw across a real package boundary, then
            // material changes at ordinal17. Batch1: camera changes at2, cull
            // at17, depth-write at21. Batch2 restarts from local ordinal0.
            let counts = [9, 8, 27, 2, 15, 4, 23, 8];
            let submissions: Vec<_> = counts
                .into_iter()
                .enumerate()
                .map(|(item, count)| {
                    let primitives: Vec<_> = (0..count)
                        .map(|index| {
                            let mut points = [[-0.83, -0.77], [0.79, -0.71], [-0.47, 0.87]];
                            // Keep all 96 triangles front-facing under both supported
                            // winding conventions; the next test owns raster holes.
                            if front_face() == wgpu::FrontFace::Cw {
                                points.swap(1, 2);
                            }
                            Primitive {
                                colour: [
                                    31 + (item * 19 + index % 13) as u8,
                                    173,
                                    87,
                                    3 + index as u8 % 7,
                                ],
                                depth: if item == 6 { 0.25 } else { 0.5 },
                                points,
                            }
                        })
                        .collect();
                    draw(
                        BlendMode::Alpha,
                        item == 6,
                        AlphaTestPolicy::Off,
                        &primitives,
                    )
                })
                .collect();
            fixture.install_at(&device, &queue, &submissions, 21, main)?;
            let image = lycoris_formats::fis::RgbaImage {
                dimensions: [1, 1],
                pixels: vec![[64, 128, 192, 128]],
                alpha: lycoris_formats::fis::AlphaScale::GsStored,
            };
            let coloured = fixture.scene.materials.upload_console(
                &device,
                &queue,
                &image,
                materials::AddressMode::Repeat,
            )?;
            assert_ne!(coloured, 0);
            for (index, item) in fixture.scene.items.iter_mut().enumerate() {
                item.key.textured = true;
                item.key.cull = if matches!(index, 5 | 6) {
                    Cull::Back
                } else {
                    Cull::None
                };
                item.material = if (2..7).contains(&index) { coloured } else { 0 };
                let flags = item.key.shader_flags(AlphaTestPolicy::Off);
                let bytes = &mut fixture.scene.builds[0].vertex_bytes[item.vertex_base
                    * VERTEX_STRIDE_BYTES
                    ..(item.vertex_base + item.vertex_count) * VERTEX_STRIDE_BYTES];
                for vertex in bytes.chunks_exact_mut(VERTEX_STRIDE_BYTES) {
                    vertex[24..28].copy_from_slice(&flags.to_le_bytes());
                }
            }
            fixture.scene.builds[0]
                .items
                .clone_from(&fixture.scene.items);
            queue.write_buffer(
                &fixture.scene.vertices,
                0,
                &fixture.scene.builds[0].vertex_bytes,
            );
            fixture.scene.sub_camera = Some(lycoris_render::view::ordinary_sub_camera([64, 64])?);
            for index in 4..7 {
                fixture.scene.list.items[index].screen_locked = true;
            }
            fixture.scene.clip.get_mut().sub_camera_clip_rows = Some(sub);
            upload_camera(&queue, &fixture.scene.sub_camera_buffer, sub);
            split_alpha_discard_fixture_packages(&mut fixture);
            let actual = compare_grouped_reference(
                &mut fixture,
                &device,
                &queue,
                Some([7, 9, 48, 44]),
                Some([13, 16, 34, 30]),
                [1, 3, 96],
                if enabled { 7 } else { 96 },
            )?;
            if enabled {
                assert_eq!(
                    actual, fallback[sample_case],
                    "grouped and feature-absent collectors"
                );
            } else {
                fallback.push(actual);
            }
        }
        end_validation(validation)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires qualified GPU and LYCORIS_ORDERED_ALPHA=1; primitive IDs retain clipped, culled and degenerate holes"]
fn ordered_alpha_grouped_collector_preserves_clipped_and_culled_primitive_ids() -> TestResult {
    let mut fallback = Vec::new();
    for enabled in [false, true] {
        let (device, queue, admission) = grouped_gpu(enabled)?;
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut case = 0;
        for samples in [1, 4] {
            for uncertain_w in [false, true] {
                let mut fixture = Fixture::new(&admission, samples)?;
                let primitives: Vec<_> = (0..90)
                    .map(|index| Primitive {
                        colour: [
                            31 + index as u8,
                            173 - index as u8,
                            93,
                            ALPHAS[index % ALPHAS.len()],
                        ],
                        depth: 0.5,
                        points: [[-0.81, -0.74], [0.78, -0.67], [-0.51, 0.83]],
                    })
                    .collect();
                let mut camera = IDENTITY;
                if uncertain_w {
                    camera[2] = [0.0, 0.0, 0.0, 0.1];
                    camera[3] = [0.0, 0.0, 1.0, 0.0];
                }
                fixture.install_at(
                    &device,
                    &queue,
                    &[draw(
                        BlendMode::Alpha,
                        false,
                        AlphaTestPolicy::Off,
                        &primitives,
                    )],
                    15,
                    camera,
                )?;
                fixture.scene.items[0].key.cull = Cull::Back;
                fixture.scene.builds[0].items[0].key.cull = Cull::Back;
                for index in 0..90 {
                    let good_z = if uncertain_w { 1.0 } else { 0.5 };
                    let mut points = primitives[index].points.map(|xy| [xy[0], xy[1], good_z]);
                    match index % 8 {
                        1 => points.swap(1, 2),
                        2 => points.fill([0.0, 0.0, good_z]),
                        3 => {
                            for point in &mut points {
                                point[2] = -1.0;
                            }
                        }
                        4 => points[0][2] = -0.25,
                        5 => {
                            for point in &mut points {
                                point[0] += 4.0;
                            }
                        }
                        6 => {
                            points.swap(1, 2);
                            points[1][2] = -0.25;
                        }
                        7 => {
                            for point in &mut points {
                                point[2] = if uncertain_w { 0.05 } else { 2.0 };
                            }
                        }
                        _ => {}
                    }
                    for (corner, point) in points.into_iter().enumerate() {
                        let vertex_index = index * 3 + corner;
                        fixture.scene.positions[vertex_index] = point;
                        fixture.scene.builds[0].positions[vertex_index] = point;
                        let start = vertex_index * VERTEX_STRIDE_BYTES;
                        let vertex = &mut fixture.scene.builds[0].vertex_bytes
                            [start..start + VERTEX_STRIDE_BYTES];
                        for (lane, value) in point.into_iter().enumerate() {
                            vertex[lane * 4..lane * 4 + 4].copy_from_slice(&value.to_le_bytes());
                        }
                        // Distinct metadata beside raster holes also catches
                        // wrong source-slot/FBA lookup after a clipped primitive.
                        let flags = if index % 2 == 0 {
                            FLAG_FRAMEBUFFER_ALPHA
                        } else {
                            0
                        };
                        vertex[24..28].copy_from_slice(&flags.to_le_bytes());
                    }
                }
                queue.write_buffer(
                    &fixture.scene.vertices,
                    0,
                    &fixture.scene.builds[0].vertex_bytes,
                );
                // Real indexed meshes may reuse the same vertex triplet in
                // several primitives, including across a batch boundary. Its
                // ordinal must come from the primitive, not cached VS output.
                let state = fixture.scene.clip.get_mut();
                for (triangle, original) in [(8, 0), (9, 1), (45, 0), (46, 1), (89, 1)] {
                    let indices: [u32; 3] =
                        state.output[original * 3..original * 3 + 3].try_into()?;
                    state.output[triangle * 3..triangle * 3 + 3].copy_from_slice(&indices);
                }
                let index_bytes: Vec<_> = std::iter::repeat_n(0u32, state.index_base)
                    .chain(state.output.iter().copied())
                    .flat_map(u32::to_le_bytes)
                    .collect();
                fixture.scene.indices =
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("grouped collector shared/rebased indices"),
                        contents: &index_bytes,
                        usage: wgpu::BufferUsages::INDEX,
                    });
                // Admit the full authored sequence, including fully clipped or
                // degenerate primitives; their absence must not renumber later
                // fragments inside the single indexed hardware draw.
                fixture.scene.clip.get_mut().clip_rows = None;
                let actual = compare_grouped_reference(
                    &mut fixture,
                    &device,
                    &queue,
                    Some([5, 7, 52, 48]),
                    Some([11, 13, 40, 36]),
                    [1, 3, 90],
                    if enabled { 3 } else { 90 },
                )?;
                if enabled {
                    assert_eq!(actual, fallback[case]);
                } else {
                    fallback.push(actual);
                }
                case += 1;
            }
        }
        end_validation(validation)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires qualified GPU and LYCORIS_ORDERED_ALPHA=1; actual alpha-zero omission leaves nonconsecutive index runs"]
fn ordered_alpha_grouped_collector_stops_at_omitted_triangle_index_gaps() -> TestResult {
    let mut fallback = Vec::new();
    for enabled in [false, true] {
        let (device, queue, admission) = grouped_gpu(enabled)?;
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        for (case, samples) in [1, 4].into_iter().enumerate() {
            let mut fixture = Fixture::new(&admission, samples)?;
            let primitives: Vec<_> = (0..12)
                .map(|index| Primitive {
                    colour: [
                        43 + index as u8 * 11,
                        71,
                        137,
                        if matches!(index, 4 | 9) { 0 } else { 7 },
                    ],
                    depth: 0.5,
                    points: [[-0.83, -0.77], [0.79, -0.71], [-0.47, 0.87]],
                })
                .collect();
            fixture.install_at(
                &device,
                &queue,
                &[draw(
                    BlendMode::Alpha,
                    false,
                    AlphaTestPolicy::DominantGreaterZero,
                    &primitives,
                )],
                18,
                IDENTITY,
            )?;
            let actual = compare_grouped_reference(
                &mut fixture,
                &device,
                &queue,
                None,
                None,
                [1, 1, 10],
                if enabled { 3 } else { 10 },
            )?;
            if enabled {
                assert_eq!(actual, fallback[case]);
            } else {
                fallback.push(actual);
            }
        }
        end_validation(validation)?;
    }
    Ok(())
}
