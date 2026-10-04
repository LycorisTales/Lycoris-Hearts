use super::*;

/// CreateTree0x00251598 + BackGroundProcess0x002879E8: an actual map's
/// animated filter reaches worker content, retained GPU rewrite and replay.
#[test]
#[ignore = "requires GPU and read-only USA map634 source"]
fn actual_map_filter_rewrites_and_replays_through_geometry_view()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::{
        geometry_view::{CaptureTarget, FrameRequest, GeometryView},
        scene_pass::{LivePlacement, PreparedSceneContent, SceneOptions, ScenePackage},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or("game path missing")?;
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let archive = lycoris_assets::map_archive::PreparedMapArchive::load(
        source.as_ref(),
        634,
        128 * 1024 * 1024,
    )?
    .ok_or("map634 missing")?;
    let scene = archive
        .decode_attachment(3, 32 * 1024 * 1024)?
        .ok_or("scene absent")?;
    let saf = archive
        .decode_attachment(4, 32 * 1024 * 1024)?
        .ok_or("SAF absent")?;
    let poses = [300., 360., 300.]
        .into_iter()
        .map(|counter| {
            lycoris_render::map_pose::sample_map_pose(
                &scene,
                Some(&saf),
                65536,
                Default::default(),
                34.29516,
                Some(counter),
            )?
            .ok_or_else(|| io::Error::other("pose absent"))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let root = lycoris_assets::transform::translated_root([0.; 3])?;
    let packages = [ScenePackage {
        model_camera_binding: None,
        renderer_constructor_flags_59d: None,
        filter_capture_mode: Some(lycoris_render::wave_filter::package_capture_mode(&scene)?),
        prepared_materials: None,
        label: "map634 wave GPU fixture".into(),
        bytes: &scene,
        position: [0.; 3],
        model_index: 0,
        receiver: true,
        focus: true,
        hidden_nodes: &[],
        palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
        node_palette_morphs: &[],
        texture_modifiers: &[],
        static_texture_comparison: false,
        colour_rate: [1.0; 4],
        bustup: None,
    }];
    let live = |i: usize| {
        [Some(LivePlacement {
            root,
            pose: &poses[i].pose,
            page: i as u64 + 1,
            colour_page: 0,
            node_colour_rates: &[],
            shadow_colour_rate: [1.0; 4],
        })]
    };
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut prepared = PreparedSceneContent::default();
    prepared.prepare(&packages, &live(0), None)?;
    let mut view = GeometryView::new_with_scene_content(
        &device,
        &queue,
        &packages,
        &live(0),
        CaptureTarget::console_draw_target(),
        SceneOptions::default(),
        None,
        Some(&prepared),
    )?;
    let first = view
        .scene()
        .wave_filters()
        .first()
        .ok_or("filter absent from GPU scene")?
        .instance
        .clone();
    let inverse = lycoris_assets::skin::inverse_rotate_matrix(&first.world);
    let projection = [
        [1. / 300., 0., 0., 0.],
        [0., -1. / 300., 0., 0.],
        [0., 0., 1. / 10000., 0.5],
        [0., 0., 0., 1.],
    ];
    let clip = lycoris_assets::transform::multiply_rows(&projection, &inverse);
    let frame = FrameRequest {
        projected: &[],
        clip,
        view: inverse,
        viewport: None,
        background: wgpu::Color::BLACK,
        shadows: &[],
        camera: None,
        focus: None,
        shadow_clip: None,
    };
    let mut captures = Vec::new();
    let mut geometry = Vec::new();
    let mut resources = None;
    for i in 0..3 {
        if i > 0 {
            prepared.prepare(&packages, &live(i), None)?;
            view.rewrite_scene_content(
                &device,
                &queue,
                &packages,
                &live(i),
                None,
                Some(&prepared),
            )?;
        }
        view.render_frame(&device, &queue, &frame)?;
        let current = view
            .wave_filter_resources()
            .ok_or("GPU filter resources absent")?;
        if let Some(prior) = &resources {
            assert_eq!(
                prior, &current,
                "same-size wave updates recreated targets or grew buffers"
            );
        }
        resources = Some(current);
        if i < 2
            && let Some(directory) = std::env::var_os("LYCORIS_WAVE_TEST_OUTPUT")
        {
            let directory = std::path::PathBuf::from(directory);
            std::fs::create_dir_all(&directory)?;
            view.export_png(
                &device,
                &queue,
                &directory.join(format!("map634-inspection-{}.png", [300, 360][i])),
            )?;
        }
        let filters = view.scene().wave_filters();
        assert!(!filters.is_empty());
        geometry.push(
            filters
                .iter()
                .flat_map(|filter| filter.mesh.vertices.iter().map(|vertex| vertex.destination))
                .collect::<Vec<_>>(),
        );
        captures.push(view.read_pixels(&device, &queue)?);
    }
    assert_ne!(
        geometry[0], geometry[1],
        "live filter mesh did not change after60ticks"
    );
    assert_eq!(geometry[0], geometry[2], "filter mesh replay differs");
    assert_eq!(captures[0], captures[2], "retained GPU replay differs");
    let segments = lycoris_formats::chain::segments(&scene, 65536)?;
    let hidden: Vec<_> = view
        .scene()
        .wave_filters()
        .iter()
        .map(|filter| {
            let tree = segments
                .iter()
                .filter(|segment| segment.magic == *b"FSS\0")
                .position(|segment| segment.offset == filter.instance.tree_offset)
                .ok_or("filter tree absent")?;
            Ok((tree, u32::try_from(filter.instance.node)?))
        })
        .collect::<Result<_, Box<dyn std::error::Error>>>()?;
    let [package] = packages;
    let hidden_packages = [ScenePackage {
        model_camera_binding: None,
        renderer_constructor_flags_59d: None,
        hidden_nodes: &hidden,
        ..package
    }];
    prepared.prepare(&hidden_packages, &live(0), None)?;
    let hidden_view = GeometryView::new_with_scene_content(
        &device,
        &queue,
        &hidden_packages,
        &live(0),
        CaptureTarget::console_draw_target(),
        SceneOptions::default(),
        None,
        Some(&prepared),
    )?;
    assert!(
        hidden_view.scene().wave_filters().is_empty(),
        "script-hidden filter still submitted"
    );
    hidden_view.render_frame(&device, &queue, &frame)?;
    let ablated = hidden_view.read_pixels(&device, &queue)?;
    let changed = captures[0]
        .iter()
        .zip(&ablated)
        .filter(|(a, b)| a != b)
        .count();
    assert!(changed > 0, "real-map wave filter contributes no pixels");
    if let Some(directory) = std::env::var_os("LYCORIS_WAVE_TEST_OUTPUT") {
        hidden_view.export_png(
            &device,
            &queue,
            &std::path::PathBuf::from(directory).join("map634-inspection-300-hidden.png"),
        )?;
    }
    println!("map634 same-tick script-hidden ablation changed RGBbytes={changed}");
    println!(
        "map634 GPU300/360 changed RGBbytes={}, replay300 exact",
        captures[0]
            .iter()
            .zip(&captures[1])
            .filter(|(a, b)| a != b)
            .count()
    );
    Ok(())
}

#[test]
#[ignore = "requires GPU; bucket8 snapshot, depth, TCC0, 1x/4x storage"]
fn shared_snapshot_never_feeds_back_and_filters_preserve_scene_depth()
-> Result<(), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    for samples in [1, 4] {
        for (depth, always) in [(1.0, false), (0.25, false), (0.25, true)] {
            let image = draw_probe(&device, &queue, samples, depth, always, 128.0)?;
            let at =
                |x: usize, y: usize| -> &[u8] { &image[(y * 64 + x) * 4..(y * 64 + x) * 4 + 3] };
            let wanted = if depth < 0.5 && !always {
                [251, 0, 0]
            } else {
                [0, 0, 232]
            };
            assert_eq!(
                at(16, 32),
                wanted,
                "samples{samples}, depth{depth}, always{always}"
            );
            assert_eq!(
                at(40, 32),
                if depth < 0.5 && !always {
                    [0, 0, 239]
                } else {
                    [0, 0, 232]
                }
            );
            assert_eq!(
                image[(32 * 64 + 16) * 4 + 3],
                if depth < 0.5 && !always { 0 } else { 128 },
                "native alpha byte, samples{samples}, depth{depth}, always{always}"
            );
            // Disk/quads stay bounded; no fullscreen post-effect is substituted.
            assert_eq!(at(0, 0), [251, 0, 0]);
            assert_eq!(image[3], 0, "outside filter retains background alpha");
        }
    }
    for samples in [1, 4] {
        // TEST0x5000B AREF0 and byte RGBAQ: fractions below1 disappear;
        // 1.99 is byte1, not a nearly-two-byte blend.
        for (alpha, expected) in [(0.9, [251, 0, 0]), (1.99, [249, 0, 2])] {
            let image = draw_probe(&device, &queue, samples, 1.0, false, alpha)?;
            assert_eq!(
                &image[(32 * 64 + 16) * 4..(32 * 64 + 16) * 4 + 3],
                expected,
                "alpha{alpha}, samples{samples}"
            );
            assert_eq!(
                image[(32 * 64 + 16) * 4 + 3],
                if alpha < 1.0 { 0 } else { 1 },
                "raw alpha preserves native AREF truncation, samples{samples}"
            );
        }
    }
    Ok(())
}

fn draw_probe(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    samples: u32,
    depth: f32,
    always: bool,
    alpha: f32,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let colour = |count, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: count,
            dimension: wgpu::TextureDimension::D2,
            format: crate::scene_pass::COLOUR_FORMAT,
            usage,
            view_formats: &[],
        })
    };
    let target = colour(
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
    );
    let resolved = target.create_view(&Default::default());
    let msaa = colour(samples, wgpu::TextureUsages::RENDER_ATTACHMENT);
    let msaa_view = msaa.create_view(&Default::default());
    let render_view = if samples == 1 { &resolved } else { &msaa_view };
    let depth_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: target.size(),
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: crate::scene_pass::DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth_texture.create_view(&Default::default());
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(
            r#"
@vertex fn vs(@builtin(vertex_index)i:u32)->@builtin(position)vec4<f32>{
let p=array<vec2<f32>,3>(vec2(-1.,-1.),vec2(3.,-1.),vec2(-1.,3.));return vec4(p[i],0.,1.);}
@fragment fn fs(@builtin(position)p:vec4<f32>)->@location(0)vec4<f32>{
return select(vec4(251./255.,0.,0.,0.),vec4(0.,0.,239./255.,0.),p.x>=32.);}
"#
            .into(),
        ),
    });
    let base = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: crate::scene_pass::COLOUR_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: crate::scene_pass::DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    });
    let mut filters = WaveFilterPass::new(device, &resolved, samples, 0)?;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    // First writes red everywhere; second samples x=.625, inside that first
    // footprint but blue in the shared source. Its greater host depth also
    // proves the first filter did not write depth. TCC0 ignores source A=0.
    for (index, (uv, z)) in [([0.25, 0.5], 0.3), ([0.625, 0.5], 0.5)]
        .into_iter()
        .enumerate()
    {
        for [x, y] in [[-0.8, -0.8], [0.8, -0.8], [-0.8, 0.8], [0.8, 0.8]] {
            vertices.extend(floats([x, y, z, 1., uv[0], uv[1], 128., 128., 128., alpha]));
        }
        for offset in [0, 1, 2, 2, 1, 3] {
            indices.extend(((index * 4 + offset) as u32).to_le_bytes());
        }
        filters.draws.push(Draw {
            indices: (index * 6) as u32..(index * 6 + 6) as u32,
            always,
        });
    }
    filters.vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: &vertices,
        usage: wgpu::BufferUsages::VERTEX,
    });
    filters.indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: &indices,
        usage: wgpu::BufferUsages::INDEX,
    });
    queue.write_buffer(
        &filters.capture_uniform,
        0,
        &floats([0., 0., 64., 64., 576., 416., 64., 64., 0., 0., 0., 0.]),
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: render_view,
                depth_slice: None,
                resolve_target: (samples > 1).then_some(&resolved),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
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
        pass.set_pipeline(&base);
        pass.draw(0..3, 0..1);
    }
    filters.capture(&mut encoder);
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: render_view,
                depth_slice: None,
                resolve_target: (samples > 1).then_some(&resolved),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        filters.encode(&mut pass, 0)?;
        filters.encode(&mut pass, 1)?;
    }
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 64 * 64 * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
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
    device.poll(wgpu::PollType::wait_indefinitely())?;
    receiver.recv()??;
    Ok(readback.slice(..).get_mapped_range()?.to_vec())
}

