use super::*;

fn scene() -> Vec<u8> {
    fn node(parent: i32, kind: u8, name: &[u8], position: [f32; 3]) -> Vec<u8> {
        let mut node = vec![0; 0xa0];
        node[0..2].copy_from_slice(&0xa0u16.to_le_bytes());
        node[2..4].copy_from_slice(&0x90u16.to_le_bytes());
        node[4..8].copy_from_slice(&parent.to_le_bytes());
        node[15] = kind;
        node[0x14..0x16].copy_from_slice(&0x1ffu16.to_le_bytes());
        node[0x90..0x90 + name.len()].copy_from_slice(name);
        for offset in [0x30, 0x60] {
            node[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        for offset in [0x44, 0x48, 0x4c, 0x74, 0x78, 0x7c, 0x84] {
            node[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        for (lane, value) in position.into_iter().enumerate() {
            node[0x34 + lane * 4..0x38 + lane * 4].copy_from_slice(&value.to_le_bytes());
        }
        node
    }
    let mut payload: Vec<u8> = [2u32, 1, 3, 3]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let root = node(-1, 1, b"Root", [1000.0, 0.0, 0.0]);
    let mut camera = node(0, 3, b"AnimCam01", [-3.0, -203.0, 333.0]);
    let mut target = node(0, 1, b"AnimCam01Target", [100.0, -20.0, 300.0]);
    for (lane, value) in [2.0f32, 3.0, 4.0].into_iter().enumerate() {
        target[0x44 + lane * 4..0x48 + lane * 4].copy_from_slice(&value.to_le_bytes());
    }
    for (lane, value) in [5.0f32, 6.0, 7.0].into_iter().enumerate() {
        target[0x64 + lane * 4..0x68 + lane * 4].copy_from_slice(&value.to_le_bytes());
    }
    let fss_length = 16 + payload.len() + root.len() + camera.len() + target.len() + 4;
    camera[8..12].copy_from_slice(&(fss_length as u32).to_le_bytes());
    payload.extend(root);
    payload.extend(camera);
    payload.extend(target);
    payload.extend_from_slice(&1u32.to_le_bytes());
    let rmac: Vec<u8> = [0.7f32.to_bits(), 2, 0, 0, 0.5f32.to_bits(), 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let mut scene = Vec::new();
    for (magic, payload, previous, next) in [
        (*b"FSS\0", payload, 0, fss_length as u32),
        (*b"RMAC", rmac, fss_length as u32, 0),
    ] {
        scene.extend_from_slice(&magic);
        scene.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        scene.extend_from_slice(&previous.to_le_bytes());
        scene.extend_from_slice(&next.to_le_bytes());
        scene.extend(payload);
    }
    scene
}

#[test]
fn selected_camera_parent_uses_detached_ssf_channels_and_native_scaled_base() -> io::Result<()> {
    let entries = SourceAssets::decode_scene_cameras(&scene(), None, true, 0.0)?;
    assert_eq!(entries.len(), 1);
    let parent = entries[0]
        .target_local_object
        .expect("qualified local target object");
    assert_eq!(parent.position, [100.0, -20.0, 300.0]);
    assert_eq!(
        parent.basis,
        Some([[2.0, 0.0, 0.0], [0.0, 3.0, 0.0], [0.0, 0.0, 4.0]])
    );
    assert_eq!(parent.world_position(), [110.0, -2.0, 328.0]);
    assert_eq!(
        parent.transform_child([1.0, 2.0, 3.0])?,
        [102.0, -14.0, 312.0]
    );
    assert_eq!(entries[0].target_position, Some([1110.0, -2.0, 328.0]));
    assert_eq!(
        entries[0].local_object.unwrap().position,
        [-3.0, -203.0, 333.0]
    );
    assert_eq!(entries[0].position, Some([997.0, -203.0, 333.0]));
    Ok(())
}

/// GetCameraObject's SearchCamera (USA 27A8E8) looks at camera nodes and
/// GetCameraTargetObject's SearchName (27A820) at every named node, so a
/// target node no camera binds is still found.
#[test]
fn scene_camera_names_search_cameras_and_any_named_target() -> io::Result<()> {
    let mut bytes = scene();
    // The RMAC's +4 target node: 0 leaves AnimCam01 with no bound target.
    let rmac = bytes
        .windows(4)
        .position(|window| window == b"RMAC")
        .ok_or_else(|| io::Error::other("the fixture has no RMAC"))?;
    bytes[rmac + 20..rmac + 24].copy_from_slice(&0u32.to_le_bytes());
    let entries = SourceAssets::decode_scene_cameras(&bytes, None, false, 0.0)?;
    assert!(!entries[0].has_target);
    let table = SceneCameraTable {
        animation_attaches: true,
        environment_colour: None,
        background_nodes: None,
        entries: Arc::new(entries),
        scene: Arc::from(bytes),
        animation: None,
    };
    let name = |selector, cut, target| lycoris_engine::world::camera::SceneCameraName {
        selector,
        cut,
        target,
    };
    assert_eq!(
        SourceAssets::scene_camera_names(&table, name(0, 1, false))?,
        Some(true)
    );
    assert_eq!(
        SourceAssets::scene_camera_names(&table, name(0, 1, true))?,
        Some(true)
    );
    // RailCam01 and RailCam01Target are not in this tree: both come back null.
    assert_eq!(
        SourceAssets::scene_camera_names(&table, name(1, 1, false))?,
        Some(false)
    );
    assert_eq!(
        SourceAssets::scene_camera_names(&table, name(1, 1, true))?,
        Some(false)
    );
    // Cut 0 names the system's own object and never searches (27A8A4).
    assert_eq!(
        SourceAssets::scene_camera_names(&table, name(0, 0, false))?,
        None
    );
    Ok(())
}
