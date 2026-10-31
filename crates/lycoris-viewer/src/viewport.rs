//! The central viewing area and the GPU side of scene selection.
//!
//! Uploading is kept out of `shell.rs` so the shell never holds a device: the
//! shell records what it wants shown, and the application's redraw calls
//! [`sync`] with the render state it owns. The rendered picture reaches egui as
//! the resolved offscreen texture registered as a native texture, which is the
//! path `geometry-view.md` already records.
use crate::{
    effects_report::{GraphicsFacts, SceneKind},
    geometry_view::{Camera, CaptureTarget, GeometryView},
    shell::Shell,
};
use egui::Ui;
use egui_wgpu::{RenderState, wgpu};

/// The sample count the M2 exit names, asked of egui and the offscreen pass.
/// It is the geometry path's own declared count, never a separate number.
pub const REQUESTED_SAMPLES: u32 = crate::geometry_view::SAMPLE_COUNT;

/// What the shell asks the viewing area to display next.
pub struct SceneRequest {
    pub address: String,
    pub bytes: Vec<u8>,
    pub kind: SceneKind,
    pub texture_filter: crate::materials::TextureFilter,
}

/// Facts about the adapter and surface that were actually created.
///
/// `obtained_samples` is the largest count at or below the request that the
/// created adapter reports for both the surface colour format and the depth
/// format the offscreen pass uses, so a reduction is measured rather than
/// assumed.
pub fn graphics_facts(render: &RenderState, requested_backend: &str) -> GraphicsFacts {
    let info = render.adapter.get_info();
    let colour = render
        .adapter
        .get_texture_format_features(render.target_format)
        .flags;
    let depth = render
        .adapter
        .get_texture_format_features(wgpu::TextureFormat::Depth32Float)
        .flags;
    let obtained_samples = [16, 8, 4, 2, 1]
        .into_iter()
        .filter(|count| *count <= REQUESTED_SAMPLES)
        .find(|count| colour.sample_count_supported(*count) && depth.sample_count_supported(*count))
        .unwrap_or_default();
    GraphicsFacts {
        requested_backend: requested_backend.to_owned(),
        actual_backend: format!("{:?}", info.backend),
        adapter: info.name.clone(),
        requested_samples: REQUESTED_SAMPLES,
        obtained_samples,
        surface_format: format!("{:?}", render.target_format),
        offscreen_size: [
            CaptureTarget::default().width,
            CaptureTarget::default().height,
        ],
    }
}

