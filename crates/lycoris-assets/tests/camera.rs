use lycoris_assets::camera::CameraProjectionState;

#[test]
fn camera_search_keeps_first_null_match_and_name_gates() -> std::io::Result<()> {
    use lycoris_assets::camera::search_camera;
    use lycoris_formats::ssf::{Node, Tree};
    let mut camera = [0u8; 0x90];
    camera[15] = 3;
    let mut tree = Tree {
        flags: 1,
        commands: vec![],
        nodes: vec![
            Node {
                offset: 0,
                data: &camera,
                name: Some(b"RailCam02\0suffix"),
            },
            Node {
                offset: 0,
                data: &camera,
                name: Some(b"RailCam02"),
            },
        ],
    };
    assert_eq!(
        search_camera(&tree, &[None, Some(22)], Some(b"RailCam02"))?,
        None
    );
    assert_eq!(
        search_camera(&tree, &[Some(11), Some(22)], Some(b"RailCam02"))?,
        Some(11)
    );
    assert_eq!(
        search_camera(&tree, &[Some(11), Some(22)], Some(b"railCam02"))?,
        None
    );
    assert!(search_camera(&tree, &[Some(11)], None).is_err());
    tree.flags = 0;
    assert_eq!(
        search_camera(&tree, &[Some(11), Some(22)], Some(b"RailCam02"))?,
        None
    );
    assert_eq!(
        search_camera(&tree, &[Some(11), Some(22)], Some(b""))?,
        Some(11)
    );
    Ok(())
}

#[test]
fn background_basis_uses_integer_half_dimensions_before_conversion() {
    let state = CameraProjectionState::background_defaults(641, 449);
    assert_eq!(state.viewport_290, [1728., 1824., 100., 1.]);
    assert_eq!(state.viewport_2a0[..2], [2368., 2272.]);
    assert_eq!(state.viewport_2a0[2].to_bits(), 0x4b7fe3d0);
    assert_eq!(state.angle_260.to_bits(), 0x3f32b8c2);
    assert_eq!(
        [state.scale_254, state.scale_258, state.field_274],
        [1., 1., 0.5]
    );
    assert_eq!(state.flag_3dd, 1);

    let nearest = (f32::from_bits(0x3faa_aaab) * (f32::from_bits(0x3f89_2492) * 449.)) / 641.;
    assert!(
        state.ratio_27c.to_bits().abs_diff(nearest.to_bits()) <= 1,
        "641x449 aspect {:#010x} against round-to-nearest {:#010x}",
        state.ratio_27c.to_bits(),
        nearest.to_bits()
    );
    assert!(state.ratio_27c <= nearest, "the R5900 truncates");
    assert_ne!(
        state.ratio_27c.to_bits(),
        CameraProjectionState::background_defaults(640, 448)
            .ratio_27c
            .to_bits()
    );
    let negative = CameraProjectionState::background_defaults(-3, -5);
    assert_eq!(negative.viewport_290[..2], [2049., 2050.]);
    assert_eq!(negative.viewport_2a0[..2], [2047., 2046.]);
}

#[test]
fn background_camera_request_uses_masked_kind_and_engine_name_bytes() {
    use lycoris_assets::camera::requested_camera_name;
    assert_eq!(requested_camera_name(0, 0), None);
    assert_eq!(requested_camera_name(0, 1), Some(*b"AnimCam01"));
    assert_eq!(requested_camera_name(1, 2), Some(*b"RailCam02"));
    assert_eq!(requested_camera_name(2, 99), Some(*b"BttlCam99"));
    assert_eq!(requested_camera_name(7, 123), Some(*b"MirrCam<3"));
}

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
fn loaded_rotation_remaps_axes_and_matrix_conversion_covers_each_branch() -> std::io::Result<()> {
    use lycoris_assets::transform::{quaternion_from_rows, quaternion_translation_rows};
    for q in [
        [0., 0., 0., 1.],
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
    ] {
        let matrix = quaternion_translation_rows(q, [0.; 3]);
        assert_eq!(quaternion_from_rows(&matrix)?, q);
        let loaded = lycoris_assets::camera::loaded_rotation(q)?;
        let actual = quaternion_translation_rows(loaded, [0.; 3]);
        for row in 0..3 {
            let expected = [matrix[row][0], -matrix[row][2], matrix[row][1]];
            for col in 0..3 {
                assert!((actual[row][col] - expected[col]).abs() < 0.000001);
            }
        }
    }
    assert!(lycoris_assets::camera::loaded_rotation([f32::NAN, 0., 0., 1.]).is_err());
    Ok(())
}

