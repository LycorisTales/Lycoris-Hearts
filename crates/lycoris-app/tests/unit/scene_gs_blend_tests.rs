//! Opt-in GPU checks of the production ordered GS colour encoder.
//! Set LYCORIS_GS_BLEND_BACKEND=dx12 or vulkan to select one concrete adapter.

#[path = "scene_ordered_alpha_gpu_tests.rs"]
mod ordered_alpha_gpu_tests;

use super::*;
use crate::scene_feedback::GsBlendSnapshot;
use std::error::Error;
use wgpu::util::DeviceExt;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const SIZE: u32 = 64;
const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];
const FULLSCREEN: [[f32; 2]; 3] = [[-1.0, -1.0], [3.0, -1.0], [-1.0, 3.0]];
const ALPHAS: [u8; 6] = [0, 1, 127, 128, 129, 255];
const SAMPLE_DESTINATIONS: [[u8; 4]; 4] = [
    [13, 201, 77, 255],
    [250, 61, 1, 128],
    [128, 127, 255, 64],
    [0, 255, 143, 0],
];

#[derive(Clone, Copy)]
struct Primitive {
    colour: [u8; 4],
    depth: f32,
    points: [[f32; 2]; 3],
}

#[derive(Clone)]
struct Submission {
    blend: BlendMode,
    depth_write: bool,
    alpha_test: AlphaTestPolicy,
    primitives: Vec<Primitive>,
}

struct Case {
    name: String,
    submissions: Vec<Submission>,
    preserved_alpha: Option<u8>,
}

fn primitive(colour: [u8; 4], depth: f32) -> Primitive {
    Primitive {
        colour,
        depth,
        points: FULLSCREEN,
    }
}

fn rectangle(colour: [u8; 4], x0: f32, x1: f32) -> [Primitive; 2] {
    [
        Primitive {
            points: [[x0, -0.5], [x1, -0.5], [x0, 0.5]],
            ..primitive(colour, 0.5)
        },
        Primitive {
            points: [[x1, -0.5], [x1, 0.5], [x0, 0.5]],
            ..primitive(colour, 0.5)
        },
    ]
}

fn draw(
    blend: BlendMode,
    depth_write: bool,
    alpha_test: AlphaTestPolicy,
    primitives: &[Primitive],
) -> Submission {
    Submission {
        blend,
        depth_write,
        alpha_test,
        primitives: primitives.to_vec(),
    }
}

fn destination(colour: [u8; 4], depth: f32) -> Submission {
    draw(
        BlendMode::Opaque,
        true,
        AlphaTestPolicy::Off,
        &[primitive(colour, depth)],
    )
}

fn gpu() -> TestResult<(wgpu::Device, wgpu::Queue, ordered_alpha_admission::Owner)> {
    let selected = match std::env::var("LYCORIS_GS_BLEND_BACKEND") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => "dx12".to_owned(),
        Err(error) => return Err(error.into()),
    };
    let (backends, backend) = match selected.to_ascii_lowercase().as_str() {
        "dx12" => (wgpu::Backends::DX12, wgpu::Backend::Dx12),
        "vulkan" => (wgpu::Backends::VULKAN, wgpu::Backend::Vulkan),
        _ => return Err("LYCORIS_GS_BLEND_BACKEND must be dx12 or vulkan".into()),
    };
    let dynamic_dxc_path = if backend == wgpu::Backend::Dx12 {
        crate::configured_dynamic_dxc_path()?
    } else {
        None
    };
    let mut descriptor = wgpu::InstanceDescriptor {
        backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    crate::apply_dynamic_dxc_override(&mut descriptor, dynamic_dxc_path.as_deref());
    let compiler_policy = format!("{:?}", descriptor.backend_options.dx12.shader_compiler);
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    assert_eq!(adapter.get_info().backend, backend);
    eprintln!("GS blend GPU adapter: {:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let admission = ordered_alpha_admission::qualify(&adapter, &device, &queue, compiler_policy);
    Ok((device, queue, admission))
}

struct Fixture {
    scene: ScenePass,
    snapshot: GsBlendSnapshot,
    source: wgpu::BindGroup,
    colour_view: wgpu::TextureView,
    resolved: Option<wgpu::TextureView>,
    depth: wgpu::TextureView,
    samples: u32,
}

impl Fixture {
    fn new(owner: &ordered_alpha_admission::Owner, samples: u32) -> TestResult<Self> {
        Self::with_size(owner, samples, SIZE)
    }

    fn with_size(
        owner: &ordered_alpha_admission::Owner,
        samples: u32,
        size: u32,
    ) -> TestResult<Self> {
        let device = owner.device();
        // The ordinary prepared build prewarms real pipelines without loading
        // assets; only the adversarial geometry below replaces scene content.
        let mut prepared = PreparedSceneContent::default();
        prepared.prepare(&[], &[], None)?;
        let scene = ScenePass::build_scene_content_owned(
            owner,
            &[],
            &[],
            samples,
            SceneOptions {
                alpha_test: AlphaTestPolicy::Off,
                ..SceneOptions::default()
            },
            None,
            Some(&prepared),
        )?;
        let texture = |label, format, count, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: count,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let colour = texture(
            "GS blend stored colour samples",
            COLOUR_FORMAT,
            samples,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let colour_view = colour.create_view(&Default::default());
        let resolved = (samples > 1).then(|| {
            texture(
                "GS blend resolve target",
                COLOUR_FORMAT,
                1,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            )
            .create_view(&Default::default())
        });
        let depth = texture(
            "GS blend depth",
            DEPTH_FORMAT,
            samples,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        )
        .create_view(&Default::default());
        let snapshot =
            GsBlendSnapshot::new(device, scene.feedback_layout(), [size, size], samples)?;
        let source = snapshot.source_bind(device, &colour_view)?;
        Ok(Self {
            scene,
            snapshot,
            source,
            colour_view,
            resolved,
            depth,
            samples,
        })
    }

    fn install(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        submissions: &[Submission],
    ) -> TestResult {
        self.install_at(device, queue, submissions, 0, IDENTITY)
    }

    fn install_at(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        submissions: &[Submission],
        index_base: usize,
        clip_rows: [[f32; 4]; 4],
    ) -> TestResult {
        let size = self.colour_view.texture().size();
        let scene = &mut self.scene;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut draws = Vec::new();
        scene.items.clear();
        scene.list.items.clear();
        scene.positions.clear();
        for submission in submissions {
            let key = PipelineKey {
                blend: submission.blend,
                depth_write: submission.depth_write,
                cull: Cull::None,
                textured: false,
            };
            let flags = key.shader_flags(submission.alpha_test);
            let vertex_base = scene.positions.len();
            let start = u32::try_from(index_base + indices.len())?;
            let mut triangles = Vec::new();
            for primitive in &submission.primitives {
                let base = u32::try_from(scene.positions.len())?;
                // The full-screen triangle covers every stored sample. Constant
                // colour removes interpolation ambiguity from the GS oracle.
                for xy in primitive.points {
                    let point = [xy[0], xy[1], primitive.depth];
                    scene.positions.push(point);
                    for value in point.into_iter().chain([0.5, 0.5]) {
                        vertices.extend_from_slice(&value.to_le_bytes());
                    }
                    vertices.extend_from_slice(&primitive.colour);
                    vertices.extend_from_slice(&flags.to_le_bytes());
                    vertices.extend_from_slice(&[0u8; 12]);
                }
                let triangle = [base, base + 1, base + 2];
                triangles.push(triangle);
                indices.extend(triangle);
            }
            let count = u32::try_from(triangles.len() * 3)?;
            let item = scene.items.len();
            // Prepared geometry has a parallel paint row that selects its
            // camera. Rebuild those rows with the synthetic submissions too.
            scene.list.items.push(DrawItem {
                name: None,
                model_index: 0,
                node_index: u32::try_from(item)?,
                record_index: 0,
                render_pass: 0,
                clone_passes: 0,
                bucket: bucket::UNSORTED_DEFAULT,
                blend: submission.blend,
                texture: None,
                triangles: count / 3,
                inherits_state: false,
                textured: false,
                two_sided: true,
                zmsk: Some(!submission.depth_write),
                lit: false,
                second_pass: false,
                sphere_map: false,
                shadow: false,
                screen_locked: false,
                colour_sum: 0.0,
                sphere: None,
                forced_sort_depth: None,
            });
            scene.items.push(SceneItem {
                node: None,
                key,
                material: 0,
                tex1_1: Ok(None),
                sphere_map: false,
                multipass_target: None,
                shadow: false,
                vertex_base,
                vertex_count: submission.primitives.len() * 3,
                triangles,
                bustup: None,
            });
            draws.push((item, start, count));
        }
        scene.vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("GS blend fixture vertices"),
            contents: &vertices,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });
        // Retain the exact uploaded bytes and package-local ownership, as the
        // ordinary builder does, so input proofs cannot silently fall back.
        let mut build = PackageBuild::new(None);
        build.vertex_bytes = vertices;
        build.positions.clone_from(&scene.positions);
        build.items.clone_from(&scene.items);
        scene.builds = vec![build];
        scene.offsets = vec![PackageOffsets::default()];
        let index_bytes: Vec<u8> = std::iter::repeat_n(0u32, index_base)
            .chain(indices.iter().copied())
            .flat_map(u32::to_le_bytes)
            .collect();
        scene.indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("GS blend fixture indices"),
            contents: &index_bytes,
            usage: wgpu::BufferUsages::INDEX,
        });
        let mut camera = [0u8; CAMERA_UNIFORM_BYTES as usize];
        for (index, value) in clip_rows
            .iter()
            .flatten()
            .chain(IDENTITY.iter().flatten())
            .enumerate()
        {
            camera[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        queue.write_buffer(&scene.camera_buffer, 0, &camera);
        // Bounds use the camera matrix retained with this prepared order.
        scene.set_pass_partition_viewport([size.width, size.height], None)?;
        // These are retained mesh vertices, so the planner can inspect their
        // actual bounds rather than treating them as dynamic particle corners.
        scene.particle_offset.item_base = scene.items.len();
        let clip = scene.clip.get_mut();
        clip.draws = draws;
        clip.output = indices;
        clip.index_base = index_base;
        clip.clip_rows = Some(clip_rows);
        clip.resolve_at = None;
        Ok(())
    }

    fn render(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        seeded: bool,
    ) -> TestResult<Vec<[u8; 4]>> {
        self.render_region(device, queue, seeded, None, None)
    }

    fn render_region(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        seeded: bool,
        viewport: Option<[u32; 4]>,
        scissor: Option<[u32; 4]>,
    ) -> TestResult<Vec<[u8; 4]>> {
        let mut encoder = device.create_command_encoder(&Default::default());
        if seeded {
            self.seed_samples(device, &mut encoder);
        }
        let target = SceneColourTarget {
            colour: &self.colour_view,
            resolve: self.resolved.as_ref(),
            depth: &self.depth,
            clear_colour: (!seeded).then_some(wgpu::Color::BLACK),
            clear_depth: !seeded,
            viewport,
            scissor,
        };
        let count = self.scene.clip.borrow().draws.len();
        self.scene.encode_colour_range(
            &mut encoder,
            &self.snapshot,
            &self.source,
            &target,
            0..count,
            self.samples > 1 && device.adapter_info().backend == wgpu::Backend::Dx12,
        )?;
        queue.submit([encoder.finish()]);
        read_samples(device, queue, &self.colour_view, self.samples)
    }

    fn seed_samples(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        let source = r#"
@vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let points = array<vec2<f32>, 3>(vec2(-1., -1.), vec2(3., -1.), vec2(-1., 3.));
    return vec4(points[i], 0., 1.);
}
@fragment fn fragment(@builtin(sample_index) sample: u32) -> @location(0) vec4<f32> {
    let bytes = array<vec4<f32>, 4>(
        vec4(13., 201., 77., 255.), vec4(250., 61., 1., 128.),
        vec4(128., 127., 255., 64.), vec4(0., 255., 143., 0.));
    return bytes[sample] / 255.;
}
"#;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("distinct MSAA sample seeds"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("distinct MSAA sample seeds"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOUR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: self.samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("distinct MSAA sample seeds"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.colour_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..1);
    }
}

