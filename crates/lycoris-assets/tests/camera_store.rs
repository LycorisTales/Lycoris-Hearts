use lycoris_assets::{camera::CameraProjectionState, camera_store::*};
fn world() -> [[f32; 4]; 4] {
    [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ]
}
fn camera() -> CameraInstance {
    CameraInstance {
        projection: CameraProjectionState::background_defaults(640, 448),
        parent: None,
        target: CameraTarget::None,
        local: lycoris_formats::ssf::TransformChannels {
            rotation: [0., 0., 0., 1.],
            position: [0.; 3],
            scale: [1.; 3],
        },
        pivot: lycoris_formats::ssf::TransformChannels {
            rotation: [0., 0., 0., 1.],
            position: [1., 2., 3.],
            scale: [2., 3., 4.],
        },
        target_roll: 0.7,
        focus_distance: 1.,
        aperture: 2.,
        flag_3de: 0,
        flag_3df: 1,
        flag_3e0: 0,
        flag_3e1: 0,
        field_3d4: 0,
        field_3d8: 0,
        field_3d9: 0,
        world: Some(world()),
    }
}
fn controls() -> SelectionControls {
    SelectionControls {
        aperture: 100.,
        focus_distance: 500.,
        flag_3de: 1,
        flag_3e0: 2,
        flag_3e1: 3,
    }
}

