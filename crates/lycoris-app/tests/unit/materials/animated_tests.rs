use super::*;

#[test]
fn posed_rgba_rebuilds_from_source_even_when_authored_alpha_is_zero() -> io::Result<()> {
    use lycoris_formats::{chain::Segment, fps::Geometry, physique};
    let mut bytes = vec![0u8; 80];
    bytes[0..4].copy_from_slice(b"IDOM");
    bytes[16..18].copy_from_slice(&1u16.to_le_bytes());
    bytes[18..20].copy_from_slice(&1u16.to_le_bytes());
    bytes[20..24].copy_from_slice(&48u32.to_le_bytes());
    for i in 0..3 {
        bytes[24 + i * 4..28 + i * 4].copy_from_slice(&1f32.to_bits().to_le_bytes());
    }
    let segment = Segment {
        magic: *b"IDOM",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    };
    let parsed = physique::parse_rgba(&segment, physique::ModifierLimits::default())?;
    let tint = RgbaTint {
        mesh_segment: 0,
        owner_tree_offset: 0,
        owner_node: 0,
        initial: parsed.initial,
        selection: parsed.selection,
    };
    let geometry = Geometry {
        record_offset: 0,
        positions: vec![[0.; 3]],
        triangles: vec![],
        colours: Some(vec![[128, 64, 32, 128]]),
        normals: None,
        uvs: None,
    };
    assert_eq!(
        record_colours(&geometry, 0, Some(&tint))?,
        [[128, 64, 32, 0]]
    );
    let pose = lycoris_render::pose::NodePose {
        rgba_alpha: Some(0.5),
        ..Default::default()
    };
    assert_eq!(
        record_colours_posed(&geometry, 0, Some(&tint), Some(pose))?,
        [[128, 64, 32, 64]]
    );
    Ok(())
}

