use super::*;
use lycoris_render::overlay::{self, Aspect, OverlayKind, PlaneRect, TextureRef};

#[test]
fn magnified_sprite_cannot_filter_opaque_art_outside_its_uv_window() -> io::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter =
        pollster::block_on(instance.request_adapter(&Default::default())).map_err(other)?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&Default::default())).map_err(other)?;
    let mut pass = OverlayPass::new(&device, &queue)?;
    // The supplied Leader sprite starts in transparent texels immediately
    // beside opaque atlas art. At 1:1 its sample centres never cross the seam.
    let image = OverlayImage {
        key: TextureKey { id: 1, revision: 1 },
        dimensions: [2, 1],
        pixels: vec![[0, 0, 0, 128], [0; 4]].into(),
        sdf: None,
    };
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("magnified atlas edge regression"),
        size: wgpu::Extent3d {
            width: 64,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOUR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    for (uv, linear) in [
        ([0.5, 0.0, 1.0, 1.0], true),
        ([1.0, 0.0, 0.5, 1.0], true),
        ([0.5, 0.0, 1.0, 1.0], false),
        ([1.0, 0.0, 0.5, 1.0], false),
    ] {
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        queue.submit([encoder.finish()]);
        let mut quad = item(1, 0);
        quad.space = overlay::Space::Screen;
        quad.texture = Some(TextureRef { key: image.key, uv });
        quad.kind = OverlayKind::ScriptSprite {
            points: [[0.0f64, 0.0], [4.0, 0.0], [0.0, 4.0], [4.0, 4.0]]
                .map(|point| point.map(f64::to_bits)),
            tfx: 0,
            tcc: 1,
            filter: 3,
            alpha_fix: None,
        };
        if !linear {
            quad.kind = OverlayKind::Quad;
            quad.rect = [0.5, 0.5, 4.0, 3.0];
        }
        pass.composite(
            &device,
            &queue,
            OverlayDraw {
                target: &view,
                canvas: [64, 4],
                placement: &Placement::new([64, 4], Aspect::NARROW)?,
                items: &[quad],
                images: std::slice::from_ref(&image),
            },
        )?;
        let pixels = read_texture(&device, &queue, &target, 64, 4)?;
        assert!(
            pixels.chunks_exact(4).all(|p| p[..3] == [255; 3]),
            "opaque neighbouring art bled into a transparent sprite: {pixels:?}"
        );
    }
    Ok(())
}

#[test]
fn only_referenced_unique_images_consume_the_overlay_budget() -> io::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter =
        pollster::block_on(instance.request_adapter(&Default::default())).map_err(other)?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&Default::default())).map_err(other)?;
    let mut pass = OverlayPass::with_texture_budget(&device, &queue, 4)?;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("referenced overlay budget regression"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOUR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let image = OverlayImage {
        key: TextureKey { id: 1, revision: 1 },
        dimensions: [1, 1],
        pixels: vec![[128; 4]].into(),
        sdf: None,
    };
    let unused = OverlayImage {
        key: TextureKey { id: 2, revision: 1 },
        dimensions: [64, 64],
        pixels: vec![[128; 4]; 4096].into(),
        sdf: None,
    };
    let mut quad = item(1, 0);
    quad.texture = Some(TextureRef {
        key: image.key,
        uv: [0.0, 0.0, 1.0, 1.0],
    });
    let frame = pass.composite(
        &device,
        &queue,
        OverlayDraw {
            target: &target.create_view(&Default::default()),
            canvas: [4, 4],
            placement: &Placement::new([4, 4], Aspect::NARROW)?,
            items: &[quad],
            images: &[image.clone(), unused, image],
        },
    )?;
    assert_eq!(frame.textures.live, 1);
    assert_eq!(frame.textures.live_bytes, 4);
    assert_eq!(frame.textures.uploads, 1);
    Ok(())
}

fn item(priority: u16, sequence: u32) -> OverlayItem {
    overlay::plane_quad(
        PlaneRect {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
        },
        [0x8080_8080; 4],
        None,
        priority,
        sequence,
    )
}

#[test]
fn the_order_check_accepts_the_engine_order_and_names_a_violation() {
    assert!(verify_order(&[item(55, 0), item(50, 1), item(10, 2)]).is_ok());
    assert!(verify_order(&[item(50, 0), item(50, 1)]).is_ok());
    let error = match verify_order(&[item(10, 0), item(50, 1)]) {
        Ok(()) => panic!("an out-of-order list was accepted"),
        Err(error) => error.to_string(),
    };
    assert!(error.contains("overlay_order_violation"), "{error}");
    // Equal priority with a descending sequence is also a violation.
    assert!(verify_order(&[item(50, 3), item(50, 1)]).is_err());
}

#[test]
fn the_order_check_uses_helper_submission_before_local_sprite_depth() {
    let mut fence = item(32, 2);
    fence.helper_priority = Some(0x000f_effe);
    let text = item(50, 1);
    let fade = item(10, 3);
    assert!(verify_order(&[fence.clone(), text.clone(), fade.clone()]).is_ok());
    assert!(verify_order(&[text.clone(), fence.clone(), fade.clone()]).is_err());
    let mut items = vec![fade, text, fence];
    overlay::submission_order(&mut items);
    assert!(verify_order(&items).is_ok());
    assert_eq!(
        items.iter().map(|item| item.priority).collect::<Vec<_>>(),
        [32, 50, 10]
    );
}