/// Read each stored sample directly; the hardware resolve is never the oracle.
pub(super) fn read_samples(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    view: &wgpu::TextureView,
    samples: u32,
) -> TestResult<Vec<[u8; 4]>> {
    let source = crate::scene_feedback::sample_frequency_source(
        r#"
@group(0) @binding(0) var image: GS_DESTINATION_TEXTURE;
@group(0) @binding(1) var<storage, read_write> output: array<u32>;
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(image);
    if id.x >= size.x || id.y >= size.y { return; }
    for (var gs_sample = 0u; gs_sample < SAMPLE_COUNT; gs_sample++) {
        output[(id.y * size.x + id.x) * SAMPLE_COUNT + gs_sample] =
            pack4x8unorm(textureLoad(image, vec2<i32>(id.xy), GS_SAMPLE_INDEX));
    }
}
"#,
        samples,
    )
    .replace("SAMPLE_COUNT", &format!("{samples}u"));
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("GS blend stored-sample read"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("GS blend stored-sample read"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let size = view.texture().size();
    let length = u64::from(size.width) * u64::from(size.height) * u64::from(samples) * 4;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("GS blend stored samples"),
        size: length,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("GS blend stored sample readback"),
        size: length,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("GS blend stored sample read"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(size.width.div_ceil(8), size.height.div_ceil(8), 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, length);
    queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    receive.recv()??;
    let mapped = readback.slice(..).get_mapped_range()?;
    let bytes: Vec<[u8; 4]> = mapped
        .chunks_exact(4)
        .map(<[u8; 4]>::try_from)
        .collect::<Result<_, _>>()?;
    drop(mapped);
    readback.unmap();
    Ok(bytes)
}

fn expected(submissions: &[Submission], initial: [u8; 3]) -> [u8; 3] {
    let mut colour = initial;
    let mut depth = 1.0f32;
    for submission in submissions {
        for primitive in &submission.primitives {
            if submission.alpha_test == AlphaTestPolicy::DominantGreaterZero
                && primitive.colour[3] == 0
            {
                continue;
            }
            if primitive.depth > depth {
                continue;
            }
            for channel in 0..3 {
                let cs = i32::from(primitive.colour[channel]);
                let cd = i32::from(colour[channel]);
                let alpha = i32::from(primitive.colour[3]);
                colour[channel] = match submission.blend {
                    BlendMode::Opaque => primitive.colour[channel],
                    BlendMode::Alpha => gs_blend(cs, cd, alpha, cd),
                    BlendMode::Add => gs_blend(cs, 0, alpha, cd),
                    BlendMode::Subtract => gs_blend(0, cs, alpha, cd),
                };
            }
            if submission.depth_write {
                depth = primitive.depth;
            }
        }
    }
    colour
}

fn assert_samples(
    actual: &[[u8; 4]],
    samples: u32,
    expected: &[[u8; 3]],
    label: &str,
    preserved_alpha: Option<u8>,
) -> TestResult {
    let sample_count = usize::try_from(samples)?;
    assert_eq!(actual.len(), SIZE as usize * SIZE as usize * sample_count);
    assert_eq!(expected.len(), sample_count);
    for (index, value) in actual.iter().enumerate() {
        let sample = index % sample_count;
        let pixel = index / sample_count;
        assert_eq!(
            value[..3],
            expected[sample],
            "{label}: pixel ({}, {}) stored sample {sample}",
            pixel % SIZE as usize,
            pixel / SIZE as usize,
        );
        if let Some(alpha) = preserved_alpha {
            assert_eq!(
                value[3], alpha,
                "{label}: discarded fragment changed target alpha"
            );
        }
    }
    Ok(())
}

fn colour_cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for alpha in ALPHAS {
        cases.push(Case {
            name: format!("alpha.{alpha}.two-overlapping-primitives-one-submission"),
            submissions: vec![
                destination([211, 83, 190, 128], 0.75),
                draw(
                    BlendMode::Alpha,
                    false,
                    AlphaTestPolicy::Off,
                    &[
                        primitive([37, 251, 42, alpha], 0.5),
                        primitive([129, 47, 229, 65], 0.5),
                    ],
                ),
            ],
            preserved_alpha: None,
        });
        cases.push(Case {
            name: format!("subtract.{alpha}.signed-shift-and-source-clamp"),
            submissions: vec![
                destination([200, 220, 240, 128], 0.75),
                draw(
                    BlendMode::Subtract,
                    false,
                    AlphaTestPolicy::Off,
                    &[
                        primitive([1, 65, 129, alpha], 0.5),
                        primitive([67, 1, 19, 127], 0.5),
                    ],
                ),
            ],
            preserved_alpha: None,
        });
    }
    cases
}

fn depth_cases() -> Vec<Case> {
    let seed = [131, 177, 209, 128];
    let alpha = primitive([33, 80, 100, 65], 0.25);
    let subtract = primitive([9, 11, 20, 129], 0.5);
    vec![
        Case {
            name: "alpha.depth-write-rejects-farther-blends".into(),
            submissions: vec![
                destination(seed, 0.75),
                draw(BlendMode::Alpha, true, AlphaTestPolicy::Off, &[alpha]),
                draw(
                    BlendMode::Subtract,
                    false,
                    AlphaTestPolicy::Off,
                    &[subtract],
                ),
                draw(
                    BlendMode::Alpha,
                    false,
                    AlphaTestPolicy::Off,
                    &[primitive([255, 1, 30, 128], 0.5)],
                ),
            ],
            preserved_alpha: None,
        },
        Case {
            name: "alpha.depth-mask-retains-earlier-opaque-depth".into(),
            submissions: vec![
                destination(seed, 0.75),
                draw(BlendMode::Alpha, false, AlphaTestPolicy::Off, &[alpha]),
                draw(
                    BlendMode::Subtract,
                    false,
                    AlphaTestPolicy::Off,
                    &[subtract],
                ),
                draw(
                    BlendMode::Alpha,
                    false,
                    AlphaTestPolicy::Off,
                    &[primitive([255, 1, 30, 128], 0.875)],
                ),
            ],
            preserved_alpha: None,
        },
        Case {
            name: "alpha-test-discard-does-not-write-depth".into(),
            submissions: vec![
                destination(seed, 0.75),
                draw(
                    BlendMode::Alpha,
                    true,
                    AlphaTestPolicy::DominantGreaterZero,
                    &[primitive([255, 1, 30, 0], 0.125)],
                ),
                draw(
                    BlendMode::Subtract,
                    false,
                    AlphaTestPolicy::Off,
                    &[subtract],
                ),
            ],
            preserved_alpha: None,
        },
        Case {
            name: "alpha-test-discard-preserves-colour-and-alpha".into(),
            submissions: vec![
                destination(seed, 0.75),
                draw(
                    BlendMode::Alpha,
                    true,
                    AlphaTestPolicy::DominantGreaterZero,
                    &[primitive([255, 1, 30, 0], 0.125)],
                ),
                draw(
                    BlendMode::Subtract,
                    true,
                    AlphaTestPolicy::DominantGreaterZero,
                    &[primitive([255, 255, 255, 0], 0.125)],
                ),
            ],
            // A discarded primitive preserves the complete native byte.
            preserved_alpha: Some(128),
        },
        Case {
            name: "alpha-test-off-zero-alpha-still-writes-depth".into(),
            submissions: vec![
                destination(seed, 0.75),
                draw(
                    BlendMode::Alpha,
                    true,
                    AlphaTestPolicy::Off,
                    &[primitive([255, 1, 30, 0], 0.125)],
                ),
                draw(
                    BlendMode::Subtract,
                    false,
                    AlphaTestPolicy::Off,
                    &[subtract],
                ),
            ],
            preserved_alpha: None,
        },
        Case {
            name: "coplanar-alpha-subtract-pass-less-equal".into(),
            submissions: vec![
                destination(seed, 0.5),
                draw(
                    BlendMode::Alpha,
                    true,
                    AlphaTestPolicy::Off,
                    &[primitive([77, 41, 163, 129], 0.5)],
                ),
                draw(BlendMode::Subtract, true, AlphaTestPolicy::Off, &[subtract]),
            ],
            preserved_alpha: None,
        },
    ]
}

fn run_cases(samples: u32, cases: Vec<Case>) -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut fixture = Fixture::new(&_admission, samples)?;
    for case in cases {
        fixture.install(&device, &queue, &case.submissions)?;
        let actual = fixture.render(&device, &queue, false)?;
        let colour = expected(&case.submissions, [0; 3]);
        assert_samples(
            &actual,
            samples,
            &vec![colour; samples as usize],
            &case.name,
            case.preserved_alpha,
        )?;
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("GS blend fixture validation: {error}").into());
    }
    Ok(())
}

