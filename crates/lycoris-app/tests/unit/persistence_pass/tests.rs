use super::*;

#[test]
fn descriptor_preserves_native_or_alpha_and_signed_offsets() {
    let mut state = PersistenceState::ordinary_main_loop();
    state.layer_count = 2;
    state.layer_rgba[0] = 0x8080_8080;
    state.layer_offsets[0] = [(-1.25f32).to_bits(), 2.5f32.to_bits()];
    let bytes = parameter_bytes(state.compile(false, 0x61).unwrap(), [31, 55, 1152, 832]);
    assert_eq!(bytes.len(), 208);
    let word =
        |index: usize| u32::from_le_bytes(bytes[index * 4..index * 4 + 4].try_into().unwrap());
    assert_eq!(word(0), 1);
    assert_eq!(word(6), 23);
    assert_eq!(word(7), 2);
    assert_eq!(word(8) as i32, -3);
    assert_eq!(word(9) as i32, -14);
    assert_eq!(
        [word(16), word(17), word(18), word(19)],
        [31, 55, 1152, 832]
    );
    assert_eq!(word(20), 0xd580_8080);
    assert_eq!(word(21) as i32, -20);
    assert_eq!(word(22), 40);
}

fn render_state() -> Result<egui_wgpu::RenderState, Box<dyn std::error::Error>> {
    let requested = std::env::var("LYCORIS_AA_GPU_BACKEND").unwrap_or_else(|_| "dx12".into());
    let backend = match requested.as_str() {
        "dx12" => wgpu::Backends::DX12,
        "vulkan" => wgpu::Backends::VULKAN,
        _ => return Err(std::io::Error::other("GPU backend must be dx12 or vulkan").into()),
    };
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: backend,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    eprintln!(
        "PERSISTENCE_GPU requested={requested} adapter={:?}",
        adapter.get_info()
    );
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let renderer =
        egui_wgpu::Renderer::new(&device, wgpu::TextureFormat::Rgba8Unorm, Default::default());
    Ok(egui_wgpu::RenderState {
        adapter,
        available_adapters: Vec::new(),
        instance,
        device,
        queue,
        target_format: wgpu::TextureFormat::Rgba8Unorm,
        renderer: std::sync::Arc::new(egui::epaint::mutex::RwLock::new(renderer)),
        surface_config: egui_wgpu::SurfaceConfig::LOW_LATENCY,
    })
}

#[test]
#[ignore = "GPU integration of ordinary scene Draw, CPP history, MSAA and portable restore"]
fn geometry_view_executes_persistence_without_a_virtual_gs_target()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::geometry_view::{CaptureTarget, FrameRequest, GeometryView};
    let render = render_state()?;
    let identity = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let target = CaptureTarget::default();
    assert_eq!(
        (target.width, target.height, target.sample_count),
        (1280, 720, 4)
    );
    let viewport = [160, 0, 960, 720];
    let mut prepared = crate::scene_pass::PreparedSceneContent::default();
    prepared.prepare(&[], &[], None)?;
    let view = GeometryView::new_with_scene_content(
        &render.device,
        &render.queue,
        &[],
        &[],
        target,
        crate::scene_pass::SceneOptions::default(),
        None,
        Some(&prepared),
    )?;
    let mut state = PersistenceState::ordinary_main_loop();
    state.layer_rgba[0] = 0x8080_8080;
    view.set_persistence(Some(state));
    let mut history = None;
    let mut final_pixels = Vec::new();
    for rgba in [[64u8, 96, 128, 63], [120, 40, 80, 193]] {
        let scene: Vec<_> = (0..576 * 416).flat_map(|_| rgba).collect();
        let expected =
            lycoris_render::persistence::draw_pixels(&scene, history.as_deref(), state, 0x61)?;
        let request = FrameRequest {
            projected: &[],
            clip: identity,
            view: identity,
            viewport: Some(viewport),
            background: wgpu::Color {
                r: f64::from(rgba[0]) / 255.,
                g: f64::from(rgba[1]) / 255.,
                b: f64::from(rgba[2]) / 255.,
                a: f64::from(rgba[3]) / 255.,
            },
            shadows: &[],
            camera: None,
            focus: None,
            shadow_clip: None,
        };
        view.render_frame(&render.device, &render.queue, &request)?;
        let retained = view.export_persistence_media(&render.device, &render.queue)?;
        assert_eq!(retained.history, expected.history);
        let mut expected_host = Vec::with_capacity((target.width * target.height * 4) as usize);
        for y in 0..target.height {
            for x in 0..target.width {
                if x >= viewport[0] && x < viewport[0] + viewport[2] {
                    let nx =
                        (((x - viewport[0]) as f32 + 0.5) * 576. / viewport[2] as f32) as usize;
                    let ny = ((y as f32 + 0.5) * 416. / viewport[3] as f32) as usize;
                    let at = (ny * 576 + nx) * 4;
                    expected_host.extend_from_slice(&expected.scene[at..at + 4]);
                } else {
                    expected_host.extend_from_slice(&rgba);
                }
            }
        }
        final_pixels = view.read_pixels(&render.device, &render.queue)?;
        assert_pixels(
            &final_pixels,
            &expected_host,
            "ordinary GeometryView CPP submission",
        );
        history = retained.history;

        // Recreate the normal host target exactly as a portable load or a
        // display preference refresh does. A restore paint consumes the
        // retained image without another CPersistence history update.
        let restored = GeometryView::new_with_scene_content(
            &render.device,
            &render.queue,
            &[],
            &[],
            target,
            crate::scene_pass::SceneOptions::default(),
            None,
            Some(&prepared),
        )?;
        restored.set_persistence(Some(state));
        restored.set_persistence_advance(false);
        restored.import_persistence_media(
            &render.device,
            &render.queue,
            &crate::native_visual::PersistenceMediaState::new(history.clone())?,
        )?;
        restored.render_frame(&render.device, &render.queue, &request)?;
        assert_pixels(
            &restored.read_pixels(&render.device, &render.queue)?,
            &final_pixels,
            "ordinary GeometryView portable restore paint",
        );
        assert_eq!(
            restored
                .export_persistence_media(&render.device, &render.queue)?
                .history,
            history
        );
    }
    assert!(!final_pixels.is_empty());
    Ok(())
}

