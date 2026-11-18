use lycoris_formats::{
    chain::Segment,
    ssf::{Node, Tree},
};

#[test]
fn cone_sphere_culling_includes_contact_and_rejects_behind_apex() -> std::io::Result<()> {
    use lycoris_assets::lights::CullingCone;
    // A 3-4-5 cone: at y=4 its side lies at x=3. These cases
    // derive from Euclidean distances to that ray, not from the ported formula.
    let cone = CullingCone {
        position: [0.; 3],
        direction: [0., 1., 0.],
        cosine: 0.8,
        sine: 0.6,
    };
    assert!(cone.intersects_sphere([0., 10., 0.], 0.)?);
    assert!(!cone.intersects_sphere([0., -10., 0.], 0.)?);
    assert!(cone.intersects_sphere([3., 4., 0.], 0.)?);
    assert!(!cone.intersects_sphere([5., 4., 0.], 1.)?);
    assert!(cone.intersects_sphere([5., 4., 0.], 2.)?);
    assert!(cone.intersects_sphere([0., -2., 0.], 2.)?);
    assert!(!cone.intersects_sphere([0., -2., 0.], 1.99)?);
    let translated = CullingCone {
        position: [20., -10., 30.],
        ..cone
    };
    assert_eq!(
        translated.intersects_sphere([25., -6., 30.], 2.)?,
        cone.intersects_sphere([5., 4., 0.], 2.)?
    );
    // Zero-angle cone is a ray: lateral contact at positive axial distance.
    let ray = CullingCone {
        cosine: 1.,
        sine: 0.,
        ..cone
    };
    assert!(ray.intersects_sphere([3., 4., 0.], 3.)?);
    assert!(!ray.intersects_sphere([3., 4., 0.], 2.99)?);
    Ok(())
}

#[test]
fn object_preparation_connects_geometry_rates_weights_and_lazy_traversal() -> std::io::Result<()> {
    use lycoris_assets::lights::*;
    let light = PreparedLight {
        base: BaseParameters {
            position: [0., 0., 0., 1.],
            direction: [0., 1., 0., 1.],
        },
        eligibility: ManagerEligibility {
            active: true,
            group_mask: 1,
            additional_only: false,
            additional_enabled: false,
        },
        kind: 0,
        guaranteed: true,
        intensity: 2.,
        culling_angle_degrees: 0.,
        cone: SpotCoefficients {
            outer_cosine_squared: 0.25,
            inverse_cosine_square_span: 2.,
        },
        spot_cutoff: 0.,
        attenuation: DistanceAttenuation {
            start: 4.,
            cutoff: 0.,
            kind: 1,
            enabled: true,
            cull: false,
        },
        shadow_weight_scale: 50.,
        casts_shadow: true,
        require_above: false,
    };
    let directional = prepare_object(&[light], 1, [0., 4., 0.], false, 5)?;
    assert_eq!(directional[0].rate, 1.);
    assert_eq!(directional[0].shadow_weight, 50.);
    let omni = PreparedLight { kind: 1, ..light };
    let positional = prepare_object(&[omni], 1, [0., 2., 2.], false, 5)?;
    assert!((positional[0].rate - 8. / 12f32.sqrt()).abs() < 1e-6);
    let spot = PreparedLight {
        kind: 2,
        attenuation: DistanceAttenuation {
            enabled: false,
            ..light.attenuation
        },
        ..light
    };
    assert!(prepare_object(&[spot], 1, [0., -1., 0.], false, 5)?.is_empty());
    let cone = prepare_object(&[spot], 1, [1., 1., 0.], false, 5)?;
    assert!((cone[0].rate - 1.).abs() < 1e-6);
    let invalid = PreparedLight { kind: 255, ..light };
    assert!(prepare_object(&[invalid], 2, [0.; 3], false, 5)?.is_empty());
    assert!(prepare_object(&[invalid], 1, [0.; 3], false, 5).is_err());
    let guaranteed = PreparedLight {
        attenuation: DistanceAttenuation {
            enabled: false,
            ..light.attenuation
        },
        ..light
    };
    let rows = prepare_object(
        &[guaranteed, guaranteed, guaranteed, guaranteed, invalid],
        1,
        [f32::NAN; 3],
        false,
        5,
    )?;
    assert_eq!(
        rows.iter().map(|row| row.index).collect::<Vec<_>>(),
        [0, 1, 2, 3]
    );
    assert!(prepare_object(&[light], 1, [0.; 3], false, 0).is_err());
    Ok(())
}

#[test]
fn manager_rows_preserve_count_order_absolute_ranking_and_early_stop() -> std::io::Result<()> {
    use lycoris_assets::lights::{ObjectLightRate, RowCandidate, select_rows};
    let row = |score, guaranteed| {
        Some(RowCandidate {
            guaranteed,
            ranking_cutoff: 0.,
            rate: ObjectLightRate {
                rate: score,
                ranking: Some(score),
            },
        })
    };
    let entries = [
        row(0.1, false),
        row(0.8, false),
        row(0.2, true),
        row(0.3, false),
    ];
    assert_eq!(select_rows(&entries, false, 10)?, [0, 1, 2, 3]);
    assert_eq!(select_rows(&entries, true, 10)?, [2, 1, 3]);
    let entries = [
        row(-0.8, false),
        row(0.8, false),
        row(0.1, true),
        row(0.5, false),
        None,
    ];
    assert_eq!(select_rows(&entries, false, 10)?, [2, 0, 1, 3]);
    // Filtered entries still trigger ranking; zero scores never enter zero slots.
    let entries = [row(0., false), row(0.2, false), None, None, None];
    assert_eq!(select_rows(&entries, false, 10)?, [1]);
    let entries = [
        row(1., false),
        row(1., false),
        row(1., false),
        row(1., false),
        row(9., true),
    ];
    assert_eq!(select_rows(&entries, false, 10)?, [0, 1, 2, 3]);
    assert!(select_rows(&entries, false, 4).is_err());
    let cutoff_row = Some(RowCandidate {
        guaranteed: false,
        ranking_cutoff: 0.5,
        rate: ObjectLightRate {
            rate: 0.5,
            ranking: Some(-0.5),
        },
    });
    assert_eq!(
        select_rows(&[cutoff_row, None, None, None, None], false, 5)?,
        [0]
    );
    Ok(())
}

