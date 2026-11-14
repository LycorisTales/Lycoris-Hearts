//! GPU oracle for the mip level of a tap the UV-island clamp has snapped.

use super::*;
use materials::{Anisotropy, TextureFilter, TextureFiltering};

const SIZE: u32 = 64;
const DARK: [u8; 4] = [30, 20, 10, 128];
const LIGHT: [u8; 4] = [200, 180, 160, 128];

/// One opaque textured triangle over the whole target. Its UV runs along x
/// across the corner texels (0, 0) and (1, 1) of a 256x256 image share, in
/// steps of 1/64 texel per pixel, and its island lanes are zero, as an island
/// one point wide has. The clamp snaps every pixel to one of those two texel
/// centres, switching between columns 32 and 33. Only those two texels are
/// dark; every coarser level mixes them with light ones.
fn draw_snapped_island(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    filtering: TextureFiltering,
) -> io::Result<Vec<[u8; 4]>> {
    let mut library = MaterialLibrary::new_with_filter(
        device,
        queue,
        1 << 20,
        TextureFilter::Bilinear,
        filtering,
    )?;
    let mut pixels = vec![LIGHT; 256 * 256];
    pixels[0] = DARK;
    pixels[256 + 1] = DARK;
    let image = library.upload(
        device,
        queue,
        &lycoris_formats::fis::RgbaImage {
            dimensions: [256, 256],
            pixels,
            alpha: lycoris_formats::fis::AlphaScale::GsStored,
        },
        materials::AddressMode::Repeat,
    )?;

    let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("mip footprint camera"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    // Identity clip and view rows with z mid-volume; fog, eye and far plane zero.
    let mut camera = [0u8; CAMERA_UNIFORM_BYTES as usize];
    for (word, value) in [
        (0usize, 1.0f32),
        (5, 1.0),
        (11, 0.5),
        (15, 1.0),
        (16, 1.0),
        (21, 1.0),
        (26, 1.0),
        (31, 1.0),
    ] {
        camera[word * 4..word * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mip footprint camera"),
        contents: &camera,
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let camera_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("mip footprint camera"),
        layout: &camera_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: camera_buffer.as_entire_binding(),
        }],
    });
    let feedback_layout = scene_feedback::layout(device, 1);
    let snapshot = GsBlendSnapshot::new(device, &feedback_layout, [SIZE; 2], 1)?;
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("mip footprint"),
        bind_group_layouts: &[
            Some(&camera_layout),
            Some(library.layout()),
            Some(&feedback_layout),
        ],
        ..Default::default()
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("scene pass"),
        source: wgpu::ShaderSource::Wgsl(scene_shader_source(1)),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("mip footprint"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: VERTEX_STRIDE,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3, 1 => Float32x2, 2 => Uint8x4, 3 => Uint32,
                    4 => Float32x3, 5 => Float32x4
                ],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: COLOUR_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });

    // Pixel x's centre is at (ndc + 1) * 32; the coordinate there, in texels
    // on both axes, is 1 + (centre - 33) / 64.
    let mut bytes = Vec::new();
    for [x, y] in [[-1.0f32, -1.0], [3.0, -1.0], [-1.0, 3.0]] {
        let texels = 1.0 + ((x + 1.0) * 32.0 - 33.0) / 64.0;
        for value in [x, y, 0.0, texels / 256.0, texels / 256.0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&[128; 4]);
        bytes.extend_from_slice(&(FLAG_TEXTURED | FLAG_UV_ISLAND).to_le_bytes());
        bytes.extend_from_slice(&[0; VERTEX_STRIDE_BYTES - 28]);
    }
    let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mip footprint vertices"),
        contents: &bytes,
        usage: wgpu::BufferUsages::VERTEX,
    });

    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mip footprint target"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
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
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("mip footprint"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &camera_bind, &[]);
        pass.set_bind_group(
            1,
            library
                .bind(image)
                .ok_or_else(|| other("test material missing"))?,
            &[],
        );
        pass.set_bind_group(2, snapshot.feedback_bind(), &[]);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.draw(0..3, 0..1);
    }
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("mip footprint readback"),
        size: u64::from(SIZE) * u64::from(SIZE) * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: None,
            },
        },
        target.size(),
    );
    queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(other)?;
    receiver.recv().map_err(other)?.map_err(other)?;
    let mapped = readback.slice(..).get_mapped_range().map_err(other)?;
    let pixels = mapped.as_chunks::<4>().0.to_vec();
    drop(mapped);
    readback.unmap();
    Ok(pixels)
}

/// The snapped tap reads only the two dark texels, and its UV moves a
/// fraction of a texel per pixel, so the mip modes draw exactly the base
/// level's picture. The snap's own step between columns 32 and 33 is no
/// footprint: taking it for one pulled the light coarser levels into them.
#[test]
fn a_snapped_island_tap_keeps_the_footprint_of_its_uv() -> io::Result<()> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
    let Ok(adapter) = adapter else {
        return Ok(());
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(io::Error::other)?;
    let console = draw_snapped_island(&device, &queue, TextureFiltering::Console)?;
    for pixel in &console {
        for (lane, dark) in pixel.iter().zip(DARK).take(3) {
            assert!(lane.abs_diff(dark) <= 1, "console {pixel:?}");
        }
    }
    for filtering in [
        TextureFiltering::Mipmapped,
        TextureFiltering::Anisotropic(Anisotropy::X16),
    ] {
        let pixels = draw_snapped_island(&device, &queue, filtering)?;
        for (index, (pixel, base)) in pixels.iter().zip(&console).enumerate() {
            let at = (index % SIZE as usize, index / SIZE as usize);
            assert_eq!(pixel, base, "{filtering:?} at {at:?}");
        }
    }
    Ok(())
}