fn run_cropped_camera_case(samples: u32) -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut fixture = Fixture::new(&_admission, samples)?;
    let seed = [93, 155, 211, 128];
    let left_source = [32, 224, 16, 65];
    let right_source = [177, 23, 201, 127];
    let left = rectangle(left_source, -0.75, -0.25);
    let right = rectangle(right_source, 0.25, 0.75);
    let mut submissions = [
        destination(seed, 0.75),
        draw(
            BlendMode::Alpha,
            false,
            AlphaTestPolicy::Off,
            // The rectangles have disjoint bounds; their own two triangles
            // have matching common edges and independent covered samples.
            &[left[0], right[0], left[1], right[1]],
        ),
    ];
    let portrait_clip = [
        [0.5f32, 0.0, 0.0, 0.25],
        [0.0, 0.5, 0.0, -0.25],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    // Invert this camera when installing the desired clip-space rectangles.
    // The retained world-camera matrix remains identity deliberately.
    for submission in &mut submissions {
        for primitive in &mut submission.primitives {
            for point in &mut primitive.points {
                point[0] = (point[0] - 0.25) * 2.0;
                point[1] = (point[1] + 0.25) * 2.0;
            }
        }
    }
    fixture.install_at(&device, &queue, &submissions, 12, portrait_clip)?;
    let viewport = [8, 8, 48, 48];
    let scissor = [16, 24, 32, 16];
    let plan = |fixture: &Fixture| -> TestResult<Vec<Vec<ScenePassRange>>> {
        let target = SceneColourTarget {
            colour: &fixture.colour_view,
            resolve: fixture.resolved.as_ref(),
            depth: &fixture.depth,
            clear_colour: Some(wgpu::Color::BLACK),
            clear_depth: true,
            viewport: Some(viewport),
            scissor: Some(scissor),
        };
        let state = fixture.scene.clip.borrow();
        Ok(fixture.scene.feedback_pass_ranges(
            &state,
            &target,
            vec![(0..state.draws.len()).into()],
        )?)
    };
    let known_ranges = plan(&fixture)?;
    assert_eq!(
        known_ranges.len(),
        2,
        "opaque run plus one disjoint/shared-edge Alpha group"
    );
    for range in known_ranges.iter().skip(1).flatten() {
        let indices = range
            .indices
            .as_ref()
            .ok_or("missing disjoint index range")?;
        assert_eq!(indices.end - indices.start, 12);
        assert!(indices.start >= 12, "portrait indices must remain absolute");
    }
    let known = fixture.render_region(&device, &queue, false, Some(viewport), Some(scissor))?;
    // Remove only the proof available to the planner. The GPU camera and
    // geometry stay identical, so every RGBA sample must match the safe path.
    fixture.scene.clip.get_mut().clip_rows = None;
    let unknown_ranges = plan(&fixture)?;
    assert_eq!(
        unknown_ranges.len(),
        5,
        "unknown triangles require individual captures"
    );
    let unknown = fixture.render_region(&device, &queue, false, Some(viewport), Some(scissor))?;
    assert_eq!(known.len(), unknown.len());
    let blend = |source: [u8; 4]| {
        std::array::from_fn::<_, 3, _>(|channel| {
            gs_blend(
                i32::from(source[channel]),
                i32::from(seed[channel]),
                i32::from(source[3]),
                i32::from(seed[channel]),
            )
        })
    };
    let left_colour = blend(left_source);
    let right_colour = blend(right_source);
    let sample_count = usize::try_from(samples)?;
    for (index, (known, unknown)) in known.iter().zip(&unknown).enumerate() {
        let pixel = index / sample_count;
        let x = pixel % SIZE as usize;
        let y = pixel / SIZE as usize;
        let sample = index % sample_count;
        assert_eq!(
            known, unknown,
            "cropped portrait ({x}, {y}) sample {sample}: optimized/fallback"
        );
        // Rectangle edges land exactly on whole pixels, so this reference
        // does not assume a particular adapter's 4x sample locations.
        let colour = if (16..48).contains(&x) && (24..40).contains(&y) {
            if x < 26 {
                left_colour
            } else if x >= 38 {
                right_colour
            } else {
                [seed[0], seed[1], seed[2]]
            }
        } else {
            [0; 3]
        };
        assert_eq!(
            known[..3],
            colour,
            "cropped portrait ({x}, {y}) sample {sample}: CPU GS oracle"
        );
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("GS cropped portrait fixture validation: {error}").into());
    }
    Ok(())
}