#[test]
#[ignore = "requires GPU and read-only USA map source"]
fn animated_river_gpu_pixels_and_bounded_replacement() -> Result<(), Box<dyn std::error::Error>> {
    // SAF0x00234D60 -> counters; SetTag0x00280070 -> actual slot image.
    // Checks live material binds, every uploaded byte, and cache retirement.
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::Vfs,
    };
    use lycoris_render::{map_material, map_pose};
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or("game path missing")?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = vfs.read(&"207/3~0".parse()?)?;
    let saf = vfs.read(&"207/4~0".parse()?)?;
    let segments = lycoris_formats::chain::segments(&bytes, 65536)?;
    let pose = map_pose::sample_map_pose(
        &bytes,
        Some(&saf),
        65536,
        lycoris_formats::fas::Limits::default(),
        12.0,
        Some(30.0),
    )?
    .ok_or("pose absent")?;
    let tree_segment = segments
        .iter()
        .find(|s| s.offset == pose.tree_offset)
        .ok_or("tree absent")?;
    let tree = lycoris_formats::ssf::parse(tree_segment, 65536, 65536)?;
    let write = pose.pose.texture_writes().first().ok_or("write absent")?;
    let segment_index = tree.nodes[write.node]
        .referenced_segment(&segments)?
        .ok_or("FPS absent")?;
    let segment = &segments[segment_index];
    let entries = texture::entries(&bytes, segment, 65536)?;
    let mut animation = map_material::binding(
        &bytes,
        segment,
        &entries,
        write.node,
        0,
        pose.pose.texture_writes(),
    )?
    .ok_or("binding absent")?;
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut library = MaterialLibrary::new(&device, &queue, 16384)?;
    let owner = library.register_package("river", &bytes)?;
    let mut snapshots = Vec::new();
    for counter in [0, -32, 0, -16, 0] {
        animation.scrolls[0].offset = [0, counter];
        let request = SlotRequest {
            package: owner,
            segment_index,
            segment,
            entries: &entries,
            slot: 0,
            reference: [0, 0],
            address: AddressMode::Repeat,
            palette_morph: palette_morph::LiveParameters::default(),
            palette_records: &[],
        };
        let index = library.resolve_animated(
            &device,
            &queue,
            &bytes,
            request,
            None,
            write.node as u32,
            Some(&animation),
        )?;
        assert_eq!(library.remaining_pixels, 8192);
        assert_eq!(library.binds.iter().filter(|b| b.is_some()).count(), 2);
        assert!(library.binds.len() <= 3, "unbounded animated variants");
        let bind = library.bind(index).ok_or("live animated bind missing")?;
        let observed = read_bound(&device, &queue, library.layout(), bind)?;
        let mut expected = texture::by_id(&entries, 0)?.decode_rgba(
            &bytes,
            0,
            MAX_IMAGE_BYTES,
            8192,
            MAX_VRAM_BYTES,
        )?;
        map_material::scroll_image(&mut expected, &animation.scrolls[0])?;
        let want: Vec<_> = expected.pixels.into_iter().flatten().collect();
        assert_eq!(
            observed, want,
            "GPU sampled another material or lost a lane"
        );
        snapshots.push(observed);
    }
    assert_ne!(snapshots[0], snapshots[1]);
    assert_eq!(snapshots[0], snapshots[2]);
    let key = (
        owner,
        segment_index,
        write.node as u32,
        [0, 0],
        AddressMode::Repeat,
        palette_morph::LiveParameters::default(),
        Vec::new(),
        library.filtering(),
    );
    let previous = library.animated.get(&key).ok_or("old material missing")?.1;
    let second_request = SlotRequest {
        package: owner,
        segment_index,
        segment,
        entries: &entries,
        slot: 0,
        reference: [0, 0],
        address: AddressMode::Repeat,
        palette_morph: palette_morph::LiveParameters::default(),
        palette_records: &[],
    };
    let previous_second = library.resolve_animated(
        &device,
        &queue,
        &bytes,
        second_request,
        None,
        write.node as u32 + 1,
        Some(&animation),
    )?;
    let failed: io::Result<()> = library.transaction(|staged| {
        animation.scrolls[0].offset = [0, -32];
        let request = || SlotRequest {
            package: owner,
            segment_index,
            segment,
            entries: &entries,
            slot: 0,
            reference: [0, 0],
            address: AddressMode::Repeat,
            palette_morph: palette_morph::LiveParameters::default(),
            palette_records: &[],
        };
        staged.resolve_animated(
            &device,
            &queue,
            &bytes,
            request(),
            None,
            write.node as u32,
            Some(&animation),
        )?;
        // The second slot fails after the first replacement has succeeded.
        animation.scrolls[0].record.far = [5000, 5000];
        staged.resolve_animated(
            &device,
            &queue,
            &bytes,
            request(),
            None,
            write.node as u32 + 1,
            Some(&animation),
        )?;
        Ok(())
    });
    assert!(failed.is_err());
    assert_eq!(
        library.animated.get(&key).map(|(_, index)| *index),
        Some(previous)
    );
    assert_eq!(library.remaining_pixels, 0);
    assert_eq!(
        read_bound(
            &device,
            &queue,
            library.layout(),
            library
                .bind(previous)
                .ok_or("previous bind was retired by a refused plan")?
        )?,
        snapshots[0]
    );
    assert_eq!(
        read_bound(
            &device,
            &queue,
            library.layout(),
            library
                .bind(previous_second)
                .ok_or("second old bind retired")?
        )?,
        snapshots[0]
    );
    library.retain_packages(&std::collections::BTreeSet::new());
    assert_eq!(library.remaining_pixels, 16384);
    assert_eq!(library.binds.len(), 1);
    Ok(())
}

