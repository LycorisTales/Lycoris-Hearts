//! Independent command-trace and GPU fixture inputs for ordered draw runs.
use super::*;

#[test]
fn isolated_ranges_keep_absolute_order_and_retain_empty_spans() {
    assert_eq!(
        isolate_ranges(4..10, |index| [5, 7, 8].contains(&index)),
        [4..5, 5..6, 6..7, 7..8, 8..9, 9..10]
    );
    let ordinary = isolate_ranges(11..14, |_| false);
    assert_eq!(ordinary.len(), 1);
    assert_eq!(ordinary[0], 11..14);
    let empty = isolate_ranges(6..6, |_| false);
    assert_eq!(empty.len(), 1);
    assert_eq!(empty[0], 6..6);
}

#[test]
fn triangle_pass_ranges_keep_absolute_order_and_canonical_draws() -> io::Result<()> {
    let draws = [
        (9, 27, 3),
        (10, 30, 6),
        (11, 36, 0),
        (12, 36, 3),
        (13, 39, 3),
        (14, 42, 6),
        (15, 48, 3),
    ];
    let original = draws;
    let ranges = isolate_pass_ranges(&draws, 1..6, |_, (item, _, _)| {
        Ok(match item {
            10 | 14 => PassIsolation::Triangles,
            12 => PassIsolation::Submission,
            _ => PassIsolation::Ordinary,
        })
    })?;
    assert_eq!(
        ranges,
        [
            ScenePassRange {
                submissions: 1..2,
                indices: Some(30..33),
            },
            ScenePassRange {
                submissions: 1..2,
                indices: Some(33..36),
            },
            (2..3).into(),
            (3..4).into(),
            (4..5).into(),
            ScenePassRange {
                submissions: 5..6,
                indices: Some(42..45),
            },
            ScenePassRange {
                submissions: 5..6,
                indices: Some(45..48),
            },
        ]
    );
    assert_eq!(draws, original, "the canonical prepared order is read-only");
    assert_eq!(
        isolate_pass_ranges(&draws, 7..7, |_, _| Ok(PassIsolation::Triangles))?,
        [ScenePassRange::from(7..7)]
    );
    assert!(
        isolate_pass_ranges(&[(0, 0, 4)], 0..1, |_, _| { Ok(PassIsolation::Triangles) }).is_err()
    );
    Ok(())
}

#[test]
fn default_pass_isolation_splits_additive_triangles() {
    let mode = TrianglePassMode::Add;
    assert_eq!(
        scene_pass_isolation(12, false, BlendMode::Add, true, mode),
        PassIsolation::Triangles
    );
    assert_eq!(
        scene_pass_isolation(12, false, BlendMode::Add, false, mode),
        PassIsolation::Triangles
    );
    assert_eq!(
        scene_pass_isolation(12, false, BlendMode::Opaque, false, mode),
        PassIsolation::Ordinary
    );
    assert_eq!(
        scene_pass_isolation(0, false, BlendMode::Add, true, mode),
        PassIsolation::Ordinary
    );
    assert_eq!(
        scene_pass_isolation(12, true, BlendMode::Add, true, mode),
        PassIsolation::Ordinary
    );
    assert_eq!(
        scene_pass_isolation(12, false, BlendMode::Alpha, false, mode),
        PassIsolation::Submission
    );
}

fn key() -> PipelineKey {
    PipelineKey {
        blend: BlendMode::Alpha,
        depth_write: false,
        cull: Cull::None,
        textured: true,
    }
}

fn run(start: u32, count: u32) -> SceneDrawRun {
    SceneDrawRun {
        key: key(),
        material: SceneMaterial(1),
        start,
        end: start + count,
    }
}

fn collect_runs(input: &[Option<SceneDrawRun>]) -> Vec<SceneDrawRun> {
    let mut pending = SceneDrawRuns::default();
    let mut out = Vec::new();
    for &next in input.iter().chain(std::iter::once(&None)) {
        if let Some(run) = pending.push(next) {
            out.push(run);
        }
    }
    out
}

fn expanded(runs: &[SceneDrawRun]) -> Vec<(PipelineKey, SceneMaterial, u32)> {
    runs.iter()
        .flat_map(|run| (run.start..run.end).map(|index| (run.key, run.material, index)))
        .collect()
}

