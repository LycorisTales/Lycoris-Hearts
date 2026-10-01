use crate::playback::FramePacket;
use lycoris_engine::debug_actions::{DebugFreeCameraFrame, DebugFreeCameraHud};

fn frame() -> DebugFreeCameraFrame {
    DebugFreeCameraFrame {
        marker_position: [16.0, -20.0, 12.0],
        marker_quaternion: [0.0, 0.0, 0.0, 1.0],
        marker_alpha: 1.0,
        hud: None,
    }
}

#[test]
fn camera_marker_motion_and_fade_rewrite_content_without_replacing_layout() {
    let mut packet = FramePacket::default();
    let mut absent = Vec::new();
    packet.write_layout_key(&mut absent);
    packet.overlay.debug_free_camera = Some(frame());
    let mut active = Vec::new();
    packet.write_layout_key(&mut active);
    assert_ne!(active, absent);
    let initial = packet.content_word();

    let mut moved = frame();
    moved.marker_position[0] += 1.0;
    packet.overlay.debug_free_camera = Some(moved);
    assert_ne!(packet.content_word(), initial);
    let motion = packet.content_word();
    moved.marker_alpha = 0.5;
    packet.overlay.debug_free_camera = Some(moved);
    assert_ne!(packet.content_word(), motion);
    let fade = packet.content_word();
    moved.marker_quaternion = [0.0, 1.0, 0.0, 0.0];
    packet.overlay.debug_free_camera = Some(moved);
    assert_ne!(packet.content_word(), fade);
    let rotated = packet.content_word();

    moved.hud = Some(DebugFreeCameraHud::Position {
        eye: [0.0, 0.0, -100.0],
        target: moved.marker_position,
        scene_cut: 123,
        export_number: 1,
    });
    packet.overlay.debug_free_camera = Some(moved);
    assert_eq!(
        packet.content_word(),
        rotated,
        "HUD changes do not rewrite scene geometry"
    );
    let mut after = Vec::new();
    packet.write_layout_key(&mut after);
    assert_eq!(after, active);
}

#[test]
fn reused_picture_drops_previous_camera_marker_and_hud() {
    let mut packet = FramePacket::default();
    packet.overlay.debug_free_camera = Some(frame());
    packet.reset();
    assert!(packet.overlay.debug_free_camera.is_none());
    let mut layout = Vec::new();
    packet.write_layout_key(&mut layout);
    assert!(layout.is_empty());
}