#[test]
#[ignore = "requires GPU and read-only original USA map311 source"]
fn camera_scroll_map311_gpu_uses_live_eye() -> Result<(), Box<dyn std::error::Error>> {
    use lycoris_assets::material_animation::ScrollAnimation;
    use lycoris_formats::{
        chain,
        source::{DEFAULT_READ_LIMIT, open_source},
        ssf, texture_order,
        vfs::Vfs,
    };
    use lycoris_render::map_material::AnimatedBinding;
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or("game path missing")?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut files = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = files.read(&"517/3~0".parse()?)?;
    let segments = chain::segments(&bytes, 65536)?;
    let tree = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or("map311 tree absent")?;
    let nodes = ssf::parse(tree, 65536, 65536)?;
    let index = nodes.nodes[42]
        .referenced_segment(&segments)?
        .ok_or("node42 FPS absent")?;
    let segment = &segments[index];
    let record = texture_order::scroll_records(segment, 65536)?
        .into_iter()
        .find(|record| record.mode == 2)
        .ok_or("node42 camera scroll absent")?;
    let entries = texture::entries(&bytes, segment, 65536)?;
    let animation = AnimatedBinding {
        texture: None,
        scrolls: vec![ScrollAnimation::new(record, 1)],
    };
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut library = MaterialLibrary::new(&device, &queue, 16 * 1024 * 1024)?;
    let owner = library.register_package("map311", &bytes)?;
    let material = library.resolve_animated(
        &device,
        &queue,
        &bytes,
        SlotRequest {
            package: owner,
            segment_index: index,
            segment,
            entries: &entries,
            slot: 0,
            reference: [0, 0],
            address: AddressMode::Repeat,
            palette_morph: palette_morph::LiveParameters::default(),
            palette_records: &[],
        },
        None,
        0x8000_0000,
        Some(&animation),
    )?;
    let other_material = library.resolve_animated(
        &device,
        &queue,
        &bytes,
        SlotRequest {
            package: owner,
            segment_index: index,
            segment,
            entries: &entries,
            slot: 0,
            reference: [0, 0],
            address: AddressMode::Repeat,
            palette_morph: palette_morph::LiveParameters::default(),
            palette_records: &[],
        },
        None,
        0x8000_0001,
        Some(&animation),
    )?;
    assert_ne!(
        material, other_material,
        "two draws of one node share a camera image"
    );
    let world = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    assert!(library.update_camera_scroll(&queue, material, &world, [100.0, 0.0, 0.0])?);
    let first = read_bound(
        &device,
        &queue,
        library.layout(),
        library.bind(material).ok_or("camera bind absent")?,
    )?;
    assert!(!library.update_camera_scroll(&queue, material, &world, [100.0, 0.0, 0.0])?);
    assert!(library.update_camera_scroll(&queue, material, &world, [0.0, 0.0, 100.0])?);
    let second = read_bound(
        &device,
        &queue,
        library.layout(),
        library.bind(material).ok_or("camera bind absent")?,
    )?;
    assert_ne!(
        first, second,
        "SetTag camera update did not reach the GPU binding"
    );
    // Same package, node and slot, but a second drawn instance has a distinct
    // material owner. Its camera write must not overwrite the first bind.
    assert!(library.update_camera_scroll(&queue, material, &world, [100.0, 0.0, 0.0])?);
    let first_again = read_bound(
        &device,
        &queue,
        library.layout(),
        library.bind(material).ok_or("first camera bind absent")?,
    )?;
    let moved_world = [
        [1.0, 0.0, 0.0, 200.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    assert!(library.update_camera_scroll(
        &queue,
        other_material,
        &moved_world,
        [200.0, 0.0, 100.0]
    )?);
    let second_instance = read_bound(
        &device,
        &queue,
        library.layout(),
        library
            .bind(other_material)
            .ok_or("second camera bind absent")?,
    )?;
    let first_held = read_bound(
        &device,
        &queue,
        library.layout(),
        library.bind(material).ok_or("first camera bind absent")?,
    )?;
    assert_ne!(first_again, second_instance);
    assert_eq!(first_again, first_held);
    Ok(())
}

fn read_bound(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    bind: &wgpu::BindGroup,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(
            r#"
@group(0) @binding(0) var image:texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4<f32> {
 var p=array<vec2<f32>,3>(vec2(-1.,-1.),vec2(3.,-1.),vec2(-1.,3.));
 return vec4(p[i],0.,1.);
}
@fragment fn fs(@builtin(position) p:vec4<f32>)->@location(0) vec4<f32> {
 return textureLoad(image,vec2<i32>(p.xy),0);
}
"#
            .into(),
        ),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&pipeline_layout),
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
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 128,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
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
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 128 * 64 * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(512),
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
    let mapped = readback.slice(..).get_mapped_range()?;
    Ok(mapped.to_vec())
}