#[test]
#[ignore = "requires GPU; verifies reordered disjoint layers against per-triangle destination captures"]
fn feedback_layers_preserve_every_sample_and_depth_dependency() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for samples in [1, 4] {
        for depth_write in [false, true] {
            for split_submissions in [false, true] {
                let mut fixture = Fixture::new(&_admission, samples)?;
                let left = rectangle([32, 224, 16, 65], -0.75, -0.25);
                let right = rectangle([177, 23, 201, 127], 0.25, 0.75);
                let mut overlap = left[0];
                overlap.colour = [169, 38, 211, 33];
                overlap.depth = 0.25;
                let primitives = [left[0], overlap, right[0], left[1], right[1]];
                let mut submissions = vec![destination([93, 155, 211, 128], 0.9)];
                for chunk in primitives.chunks(if split_submissions { 1 } else { 5 }) {
                    submissions.push(draw(
                        BlendMode::Alpha,
                        depth_write,
                        AlphaTestPolicy::DominantGreaterZero,
                        chunk,
                    ));
                }
                fixture.install(&device, &queue, &submissions)?;
                let target = SceneColourTarget {
                    colour: &fixture.colour_view,
                    resolve: fixture.resolved.as_ref(),
                    depth: &fixture.depth,
                    clear_colour: Some(wgpu::Color::BLACK),
                    clear_depth: true,
                    viewport: None,
                    scissor: None,
                };
                let plan = fixture.scene.feedback_pass_ranges(
                    &fixture.scene.clip.borrow(),
                    &target,
                    vec![(0..submissions.len()).into()],
                )?;
                assert_eq!(
                    plan.len(),
                    4,
                    "opaque plus three conservative dependency layers, split={split_submissions}"
                );
                let optimized = fixture.render(&device, &queue, false)?;
                fixture.scene.feedback_reference_per_triangle = true;
                let separate = fixture.render(&device, &queue, false)?;
                assert_eq!(
                    optimized, separate,
                    "samples={samples}, depth_write={depth_write}, split={split_submissions}"
                );
            }
        }
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("GS layered feedback validation: {error}").into());
    }
    Ok(())
}

fn run_shared_edge_dependencies(samples: u32) -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut fixture = Fixture::new(&_admission, samples)?;
    for alpha in ALPHAS {
        for depth_write in [false, true] {
            fixture.scene.feedback_reference_per_triangle = false;
            let mut pair = rectangle([31, 201, 117, alpha], -0.75, 0.75);
            pair[1].colour = [243, 17, 61, 255 - alpha];
            let overlap = Primitive {
                colour: [169, 38, 211, 65],
                depth: if depth_write { 0.75 } else { 0.25 },
                points: [[-0.5, -0.25], [0.5, -0.25], [0.0, 0.5]],
            };
            let submissions = [
                destination([93, 155, 211, 128], 0.9),
                draw(
                    BlendMode::Alpha,
                    depth_write,
                    AlphaTestPolicy::DominantGreaterZero,
                    &[pair[0], pair[1], overlap],
                ),
            ];
            fixture.install_at(&device, &queue, &submissions, 12, IDENTITY)?;
            let target = SceneColourTarget {
                colour: &fixture.colour_view,
                resolve: fixture.resolved.as_ref(),
                depth: &fixture.depth,
                clear_colour: Some(wgpu::Color::BLACK),
                clear_depth: true,
                viewport: None,
                scissor: None,
            };
            let ranges = fixture.scene.feedback_pass_ranges(
                &fixture.scene.clip.borrow(),
                &target,
                vec![(0..2).into()],
            )?;
            assert_eq!(
                ranges.len(),
                3,
                "shared pair plus fresh overlapping destination"
            );
            let retained_pair = match alpha {
                0 => 18..21,
                255 => 15..18,
                _ => 15..21,
            };
            assert_eq!(ranges[1][0].indices, Some(retained_pair));
            assert_eq!(ranges[2][0].indices, Some(21..24));
            let optimized = fixture.render(&device, &queue, false)?;
            // The reference submits even the zero-alpha member of the pair.
            // Camera, shaders, depth, alpha tests, samples and indices stay identical.
            fixture.scene.clip.get_mut().clip_rows = None;
            fixture.scene.feedback_reference_per_triangle = true;
            let separate = fixture.render(&device, &queue, false)?;
            assert_eq!(
                optimized, separate,
                "all colour/alpha samples: As={alpha}, depth_write={depth_write}, samples={samples}"
            );
        }
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("GS shared-edge fixture validation: {error}").into());
    }
    Ok(())
}

#[test]
#[ignore = "requires selected GPU adapter; shared-edge Alpha coverage/depth versus per-triangle capture at 1x"]
fn shared_edge_feedback_preserves_primitive_dependencies_at_one_sample() -> TestResult {
    run_shared_edge_dependencies(1)
}

#[test]
#[ignore = "requires selected GPU adapter; shared-edge Alpha coverage/depth versus per-triangle capture at 4x"]
fn shared_edge_feedback_preserves_primitive_dependencies_at_four_samples() -> TestResult {
    run_shared_edge_dependencies(4)
}

fn run_fresnel_camera_materials(samples: u32) -> TestResult {
    use lycoris_render::fresnel::Fresnel;
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let body = Fresnel {
        bias: 76.8,
        squared_scale: -12.8,
    };
    let sheen = Fresnel {
        bias: 19.2,
        squared_scale: 38.4,
    };
    let normal = [0.0, 0.0, -0.5];
    for depth_write in [false, true] {
        let submissions = vec![
            destination([93, 155, 211, 128], 0.9),
            draw(
                BlendMode::Alpha,
                depth_write,
                AlphaTestPolicy::DominantGreaterZero,
                &[primitive([45, 70, 80, 128], 0.5)],
            ),
            draw(
                BlendMode::Add,
                false,
                AlphaTestPolicy::Off,
                &[primitive([27, 43, 52, 12], 0.75)],
            ),
        ];
        let mut fixture = Fixture::new(&_admission, samples)?;
        fixture.install(&device, &queue, &submissions)?;
        let mut build = PackageBuild::new(None);
        for submission in &submissions {
            let flags = PipelineKey {
                blend: submission.blend,
                depth_write: submission.depth_write,
                cull: Cull::None,
                textured: false,
            }
            .shader_flags(submission.alpha_test);
            for primitive in &submission.primitives {
                for xy in primitive.points {
                    for value in [xy[0], xy[1], primitive.depth, 0.5, 0.5] {
                        build.vertex_bytes.extend_from_slice(&value.to_le_bytes());
                    }
                    build.vertex_bytes.extend_from_slice(&primitive.colour);
                    build.vertex_bytes.extend_from_slice(&flags.to_le_bytes());
                    build.vertex_bytes.extend_from_slice(&[0u8; 12]);
                }
            }
        }
        for (item, operation) in [(1usize, body), (2, sheen)] {
            let geometry = &fixture.scene.items[item];
            build.reflect_records.push(ReflectRecord {
                screen_locked: false,
                vertex_base: geometry.vertex_base,
                positions: fixture.scene.positions
                    [geometry.vertex_base..geometry.vertex_base + geometry.vertex_count]
                    .to_vec(),
                normals: vec![normal; geometry.vertex_count],
                world: IDENTITY,
                blocks: Vec::new(),
                fresnel: Some(operation),
                bustup: false,
                render_pass: 0,
                clone_passes: 0,
            });
        }
        fixture.scene.builds = vec![build];
        fixture.scene.offsets = vec![PackageOffsets::default()];
        let mut rotated = IDENTITY;
        rotated[2] = [1.0, 0.0, 0.0, 0.0];
        let mut translated = IDENTITY;
        translated[2][3] = 5000.0;
        for view in [IDENTITY, rotated, translated, IDENTITY] {
            fixture
                .scene
                .prepare_camera_vertex_materials(&queue, [0.0; 3], &view, None, None)?;
            let mut painted = submissions.clone();
            painted[1].primitives[0].colour[3] = body.alpha(normal, &view)?;
            painted[2].primitives[0].colour[3] = sheen.alpha(normal, &view)?;
            let expected_colour = expected(&painted, [0; 3]);
            let actual = fixture.render(&device, &queue, false)?;
            assert_samples(
                &actual,
                samples,
                &vec![expected_colour; samples as usize],
                "Fresnel camera alpha with GS feedback and depth",
                None,
            )?;
            // A portrait and a separate multipass have their own camera; neither
            // may rewrite the ordinary scene's material with that camera.
            fixture.scene.prepare_camera_vertex_materials(
                &queue,
                [0.0; 3],
                &rotated,
                Some(0),
                None,
            )?;
            fixture.scene.prepare_camera_vertex_materials(
                &queue,
                [0.0; 3],
                &rotated,
                None,
                Some(2),
            )?;
            assert_eq!(fixture.render(&device, &queue, false)?, actual);
        }
    }
    device.poll(wgpu::PollType::wait_indefinitely())?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(other(format!(
            "Fresnel camera material validation failed: {error}"
        ))
        .into());
    }
    Ok(())
}

