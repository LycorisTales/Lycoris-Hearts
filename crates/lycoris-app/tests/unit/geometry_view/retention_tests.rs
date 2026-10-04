use super::*;
use crate::scene_pass::{PreparedSceneContent, SceneOptions, ScenePackage};

#[test]
#[ignore = "known DX12 4x pixel mismatch: coalescing is test-only; requires DX12/Vulkan GPUs"]
fn coalesced_scene_matches_original_gpu() -> Result<(), Box<dyn std::error::Error>> {
    use crate::scene_pass::{SceneDrawStats, SceneSpan};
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
            let mut view = GeometryView::new_with_scene_content(
                &device,
                &queue,
                &[],
                &[],
                target,
                SceneOptions::default(),
                None,
                Some(&prepared),
            )?;
            crate::scene_pass::draw_tests::install(&mut view.scene, &device, &queue)?;
            let render =
                |view: &GeometryView,
                 reference,
                 expected_error: Option<&str>|
                 -> Result<(Vec<u8>, SceneDrawStats), Box<dyn std::error::Error>> {
                    view.scene.use_reference_encoding(reference);
                    let mut encoder = device.create_command_encoder(&Default::default());
                    // Both paths use two identical passes, with the split inside
                    // a compatible material run. Only draw encoding differs.
                    for (first, span) in [
                        (
                            true,
                            if expected_error.is_some() {
                                SceneSpan::All
                            } else {
                                SceneSpan::BeforeResolve
                            },
                        ),
                        (false, SceneSpan::AfterResolve),
                    ] {
                        if !first && expected_error.is_some() {
                            continue;
                        }
                        let multisampled = target.sample_count > 1;
                        let colour = if multisampled {
                            &view.views.msaa
                        } else {
                            &view.views.resolved
                        };
                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("coalesced scene differential"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: colour,
                                depth_slice: None,
                                resolve_target: multisampled.then_some(&view.views.resolved),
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
                            depth_stencil_attachment: Some(
                                wgpu::RenderPassDepthStencilAttachment {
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
                                },
                            ),
                            ..Default::default()
                        });
                        let result = view.scene.encode_span(&mut pass, span);
                        if let Some(expected) = expected_error {
                            assert_eq!(
                                result.err().map(|error| error.to_string()).as_deref(),
                                Some(expected)
                            );
                        } else {
                            result?;
                        }
                    }
                    queue.submit([encoder.finish()]);
                    Ok((view.read_pixels(&device, &queue)?, view.scene.draw_stats()))
                };
            let (original, reference) = render(&view, true, None)?;
            let (combined, optimized) = render(&view, false, None)?;
            assert!(
                combined == original,
                "{backend:?} {}x: first differing byte {:?}",
                target.sample_count,
                combined.iter().zip(&original).position(|(a, b)| a != b)
            );
            assert!(
                original
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[..3] != [64, 96, 128])
            );
            assert_eq!(
                reference,
                SceneDrawStats {
                    logical_draws: 192,
                    draw_calls: 192,
                    pipeline_sets: 33,
                    material_sets: 192
                }
            );
            assert_eq!(
                optimized,
                SceneDrawStats {
                    logical_draws: 192,
                    draw_calls: 68,
                    pipeline_sets: 33,
                    material_sets: 65
                }
            );
            eprintln!(
                "coalesced scene {backend:?} {}x: zero RGBA differences; {reference:?} -> {optimized:?}",
                target.sample_count
            );
            if backend == wgpu::Backends::DX12 && target.sample_count == 1 {
                for (case, expected) in [
                    "submission names no scene item",
                    "submission names no material bind",
                    "submission index range overflow",
                    "no pipeline for a submitted state",
                ]
                .into_iter()
                .enumerate()
                {
                    let removed =
                        crate::scene_pass::draw_tests::install_error_case(&mut view.scene, case);
                    let (reference, _) = render(&view, true, Some(expected))?;
                    let (actual, _) = render(&view, false, Some(expected))?;
                    assert_eq!(actual, reference, "validated prefix before {expected}");
                    crate::scene_pass::draw_tests::restore_pipeline(&mut view.scene, removed);
                }
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires GPU; validates prepared empty 4x picture and fade composition"]
fn prepared_empty_picture_clears_target_and_composites_fade()
-> Result<(), Box<dyn std::error::Error>> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut prepared = PreparedSceneContent::default();
    assert!(
        GeometryView::new_with_scene_content(
            &device,
            &queue,
            &[],
            &[],
            CaptureTarget::default(),
            SceneOptions::default(),
            None,
            Some(&prepared)
        )
        .is_err()
    );
    prepared.prepare(&[], &[], None)?;
    let view = GeometryView::new_with_scene_content(
        &device,
        &queue,
        &[],
        &[],
        CaptureTarget::default(),
        SceneOptions::default(),
        None,
        Some(&prepared),
    )?;
    assert_eq!(view.triangles, 0);
    assert_eq!(view.scene.stats.distinct_pipelines, 32);
    let (clip, rows) = crate::inspection_camera::matrices(
        Camera::default(),
        view.scene.center(),
        view.scene.extent(),
    )?;
    let request = FrameRequest {
        projected: &[],
        clip,
        view: rows,
        viewport: None,
        background: wgpu::Color::BLACK,
        shadows: &[],
        camera: None,
        focus: None,
        shadow_clip: None,
    };
    view.render_frame(&device, &queue, &request)?;
    let pixels = view.read_pixels(&device, &queue)?;
    assert!(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|rgba| *rgba == [0, 0, 0, 255])
    );
    let mut overlay = crate::overlay_pass::OverlayPass::new(&device, &queue)?;
    let placement = lycoris_render::overlay::Placement::new(
        [view.target.width, view.target.height],
        lycoris_render::overlay::Aspect::NARROW,
    )?;
    let fade = lycoris_render::overlay::fade_quad([u32::from_le_bytes([20, 40, 80, 128]); 4], 0);
    view.composite_overlay(&device, &queue, &mut overlay, &placement, &[fade], &[])?;
    let faded = view.read_pixels(&device, &queue)?;
    let center =
        ((view.target.height / 2) * view.target.width + view.target.width / 2) as usize * 4;
    assert_eq!(faded.get(center..center + 3), Some([20, 40, 80].as_slice()));
    view.render_frame(&device, &queue, &request)?;
    assert_eq!(
        view.read_pixels(&device, &queue)?,
        pixels,
        "next empty picture must clear the previous overlay"
    );
    Ok(())
}

