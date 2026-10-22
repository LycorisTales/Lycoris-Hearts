use super::{capture_bgra, capture_stride, scissor_has_pixels, unpack_capture};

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