#[test]
#[ignore = "requires a GPU; run with LYCORIS_GS_BLEND_BACKEND=dx12 or vulkan"]
fn fresnel_camera_alpha_preserves_feedback_and_depth_at_one_sample() -> TestResult {
    run_fresnel_camera_materials(1)
}

#[test]
#[ignore = "requires a GPU; run with LYCORIS_GS_BLEND_BACKEND=dx12 or vulkan"]
fn fresnel_camera_alpha_preserves_feedback_and_depth_at_four_samples() -> TestResult {
    run_fresnel_camera_materials(4)
}

#[test]
#[ignore = "requires selected GPU adapter; exact production Alpha/Subtract at 1x"]
fn production_alpha_and_subtract_match_gs_at_one_sample() -> TestResult {
    run_cases(1, colour_cases())
}

#[test]
#[ignore = "requires selected GPU adapter; exact production Alpha/Subtract stored samples at 4x"]
fn production_alpha_and_subtract_match_gs_at_four_samples() -> TestResult {
    run_cases(4, colour_cases())
}

#[test]
#[ignore = "requires selected GPU adapter; production alpha tests and depth masks at 1x"]
fn production_alpha_tests_and_depth_masks_at_one_sample() -> TestResult {
    run_cases(1, depth_cases())
}

#[test]
#[ignore = "requires selected GPU adapter; production alpha tests and depth masks at 4x"]
fn production_alpha_tests_and_depth_masks_at_four_samples() -> TestResult {
    run_cases(4, depth_cases())
}

#[test]
#[ignore = "requires selected GPU adapter; independent per-sample destination feedback at 4x"]
fn alpha_feedback_preserves_distinct_msaa_destinations() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut fixture = Fixture::new(&_admission, 4)?;
    let submissions = [draw(
        BlendMode::Alpha,
        false,
        AlphaTestPolicy::Off,
        &[
            primitive([40, 200, 96, 64], 0.5),
            primitive([177, 23, 201, 65], 0.5),
        ],
    )];
    fixture.install(&device, &queue, &submissions)?;
    let actual = fixture.render(&device, &queue, true)?;
    let colours: Vec<_> = SAMPLE_DESTINATIONS
        .iter()
        .map(|seed| expected(&submissions, [seed[0], seed[1], seed[2]]))
        .collect();
    assert_samples(&actual, 4, &colours, "distinct destination samples", None)?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("GS per-sample fixture validation: {error}").into());
    }
    Ok(())
}

const SEAM_SAMPLES: u32 = 4;
const SEAM_PIXELS: u32 = 32;
const SEAM_SKIN: [u8; 4] = [255, 0, 0, 128];
const SEAM_HAIR: [u8; 4] = [0, 0, 255, 128];

/// 1491's MorphObject mirrors one half-head texture: both face halves reach
/// u ~ 0.99 at the centre line and REPEAT wraps u >= 1 onto the hair at u = 0.
/// The GS reads ST only inside a primitive. Two triangles meet here on a
/// slanted mirrored seam at 4x: no stored sample may hold the wrapped texel.
/// The control drops the shader's `centroid` qualifiers and must show the
/// extrapolated hair, so the check cannot pass on an unrelated geometry.
#[test]
#[ignore = "requires selected GPU adapter; mirrored UV seam at 4x reads no texel outside its triangle"]
fn msaa_mirrored_uv_seam_reads_no_texel_outside_its_triangle() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let production = scene_shader_source(SEAM_SAMPLES);
    let centre = production.replace(", centroid)", ")");
    assert_ne!(
        centre, production,
        "the scene shader names no centroid input"
    );
    let control = mirrored_seam_samples(&device, &queue, &centre)?;
    assert!(
        control.iter().any(|sample| sample[..3] == SEAM_HAIR[..3]),
        "centre sampling no longer extrapolates past the seam; the fixture proves nothing"
    );
    let samples = mirrored_seam_samples(&device, &queue, &production)?;
    let samples_per_row = (SEAM_PIXELS * SEAM_SAMPLES) as usize;
    for (row, stored) in samples.chunks_exact(samples_per_row).enumerate() {
        // Columns 9..23 are inside the two halves: every sample is skin, so
        // the seam neither cracks nor reads past u = 1.
        for (index, sample) in stored.iter().enumerate() {
            let column = index / SEAM_SAMPLES as usize;
            if (9..23).contains(&column) {
                assert_eq!(
                    sample[..3],
                    SEAM_SKIN[..3],
                    "row {row} column {column} sample {}",
                    index % SEAM_SAMPLES as usize
                );
            }
            assert_ne!(sample[..3], SEAM_HAIR[..3], "row {row} column {column}");
        }
    }
    Ok(())
}

fn mirrored_seam_samples(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    source: &str,
) -> TestResult<Vec<[u8; 4]>> {
    const SAMPLES: u32 = SEAM_SAMPLES;
    const PIXELS: u32 = SEAM_PIXELS;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("mirrored seam scene shader"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("mirrored seam"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: VERTEX_STRIDE,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3, 1 => Float32x2, 2 => Uint8x4, 3 => Uint32,
                    4 => Float32x3
                ],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(COLOUR_FORMAT.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: SAMPLES,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    });
    let mut camera = [0u8; CAMERA_UNIFORM_BYTES as usize];
    for (index, value) in IDENTITY.iter().chain(&IDENTITY).flatten().enumerate() {
        camera[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    let camera = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mirrored seam camera"),
        contents: &camera,
        usage: wgpu::BufferUsages::UNIFORM,
    });
    // Texel 0 is the far side of the wrap; u in [0.25, 1) is skin.
    let image = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("mirrored seam half-head"),
            size: wgpu::Extent3d {
                width: 4,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOUR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &[SEAM_HAIR, SEAM_SKIN, SEAM_SKIN, SEAM_SKIN].concat(),
    );
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        ..Default::default()
    });
    let binds = [
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mirrored seam camera"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            }],
        }),
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mirrored seam material"),
            layout: &pipeline.get_bind_group_layout(1),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &image.create_view(&Default::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        }),
    ];
    // Pixel coordinates; the seam runs from x 15.7 to 17.3 so straddling
    // pixel centres fall at every offset from it. u = 0.99 on the seam.
    let flags = PipelineKey {
        blend: BlendMode::Opaque,
        depth_write: false,
        cull: Cull::None,
        textured: true,
    }
    .shader_flags(AlphaTestPolicy::Off);
    let corner = |x: f32, y: f32, u: f32| (x, y, u);
    let (top, bottom) = (corner(15.7, 0.0, 0.99), corner(17.3, 32.0, 0.99));
    let triangles = [
        [corner(8.0, 0.0, 0.4), top, corner(8.0, 32.0, 0.4)],
        [top, bottom, corner(8.0, 32.0, 0.4)],
        [top, corner(24.0, 0.0, 0.4), bottom],
        [corner(24.0, 0.0, 0.4), corner(24.0, 32.0, 0.4), bottom],
    ];
    let mut vertices = Vec::new();
    for (x, y, u) in triangles.into_iter().flatten() {
        let half = PIXELS as f32 / 2.0;
        for value in [x / half - 1.0, 1.0 - y / half, 0.5, u, 0.5] {
            vertices.extend_from_slice(&value.to_le_bytes());
        }
        vertices.extend_from_slice(&[128; 4]);
        vertices.extend_from_slice(&flags.to_le_bytes());
        vertices.extend_from_slice(&[0u8; 12]);
    }
    let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mirrored seam vertices"),
        contents: &vertices,
        usage: wgpu::BufferUsages::VERTEX,
    });
    let target = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("mirrored seam samples"),
            size: wgpu::Extent3d {
                width: PIXELS,
                height: PIXELS,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format: COLOUR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("mirrored seam"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target,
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
        for (group, bind) in binds.iter().enumerate() {
            pass.set_bind_group(u32::try_from(group)?, bind, &[]);
        }
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.draw(0..12, 0..1);
    }
    queue.submit([encoder.finish()]);
    let samples = read_samples(device, queue, &target, SAMPLES)?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("mirrored seam validation: {error}").into());
    }
    Ok(samples)
}