#[test]
fn loaded_camera_owns_channels_and_uses_current_basis() -> std::io::Result<()> {
    use lycoris_formats::{
        camera::CameraRecord,
        ssf::{Node, Tree},
    };
    let mut bytes = [0u8; 0x90];
    bytes[15] = 3;
    for (offset, value) in [
        (0x24, 0.6f32),
        (0x30, 0.8),
        (0x34, 10.),
        (0x38, 20.),
        (0x3c, 30.),
        (0x44, 1.),
        (0x48, 1.),
        (0x4c, 1.),
        (0x60, 1.),
        (0x74, 1.),
        (0x78, 1.),
        (0x7c, 1.),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let tree = Tree {
        flags: 1,
        commands: vec![],
        nodes: vec![Node {
            offset: 0,
            data: &bytes,
            name: Some(b"RailCam02"),
        }],
    };
    let record = CameraRecord {
        angle_260: 0.6,
        target_node: 1,
        offset_298: 12.,
        offset_2a8: 900.,
        field_274: 0.75,
        use_offsets: 1,
    };
    let mut fallback = camera();
    fallback.projection.scale_258 = 2.;
    let mut store = CameraStore::new(20, 3, fallback)?;
    let initial = store.fallback();
    let id = store.load_camera(&tree.nodes[0], &record, None)?;
    assert_eq!(store.active(), Some(initial));
    let loaded = store.get(id)?;
    assert_eq!(loaded.local.position, [10., 20., 30.]);
    assert_eq!(
        loaded.local.rotation,
        lycoris_assets::camera::loaded_rotation([0.6, 0., 0., 0.8])?
    );
    assert_eq!(loaded.pivot.position, [0.; 3]);
    assert_eq!(loaded.target_roll, 0.6);
    assert_eq!(loaded.projection.scale_258, 2.);
    assert_eq!(loaded.projection.viewport_290[2], 12.);
    assert_eq!(loaded.projection.viewport_2a0[2], 900.);
    assert_eq!(loaded.projection.field_274, 0.75);
    assert_eq!(loaded.aperture, 2.);
    assert!(loaded.world.is_none());
    store.select_from_scene(Some((&tree, &[Some(id)])), 1, 2, controls())?;
    let matrices = store.rebuild_detached(
        id,
        0,
        lycoris_assets::transform::ScaleFlagMode::ForceInherit,
        Some([10., 20., 100.]),
    )?;
    assert_eq!(
        [
            matrices.world[0][3],
            matrices.world[1][3],
            matrices.world[2][3]
        ],
        [10., 20., 30.]
    );
    assert!(store.prepare_active()?.is_some());
    // Loading now inherits the selected basis's updated controls, not fallback.
    let next = store.load_camera(&tree.nodes[0], &record, None)?;
    assert_eq!(store.get(next)?.aperture, 44.);
    assert_eq!(store.get(next)?.focus_distance, 500.);
    assert!(store.load_camera(&tree.nodes[0], &record, None).is_err());
    assert_eq!(store.active(), Some(id));
    // All short public Node slices fail without indexing panics or mutations.
    let mut malformed_store = CameraStore::new(21, 2, camera())?;
    for length in 0..0x80 {
        let node = Node {
            offset: 0,
            data: &bytes[..length],
            name: None,
        };
        assert!(malformed_store.load_camera(&node, &record, None).is_err());
        assert_eq!(malformed_store.active(), Some(malformed_store.fallback()));
    }
    let wrong_class = [0u8; 0x90];
    assert!(
        malformed_store
            .load_camera(
                &Node {
                    offset: 0,
                    data: &wrong_class,
                    name: None,
                },
                &record,
                None
            )
            .is_err()
    );
    // Failed loads consumed no slots.
    malformed_store.load_camera(&tree.nodes[0], &record, None)?;
    store.retire(id)?;
    assert!(store.load_camera(&tree.nodes[0], &record, None).is_err());
    assert_eq!(store.active(), None);
    Ok(())
}

#[test]
fn scene_request_rebuilds_selected_pose_and_rejects_stale_match() -> std::io::Result<()> {
    use lycoris_formats::ssf::{Node, TransformChannels, Tree};
    let mut bytes = [0u8; 0x90];
    bytes[15] = 3;
    let tree = Tree {
        flags: 1,
        commands: vec![],
        nodes: vec![Node {
            offset: 0,
            data: &bytes,
            name: Some(b"RailCam02"),
        }],
    };
    let mut store = CameraStore::new(12, 2, camera())?;
    let id = store.insert(camera())?;
    let handlers = [Some(id)];
    assert_eq!(
        store.select_from_scene(Some((&tree, &handlers)), 1, 2, controls())?,
        id
    );
    let local = TransformChannels {
        rotation: [0., 0., 0., 1.],
        position: [10., 20., 30.],
        scale: [1.; 3],
    };
    store.set_local(id, local)?;
    let matrices = store.rebuild_detached(
        id,
        0,
        lycoris_assets::transform::ScaleFlagMode::ForceInherit,
        Some([10., 20., 100.]),
    )?;
    assert_eq!(
        [
            matrices.world[0][3],
            matrices.world[1][3],
            matrices.world[2][3]
        ],
        [11., 22., 33.]
    );
    assert!(store.prepare_active()?.is_some());
    assert!(
        store
            .rebuild_detached(
                id,
                0,
                lycoris_assets::transform::ScaleFlagMode::ForceInherit,
                Some([f32::NAN, 0., 0.])
            )
            .is_err()
    );
    assert!(store.prepare_active().is_err());
    store.retire(id)?;
    assert!(
        store
            .select_from_scene(Some((&tree, &handlers)), 1, 2, controls())
            .is_err()
    );
    assert_eq!(store.active(), None);
    assert_eq!(
        store.select_from_scene(Some((&tree, &handlers)), 1, 99, controls())?,
        store.fallback()
    );
    assert_eq!(
        store.select_from_scene(None, 1, 2, controls())?,
        store.fallback()
    );
    Ok(())
}

#[test]
fn switches_invalidate_pose_preserve_new_pivot_and_retire_active_identity() -> std::io::Result<()> {
    let mut store = CameraStore::new(10, 3, camera())?;
    let fallback = store.fallback();
    let selected = store.insert(camera())?;
    assert!(store.prepare_active()?.is_some());
    assert!(store.prepare_active_frustum()?.is_some());
    store.select(Some(selected), controls())?;
    assert_eq!(store.get(fallback)?.pivot.position, [0.; 3]);
    assert_eq!(store.get(selected)?.pivot.position, [1., 2., 3.]);
    assert_eq!(store.get(selected)?.pivot.scale, [2., 3., 4.]);
    assert_eq!(store.get(selected)?.aperture, 44.);
    assert_eq!(store.get(selected)?.target_roll, 0.);
    assert_eq!(store.get(selected)?.focus_distance, 500.);
    assert!(store.prepare_active().is_err());
    assert!(matches!(store.prepare_active_frustum(), Err(error)
        if error.kind() == std::io::ErrorKind::WouldBlock));
    store.set_evaluated_world(selected, world())?;
    assert!(store.prepare_active()?.is_some());
    assert!(store.prepare_active_frustum()?.is_some());
    store.select(Some(selected), controls())?;
    assert_eq!(store.get(selected)?.pivot.position, [0.; 3]);
    store.retire(selected)?;
    assert_eq!(store.active(), None);
    assert!(store.prepare_active()?.is_none());
    assert!(store.prepare_active_frustum()?.is_none());
    assert!(store.select(Some(selected), controls()).is_err());
    assert_eq!(store.active(), None);
    assert_eq!(store.select(None, controls())?, fallback);
    let other = CameraStore::new(11, 1, camera())?;
    assert!(other.get(fallback).is_err());
    assert!(store.retire(fallback).is_err());
    let replacement = store.insert(camera())?;
    assert_ne!(replacement, selected);
    assert!(store.insert(camera()).is_err());
    Ok(())
}
