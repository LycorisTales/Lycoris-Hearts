//! GPU oracle for the GS's independent colour and texture interpolation.

use egui_wgpu::wgpu::{self, util::DeviceExt};

const SIZE: u32 = 64;
const ROW_BYTES: u32 = SIZE * 16;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
const NDC: [[f32; 2]; 3] = [[-0.75, -0.75], [0.75, -0.75], [0.0, 0.75]];
const CLIP_W: [f32; 3] = [1.0, 4.0, 2.0];
const COLOUR: [[f32; 4]; 3] = [
    [240.0, 32.0, 48.0, 64.0],
    [48.0, 224.0, 80.0, 96.0],
    [96.0, 128.0, 208.0, 192.0],
];
const COLOUR_BYTES: [[u8; 4]; 3] = [[240, 32, 48, 64], [48, 224, 80, 96], [96, 128, 208, 192]];
const UV: [[f32; 2]; 3] = [[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]];

const PROBE_FRAGMENT: &str = r#"
struct InterpolationProbeOutput {
    @location(0) colour: vec4<f32>,
    @location(1) texture_coordinate: vec4<f32>,
}

@fragment fn fs_interpolation_probe(input: VertexOutput) -> InterpolationProbeOutput {
    var out: InterpolationProbeOutput;
    out.colour = input.colour;
    out.texture_coordinate = vec4(resolved_texture_coordinate(input), 0.0, 1.0);
    return out;
}
"#;

#[derive(Debug)]
struct Sample {
    colour: [f32; 4],
    uv: [f32; 4],
}

fn target(device: &wgpu::Device, label: &str) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn read_pixel(
    device: &wgpu::Device,
    buffer: &wgpu::Buffer,
) -> Result<[f32; 4], Box<dyn std::error::Error>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    receiver.recv()??;
    let mapped = buffer.slice(..).get_mapped_range()?;
    let pixel_offset = (31usize * ROW_BYTES as usize) + (31usize * 16);
    let mut result = [0.0f32; 4];
    for (lane, value) in result.iter_mut().enumerate() {
        let at = pixel_offset + lane * 4;
        let bytes: [u8; 4] = mapped[at..at + 4].try_into()?;
        *value = f32::from_le_bytes(bytes);
    }
    drop(mapped);
    buffer.unmap();
    Ok(result)
}

fn camera_bytes(eye: [f32; 3]) -> Vec<u8> {
    // Production vs_main computes dot(row, vec4(point, 1)). Point.z is the
    // chosen clip W; these rows therefore emit (point.x, point.y, .5W, W).
    let clip = [
        [1.0f32, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 0.5, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let view = [[0.0f32; 4]; 4];
    clip.into_iter()
        .chain(view)
        .flatten()
        .chain([0.0f32; 8])
        .chain([eye[0], eye[1], eye[2], 1.0])
        .flat_map(f32::to_le_bytes)
        .collect()
}

fn vertex_bytes(unequal: bool, sphere_map: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(3 * 40);
    for index in 0..3 {
        let w = if unequal { CLIP_W[index] } else { 1.0 };
        for value in [NDC[index][0] * w, NDC[index][1] * w, w] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for value in UV[index] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&COLOUR_BYTES[index]);
        bytes.extend_from_slice(&(if sphere_map { 16u32 } else { 0 }).to_le_bytes());
        for value in [1.0f32, 0.0, 0.0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    bytes
}

fn render(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    shader: &wgpu::ShaderModule,
    unequal: bool,
    sphere_map: bool,
    eye: [f32; 3],
) -> Result<Sample, Box<dyn std::error::Error>> {
    let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("interpolation oracle camera layout"),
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
    let camera = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("interpolation oracle camera"),
        contents: &camera_bytes(eye),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let camera_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("interpolation oracle camera bind"),
        layout: &camera_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: camera.as_entire_binding(),
        }],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("interpolation oracle layout"),
        bind_group_layouts: &[Some(&camera_layout)],
        ..Default::default()
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("production scene interpolation oracle"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 40,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3, 1 => Float32x2, 2 => Uint8x4, 3 => Uint32,
                    4 => Float32x3
                ],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_interpolation_probe"),
            compilation_options: Default::default(),
            targets: &[
                Some(wgpu::ColorTargetState {
                    format: FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                Some(wgpu::ColorTargetState {
                    format: FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
            ],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("interpolation oracle production vertices"),
        contents: &vertex_bytes(unequal, sphere_map),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let colour = target(device, "linear RGBA target");
    let uv = target(device, "perspective UV target");
    let colour_view = colour.create_view(&Default::default());
    let uv_view = uv.create_view(&Default::default());
    let readback = |label| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: u64::from(ROW_BYTES) * u64::from(SIZE),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        })
    };
    let colour_readback = readback("linear RGBA readback");
    let uv_readback = readback("perspective UV readback");
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("production scene interpolation oracle pass"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment {
                    view: &colour_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: &uv_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                }),
            ],
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &camera_bind, &[]);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.draw(0..3, 0..1);
    }
    let extent = wgpu::Extent3d {
        width: SIZE,
        height: SIZE,
        depth_or_array_layers: 1,
    };
    encoder.copy_texture_to_buffer(
        colour.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &colour_readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(ROW_BYTES),
                rows_per_image: Some(SIZE),
            },
        },
        extent,
    );
    encoder.copy_texture_to_buffer(
        uv.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &uv_readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(ROW_BYTES),
                rows_per_image: Some(SIZE),
            },
        },
        extent,
    );
    queue.submit([encoder.finish()]);
    Ok(Sample {
        colour: read_pixel(device, &colour_readback)?,
        uv: read_pixel(device, &uv_readback)?,
    })
}

