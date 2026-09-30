use super::*;
use crate::scene_pass::{
    BundleStats, PreparedSceneContent, SceneDrawStats, SceneOptions, SceneSpan,
};

// Diagnostic reads the stored MSAA samples separately from the hardware resolve.
// This distinguishes unstable raster output from unstable averaging without
// changing production sample counts or relaxing a pixel comparison.
fn stored_samples(
    view: &GeometryView,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("stored MSAA sample diagnostic"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
@group(0) @binding(0) var image: texture_multisampled_2d<f32>;
@group(0) @binding(1) var<storage, read_write> samples: array<u32>;
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(image);
    if id.x >= size.x || id.y >= size.y { return; }
    for (var s = 0u; s < textureNumSamples(image); s++) {
        samples[(id.y * size.x + id.x) * textureNumSamples(image) + s] =
            pack4x8unorm(textureLoad(image, vec2<i32>(id.xy), i32(s)));
    }
}
"#
            .into(),
        ),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("stored sample read"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let size = u64::from(view.target.width)
        * u64::from(view.target.height)
        * u64::from(view.target.sample_count)
        * 4;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stored samples"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stored samples readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view.views.msaa),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(
            view.target.width.div_ceil(8),
            view.target.height.div_ceil(8),
            1,
        );
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, size);
    queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    receive.recv()??;
    Ok(readback.slice(..).get_mapped_range()?.to_vec())
}

