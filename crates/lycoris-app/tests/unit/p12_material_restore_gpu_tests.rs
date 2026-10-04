// Source-backed literal GPU readback after a World checkpoint restore.
#[test]
#[ignore = "requires original USA source and a GPU adapter"]
fn p12_source_active_material_restore_reproduces_final_rgba()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::{
        geometry_view::{Camera, CaptureTarget, GeometryView},
        scene_pass::{LivePlacement, SceneOptions, ScenePackage},
    };
    use egui_wgpu::wgpu;
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?;
    let path = std::path::PathBuf::from(path);
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let mut vfs = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let model = "1367#0.1/1~0";
    let bytes = vfs.read(&model.parse().map_err(io::Error::other)?)?;
    let clip = ClipReference::parse("1367#6.1/2")?;
    let request = SessionCaptureRequest::new(161, model.to_owned(), Some(clip), 101);
    let before = session_pose_package(&path, &bytes, &request)?;
    let mut restored_request = request.clone();
    restored_request.restore_probe = true;
    let restored = session_pose_package(&path, &bytes, &restored_request)?;
    assert_eq!(before.report.tick, restored.report.tick);
    assert_eq!(before.node_palette_morphs, restored.node_palette_morphs);
    assert_eq!(before.texture_modifiers, restored.texture_modifiers);
    assert!(
        before
            .texture_modifiers
            .iter()
            .filter(|row| row.value != row.initial)
            .count()
            >= 3,
        "source wing scroll/order fields must be active at checkpoint"
    );

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .map_err(io::Error::other)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(io::Error::other)?;
    let render =
        |capture: &SessionCapture| -> Result<(Vec<u8>, usize), Box<dyn std::error::Error>> {
            let packages = [ScenePackage {
                model_camera_binding: None,
                renderer_constructor_flags_59d: None,
                filter_capture_mode: None,
                prepared_materials: None,
                label: model.to_owned(),
                bytes: &bytes,
                position: [0.0; 3],
                model_index: 0,
                receiver: false,
                focus: true,
                hidden_nodes: &[],
                palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
                node_palette_morphs: &capture.node_palette_morphs,
                texture_modifiers: &capture.texture_modifiers,
                static_texture_comparison: false,
                colour_rate: [1.0; 4],
                bustup: None,
            }];
            let root = ModelTransform {
                position: [0.0; 3],
                rotation: [0.0; 3],
            }
            .root()?;
            let live = [Some(LivePlacement {
                root,
                pose: &capture.pose,
                page: 1,
                colour_page: 0,
                node_colour_rates: &[],
                shadow_colour_rate: [1.0; 4],
            })];
            let view = GeometryView::new_with_live_scene(
                &device,
                &queue,
                &packages,
                &live,
                CaptureTarget::default(),
                SceneOptions::default(),
                None,
            )?;
            view.render(&device, &queue, Camera::default())?;
            let visible = view.check_pixels(&device, &queue)?;
            Ok((view.read_pixels(&device, &queue)?, visible))
        };
    let (first, first_visible) = render(&before)?;
    let (after, after_visible) = render(&restored)?;
    assert!(first_visible > 0, "source actor must draw visible pixels");
    assert_eq!(first_visible, after_visible);
    assert_eq!(
        first, after,
        "restored active material changed final GPU RGBA"
    );
    println!(
        "P12 restored active material GPU: {} exact RGBA bytes, {} visible pixels",
        first.len(),
        first_visible
    );
    Ok(())
}
