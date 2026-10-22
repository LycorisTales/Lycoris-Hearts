use super::*;

#[test]
fn orcs_camera_cylinder_selects_jack_only() {
    let eye = [2282.0, -132.0, -34.0];
    let jack = CharacterWalk {
        height: 168.91716,
        radius: 25.0,
        half_x: 0.0,
        half_z: 0.0,
        kind: 1,
        centre_x: 0.0,
        centre_z: 0.0,
    };
    let clive = CharacterWalk {
        height: 179.20837,
        radius: 22.5,
        half_x: 0.0,
        half_z: 0.0,
        kind: 1,
        centre_x: 0.0,
        centre_z: 0.0,
    };
    // Live positions from the same supplied state.
    assert!(camera_intersects(
        jack,
        [2242.0, -0.054_198_98, 19.0],
        1.6706293,
        eye,
        false
    ));
    assert!(!camera_intersects(
        clive,
        [2217.0, -0.054_198_98, 39.0],
        1.902409,
        eye,
        false
    ));
}

#[test]
fn camera_fade_takes_six_following_runs() {
    let mut fade = CameraFade::default();
    fade.set_hidden(true, false);
    assert_eq!(fade.value, 1.0);
    for _ in 0..5 {
        assert!(fade.advance(1.0));
    }
    assert!((fade.value - 1.0 / 6.0).abs() < 1.0e-6);
    assert!(!fade.advance(1.0));
    assert_eq!(fade.value, 0.0);
}