#[test]
fn runs_preserve_command_trace_and_stop_at_each_boundary() {
    let base = run(0, 3);
    let material = SceneDrawRun {
        material: SceneMaterial(2),
        ..run(12, 3)
    };
    let pipeline = SceneDrawRun {
        key: PipelineKey {
            depth_write: true,
            ..key()
        },
        ..run(15, 3)
    };
    let input = [
        Some(base),
        Some(run(3, 3)),
        None,
        Some(run(6, 3)),
        None,
        Some(run(9, 3)),
        Some(material),
        Some(pipeline),
        Some(run(21, 3)),
    ];
    let original: Vec<_> = input.iter().flatten().copied().collect();
    let combined = collect_runs(&input);
    assert_eq!(expanded(&combined), expanded(&original));
    assert_eq!(combined.len(), original.len() - 1);
    assert_eq!(combined[0].end, 6);
    // None explicitly represents zero-count, shadow-item and span boundaries;
    // all must split otherwise mergeable, contiguous submissions.
    for boundary in ["zero", "shadow", "span"] {
        assert_eq!(
            collect_runs(&[Some(base), None, Some(run(3, 3))]).len(),
            2,
            "{boundary}"
        );
    }
    assert_eq!(
        collect_runs(&[Some(base), Some(run(6, 3))]).len(),
        2,
        "hole"
    );
    assert_eq!(
        collect_runs(&[Some(run(0, 2)), Some(run(2, 4))]).len(),
        2,
        "partial triangles"
    );
    assert_eq!(
        collect_runs(&[Some(run(u32::MAX - 6, 3)), Some(run(u32::MAX - 3, 3))]).len(),
        1
    );
    let reversed = SceneDrawRun {
        start: 6,
        end: 3,
        ..base
    };
    assert!(!run(3, 3).can_extend(reversed));
}

#[test]
fn each_pipeline_field_and_material_identity_stops_a_run() {
    let first = run(0, 3);
    for changed in [
        SceneDrawRun {
            key: PipelineKey {
                blend: BlendMode::Add,
                ..key()
            },
            ..run(3, 3)
        },
        SceneDrawRun {
            key: PipelineKey {
                depth_write: true,
                ..key()
            },
            ..run(3, 3)
        },
        SceneDrawRun {
            key: PipelineKey {
                cull: Cull::Back,
                ..key()
            },
            ..run(3, 3)
        },
        SceneDrawRun {
            key: PipelineKey {
                textured: false,
                ..key()
            },
            ..run(3, 3)
        },
        SceneDrawRun {
            material: SceneMaterial(2),
            ..run(3, 3)
        },
    ] {
        assert_eq!(
            collect_runs(&[Some(first), Some(changed)]),
            [first, changed]
        );
    }
}

#[test]
fn particle_corner_upload_keeps_the_iip_head_and_tail_colours() {
    let quad = lycoris_render::sprites::SpriteQuad {
        corners: [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0; 3]],
        uvs: [[0.0; 2], [1.0, 0.0], [0.0, 1.0], [1.0; 2]],
        colours: [
            [200.0, 150.0, 100.0, 80.0],
            [200.0, 150.0, 100.0, 80.0],
            [40.0, 60.0, 90.0, 12.0],
            [40.0, 60.0, 90.0, 12.0],
        ],
    };
    let mut bytes = Vec::new();
    append_particle_quad(&quad, 0x1234_5678, &mut bytes);
    assert_eq!(bytes.len(), 4 * VERTEX_STRIDE as usize);
    let colour = |corner: usize| {
        let at = corner * VERTEX_STRIDE as usize + 20;
        &bytes[at..at + 4]
    };
    assert_eq!(colour(0), [200, 150, 100, 80]);
    assert_eq!(colour(1), [200, 150, 100, 80]);
    assert_eq!(colour(2), [40, 60, 90, 12]);
    assert_eq!(colour(3), [40, 60, 90, 12]);
}