fn barycentric(point: [f32; 2]) -> [f32; 3] {
    let screen = NDC.map(|[x, y]| [(x + 1.0) * SIZE as f32 * 0.5, (1.0 - y) * SIZE as f32 * 0.5]);
    let [a, b, c] = screen;
    let denominator = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
    let first =
        ((b[1] - c[1]) * (point[0] - c[0]) + (c[0] - b[0]) * (point[1] - c[1])) / denominator;
    let second =
        ((c[1] - a[1]) * (point[0] - c[0]) + (a[0] - c[0]) * (point[1] - c[1])) / denominator;
    [first, second, 1.0 - first - second]
}

fn interpolate<const LANES: usize>(values: [[f32; LANES]; 3], weights: [f32; 3]) -> [f32; LANES] {
    std::array::from_fn(|lane| {
        values
            .iter()
            .zip(weights)
            .map(|(value, weight)| value[lane] * weight)
            .sum()
    })
}

fn perspective<const LANES: usize>(values: [[f32; LANES]; 3], weights: [f32; 3]) -> [f32; LANES] {
    let denominator: f32 = weights
        .iter()
        .zip(CLIP_W)
        .map(|(weight, w)| weight / w)
        .sum();
    std::array::from_fn(|lane| {
        values
            .iter()
            .zip(weights.iter().zip(CLIP_W))
            .map(|(value, (weight, w))| value[lane] * weight / w)
            .sum::<f32>()
            / denominator
    })
}

fn sphere_stq(point: [f32; 3], normal: [f32; 3], eye: [f32; 3]) -> [f32; 3] {
    let unit = |value: [f32; 3]| {
        let length = value.iter().map(|lane| lane * lane).sum::<f32>().sqrt();
        value.map(|lane| lane / length.max(1.0e-12))
    };
    let n = unit(normal);
    let w = unit(std::array::from_fn(|lane| eye[lane] - point[lane]));
    let dot = n.iter().zip(w).map(|(a, b)| a * b).sum::<f32>();
    let r: [f32; 3] = std::array::from_fn(|lane| 2.0 * dot * n[lane] - w[lane]);
    let q = (8.0 * (1.0 - r[1])).max(1.0e-12).sqrt();
    [r[0] + 0.5 * q, r[2] + 0.5 * q, q]
}

fn sphere_uv(point: [f32; 3], normal: [f32; 3], eye: [f32; 3]) -> [f32; 2] {
    let [s, t, q] = sphere_stq(point, normal, eye);
    [s / q, t / q]
}

fn close(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() < 5.0e-4,
        "{label}: GPU {actual} != analytic {expected}"
    );
}

/// Actual pass-B UVs decoded from `references/ethqueen.p2s`'s retained GIF
/// path-1 ring. Positions/normals are Queen idle 1.25 with the independently
/// solved +42.561-degree root heading; batch offsets name the native source.
#[test]
fn selector_8_matches_retained_ethereal_queen_gif_vertices() {
    let eye = [0.0, -147.629_04, -400.0];
    let samples = [
        // GIF batch 0x14826, record 0, vertex 0.
        (
            [-57.592_59, -212.702_85, -6.330_234_5],
            [0.043_951_51, 0.028_292_911, 0.998_632_9],
            [0.427_017_33, 0.195_898_89],
        ),
        // GIF batch 0x15AE6, record 3, vertex 7.
        (
            [-3.399_091_7, -176.437_44, -38.625_49],
            [0.967_957_2, 0.119_206_436, 0.221_017_03],
            [0.366_880_77, 0.802_211_2],
        ),
        // GIF batch 0x182C6, record 10, vertex 3.
        (
            [42.624_275, -221.132_49, -128.835_43],
            [0.828_181_6, 0.163_623_33, 0.536_043_4],
            [0.255_139_32, 0.592_292_85],
        ),
        // GIF batches 0x1CE66..0x1D1C6, record 20, vertex 5.
        (
            [-5.850_069, -150.821_37, -44.973_9],
            [0.928_754_4, 0.305_225_73, 0.210_362_5],
            [0.375_823_65, 0.806_312_56],
        ),
        // GIF batches 0x247F6..0x24A36, record 35, vertex 2.
        (
            [9.412_601, -141.774_43, -126.305_92],
            [0.970_209_84, 0.130_141_82, 0.204_342_48],
            [0.349_945_04, 0.811_997_7],
        ),
        // GIF batches 0x2C056..0x2C396, record 50, vertex 8.
        (
            [-61.556_076, -112.193_44, -15.534_224],
            [0.027_071_238, -0.089_668_386, 0.995_603_7],
            [0.413_931_94, 0.112_140_12],
        ),
        // GIF batches 0x338D6..0x33B16, record 65, vertex 4.
        (
            [-87.406_525, -205.853_27, 9.722_958],
            [0.310_253_05, 0.167_948_34, 0.935_700_95],
            [0.287_270_37, 0.332_510_38],
        ),
        // GIF batches 0x3B3F6..0x3B606, record 80, vertex 0.
        (
            [-7.766_254_4, -165.861_91, -23.195_696],
            [0.997_437_7, 0.021_255_268, 0.068_308_115],
            [0.460_748, 0.842_318_06],
        ),
    ];
    for (index, (point, normal, native)) in samples.into_iter().enumerate() {
        let got = sphere_uv(point, normal, eye);
        for lane in 0..2 {
            let error = (got[lane] - native[lane]).abs() * 4096.0;
            assert!(
                error <= 5.12,
                "native sample {index} lane {lane}: {error}/4096 exceeds the retained-ring maximum"
            );
        }
    }
}

