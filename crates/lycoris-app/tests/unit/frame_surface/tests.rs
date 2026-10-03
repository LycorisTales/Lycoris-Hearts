use super::{
    WindowCapture, capture_bgra, capture_due, capture_stride, replace_for_accuracy_pause,
    scissor_has_pixels, unpack_capture,
};
use std::collections::VecDeque;

#[test]
fn live_resize_waits_for_latest_extent_without_same_size_starvation() {
    use super::{RESIZE_SETTLE, SurfaceResize};
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut resize = SurfaceResize::new(1280, 720);
    assert!(resize.ready(start));
    assert!(!resize.request(1280, 720, start));
    assert!(resize.request(1400, 800, start));
    assert!(!resize.ready(start + RESIZE_SETTLE - Duration::from_millis(1)));
    let later = start + Duration::from_millis(100);
    assert!(resize.request(1500, 850, later));
    assert!(!resize.ready(start + RESIZE_SETTLE));
    assert!(!resize.request(1500, 850, later + Duration::from_millis(100)));
    assert!(resize.ready(later + RESIZE_SETTLE));
    assert_eq!(resize.requested, [1500, 850]);
}

#[test]
fn minimized_surface_stays_suspended_until_a_nonzero_restore_settles() {
    use super::{RESIZE_SETTLE, SurfaceResize};
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut resize = SurfaceResize::new(1280, 720);
    resize.request(0, 0, start);
    let restored = start + Duration::from_secs(60);
    assert!(!resize.ready(restored));
    resize.request(1280, 0, restored);
    assert!(!resize.ready(restored + RESIZE_SETTLE));
    resize.request(1280, 720, restored);
    assert!(!resize.ready(restored));
    assert!(resize.ready(restored + RESIZE_SETTLE));
    assert!(!SurfaceResize::new(0, 720).ready(start));
}

#[test]
fn continuous_resize_cannot_starve_presentation_or_spend_restore_deadline() {
    use super::{RESIZE_MAX_DELAY, RESIZE_SETTLE, SurfaceResize};
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut resize = SurfaceResize::new(1280, 720);
    for step in 0..6 {
        let at = start + Duration::from_millis(step * 100);
        resize.request(1300 + step as u32, 720, at);
    }
    assert!(resize.ready(start + RESIZE_MAX_DELAY));
    resize.applied();
    resize.request(1400, 800, start + RESIZE_MAX_DELAY);
    assert!(!resize.ready(start + RESIZE_MAX_DELAY));
    resize.request(0, 0, start + RESIZE_MAX_DELAY);
    let restored = start + Duration::from_secs(60);
    resize.request(1400, 800, restored);
    assert!(!resize.ready(restored));
    assert!(resize.ready(restored + RESIZE_SETTLE));
}

#[test]
fn manual_readback_bounds_apply_to_actual_resized_surface_dimensions() -> Result<(), String> {
    assert_eq!(super::manual_readback_size(1280, 720)?, 1280 * 720 * 4);
    assert_eq!(super::manual_readback_size(65, 2)?, 1024);
    assert!(super::manual_readback_size(0, 720).is_err());
    assert!(super::manual_readback_size(1280, 0).is_err());
    assert!(super::manual_readback_size(8192, 8192).is_err());
    assert!(super::manual_readback_size(u32::MAX, 1).is_err());
    Ok(())
}

#[test]
fn accuracy_pause_capture_replaces_unreachable_exact_ticks_and_needs_no_picture() {
    let request = |tick, accuracy_pause| WindowCapture {
        path: format!("tick-{tick}.png").into(),
        tick,
        required: true,
        accuracy_pause,
    };
    let mut captures = VecDeque::from([request(2, false), request(4, false)]);
    assert!(!capture_due(captures.front().expect("exact request"), None));
    assert!(capture_due(
        captures.front().expect("exact request"),
        Some(2)
    ));
    assert_eq!(
        replace_for_accuracy_pause(&mut captures, request(1, true)),
        vec![2, 4]
    );
    assert_eq!(captures.len(), 1);
    assert!(capture_due(captures.front().expect("pause request"), None));
    assert!(capture_due(
        captures.front().expect("pause request"),
        Some(0)
    ));
}

#[test]
fn picture_metadata_uses_indexed_mesh_bounds_and_actual_clip() {
    let texture = egui::TextureId::User(7);
    let mut mesh = egui::Mesh::with_texture(texture);
    mesh.add_rect_with_uv(
        egui::Rect::from_min_max(egui::pos2(5.25, 10.25), egui::pos2(30.25, 40.25)),
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
    mesh.vertices.push(egui::epaint::Vertex {
        pos: egui::pos2(999.0, 999.0),
        uv: egui::pos2(0.0, 0.0),
        color: egui::Color32::WHITE,
    });
    let primitives = [egui::ClippedPrimitive {
        clip_rect: egui::Rect::from_min_max(egui::pos2(8.0, 12.0), egui::pos2(25.0, 35.0)),
        primitive: egui::epaint::Primitive::Mesh(mesh),
    }];
    assert_eq!(
        super::painted_picture_rect(&primitives, 2.0, texture, [100, 100]),
        Some([16, 24, 50, 70])
    );
    assert_eq!(
        super::painted_picture_rect(&primitives, 2.0, egui::TextureId::User(9), [100, 100]),
        None
    );
}

#[test]
fn actual_surface_readback_strips_padding_and_preserves_channels() -> Result<(), String> {
    assert_eq!(capture_stride(65)?, 512);
    let pixels = [1, 2, 3, 4, 9, 9, 9, 9, 5, 6, 7, 8, 9, 9, 9, 9];
    assert_eq!(
        unpack_capture(&pixels, 1, 2, 8, false)?,
        [1, 2, 3, 4, 5, 6, 7, 8]
    );
    assert_eq!(
        unpack_capture(&pixels, 1, 2, 8, true)?,
        [3, 2, 1, 4, 7, 6, 5, 8]
    );
    assert!(unpack_capture(&[], 0, 0, 0, false).is_err());
    assert!(capture_bgra(egui_wgpu::wgpu::TextureFormat::Rgba16Float).is_err());
    Ok(())
}

#[test]
fn logical_area_cannot_ack_a_picture_without_physical_pixels() {
    let rect = |min, max| egui::Rect::from_min_max(egui::pos2(min, min), egui::pos2(max, max));
    assert!(!scissor_has_pixels(rect(1.01, 1.1), 1.0, [1280, 720]));
    assert!(!scissor_has_pixels(rect(1300.0, 1400.0), 1.0, [1280, 720]));
    assert!(!scissor_has_pixels(rect(-20.0, -1.0), 2.0, [1280, 720]));
    assert!(scissor_has_pixels(rect(-20.0, 1.0), 2.0, [1280, 720]));
    assert!(scissor_has_pixels(rect(1.0, 1.5), 1.0, [1280, 720]));
    assert!(!scissor_has_pixels(rect(0.0, 100.0), 1.0, [0, 0]));
}