/// Install already prepared test geometry, leaving renderer resources and
/// pipelines real. Equal-pixel uploads deliberately have distinct bind slots.
pub(crate) fn install(
    scene: &mut ScenePass,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> io::Result<()> {
    let image = lycoris_formats::fis::RgbaImage {
        dimensions: [1, 1],
        pixels: vec![[128, 96, 160, 96]],
        alpha: lycoris_formats::fis::AlphaScale::GsStored,
    };
    let material_a =
        scene
            .materials
            .upload(device, queue, &image, materials::AddressMode::Repeat)?;
    let material_b =
        scene
            .materials
            .upload(device, queue, &image, materials::AddressMode::Repeat)?;
    assert_ne!(material_a, material_b);
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut draws: Vec<(usize, u32, u32)> = Vec::new();
    scene.items.clear();
    for (group, key) in pipeline_keys().enumerate() {
        for ordinal in 0..6u32 {
            let base = u32::try_from(vertices.len() / VERTEX_STRIDE as usize).map_err(other)?;
            let start = u32::try_from(indices.len()).map_err(other)?;
            // Overlapping coplanar and nearer/farther triangles exercise depth
            // writes and alpha/add/subtract ordering, with both windings.
            // Put one opaque two-triangle depth writer under the later
            // alpha/no-depth tile. Both records use the same coplanar geometry:
            // their triangles share a diagonal, and the blended record replays
            // the opaque surface exactly. This models iseria_wing's slot-A/B
            // overlap rather than only unrelated geometry at nearby depth.
            let read_only_blend_depth_seed = group == 4 && ordinal == 5;
            let z = if read_only_blend_depth_seed || ordinal < 3 {
                0.45
            } else {
                0.35 + ordinal as f32 * 0.02
            };
            let coplanar_pair = [
                [[-0.85f32, -0.8, z], [-0.85, 0.8, z], [0.85, -0.8, z]],
                [[-0.85f32, 0.8, z], [0.85, 0.8, z], [0.85, -0.8, z]],
            ];
            let point_sets = if read_only_blend_depth_seed {
                coplanar_pair.to_vec()
            } else if group == 8 && ordinal < 2 {
                vec![coplanar_pair[usize::try_from(ordinal).map_err(other)?]]
            } else if ordinal % 2 == 0 {
                vec![[[-0.85f32, -0.8, z], [0.0, 0.9, z], [0.85, -0.8, z]]]
            } else {
                vec![[[-0.7f32, -0.7, z], [0.8, -0.6, z], [0.1, 0.8, z]]]
            };
            let colour = [
                40 + (group % 4) as u8 * 30,
                50 + ordinal as u8 * 20,
                120,
                if ordinal == 2 { 0 } else { 80 },
            ];
            let tile_group = if read_only_blend_depth_seed { 8 } else { group };
            let tile_x = -0.875 + f32::from(u8::try_from(tile_group % 8).map_err(other)?) * 0.25;
            let tile_y = -0.75 + f32::from(u8::try_from(tile_group / 8).map_err(other)?) * 0.5;
            let mut triangles = Vec::with_capacity(point_sets.len());
            for (triangle, points) in point_sets.into_iter().enumerate() {
                let triangle_base = base + u32::try_from(triangle * 3).map_err(other)?;
                for mut point in points {
                    // Separate pipeline cases spatially, while their six layers
                    // overlap. Later opaque cases cannot hide earlier blend
                    // errors.
                    point[0] = point[0] * 0.12 + tile_x;
                    point[1] = point[1] * 0.24 + tile_y;
                    for value in point.into_iter().chain([0.5, 0.5]) {
                        vertices.extend_from_slice(&value.to_le_bytes());
                    }
                    vertices.extend_from_slice(&colour);
                    vertices.extend_from_slice(
                        &key.shader_flags(AlphaTestPolicy::default()).to_le_bytes(),
                    );
                    // Production scene vertices now carry the posed world
                    // normal after the shader flags. These adversarial draws
                    // never set FLAG_SPHERE_MAP, so a zero normal is the exact
                    // inert value; retaining the lane is still required to
                    // keep every record on the shared 40-byte ABI.
                    vertices.extend_from_slice(&[0u8; 12]);
                    debug_assert_eq!(vertices.len() % VERTEX_STRIDE as usize, 0);
                }
                let indexed = [triangle_base, triangle_base + 1, triangle_base + 2];
                indices.extend(indexed);
                triangles.push(indexed);
            }
            let vertex_count = triangles.len() * 3;
            let index_count = u32::try_from(vertex_count).map_err(other)?;
            if group == 8 && ordinal == 1 {
                // Keep two overlapping alpha/no-depth triangles in one
                // submission and one DrawIndexed call. A pass boundary can
                // isolate this record from its neighbours, but cannot order
                // these primitives independently.
                let previous_index = scene
                    .items
                    .len()
                    .checked_sub(1)
                    .ok_or_else(|| other("merged fixture draw has no predecessor"))?;
                let previous = scene
                    .items
                    .get_mut(previous_index)
                    .ok_or_else(|| other("merged fixture item is absent"))?;
                debug_assert_eq!(previous.key, key);
                debug_assert_eq!(previous.material, material_a);
                previous.vertex_count += vertex_count;
                previous.triangles.extend(triangles);
                let (draw_item, draw_start, draw_count) = draws
                    .last_mut()
                    .ok_or_else(|| other("merged fixture command is absent"))?;
                debug_assert_eq!(*draw_item, previous_index);
                debug_assert_eq!(draw_start.saturating_add(*draw_count), start);
                *draw_count += index_count;
            } else {
                let index = scene.items.len();
                scene.items.push(SceneItem {
                    node: None,
                    key,
                    material: if ordinal < 3 { material_a } else { material_b },
                    tex1_1: Ok(None),
                    sphere_map: false,
                    multipass_target: None,
                    shadow: false,
                    vertex_base: base as usize,
                    vertex_count,
                    triangles,
                    bustup: None,
                });
                draws.push((index, start, index_count));
                if index == 0 {
                    draws.push((usize::MAX, start + 3, 0));
                }
                if index == 1 {
                    let shadow = scene.items.len();
                    scene.items.push(SceneItem {
                        shadow: true,
                        ..scene.items[index].clone()
                    });
                    draws.push((shadow, start, 3));
                }
            }
            if group == 1 && ordinal == 1 {
                // Valid, unreferenced triangle: a contiguous-state index hole.
                indices.extend([base, base + 1, base + 2]);
            }
        }
    }
    scene.vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("draw-run adversarial vertices"),
        contents: &vertices,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
    });
    let mut index_bytes = Vec::new();
    for index in indices {
        index_bytes.extend_from_slice(&index.to_le_bytes());
    }
    scene.indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("draw-run adversarial indices"),
        contents: &index_bytes,
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
    });
    let mut camera = [0u8; CAMERA_UNIFORM_BYTES as usize];
    for index in [0usize, 5, 10, 15, 16, 21, 26, 31] {
        camera[index * 4..index * 4 + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    queue.write_buffer(&scene.camera_buffer, 0, &camera);
    let state = scene.clip.get_mut();
    state.draws = draws;
    // Split inside a group of compatible draws; each span starts fresh.
    state.resolve_at = Some(6);
    Ok(())
}

pub(crate) fn install_error_case(
    scene: &mut ScenePass,
    case: usize,
) -> Option<(PipelineKey, wgpu::RenderPipeline)> {
    let mut bad = scene.items[0].clone();
    if case == 1 || case == 3 {
        bad.material = usize::MAX;
    }
    let removed = if case == 3 {
        let key = *scene.pipelines.keys().next_back()?;
        bad.key = key;
        scene.pipelines.remove(&key).map(|pipeline| (key, pipeline))
    } else {
        None
    };
    let bad_index = if case == 0 {
        usize::MAX
    } else {
        scene.items.push(bad);
        scene.items.len() - 1
    };
    let state = scene.clip.get_mut();
    state.resolve_at = None;
    state.draws = vec![(0, 0, 3), (0, 3, 3), (bad_index, u32::MAX, 3)];
    removed
}

/// Each triangle in `install` has one constant colour. Flat interpolation is
/// mathematically equivalent for this fixture and isolates interpolator error.
pub(crate) fn colour_probe(scene: &mut ScenePass, device: &wgpu::Device, mode: u8) {
    let original = scene_shader_source(scene.sample_count).into_owned();
    let source = if mode == 1 {
        original.replace(
            "@location(0) @interpolate(linear) colour",
            "@location(0) @interpolate(flat) colour",
        )
    } else if mode == 2 {
        original.replace(
            "@fragment\nfn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {",
            "struct SampleOutput { @location(0) colour: vec4<f32>, @builtin(sample_mask) mask: u32, }\n@fragment\nfn fs_main(input: VertexOutput, @builtin(sample_index) sample: u32) -> SampleOutput {",
        ).replace("return vec4(out_rgb, source_alpha);", "return SampleOutput(vec4(out_rgb, source_alpha), 1u << sample);")
    } else if mode == 9 {
        original.replace(
            "@fragment\nfn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {",
            "struct MaskOutput { @location(0) colour: vec4<f32>, @builtin(sample_mask) mask: u32, }\n@fragment\nfn fs_main(input: VertexOutput, @builtin(sample_mask) coverage: u32) -> MaskOutput {",
        ).replace("return vec4(out_rgb, source_alpha);", "return MaskOutput(vec4(out_rgb, source_alpha), coverage);")
    } else if mode == 8 {
        original.replace(
            "@fragment\nfn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {",
            "struct DepthOutput { @location(0) colour: vec4<f32>, @builtin(frag_depth) depth: f32, }\n@fragment\nfn fs_main(input: VertexOutput) -> DepthOutput {",
        ).replace("return vec4(out_rgb, source_alpha);", "return DepthOutput(vec4(out_rgb, source_alpha), input.clip.z);")
    } else if mode == 10 {
        // A real UAV side effect prevents DX12 from moving the depth test
        // ahead of the pixel shader in its default execution mode.  Unlike
        // writing frag_depth, this leaves fixed-function depth interpolation
        // at every MSAA sample intact, and it does not alter the colour output.
        original
            .replace(
                "@group(0) @binding(0) var<uniform> camera: Camera;",
                "@group(0) @binding(0) var<uniform> camera: Camera;\nstruct LateDepthDiagnostic { invocations: atomic<u32>, }\n@group(0) @binding(1) var<storage, read_write> late_depth: LateDepthDiagnostic;",
            )
            .replace(
                "@fragment\nfn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {",
                "@fragment\nfn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {\n    _ = atomicAdd(&late_depth.invocations, 1u);",
            )
    } else if mode == 3 || mode == 7 {
        let vertex = original.split("@fragment").next().unwrap_or(&original);
        format!(
            "{vertex}\n@fragment fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {{ return vec4<f32>(102.0/255.0, 51.0/255.0, 204.0/255.0, 0.625); }}\n@fragment fn fs_feedback(input: VertexOutput) -> @location(0) vec4<f32> {{ return vec4<f32>(102.0/255.0, 51.0/255.0, 204.0/255.0, 0.625); }}"
        )
    } else {
        original.to_owned()
    };
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("constant-colour interpolation diagnostic"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    if mode == 10 {
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("late-depth diagnostic camera"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let late_depth = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("late-depth diagnostic UAV"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        scene.camera_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("late-depth diagnostic camera"),
            layout: &camera_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scene.camera_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: late_depth.as_entire_binding(),
                },
            ],
        });
        scene.pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("late-depth diagnostic scene pass"),
            bind_group_layouts: &[
                Some(&camera_layout),
                Some(scene.materials.layout()),
                Some(scene.feedback_layout()),
            ],
            ..Default::default()
        });
    }
    for key in pipeline_keys() {
        let mut diagnostic_key = key;
        if mode == 4 || mode == 6 || mode == 7 {
            diagnostic_key.depth_write = false;
        }
        if mode == 5 || mode == 6 || mode == 7 {
            diagnostic_key.blend = BlendMode::Opaque;
        }
        scene.pipelines.insert(
            key,
            build_pipeline(device, &scene.pipeline_layout, &shader, diagnostic_key, 4),
        );
    }
}