/// Apply everything the last frame's UI asked for: replace the displayed
/// scene, re-render on a camera change, and submit a prepared static volume.
///
/// Failures are reported into the shell, never swallowed: a scene that did not
/// upload leaves no stale picture claiming to be the selection.
pub fn sync(geometry: &mut Option<GeometryView>, shell: &mut Shell, render: Option<&RenderState>) {
    let Some(render) = render else {
        return;
    };
    // The Models workspace owns its own scene while a model is loaded: it
    // submits a posed `LivePlacement` and draws through the panned orbit. The
    // stored-pose path below stays for every other case, including the first
    // frame of a selection before the model view has the package.
    if crate::model_view::sync(geometry, shell, render) {
        return;
    }
    if let Some(request) = shell.take_scene_request() {
        // A package that carries its own authored TGIL lights — a map does —
        // is shaded against them. A character package carries none, and the
        // shell holds no other package to borrow a light manager from, so it
        // keeps its stored vertex colour and the badge says `lighting.none`.
        // The offscreen capture path names a light package explicitly instead.
        let lights = match crate::materials::LightBindings::from_packages(
            &request.address,
            &[&request.bytes],
        ) {
            Ok(lights) => lights,
            Err(error) => {
                shell.report_failure(format!("{}: light binding: {error}", request.address));
                None
            }
        };
        match GeometryView::new_with_scene_owned(
            &crate::scene_pass::ordered_alpha_admission::for_render(render),
            &[crate::scene_pass::ScenePackage {
                model_camera_binding: None,
                renderer_constructor_flags_59d: None,
                filter_capture_mode: None,
                prepared_materials: None,
                label: request.address.clone(),
                bytes: &request.bytes,
                position: [0.; 3],
                model_index: 0,
                receiver: false,
                focus: true,
                // The browser preview shows one package as the file has it.
                hidden_nodes: &[],
                palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
                node_palette_morphs: &[],
                texture_modifiers: &[],
                static_texture_comparison: false,
                colour_rate: [1.0; 4],
                bustup: None,
            }],
            crate::geometry_view::CaptureTarget::default(),
            crate::scene_pass::SceneOptions {
                texture_filter: request.texture_filter,
                ..crate::scene_pass::SceneOptions::default()
            },
            lights.as_ref(),
        ) {
            Ok(view) => {
                let id = {
                    let texture = view.texture.create_view(&Default::default());
                    let mut renderer = render.renderer.write();
                    if let Some((previous, _)) = shell.preview.take() {
                        renderer.free_texture(&previous);
                    }
                    renderer.register_native_texture(
                        &render.device,
                        &texture,
                        wgpu::FilterMode::Linear,
                    )
                };
                // Every fact is derived from the scene the pass actually built,
                // so the badge can never claim more than was submitted.
                let facts = view.scene_facts(request.kind, request.address.clone());
                shell.preview = Some((
                    id,
                    format!(
                        "{} · {} triangles · {} decoded textures · {} unresolved",
                        request.address,
                        view.triangles,
                        view.decoded_assets,
                        view.unresolved_assets
                    ),
                ));
                shell.set_scene(Some(facts));
                *geometry = Some(view);
            }
            Err(error) => {
                if let Some((previous, _)) = shell.preview.take() {
                    render.renderer.write().free_texture(&previous);
                }
                *geometry = None;
                shell.set_scene(None);
                shell.report_failure(format!("{}: {error}", request.address));
            }
        }
    }
    let Some(view) = geometry.as_ref() else {
        return;
    };
    if let Some(draws) = shell.take_volume_request() {
        match view.render_volume_draws(
            &render.device,
            &render.queue,
            shell.camera,
            &draws,
            lycoris_assets::shadow::CounterSetup {
                destination_alpha_test: false,
                prime_seven: true,
            },
        ) {
            Ok(()) => shell.note_volume_preview(draws.len()),
            Err(error) => shell.report_failure(format!("static volume preview: {error}")),
        }
        return;
    }
    if shell.take_camera_dirty()
        && let Err(error) = view.render(&render.device, &render.queue, shell.camera)
    {
        shell.report_failure(format!("camera render: {error}"));
    }
}

/// The viewing area. Returns true when the camera changed this frame.
pub fn show(ui: &mut Ui, camera: &mut Camera, preview: Option<(egui::TextureId, &str)>) -> bool {
    let Some((id, label)) = preview else {
        ui.add_space(28.0);
        ui.heading("No scene selected");
        ui.label(
            "Choose a source in the header, then a package in the browser. \
             Nothing is displayed until real data has been decoded.",
        );
        return false;
    };
    let before = *camera;
    ui.label(label);
    let target = CaptureTarget::default();
    let aspect = target.width as f32 / target.height as f32;
    let available = ui.available_size();
    let width = available.x.min(available.y * aspect).max(1.0);
    let size = egui::vec2(width, width / aspect);
    let response = ui.add(egui::Image::new((id, size)).sense(egui::Sense::click_and_drag()));
    if response.dragged() {
        let delta = response.drag_delta();
        camera.yaw = (camera.yaw - delta.x * 0.4).clamp(-180.0, 180.0);
        camera.pitch = (camera.pitch + delta.y * 0.4).clamp(-89.0, 89.0);
    }
    if response.hovered() {
        let scroll = ui.input(|input| input.smooth_scroll_delta.y);
        if scroll != 0.0 {
            camera.zoom = (camera.zoom * (1.0 + scroll * 0.002)).clamp(0.1, 8.0);
        }
    }
    if response.double_clicked() {
        *camera = Camera::default();
    }
    ui.small(
        "Drag: orbit · wheel: zoom · double-click: reset view. \
         Viewport panning is not implemented; the camera has orbit, elevation and zoom only.",
    );
    *camera != before
}
