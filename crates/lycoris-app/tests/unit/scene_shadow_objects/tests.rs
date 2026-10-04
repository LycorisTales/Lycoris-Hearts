use super::*;
use lycoris_assets::assembly::AttachmentSource;

fn record(node: usize, mesh: usize, x: f32) -> RetainedShadow {
    RetainedShadow {
        framebuffer_alpha_msb: true,
        native: lycoris_engine::animation_shadow::ShadowObject {
            tree_offset: 128,
            node,
            primary: node,
            class: lycoris_engine::animation_shadow::ShadowClass::Volume,
        },
        model_index: 1,
        registration: 1,
        sorted_at_map_attach: false,
        records: vec![0],
        projected_parameters: None,
        attachment: Some(AttachmentSource {
            tree_segment: 1,
            node,
        }),
        mesh_segment: mesh,
        flags: 0x80,
        parameters: None,
        vertices: vec![[x, 0., 0.], [x + 1., 0., 0.], [x, 1., 0.]],
        shadow_position: [0.; 3],
        caster_position: [0.; 3],
        caster_light_mask: 1,
        probe_y_offset: 0.,
        root_local_y: 0.,
        programmable_colour_rate: [1.0; 4],
    }
}

#[test]
fn interleaved_records_keep_one_object_and_preserve_all_overlapping_triangles() -> io::Result<()> {
    let (mut shadows, mut centers) = (Vec::new(), Vec::new());
    retain_record(&mut shadows, &mut centers, record(2, 3, 0.), [1.; 3], 4)?;
    retain_record(&mut shadows, &mut centers, record(4, 3, 2.), [2.; 3], 4)?;
    retain_record(&mut shadows, &mut centers, record(2, 3, 0.), [1.; 3], 4)?;
    assert_eq!(
        shadows.len(),
        2,
        "records of one node share the light/resolve owner"
    );
    assert_eq!(shadows[0].vertices.len(), 6);
    assert_eq!(&shadows[0].vertices[..3], &shadows[0].vertices[3..]);
    assert_eq!(shadows[1].vertices.len(), 3);
    assert_eq!(centers, [[1.; 3], [2.; 3]]);
    Ok(())
}

#[test]
fn distinct_meshes_trees_and_unattached_records_do_not_share_an_owner() -> io::Result<()> {
    let (mut shadows, mut centers) = (Vec::new(), Vec::new());
    retain_record(&mut shadows, &mut centers, record(2, 3, 0.), [0.; 3], 4)?;
    retain_record(&mut shadows, &mut centers, record(2, 4, 0.), [0.; 3], 4)?;
    let mut other_tree = record(2, 3, 0.);
    other_tree.attachment = Some(AttachmentSource {
        tree_segment: 2,
        node: 2,
    });
    retain_record(&mut shadows, &mut centers, other_tree, [0.; 3], 4)?;
    for _ in 0..2 {
        let mut unattached = record(2, 3, 0.);
        unattached.attachment = None;
        retain_record(&mut shadows, &mut centers, unattached, [0.; 3], 4)?;
    }
    assert_eq!(shadows.len(), 5);
    assert_eq!(centers.len(), 5);
    Ok(())
}

#[test]
fn object_budget_failure_preserves_earlier_records() -> io::Result<()> {
    let (mut shadows, mut centers) = (Vec::new(), Vec::new());
    retain_record(&mut shadows, &mut centers, record(2, 3, 0.), [1.; 3], 1)?;
    assert!(retain_record(&mut shadows, &mut centers, record(2, 3, 1.), [1.; 3], 1).is_err());
    assert_eq!(shadows.len(), 1);
    assert_eq!(shadows[0].vertices.len(), 3);
    assert_eq!(centers, [[1.; 3]]);
    Ok(())
}

