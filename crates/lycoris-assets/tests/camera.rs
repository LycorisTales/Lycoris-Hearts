use lycoris_assets::camera::CameraProjectionState;

#[test]
fn hierarchy_evaluates_forward_camera_target_and_keeps_child_base() -> std::io::Result<()> {
    use lycoris_formats::{
        chain::Segment,
        ssf::{Node, Tree},
    };
    let mut nodes = [[0u8; 0x90]; 4];
    for node in &mut nodes {
        node[15] = 9;
        for offset in [0x20, 0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
            node[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
        }
    }
    nodes[0][14] = 3;
    nodes[1][15] = 3;
    nodes[1][8..12].copy_from_slice(&123u32.to_le_bytes());
    nodes[1][0x34..0x38].copy_from_slice(&10f32.to_le_bytes());
    nodes[2][0x34..0x38].copy_from_slice(&10f32.to_le_bytes());
    nodes[2][0x3c..0x40].copy_from_slice(&10f32.to_le_bytes());
    nodes[3][4..8].copy_from_slice(&1i32.to_le_bytes());
    nodes[3][0x38..0x3c].copy_from_slice(&1f32.to_le_bytes());
    let tree = Tree {
        flags: 0,
        commands: vec![],
        nodes: nodes
            .iter()
            .map(|data| Node {
                offset: 0,
                data,
                name: None,
            })
            .collect(),
    };
    let identity = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let evaluate = |target: u32| {
        let mut bytes = [0u8; 40];
        bytes[20..24].copy_from_slice(&target.to_le_bytes());
        let segments = [Segment {
            magic: *b"TEST",
            offset: 123,
            previous_size: 0,
            next_delta: 0,
            data: &bytes,
        }];
        lycoris_assets::lights::evaluate_tree(
            &tree,
            &segments,
            lycoris_assets::transform::NodeMatrices {
                base: identity,
                world: identity,
            },
            lycoris_assets::transform::ScaleFlagMode::ForceInherit,
            4,
        )
    };
    let matrices = evaluate(2)?;
    let camera = matrices[1].ok_or_else(|| std::io::Error::other("camera missing"))?;
    let child = matrices[3].ok_or_else(|| std::io::Error::other("child missing"))?;
    assert_ne!(camera.base, camera.world);
    assert_eq!(camera.world[0][3], 10.);
    for axis in 0..3 {
        assert!(
            (child.world[axis][3] - (camera.base[axis][3] + camera.base[axis][1])).abs() < 1e-6
        );
    }
    assert!(evaluate(3).is_err()); // Target is a child of this camera.
    assert!(evaluate(0)?[1].is_some()); // Untargeted camera still loads its rotation.
    Ok(())
}

#[test]
fn constructed_frustum_planes_transform_points_and_classify_spheres() -> std::io::Result<()> {
    use lycoris_assets::camera::{FrustumPlanes, SphereFrustumClass::*};
    let world = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let planes = FrustumPlanes::from_camera_fields(
        &world,
        [0., 0., 1., 1.],
        [200., 200., 100., 1.],
        100.,
        1.,
    )?;
    assert_eq!(planes.points[0], [-100., -100., 100.]);
    assert_eq!(planes.points[4], [-100., -100., 1.]);
    assert_eq!(planes.points[5], [0., 0., 100.]);
    assert_eq!(planes.points[6], [-2040., -2040., 100.]);
    assert_eq!(planes.normals[4], [0., 0., 1.]);
    assert_eq!(planes.normals[5][2], -1.);
    for n in planes.normals {
        assert!(((n[0] * n[0] + n[1] * n[1]) + n[2] * n[2] - 1.).abs() < 1e-6);
    }
    assert_eq!(planes.classify_sphere([0., 0., 10.], 1.)?, Inside);
    assert_eq!(planes.classify_sphere([30., 0., 10.], 1.)?, Outside);
    assert_eq!(planes.classify_sphere([0., 0., 0.5], 1.)?, NeedsClipping);
    assert_eq!(planes.classify_sphere([0., 0., 102.], 1.)?, Outside);
    let rotated = [
        [0., 0., 1., 10.],
        [0., 1., 0., 20.],
        [-1., 0., 0., 30.],
        [0., 0., 0., 1.],
    ];
    let moved = FrustumPlanes::from_camera_fields(
        &rotated,
        [0., 0., 1., 1.],
        [200., 200., 100., 1.],
        100.,
        1.,
    )?;
    assert_eq!(moved.points[0], [110., -80., 130.]);
    assert_eq!(moved.classify_sphere([20., 20., 30.], 1.)?, Inside);
    assert!(FrustumPlanes::from_camera_fields(&world, [0.; 4], [0.; 4], 100., 1.).is_err());
    assert!(FrustumPlanes::from_camera_fields(&world, [0.; 4], [200.; 4], 100., 0.).is_err());
    Ok(())
}

#[test]
fn object_frustum_gates_skip_bounds_and_resolve_facing_lazily() -> std::io::Result<()> {
    use lycoris_assets::camera::{ObjectFrustumPreparation::*, prepare_object_frustum};
    let world = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let mut projection = CameraProjectionState::background_defaults(640, 448);
    projection.viewport_290[2] = 1.;
    let camera = projection.prepare_frustum(&world)?;
    for flag in [1, 8, 0x40, 0x449] {
        assert!(matches!(
            prepare_object_frustum(
                flag,
                None,
                0.,
                |_| panic!("skipped facing"),
                || panic!("skipped bounds")
            )?,
            Skipped
        ));
    }
    assert!(matches!(
        prepare_object_frustum(
            0x402,
            None,
            0.,
            |_| panic!("special facing"),
            || panic!("special bounds")
        )?,
        Special
    ));
    assert!(matches!(
        prepare_object_frustum(
            2,
            None,
            0.,
            |_| panic!("missing camera facing"),
            || panic!("missing camera bounds")
        )?,
        Rejected
    ));
    let mut object = world;
    object[2][3] = 10.;
    assert!(matches!(
        prepare_object_frustum(
            2,
            Some(&camera),
            0.,
            |linked| {
                assert!(!linked);
                Ok(object)
            },
            || panic!("facing rejected bounds")
        )?,
        Rejected
    ));
    object[2][2] = -1.;
    let result = prepare_object_frustum(
        0x4802,
        Some(&camera),
        2.,
        |linked| {
            assert!(linked);
            Ok(object)
        },
        || Ok(([0., 0., 10.], 1.)),
    )?;
    assert!(matches!(
        result,
        Sphere {
            fade: Some(0.5),
            ..
        }
    ));
    //800 alone never activates facing/fade; previous rejection10 permits retest.
    let result = prepare_object_frustum(
        0x810,
        Some(&camera),
        f32::NAN,
        |_| panic!("unrequested facing"),
        || Ok(([0., 0., 10.], 1.)),
    )?;
    assert!(matches!(result, Sphere { fade: None, .. }));
    Ok(())
}
