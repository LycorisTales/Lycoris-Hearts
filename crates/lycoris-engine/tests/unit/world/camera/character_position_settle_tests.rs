use super::{LookRef, SessionCamera};

/// CameraProcess_CharaPos USA278984..278990 zeroes the active camera's +0x210
/// and +0x208 on every Run of mode 5; a suspended system (CameraProcess not
/// run) leaves both records alone.
#[test]
fn a_mode_5_run_leaves_the_camera_without_look_or_parent() {
    let mut camera = SessionCamera::default();
    camera.camera_look = Some(LookRef::OwnTarget);
    camera.parent_node = Some([7; 16]);
    camera.system.set_character_position_mode();

    camera.system.set_suspended(true);
    camera.settle_character_position();
    assert_eq!(camera.camera_look, Some(LookRef::OwnTarget));
    assert_eq!(camera.parent_node, Some([7; 16]));

    camera.system.set_suspended(false);
    camera.settle_character_position();
    assert_eq!(camera.camera_look, Some(LookRef::Zero));
    assert_eq!(camera.parent_node, None);
    assert_eq!(camera.parent_target, None);
}