#[test]
#[ignore = "requires original USA assets through LYCORIS_GAME_PATH"]
fn original_actor_shadow_records_share_their_authored_object() -> io::Result<()> {
    use super::super::{
        ContentContext, PackageBuild, SceneOptions, ScenePackage, prepare_package_content,
    };
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::Vfs,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    for address in ["1207#0.1/1~0", "1207#0.43/1~0", "1486#0.1/1~0"] {
        let bytes = vfs.read(&address.parse()?)?;
        let package = ScenePackage {
            model_camera_binding: None,
            renderer_constructor_flags_59d: None,
            filter_capture_mode: None,
            label: address.to_owned(),
            bytes: &bytes,
            prepared_materials: None,
            position: [0.; 3],
            model_index: 1,
            receiver: false,
            focus: true,
            hidden_nodes: &[],
            palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
            node_palette_morphs: &[],
            texture_modifiers: &[],
            static_texture_comparison: false,
            colour_rate: [1.0; 4],
            bustup: None,
        };
        let mut build = PackageBuild::new(None);
        let mut context = ContentContext::new(SceneOptions::default(), None);
        prepare_package_content(
            None,
            &package,
            None,
            &mut context,
            &mut Vec::new(),
            &mut build,
        )?;
        assert!(
            build.stats.shadow_items > 1,
            "{address} must exercise multiple records"
        );
        assert_eq!(build.shadows.len(), 1, "{address}: one SHADOW_00 object");
        assert_eq!(build.sphere_centers.len(), 1);
        assert_eq!(
            build.shadows[0].vertices.len() / 3,
            build.stats.shadow_triangles
        );
        eprintln!(
            "M4SHADOW {address}: {} records, {} triangles, {} objects",
            build.stats.shadow_items,
            build.stats.shadow_triangles,
            build.shadows.len()
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires DX12 and Vulkan hardware; verifies corrected object/light resolve ownership"]
fn shadow_object_records_resolve_once_on_gpu() -> Result<(), Box<dyn std::error::Error>> {
    use egui_wgpu::wgpu;
    for backend in [wgpu::Backends::DX12, wgpu::Backends::VULKAN] {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: backend,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        eprintln!("M4SHADOW GPU {:?}", adapter.get_info());
        for samples in [1, 4] {
            for same_object in [true, false] {
                for receiver in [0.5, 0.1, 0.9] {
                    check_object_pixels(&device, &queue, samples, same_object, false, receiver)?;
                }
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires DX12 and Vulkan hardware; verifies native grouped children and sole primary resolve"]
fn grouped_volume_children_resolve_once_on_gpu() -> Result<(), Box<dyn std::error::Error>> {
    use egui_wgpu::wgpu;
    for backend in [wgpu::Backends::DX12, wgpu::Backends::VULKAN] {
        let mut descriptor = wgpu::InstanceDescriptor {
            backends: backend,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        };
        let dxc = if backend == wgpu::Backends::DX12 {
            crate::configured_dynamic_dxc_path()?
        } else {
            None
        };
        crate::apply_dynamic_dxc_override(&mut descriptor, dxc.as_deref());
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        eprintln!("GROUPED SHADOW GPU {:?}", adapter.get_info());
        for samples in [1, 4] {
            for receiver in [0.5, 0.1, 0.9] {
                check_object_pixels(&device, &queue, samples, false, true, receiver)?;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
fn check_object_pixels(
    device: &egui_wgpu::wgpu::Device,
    queue: &egui_wgpu::wgpu::Queue,
    samples: u32,
    same_object: bool,
    grouped: bool,
    receiver: f32,
) -> Result<(), Box<dyn std::error::Error>> {
    use crate::{shadow_pass, shadow_resolve::ShadowResolve, shadow_volume::ShadowVolume};
    use egui_wgpu::wgpu;
    let mut shadows = Vec::new();
    let mut centers = Vec::new();
    for node in [1, if same_object { 1 } else { 2 }] {
        let mut input = record(node, 3, 0.);
        input.vertices = vec![[-0.75, -0.75, 0.25], [0.75, -0.75, 0.25], [0., 0.75, 0.25]];
        retain_record(&mut shadows, &mut centers, input, [0.; 3], 2)?;
    }
    assert_eq!(shadows.len(), if same_object { 1 } else { 2 });
    if grouped {
        assert!(!same_object);
        shadows[1].native.primary = shadows[0].native.node;
    }
    let flatten = lycoris_assets::shadow::flatten_matrix(
        lycoris_assets::shadow::Light::Directional([0., 0., 1.]),
        [0., 0., 1., -0.75],
    )?;
    let clip = [
        [1., 0., 0., 0.],
        [0., -1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let volume = ShadowVolume::new(device, samples);
    let colour = ShadowResolve::new(device, samples);
    let mut plan = shadow_pass::SceneShadowPlan::default();
    for (caster, object) in shadows.iter().enumerate() {
        let triangles: Vec<_> = (0..object.vertices.len() / 3)
            .map(|index| {
                let base = (index * 3) as u32;
                [base, base + 1, base + 2]
            })
            .collect();
        let vertices =
            lycoris_assets::shadow::volume_vertices(&object.vertices, &triangles, &flatten, 2)?;
        plan.draws.push(shadow_pass::SceneShadowDraw {
            setup: shadow_pass::SCENE_COUNTER_SETUP,
            phase: shadow_pass::ShadowPhase {
                resolve_colour: true,
                framebuffer_alpha_msb: object.framebuffer_alpha_msb,
            },
            vertices,
            rgb: if grouped && caster != 0 {
                [201, 7, 130]
            } else {
                [19, 51, 43]
            },
            alpha: if grouped && caster != 0 { 117 } else { 56 },
            light_rank: 0,
            light_index: caster,
            plane: [0., 0., 1., -0.75],
            caster_node: object.native.node as i32,
            caster,
            identity: caster as u64,
        });
        plan.selected_slots.push((caster, 1));
    }
    crate::shadow_native::arrange(&shadows, &mut plan)?;
    assert_eq!(plan.draws.len(), shadows.len());
    if grouped {
        assert!(plan.draws[0].setup.prime_seven);
        assert!(!plan.draws[0].phase.resolve_colour);
        assert!(!plan.draws[1].setup.prime_seven);
        assert!(plan.draws[1].phase.resolve_colour);
    }
    let mut submissions = Vec::new();
    for draw in &plan.draws {
        submissions.push(
            volume
                .upload(device, &draw.vertices, &clip, 48)?
                .ok_or("missing shadow fixture volume")?,
        );
    }
    let texture = |format, count, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow object ownership fixture"),
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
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
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    let zero = texture(wgpu::TextureFormat::Rgba8Unorm, samples, usage);
    let one = texture(wgpu::TextureFormat::Rgba8Unorm, samples, usage);
    let depth = texture(
        wgpu::TextureFormat::Depth24PlusStencil8,
        samples,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let output = texture(
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let zero_view = zero.create_view(&Default::default());
    let one_view = one.create_view(&Default::default());
    let depth_view = depth.create_view(&Default::default());
    let output_view = output.create_view(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("shadow object ownership readback"),
        size: 64 * 64 * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow object receiver"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &zero_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 128. / 255.,
                        g: 128. / 255.,
                        b: 128. / 255.,
                        a: 128. / 255.,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(receiver),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0),
                    store: wgpu::StoreOp::Store,
                }),
            }),
            ..Default::default()
        });
    }
    let references: Vec<_> = submissions
        .iter()
        .map(|submission| vec![submission])
        .collect();
    let batches: Vec<_> = references
        .iter()
        .zip(&plan.draws)
        .map(|(references, draw)| shadow_pass::SceneBatch {
            phase: draw.phase,
            volumes: references,
            rgb: draw.rgb,
            alpha: draw.alpha,
            setup: draw.setup,
        })
        .collect();
    shadow_pass::encode_scene(
        device,
        &mut encoder,
        &colour,
        &volume,
        shadow_pass::SceneTargets {
            scissor: None,
            colour: [&zero_view, &one_view],
            resolved: &output_view,
            depth: &depth_view,
            viewport: None,
            samples,
            bindings: None,
            whole_target_copy: false,
        },
        &batches,
        2,
    )?;
    encoder.copy_texture_to_buffer(
        output.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: None,
            },
        },
        output.size(),
    );
    queue.submit([encoder.finish()]);
    let (sender, result) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |status| {
            let _ = sender.send(status);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    result.recv()??;
    let data = readback.slice(..).get_mapped_range()?;
    let mut expected = [128; 3];
    if receiver == 0.5 {
        for _ in plan.draws.iter().filter(|draw| draw.phase.resolve_colour) {
            expected = lycoris_assets::shadow::resolve_rgb([19, 51, 43], expected, 56)?;
        }
    }
    let center = &data[(32 * 64 + 32) * 4..(32 * 64 + 32) * 4 + 4];
    assert_eq!(
        &center[..3],
        &expected,
        "{samples}x same_object={same_object} grouped={grouped} receiver={receiver}: object/light resolve count"
    );
    assert_eq!(center[3], if receiver == 0.5 { 56 | 128 } else { 112 });
    assert_eq!(
        &data[0..4],
        &[128, 128, 128, 112],
        "prime7 writes raw alpha112 outside both records"
    );
    eprintln!(
        "M4SHADOW {samples}x same_object={same_object} grouped={grouped} receiver={receiver} center={center:?} expected={expected:?}"
    );
    drop(data);
    readback.unmap();
    Ok(())
}
