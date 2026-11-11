//! Rasterized stencil contract for the volume and threshold passes.
use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu;

pub fn counter_state() -> wgpu::DepthStencilState {
    let face = |pass_op| wgpu::StencilFaceState {
        compare: wgpu::CompareFunction::Always,
        fail_op: wgpu::StencilOperation::Keep,
        depth_fail_op: wgpu::StencilOperation::Keep,
        pass_op,
    };
    wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Depth24PlusStencil8,
        depth_write_enabled: Some(false),
        // GS `ZTST = 3` (GREATER) with larger-is-nearer depth; this pass's depth
        // increases away from the camera, so the strict comparison is `Less`.
        // `LYCORIS_SHADOW_PROBE=legacy-depth` restores the earlier `LessEqual`
        // so the law's before/after pair comes out of one build.
        depth_compare: Some(if crate::shadow_pass::probe().legacy_depth {
            wgpu::CompareFunction::LessEqual
        } else {
            wgpu::CompareFunction::Less
        }),
        stencil: wgpu::StencilState {
            front: face(wgpu::StencilOperation::IncrementWrap),
            back: face(wgpu::StencilOperation::DecrementWrap),
            read_mask: 15,
            write_mask: 15,
        },
        bias: Default::default(),
    }
}

pub fn resolve_state() -> wgpu::DepthStencilState {
    let face = wgpu::StencilFaceState {
        // Wgpu compares reference against stored stencil: 8 <= (counter & 15).
        compare: wgpu::CompareFunction::LessEqual,
        fail_op: wgpu::StencilOperation::Keep,
        depth_fail_op: wgpu::StencilOperation::Keep,
        pass_op: wgpu::StencilOperation::Keep,
    };
    wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Depth24PlusStencil8,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::Always),
        stencil: wgpu::StencilState {
            front: face,
            back: face,
            read_mask: 15,
            write_mask: 0,
        },
        bias: Default::default(),
    }
}