fn assert_pixels(actual: &[u8], expected: &[u8], context: &str) {
    let first = actual
        .iter()
        .zip(expected)
        .enumerate()
        .find(|(_, (left, right))| left != right)
        .map(|(index, (left, right))| (index, *left, *right));
    assert_eq!(actual.len(), expected.len(), "{context}: byte lengths");
    assert_eq!(first, None, "{context}: first different byte");
}

fn target(render: &egui_wgpu::RenderState) -> wgpu::Texture {
    render.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("native persistence arithmetic test destination"),
        size: wgpu::Extent3d {
            width: 576,
            height: 416,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn write_target(render: &egui_wgpu::RenderState, target: &wgpu::Texture, pixels: &[u8]) {
    render.queue.write_texture(
        target.as_image_copy(),
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(576 * 4),
            rows_per_image: None,
        },
        target.size(),
    );
}

#[test]
#[ignore = "bounded native CPersistence GPU arithmetic and cold-history restore gate"]
fn gpu_history_warp_capture_date_layers_and_restore_match_integer_reference()
-> Result<(), Box<dyn std::error::Error>> {
    let render = render_state()?;
    let destination = target(&render);
    let view = destination.create_view(&Default::default());
    let scene: Vec<u8> = (0usize..576 * 416)
        .flat_map(|index| {
            let x = index % 576;
            let y = index / 576;
            [
                (x * 13 + y * 7) as u8,
                (x * 43 + y * 3) as u8,
                (x * 5 + y * 67) as u8,
                (x * 17 + y * 31) as u8,
            ]
        })
        .collect();
    let history: Vec<u8> = (0usize..128 * 256)
        .flat_map(|index| {
            let x = index % 128;
            let y = index / 128;
            [
                (x * 7 + y * 37) as u8,
                (x * 29 + y * 19) as u8,
                (x * 23 + y * 53) as u8,
                (x * 11 + y * 41) as u8,
            ]
        })
        .collect();
    let mut pass = PersistencePass::new(&render.device, [576, 416])?;
    assert_eq!(pass.read_history(&render.device, &render.queue)?, None);
    assert!(PersistencePass::new(&render.device, [0, 416]).is_err());
    assert!(PersistencePass::with_samples(&render.device, [576, 416], 3).is_err());
    for first in [true, false] {
        for tex1 in [0x1, 0x21, 0x41, 0x61] {
            for variant in 0..5 {
                let mut state = PersistenceState::ordinary_main_loop();
                match variant {
                    1 => state.warp = false,
                    2 => state.image = false,
                    3 => state.capture = false,
                    4 => {
                        state.layer_count = 3;
                        state.layer_rgba[..3]
                            .copy_from_slice(&[0x80808080, 0x20908060, 0x40A04070]);
                        state.layer_offsets[..3].copy_from_slice(&[
                            [(-3.5f32).to_bits(), 1.25f32.to_bits()],
                            [2.25f32.to_bits(), (-2.5f32).to_bits()],
                            [0, 0],
                        ]);
                    }
                    _ => {}
                }
                let preceding = (!first).then_some(history.as_slice());
                pass.import_history(&render.queue, preceding)?;
                write_target(&render, &destination, &scene);
                let expected =
                    lycoris_render::persistence::draw_pixels(&scene, preceding, state, tex1)?;
                let mut encoder = render.device.create_command_encoder(&Default::default());
                pass.encode(&render.device, &mut encoder, &view, state, tex1)?;
                render.queue.submit([encoder.finish()]);
                let actual = pass.read_history(&render.device, &render.queue)?.unwrap();
                assert_pixels(
                    &actual,
                    expected.history.as_ref().unwrap(),
                    &format!("first={first} TEX1={tex1:x} variant={variant}: history"),
                );
                assert_pixels(
                    &crate::antialias_pass::read_texture(&render, &destination)?,
                    &expected.scene,
                    &format!("first={first} TEX1={tex1:x} variant={variant}: DATE target"),
                );
            }
        }
    }
    let retained = pass.read_history(&render.device, &render.queue)?.unwrap();
    assert!(
        pass.import_history(&render.queue, Some(&retained[..4]))
            .is_err()
    );
    assert_eq!(
        pass.read_history(&render.device, &render.queue)?,
        Some(retained.clone())
    );
    let mut restored = PersistencePass::new(&render.device, [576, 416])?;
    restored.import_history(&render.queue, Some(&retained))?;
    let state = PersistenceState::ordinary_main_loop();
    let expected = lycoris_render::persistence::draw_pixels(&scene, Some(&retained), state, 0x61)?;
    for executor in [&mut pass, &mut restored] {
        write_target(&render, &destination, &scene);
        let mut encoder = render.device.create_command_encoder(&Default::default());
        executor.encode(&render.device, &mut encoder, &view, state, 0x61)?;
        render.queue.submit([encoder.finish()]);
        assert_pixels(
            &executor
                .read_history(&render.device, &render.queue)?
                .unwrap(),
            expected.history.as_ref().unwrap(),
            "future warm/cold history",
        );
        assert_pixels(
            &crate::antialias_pass::read_texture(&render, &destination)?,
            &expected.scene,
            "future warm/cold target",
        );
    }
    restored.import_history(&render.queue, None)?;
    assert!(!restored.initialized());
    assert_eq!(restored.read_history(&render.device, &render.queue)?, None);
    Ok(())
}

fn host_target(render: &egui_wgpu::RenderState, size: [u32; 2], samples: u32) -> wgpu::Texture {
    render.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("persistence host viewport differential target"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: if samples == 1 {
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
        },
        view_formats: &[],
    })
}