pub(crate) fn restore_pipeline(
    scene: &mut ScenePass,
    removed: Option<(PipelineKey, wgpu::RenderPipeline)>,
) {
    if let Some((key, pipeline)) = removed {
        scene.pipelines.insert(key, pipeline);
    }
}

/// Change contents independently from command identity, then command ranges.
pub(crate) fn change_bundle_fixture(scene: &mut ScenePass, queue: &wgpu::Queue, case: usize) {
    match case {
        0 => queue.write_buffer(&scene.vertices, 20, &[200, 20, 70, 80]),
        1 => {
            let bytes: Vec<_> = [1u32, 0, 2]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect();
            queue.write_buffer(&scene.indices, 0, &bytes);
        }
        2 => scene.clip.get_mut().draws[0].2 = 6,
        3 => scene.clip.get_mut().draws.swap(0, 3),
        4 => scene.clip.get_mut().resolve_at = Some(4),
        5 => {
            let material = scene.items.last().map_or(0, |item| item.material);
            scene.items[0].material = material;
        }
        _ => scene.clip.get_mut().draws.resize(8193, (usize::MAX, 0, 0)),
    }
}

use lycoris_render::paint::BoundingSphere;
use lycoris_render::particle_draw::{DrawElement, EngineDraw, ParticleImage};