pub fn check(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<(), Box<dyn std::error::Error>> {
    for samples in [4, 1] {
        check_at(device, queue, samples)?;
        check_carried_copy(device, queue, samples)?;
    }
    Ok(())
}

/// The carry rectangle draws the same picture as a whole-target copy.
///
/// Each batch of an ordered shadow pass copies the previous colour into the slot
/// it writes, because it reads that colour as a texture. It used to copy the
/// **whole** target every time, at sample frequency; it now copies only the
/// rectangle the previous batch's resolve could have written
/// (`shadow_pass::carry_rect`), which is a claim about pixels and is measured
/// here rather than asserted: one scene of overlapping and disjoint volumes is
/// encoded twice into two separate resolved targets, and the two readbacks must
/// be **equal byte for byte**.
///
/// The seeded colour varies per pixel, so a copy that missed a pixel shows up;
/// the batches carry different colours and alphas, so the ping-pong order
/// matters; and the volumes' rectangles are deliberately a mixture, so the
/// carried rectangle is sometimes small, sometimes the whole target and
/// sometimes empty. The batches' setups and phases mix as a scene's do, so
/// the prime, publish and resolve a settled batch trims
/// (`shadow_pass::Settled`) are compared too.
pub fn check_carried_copy(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    samples: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let colour_resolve = crate::shadow_resolve::ShadowResolve::new(device, samples);
    check_carried_copy_with(device, queue, samples, &colour_resolve, true)
}

/// [`check_carried_copy`] with `colour_resolve` drawing both pictures. A pass
/// with the fetched pipelines draws the carried one in its single pass
/// (`shadow_fetch`), so this is what admits that pass on a device. `report`
/// prints the counts and holds the volume draws to the fixture's own totals.
pub fn check_carried_copy_with(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    samples: u32,
    colour_resolve: &crate::shadow_resolve::ShadowResolve,
    report: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    const SIDE: u32 = 64;
    let seed_source = r#"
@vertex fn seed_vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let points = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(points[index], 0.5, 1.);
}
@fragment fn seed_colour(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let x = u32(at.x);
    let y = u32(at.y);
    return vec4<f32>(f32((x * 7u) % 251u), f32((y * 13u) % 241u), f32((x + y) % 199u), 128.) / 255.;
}
"#;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("carried copy fixture seed"),
        source: wgpu::ShaderSource::Wgsl(seed_source.into()),
    });
    let mut seed_state = resolve_state();
    seed_state.stencil.front.compare = wgpu::CompareFunction::Always;
    seed_state.stencil.back.compare = wgpu::CompareFunction::Always;
    let seed = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("carried copy fixture seed"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("seed_vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("seed_colour"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: Some(seed_state),
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    });
    let texture = |format, sample_count, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("carried copy fixture"),
            size: wgpu::Extent3d {
                width: SIDE,
                height: SIDE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    let slot_zero = texture(wgpu::TextureFormat::Rgba8Unorm, samples, attachment);
    let slot_one = texture(wgpu::TextureFormat::Rgba8Unorm, samples, attachment);
    let depth = texture(
        wgpu::TextureFormat::Depth24PlusStencil8,
        samples,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let resolved = |_| {
        texture(
            wgpu::TextureFormat::Rgba8Unorm,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        )
    };
    let outputs = [resolved(0), resolved(1)];
    let views = [
        slot_zero.create_view(&Default::default()),
        slot_one.create_view(&Default::default()),
    ];
    let depth_view = depth.create_view(&Default::default());
    let output_views = [
        outputs[0].create_view(&Default::default()),
        outputs[1].create_view(&Default::default()),
    ];
    let volume_pass = crate::shadow_volume::ShadowVolume::new(device, samples);
    let reference_volume_pass = volume_pass.sliced_reference();
    // Volumes at four screen positions: two that overlap, one disjoint from
    // both, and one off to the side. World space is NDC here, so a triangle's
    // coordinates are its own screen extent.
    let flatten = lycoris_assets::shadow::flatten_matrix(
        lycoris_assets::shadow::Light::Directional([0., 0., 1.]),
        [0., 0., 1., -0.75],
    )?;
    // World space is NDC apart from the Y reflection every path in this
    // workspace applies (`check_at`'s own clip rows negate Y too): it is what
    // makes a counter-clockwise source triangle's near cap the **front** face
    // the counter increments on.
    let clip = [
        [1., 0., 0., 0.],
        [0., -1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let corners = [
        (-0.9f32, -0.1f32),
        (-0.5, 0.3),
        (0.2, -0.8),
        (0.55, 0.15),
        (-0.95, 0.6),
    ];
    let mut submissions = Vec::new();
    let mut arena_vertices = Vec::new();
    submissions.try_reserve_exact(corners.len())?;
    for (x, y) in corners {
        let vertices = lycoris_assets::shadow::volume_vertices(
            &[[x, y, 0.25], [x + 0.35, y, 0.25], [x + 0.17, y + 0.4, 0.25]],
            &[[0, 1, 2]],
            &flatten,
            1,
        )?;
        submissions.push(
            volume_pass
                .upload(device, &vertices, &clip, 24)?
                .ok_or("carried copy fixture produced no volume")?,
        );
        arena_vertices.push(vertices);
    }
    let mut arena = volume_pass.retained(device);
    let keys: Vec<_> = (0..corners.len())
        .map(|caster| crate::shadow_volume::VolumeKey {
            caster,
            light: 0,
            repeat: 0,
        })
        .collect();
    // Duplicate keys intentionally select the existing independent-buffer
    // semantics used by the legacy measurement switch.
    arena.begin(queue, &clip)?;
    arena.retain_many(
        device,
        queue,
        &[
            crate::shadow_volume::VolumeInput {
                key: keys[0],
                identity: 0,
                vertices: &arena_vertices[0],
                max_vertices: 24,
            },
            crate::shadow_volume::VolumeInput {
                key: keys[0],
                identity: 1,
                vertices: &arena_vertices[1],
                max_vertices: 24,
            },
        ],
    )?;
    arena.end();
    assert_eq!(arena.stats.frame_initializations, 1);
    assert_eq!(arena.stats.frame_write_calls, 1);
    // Exercise initial allocation, unchanged contents, partial rewrite, growth,
    // reordered ranges, eviction and restoration before comparing real pixels.
    for phase in 0..7 {
        let mut vertices = arena_vertices.clone();
        if phase == 2 {
            vertices[2][0][0] += 0.125;
        }
        if phase == 3 {
            vertices[2].extend_from_slice(&arena_vertices[2]);
        }
        let order: Vec<_> = match phase {
            4 => (0..keys.len()).rev().collect(),
            5 => (0..keys.len() - 1).collect(),
            _ => (0..keys.len()).collect(),
        };
        let inputs: Vec<_> = order
            .iter()
            .map(|&index| crate::shadow_volume::VolumeInput {
                key: keys[index],
                identity: if index == 2 && (phase == 2 || phase == 3) {
                    phase
                } else {
                    0
                },
                vertices: &vertices[index],
                max_vertices: 48,
            })
            .collect();
        arena.begin(queue, &clip)?;
        arena.retain_many(device, queue, &inputs)?;
        arena.end();
        #[cfg(test)]
        arena.check_arena_bytes(&inputs)?;
        assert_eq!(arena.stats.frame_write_calls, u64::from(phase != 1));
        assert_eq!(arena.stats.frame_initializations, 0);
        if phase == 1 {
            assert_eq!(arena.stats.frame_changed, 0);
        }
        if phase == 2 {
            assert_eq!(arena.stats.frame_changed, 1);
        }
    }
    // Keep four adversarial volumes in the batch list even when no sample can
    // survive clipping: outside XY, outside near Z and wholly behind W. The
    // fourth crosses W and must retain its conservative whole-target scissor.
    for (vertices, rows) in [
        (
            vec![[2.0, 0.0, 0.25], [2.4, 0.0, 0.25], [2.2, 0.4, 0.25]],
            clip,
        ),
        (
            vec![[-0.2, -0.2, -2.0], [0.2, -0.2, -2.0], [0.0, 0.2, -2.0]],
            clip,
        ),
        (
            vec![[-2.0, -2.0, 0.25], [2.0, -2.0, 0.25], [0.0, 2.0, 0.25]],
            [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, -1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, -1.0],
            ],
        ),
        (
            vec![[-0.2, -0.2, -0.25], [0.2, -0.2, 0.75], [0.0, 0.2, 0.75]],
            [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, -1.0, 0.0, 0.0],
                [0.0, 0.0, 0.25, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
        ),
        // A volume that straddles a **real** near plane: `w = z` and the near
        // plane is `z = 0.5`, so one vertex is behind the eye and the part the
        // rasteriser keeps is bounded by the near-clipped triangle rather than
        // by the whole target. The reference pass below runs with no scissor at
        // all, so this member is what says the tighter rectangle drops nothing.
        (
            vec![[0.02, 0.02, -0.2], [0.6, 0.0, 2.0], [0.0, 0.6, 2.0]],
            [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, -1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, -0.5],
                [0.0, 0.0, 1.0, 0.0],
            ],
        ),
    ] {
        submissions.push(
            volume_pass
                .upload(device, &vertices, &rows, 24)?
                .ok_or("clip fixture produced no submission")?,
        );
    }
    for submission in &submissions[5..8] {
        if !submission
            .scissor(SIDE, SIDE)
            .is_some_and(|rect| rect[2] == 0 || rect[3] == 0)
        {
            return Err("fully clipped fixture volume did not get an empty scissor".into());
        }
    }
    // The W-crossing member keeps the whole target: its near plane coincides
    // with `w = 0`, so nothing survives the clip with a usable projection.
    if submissions[8].scissor(SIDE, SIDE).is_some() {
        return Err("the W-crossing fixture volume must keep the whole target".into());
    }
    // The near-plane-crossing member does not: it gets the extent of the part
    // the rasteriser keeps, which is a real rectangle covering neither the whole
    // target nor nothing at all.
    match submissions[9].scissor(SIDE, SIDE) {
        Some(rect) if rect[2] > 0 && rect[3] > 0 && (rect[2] < SIDE || rect[3] < SIDE) => {}
        // The measurement switch's reading is the old whole-target fallback.
        None if crate::shadow_pass::probe().legacy_bounds => {}
        other => {
            return Err(format!(
                "a near-plane-crossing volume must get its near-clipped extent, not {other:?}"
            )
            .into());
        }
    }
    let setup = lycoris_assets::shadow::CounterSetup {
        destination_alpha_test: false,
        prime_seven: true,
    };
    // Five batches, so the ping-pong runs through both slots several times and
    // the last batch is reached from each parity across the two sample counts.
    let mut members: Vec<Vec<&crate::shadow_volume::VolumeSubmission>> = vec![
        vec![&submissions[0]],
        vec![
            &submissions[1],
            &submissions[3],
            &submissions[0],
            &submissions[8],
            &submissions[2],
        ],
        vec![&submissions[2]],
        vec![&submissions[4]],
        vec![&submissions[0], &submissions[2]],
    ];
    for submission in &submissions[5..] {
        members.push(vec![submission]);
    }
    let mut arena_members = Vec::new();
    for indices in [&[0][..], &[1, 3], &[2], &[4], &[0, 2]] {
        let mut group = Vec::new();
        for &index in indices {
            group.push(
                arena
                    .get(keys[index])
                    .ok_or("missing arena fixture volume")?,
            );
        }
        arena_members.push(group);
    }
    for submission in &submissions[5..] {
        arena_members.push(vec![submission]);
    }
    // One batch changes arena -> independent buffer -> different transform ->
    // arena again, so state reuse cannot assume every member shares resources.
    arena_members[1] = vec![
        arena.get(keys[1]).ok_or("missing mixed arena volume")?,
        arena.get(keys[3]).ok_or("missing mixed arena volume")?,
        &submissions[0],
        &submissions[8],
        arena.get(keys[2]).ok_or("missing mixed arena volume")?,
    ];
    let colours = [
        ([19u8, 51, 43], 64u8),
        ([200, 30, 90], 32),
        ([19, 51, 43], 128),
        ([10, 200, 60], 16),
        ([19, 51, 43], 64),
        ([10, 20, 30], 64),
        ([40, 50, 60], 64),
        ([70, 80, 90], 64),
        ([90, 40, 10], 64),
        ([15, 100, 120], 48),
    ];
    // Scenes follow a seven-primed phase with phases that prime from the
    // alpha it published, and some phases only count; a destination-alpha
    // test primes to a value the settled trim must refuse. It comes early,
    // and the whole-target volume (batch eight) only follows on, so no later
    // phase rewrites every alpha and a stale byte reaches the readback.
    let phase_of = |index: usize| {
        let (setup, resolve_colour) = match index {
            1 => (
                lycoris_assets::shadow::CounterSetup {
                    destination_alpha_test: true,
                    prime_seven: false,
                },
                true,
            ),
            3 | 5 | 7 | 8 => (
                lycoris_assets::shadow::CounterSetup {
                    destination_alpha_test: false,
                    prime_seven: false,
                },
                true,
            ),
            _ => (setup, index % 4 != 2),
        };
        let phase = crate::shadow_pass::ShadowPhase {
            resolve_colour,
            framebuffer_alpha_msb: false,
        };
        (setup, phase)
    };
    let mut batches = Vec::new();
    batches.try_reserve_exact(members.len())?;
    for (index, (group, (rgb, alpha))) in members.iter().zip(colours).enumerate() {
        let (setup, phase) = phase_of(index);
        batches.push(crate::shadow_pass::SceneBatch {
            phase,
            volumes: group.as_slice(),
            rgb,
            alpha,
            setup,
        });
    }
    let arena_batches: Vec<_> = arena_members
        .iter()
        .zip(colours)
        .enumerate()
        .map(|(index, (group, (rgb, alpha)))| {
            let (setup, phase) = phase_of(index);
            crate::shadow_pass::SceneBatch {
                phase,
                volumes: group.as_slice(),
                rgb,
                alpha,
                setup,
            }
        })
        .collect();
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("carried copy readback"),
        size: u64::from(SIDE) * u64::from(SIDE) * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    // A batch that must rewrite every alpha, last, behind small volumes only:
    // the layout above ends on whole-target volumes, which rewrite it anyway.
    let small_members = [
        [&submissions[0]],
        [&submissions[2]],
        [&submissions[4]],
        [&submissions[1]],
    ];
    let follow = lycoris_assets::shadow::CounterSetup {
        destination_alpha_test: false,
        prime_seven: false,
    };
    let tested = lycoris_assets::shadow::CounterSetup {
        destination_alpha_test: true,
        prime_seven: false,
    };
    let small: Vec<_> = small_members
        .iter()
        .zip([setup, follow, setup, tested])
        .zip(colours)
        .map(
            |((group, setup), (rgb, alpha))| crate::shadow_pass::SceneBatch {
                phase: crate::shadow_pass::ShadowPhase::COLOUR,
                volumes: group.as_slice(),
                rgb,
                alpha,
                setup,
            },
        )
        .collect();
    for (layout, (reference_batches, carried_batches)) in
        [(&batches, &arena_batches), (&small, &small)]
            .into_iter()
            .enumerate()
    {
        let mut pictures: Vec<Vec<u8>> = Vec::new();
        pictures.try_reserve_exact(2)?;
        for (index, whole_target_copy) in [false, true].into_iter().enumerate() {
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                // The receiver: a per-pixel colour in slot zero and a depth the
                // volumes' 0.25..0.75 span straddles, so every one of them counts.
                let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("carried copy fixture receiver"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &views[0],
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0.5),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0),
                            store: wgpu::StoreOp::Store,
                        }),
                    }),
                    ..Default::default()
                });
                pass.set_pipeline(&seed);
                pass.set_stencil_reference(0);
                pass.draw(0..3, 0..1);
            }
            crate::shadow_pass::encode_scene_slots(
                device,
                &mut encoder,
                &colour_resolve,
                if whole_target_copy {
                    &reference_volume_pass
                } else {
                    &volume_pass
                },
                crate::shadow_pass::SceneTargets {
                    scissor: None,
                    colour: [&views[0], &views[1]],
                    resolved: &output_views[index],
                    depth: &depth_view,
                    // The reference disables ALL scissors, so the comparison
                    // independently validates clipping rejection and bounds, as
                    // well as the carried-copy optimization.
                    viewport: (!whole_target_copy).then_some([SIDE, SIDE]),
                    samples,
                    bindings: None,
                    whole_target_copy,
                },
                if whole_target_copy {
                    reference_batches
                } else {
                    carried_batches
                },
                16,
            )?;
            let commands = if whole_target_copy {
                reference_volume_pass.draw_stats()
            } else {
                volume_pass.draw_stats()
            };
            if layout != 0 || !report {
            } else if whole_target_copy {
                assert_eq!(commands.draw_calls, 15);
                assert_eq!(commands.empty_scissors, 0);
                assert_eq!(commands.pipeline_sets, commands.draw_calls);
                assert_eq!(commands.transform_sets, commands.draw_calls);
                assert_eq!(commands.vertex_sets, commands.draw_calls);
            } else {
                assert_eq!(commands.draw_calls, 12);
                assert_eq!(commands.empty_scissors, 3);
                assert_eq!(commands.pipeline_sets, 7);
                assert_eq!(commands.transform_sets, 10);
                assert_eq!(commands.vertex_sets, 10);
            }
            if report {
                println!("Shadow volume commands reference={whole_target_copy}: {commands:?}");
            }
            encoder.copy_texture_to_buffer(
                outputs[index].as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(SIDE * 4),
                        rows_per_image: None,
                    },
                },
                outputs[index].size(),
            );
            queue.submit([encoder.finish()]);
            let (sender, receiver) = std::sync::mpsc::channel();
            readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = sender.send(result);
                });
            device.poll(wgpu::PollType::wait_indefinitely())?;
            receiver.recv()??;
            let mapped = readback.slice(..).get_mapped_range()?;
            let mut picture = Vec::new();
            picture.try_reserve_exact(mapped.len())?;
            picture.extend_from_slice(&mapped);
            drop(mapped);
            readback.unmap();
            pictures.push(picture);
        }
        let [carried, whole] = pictures.as_slice() else {
            return Err("carried copy fixture produced the wrong number of pictures".into());
        };
        let differing = carried
            .as_chunks::<4>()
            .0
            .iter()
            .zip(whole.as_chunks::<4>().0)
            .filter(|(a, b)| a != b)
            .count();
        if differing != 0 {
            return Err(format!(
                "the carried copy differs from a whole-target copy on {differing} of {} pixels at \
                 {samples}x in layout {layout}",
                SIDE * SIDE
            )
            .into());
        }
        // A fixture that darkened nothing would compare two copies of the receiver
        // and prove nothing, so the shadow has to be visible in it.
        let side = SIDE as usize;
        let shadowed = carried
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(index, pixel)| {
                let (x, y) = (index % side, index / side);
                let seeded = [(x * 7) % 251, (y * 13) % 241, (x + y) % 199];
                pixel[..3]
                    .iter()
                    .zip(seeded)
                    .any(|(value, expected)| usize::from(*value) != expected)
            })
            .count();
        if shadowed == 0 {
            return Err(format!(
                "the carried copy fixture darkened no pixel at {samples}x, so it compares nothing"
            )
            .into());
        }
        if report {
            println!(
                "Shadow carried copy at {samples}x, layout {layout}: {} batches, {shadowed} of \
                 {} pixels darkened, 0 differing from unscissored whole-target rendering",
                carried_batches.len(),
                SIDE * SIDE
            );
        }
    }
    Ok(())
}