#[test]
#[ignore = "requires selected GPU adapter; cropped disjoint feedback and portrait index offsets at 1x"]
fn bounded_disjoint_feedback_matches_unknown_camera_at_one_sample() -> TestResult {
    run_cropped_camera_case(1)
}

#[test]
#[ignore = "requires selected GPU adapter; cropped disjoint feedback and portrait index offsets at 4x"]
fn bounded_disjoint_feedback_matches_unknown_camera_at_four_samples() -> TestResult {
    run_cropped_camera_case(4)
}

#[test]
#[ignore = "requires selected GPU adapter; production MODULATE, fog and all named blend equations"]
fn production_colour_arithmetic_probe_is_exact() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for case in check_colour_arithmetic(&device, &queue)? {
        assert_eq!(
            case.observed, case.expected,
            "production colour arithmetic {}",
            case.name
        );
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("production colour arithmetic probe validation: {error}").into());
    }
    Ok(())
}

#[test]
#[ignore = "requires GPU; additive offscreen rejection preserves visible draw shape and every stored sample"]
fn additive_offscreen_rejection_preserves_samples() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for samples in [1, 4] {
        let mut fixture = Fixture::new(&_admission, samples)?;
        // Exercise the guarded draw path at both sample counts, independently
        // of whether this adapter needs the NVIDIA DX12 workaround.
        fixture.scene.nvidia_dx12_msaa_boundary = true;
        let left = rectangle([32, 96, 16, 65], -0.75, -0.25);
        let right = rectangle([91, 23, 107, 127], 0.25, 0.75);
        let outside = rectangle([255, 255, 255, 255], 2.0, 3.0);
        let submissions = [
            destination([13, 25, 41, 128], 0.75),
            draw(
                BlendMode::Add,
                false,
                AlphaTestPolicy::Off,
                &[
                    outside[0], left[0], right[0], outside[1], left[1], right[1], left[0],
                ],
            ),
        ];
        fixture.install_at(&device, &queue, &submissions, 12, IDENTITY)?;
        fixture.scene.draw_stats.set(SceneDrawStats::default());
        let known = fixture.render(&device, &queue, false)?;
        assert_eq!(
            fixture.scene.draw_stats.get().draw_calls,
            6,
            "only the two offscreen triangles are removed; disjoint visible and overlapping triangles retain separate draws"
        );
        fixture.scene.clip.get_mut().clip_rows = None;
        fixture.scene.draw_stats.set(SceneDrawStats::default());
        let unknown = fixture.render(&device, &queue, false)?;
        assert_eq!(fixture.scene.draw_stats.get().draw_calls, 8);
        assert_eq!(known, unknown, "all RGBA samples at {samples}x");
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("additive offscreen fixture validation: {error}").into());
    }
    Ok(())
}

#[test]
#[ignore = "requires selected GPU adapter; >64 cross-tile primitives at1x/4x versus independent per-triangle captures"]
fn spatial_feedback_preserves_cross_tile_samples_and_depth() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for samples in [1, 4] {
        for depth_write in [false, true] {
            let mut fixture = Fixture::with_size(&_admission, samples, 256)?;
            let point = |x: f32, y: f32| [x / 128.0 - 1.0, 1.0 - y / 128.0];
            let mut first = Vec::new();
            let mut second = Vec::new();
            for i in 0..64 {
                let x = 16.0 + (i % 8) as f32 * 32.0;
                let y = 16.0 + (i / 8) as f32 * 32.0;
                let colour = [
                    23 + (i * 17 % 211) as u8,
                    201,
                    117,
                    if i % 2 == 0 { 65 } else { 129 },
                ];
                first.push(Primitive {
                    colour,
                    depth: 0.5,
                    points: [point(x, y), point(x + 10.0, y), point(x, y + 10.0)],
                });
                second.push(Primitive {
                    colour: [colour[1], colour[2], colour[0], 127],
                    depth: 0.5,
                    points: [
                        point(x + 10.0, y),
                        point(x + 10.0, y + 10.0),
                        point(x, y + 10.0),
                    ],
                });
            }
            // These late primitives depend on triangles before the old64
            // cutoff, and the bridge touches several screen tiles.
            let mut repeated = first[0];
            repeated.colour = [169, 38, 211, 33];
            repeated.depth = 0.75;
            let bridge = Primitive {
                colour: [243, 17, 61, 191],
                depth: 0.25,
                points: [point(31.0, 15.0), point(145.0, 15.0), point(31.0, 31.0)],
            };
            // Keep the128 primitives inside one submission so adapters whose
            // ordered-blend policy partitions submissions still exercise the
            // larger spatial window in the actual production render path.
            first.extend(second);
            let submissions = [
                destination([93, 155, 211, 128], 0.9),
                draw(
                    BlendMode::Alpha,
                    depth_write,
                    AlphaTestPolicy::DominantGreaterZero,
                    &first,
                ),
                draw(
                    BlendMode::Alpha,
                    depth_write,
                    AlphaTestPolicy::DominantGreaterZero,
                    &[repeated, bridge],
                ),
            ];
            fixture.install_at(&device, &queue, &submissions, 12, IDENTITY)?;
            let viewport = Some([8, 8, 240, 240]);
            let scissor = Some([12, 12, 232, 232]);
            let target = SceneColourTarget {
                colour: &fixture.colour_view,
                resolve: fixture.resolved.as_ref(),
                depth: &fixture.depth,
                clear_colour: Some(wgpu::Color::BLACK),
                clear_depth: true,
                viewport,
                scissor,
            };
            let state = fixture.scene.clip.borrow();
            let planned =
                fixture
                    .scene
                    .feedback_pass_ranges(&state, &target, vec![(0..3).into()])?;
            let triangles = planned[1]
                .iter()
                .map(|range| {
                    let indices = range.indices.as_ref().expect("feedback indices");
                    ((indices.end - indices.start) / 3) as usize
                })
                .sum::<usize>();
            assert_eq!(
                triangles, 128,
                "all independent cells share the first exact snapshot"
            );
            let mut coverages = Vec::new();
            for &(item, start, count) in &state.draws[1..] {
                for index in (start..start + count).step_by(3) {
                    coverages.push(
                        fixture
                            .scene
                            .feedback_triangle_coverage(&state, &target, item, index),
                    );
                }
            }
            let (old, _) = layer_disjoint_footprints(
                0,
                3 * coverages.len() as u32,
                |i| coverages[(i / 3) as usize],
                TriangleCoverage::is_empty,
                TriangleCoverage::overlaps,
            )?;
            assert!(
                planned.len() - 1 < old.len(),
                "fewer groups than the previous64-triangle scheduler"
            );
            drop(state);
            let optimized = fixture.render_region(&device, &queue, false, viewport, scissor)?;
            fixture.scene.feedback_reference_per_triangle = true;
            let separate = fixture.render_region(&device, &queue, false, viewport, scissor)?;
            assert_eq!(optimized.len(), 256 * 256 * samples as usize);
            assert_eq!(
                optimized, separate,
                "all stored colour/alpha samples: samples={samples}, depth_write={depth_write}"
            );
        }
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("GS spatial feedback validation: {error}").into());
    }
    Ok(())
}

/// Both serial and parallel runs use these same production colour calls. The
/// midpoint retains a real resolve and subsequent Load across chunk edges.
fn encode_finish_fixture(
    fixture: &Fixture,
    device: &wgpu::Device,
    encoder: &mut impl encoder::ColourEncoder,
    seeded: bool,
    viewport: Option<[u32; 4]>,
    scissor: Option<[u32; 4]>,
) -> TestResult {
    if seeded {
        fixture.seed_samples(device, encoder.raw());
    }
    let count = fixture.scene.clip.borrow().draws.len();
    let midpoint = count / 2;
    for (index, range) in [0..midpoint, midpoint..count].into_iter().enumerate() {
        fixture.scene.encode_colour_range(
            encoder,
            &fixture.snapshot,
            &fixture.source,
            &SceneColourTarget {
                colour: &fixture.colour_view,
                resolve: fixture.resolved.as_ref(),
                depth: &fixture.depth,
                clear_colour: (index == 0 && !seeded).then_some(wgpu::Color::BLACK),
                clear_depth: index == 0 && !seeded,
                viewport,
                scissor,
            },
            range,
            fixture.samples > 1 && device.adapter_info().backend == wgpu::Backend::Dx12,
        )?;
    }
    Ok(())
}