#[test]
fn static_dependencies_handle_forward_targets_children_and_cycles() -> std::io::Result<()> {
    use lycoris_assets::{
        lights::evaluate_tree,
        transform::{NodeMatrices, ScaleFlagMode},
    };
    fn node(kind: u8, parent: u32, position: [f32; 3]) -> [u8; 0x90] {
        let mut data = [0u8; 0x90];
        data[4..8].copy_from_slice(&parent.to_le_bytes());
        data[15] = kind;
        for offset in [0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
            data[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
        }
        for (i, value) in position.into_iter().enumerate() {
            data[0x34 + i * 4..0x38 + i * 4].copy_from_slice(&value.to_le_bytes());
        }
        data
    }
    let mut root = node(0, 0, [0.; 3]);
    root[14] = 3;
    let light = node(2, 0, [0.; 3]);
    let target = node(6, 0, [5., 0., 0.]);
    let child = node(6, 1, [0., 2., 0.]);
    let mut record = [0u8; 0x60];
    record[20..24].copy_from_slice(&2u32.to_le_bytes());
    let segments = [Segment {
        magic: *b"TGIL",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &record,
    }];
    let identity = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let runtime = NodeMatrices {
        base: identity,
        world: identity,
    };
    let make_tree = |target| Tree {
        flags: 0,
        commands: vec![],
        nodes: [&root, &light, target, &child]
            .into_iter()
            .map(|data| Node {
                offset: 0,
                data,
                name: None,
            })
            .collect(),
    };
    let tree = make_tree(&target);
    let evaluated = evaluate_tree(&tree, &segments, runtime, ScaleFlagMode::ForceInherit, 4)?;
    let aimed = evaluated[1]
        .ok_or_else(|| std::io::Error::other("missing evaluated light"))?
        .world;
    assert!((aimed[0][1] - 1.).abs() < 1e-5);
    let moved_child = evaluated[3]
        .ok_or_else(|| std::io::Error::other("missing evaluated child"))?
        .world;
    assert!((moved_child[0][3] - 2.).abs() < 1e-5);
    assert!(moved_child[1][3].abs() < 1e-5);
    assert!(evaluate_tree(&tree, &segments, runtime, ScaleFlagMode::ForceInherit, 3).is_err());
    let cyclic_target = node(6, 1, [5., 0., 0.]);
    let error = evaluate_tree(
        &make_tree(&cyclic_target),
        &segments,
        runtime,
        ScaleFlagMode::ForceInherit,
        4,
    )
    .err()
    .ok_or_else(|| std::io::Error::other("expected dependency error"))?;
    assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("cyclic light dependency"));
    // Type 5 creates an identity hierarchy object; its authored translation
    // fields are not applied. It remains a valid light dependency.
    let landscape = node(5, 0, [5., 0., 0.]);
    let evaluated = evaluate_tree(
        &make_tree(&landscape),
        &segments,
        runtime,
        ScaleFlagMode::ForceInherit,
        4,
    )?;
    assert_eq!(evaluated[2].map(|node| node.world), Some(identity));
    // Building a light node never applies a scale or writes the pivot scale, so
    // an authored light scale must not reach its +Y basis.
    let mut scaled = node(2, 0, [0.; 3]);
    for offset in [0x44, 0x48, 0x4c, 0x74, 0x78, 0x7c] {
        scaled[offset..offset + 4].copy_from_slice(&1.152f32.to_le_bytes());
    }
    let scaled_tree = Tree {
        flags: 0,
        commands: vec![],
        nodes: [&root, &scaled, &target, &child]
            .into_iter()
            .map(|data| Node {
                offset: 0,
                data,
                name: None,
            })
            .collect(),
    };
    let evaluated = evaluate_tree(
        &scaled_tree,
        &segments,
        runtime,
        ScaleFlagMode::ForceInherit,
        4,
    )?;
    let unscaled = evaluated[1]
        .ok_or_else(|| std::io::Error::other("missing evaluated scaled light"))?
        .world;
    assert_eq!(unscaled, aimed);
    // A lens flare and a hemisphere node sit under their parent.
    for kind in [0x16, 0x21] {
        let placed = node(kind, 2, [0., 2., 0.]);
        let tree = Tree {
            flags: 0,
            commands: vec![],
            nodes: [&root, &light, &target, &placed]
                .into_iter()
                .map(|data| Node {
                    offset: 0,
                    data,
                    name: None,
                })
                .collect(),
        };
        let evaluated = evaluate_tree(&tree, &segments, runtime, ScaleFlagMode::ForceInherit, 4)?;
        let world = evaluated[3]
            .ok_or_else(|| std::io::Error::other(format!("node type {kind:#x} unresolved")))?
            .world;
        assert!((world[0][3] - 5.).abs() < 1e-5, "type {kind:#x}");
        assert!((world[1][3] - 2.).abs() < 1e-5, "type {kind:#x}");
    }
    Ok(())
}