#[test]
fn target_overwrites_world_without_rebuilding_base_or_moving_origin() -> std::io::Result<()> {
    let original = [
        [2., 0., 0., 10.],
        [0., 3., 0., 20.],
        [0., 0., 4., 30.],
        [0., 0., 0., 1.],
    ];
    let mut matrices = lycoris_assets::transform::NodeMatrices {
        base: original,
        world: original,
    };
    lycoris_assets::camera::apply_target_world(&mut matrices, [10., 20., 40.], 0.)?;
    assert_eq!(matrices.base, original);
    assert_eq!(
        [
            matrices.world[0][3],
            matrices.world[1][3],
            matrices.world[2][3]
        ],
        [10., 20., 30.]
    );
    assert_eq!(matrices.world[2][2].abs(), 1.);
    let first = matrices.world;
    lycoris_assets::camera::apply_target_world(&mut matrices, [10., 20., 40.], 0.7)?;
    assert_ne!(matrices.world[0][0], first[0][0]);
    let before = matrices.world;
    assert!(
        lycoris_assets::camera::apply_target_world(&mut matrices, [10., 20., 30.], 0.).is_err()
    );
    assert_eq!(matrices.world, before);
    Ok(())
}

#[test]
fn camera_binding_uses_dispatch_class_and_exact_segment_reference() -> std::io::Result<()> {
    use lycoris_formats::{
        chain::Segment,
        ssf::{Node, Tree},
    };
    let mut node = [0u8; 0x90];
    node[14] = 2;
    node[15] = 3;
    node[8..12].copy_from_slice(&123u32.to_le_bytes());
    node[0x24..0x28].copy_from_slice(&0.7f32.to_le_bytes());
    let mut other = node;
    other[14] = 1; // Same type in another category is not a camera.
    let tree = Tree {
        flags: 0,
        commands: vec![],
        nodes: vec![
            Node {
                offset: 0,
                data: &node,
                name: None,
            },
            Node {
                offset: 0,
                data: &other,
                name: None,
            },
        ],
    };
    let mut bytes = [0u8; 40];
    bytes[20..24].copy_from_slice(&1u32.to_le_bytes());
    let segments = [Segment {
        magic: *b"TEST",
        offset: 123,
        previous_size: 0,
        next_delta: 0,
        data: &bytes,
    }];
    let bound = lycoris_assets::camera::bind(&tree, &segments, 1)?;
    assert_eq!(bound.len(), 1);
    assert_eq!(bound[0].node_index, 0);
    assert_eq!(bound[0].segment_index, 0);
    assert_eq!(bound[0].target_node, Some(1));
    assert_eq!(bound[0].target_roll, Some(0.7));
    assert!(lycoris_assets::camera::bind(&tree, &segments, 0).is_err());
    assert!(lycoris_assets::camera::bind(&tree, &[], 1).is_err());
    Ok(())
}