/// The production scene vertex shader must give the GS Gouraud walk all four
/// RGBA lanes in screen space while retaining Q correction on both ST lanes.
/// The equal-W draw is the ordinary control where both laws agree.
#[test]
#[ignore = "requires a DX12 wgpu adapter; run explicitly in the GPU gate"]
fn production_scene_rgba_is_screen_linear_while_uv_remains_perspective_corrected()
-> Result<(), Box<dyn std::error::Error>> {
    let mut source = include_str!("../../src/scene_pass.wgsl").to_owned();
    source.push_str(PROBE_FRAGMENT);
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    eprintln!("scene interpolation GPU adapter: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("production scene pass plus interpolation probe"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let unequal = render(&device, &queue, &shader, true, false, [0.0; 3])?;
    let equal = render(&device, &queue, &shader, false, false, [0.0; 3])?;
    let sphere_eye = [0.0, 4.0, 8.0];
    let sphere = render(&device, &queue, &shader, true, true, sphere_eye)?;
    let sphere_moved = render(&device, &queue, &shader, true, true, [8.0, 4.0, 8.0])?;

    let weights = barycentric([31.5, 31.5]);
    let colour_linear = interpolate(COLOUR, weights);
    let colour_perspective = perspective(COLOUR, weights);
    let uv_linear = interpolate(UV, weights);
    let uv_perspective = perspective(UV, weights);
    eprintln!(
        "scene interpolation sample: weights={weights:?} unequal={unequal:?} equal={equal:?} \
         rgba_linear={colour_linear:?} rgba_perspective={colour_perspective:?} \
         uv_linear={uv_linear:?} uv_perspective={uv_perspective:?}"
    );

    for lane in 0..4 {
        close(
            unequal.colour[lane],
            colour_linear[lane],
            &format!("unequal-w RGBA lane {lane}"),
        );
        assert!(
            (unequal.colour[lane] - colour_perspective[lane]).abs() > 2.0,
            "RGBA lane {lane} did not distinguish linear from perspective"
        );
        close(
            equal.colour[lane],
            colour_linear[lane],
            &format!("equal-w RGBA lane {lane}"),
        );
    }
    for lane in 0..2 {
        close(
            unequal.uv[lane],
            uv_perspective[lane],
            &format!("unequal-w UV lane {lane}"),
        );
        assert!(
            (unequal.uv[lane] - uv_linear[lane]).abs() > 0.02,
            "UV lane {lane} did not retain perspective correction"
        );
        close(
            equal.uv[lane],
            uv_linear[lane],
            &format!("equal-w UV lane {lane}"),
        );
    }
    close(unequal.uv[2], 0.0, "UV padding z");
    close(unequal.uv[3], 1.0, "UV padding w");

    // Selector 8's Q is its sphere denominator, independent of clip W. The GS
    // walks raw STQ in screen space and divides after interpolation.
    let sphere_raw: [[f32; 3]; 3] = std::array::from_fn(|index| {
        let w = CLIP_W[index];
        sphere_stq(
            [NDC[index][0] * w, NDC[index][1] * w, w],
            [1.0, 0.0, 0.0],
            sphere_eye,
        )
    });
    let [s, t, q] = interpolate(sphere_raw, weights);
    close(sphere.uv[0], s / q, "sphere-map STQ lane S/Q");
    close(sphere.uv[1], t / q, "sphere-map STQ lane T/Q");
    assert!(
        (sphere.uv[0] - sphere_moved.uv[0]).abs() > 0.01
            || (sphere.uv[1] - sphere_moved.uv[1]).abs() > 0.01,
        "selector-8 UV did not follow the camera eye"
    );
    Ok(())
}