fn particle_element(centre: [f32; 3]) -> DrawElement {
    DrawElement {
        centre,
        // Foreign in-flight field worked around (not this task's file): `None`
        // is the one-vertex element every renderer but `ElementShape::Line`
        // draws.
        tail: None,
        // No rotation, unit scale: the corners come out at +/-1 on the basis.
        rotation: [0.0, 1.0, 1.0],
        // Over-bright red and a fractional lane: the GS byte is the VU's own
        // `ftoi0`, so 300 clamps to 255 and 9.75 truncates to 9.
        colour: [300.0, 136.0, 9.75, 128.0],
        tail_colour: None,
        // The record's RGBA is the identity here, so `colour` is the element's
        // own and `apply_colour_rate` with no rate leaves it untouched.
        element_colour: [300.0, 136.0, 9.75, 128.0],
        tail_element_colour: None,
        record_rgba: [1.0, 1.0, 1.0, 1.0],
        corners: [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]],
        uvs: [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
    }
}

fn engine_draw(node_index: u32, centres: &[[f32; 3]]) -> EngineDraw {
    EngineDraw {
        label: format!("fixture node {node_index}"),
        model_index: 0,
        node_index,
        render_pass: 0,
        clone_passes: 0,
        bucket: lycoris_render::sprites::PARTICLE_BUCKET,
        blend: BlendMode::Add,
        textured: true,
        // Foreign in-flight field worked around (not this task's file): this
        // fixture is the camera-facing quad `vu1_spriteparticle_renderer`
        // builds.
        shape: lycoris_render::particle_draw::ElementShape::Sprite,
        image: Some(ParticleImage {
            fis_offset: 743_552,
            csa: 0,
        }),
        sphere: BoundingSphere {
            center: centres.first().copied().unwrap_or([0.0; 3]),
            radius: 10.0,
        },
        sphere_complete: false,
        elements: centres.iter().copied().map(particle_element).collect(),
        // An unlit fixture engine: `colour_rate` returns `None` for it, so
        // these cases measure the draw and not the light manager.
        lit: false,
        light_rate: 0.0,
        position: [0.0; 3],
        light_mask: 0,
        programmable_colour_rate: [1.0; 4],
        colour_rate: None,
    }
}