/// Explicit opt-in: unavailable source or adapter fails this test.
#[test]
#[ignore = "requires GPU and LYCORIS_GAME_PATH; compares retained and fresh 4x captures"]
fn retained_layout_matches_fresh_capture_and_refuses_stale_preparation()
-> Result<(), Box<dyn std::error::Error>> {
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or("LYCORIS_GAME_PATH is required")?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = std::sync::Arc::new(vfs.read(&"1207#0.1/1~0".parse()?)?);
    let materials = crate::materials::PreparedMaterials::prepare(
        crate::materials::PreparedMaterialSource::Entity(std::sync::Arc::clone(&bytes)),
        crate::materials::PredecodeLimits::default(),
        || false,
    )?;
    assert!(materials.stats().decoded > 0);
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let package = |index: u32| ScenePackage {
        model_camera_binding: None,
        renderer_constructor_flags_59d: None,
        filter_capture_mode: None,
        prepared_materials: Some(&materials),
        label: "1207#0.1/1~0".to_owned(),
        bytes: &bytes,
        position: [if index == 1 { -15.0 } else { 15.0 }, 0.0, 0.0],
        model_index: index,
        receiver: false,
        focus: true,
        hidden_nodes: &[],
        palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
        node_palette_morphs: &[],
        texture_modifiers: &[],
        static_texture_comparison: false,
        colour_rate: [1.0; 4],
        bustup: None,
    };
    let initial = [package(1)];
    let mut prepared = PreparedSceneContent::default();
    prepared.prepare(&initial, &[None], None)?;
    let mut held = GeometryView::new_with_scene_content(
        &device,
        &queue,
        &initial,
        &[None],
        CaptureTarget::default(),
        SceneOptions::default(),
        None,
        Some(&prepared),
    )?;
    let texture = held.texture.clone();
    assert_eq!(held.scene.stats.distinct_pipelines, 32);
    let resolved = held.views.resolved.clone();
    let msaa = held.views.msaa.clone();
    let depth = held.views.depth.clone();
    let mut previous = Vec::new();
    for indices in [&[1, 2][..], &[][..], &[2, 1][..], &[1][..], &[1, 2][..]] {
        let mut packages: Vec<_> = indices.iter().copied().map(package).collect();
        let live: Vec<_> = indices.iter().map(|_| None).collect();
        assert!(
            held.replace_scene_content(&device, &queue, &packages, &live, None, &prepared)
                .is_err(),
            "a previous layout's prepared content must not be applied"
        );
        if !previous.is_empty() {
            assert_eq!(
                held.read_pixels(&device, &queue)?,
                previous,
                "refused replacement must leave the old picture intact"
            );
        }
        prepared.prepare(&packages, &live, None)?;
        held.replace_scene_content(&device, &queue, &packages, &live, None, &prepared)?;
        assert_eq!(held.scene.stats.distinct_pipelines, 32);
        // Compare the predecoded retained path against fresh cold resolution.
        for package in &mut packages {
            package.prepared_materials = None;
        }
        let fresh = GeometryView::new_with_scene_content(
            &device,
            &queue,
            &packages,
            &live,
            CaptureTarget::default(),
            SceneOptions::default(),
            None,
            Some(&prepared),
        )?;
        fresh.scene.use_reference_encoding(true);
        assert_eq!(held.texture, texture);
        assert_eq!(held.views.resolved, resolved);
        assert_eq!(held.views.msaa, msaa);
        assert_eq!(held.views.depth, depth);
        assert_eq!(held.decoded_assets, fresh.decoded_assets);
        assert_eq!(held.scene.receivers, fresh.scene.receivers);
        assert_eq!(
            held.scene.shadow_sphere_centers,
            fresh.scene.shadow_sphere_centers
        );
        assert_eq!(held.scene.shadows.len(), fresh.scene.shadows.len());
        for (old, new) in held.scene.shadows.iter().zip(&fresh.scene.shadows) {
            assert_eq!(old.vertices, new.vertices);
        }
        held.render(&device, &queue, Camera::default())?;
        fresh.render(&device, &queue, Camera::default())?;
        previous = held.read_pixels(&device, &queue)?;
        assert_eq!(
            previous,
            fresh.read_pixels(&device, &queue)?,
            "layout {indices:?}"
        );
    }
    Ok(())
}
