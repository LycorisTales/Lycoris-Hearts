use super::{CameraLens, projector_sync_camera};

/// The projector distance is (both scales * viewport width / 2) /
/// tanf(angle / 2). A 640-wide window (1728..2368), scales 2.0 and 0.5 and a
/// quarter-turn angle give 320 / tan(pi/4) = 320. Syncing to the camera
/// stores twice that unless the distance is kept, and puts the projector on
/// the camera's matrix translation with the matrix's posture.
#[test]
fn a_camera_synced_projector_takes_the_camera_pose_and_twice_its_distance() {
    let mut lens = CameraLens::background_defaults(640, 448);
    lens.scale_258 = 2.0;
    lens.scale_254 = 0.5;
    lens.angle_260 = f32::from_bits(0x3fc9_0fdb);
    assert_eq!(lens.viewport_2a0[0] - lens.viewport_290[0], 640.0);
    assert_eq!(lens.calc_projector_distance(), 320.0);

    let mut world = crate::dynamics::IDENTITY;
    world[0][3] = 5.0;
    world[1][3] = -6.0;
    world[2][3] = 7.0;
    let synced = projector_sync_camera(&world, &lens, false);
    assert_eq!(synced.position, [5.0, -6.0, 7.0, 1.0]);
    assert_eq!(synced.posture, [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(synced.distance_218, Some(640.0));

    // Keeping the distance leaves the stored distance alone.
    assert_eq!(
        projector_sync_camera(&world, &lens, true).distance_218,
        None
    );
}