#[test]
fn a_placement_is_derived_from_the_capture_target_it_will_draw_into() {
    let placement = match capture_placement(CaptureTarget::default(), Aspect::WIDE) {
        Ok(placement) => placement,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(placement.canvas, [1280, 720]);
    assert_eq!(placement.frame.width, 1280);
    assert_eq!(placement.plane.width, 960);
}

#[test]
fn the_flag_word_follows_the_item_not_the_pipeline() {
    let untextured = item(50, 0);
    assert!(!untextured.textured());
    assert_eq!(untextured.blend, BlendMode::Alpha);
    let textured = overlay::glyph_quad(
        PlaneRect {
            x: 0,
            y: 0,
            width: 22,
            height: 44,
        },
        0x8080_8080,
        TextureRef {
            key: TextureKey { id: 4, revision: 2 },
            uv: [0.0, 0.0, 1.0, 1.0],
        },
        1,
    );
    assert!(textured.textured());
    assert_eq!(textured.kind, OverlayKind::Glyph);
    // The three flags this pass sets, restated from the item's own fields.
    assert_eq!(FLAG_TEXTURED | FLAG_PREMULTIPLY | FLAG_SDF, 7);
}

/// A UV window names exactly one cell, and the field flags are read by it.
#[test]
fn a_uv_window_names_the_cell_whose_flag_the_pass_reads() {
    let atlas = lycoris_render::overlay::SdfAtlas {
        palette: lycoris_render::font_glyphs::BankPalette::DIALOGUE,
        columns: 16,
        rows: 3,
        field: (0..48).map(|index| index % 3 == 0).collect(),
    };
    for index in 0..48u32 {
        let uv = match overlay::atlas_uv(index, 16, 3) {
            Ok(uv) => uv,
            Err(error) => panic!("{error}"),
        };
        assert_eq!(
            atlas.cell_is_field(uv),
            index % 3 == 0,
            "cell {index} at {uv:?}"
        );
    }
    // A window outside the atlas names no cell rather than a wrong one.
    assert!(!atlas.cell_is_field([2.0, 2.0, 3.0, 3.0]));
    assert!(!atlas.cell_is_field([-1.0, 0.0, 0.0, 1.0]));
}

/// **The measurement.** The ring's width on screen, and the same `a` drawn
/// at eight sub-pixel phases and two canvas sizes.
///
/// It runs the whole pass on a real device and reads the picture back, so
/// what it measures is the drawn ring and not the atlas. Skipped, loudly,
/// where no adapter or no copy of the typeface is present — the font is
/// never distributed with this workspace.
#[test]
fn the_field_draws_the_measured_ring_and_does_not_change_with_sub_pixel_phase() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("skipped: no GPU adapter");
        return;
    };
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
    else {
        eprintln!("skipped: no device");
        return;
    };
    let cases = match check_sdf_glyph(&device, &queue) {
        Ok(Some(cases)) => cases,
        Ok(None) => {
            eprintln!("skipped: no cut of the family is installed");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    for case in &cases {
        println!(
            "{}: {:.4} px per plane unit, ring {:.3} across / {:.3} down plane units, \
             ink {:.4} per square plane unit",
            case.name, case.pixels_per_plane, case.ring_across, case.ring_down, case.ink_density
        );
    }
    // 1. The ring. OUTLINE_RING is 2.125 cell units, and a cell unit is
    //    22/32 of a plane unit across and 44/32 down.
    let across = f64::from(lycoris_render::font_glyphs::OUTLINE_RING) * 22.0 / 32.0;
    let down = f64::from(lycoris_render::font_glyphs::OUTLINE_RING) * 44.0 / 32.0;
    let mut rings = 0;
    for case in cases
        .iter()
        .filter(|case| case.glyph == 'H' && case.name.starts_with("SignedDistance"))
    {
        rings += 1;
        let tolerance = 1.0 / case.pixels_per_plane;
        assert!(
            (case.ring_across - across).abs() < tolerance,
            "{}: the ring is {across:.3} plane units across, measured {:.3}",
            case.name,
            case.ring_across
        );
        assert!(
            (case.ring_down - down).abs() < tolerance,
            "{}: the ring is {down:.3} plane units down, measured {:.3}",
            case.name,
            case.ring_down
        );
    }
    assert!(rings >= 2, "only {rings} ring measurements were taken");
    // 2. The sub-pixel phase. The same `a`, drawn at eight plane positions,
    //    must carry the same ink whatever fraction of a pixel it lands on.
    let spread = |wanted: &str| -> (f64, f64) {
        let inks: Vec<f64> = cases
            .iter()
            .filter(|case| case.name.starts_with(wanted) && case.glyph == 'a')
            .map(|case| case.ink_density)
            .collect();
        let count = inks.len().max(1) as f64;
        let mean = inks.iter().sum::<f64>() / count;
        let worst = inks
            .iter()
            .map(|ink| (ink - mean).abs())
            .fold(0.0f64, f64::max);
        (mean, if mean > 0.0 { worst / mean } else { 0.0 })
    };
    let (field_mean, field_spread) = spread("SignedDistance");
    let (colour_mean, colour_spread) = spread("Colour");
    println!(
        "ink density: field {field_mean:.4} +/-{:.3}%, colour {colour_mean:.4} +/-{:.3}%",
        field_spread * 100.0,
        colour_spread * 100.0
    );
    assert!(field_mean > 0.0 && colour_mean > 0.0, "nothing was drawn");
    assert!(
        field_spread < 0.01,
        "the field path's ink moves by {:.3}% with the sub-pixel phase",
        field_spread * 100.0
    );
    assert!(
        field_spread < colour_spread,
        "the field path ({:.3}%) is not steadier than the point-sampled colour raster \
         ({:.3}%)",
        field_spread * 100.0,
        colour_spread * 100.0
    );
}