#[test]
#[ignore = "requires GPU and read-only USA map840 source"]
fn actual_map_block_filter_rewrites_and_replays_through_geometry_view()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::{
        geometry_view::{CaptureTarget, FrameRequest, GeometryView},
        scene_pass::{LivePlacement, PreparedSceneContent, SceneOptions, ScenePackage},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or("game path missing")?;
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let mut files = lycoris_formats::vfs::Vfs::new(
        source.as_ref(),
        lycoris_formats::source::DEFAULT_READ_LIMIT as usize,
    );
    let scene = files.read(&"840/3~0".parse()?)?;
    let saf = files.read(&"840/4~0".parse()?)?;
    let mut name = [0; 16];
    name[..15].copy_from_slice(b"SpBlockFilter01");
    let poses = [None, Some(100.0), None]
        .into_iter()
        .map(|frame| {
            let play = frame.map(|frame| lycoris_engine::world::map_object_animation::Frame {
                node: 21,
                name,
                frame,
                written_this_run: true,
            });
            lycoris_render::map_pose::sample_map_pose_with_objects(
                &scene,
                Some(&saf),
                65536,
                Default::default(),
                0.0,
                Some(0.0),
                play.as_slice(),
            )?
            .ok_or_else(|| io::Error::other("map840 block pose absent"))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let root = lycoris_assets::transform::translated_root([0.; 3])?;
    let packages = [ScenePackage {
        model_camera_binding: None,
        renderer_constructor_flags_59d: None,
        filter_capture_mode: Some(lycoris_render::wave_filter::package_capture_mode(&scene)?),
        prepared_materials: None,
        label: "map840 block GPU fixture".into(),
        bytes: &scene,
        position: [0.; 3],
        model_index: 0,
        receiver: true,
        focus: true,
        hidden_nodes: &[],
        palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
        node_palette_morphs: &[],
        texture_modifiers: &[],
        static_texture_comparison: false,
        colour_rate: [1.0; 4],
        bustup: None,
    }];
    let live = |i: usize| {
        [Some(LivePlacement {
            root,
            pose: &poses[i].pose,
            page: i as u64 + 1,
            colour_page: 0,
            node_colour_rates: &[],
            shadow_colour_rate: [1.0; 4],
        })]
    };
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut prepared = PreparedSceneContent::default();
    prepared.prepare(&packages, &live(0), None)?;
    let mut view = GeometryView::new_with_scene_content(
        &device,
        &queue,
        &packages,
        &live(0),
        CaptureTarget::console_draw_target(),
        SceneOptions::default(),
        None,
        Some(&prepared),
    )?;
    let filter = view
        .scene()
        .frame_filters()
        .into_iter()
        .find(|filter| filter.node == 21)
        .ok_or("block filter absent from GPU scene")?;
    let inverse = lycoris_assets::skin::inverse_rotate_matrix(filter.world);
    let projection = [
        [1. / 300., 0., 0., 0.],
        [0., -1. / 300., 0., 0.],
        [0., 0., 1. / 10000., 0.5],
        [0., 0., 0., 1.],
    ];
    let clip = lycoris_assets::transform::multiply_rows(&projection, &inverse);
    let frame = FrameRequest {
        projected: &[],
        clip,
        view: inverse,
        viewport: None,
        background: wgpu::Color::BLACK,
        shadows: &[],
        camera: None,
        focus: None,
        shadow_clip: None,
    };
    let mut captures = Vec::new();
    let mut geometry = Vec::new();
    for i in 0..3 {
        if i > 0 {
            prepared.prepare(&packages, &live(i), None)?;
            view.rewrite_scene_content(
                &device,
                &queue,
                &packages,
                &live(i),
                None,
                Some(&prepared),
            )?;
        }
        view.render_frame(&device, &queue, &frame)?;
        let filters = view.scene().frame_filters();
        let block = filters
            .into_iter()
            .find(|filter| filter.node == 21)
            .ok_or("block filter node21 absent after rewrite")?;
        geometry.push(
            block
                .mesh
                .vertices
                .iter()
                .map(|vertex| vertex.destination)
                .collect::<Vec<_>>(),
        );
        captures.push(view.read_pixels(&device, &queue)?);
    }
    assert_ne!(
        geometry[0], geometry[1],
        "object-play block mesh did not move"
    );
    assert_eq!(geometry[0], geometry[2], "block mesh replay differs");
    assert_ne!(
        captures[0], captures[1],
        "block filter did not change rendered pixels"
    );
    assert_eq!(captures[0], captures[2], "block filter GPU replay differs");
    Ok(())
}