/// The mean of one channel over `samples` sample values, as the hardware's
/// UNORM resolve produces it. A non-integer mean would make the exact
/// comparisons below meaningless, so it is refused rather than rounded.
fn sample_mean(values: &[u32]) -> Result<u8, Box<dyn std::error::Error>> {
    let total: u32 = values.iter().sum();
    let count = u32::try_from(values.len())?;
    if count == 0 || !total.is_multiple_of(count) {
        return Err(format!("sample mean {total}/{count} is not a whole byte").into());
    }
    Ok(u8::try_from(total / count)?)
}

#[allow(clippy::too_many_lines)]
pub fn check_at(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    samples: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let multisampled = samples > 1;
    let fixture_source = crate::shadow_resolve::sample_frequency_source(
        r#"
@fragment fn source_colour(@builtin(position) at: vec4<f32> SHADOW_SAMPLE_PARAM) -> @location(0) vec4<f32> {
    let which = u32(SHADOW_SAMPLE_INDEX);
    return vec4<f32>(f32(96u + which * 32u), 160., f32(192u - which * 32u), f32(32u + which * 32u)) / 255.;
}
@vertex fn vertex(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> @builtin(position) vec4<f32> {
    let points = array<vec2<f32>,3>(vec2(-1.,-1.),vec2(3.,-1.),vec2(-1.,3.));
    var index = vertex;
    if (instance & 128u) != 0u && vertex != 0u { index = 3u-vertex; }
    return vec4(points[index],select(0.25,0.75,(instance & 256u) != 0u),1.);
}
@fragment fn fragment() -> @location(0) vec4<f32> { return vec4(1.); }
"#,
        samples,
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("shadow raster fixture"),
        source: wgpu::ShaderSource::Wgsl(
            format!(
                "{}\n{}",
                include_str!("shadow_counter.wgsl"),
                fixture_source
            )
            .into(),
        ),
    });
    let pipeline = |state, writes, fragment| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow stencil fixture"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: writes,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                front_face: wgpu::FrontFace::Ccw,
                ..Default::default()
            },
            depth_stencil: Some(state),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        })
    };
    let volume = pipeline(counter_state(), wgpu::ColorWrites::empty(), "fragment");
    let generated_volume = crate::shadow_volume::ShadowVolume::new(device, samples);
    let resolve = pipeline(resolve_state(), wgpu::ColorWrites::ALL, "fragment");
    let mut always = resolve_state();
    always.stencil.front.compare = wgpu::CompareFunction::Always;
    always.stencil.back.compare = wgpu::CompareFunction::Always;
    let source_pipeline = pipeline(always.clone(), wgpu::ColorWrites::ALL, "source_colour");
    let colour_resolve = crate::shadow_resolve::ShadowResolve::new(device, samples);
    let flatten = lycoris_assets::shadow::flatten_matrix(
        lycoris_assets::shadow::Light::Directional([0., 0., 1.]),
        [0., 0., 1., -0.75],
    )?;
    let generated = lycoris_assets::shadow::volume_vertices(
        &[[-0.75, -0.75, 0.25], [0.75, -0.75, 0.25], [0., 0.75, 0.25]],
        &[[0, 1, 2]],
        &flatten,
        1,
    )?;
    // Nonidentity world coordinates exercise uniform row order, translation,
    // scale and Y reflection while retaining the established raster oracle.
    let world_vertices: Vec<_> = generated
        .iter()
        .map(|p| [p[0] * 2. + 10., p[1] * 3. - 7., p[2] * 4. + 2.])
        .collect();
    let world_to_clip = [
        [0.5, 0., 0., -5.],
        [0., -1. / 3., 0., -7. / 3.],
        [0., 0., 0.25, -0.5],
        [0., 0., 0., 1.],
    ];
    let submission = generated_volume
        .upload(device, &world_vertices, &world_to_clip, 24)?
        .ok_or("missing generated volume")?;
    if generated_volume
        .upload(device, &[], &world_to_clip, 24)?
        .is_some()
        || generated_volume
            .upload(device, &world_vertices, &world_to_clip, 23)
            .is_ok()
        || generated_volume
            .upload(device, &world_vertices[..23], &world_to_clip, 24)
            .is_ok()
    {
        return Err("volume upload bounds contract failed".into());
    }
    let mut invalid_transform = world_to_clip;
    invalid_transform[0][0] = f32::NAN;
    if generated_volume
        .upload(device, &world_vertices, &invalid_transform, 24)
        .is_ok()
    {
        return Err("nonfinite volume transform accepted".into());
    }
    let texture = |format, sample_count, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow stencil fixture"),
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let msaa = texture(
        wgpu::TextureFormat::Rgba8Unorm,
        samples,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let color = texture(
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth = texture(
        wgpu::TextureFormat::Depth24PlusStencil8,
        samples,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let msaa_view = msaa.create_view(&Default::default());
    let destination = texture(
        wgpu::TextureFormat::Rgba8Unorm,
        samples,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let destination_view = destination.create_view(&Default::default());
    let colour_bindings = [
        colour_resolve.bind(device, &destination_view, [19, 51, 43], 56)?,
        colour_resolve.bind(device, &destination_view, [19, 51, 43], 0)?,
        colour_resolve.bind(device, &destination_view, [19, 51, 43], 128)?,
    ];
    if colour_resolve
        .bind(device, &destination_view, [19, 51, 43], 129)
        .is_ok()
    {
        return Err("unsupported shadow alpha was accepted".into());
    }
    let color_view = color.create_view(&Default::default());
    let depth_view = depth.create_view(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stencil readback"),
        size: 64 * 64 * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut sample_destinations = Vec::new();
    sample_destinations.try_reserve_exact(samples as usize)?;
    let mut sample_alphas = Vec::new();
    sample_alphas.try_reserve_exact(samples as usize)?;
    for sample in 0..u8::try_from(samples)? {
        sample_destinations.push([96 + 32 * sample, 160, 192 - 32 * sample]);
        sample_alphas.push(32 + 32 * sample);
    }
    let mean_of = |values: &[[u8; 3]]| -> Result<[u8; 3], Box<dyn std::error::Error>> {
        let mut out = [0u8; 3];
        for (channel, slot) in out.iter_mut().enumerate() {
            let column: Vec<u32> = values
                .iter()
                .map(|value| u32::from(value[channel]))
                .collect();
            *slot = sample_mean(&column)?;
        }
        Ok(out)
    };
    let destination_mean = mean_of(&sample_destinations)?;
    let source_alpha_mean = sample_mean(
        &sample_alphas
            .iter()
            .map(|alpha| u32::from(*alpha))
            .collect::<Vec<_>>(),
    )?;
    let resolved_56: Vec<[u8; 3]> = sample_destinations
        .iter()
        .map(|destination| lycoris_assets::shadow::resolve_rgb([19, 51, 43], *destination, 56))
        .collect::<std::io::Result<_>>()?;
    let shadow_mean = mean_of(&resolved_56)?;
    // initial, front count, back count, depth-rejected front count, expected lit.
    let cases = [
        (7, 1, 0, 0, true),
        (7, 0, 1, 0, false),
        (7, 9, 0, 0, false),
        (7, 0, 8, 0, true),
        (7, 17, 0, 0, true),
        (7, 0, 0, 1, false),
        (15, 1, 0, 0, false),
        (0, 0, 1, 0, true),
        (7, 0, 0, 0, true),  // receiver inside the generated prism
        (7, 0, 0, 0, false), // receiver beyond both caps: entry and exit cancel
        (7, 0, 0, 0, false), // receiver before both caps
    ];
    let mut ran = 0usize;
    for run in 0..cases.len() * 12 {
        let mode = run / cases.len();
        if mode >= 8 && run % cases.len() < 8 {
            continue;
        }
        let colour = mode != 0;
        let binding_index = if mode >= 4 { 0 } else { mode.saturating_sub(1) };
        let setup = lycoris_assets::shadow::CounterSetup {
            destination_alpha_test: mode & 1 != 0,
            prime_seven: mode & 2 != 0,
        };
        let case = run % cases.len();
        let (initial, front, back, rejected, lit) = cases[case];
        let mut encoder = device.create_command_encoder(&Default::default());
        if colour {
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("distinct destination colour per MSAA sample"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &destination_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Discard,
                    }),
                }),
                ..Default::default()
            });
            pass.set_pipeline(&source_pipeline);
            pass.draw(0..3, 0..1);
        }
        if mode >= 4 && case >= 8 {
            // Seed receiver depth separately: the shared pass must Load it.
            {
                let _pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("receiver depth before shared shadow pass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(match case {
                                9 => 0.9,
                                10 => 0.1,
                                _ => 0.5,
                            }),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
            }
            // One sample has nothing to resolve, so the batch writes the
            // readback target itself unless a later batch will overwrite it.
            crate::shadow_pass::encode(
                &mut encoder,
                &colour_resolve,
                &generated_volume,
                crate::shadow_pass::Attachments {
                    scissor: None,
                    output: if multisampled || mode >= 8 {
                        &msaa_view
                    } else {
                        &color_view
                    },
                    resolve: multisampled.then_some(&color_view),
                    receiver_depth: &depth_view,
                    viewport: None,
                    carry: None,
                    settled: None,
                },
                crate::shadow_pass::Batch {
                    resolve_colour: true,
                    source: &colour_bindings[binding_index],
                    volumes: &[&submission],
                    setup,
                },
            );
            if mode >= 8 {
                // Alternate sample-frequency colour storage twice. The second
                // and third colours intentionally differ to expose reordering
                // and accidental rereads of the original receiver colour.
                crate::shadow_pass::encode_scene(
                    device,
                    &mut encoder,
                    &colour_resolve,
                    &generated_volume,
                    crate::shadow_pass::SceneTargets {
                        scissor: None,
                        colour: [&msaa_view, &destination_view],
                        resolved: &color_view,
                        depth: &depth_view,
                        viewport: None,
                        samples,
                        bindings: None,
                        whole_target_copy: false,
                    },
                    &[
                        crate::shadow_pass::SceneBatch {
                            phase: crate::shadow_pass::ShadowPhase::COLOUR,
                            volumes: &[&submission],
                            rgb: [180, 20, 90],
                            alpha: 80,
                            setup,
                        },
                        crate::shadow_pass::SceneBatch {
                            phase: crate::shadow_pass::ShadowPhase::COLOUR,
                            volumes: &[&submission],
                            rgb: [30, 210, 60],
                            alpha: 32,
                            setup,
                        },
                    ],
                    2,
                )?;
            }
        } else {
            let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("stencil count and resolve"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: if multisampled {
                        &msaa_view
                    } else {
                        &color_view
                    },
                    depth_slice: None,
                    resolve_target: multisampled.then_some(&color_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        // Multisampled, the resolve carries the picture out and
                        // the samples themselves are discarded. At one sample
                        // this attachment *is* the readback texture, so
                        // discarding it would leave undefined contents.
                        store: if multisampled {
                            wgpu::StoreOp::Discard
                        } else {
                            wgpu::StoreOp::Store
                        },
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(match case {
                            9 => 0.9,
                            10 => 0.1,
                            _ => 0.5,
                        }),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(initial),
                        store: wgpu::StoreOp::Discard,
                    }),
                }),
                ..Default::default()
            });
            if colour {
                colour_resolve.copy(&mut pass, &colour_bindings[binding_index]);
            }
            if mode >= 4 {
                colour_resolve.prime(&mut pass, &colour_bindings[binding_index], setup);
            }
            pass.set_pipeline(&volume);
            pass.draw(0..3, 0..front);
            pass.draw(0..3, 128..128 + back);
            pass.draw(0..3, 256..256 + rejected);
            if case >= 8 {
                generated_volume.draw(&mut pass, &submission, None);
            }
            if colour {
                colour_resolve.resolve(&mut pass, &colour_bindings[binding_index]);
            } else {
                pass.set_pipeline(&resolve);
                pass.set_stencil_reference(8);
                pass.draw(0..3, 0..1);
            }
        }
        encoder.copy_texture_to_buffer(
            color.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: None,
                },
            },
            color.size(),
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device.poll(wgpu::PollType::wait_indefinitely())?;
        receiver.recv()??;
        let data = readback.slice(..).get_mapped_range()?;
        let background = if colour { destination_mean } else { [0; 3] };
        let shadow = match mode {
            0 => [255; 3],
            1 => shadow_mean,
            2 => background,
            _ => [19, 51, 43],
        };
        let expected = if lit { shadow } else { background };

        // Independent GS sequence: each phase primes the actual previous
        // framebuffer alpha, counts geometry, then writes its source alpha on
        // a colour resolve. The isolated stencil cases do not publish counters.
        let primed_rgba = |inside: bool| -> std::io::Result<[f32; 4]> {
            let mut sum = [0.; 4];
            for sample in 0..u8::try_from(samples).map_err(std::io::Error::other)? {
                let mut rgb = [96 + 32 * sample, 160, 192 - 32 * sample];
                let mut written_alpha = 32 + 32 * sample;
                let phases = if mode >= 8 { 3 } else { 1 };
                for phase in 0..phases {
                    let mut counter = setup.prime(written_alpha);
                    for _ in 0..front + u32::from((case == 8 || case == 9) && inside) {
                        counter = lycoris_assets::shadow::counter_step(counter, true);
                    }
                    for _ in 0..back + u32::from(case == 9 && inside) {
                        counter = lycoris_assets::shadow::counter_step(counter, false);
                    }
                    let (colour, alpha) =
                        [([19, 51, 43], 56), ([180, 20, 90], 80), ([30, 210, 60], 32)][phase];
                    if mode >= 4 && case >= 8 {
                        written_alpha = counter;
                    }
                    if lycoris_assets::shadow::resolve_applies(counter) {
                        rgb = lycoris_assets::shadow::resolve_rgb(colour, rgb, alpha)?;
                        written_alpha = alpha;
                    }
                }
                for channel in 0..3 {
                    sum[channel] += f32::from(rgb[channel]) / samples as f32;
                }
                sum[3] += f32::from(written_alpha) / samples as f32;
            }
            Ok(sum)
        };
        let primed_inside = primed_rgba(true)?;
        let primed_outside = primed_rgba(false)?;
        let mut mixed = 0;
        let correct = data
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .all(|(index, pixel)| {
                if mode >= 4 {
                    let x = ((index % 64) as f32 + 0.5) / 32. - 1.;
                    let y = ((index / 64) as f32 + 0.5) / 32. - 1.;
                    let bottom = y + 0.75;
                    let slope = 0.75 - 2. * x.abs() - y;
                    let inside = bottom > 0.06 && slope > 0.06;
                    let outside = bottom < -0.06 || slope < -0.06;
                    if case == 8 && !inside && !outside {
                        return true;
                    }
                    let expected = if inside {
                        primed_inside
                    } else {
                        primed_outside
                    };
                    return (0..4).all(|channel| {
                        (f32::from(pixel[channel]) - expected[channel]).abs() <= 0.51
                    });
                }
                if case == 8 {
                    let x = ((index % 64) as f32 + 0.5) / 32. - 1.;
                    let y = ((index / 64) as f32 + 0.5) / 32. - 1.;
                    let bottom = y + 0.75;
                    let slope = 0.75 - 2. * x.abs() - y;
                    if pixel[..3] != background && pixel[..3] != shadow {
                        mixed += 1;
                    }

                    if bottom > 0.06 && slope > 0.06 {
                        return pixel[..3] == shadow
                            && (!colour || pixel[3] == [56, 0, 128][mode - 1]);
                    }
                    if bottom < -0.06 || slope < -0.06 {
                        return pixel[..3] == background
                            && (!colour || pixel[3] == source_alpha_mean);
                    }
                    return true;
                }
                pixel[..3] == expected
                    && (!colour
                        || pixel[3]
                            == if lit {
                                [56, 0, 128][mode - 1]
                            } else {
                                source_alpha_mean
                            })
            });

        if !correct {
            let chunks = data.as_chunks::<4>().0;
            println!(
                "shadow stencil {samples}x case {case} mode {mode}: expected {expected:?} over \
                 background {background:?} with alpha {source_alpha_mean}; corner {:?}, centre {:?}",
                chunks.first(),
                chunks.get(32 * 64 + 32)
            );
        }
        drop(data);
        readback.unmap();
        // Partially covered pixels exist only where several samples disagree,
        // so the MSAA-edge requirement applies at 4x and not at the console's
        // one sample, where every pixel is fully in or fully out by definition.
        if !correct || (multisampled && case == 8 && mode < 4 && mode != 2 && mixed == 0) {
            return Err(format!(
                "shadow stencil raster case {case}, mode={mode}, {samples}x failed"
            )
            .into());
        }
        ran += 1;
    }
    println!(
        "Shadow stencil GPU contract at {samples}x: {ran} cases including three ordered colour batches, sample-alpha priming, native alpha endpoints/counter writes, closed-prism coverage and {} pass",
        if multisampled {
            "MSAA edges"
        } else {
            "the GS's own single-sample coverage"
        }
    );
    Ok(())
}
