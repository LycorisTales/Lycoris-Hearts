//! GPU oracles for the UV-island clamp: the mip level of a tap it holds, and
//! an island it leaves unclamped.

use super::*;
use materials::{Anisotropy, TextureFilter, TextureFiltering};

const SIZE: u32 = 64;
const DARK: [u8; 4] = [30, 20, 10, 128];
const LIGHT: [u8; 4] = [200, 180, 160, 128];

/// One opaque textured triangle over the whole target, on a 256x256 image
/// that is light but for texels (0, 0) and (1, 1). Its UV moves
/// `texels_per_pixel` texels per pixel, u along x and v along y, and crosses
/// the corner those two texels share between pixels 32 and 33. Its island is
/// texel (1, 1)'s cell alone, the box [1/256, 2/256] on both axes, so the
/// clamp holds every pixel's tap at that texel's centre.
fn draw_held_island(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    filtering: TextureFiltering,
    texels_per_pixel: f32,
) -> io::Result<Vec<[u8; 4]>> {
    let mut pixels = vec![LIGHT; 256 * 256];
    pixels[0] = DARK;
    pixels[256 + 1] = DARK;
    let along = |centre: f32| 1.0 + (centre - 33.0) * texels_per_pixel;
    draw_island(
        device,
        queue,
        filtering,
        pixels,
        |[x, y]| [along(x), along(y)],
        [1.0, 2.0, 1.0, 2.0],
    )
}

/// One opaque textured triangle over the whole target, on the 256x256 image
/// `pixels`. `uv` gives the UV, in texels, at a target position in pixels;
/// every corner carries the island box `bounds`, `[lowest u, highest u,
/// lowest v, highest v]` in texels.
fn draw_island(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    filtering: TextureFiltering,
    pixels: Vec<[u8; 4]>,
    uv: impl Fn([f32; 2]) -> [f32; 2],
    bounds: [f32; 4],
) -> io::Result<Vec<[u8; 4]>> {
    let mut library = MaterialLibrary::new_with_filter(
        device,
        queue,
        1 << 20,
        TextureFilter::Bilinear,
        filtering,
    )?;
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

    // Pixel (column, row)'s centre is at ((ndc.x + 1) * 32, (1 - ndc.y) * 32).
    let mut bytes = Vec::new();
    for [x, y] in [[-1.0f32, -1.0], [3.0, -1.0], [-1.0, 3.0]] {
        let [u, v] = uv([(x + 1.0) * 32.0, (1.0 - y) * 32.0]);
        for value in [x, y, 0.0, u / 256.0, v / 256.0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&[128; 4]);
        bytes.extend_from_slice(&(FLAG_TEXTURED | FLAG_UV_ISLAND).to_le_bytes());
        bytes.extend_from_slice(&[0; ISLAND_LANE_OFFSET - 28]);
        for bound in bounds {
            bytes.extend_from_slice(&(bound / 256.0).to_le_bytes());
        }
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

/// The default adapter's device, or `None` on a machine without one.
fn device() -> io::Result<Option<(wgpu::Device, wgpu::Queue)>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()));
    let Ok(adapter) = adapter else {
        return Ok(None);
    };
    pollster::block_on(adapter.request_device(&Default::default()))
        .map(Some)
        .map_err(io::Error::other)
}

fn assert_dark(pixels: &[[u8; 4]], what: &str) {
    for pixel in pixels {
        for (lane, dark) in pixel.iter().zip(DARK).take(3) {
            assert!(lane.abs_diff(dark) <= 1, "{what} {pixel:?}");
        }
    }
}

/// The held tap reads only the dark texel (1, 1), and its UV moves a
/// fraction of a texel per pixel, so the mip modes draw exactly the base
/// level's picture.
#[test]
fn a_held_island_tap_reads_the_base_level_when_magnified() -> io::Result<()> {
    let Some((device, queue)) = device()? else {
        return Ok(());
    };
    let console = draw_held_island(&device, &queue, TextureFiltering::Console, 1.0 / 64.0)?;
    assert_dark(&console, "console");
    for filtering in [
        TextureFiltering::Mipmapped,
        TextureFiltering::Anisotropic(Anisotropy::X16),
    ] {
        let pixels = draw_held_island(&device, &queue, filtering, 1.0 / 64.0)?;
        for (index, (pixel, base)) in pixels.iter().zip(&console).enumerate() {
            let at = (index % SIZE as usize, index / SIZE as usize);
            assert_eq!(pixel, base, "{filtering:?} at {at:?}");
        }
    }
    Ok(())
}

/// The same held tap under a UV that moves four texels per pixel on both
/// axes. The mip level is the UV's footprint, level 2, where the dark texels
/// are mixed with light ones; the held tap itself never moves, and taking its
/// footprint would read the dark base level.
#[test]
fn a_held_island_tap_takes_the_mip_level_of_its_minified_uv() -> io::Result<()> {
    let Some((device, queue)) = device()? else {
        return Ok(());
    };
    let console = draw_held_island(&device, &queue, TextureFiltering::Console, 4.0)?;
    assert_dark(&console, "console");
    for filtering in [
        TextureFiltering::Mipmapped,
        TextureFiltering::Anisotropic(Anisotropy::X16),
    ] {
        for pixel in draw_held_island(&device, &queue, filtering, 4.0)? {
            for (lane, dark) in pixel.iter().zip(DARK).take(3) {
                assert!(*lane > dark + 20, "{filtering:?} {pixel:?}");
            }
        }
    }
    Ok(())
}

/// A cap drawn at the single v 254.9375, on rows that alternate dark and
/// light, lies inside one texel cell on v and has no texels of its own there.
/// Its taps blend rows 254 and 255 nine to seven, as an unclamped tap does,
/// rather than being held on dark row 254 alone.
#[test]
fn a_zero_height_island_blends_the_rows_around_its_v() -> io::Result<()> {
    let Some((device, queue)) = device()? else {
        return Ok(());
    };
    let rows = (0..256 * 256)
        .map(|index| if index / 256 % 2 == 0 { DARK } else { LIGHT })
        .collect();
    let v = 254.9375;
    let pixels = draw_island(
        &device,
        &queue,
        TextureFiltering::Console,
        rows,
        |[x, _]| [60.0 + x / 4.0, v],
        [1.0, 255.0, v, v],
    )?;
    for pixel in pixels {
        for ((lane, dark), light) in pixel.iter().zip(DARK).zip(LIGHT).take(3) {
            let blend = (u16::from(dark) * 9 + u16::from(light) * 7) / 16;
            assert!(u16::from(*lane).abs_diff(blend) <= 2, "{pixel:?}");
        }
    }
    Ok(())
}