fn source_pack(digest: &str) -> std::sync::Arc<lycoris_engine::world::MapParticlePack> {
    std::sync::Arc::new(lycoris_engine::world::MapParticlePack {
        camera_hierarchy: None,
        map: 0,
        source_address: format!("test/{digest}"),
        content_digest: digest.to_owned(),
        package: std::sync::Arc::new(Vec::new()),
        animation: None,
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        tree: Vec::new(),
        materials: Vec::new(),
        diagnostics: Vec::new(),
    })
}

fn particles(draws: Vec<EngineDraw>) -> SceneParticles {
    SceneParticles {
        tick: 0,
        page: Some(std::sync::Arc::new(Vec::new())),
        sources: vec![crate::scene_pass::ParticleSourceDraws {
            pack: source_pack("one"),
            draws,
        }],
        tails: Vec::new(),
        notes: Vec::new(),
    }
}

fn particles_from(sources: Vec<(&str, Vec<EngineDraw>)>) -> SceneParticles {
    SceneParticles {
        tick: 0,
        page: Some(std::sync::Arc::new(Vec::new())),
        sources: sources
            .into_iter()
            .map(|(digest, draws)| crate::scene_pass::ParticleSourceDraws {
                pack: source_pack(digest),
                draws,
            })
            .collect(),
        tails: Vec::new(),
        notes: Vec::new(),
    }
}

#[test]
fn one_particle_quad_is_two_strip_triangles_with_the_sprite_gs_state() -> io::Result<()> {
    let mut build = ParticleBuild::default();
    build_particle_content(
        &particles(vec![engine_draw(37, &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]])]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut build,
    )?;
    assert_eq!(build.engines, 1);
    assert_eq!(build.quads, 2);
    assert_eq!(build.items.len(), 1);
    assert_eq!(build.paint.len(), 1);
    let item = &build.items[0];
    assert_eq!(item.vertex_base, 0);
    assert_eq!(item.vertex_count, 8);
    // `(0,1,2)` and `(1,2,3)` per quad, the VU's own strip.
    assert_eq!(
        item.triangles,
        vec![[0, 1, 2], [1, 2, 3], [4, 5, 6], [5, 6, 7]]
    );
    // Additive: blended, so `ZBUF_1.ZMSK` is set and the draw writes no depth.
    // An unknown ZMSK would have written depth, which is the defect the
    // migration reference's own renderer documents.
    assert_eq!(build.paint[0].zmsk, Some(true));
    assert!(!item.key.depth_write);
    assert_eq!(item.key.blend, BlendMode::Add);
    assert_eq!(item.key.cull, Cull::None);
    assert!(item.key.textured);
    assert!(build.paint[0].two_sided);
    assert_eq!(build.paint[0].bucket, 5);
    assert_eq!(build.paint[0].triangles, 4);
    assert!(!build.paint[0].lit && !build.paint[0].shadow);
    // The near-plane stage sees the **centre**, once per corner: VU1 transforms
    // the position once and perturbs only clip x/y, so all four corners share
    // one z/w and the quad is accepted or rejected as a unit.
    assert_eq!(&build.positions[..4], &[[1.0, 2.0, 3.0]; 4]);
    assert_eq!(&build.positions[4..], &[[4.0, 5.0, 6.0]; 4]);
    // The corners themselves come from one camera basis, written per picture.
    let mut bytes = Vec::new();
    expand_particle_corners(&build, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], &mut bytes)?;
    assert_eq!(bytes.len(), build.vertex_bytes.len());
    let corner = |index: usize| -> [f32; 3] {
        std::array::from_fn(|lane| {
            let at = index * VERTEX_STRIDE as usize + lane * 4;
            f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        })
    };
    // Corner 0 is `(-1,-1)` on the basis about the first centre, corner 3 is
    // `(+1,+1)`; nothing re-applies the engine matrix to them.
    assert_eq!(corner(0), [0.0, 1.0, 3.0]);
    assert_eq!(corner(3), [2.0, 3.0, 3.0]);
    // A different basis moves the corners and nothing else.
    let mut turned = Vec::new();
    expand_particle_corners(&build, [0.0, 0.0, 1.0], [0.0, 1.0, 0.0], &mut turned)?;
    assert_ne!(turned, bytes);
    // The GS colour is whole bytes: 300 clamps at 255 and 9.75 truncates.
    assert_eq!(&bytes[20..24], &[255, 136, 9, 128]);
    assert_eq!(&turned[20..24], &[255, 136, 9, 128]);
    let flags = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    assert_eq!(flags & FLAG_TEXTURED, FLAG_TEXTURED);
    assert_eq!(flags & FLAG_PREMULTIPLY, FLAG_PREMULTIPLY);
    assert_eq!(flags & FLAG_FOGGED, 0);
    Ok(())
}