fn finish_fixture_samples(
    fixture: &Fixture,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> TestResult<(Vec<[u8; 4]>, Option<Vec<[u8; 4]>>)> {
    let samples = read_samples(device, queue, &fixture.colour_view, fixture.samples)?;
    let resolved = fixture
        .resolved
        .as_ref()
        .map(|view| read_samples(device, queue, view, 1))
        .transpose()?;
    Ok((samples, resolved))
}

#[test]
#[ignore = "requires selected GPU adapter; exact ordered cross-buffer1x/4x samples, resolves and depth dependencies"]
fn parallel_finish_preserves_cross_chunk_samples_and_resolves() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    for samples in [1, 4] {
        for depth_write in [false, true] {
            for seeded in [false, true] {
                let mut fixture = Fixture::with_size(&_admission, samples, 128)?;
                let mut submissions = vec![destination([93, 155, 211, 128], 0.95)];
                for index in 0..24 {
                    let alpha = ALPHAS[index % ALPHAS.len()];
                    let first = Primitive {
                        points: [[-0.8, -0.7], [0.8, -0.7], [-0.6, 0.8]],
                        ..primitive([23 + index as u8 * 7, 201, 117, alpha], 0.5)
                    };
                    let second = Primitive {
                        points: [[0.7, -0.8], [0.7, 0.7], [-0.7, 0.6]],
                        ..primitive(
                            [169, 38, 211, 255 - alpha],
                            if index % 3 == 0 { 0.75 } else { 0.25 },
                        )
                    };
                    submissions.push(draw(
                        BlendMode::Alpha,
                        depth_write,
                        if index % 2 == 0 {
                            AlphaTestPolicy::Off
                        } else {
                            AlphaTestPolicy::DominantGreaterZero
                        },
                        &[first, second],
                    ));
                    if index % 5 == 4 {
                        submissions.push(draw(
                            if index % 2 == 0 {
                                BlendMode::Add
                            } else {
                                BlendMode::Subtract
                            },
                            false,
                            AlphaTestPolicy::Off,
                            &rectangle([17, 29, 41, 129], -0.45, 0.45),
                        ));
                    }
                }
                fixture.install_at(&device, &queue, &submissions, 12, IDENTITY)?;
                let viewport = Some([8, 8, 112, 112]);
                let scissor = Some([12, 12, 104, 104]);
                let mut ordinary = device.create_command_encoder(&Default::default());
                encode_finish_fixture(&fixture, &device, &mut ordinary, seeded, viewport, scissor)?;
                queue.submit([ordinary.finish()]);
                let reference = finish_fixture_samples(&fixture, &device, &queue)?;
                for (groups_per_chunk, expected_chunks) in [(usize::MAX, 1), (4, 8)] {
                    let mut parallel =
                        encoder::OrderedSceneEncoder::for_test(&device, groups_per_chunk)?;
                    encode_finish_fixture(
                        &fixture,
                        &device,
                        &mut parallel,
                        seeded,
                        viewport,
                        scissor,
                    )?;
                    let commands = parallel.finish()?;
                    assert_eq!(
                        commands.len(),
                        expected_chunks,
                        "exercise serial fallback or all8bounded chunks plus a longer final remainder"
                    );
                    queue.submit(commands);
                    let actual = finish_fixture_samples(&fixture, &device, &queue)?;
                    assert_eq!(actual.0.len(), 128 * 128 * samples as usize);
                    assert_eq!(
                        actual, reference,
                        "stored samples and resolved RGBA: samples={samples}, depth_write={depth_write}, seeded={seeded}, groups_per_chunk={groups_per_chunk}"
                    );
                }
                fixture.scene.feedback_reference_per_triangle = true;
                let mut independent = device.create_command_encoder(&Default::default());
                encode_finish_fixture(
                    &fixture,
                    &device,
                    &mut independent,
                    seeded,
                    viewport,
                    scissor,
                )?;
                queue.submit([independent.finish()]);
                assert_eq!(
                    finish_fixture_samples(&fixture, &device, &queue)?,
                    reference,
                    "independent per-triangle oracle: samples={samples}, depth_write={depth_write}, seeded={seeded}"
                );
            }
        }
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("parallel finish fixture validation: {error}").into());
    }
    Ok(())
}

#[test]
#[ignore = "requires selected GPU adapter; worker-local validation must reject the whole segment before submit"]
fn parallel_finish_reports_worker_validation_without_submit() -> TestResult {
    use encoder::ColourEncoder;
    let (device, queue, _admission) = gpu()?;
    let fixture = Fixture::new(&_admission, 1)?;
    let mut encoder = encoder::OrderedSceneEncoder::for_test(&device, 1)?;
    encoder.before_colour_group()?;
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("intentional deferred validation fixture"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &fixture.colour_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        // Deliberately no pipeline. wgpu30 validates deferred draw state in
        // finish on the worker; a second valid chunk must not be substituted.
        pass.draw(0..3, 0..1);
    }
    encoder.before_colour_group()?;
    let result = encoder.finish();
    assert!(
        result.is_err(),
        "worker validation must prevent any segment submission"
    );
    // Deliberately no Queue::submit. A subsequent valid scene checks progress
    // in the shared pool; it need not be handled by the same worker thread.
    let mut valid = encoder::OrderedSceneEncoder::for_test(&device, 1)?;
    valid.before_colour_group()?;
    valid.before_colour_group()?;
    assert_eq!(valid.finish()?.len(), 2);
    Ok(())
}

/// Split the actual bytes uploaded by Fixture::install_at into two retained
/// packages. The global GPU indices stay unchanged; the second package now
/// has both a nonzero item base and a nonzero vertex base.
fn split_alpha_discard_fixture_packages(fixture: &mut Fixture) {
    let scene = &mut fixture.scene;
    let vertex_base = scene.items[1].vertex_base;
    let mut first = scene.builds.remove(0);
    let mut second = PackageBuild::new(None);
    second.vertex_bytes = first
        .vertex_bytes
        .split_off(vertex_base * VERTEX_STRIDE_BYTES);
    second.positions = first.positions.split_off(vertex_base);
    second.items = first.items.split_off(1);
    for item in &mut second.items {
        item.vertex_base -= vertex_base;
        for triangle in &mut item.triangles {
            for index in triangle {
                *index -= vertex_base as u32;
            }
        }
    }
    scene.builds = vec![first, second];
    scene.offsets = vec![
        PackageOffsets::default(),
        PackageOffsets {
            item_base: 1,
            vertex_base,
            ..Default::default()
        },
    ];
}

fn write_alpha_discard_fixture_lanes(
    fixture: &mut Fixture,
    queue: &wgpu::Queue,
    item: usize,
    alpha: [u8; 3],
    fba: bool,
) {
    let scene = &mut fixture.scene;
    let package = scene
        .offsets
        .partition_point(|offset| offset.item_base <= item)
        - 1;
    let base = scene.items[item].vertex_base;
    assert_eq!(scene.items[item].vertex_count, 3);
    let local = base - scene.offsets[package].vertex_base;
    let bytes = &mut scene.builds[package].vertex_bytes
        [local * VERTEX_STRIDE_BYTES..(local + 3) * VERTEX_STRIDE_BYTES];
    for (vertex, alpha) in bytes.chunks_exact_mut(VERTEX_STRIDE_BYTES).zip(alpha) {
        vertex[COLOUR_LANE_OFFSET + 3] = alpha;
        let mut flags = u32::from_le_bytes(vertex[24..28].try_into().unwrap());
        flags &= !FLAG_FRAMEBUFFER_ALPHA;
        flags |= if fba { FLAG_FRAMEBUFFER_ALPHA } else { 0 };
        vertex[24..28].copy_from_slice(&flags.to_le_bytes());
    }
    queue.write_buffer(&scene.vertices, (base * VERTEX_STRIDE_BYTES) as u64, bytes);
}

