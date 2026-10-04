use super::*;

/// A dissolve owns a frozen native RGBA picture. RGB's As/128 coefficient
/// must not convert its separately written framebuffer alpha to that scale.
#[test]
#[ignore = "requires GPU; raw captured alpha and restored dissolve image"]
fn captured_alpha_and_separate_blend_coefficient_survive_media_restore()
-> Result<(), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("dissolve alpha oracle"),
        size: wgpu::Extent3d {
            width: 640,
            height: 224,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: crate::scene_pass::COLOUR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let solid = |pixel: [u8; 4]| pixel.repeat(640 * 224);
    let write = |bytes: &[u8]| {
        queue.write_texture(
            target.as_image_copy(),
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(640 * 4),
                rows_per_image: Some(224),
            },
            target.size(),
        );
    };
    let frozen = solid([40, 80, 120, 192]);
    write(&frozen);
    let mut pass = DissolvePass::new(&device);
    pass.capture(&device, &queue, &view);
    let captured = pass.export_rgba(&device, &queue)?;
    assert_eq!(
        captured, frozen,
        "capture must preserve all eight alpha bits"
    );
    let mut restored = DissolvePass::new(&device);
    restored.import_rgba(&queue, &captured)?;
    assert_eq!(restored.export_rgba(&device, &queue)?, captured);

    let incoming = solid([200, 20, 90, 213]);
    for alpha in [0, 64, 128, 192, 255] {
        let colour = u32::from_le_bytes([128, 128, 128, alpha]);
        let mut outputs = Vec::new();
        for draw in [&pass, &restored] {
            write(&incoming);
            draw.draw(&device, &queue, &view, colour);
            let mut output_capture = DissolvePass::new(&device);
            output_capture.capture(&device, &queue, &view);
            outputs.push(output_capture.export_rgba(&device, &queue)?);
        }
        assert_eq!(outputs[0], outputs[1], "restored output, As{alpha}");
        assert!(
            outputs[0].chunks_exact(4).all(|pixel| pixel[3] == alpha),
            "framebuffer stores native As{alpha}, independently of RGB coefficient"
        );
        if alpha == 64 {
            assert_eq!(
                &outputs[0][..4],
                &[120, 50, 105, 64],
                "half-strength RGB retains raw alpha64"
            );
        }
    }
    Ok(())
}
