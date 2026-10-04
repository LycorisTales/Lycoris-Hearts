use super::*;

fn render_state() -> Result<RenderState, Box<dyn std::error::Error>> {
    let requested = std::env::var("LYCORIS_AA_GPU_BACKEND").unwrap_or_else(|_| "dx12".into());
    let backends = match requested.as_str() {
        "dx12" => wgpu::Backends::DX12,
        "vulkan" => wgpu::Backends::VULKAN,
        _ => {
            return Err(
                std::io::Error::other("LYCORIS_AA_GPU_BACKEND must be dx12 or vulkan").into(),
            );
        }
    };
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    eprintln!(
        "HOST_AA_GPU requested={requested} adapter={:?}",
        adapter.get_info()
    );
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let renderer =
        egui_wgpu::Renderer::new(&device, wgpu::TextureFormat::Rgba8Unorm, Default::default());
    Ok(RenderState {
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

fn make_source(render: &RenderState, dimensions: [u32; 2]) -> wgpu::Texture {
    render.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("host AA stationary edge and full-size detail"),
        size: wgpu::Extent3d {
            width: dimensions[0],
            height: dimensions[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn write(render: &RenderState, texture: &wgpu::Texture, pixels: &[u8]) {
    render.queue.write_texture(
        texture.as_image_copy(),
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(texture.width() * 4),
            rows_per_image: None,
        },
        texture.size(),
    );
}

fn picture(dimensions: [u32; 2], alternate: bool) -> Vec<u8> {
    (0..dimensions[0] * dimensions[1])
        .flat_map(|index| {
            let x = index % dimensions[0];
            let y = index / dimensions[0];
            if x == 0 || x + 1 == dimensions[0] {
                // The caller's letterbox is part of the accepted image, not a
                // crop from which this pass rebuilds a viewport.
                [0, 0, 0, 17]
            } else {
                let edge = if y >= dimensions[1] / 2 { 255 } else { 0 };
                let detail = if (x + y) & 1 == 0 { 255 } else { 0 };
                let [edge, detail] = if alternate {
                    [255 - edge, 255 - detail]
                } else {
                    [edge, detail]
                };
                [
                    edge,
                    detail,
                    (x * 29 + y * 67) as u8,
                    (x * 13 + y * 5) as u8,
                ]
            }
        })
        .collect()
}

fn oracle(current: &[u8], previous: &[u8], enabled: bool, coefficient: u8) -> Vec<u8> {
    current
        .chunks_exact(4)
        .zip(previous.chunks_exact(4))
        .flat_map(|(source, destination)| {
            if enabled {
                [
                    lycoris_render::overlay::gs_blend(
                        i32::from(source[0]),
                        i32::from(destination[0]),
                        i32::from(coefficient),
                        i32::from(destination[0]),
                    ),
                    lycoris_render::overlay::gs_blend(
                        i32::from(source[1]),
                        i32::from(destination[1]),
                        i32::from(coefficient),
                        i32::from(destination[1]),
                    ),
                    lycoris_render::overlay::gs_blend(
                        i32::from(source[2]),
                        i32::from(destination[2]),
                        i32::from(coefficient),
                        i32::from(destination[2]),
                    ),
                    coefficient,
                ]
            } else {
                [source[0], source[1], source[2], source[3]]
            }
        })
        .collect()
}

fn assert_gui(render: &RenderState, pass: &HostAaPass, raw: &[u8]) -> Result<(), String> {
    let display = read_pixels(render, &pass.display)?;
    assert_eq!(display.len(), raw.len());
    for (shown, saved) in display.chunks_exact(4).zip(raw.chunks_exact(4)) {
        assert_eq!(&shown[..3], &saved[..3]);
        assert_eq!(shown[3], 255, "only the final GUI derivative is opaque");
    }
    Ok(())
}

#[test]
fn media_rejects_incomplete_excessive_reshaped_or_changed_history() -> Result<(), String> {
    assert!(HostAaMediaState::new([0, 3], Vec::new()).is_err());
    assert!(HostAaMediaState::new([16385, 1], Vec::new()).is_err());
    assert!(HostAaMediaState::new([8192, 8192], Vec::new()).is_err());
    assert!(HostAaMediaState::new([2, 3], vec![9; 23]).is_err());
    let media = HostAaMediaState::new([2, 3], vec![9; 24])?;
    media.validate()?;
    let mut changed = media.clone();
    changed.pixels[0] ^= 1;
    assert!(changed.validate().is_err());
    let mut changed = media.clone();
    changed.dimensions = [3, 2];
    assert!(
        changed.validate().is_err(),
        "equal byte counts do not grant another target shape"
    );
    let mut changed = media;
    changed.schema = 2;
    assert!(changed.validate().is_err());
    Ok(())
}

#[test]
#[ignore = "bounded full-host-resolution AA GPU arithmetic and static-field regression"]
fn gpu_static_edges_full_size_detail_and_signed_blend_keep_raw_alpha()
-> Result<(), Box<dyn std::error::Error>> {
    use lycoris_engine::world::global_visual::{CopyConfig, CopyPlan};
    let render = render_state()?;
    // An unaligned width and partial workgroup pin all pixels/readback padding.
    let dimensions = [67, 7];
    let source = make_source(&render, dimensions);
    let mut pass = HostAaPass::new(&render, dimensions)?;
    assert_eq!(pass.dimensions(), dimensions);
    assert!(!pass.initialized());
    assert!(pass.export(&render).is_err());
    let stationary = picture(dimensions, false);
    write(&render, &source, &stationary);
    let tiny = CopyPlan::compile(
        CopyConfig::ordinary(false),
        (1.0f32 / 256.0).to_bits(),
        1,
        0,
    )?;
    assert!(tiny.enabled);
    assert_eq!(
        tiny.coefficient, 0,
        "positive native blends may truncate to FIX0"
    );
    assert!(
        pass.apply(&render, &source, tiny.enabled, tiny.coefficient)
            .is_err()
    );
    pass.apply(&render, &source, false, 0)?;
    assert_eq!(pass.export(&render)?.pixels, stationary);
    assert_gui(&render, &pass, &stationary)?;
    // Alternating accepted pictures must never introduce FIELD jitter to a
    // stationary edge or discard single-host-pixel checkerboard detail.
    for enabled in [false, true, false, true] {
        pass.apply(&render, &source, enabled, if enabled { 128 } else { 0 })?;
        let expected = oracle(&stationary, &stationary, enabled, 128);
        assert_eq!(pass.export(&render)?.pixels, expected);
        assert_gui(&render, &pass, &expected)?;
    }
    let mut expected = pass.export(&render)?.pixels;
    for (coefficient, alternate) in [(0, true), (1, true), (51, false), (127, true), (128, false)] {
        let current = picture(dimensions, alternate);
        write(&render, &source, &current);
        expected = oracle(&current, &expected, true, coefficient);
        pass.apply(&render, &source, true, coefficient)?;
        assert_eq!(
            pass.export(&render)?.pixels,
            expected,
            "compiled FIX{coefficient}"
        );
        assert_gui(&render, &pass, &expected)?;
        if coefficient == 1 {
            let at = ((dimensions[1] / 2 * dimensions[0] + 2) * 4) as usize;
            assert_eq!(expected[at], 253, "(0-255)*FIX1 floors to -2, not -1");
        }
    }
    assert!(pass.apply(&render, &source, true, 129).is_err());
    assert_eq!(
        pass.export(&render)?.pixels,
        expected,
        "refusal does not alter raw history"
    );
    let wrong = make_source(&render, [64, 7]);
    assert!(pass.apply(&render, &wrong, false, 0).is_err());
    assert_eq!(pass.export(&render)?.pixels, expected);
    pass.retire(&render);
    Ok(())
}

#[test]
#[ignore = "bounded host-AA raw history checkpoint and future replay"]
fn gpu_checkpoint_import_displays_raw_cut_without_advance_and_matches_future()
-> Result<(), Box<dyn std::error::Error>> {
    let render = render_state()?;
    let dimensions = [69, 5];
    let source = make_source(&render, dimensions);
    let mut warm = HostAaPass::new(&render, dimensions)?;
    let first = picture(dimensions, false);
    write(&render, &source, &first);
    warm.apply(&render, &source, false, 0)?;
    let second = picture(dimensions, true);
    write(&render, &source, &second);
    warm.apply(&render, &source, true, 51)?;
    let cut = warm.export(&render)?;
    assert_eq!(cut.pixels, oracle(&second, &first, true, 51));
    assert!(cut.pixels.chunks_exact(4).all(|pixel| pixel[3] == 51));
    let wire = serde_json::to_vec(&cut)?;
    let decoded: HostAaMediaState = serde_json::from_slice(&wire)?;
    decoded.validate()?;
    let mut cold = HostAaPass::new(&render, dimensions)?;
    cold.import(&render, &decoded)?;
    assert!(cold.initialized());
    assert_eq!(
        cold.export(&render)?,
        cut,
        "restore displays the saved cut without another blend"
    );
    assert_gui(&render, &cold, &cut.pixels)?;
    // An observer/readback/GUI access is not an accepted new picture.
    assert_eq!(cold.export(&render)?, cut);
    let bad = HostAaMediaState::new([5, 69], cut.pixels.clone())?;
    assert!(cold.import(&render, &bad).is_err());
    assert_eq!(cold.export(&render)?, cut);
    let mut future = cut.pixels;
    for (enabled, coefficient, alternate) in [
        (true, 0, false),
        (true, 12, true),
        (false, 0, false),
        (true, 128, true),
    ] {
        let current = picture(dimensions, alternate);
        write(&render, &source, &current);
        future = oracle(&current, &future, enabled, coefficient);
        warm.apply(&render, &source, enabled, coefficient)?;
        cold.apply(&render, &source, enabled, coefficient)?;
        assert_eq!(warm.export(&render)?.pixels, future);
        assert_eq!(cold.export(&render)?.pixels, future);
        assert_gui(&render, &cold, &future)?;
    }
    warm.retire(&render);
    cold.retire(&render);
    Ok(())
}
