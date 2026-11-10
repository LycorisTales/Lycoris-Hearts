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
            window: None,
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
    // A shared key draws in emission order and is counted, not refused: a
    // refused overlay holds the game on its last picture (§156).
    assert_eq!(
        verify_order(&[item(50, 1), item(50, 1), item(10, 2)]).ok(),
        Some(1)
    );
    let error = match verify_order(&[item(10, 0), item(50, 1)]) {
        Ok(_) => panic!("an out-of-order list was accepted"),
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
