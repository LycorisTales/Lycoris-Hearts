//! Fixed finite qualification for the RGBA16Float acceptance mask.
//! The arithmetic workload is the centrally qualified 11,264-transition oracle;
//! startup uses a bounded map wait and never reads back gameplay targets.
use crate::pass_timing::TimedPasses;
use egui_wgpu::wgpu::{self, util::DeviceExt};
use std::time::{Duration, Instant};

fn check_deadline(deadline: Instant) -> Result<(), String> {
    if Instant::now() >= deadline {
        Err("finite mask qualification exceeded its startup deadline".into())
    } else {
        Ok(())
    }
}
fn buffer(
    device: &wgpu::Device,
    label: &str,
    data: &[u8],
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: data,
        usage,
    })
}
fn shader(device: &wgpu::Device, label: &str, source: String) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}
fn make_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    resources: &[wgpu::BindingResource<'_>],
) -> wgpu::BindGroup {
    let entries: Vec<_> = resources
        .iter()
        .enumerate()
        .map(|(binding, resource)| wgpu::BindGroupEntry {
            binding: binding as u32,
            resource: resource.clone(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("finite mask qualification"),
        layout,
        entries: &entries,
    })
}
fn specialized(source: &str, samples: u32) -> String {
    let (texture, parameter, index) = if samples == 1 {
        ("texture_2d<f32>", "", "0")
    } else {
        (
            "texture_multisampled_2d<f32>",
            ", @builtin(sample_index) gs_sample: u32",
            "gs_sample",
        )
    };
    source
        .replace("GS_DESTINATION_TEXTURE", texture)
        .replace("GS_SAMPLE_PARAM", parameter)
        .replace("GS_SAMPLE_INDEX", index)
}

const WIDTH: u32 = 128;
const HEIGHT: u32 = 88;
const COUNT: u32 = WIDTH * HEIGHT; // 11 * 1024 = 11,264 absent-bit transitions.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

fn pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    fragment: &str,
    samples: u32,
    blend: bool,
) -> wgpu::RenderPipeline {
    let addition = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("exhaustive mask transition"),
        layout: None,
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("fullscreen"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: FORMAT,
                blend: blend.then_some(wgpu::BlendState {
                    color: addition,
                    alpha: addition,
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

pub(super) fn run(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    samples: u32,
    deadline: Instant,
) -> Result<(), String> {
    check_deadline(deadline)?;
    let mut transitions = Vec::new();
    for bit_index in 0..11 {
        let bit = 1u32 << bit_index;
        for mask in 0..2048u32 {
            if mask & bit == 0 {
                transitions.push([mask, bit]);
            }
        }
    }
    assert_eq!(transitions.len(), COUNT as usize);
    let mut bytes = Vec::new();
    let mut expected = Vec::new();
    for pixel in 0..COUNT {
        for sample in 0..samples {
            // Every sample checks the complete domain, in a different spatial permutation.
            let [mask, bit] = transitions[((pixel + sample * 137) % COUNT) as usize];
            bytes.extend(mask.to_le_bytes());
            bytes.extend(bit.to_le_bytes());
            expected.push((mask + bit) as f32);
        }
    }
    let input = buffer(
        device,
        "all absent-bit transitions",
        &bytes,
        wgpu::BufferUsages::STORAGE,
    );
    let source = specialized(r#"
@group(0) @binding(0) var<storage, read> transitions: array<vec2<u32>>;
@vertex fn fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let points = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(points[index], 0., 1.);
}
@fragment fn seed(@builtin(position) position: vec4<f32> GS_SAMPLE_PARAM) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(position.xy);
    let pair = transitions[(pixel.y * WIDTH + pixel.x) * SAMPLES + u32(GS_SAMPLE_INDEX)];
    return vec4(f32(pair.x));
}
@fragment fn add(@builtin(position) position: vec4<f32> GS_SAMPLE_PARAM) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(position.xy);
    let pair = transitions[(pixel.y * WIDTH + pixel.x) * SAMPLES + u32(GS_SAMPLE_INDEX)];
    return vec4(f32(pair.y));
}
"#, samples).replace("WIDTH", &format!("{WIDTH}u")).replace("SAMPLES", &format!("{samples}u"));
    let module = shader(device, "all finite mask transitions", source);
    let seed = pipeline(device, &module, "seed", samples, false);
    let add = pipeline(device, &module, "add", samples, true);
    let seed_bind = make_bind(
        device,
        &seed.get_bind_group_layout(0),
        &[input.as_entire_binding()],
    );
    let add_bind = make_bind(
        device,
        &add.get_bind_group_layout(0),
        &[input.as_entire_binding()],
    );
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("exhaustive original mask samples"),
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let read_source = specialized(
        r#"
@group(0) @binding(0) var mask: GS_DESTINATION_TEXTURE;
@group(0) @binding(1) var<storage, read_write> output: array<vec4<u32>>;
@compute @workgroup_size(8, 8)
fn read(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(mask);
    if id.x >= size.x || id.y >= size.y { return; }
    for (var gs_sample = 0u; gs_sample < SAMPLES; gs_sample++) {
        // Inspect the loaded float bits, not a truncating conversion to integer.
        output[(id.y * size.x + id.x) * SAMPLES + gs_sample] =
            bitcast<vec4<u32>>(textureLoad(mask, vec2<i32>(id.xy), GS_SAMPLE_INDEX));
    }
}
"#,
        samples,
    )
    .replace("SAMPLES", &format!("{samples}u"));
    let read_module = shader(device, "exact float-bit mask readback", read_source);
    let read = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("read exhaustive mask samples"),
        layout: None,
        module: &read_module,
        entry_point: Some("read"),
        compilation_options: Default::default(),
        cache: None,
    });
    let length = u64::from(COUNT * samples) * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: length,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: length,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let read_bind = make_bind(
        device,
        &read.get_bind_group_layout(0),
        &[
            wgpu::BindingResource::TextureView(&view),
            output.as_entire_binding(),
        ],
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.timed_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&seed);
        pass.set_bind_group(0, &seed_bind, &[]);
        pass.draw(0..3, 0..1);
        pass.set_pipeline(&add);
        pass.set_bind_group(0, &add_bind, &[]);
        pass.draw(0..3, 0..1);
    }
    {
        let mut pass = encoder.timed_compute_pass(&Default::default());
        pass.set_pipeline(&read);
        pass.set_bind_group(0, &read_bind, &[]);
        pass.dispatch_workgroups(WIDTH.div_ceil(8), HEIGHT.div_ceil(8), 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, length);
    let commands = encoder.finish();
    check_deadline(deadline)?;
    queue.submit([commands]);
    let (send, receive) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
    // Exactly one outstanding map, with nonblocking polls and a deadline.
    // Parent admission also has its own bounded wait and cannot be promoted by
    // a late worker result. Unmap cancels a still-pending callback on timeout.
    loop {
        match receive.try_recv() {
            Ok(result) => {
                result.map_err(|error| error.to_string())?;
                break;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                readback.unmap();
                return Err("mask map callback disconnected".into());
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
        if let Err(error) = check_deadline(deadline) {
            readback.unmap();
            return Err(error);
        }
        if let Err(error) = device.poll(wgpu::PollType::Poll) {
            readback.unmap();
            return Err(error.to_string());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let mapped = readback
        .slice(..)
        .get_mapped_range()
        .map_err(|error| error.to_string())?;
    let mut comparison = Ok(());
    'samples: for (index, (actual, expected)) in mapped.chunks_exact(16).zip(expected).enumerate() {
        for lane in 0..4 {
            let actual = u32::from_le_bytes(
                actual[lane * 4..lane * 4 + 4]
                    .try_into()
                    .expect("four bytes"),
            );
            if actual != expected.to_bits() {
                comparison = Err(format!(
                    "mask transition sample={index} lane={lane} samples={samples}: actual_float_bits={actual:08x} expected_float_bits={:08x}",
                    expected.to_bits()
                ));
                break 'samples;
            }
        }
    }
    drop(mapped);
    readback.unmap();
    comparison
}
