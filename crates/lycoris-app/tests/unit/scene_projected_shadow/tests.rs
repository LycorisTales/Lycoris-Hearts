use super::*;
use crate::shadow_pass::ProjectedShadowDraw;
use std::error::Error;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;
const SIZE: u32 = 64;
const STORED: [u8; 4] = [100, 120, 80, 128];
const DESTINATION: [u8; 4] = [60, 110, 180, 128];
const IMAGE: [[u8; 4]; 2] = [[40, 90, 150, 0], [200, 50, 70, 128]];
const IDENTITY: [[f32; 4]; 4] = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];

fn gpu() -> TestResult<(wgpu::Device, wgpu::Queue)> {
    let selected = std::env::var("LYCORIS_GS_BLEND_BACKEND").unwrap_or_else(|_| "dx12".to_owned());
    let backends = match selected.as_str() {
        "dx12" => wgpu::Backends::DX12,
        "vulkan" => wgpu::Backends::VULKAN,
        _ => return Err("LYCORIS_GS_BLEND_BACKEND must be dx12 or vulkan".into()),
    };
    let dxc = if backends == wgpu::Backends::DX12 {
        crate::configured_dynamic_dxc_path()?
    } else {
        None
    };
    let mut descriptor = wgpu::InstanceDescriptor {
        backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    crate::apply_dynamic_dxc_override(&mut descriptor, dxc.as_deref());
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    eprintln!("PROJECTED SHADOW GPU {:?}", adapter.get_info());
    Ok(pollster::block_on(
        adapter.request_device(&Default::default()),
    )?)
}

fn source_item(textured: bool) -> DrawItem {
    DrawItem {
        name: None,
        model_index: 1,
        node_index: 1,
        record_index: 0,
        render_pass: 0,
        clone_passes: 0,
        bucket: 0,
        blend: BlendMode::Add,
        texture: None,
        triangles: 1,
        inherits_state: false,
        textured,
        two_sided: true,
        zmsk: Some(true),
        lit: false,
        second_pass: false,
        sphere_map: false,
        shadow: true,
        screen_locked: false,
        colour_sum: 0.,
        sphere: None,
        forced_sort_depth: None,
    }
}

fn install(
    scene: &mut ScenePass,
    queue: &wgpu::Queue,
    textured: bool,
    uv: f32,
    cap: bool,
) -> TestResult {
    let mut lights =
        materials::LightBindings::new("projected-source-fixture".to_owned(), Vec::new())?;
    lights.limit_alpha = false;
    let key = PipelineKey {
        blend: BlendMode::Add,
        depth_write: false,
        cull: Cull::None,
        textured,
    };
    // Deliberately start with a source Add and FBA1. Class110 replaces blend
    // mode through CalcColorRate and SetPersistenceAll forces FBA0.
    let flags = key.shader_flags(AlphaTestPolicy::DominantGreaterZero) | FLAG_FRAMEBUFFER_ALPHA;
    let mut build = PackageBuild::new(None);
    for xy in [[-1f32, -1f32], [3., -1.], [-1., 3.]] {
        for value in [xy[0], xy[1], 0.25, uv, 0.5] {
            build.vertex_bytes.extend_from_slice(&value.to_le_bytes());
        }
        let mut preprojected = STORED;
        if cap {
            preprojected[3] = 127;
        }
        build.vertex_bytes.extend_from_slice(&preprojected);
        build.vertex_bytes.extend_from_slice(&flags.to_le_bytes());
        for lane in [0f32, 0., 1.] {
            build.vertex_bytes.extend_from_slice(&lane.to_le_bytes());
        }
    }
    build.colours.push(vec![STORED; 3]);
    build.shade.instances.push(0);
    build
        .shade
        .objects
        .push(Some((1, [0.; 3], None, None, None)));
    build
        .shade
        .projected_alpha
        .push(Some(ProjectedVertexAlpha::prepare(&lights, [1.; 4], cap)?));
    build.shade.projected_lights = Some(Arc::new(lights));
    build.plan = Some(PackagePlan {
        model_camera_binding: None,
        paint: 0,
        renderer_constructor_flags_59d: None,
        constructor_persistence: BTreeMap::new(),
        morph: palette_morph::LiveParameters::default(),
        morph_record_digest: 0,
        texture_record_digest: 0,
        static_texture_comparison: false,
        items: vec![source_item(textured)],
        sources: vec![(0, 0)],
        submissions: Vec::new(),
        tints: Vec::new(),
        hidden_at_spawn: 0,
        hidden_by_script_items: 0,
        hidden_by_script_nodes: 0,
        empty: false,
    });
    build.items.push(SceneItem {
        node: None,
        key,
        material: if textured { 1 } else { 0 },
        tex1_1: Ok(None),
        sphere_map: false,
        multipass_target: None,
        shadow: true,
        vertex_base: 0,
        vertex_count: 3,
        triangles: vec![[0, 1, 2]],
        bustup: None,
    });
    let assembled = SceneItem {
        node: None,
        key,
        material: if textured { 1 } else { 0 },
        tex1_1: Ok(None),
        sphere_map: false,
        multipass_target: None,
        shadow: true,
        vertex_base: 7,
        vertex_count: 3,
        triangles: vec![[7, 8, 9]],
        bustup: None,
    };
    // The source package starts after seven unrelated assembled vertices.
    // GPU draws must localize triangles against this exact record base.
    scene.builds = vec![build];
    scene.items = vec![assembled];
    scene.offsets = vec![PackageOffsets {
        vertex_base: 7,
        item_base: 0,
        shadow_base: 0,
    }];
    let mut camera = [0u8; CAMERA_UNIFORM_BYTES as usize];
    for (i, value) in IDENTITY
        .iter()
        .flatten()
        .chain(IDENTITY.iter().flatten())
        .enumerate()
    {
        camera[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    queue.write_buffer(&scene.camera_buffer, 0, &camera);
    scene.clip.get_mut().clip_rows = Some(IDENTITY);
    Ok(())
}

fn scene_fixture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    samples: u32,
) -> TestResult<ScenePass> {
    let mut prepared = PreparedSceneContent::default();
    prepared.prepare(&[], &[], None)?;
    let mut scene = ScenePass::build_scene_content(
        device,
        queue,
        &[],
        &[],
        samples,
        SceneOptions {
            alpha_test: AlphaTestPolicy::DominantGreaterZero,
            ..SceneOptions::default()
        },
        None,
        Some(&prepared),
    )?;
    let image = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("projected original SPF image"),
        size: wgpu::Extent3d {
            width: 2,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOUR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let image_bytes: Vec<_> = IMAGE.into_iter().flatten().collect();
    queue.write_texture(
        image.as_image_copy(),
        &image_bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(8),
            rows_per_image: None,
        },
        image.size(),
    );
    // An empty library has neutral slot0. Registration makes this real image
    // its first material; neither a CPU texture surrogate nor shader constant
    // can satisfy the expected texel/alpha-test cases below.
    scene.materials.register_multipass_target(
        device,
        1,
        &image.create_view(&Default::default()),
    )?;
    Ok(scene)
}

fn check_pixels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &mut ScenePass,
    samples: u32,
    textured: bool,
    uv: f32,
    cap: bool,
    rate: f32,
    depth: f32,
) -> TestResult {
    install(scene, queue, textured, uv, cap)?;
    let texture = |format, count, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("projected source material target"),
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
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
        COLOUR_FORMAT,
        samples,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | if samples == 1 {
                wgpu::TextureUsages::COPY_SRC
            } else {
                wgpu::TextureUsages::empty()
            },
    );
    let output = texture(
        COLOUR_FORMAT,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth_texture = texture(
        DEPTH_FORMAT,
        samples,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let colour_view = colour.create_view(&Default::default());
    let output_view = output.create_view(&Default::default());
    let depth_view = depth_texture.create_view(&Default::default());
    let snapshot = GsBlendSnapshot::new(device, scene.feedback_layout(), [SIZE, SIZE], samples)?;
    let source = snapshot.source_bind(device, &colour_view)?;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("projected shadow pixel bytes"),
        size: u64::from(SIZE * SIZE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let resolve = (samples > 1).then_some(&output_view);
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("projected receiver depth/source bytes"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &colour_view,
                depth_slice: None,
                resolve_target: resolve,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: f64::from(DESTINATION[0]) / 255.,
                        g: f64::from(DESTINATION[1]) / 255.,
                        b: f64::from(DESTINATION[2]) / 255.,
                        a: f64::from(DESTINATION[3]) / 255.,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(depth),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
    }
    let flatten = lycoris_assets::shadow::flatten_matrix(
        lycoris_assets::shadow::Light::Directional([0., 0., 1.]),
        [0., 0., 1., -0.5],
    )?;
    scene.encode_projected_shadows(
        device,
        &mut encoder,
        &snapshot,
        &source,
        &SceneColourTarget {
            colour: &colour_view,
            resolve,
            depth: &depth_view,
            clear_colour: None,
            clear_depth: false,
            viewport: None,
            scissor: None,
        },
        &[ProjectedShadowDraw {
            force_alpha: false,
            caster: 0,
            light_index: 0,
            light_rank: 0,
            records: vec![0],
            flatten,
            colour_rate: rate,
        }],
    )?;
    let finished = if samples == 1 { &colour } else { &output };
    encoder.copy_texture_to_buffer(
        finished.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: None,
            },
        },
        finished.size(),
    );
    queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |status| {
            let _ = send.send(status);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    receive.recv()??;
    let bytes = readback.slice(..).get_mapped_range()?;
    let vertex_alpha = if rate == 0.5 {
        64u8
    } else if cap {
        127
    } else {
        128
    };
    let mut source = [STORED[0], STORED[1], STORED[2], vertex_alpha];
    if textured {
        let texel = IMAGE[if uv == 0.25 { 0 } else { 1 }];
        for (lane, byte) in source.iter_mut().enumerate() {
            *byte = ((u16::from(texel[lane]) * u16::from(*byte)) >> 7).min(255) as u8;
        }
    }
    let mut expected = DESTINATION;
    if depth >= 0.5 && source[3] != 0 {
        expected = source;
        if rate < 1. {
            for lane in 0..3 {
                expected[lane] = gs_blend(
                    i32::from(source[lane]),
                    i32::from(DESTINATION[lane]),
                    i32::from(source[3]),
                    i32::from(DESTINATION[lane]),
                );
            }
        }
    }
    for (at, pixel) in bytes.chunks_exact(4).enumerate() {
        assert_eq!(
            pixel, expected,
            "{samples}x textured={textured} uv={uv} cap={cap} rate={rate} receiver={depth} pixel={at}"
        );
    }
    eprintln!(
        "PROJECTED {samples}x textured={textured} uv={uv} cap={cap} rate={rate} receiver={depth} expected={expected:?}"
    );
    drop(bytes);
    readback.unmap();
    Ok(())
}

#[test]
#[ignore = "requires selected DX12/Vulkan GPU; checks native projected SPF texture/tests/alpha/depth/MSAA"]
fn projected_spf_texture_alpha_depth_and_msaa_match_gs_bytes_on_gpu() -> TestResult {
    let (device, queue) = gpu()?;
    for samples in [1, 4] {
        let mut scene = scene_fixture(&device, &queue, samples)?;
        for cap in [false, true] {
            for rate in [0.5, 1.] {
                for depth in [0.4, 0.8] {
                    for (textured, uv) in [(false, 0.5), (true, 0.25), (true, 0.75)] {
                        check_pixels(
                            &device, &queue, &mut scene, samples, textured, uv, cap, rate, depth,
                        )?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn install_layered_shadows(
    scene: &mut ScenePass,
    queue: &wgpu::Queue,
    textured: bool,
    depth_write: bool,
    camera: [[f32; 4]; 4],
) -> TestResult {
    install(scene, queue, textured, 0.75, false)?;
    let build = &mut scene.builds[0];
    build.vertex_bytes.clear();
    build.colours[0].clear();
    build.items[0].triangles.clear();
    scene.items[0].triangles.clear();
    let mut triangles = Vec::new();
    for layer in 0..3 {
        for cell in 0..16 {
            let x = (cell % 4) as f32 * 0.5 - 0.8 + layer as f32 * 0.025;
            let y = (cell / 4) as f32 * 0.5 - 0.8 + layer as f32 * 0.02;
            let z = 0.25 - layer as f32 * 0.03;
            triangles.push([[x, y, z], [x + 0.2, y, z], [x + 0.04, y + 0.2, z]]);
        }
    }
    // Offscreen and clipped triangles exercise rejection and the conservative
    // singleton fallback, including W crossings in the projective case below.
    triangles.extend([
        [[4., 4., 0.2], [5., 4., 0.2], [4., 5., 0.2]],
        [[-0.9, -0.7, -0.2], [0.7, -0.6, 0.5], [-0.4, 0.7, 0.3]],
        [[-0.3, 0.3, 0.6], [0.3, 0.3, 0.6], [-0.3, -0.3, 0.6]],
        [[-0.8, -0.4, 0.2], [-0.2, -0.4, 0.2], [-0.2, 0.2, 0.2]],
        [[-0.8, -0.4, 0.2], [-0.2, 0.2, 0.2], [-0.8, 0.2, 0.2]],
    ]);
    for (number, triangle) in triangles.iter().enumerate() {
        for (corner, point) in triangle.iter().enumerate() {
            let colour = [
                30 + (number * 7 % 190) as u8,
                180 - (number * 3 % 150) as u8,
                80 + (corner * 20) as u8,
                [0, 32, 64, 127, 128, 192][number % 6],
            ];
            for value in point
                .iter()
                .copied()
                .chain([0.25 + corner as f32 * 0.25, 0.5])
            {
                build.vertex_bytes.extend_from_slice(&value.to_le_bytes());
            }
            build.vertex_bytes.extend_from_slice(&colour);
            let flags = build.items[0]
                .key
                .shader_flags(AlphaTestPolicy::DominantGreaterZero)
                | FLAG_FRAMEBUFFER_ALPHA;
            build.vertex_bytes.extend_from_slice(&flags.to_le_bytes());
            for value in [0f32, 0., 1.] {
                build.vertex_bytes.extend_from_slice(&value.to_le_bytes());
            }
            build.colours[0].push(colour);
        }
        let base = number as u32 * 3;
        build.items[0].triangles.push([base, base + 1, base + 2]);
        scene.items[0]
            .triangles
            .push([base + 7, base + 8, base + 9]);
    }
    build.items[0].vertex_count = triangles.len() * 3;
    scene.items[0].vertex_count = triangles.len() * 3;
    build.items[0].key.depth_write = depth_write;
    scene.items[0].key.depth_write = depth_write;
    scene.clip.get_mut().clip_rows = Some(camera);
    let bytes: Vec<_> = camera
        .iter()
        .flatten()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    queue.write_buffer(&scene.camera_buffer, 0, &bytes);
    Ok(())
}

fn layered_output(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &ScenePass,
    samples: u32,
    flatten: [[f32; 4]; 4],
) -> TestResult<(Vec<[u8; 4]>, Vec<[u8; 4]>)> {
    let texture = |format, samples, usage| {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("projected shadow ordering fixture"),
                size: wgpu::Extent3d {
                    width: SIZE,
                    height: SIZE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
            .create_view(&Default::default())
    };
    let colour = texture(
        COLOUR_FORMAT,
        samples,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let resolved = texture(
        COLOUR_FORMAT,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let depth = texture(
        DEPTH_FORMAT,
        samples,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let snapshot = GsBlendSnapshot::new(device, scene.feedback_layout(), [SIZE, SIZE], samples)?;
    let source = snapshot.source_bind(device, &colour)?;
    let resolve = (samples > 1).then_some(&resolved);
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &colour,
                depth_slice: None,
                resolve_target: resolve,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.23,
                        g: 0.43,
                        b: 0.7,
                        a: 0.5,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.65),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
    }
    scene.encode_projected_shadows(
        device,
        &mut encoder,
        &snapshot,
        &source,
        &SceneColourTarget {
            colour: &colour,
            resolve,
            depth: &depth,
            clear_colour: None,
            clear_depth: false,
            viewport: Some([3, 4, 58, 56]),
            scissor: Some([8, 7, 48, 49]),
        },
        &[ProjectedShadowDraw {
            force_alpha: true,
            caster: 0,
            light_index: 0,
            light_rank: 0,
            records: vec![0],
            flatten,
            colour_rate: 0.65,
        }],
    )?;
    queue.submit([encoder.finish()]);
    let stored = gs_blend_tests::read_samples(device, queue, &colour, samples)?;
    let output = if samples == 1 {
        stored.clone()
    } else {
        gs_blend_tests::read_samples(device, queue, &resolved, 1)?
    };
    Ok((stored, output))
}

#[test]
#[ignore = "requires selected Vulkan/DX12 GPU; compares every projected shadow sample with the original encoder"]
fn projected_shadow_bounded_feedback_preserves_overlap_depth_and_homogeneous_w() -> TestResult {
    let (device, queue) = gpu()?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let camera = [
        [0.95, 0.03, 0.01, 0.02],
        [-0.02, 0.91, 0.01, -0.03],
        [0.01, -0.02, 0.9, 0.04],
        [0.03, -0.02, 0.05, 1.],
    ];
    let point_light = lycoris_assets::shadow::flatten_matrix(
        lycoris_assets::shadow::Light::Omni([-0.7, 1.1, 2., 1.]),
        [0.17, -0.11, 1., -0.4],
    )?;
    let mut crossing = IDENTITY;
    crossing[3] = [0.6, 0., 0., 0.25];
    for samples in [1, 4] {
        let mut scene = scene_fixture(&device, &queue, samples)?;
        for textured in [false, true] {
            for depth_write in [false, true] {
                install_layered_shadows(&mut scene, &queue, textured, depth_write, camera)?;
                // The fixture must actually exercise batching, not merely its
                // safe unknown-bounds fallback with two identical encoders.
                let item = &scene.items[0];
                let vertices = &scene.builds[0].vertex_bytes;
                let frame = PassViewport {
                    target: [SIZE, SIZE],
                    viewport: [3, 4, 58, 56],
                };
                let (_, stats) = layer_spatial_feedback_footprints(
                    0,
                    item.triangles.len() as u32 * 3,
                    |index| {
                        projected_triangle_coverage(
                            &item.triangles[index as usize / 3],
                            7,
                            vertices,
                            &IDENTITY,
                            &camera,
                            frame,
                        )
                    },
                )?;
                assert!(
                    stats.saved_passes > 20,
                    "fixture must share disjoint captures: {stats:?}"
                );
                assert!(stats.offscreen_triangles > 0);
                let adjacent: Vec<_> = item.triangles[item.triangles.len() - 2..]
                    .iter()
                    .map(|triangle| {
                        projected_triangle_coverage(
                            triangle, 7, vertices, &IDENTITY, &camera, frame,
                        )
                        .unwrap()
                    })
                    .collect();
                assert!(adjacent[0].bounds.overlaps(adjacent[1].bounds));
                assert!(adjacent[0].has_disjoint_shared_edge(adjacent[1]));
                for flatten in [IDENTITY, point_light, crossing] {
                    scene.feedback_reference_per_triangle = true;
                    let expected = layered_output(&device, &queue, &scene, samples, flatten)?;
                    scene.feedback_reference_per_triangle = false;
                    let actual = layered_output(&device, &queue, &scene, samples, flatten)?;
                    assert_eq!(
                        actual, expected,
                        "{samples}x textured={textured} depth_write={depth_write} flatten={flatten:?}"
                    );
                    assert!(
                        actual.0.windows(2).any(|pair| pair[0] != pair[1]),
                        "fixture draws visible shadow edges"
                    );
                }
            }
        }
    }
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("projected shadow validation: {error}").into());
    }
    Ok(())
}