#[test]
#[ignore = "requires DX12; diagnoses exact 4x raster samples versus resolved pixels"]
fn repeated_msaa_samples_and_resolve_are_stable() -> Result<(), Box<dyn std::error::Error>> {
    let dynamic_dxc_path = crate::configured_dynamic_dxc_path()?;
    let mut instance_descriptor = wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    crate::apply_dynamic_dxc_override(&mut instance_descriptor, dynamic_dxc_path.as_deref());
    let instance = wgpu::Instance::new(instance_descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    eprintln!("MSAA diagnostic adapter: {:?}", adapter.get_info());
    if let Some(path) = &dynamic_dxc_path {
        eprintln!("MSAA diagnostic DX12 shader compiler: dynamic DXC from {path}");
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut prepared = PreparedSceneContent::default();
    prepared.prepare(&[], &[], None)?;
    let mut view = GeometryView::new_with_scene_content(
        &device,
        &queue,
        &[],
        &[],
        CaptureTarget::default(),
        SceneOptions::default(),
        None,
        Some(&prepared),
    )?;
    crate::scene_pass::draw_tests::install(&mut view.scene, &device, &queue)?;
    let mut unstable = false;
    for mode in [14] {
        if mode != 0 && mode != 11 && mode != 12 && mode != 13 && mode != 14 {
            crate::scene_pass::draw_tests::colour_probe(&mut view.scene, &device, mode);
        }
        let (first, _, _) = match mode {
            11 => draw_per_submission_passes(&view, &device, &queue)?,
            12 => draw_per_submission_encoding(&view, &device, &queue)?,
            13 | 14 => draw_ordered_pass_ranges(&view, &device, &queue)?,
            _ => draw(&view, &device, &queue, false, None)?,
        };
        let samples = stored_samples(&view, &device, &queue)?;
        for repeat in 0..10 {
            let (next, _, _) = match mode {
                11 => draw_per_submission_passes(&view, &device, &queue)?,
                12 => draw_per_submission_encoding(&view, &device, &queue)?,
                13 | 14 => draw_ordered_pass_ranges(&view, &device, &queue)?,
                _ => draw(&view, &device, &queue, false, None)?,
            };
            let next_samples = stored_samples(&view, &device, &queue)?;
            let sample_bytes = samples
                .iter()
                .zip(&next_samples)
                .filter(|(a, b)| a != b)
                .count();
            let changed_multisets = samples
                .as_chunks::<16>()
                .0
                .iter()
                .zip(next_samples.as_chunks::<16>().0.iter())
                .filter(|(a, b)| {
                    let mut aa: [[u8; 4]; 4] =
                        std::array::from_fn(|i| std::array::from_fn(|j| a[i * 4 + j]));
                    let mut bb: [[u8; 4]; 4] =
                        std::array::from_fn(|i| std::array::from_fn(|j| b[i * 4 + j]));
                    aa.sort_unstable();
                    bb.sort_unstable();
                    aa != bb
                })
                .count();
            let examples: Vec<_> = samples
                .as_chunks::<4>()
                .0
                .iter()
                .zip(next_samples.as_chunks::<4>().0.iter())
                .enumerate()
                .filter(|(_, (a, b))| a != b)
                .take(3)
                .map(|(index, (a, b))| {
                    let pixel = index / 4;
                    format!(
                        "({},{}) sample{} {a:?}->{b:?}",
                        pixel % view.target.width as usize,
                        pixel / view.target.width as usize,
                        index % 4
                    )
                })
                .collect();
            eprintln!(
                "mode={mode} repeat {repeat}: stored sample bytes changed {sample_bytes}, changed multisets {changed_multisets}; resolved {}",
                pixel_diff_summary(&first, &next, view.target.width)
            );
            if !examples.is_empty() {
                eprintln!("sample examples {examples:?}");
            }
            unstable |= sample_bytes != 0 || first != next;
        }
    }
    assert!(
        !unstable,
        "4x output instability; inspect stored-sample versus resolve diagnostics"
    );
    Ok(())
}

/// Replay every prepared submission in its own render pass.  The two original
/// resolve spans retain their clear/load and resolve points; only an additional
/// store/load boundary is inserted between adjacent submissions.  This keeps
/// 4x colour/depth storage and every real pipeline state unchanged while
/// testing whether a pass boundary serializes the unstable depth/blend result.
fn draw_per_submission_passes(
    view: &GeometryView,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> Result<(Vec<u8>, SceneDrawStats, BundleStats), Box<dyn std::error::Error>> {
    view.scene.use_bundle_encoding(true);
    let mut encoder = device.create_command_encoder(&Default::default());
    let (resolve_at, submissions) = view.scene.resolve_point();
    let split = resolve_at.unwrap_or(submissions).min(submissions);
    let mut first_pass = true;
    for range in [0..split, split..submissions] {
        for index in range.clone() {
            let last_in_span = index + 1 == range.end;
            let msaa = view.target.sample_count > 1;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("per-submission MSAA ordering diagnostic"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: if msaa {
                        &view.views.msaa
                    } else {
                        &view.views.resolved
                    },
                    depth_slice: None,
                    // Match the original two resolve moments rather than
                    // resolving after every newly inserted pass boundary.
                    resolve_target: (msaa && last_in_span).then_some(&view.views.resolved),
                    ops: wgpu::Operations {
                        load: if first_pass {
                            wgpu::LoadOp::Clear(wgpu::Color {
                                r: 64.0 / 255.0,
                                g: 96.0 / 255.0,
                                b: 128.0 / 255.0,
                                a: 1.0,
                            })
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &view.views.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: if first_pass {
                            wgpu::LoadOp::Clear(1.0)
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            let width = view.target.width - 8;
            let height = view.target.height - 8;
            pass.set_viewport(
                4.0,
                4.0,
                f32::from(u16::try_from(width)?),
                f32::from(u16::try_from(height)?),
                0.0,
                1.0,
            );
            pass.set_scissor_rect(5, 5, width - 2, height - 2);
            view.scene.encode_range(&mut pass, index..index + 1)?;
            first_pass = false;
        }
    }
    queue.submit([encoder.finish()]);
    Ok((
        view.read_pixels(device, queue)?,
        view.scene.draw_stats(),
        view.scene.bundle_stats(),
    ))
}

/// Keep the original two render passes, but restart the original encoder for
/// each prepared submission.  `encode_range` consequently re-emits camera,
/// vertex/index, pipeline and material state before each draw without adding
/// an attachment store/load boundary.
fn draw_per_submission_encoding(
    view: &GeometryView,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> Result<(Vec<u8>, SceneDrawStats, BundleStats), Box<dyn std::error::Error>> {
    view.scene.use_bundle_encoding(true);
    let mut encoder = device.create_command_encoder(&Default::default());
    let (resolve_at, submissions) = view.scene.resolve_point();
    let split = resolve_at.unwrap_or(submissions).min(submissions);
    for (first, range) in [(true, 0..split), (false, split..submissions)] {
        let msaa = view.target.sample_count > 1;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("per-submission encoding diagnostic"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: if msaa {
                    &view.views.msaa
                } else {
                    &view.views.resolved
                },
                depth_slice: None,
                resolve_target: msaa.then_some(&view.views.resolved),
                ops: wgpu::Operations {
                    load: if first {
                        wgpu::LoadOp::Clear(wgpu::Color {
                            r: 64.0 / 255.0,
                            g: 96.0 / 255.0,
                            b: 128.0 / 255.0,
                            a: 1.0,
                        })
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &view.views.depth,
                depth_ops: Some(wgpu::Operations {
                    load: if first {
                        wgpu::LoadOp::Clear(1.0)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        let width = view.target.width - 8;
        let height = view.target.height - 8;
        pass.set_viewport(
            4.0,
            4.0,
            f32::from(u16::try_from(width)?),
            f32::from(u16::try_from(height)?),
            0.0,
            1.0,
        );
        pass.set_scissor_rect(5, 5, width - 2, height - 2);
        for index in range {
            view.scene.encode_range(&mut pass, index..index + 1)?;
        }
    }
    queue.submit([encoder.finish()]);
    Ok((
        view.read_pixels(device, queue)?,
        view.scene.draw_stats(),
        view.scene.bundle_stats(),
    ))
}

/// Exercise the current production partition: one pass per additive triangle,
/// one pass per other blended submission, and contiguous ordinary opaque runs.
/// Each canonical span still resolves only at its original endpoint.
fn draw_ordered_pass_ranges(
    view: &GeometryView,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> Result<(Vec<u8>, SceneDrawStats, BundleStats), Box<dyn std::error::Error>> {
    view.scene.use_bundle_encoding(true);
    let mut encoder = device.create_command_encoder(&Default::default());
    let mut first_pass = true;
    let (resolve_at, submissions) = view.scene.resolve_point();
    let split = resolve_at.unwrap_or(submissions).min(submissions);
    for span in [0..split, split..submissions] {
        if span.is_empty() {
            continue;
        }
        let ranges = view.scene.ordered_pass_ranges(span)?;
        for (partition, range) in ranges.iter().enumerate() {
            let last_in_span = partition + 1 == ranges.len();
            let msaa = view.target.sample_count > 1;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ordered scene MSAA partition diagnostic"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: if msaa {
                        &view.views.msaa
                    } else {
                        &view.views.resolved
                    },
                    depth_slice: None,
                    resolve_target: (msaa && last_in_span).then_some(&view.views.resolved),
                    ops: wgpu::Operations {
                        load: if first_pass {
                            wgpu::LoadOp::Clear(wgpu::Color {
                                r: 64.0 / 255.0,
                                g: 96.0 / 255.0,
                                b: 128.0 / 255.0,
                                a: 1.0,
                            })
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &view.views.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: if first_pass {
                            wgpu::LoadOp::Clear(1.0)
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            let width = view.target.width - 8;
            let height = view.target.height - 8;
            pass.set_viewport(
                4.0,
                4.0,
                f32::from(u16::try_from(width)?),
                f32::from(u16::try_from(height)?),
                0.0,
                1.0,
            );
            pass.set_scissor_rect(5, 5, width - 2, height - 2);
            view.scene.encode_pass_range(&mut pass, range)?;
            first_pass = false;
        }
    }
    queue.submit([encoder.finish()]);
    Ok((
        view.read_pixels(device, queue)?,
        view.scene.draw_stats(),
        view.scene.bundle_stats(),
    ))
}

fn draw(
    view: &GeometryView,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bundled: bool,
    error: Option<&str>,
) -> Result<(Vec<u8>, SceneDrawStats, BundleStats), Box<dyn std::error::Error>> {
    view.scene.use_bundle_encoding(true);
    if bundled {
        view.scene.prepare_bundles(device, error.is_none());
    }
    let mut encoder = device.create_command_encoder(&Default::default());
    for (first, span) in [
        (
            true,
            if error.is_some() {
                SceneSpan::All
            } else {
                SceneSpan::BeforeResolve
            },
        ),
        (false, SceneSpan::AfterResolve),
    ] {
        if !first && error.is_some() {
            continue;
        }
        let msaa = view.target.sample_count > 1;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("exact bundle differential"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: if msaa {
                    &view.views.msaa
                } else {
                    &view.views.resolved
                },
                depth_slice: None,
                resolve_target: msaa.then_some(&view.views.resolved),
                ops: wgpu::Operations {
                    load: if first {
                        wgpu::LoadOp::Clear(wgpu::Color {
                            r: 64.0 / 255.0,
                            g: 96.0 / 255.0,
                            b: 128.0 / 255.0,
                            a: 1.0,
                        })
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &view.views.depth,
                depth_ops: Some(wgpu::Operations {
                    load: if first {
                        wgpu::LoadOp::Clear(1.0)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        // Bundles preserve the pass's dynamic viewport/scissor while installing
        // all pipeline/buffer/bind state themselves.
        let width = view.target.width - 8;
        let height = view.target.height - 8;
        pass.set_viewport(
            4.0,
            4.0,
            f32::from(u16::try_from(width)?),
            f32::from(u16::try_from(height)?),
            0.0,
            1.0,
        );
        pass.set_scissor_rect(5, 5, width - 2, height - 2);
        let result = if bundled {
            view.scene.encode_span(&mut pass, span)
        } else {
            view.scene.encode_original_span(&mut pass, span)
        };
        if let Some(expected) = error {
            assert_eq!(
                result.err().map(|error| error.to_string()).as_deref(),
                Some(expected)
            );
        } else {
            result?;
        }
    }
    queue.submit([encoder.finish()]);
    Ok((
        view.read_pixels(device, queue)?,
        view.scene.draw_stats(),
        view.scene.bundle_stats(),
    ))
}

fn compare(
    retained: &GeometryView,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    error: Option<&str>,
) -> Result<BundleStats, Box<dyn std::error::Error>> {
    let (reference, reference_stats, _) = draw(retained, device, queue, false, error)?;
    let (actual, actual_stats, bundle) = draw(retained, device, queue, true, error)?;
    assert!(
        actual == reference,
        "{}x first differing byte {:?}; bundle {bundle:?}; differing bytes {}",
        retained.target.sample_count,
        actual.iter().zip(&reference).position(|(a, b)| a != b),
        actual
            .iter()
            .zip(&reference)
            .filter(|(a, b)| a != b)
            .count()
    );
    assert_eq!(
        actual_stats, reference_stats,
        "every draw boundary and state command retained"
    );
    Ok(bundle)
}

#[test]
#[ignore = "4x original encoder repeat is nondeterministic; bundle equivalence unproved; requires DX12/Vulkan"]
fn retained_scene_bundles_match_original_gpu() -> Result<(), Box<dyn std::error::Error>> {
    for backend in [wgpu::Backends::DX12, wgpu::Backends::VULKAN] {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: backend,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        for target in [
            CaptureTarget::console_draw_target(),
            CaptureTarget::default(),
        ] {
            let mut prepared = PreparedSceneContent::default();
            prepared.prepare(&[], &[], None)?;
            let mut retained = GeometryView::new_with_scene_content(
                &device,
                &queue,
                &[],
                &[],
                target,
                SceneOptions::default(),
                None,
                Some(&prepared),
            )?;
            crate::scene_pass::draw_tests::install(&mut retained.scene, &device, &queue)?;
            let (repeat_a, _, _) = draw(&retained, &device, &queue, false, None)?;
            let (repeat_b, _, _) = draw(&retained, &device, &queue, false, None)?;
            assert!(
                repeat_a == repeat_b,
                "original encoder repeat is not byte-identical at {backend:?} {}x; first mismatch {:?}",
                target.sample_count,
                repeat_a.iter().zip(&repeat_b).position(|(a, b)| a != b)
            );
            eprintln!(
                "bundle fixture {backend:?} {}x original repeat exact; cold admission next",
                target.sample_count
            );
            let first = compare(&retained, &device, &queue, None)?;
            assert_eq!((first.fallback, first.built, first.hits), (2, 0, 0));
            let second = compare(&retained, &device, &queue, None)?;
            assert_eq!((second.built, second.resident), (2, 2));
            let third = compare(&retained, &device, &queue, None)?;
            assert_eq!((third.hits, third.resident), (2, 2));
            // Mutable vertex/index contents retain bundles; command changes do
            // not. Each modified picture is scored against its original path.
            for case in 0..6 {
                eprintln!(
                    "bundle fixture {backend:?} {}x case {case}",
                    target.sample_count
                );
                crate::scene_pass::draw_tests::change_bundle_fixture(
                    &mut retained.scene,
                    &queue,
                    case,
                );
                let changed = compare(&retained, &device, &queue, None)?;
                if case < 2 {
                    assert_eq!(changed.hits, 2);
                } else {
                    assert!(changed.fallback > 0);
                }
                compare(&retained, &device, &queue, None)?;
                assert_eq!(compare(&retained, &device, &queue, None)?.hits, 2);
            }
            // Reinstall identical geometry into new buffers/material slots.
            crate::scene_pass::draw_tests::install(&mut retained.scene, &device, &queue)?;
            assert_eq!(compare(&retained, &device, &queue, None)?.fallback, 2);
            compare(&retained, &device, &queue, None)?;
            for (case, error) in [
                "submission names no scene item",
                "submission names no material bind",
                "submission index range overflow",
                "no pipeline for a submitted state",
            ]
            .into_iter()
            .enumerate()
            {
                let b =
                    crate::scene_pass::draw_tests::install_error_case(&mut retained.scene, case);
                let stats = compare(&retained, &device, &queue, Some(error))?;
                assert_eq!((stats.resident, stats.fallback), (0, 1));
                crate::scene_pass::draw_tests::restore_pipeline(&mut retained.scene, b);
            }
            crate::scene_pass::draw_tests::install(&mut retained.scene, &device, &queue)?;
            crate::scene_pass::draw_tests::change_bundle_fixture(&mut retained.scene, &queue, 6);
            // Oversize All span must stay original without retaining a plan.
            retained.scene.use_bundle_encoding(true);
            retained.scene.prepare_bundles(&device, false);
            assert_eq!(
                (
                    retained.scene.bundle_stats().resident,
                    retained.scene.bundle_stats().plan_bytes
                ),
                (0, 0)
            );
            eprintln!(
                "exact scene bundles {backend:?} {}x: zero RGBA differences; unchanged draw counts; dynamic content, command/resource invalidation, error prefix and bound checked",
                target.sample_count
            );
        }
    }
    Ok(())
}