#[test]
fn a_live_empty_engine_is_counted_but_submits_no_chain() -> io::Result<()> {
    let mut build = ParticleBuild::default();
    build_particle_content(
        &particles(vec![engine_draw(37, &[]), engine_draw(39, &[[0.0; 3]])]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut build,
    )?;
    assert_eq!(build.engines, 2);
    assert_eq!(build.items.len(), 1);
    assert_eq!(build.paint.len(), 1);
    assert_eq!(build.paint[0].node_index, 39);
    Ok(())
}

#[test]
fn two_owners_engines_both_submit_and_each_names_its_own_source() -> io::Result<()> {
    let mut build = ParticleBuild::default();
    build_particle_content(
        &particles_from(vec![
            ("map-6", vec![engine_draw(37, &[[0.0, 0.0, 30.0]])]),
            (
                "actor-2127",
                vec![
                    engine_draw(8, &[]),
                    engine_draw(10, &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]),
                ],
            ),
        ]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut build,
    )?;

    assert_eq!(build.engines, 3);
    assert_eq!(build.items.len(), 2);
    assert_eq!(build.quads, 3);
    // Each submission names its own owner, in publication order.
    assert_eq!(build.item_sources, vec![0, 1]);
    assert_eq!(
        build.digests,
        vec!["map-6".to_owned(), "actor-2127".to_owned()]
    );
    assert_eq!(build.paint[0].node_index, 37);
    assert_eq!(build.paint[1].node_index, 10);
    // The key names every pinned source, so an actor tree appearing or retiring
    // invalidates the images even at an unchanged sprite-page address.
    let key = build.key.clone();
    let mut second = ParticleBuild::default();
    build_particle_content(
        &particles_from(vec![("map-6", vec![engine_draw(37, &[[0.0, 0.0, 30.0]])])]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut second,
    )?;
    assert_ne!(key, second.key);
    // And the tail is one flat vertex space whichever owner contributed it.
    assert_eq!(build.positions.len(), 12);
    assert_eq!(build.items[1].vertex_base, 4);
    Ok(())
}

#[test]
fn every_engine_indexes_its_own_quads_not_the_first_engines() -> io::Result<()> {
    let mut build = ParticleBuild::default();
    build_particle_content(
        &particles(vec![
            engine_draw(37, &[[1.0, 0.0, 0.0], [2.0, 0.0, 0.0]]),
            engine_draw(39, &[[0.0, 1.0, 0.0], [0.0, 2.0, 0.0], [0.0, 3.0, 0.0]]),
        ]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut build,
    )?;
    assert_eq!(build.items.len(), 2);
    assert_eq!(build.items[0].vertex_base, 0);
    assert_eq!(build.items[1].vertex_base, 8);
    assert_eq!(
        build.items[0].triangles,
        vec![[0, 1, 2], [1, 2, 3], [4, 5, 6], [5, 6, 7]]
    );
    assert_eq!(
        build.items[1].triangles,
        vec![
            [8, 9, 10],
            [9, 10, 11],
            [12, 13, 14],
            [13, 14, 15],
            [16, 17, 18],
            [17, 18, 19]
        ]
    );
    // Every submission's indices stay inside its own vertex range, and the two
    // ranges do not overlap.
    for item in &build.items {
        let end = item.vertex_base + item.vertex_count;
        for triangle in &item.triangles {
            for index in triangle {
                assert!((item.vertex_base..end).contains(&(*index as usize)));
            }
        }
    }
    Ok(())
}

#[test]
fn particle_and_mesh_objects_interleave_in_one_paint_order() -> io::Result<()> {
    let mut build = ParticleBuild::default();
    build_particle_content(
        &particles(vec![
            engine_draw(37, &[[0.0, 0.0, 30.0]]),
            engine_draw(39, &[[0.0, 0.0, 10.0]]),
        ]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut build,
    )?;
    let mesh = |bucket: u8, node: u32, depth: f32| DrawItem {
        name: None,
        model_index: 0,
        node_index: node,
        record_index: 0,
        render_pass: 0,
        clone_passes: 0,
        bucket,
        blend: BlendMode::Alpha,
        texture: None,
        triangles: 1,
        inherits_state: false,
        textured: true,
        two_sided: false,
        zmsk: Some(false),
        lit: false,
        second_pass: false,
        sphere_map: false,
        shadow: false,
        screen_locked: false,
        colour_sum: 0.0,
        sphere: Some(BoundingSphere {
            center: [0.0, 0.0, depth],
            radius: 0.0,
        }),
        forced_sort_depth: None,
    };
    let mut list = PaintList {
        // An opaque object, then two bucket-5 meshes at 20 and 40 units.
        items: vec![mesh(0, 1, 5.0), mesh(5, 2, 20.0), mesh(5, 3, 40.0)],
    };
    let mut positions = Vec::new();
    let mut vertex_bytes = Vec::new();
    let mut items = Vec::new();
    let mut stats = SceneStats::default();
    append_particles(
        &build,
        PackageOffsets::default(),
        &mut positions,
        &mut vertex_bytes,
        &mut items,
        &mut list,
        &mut stats,
    )?;
    let order = list.paint_order([0.0; 3], DepthPolicy::default())?;
    let names: Vec<_> = order
        .iter()
        .map(|&index| {
            let item = &list.items[index];
            (item.bucket, item.node_index)
        })
        .collect();

    assert_eq!(names, vec![(0, 1), (5, 3), (5, 2), (5, 37), (5, 39)]);
    assert_eq!(stats.particle_engines, 2);
    assert_eq!(stats.particle_quads, 2);
    Ok(())
}

/// The uploaded particle content is keyed on **what is drawn**, not on the
/// address of the page it was read out of.
///
/// An address answers "is this the
/// page I prepared from", which is not the question a consumer deciding
/// whether to rewrite is asking, and it cannot be compared by a consumer that
/// has not already decided to rewrite. Equal rows are one key however many
/// pages they lived in; a colour that advanced by one tick of its authored
/// speed is another.
#[test]
fn the_particle_content_key_is_the_drawn_rows_and_not_the_page_address() -> io::Result<()> {
    let rows = || particles(vec![engine_draw(37, &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]])]);
    let mut first = ParticleBuild::default();
    let mut second = ParticleBuild::default();
    let (one, two) = (rows(), rows());
    // Two distinct pages, both alive, with identical contents.
    match (one.page.as_ref(), two.page.as_ref()) {
        (Some(first), Some(second)) => assert!(!std::sync::Arc::ptr_eq(first, second)),
        _ => panic!("the fixture publishes a page for both"),
    }
    build_particle_content(
        &one,
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut first,
    )?;
    build_particle_content(
        &two,
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut second,
    )?;
    assert_eq!(first.key, second.key);
    assert_eq!(first.digest, second.digest);
    assert_eq!(one.digest(), two.digest());

    // One tick of the authored colour speed on one element: the same quads,
    // the same positions, the same records, a different picture.
    let mut moved = rows();
    if let Some(element) = moved
        .sources
        .first_mut()
        .and_then(|source| source.draws.first_mut())
        .and_then(|draw| draw.elements.first_mut())
    {
        element.colour[1] -= 357.0 / 60.0;
    }
    let mut third = ParticleBuild::default();
    build_particle_content(
        &moved,
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut third,
    )?;
    assert_ne!(first.key, third.key);
    assert_ne!(first.digest, third.digest);

    // So does a position, a scale, a record's UVs and a live count.
    for mutate in [
        (|element: &mut DrawElement| element.centre[0] += 0.25) as fn(&mut _),
        |element| element.rotation[1] += 0.02,
        |element| element.uvs[3] = [0.5, 1.0],
    ] {
        let mut changed = rows();
        if let Some(element) = changed
            .sources
            .first_mut()
            .and_then(|source| source.draws.first_mut())
            .and_then(|draw| draw.elements.first_mut())
        {
            mutate(element);
        }
        let mut build = ParticleBuild::default();
        build_particle_content(
            &changed,
            SceneOptions::default(),
            None,
            &mut Vec::new(),
            &mut build,
        )?;
        assert_ne!(first.key, build.key);
    }
    let mut died = rows();
    if let Some(draw) = died
        .sources
        .first_mut()
        .and_then(|source| source.draws.first_mut())
    {
        draw.elements.pop();
    }
    let mut build = ParticleBuild::default();
    build_particle_content(
        &died,
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut build,
    )?;
    assert_ne!(first.key, build.key);

    // A different owner is a different picture even at equal rows.
    let mut owner = ParticleBuild::default();
    build_particle_content(
        &particles_from(vec![(
            "another",
            vec![engine_draw(37, &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]])],
        )]),
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut owner,
    )?;
    assert_ne!(first.key, owner.key);
    Ok(())
}

/// The tick a picture's particles were published at travels with the content,
/// so a report and the `LYCORIS_PARTICLE_PROBE` line can name it.
#[test]
fn particle_content_carries_its_published_tick() -> io::Result<()> {
    let mut rows = particles(vec![engine_draw(37, &[[1.0, 2.0, 3.0]])]);
    rows.tick = 300;
    let mut build = ParticleBuild::default();
    build_particle_content(
        &rows,
        SceneOptions::default(),
        None,
        &mut Vec::new(),
        &mut build,
    )?;
    assert_eq!(build.tick, 300);
    build.clear();
    assert_eq!(build.tick, 0);
    Ok(())
}