fn replicated_viewport(size: [u32; 2], viewport: [u32; 4], native: &[u8]) -> Vec<u8> {
    assert_eq!(native.len(), 576 * 416 * 4);
    assert_eq!([viewport[2], viewport[3]], [1152, 832]);
    let mut pixels = Vec::with_capacity(size[0] as usize * size[1] as usize * 4);
    for y in 0..size[1] {
        for x in 0..size[0] {
            if x >= viewport[0]
                && x < viewport[0] + viewport[2]
                && y >= viewport[1]
                && y < viewport[1] + viewport[3]
            {
                let native_x = (x - viewport[0]) / 2;
                let native_y = (y - viewport[1]) / 2;
                let start = (native_y as usize * 576 + native_x as usize) * 4;
                pixels.extend_from_slice(&native[start..start + 4]);
            } else {
                // Nonuniform RGB and both DATE alpha classes outside the viewport
                // make a lost letterbox or an opacity rewrite observable.
                pixels.extend_from_slice(&[
                    (x * 13 + y * 3) as u8,
                    (x * 7 + y * 31) as u8,
                    (x * 19 + y * 5) as u8,
                    if (x + y) & 1 == 0 { 63 } else { 193 },
                ]);
            }
        }
    }
    pixels
}

#[test]
#[ignore = "bounded CPersistence host-resolution, letterbox, MSAA and retained-history differential gate"]
fn gpu_host_viewport_msaa_and_reconfiguration_preserve_native_history()
-> Result<(), Box<dyn std::error::Error>> {
    let render = render_state()?;
    let scene: Vec<u8> = (0usize..576 * 416)
        .flat_map(|index| {
            let x = index % 576;
            let y = index / 576;
            [
                (x * 13 + y * 7) as u8,
                (x * 43 + y * 3) as u8,
                (x * 5 + y * 67) as u8,
                [64, 128, 192, 255][(x + y) & 3],
            ]
        })
        .collect();
    let retained: Vec<u8> = (0usize..128 * 256)
        .flat_map(|index| {
            let x = index % 128;
            let y = index / 128;
            [
                (x * 7 + y * 37) as u8,
                (x * 29 + y * 19) as u8,
                (x * 23 + y * 53) as u8,
                (x * 11 + y * 41) as u8,
            ]
        })
        .collect();
    let mut state = PersistenceState::ordinary_main_loop();
    state.layer_count = 3;
    state.layer_rgba[..3].copy_from_slice(&[0x80808080, 0x20908060, 0x40A04070]);
    state.layer_offsets[..3].copy_from_slice(&[
        [(-3.5f32).to_bits(), 1.25f32.to_bits()],
        [2.25f32.to_bits(), (-2.5f32).to_bits()],
        [0, 0],
    ]);
    let mut pass = PersistencePass::new(&render.device, [576, 416])?;
    for first in [true, false] {
        let preceding = (!first).then_some(retained.as_slice());
        let expected = lycoris_render::persistence::draw_pixels(&scene, preceding, state, 0x61)?;
        for (size, viewport, samples) in [
            ([1152, 832], [0, 0, 1152, 832], 1),
            ([1280, 960], [31, 55, 1152, 832], 1),
            ([1280, 960], [31, 55, 1152, 832], 4),
        ] {
            pass.configure_target(&render.device, size, samples)?;
            pass.import_history(&render.queue, preceding)?;
            let resolved = host_target(&render, size, 1);
            let resolved_view = resolved.create_view(&Default::default());
            let multisample = (samples > 1).then(|| host_target(&render, size, samples));
            let colour_view = multisample
                .as_ref()
                .map(|texture| texture.create_view(&Default::default()));
            let input = replicated_viewport(size, viewport, &scene);
            render.queue.write_texture(
                resolved.as_image_copy(),
                &input,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size[0] * 4),
                    rows_per_image: None,
                },
                resolved.size(),
            );
            let mut encoder = render.device.create_command_encoder(&Default::default());
            pass.encode_target(
                &render.device,
                &mut encoder,
                &resolved_view,
                colour_view.as_ref().unwrap_or(&resolved_view),
                (samples > 1).then_some(&resolved_view),
                viewport,
                state,
                0x61,
            )?;
            render.queue.submit([encoder.finish()]);
            let context = format!("first={first} size={size:?} samples={samples}");
            assert_pixels(
                &pass.read_history(&render.device, &render.queue)?.unwrap(),
                expected.history.as_ref().unwrap(),
                &format!("{context}: native history"),
            );
            assert_pixels(
                &crate::antialias_pass::read_texture(&render, &resolved)?,
                &replicated_viewport(size, viewport, &expected.scene),
                &format!("{context}: native-equivalent pixels and untouched letterbox"),
            );
            render.queue.write_texture(
                resolved.as_image_copy(),
                &input,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size[0] * 4),
                    rows_per_image: None,
                },
                resolved.size(),
            );
            let active = pass.active;
            let mut redraw = render.device.create_command_encoder(&Default::default());
            pass.encode_target_with_advance(
                &render.device,
                &mut redraw,
                &resolved_view,
                colour_view.as_ref().unwrap_or(&resolved_view),
                (samples > 1).then_some(&resolved_view),
                viewport,
                state,
                0x61,
                false,
            )?;
            render.queue.submit([redraw.finish()]);
            assert_eq!(
                pass.active, active,
                "duplicate GUI Draw must not swap history"
            );
            assert!(pass.initialized());
            assert_pixels(
                &pass.read_history(&render.device, &render.queue)?.unwrap(),
                expected.history.as_ref().unwrap(),
                &format!("{context}: duplicate Draw must not advance history"),
            );
            assert_pixels(
                &crate::antialias_pass::read_texture(&render, &resolved)?,
                &replicated_viewport(size, viewport, &expected.scene),
                &format!("{context}: duplicate Draw recomposites the same retained image"),
            );
        }
    }
    let history = pass.read_history(&render.device, &render.queue)?.unwrap();
    for (size, samples) in [([576, 416], 1), ([1152, 832], 4), ([1280, 960], 1)] {
        pass.configure_target(&render.device, size, samples)?;
        assert!(pass.initialized());
        assert_pixels(
            &pass.read_history(&render.device, &render.queue)?.unwrap(),
            &history,
            "target reconfiguration must retain native history and initialized state",
        );
    }
    assert!(pass.configure_target(&render.device, [0, 416], 1).is_err());
    assert!(
        pass.configure_target(&render.device, [576, 416], 3)
            .is_err()
    );
    assert_pixels(
        &pass.read_history(&render.device, &render.queue)?.unwrap(),
        &history,
        "invalid target reconfiguration must be atomic",
    );
    Ok(())
}