#[test]
fn loaded_basis_retains_span_and_conditionally_overwrites_offset_lanes() -> std::io::Result<()> {
    let basis = CameraProjectionState {
        fog: lycoris_assets::camera::CameraFogCullingFields {
            enabled_544: 1,
            rate_554: 0.25,
            field_558: 100.,
            field_55c: 20.,
            maximum_560: 255.,
        },
        ratio_27c: 1.25,
        viewport_290: [100., 11., 12., 13.],
        viewport_2a0: [1060., 21., 22., 23.],
        scale_254: 2.,
        scale_258: 0.5,
        angle_260: 0.3,
        field_274: 3.,
        flag_3dd: 7,
    };
    let mut record = lycoris_formats::camera::CameraRecord {
        angle_260: std::f32::consts::FRAC_PI_2,
        target_node: 0,
        offset_298: 800.,
        offset_2a8: 900.,
        field_274: 4.,
        use_offsets: 0,
    };
    let inherited = CameraProjectionState::from_loaded_basis(&basis, &record);
    assert_eq!(inherited.viewport_290, basis.viewport_290);
    assert_eq!(inherited.viewport_2a0, basis.viewport_2a0);
    assert_eq!(inherited.flag_3dd, 7);
    assert_eq!(inherited.field_274, 4.);
    record.use_offsets = 9;
    let loaded = CameraProjectionState::from_loaded_basis(&basis, &record);
    assert_eq!(loaded.viewport_290, [100., 11., 800., 13.]);
    assert_eq!(loaded.viewport_2a0, [1060., 21., 900., 23.]);
    assert_eq!(loaded.flag_3dd, 0);
    let world = [
        [1., 0., 0., 10.],
        [0., 1., 0., 20.],
        [0., 0., 1., 30.],
        [0., 0., 0., 1.],
    ];
    for state in [inherited, loaded] {
        assert_eq!(state.fog, basis.fog);
        assert_eq!(state.ratio_27c, 1.25);
        let prepared = state.shadow_camera(&world)?;
        assert!((prepared.scale_278 - 480.).abs() < 0.001);
        assert_eq!(prepared.culling_transform[2], [0., 0., 1., -30.]);
        let planes = state.frustum_planes(&world)?;
        assert_eq!(planes.points[0][..2], [-470., 16.]);
        assert_eq!(planes.points[4][2], state.viewport_290[2] + 30.);
    }
    assert_eq!(basis.viewport_290[2], 12.);
    Ok(())
}
#[test]
fn frustum_sphere_classification_preserves_rejection_and_clipping_gates() -> std::io::Result<()> {
    use lycoris_assets::camera::{SphereFrustumClass::*, classify_sphere_distances as classify};
    assert_eq!(
        classify([-2., 5., 5., 5., 5., 5.], 1., || panic!("outside"))?,
        Outside
    );
    assert_eq!(
        classify([5., 5., 5., 5., 0.5, 5.], 1., || panic!("near/far"))?,
        NeedsClipping
    );
    assert_eq!(
        classify([5.; 6], 1., || Ok([0.5, 5., 5., 5.]))?,
        NeedsClipping
    );
    assert_eq!(classify([5.; 6], 1., || Ok([5.; 4]))?, Inside);
    // Exact contact is admitted; later inner-plane checks are independent.
    assert_eq!(
        classify([-1., 5., 5., 5., 5., 5.], 1., || Ok([1.; 4]))?,
        Inside
    );
    assert_eq!(
        classify([5., 5., 5., 5., -0., 5.], 0., || panic!(
            "negative zero sign"
        ))?,
        NeedsClipping
    );
    assert_eq!(
        classify([-0.; 6], -0., || panic!("sticky negative zero"))?,
        Outside
    );
    assert!(classify([f32::MAX; 6], f32::MAX, || Ok([1.; 4])).is_err());
    assert!(classify([5.; 6], 1., || Ok([f32::NAN; 4])).is_err());
    assert!(classify([5.; 6], -1., || Ok([5.; 4])).is_err());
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
fn prepared_frustum_keeps_projection_and_depth_for_rejected_spheres() -> std::io::Result<()> {
    use lycoris_assets::camera::SphereFrustumClass::*;
    let mut state = CameraProjectionState::background_defaults(200, 200);
    state.angle_260 = std::f32::consts::FRAC_PI_2;
    state.ratio_27c = 1.;
    state.viewport_290[2] = 1.;
    state.viewport_2a0[2] = 100.;
    let world = [
        [0., 0., 1., 10.],
        [0., 1., 0., 20.],
        [-1., 0., 0., 30.],
        [0., 0., 0., 1.],
    ];
    let camera = state.prepare_frustum(&world)?;
    // Camera-space center [2,3,10], radius is independent of homogeneous W.
    let sphere = camera.prepare_sphere([20., 23., 28.], 2.)?;
    assert_eq!(sphere.class, Inside);
    assert!((sphere.projected_center[0] - 20.).abs() < 0.001);
    assert!((sphere.projected_center[1] - 30.).abs() < 0.001);
    assert_eq!(sphere.projected_center[2..], [10., 2.]);
    assert_eq!([sphere.near_depth, sphere.far_depth], [8., 12.]);
    let outside = camera.prepare_sphere([20., 23., -70.], 2.)?;
    assert_eq!(outside.class, Outside);
    assert!((outside.projected_center[0] - 1000.).abs() < 0.01);
    assert_eq!([outside.near_depth, outside.far_depth], [8., 12.]);
    let clipping = camera.prepare_sphere([11., 20., 30.], 2.)?;
    assert_eq!(clipping.class, NeedsClipping);
    assert_eq!([clipping.near_depth, clipping.far_depth], [-1., 3.]);
    let behind = camera.prepare_sphere([0., 23., 28.], 2.)?;
    assert_eq!(behind.class, Outside);
    assert!((behind.projected_center[0] + 20.).abs() < 0.001);
    assert_eq!([behind.near_depth, behind.far_depth], [-12., -8.]);
    assert!(camera.prepare_sphere([10., 20., 30.], 1.).is_err());
    assert!(camera.prepare_sphere([f32::NAN, 0., 0.], 1.).is_err());
    assert!(camera.prepare_sphere([20., 23., 28.], -1.).is_err());
    Ok(())
}

#[test]
fn facing_uses_unscaled_camera_direction_and_conditional_fade() -> std::io::Result<()> {
    use lycoris_assets::camera::{FacingGate::*, facing_coefficient, facing_gate};
    let inverse = [
        [1., 0., 0., -10.],
        [0., 1., 0., -20.],
        [0., 0., 1., -30.],
        [0., 0., 0., 1.],
    ];
    let mut object = [
        [1., 0., 0., 10.],
        [0., 1., 0., 20.],
        [0., 0., 4., 40.],
        [0., 0., 0., 1.],
    ];
    assert_eq!(facing_coefficient(&inverse, &object)?, 1.);
    assert_eq!(facing_gate(1., true, f32::NAN)?, Rejected);
    object[2][2] = -4.;
    assert_eq!(facing_coefficient(&inverse, &object)?, -1.);
    assert_eq!(facing_gate(-1., false, f32::NAN)?, Continue { fade: None });
    assert_eq!(facing_gate(-0.25, true, 0.5)?, Continue { fade: Some(0.5) });
    assert_eq!(facing_gate(-0.5, true, 0.5)?, Continue { fade: Some(1.) });
    assert_eq!(facing_gate(-1., true, 0.5)?, Continue { fade: Some(1.) });
    assert_eq!(facing_gate(0., true, 0.5)?, Continue { fade: Some(-0.) });
    object[0][2] = 4.;
    object[2][2] = 0.;
    assert_eq!(facing_coefficient(&inverse, &object)?, 0.);
    object[2][3] = 30.;
    assert!(facing_coefficient(&inverse, &object).is_err());
    assert!(facing_gate(f32::NAN, false, 1.).is_err());
    assert!(facing_gate(-0.5, true, 0.).is_err());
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

#[test]
fn fog_threshold_uses_main_camera_and_updates_only_accepted_spheres() -> std::io::Result<()> {
    use lycoris_assets::camera::{
        PreparedFogCulling, PreparedFrustumSphere, SphereFrustumClass::*,
    };
    let mut sphere = PreparedFrustumSphere {
        class: Inside,
        projected_center: [0., 0., 49., 1.],
        near_depth: 48.,
        far_depth: 50.,
    };
    let fog = PreparedFogCulling::from_camera_fields(1, 0.5, 80., 20., 255.)?;
    assert_eq!(fog.sphere_update(&sphere)?, Some(true));
    sphere.far_depth = 49.;
    assert_eq!(fog.sphere_update(&sphere)?, Some(false));
    sphere.class = NeedsClipping;
    sphere.far_depth = 51.;
    assert_eq!(fog.sphere_update(&sphere)?, Some(true));
    let disabled =
        PreparedFogCulling::from_camera_fields(0, f32::NAN, f32::NAN, f32::NAN, f32::NAN)?;
    assert_eq!(disabled.sphere_update(&sphere)?, Some(false));
    let sentinel = PreparedFogCulling::from_camera_fields(2, 0.5, 80., 20., 254.)?;
    sphere.far_depth = -100.;
    assert_eq!(sentinel.sphere_update(&sphere)?, Some(true));
    sphere.class = Outside;
    sphere.far_depth = f32::NAN;
    assert_eq!(fog.sphere_update(&sphere)?, None);
    sphere.class = Inside;
    assert!(fog.sphere_update(&sphere).is_err());
    assert!(
        PreparedFogCulling::from_camera_fields(1, f32::MAX, f32::MAX, -f32::MAX, 255.).is_err()
    );
    Ok(())
}