fn assert_alpha_discard_plan(
    fixture: &mut Fixture,
    rejected: usize,
    reference: bool,
) -> TestResult {
    fixture.scene.feedback_reference_per_triangle = reference;
    fixture.scene.pass_probe = Some(RefCell::new(ScenePassProbe::default()));
    let state = fixture.scene.clip.borrow();
    let plan = fixture.scene.feedback_pass_ranges(
        &state,
        &SceneColourTarget {
            colour: &fixture.colour_view,
            resolve: fixture.resolved.as_ref(),
            depth: &fixture.depth,
            clear_colour: Some(wgpu::Color::BLACK),
            clear_depth: true,
            viewport: None,
            scissor: None,
        },
        vec![(0..state.draws.len()).into()],
    )?;
    let retained = plan
        .iter()
        .flatten()
        .filter_map(|range| range.indices.as_ref())
        .map(|indices| ((indices.end - indices.start) / 3) as usize)
        .sum::<usize>();
    assert_eq!(
        retained,
        1 - rejected,
        "actual feedback plan must exercise the cull"
    );
    let probe = fixture.scene.pass_probe.as_ref().unwrap().borrow();
    assert_eq!(
        probe.feedback_source_triangles, 1,
        "all-source count is preserved"
    );
    assert_eq!(probe.feedback_alpha_rejected, rejected);
    assert_eq!(probe.feedback_saved_passes, rejected);
    assert_eq!(probe.feedback_offscreen_triangles, 0);
    Ok(())
}

fn compare_alpha_discard_reference(
    fixture: &mut Fixture,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
) -> TestResult<Vec<[u8; 4]>> {
    fixture.scene.feedback_reference_per_triangle = false;
    let actual = fixture.render(device, queue, false)?;
    let resolved = fixture
        .resolved
        .as_ref()
        .map(|view| read_samples(device, queue, view, 1))
        .transpose()?;
    assert_alpha_discard_plan(fixture, 0, true)?;
    let reference = fixture.render(device, queue, false)?;
    let reference_resolved = fixture
        .resolved
        .as_ref()
        .map(|view| read_samples(device, queue, view, 1))
        .transpose()?;
    fixture.scene.feedback_reference_per_triangle = false;
    assert_eq!(
        actual, reference,
        "all RGBA samples: {label}, {}x",
        fixture.samples
    );
    assert_eq!(
        resolved, reference_resolved,
        "resolved RGBA: {label}, {}x",
        fixture.samples
    );
    Ok(actual)
}

#[test]
#[ignore = "requires selected GPU adapter; zero-alpha rejection against independent1x/4x per-triangle feedback, depth and FBA"]
fn zero_alpha_cull_preserves_test_off_depth_fba_and_mixed_corners() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let seed = [93, 155, 211, 61];
    let sentinel = [203, 47, 91, 64];
    for samples in [1, 4] {
        for (label, policy, alphas, fba, rejected, expected) in [
            (
                "tested zero",
                AlphaTestPolicy::DominantGreaterZero,
                [0; 3],
                true,
                1,
                Some(sentinel),
            ),
            (
                "untested zero FBA",
                AlphaTestPolicy::Off,
                [0; 3],
                true,
                0,
                Some([93, 155, 211, 128]),
            ),
            (
                "untested zero no FBA",
                AlphaTestPolicy::Off,
                [0; 3],
                false,
                0,
                Some([93, 155, 211, 0]),
            ),
            (
                "mixed corner",
                AlphaTestPolicy::DominantGreaterZero,
                [0, 128, 0],
                true,
                0,
                None,
            ),
        ] {
            let mut fixture = Fixture::new(&_admission, samples)?;
            fixture.install_at(
                &device,
                &queue,
                &[
                    destination(seed, 0.9),
                    draw(
                        BlendMode::Alpha,
                        true,
                        policy,
                        &[primitive([211, 27, 159, 0], 0.25)],
                    ),
                    // If the zero-alpha ATE-off primitive were removed, this
                    // farther opaque draw would expose the lost depth write.
                    destination(sentinel, 0.5),
                ],
                17,
                IDENTITY,
            )?;
            split_alpha_discard_fixture_packages(&mut fixture);
            write_alpha_discard_fixture_lanes(&mut fixture, &queue, 1, alphas, fba);
            assert_alpha_discard_plan(&mut fixture, rejected, false)?;
            let actual = compare_alpha_discard_reference(&mut fixture, &device, &queue, label)?;
            assert_eq!(
                actual.len(),
                SIZE as usize * SIZE as usize * samples as usize
            );
            if let Some(expected) = expected {
                assert!(
                    actual.iter().all(|pixel| *pixel == expected),
                    "{label}: depth/FBA oracle"
                );
            } else {
                assert!(
                    actual.iter().any(|pixel| *pixel != sentinel),
                    "mixed alpha must reach the framebuffer"
                );
            }
        }
        // No surviving draw must still preserve the target's clear/resolve.
        let mut empty = Fixture::new(&_admission, samples)?;
        empty.install_at(
            &device,
            &queue,
            &[draw(
                BlendMode::Alpha,
                true,
                AlphaTestPolicy::DominantGreaterZero,
                &[primitive([211, 27, 159, 0], 0.25)],
            )],
            17,
            IDENTITY,
        )?;
        assert_alpha_discard_plan(&mut empty, 1, false)?;
        let actual =
            compare_alpha_discard_reference(&mut empty, &device, &queue, "wholly rejected clear")?;
        assert!(actual.iter().all(|pixel| *pixel == [0, 0, 0, 255]));
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("zero-alpha fixture validation: {error}").into());
    }
    Ok(())
}

#[test]
#[ignore = "requires selected GPU adapter; retained alpha rewrites and camera-late Fresnel against independent1x/4x feedback"]
fn zero_alpha_cull_rechecks_rewrites_and_retains_late_fresnel_uploads() -> TestResult {
    let (device, queue, _admission) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let source = [211, 27, 159, 128];
    let sentinel = [203, 47, 91, 64];
    for samples in [1, 4] {
        let mut fixture = Fixture::new(&_admission, samples)?;
        fixture.install_at(
            &device,
            &queue,
            &[
                destination([93, 155, 211, 61], 0.9),
                draw(
                    BlendMode::Alpha,
                    true,
                    AlphaTestPolicy::DominantGreaterZero,
                    &[primitive(source, 0.25)],
                ),
                destination(sentinel, 0.5),
            ],
            17,
            IDENTITY,
        )?;
        split_alpha_discard_fixture_packages(&mut fixture);
        for alpha in [0, 128, 0] {
            write_alpha_discard_fixture_lanes(&mut fixture, &queue, 1, [alpha; 3], true);
            assert_alpha_discard_plan(&mut fixture, usize::from(alpha == 0), false)?;
            let actual = compare_alpha_discard_reference(
                &mut fixture,
                &device,
                &queue,
                "retained lane rewrite",
            )?;
            let expected = if alpha == 0 { sentinel } else { source };
            assert!(actual.iter().all(|pixel| *pixel == expected));
        }
        // prepare_camera_vertex_materials overwrites GPU alpha while retaining
        // zero in PackageBuild. Reading those stale bytes must not license a cull.
        let geometry = &fixture.scene.items[1];
        let local = geometry.vertex_base - fixture.scene.offsets[1].vertex_base;
        let fresnel = lycoris_render::fresnel::Fresnel {
            bias: 128.0,
            squared_scale: 0.0,
        };
        assert_eq!(fresnel.alpha([0.0, 0.0, -1.0], &IDENTITY)?, 128);
        let positions = fixture.scene.positions
            [geometry.vertex_base..geometry.vertex_base + geometry.vertex_count]
            .to_vec();
        fixture.scene.builds[1].reflect_records.push(ReflectRecord {
            vertex_base: local,
            positions,
            normals: vec![[0.0, 0.0, -1.0]; 3],
            world: IDENTITY,
            blocks: Vec::new(),
            fresnel: Some(fresnel),
            bustup: false,
            screen_locked: false,
            render_pass: 0,
            clone_passes: 0,
        });
        fixture
            .scene
            .prepare_camera_vertex_materials(&queue, [0.0; 3], &IDENTITY, None, None)?;
        assert_eq!(
            fixture.scene.builds[1].vertex_bytes
                [local * VERTEX_STRIDE_BYTES + COLOUR_LANE_OFFSET + 3],
            0
        );
        assert_alpha_discard_plan(&mut fixture, 0, false)?;
        let actual = compare_alpha_discard_reference(
            &mut fixture,
            &device,
            &queue,
            "late Fresnel zero-to128",
        )?;
        assert!(actual.iter().all(|pixel| *pixel == source));
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("zero-alpha rewrite/Fresnel validation: {error}").into());
    }
    Ok(())
}
