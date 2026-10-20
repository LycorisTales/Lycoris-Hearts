#[test]
fn owned_culling_angle_is_independent_of_loaded_attenuation() -> std::io::Result<()> {
    use lycoris_assets::lights::*;
    let mut record = lycoris_formats::tgil::parse(&[0u8; 80])?;
    record.kind = 6;
    record.intensity = 1.;
    record.group_mask = 1;
    record.inner_angle = 90.;
    record.outer_angle = 12.;
    record.authored_cone_coefficients = [0.123, 9.];
    let mut light = PreparedLight::from_loaded_record(
        &record,
        BaseParameters {
            position: [10., 20., 30., 1.],
            direction: [0., 1., 0., 1.],
        },
    )?;
    let object = ConeCullingObject {
        flags_6c: 0,
        type_6e: 0x100,
        light_mask: 1,
        center: [15., 25., 30.],
        radius: 0.,
    };
    assert_eq!(light.culling_angle_degrees, 90.);
    let wide = prepare_owned_cone_masks(true, &[light], &[object], 1)?;
    assert_eq!(wide.objects, [0x101]);
    light.culling_angle_degrees = 0.;
    let narrow = prepare_owned_cone_masks(true, &[light], &[object], 1)?;
    assert_eq!(narrow.objects, [1]);
    assert_eq!(light.cone.outer_cosine_squared, 0.123);
    assert_eq!(light.cone.inverse_cosine_square_span, 9.);
    light.culling_angle_degrees = f32::NAN;
    light.eligibility.active = false;
    assert!(prepare_owned_cone_masks(true, &[light], &[object], 1).is_ok());
    light.eligibility.active = true;
    assert!(prepare_owned_cone_masks(true, &[light], &[object], 1).is_err());
    Ok(())
}

#[test]
fn cone_mask_traversal_preserves_gates_order_and_repeated_updates() -> std::io::Result<()> {
    use lycoris_assets::lights::*;
    let record = lycoris_formats::tgil::parse(&[0u8; 80])?;
    let mut light = PreparedLight::from_loaded_record(
        &record,
        BaseParameters {
            position: [0., 0., 0., 1.],
            direction: [0., 1., 0., 1.],
        },
    )?;
    light.kind = 6;
    light.eligibility.active = true;
    light.eligibility.group_mask = 1;
    let cone = CullingCone {
        position: [0.; 3],
        direction: [0., 1., 0.],
        cosine: 1.,
        sine: 0.,
    };
    let object = ConeCullingObject {
        flags_6c: 0,
        type_6e: 0x101,
        light_mask: 0x80000101,
        center: [0., 5., 0.],
        radius: 0.,
    };
    let objects = [
        object,
        ConeCullingObject {
            center: [5., 0., 0.],
            ..object
        },
        ConeCullingObject {
            light_mask: 0x100,
            ..object
        },
        ConeCullingObject {
            flags_6c: 1,
            center: [f32::NAN; 3],
            ..object
        },
        ConeCullingObject {
            type_6e: 0x200,
            ..object
        },
        ConeCullingObject {
            type_6e: 0x400,
            ..object
        },
    ];
    let mut lights = [PreparedLight { kind: 2, ..light }, light, light];
    let mut calls = Vec::new();
    let masks = prepare_cone_masks(true, &lights, &objects, 6, |i| {
        calls.push(i);
        Ok(cone)
    })?;
    assert_eq!(calls, [1, 2]);
    assert_eq!(masks.lights, [1, 0x101, 0x201]);
    assert_eq!(
        masks.objects,
        [
            0x80000301, 0x80000001, 0, 0x80000101, 0x80000101, 0x80000301
        ]
    );
    for (light, mask) in lights.iter_mut().zip(masks.lights) {
        light.eligibility.group_mask = mask;
    }
    let again_objects: Vec<_> = objects
        .iter()
        .zip(masks.objects)
        .map(|(o, mask)| ConeCullingObject {
            light_mask: mask,
            ..*o
        })
        .collect();
    let again = prepare_cone_masks(true, &lights, &again_objects, 6, |_| Ok(cone))?;
    assert_eq!(again.objects[0], 0x80000301);
    assert_eq!(again.objects[1], 0x80000001);
    let disabled = prepare_cone_masks(false, &lights, &objects, 6, |_| panic!("disabled"))?;
    assert_eq!(disabled.objects[0], object.light_mask);
    assert!(prepare_cone_masks(true, &lights, &objects, 5, |_| Ok(cone)).is_err());
    let invalid = [ConeCullingObject {
        center: [f32::NAN; 3],
        ..object
    }];
    assert!(prepare_cone_masks(true, &lights, &invalid, 6, |_| Ok(cone)).is_err());
    assert_eq!(lights[1].eligibility.group_mask, 0x101);
    let many = vec![light; 25];
    let capped = prepare_cone_masks(true, &many, &[object], 25, |i| {
        assert!(i < 24);
        Ok(cone)
    })?;
    assert_eq!(capped.lights[23], 0x80000001);
    assert_eq!(capped.lights[24], 1);
    assert_eq!(capped.objects[0], 0xffffff01);
    Ok(())
}

use lycoris_formats::{
    chain::Segment,
    ssf::{Node, Tree},
};

#[test]
fn culling_cone_construction_uses_full_degree_angle_and_scaled_world_basis() -> std::io::Result<()>
{
    use lycoris_assets::lights::CullingCone;
    let world = [
        [1., 0., 0., 10.],
        [0., 2., 0., 20.],
        [0., 0., 1., 30.],
        [0., 0., 0., 1.],
    ];
    let cone = CullingCone::from_world(&world, 90.)?;
    assert_eq!(cone.position, [10., 20., 30.]);
    assert_eq!(cone.direction, [0., 2., 0.]);
    assert!(cone.cosine.abs() < 1e-6);
    assert!((cone.sine - 1.).abs() < 1e-5);
    let narrow = CullingCone::from_world(&world, 0.)?;
    assert!(narrow.intersects_sphere([10., 25., 30.], 0.)?);
    assert!(!narrow.intersects_sphere([15., 20., 30.], 0.)?);
    assert!(CullingCone::from_world(&world, f32::MAX).is_err());
    let mut invalid = world;
    invalid[0][1] = f32::NAN;
    assert!(CullingCone::from_world(&invalid, 0.).is_err());
    Ok(())
}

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
fn cone_sphere_culling_rejects_nonfinite_and_overflow() {
    use lycoris_assets::lights::CullingCone;
    let cone = CullingCone {
        position: [0.; 3],
        direction: [0., 1., 0.],
        cosine: 1.,
        sine: 0.,
    };
    for (center, radius) in [
        ([0.; 3], -1.),
        ([f32::NAN, 0., 0.], 1.),
        ([f32::MAX, 0., 0.], 1.),
        ([0.; 3], f32::INFINITY),
    ] {
        assert!(cone.intersects_sphere(center, radius).is_err());
    }
}

#[test]
fn shadow_bridge_preserves_manager_identity_and_separate_shadow_height() -> std::io::Result<()> {
    use lycoris_assets::lights::*;
    let mut record = lycoris_formats::tgil::parse(&[0u8; 80])?;
    record.intensity = 1.;
    record.casts_shadow = 1;
    record.require_above = 1;
    record.attenuation_start = 1.;
    record.attenuation_end = 2.;
    let light = PreparedLight::from_loaded_record(
        &record,
        BaseParameters {
            position: [10., 5., 20., 1.],
            direction: [2., 3., 4., 1.],
        },
    )?;
    let lights = [
        PreparedLight {
            casts_shadow: false,
            ..light
        },
        light,
        PreparedLight { kind: 2, ..light },
        light,
    ];
    let rows = [
        SelectedLight {
            index: 2,
            rate: 0.2,
            shadow_weight: 0.2,
        },
        SelectedLight {
            index: 0,
            rate: 10.,
            shadow_weight: 10.,
        },
        SelectedLight {
            index: 3,
            rate: -0.25,
            shadow_weight: -0.25,
        },
        SelectedLight {
            index: 1,
            rate: 0.8,
            shadow_weight: 0.8,
        },
    ];
    let selected = prepare_shadow_rows(&lights, &rows, 5., 2, 4, 1.)?;
    assert_eq!(selected.shared_rate, 0.75);
    assert_eq!(
        selected.lights.iter().map(|l| l.index).collect::<Vec<_>>(),
        [1, 2]
    );
    match selected.lights[0].projection {
        lycoris_assets::shadow::Light::Directional(v) => assert_eq!(v, [2., 3., 4.]),
        _ => return Err(std::io::Error::other("wrong directional projection")),
    }
    match selected.lights[1].projection {
        lycoris_assets::shadow::Light::Omni(v) => assert_eq!(v, [10., 5., 20., 1.]),
        _ => return Err(std::io::Error::other("wrong spot projection")),
    }
    let below = prepare_shadow_rows(&lights, &rows, 4., 2, 4, 1.)?;
    assert!(below.lights.is_empty());
    assert_eq!(below.shared_rate, 1.);
    assert_eq!(
        prepare_shadow_rows(&lights, &rows, 5., 1, 4, 1.)?
            .lights
            .len(),
        1
    );
    assert!(
        prepare_shadow_rows(
            &lights,
            &[SelectedLight {
                index: 99,
                ..rows[0]
            }],
            5.,
            4,
            4,
            1.
        )
        .is_err()
    );
    assert!(prepare_shadow_rows(&lights, &[rows[0]; 5], 5., 4, 4, 1.).is_err());
    Ok(())
}

#[test]
fn loaded_activation_and_manager_count_ignore_inactive_entries() -> std::io::Result<()> {
    use lycoris_assets::lights::*;
    let mut record = lycoris_formats::tgil::parse(&[0u8; 80])?;
    record.group_mask = 1;
    record.attenuation_start = 4.;
    record.attenuation_end = 8.;
    record.shadow_weight_scale = 1.;
    let base = BaseParameters {
        position: [0., 0., 0., 1.],
        direction: [0., 1., 0., 1.],
    };
    let threshold = f32::from_bits(0x38d1_b717);
    record.intensity = -threshold;
    let light = PreparedLight::from_loaded_record(&record, base)?;
    assert!(light.eligibility.active);
    assert_eq!(light.attenuation.cutoff, 0.5);
    record.attenuation_kind = 2;
    assert_eq!(
        PreparedLight::from_loaded_record(&record, base)?
            .attenuation
            .cutoff,
        0.25
    );
    record.intensity = f32::from_bits(threshold.to_bits() - 1);
    let inactive = PreparedLight::from_loaded_record(&record, base)?;
    assert!(!inactive.eligibility.active);
    let stronger = PreparedLight {
        intensity: 0.8,
        ..light
    };
    let rows = prepare_object(
        &[light, stronger, inactive, inactive, inactive],
        1,
        [0., 1., 0.],
        false,
        5,
    )?;
    assert_eq!(rows.iter().map(|row| row.index).collect::<Vec<_>>(), [0, 1]);
    let disabled_additional = PreparedLight {
        eligibility: ManagerEligibility {
            active: true,
            additional_only: true,
            additional_enabled: false,
            ..light.eligibility
        },
        ..light
    };
    let rows = prepare_object(
        &[
            light,
            stronger,
            disabled_additional,
            disabled_additional,
            disabled_additional,
        ],
        1,
        [0., 1., 0.],
        false,
        5,
    )?;
    assert_eq!(rows.iter().map(|row| row.index).collect::<Vec<_>>(), [0, 1]);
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
fn distance_attenuation_keeps_rsqrt_operand_and_row_policy() -> std::io::Result<()> {
    use lycoris_assets::lights::{AttenuationDistance as D, DistanceAttenuation};
    let attenuation = DistanceAttenuation {
        start: 4.,
        cutoff: 0.5,
        kind: 1,
        enabled: true,
        cull: false,
    };
    assert_eq!(attenuation.factor(D::Directional(4.))?, 0.5);
    assert_eq!(attenuation.factor(D::PositionalSquared(12.))?, 1.);
    assert_eq!(attenuation.factor(D::PositionalSquared(0.))?, 2.);
    let square = DistanceAttenuation {
        kind: 2,
        ..attenuation
    };
    assert_eq!(square.factor(D::Directional(4.))?, 0.5);
    assert_eq!(square.factor(D::PositionalSquared(16.))?, 0.5);
    let disabled = DistanceAttenuation {
        enabled: false,
        cull: true,
        ..attenuation
    };
    let rate = disabled
        .object_rate(2., 0.5, D::Directional(f32::NAN), true, false)?
        .ok_or_else(|| std::io::Error::other("guaranteed bypass was culled"))?;
    assert_eq!(rate.rate, 1.);
    assert!(rate.ranking.is_none());
    assert!(
        disabled
            .object_rate(2., 0.5, D::Directional(4.), false, true)?
            .is_none()
    );
    let disabled = DistanceAttenuation {
        cull: false,
        ..disabled
    };
    let rate = disabled
        .object_rate(2., 0.5, D::Directional(4.), false, true)?
        .ok_or_else(|| std::io::Error::other("competing row was culled"))?;
    assert_eq!(rate.rate, 1.);
    assert_eq!(rate.ranking, Some(0.5));
    let rate = attenuation
        .object_rate(2., 0.5, D::Directional(4.), true, false)?
        .ok_or_else(|| std::io::Error::other("attenuated row was culled"))?;
    assert_eq!(rate.rate, 0.5);
    let kind_zero = DistanceAttenuation {
        kind: 0,
        ..attenuation
    };
    let rate = kind_zero
        .object_rate(2., 0.5, D::Directional(4.), false, true)?
        .ok_or_else(|| std::io::Error::other("kind-zero row was culled"))?;
    assert_eq!(rate.rate, 1.);
    assert_eq!(rate.ranking, Some(0.5));
    assert!(attenuation.factor(D::Directional(-4.)).is_err());
    assert!(attenuation.factor(D::PositionalSquared(f32::NAN)).is_err());
    Ok(())
}

#[test]
fn spot_loading_preserves_stored_coefficients_until_angle_update() -> std::io::Result<()> {
    use lycoris_assets::lights::SpotCoefficients;
    let mut bytes = [0u8; 80];
    bytes[0x24..0x28].copy_from_slice(&(-0f32).to_le_bytes());
    bytes[0x28..0x2c].copy_from_slice(&7f32.to_le_bytes());
    let record = lycoris_formats::tgil::parse(&bytes)?;
    let loaded = SpotCoefficients::from_loaded_record(&record);
    assert_eq!(loaded.outer_cosine_squared.to_bits(), 0x8000_0000);
    assert_eq!(loaded.inverse_cosine_square_span, 7.);
    let updated = SpotCoefficients::from_angles(60., 120.)?;
    assert!((updated.outer_cosine_squared - 0.25).abs() < 1e-5);
    assert!((updated.inverse_cosine_square_span - 2.).abs() < 1e-5);
    assert!(SpotCoefficients::from_angles(60., 60.).is_err());
    assert!(SpotCoefficients::from_angles(f32::NAN, 120.).is_err());
    Ok(())
}

#[test]
fn manager_filter_keeps_runtime_mask_and_additional_gates() {
    use lycoris_assets::lights::ManagerEligibility;
    for active in [false, true] {
        for additional_only in [false, true] {
            for additional_enabled in [false, true] {
                let light = ManagerEligibility {
                    active,
                    group_mask: 0x101,
                    additional_only,
                    additional_enabled,
                };
                assert_eq!(
                    light.accepts(1),
                    active && (!additional_only || additional_enabled)
                );
                assert_eq!(light.accepts(0x100), active && !additional_only);
                assert!(!light.accepts(2));
                assert!(!light.accepts(0));
            }
        }
    }
}

#[test]
fn spot_intensity_preserves_scaled_direction_and_front_gate() -> std::io::Result<()> {
    use lycoris_assets::lights::{BaseParameters, SpotCoefficients};
    let cache = BaseParameters {
        position: [10., 20., 30., 1.],
        direction: [0., 1., 0., 1.],
    };
    let cone = SpotCoefficients {
        outer_cosine_squared: 0.25,
        inverse_cosine_square_span: 2.,
    };
    assert_eq!(cone.intensity(cache, [10., 21., 30.])?, 1.);
    assert_eq!(cone.intensity(cache, [10., 19., 30.])?, 0.);
    assert_eq!(cone.intensity(cache, [11., 20., 30.])?, 0.);
    assert!((cone.intensity(cache, [11., 21., 30.])? - 0.5).abs() < 1e-6);
    let scaled = BaseParameters {
        direction: [0., 0.5, 0., 1.],
        ..cache
    };
    assert_eq!(cone.intensity(scaled, [10., 21., 30.])?, 0.);
    assert!(cone.intensity(cache, [10., 20., 30.]).is_err());
    assert!(cone.intensity(cache, [f32::INFINITY, 0., 0.]).is_err());
    let invalid = SpotCoefficients {
        outer_cosine_squared: f32::NAN,
        ..cone
    };
    assert!(invalid.intensity(cache, [10., 21., 30.]).is_err());
    assert_eq!(invalid.intensity(cache, [10., 19., 30.])?, 0.);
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
    // Type5 creates an identity hierarchy object; its authored translation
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
    // CreateTree's CLight branch (USA 23B8B0) never calls SetScale or writes
    // the pivot scale, so an authored light scale must not reach its +Y basis.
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
    Ok(())
}

#[test]
fn light_rebuild_keeps_parent_pivot_scale_and_persists_posture() -> std::io::Result<()> {
    use lycoris_assets::{lights::TransformState, transform::ScaleFlagMode};
    use lycoris_formats::ssf::TransformChannels;
    let channels = TransformChannels {
        rotation: [0., 0., 0., 1.],
        position: [0.; 3],
        scale: [1.; 3],
    };
    let mut state = TransformState {
        local: TransformChannels {
            position: [1., 0., 0.],
            scale: [2.; 3],
            ..channels
        },
        pivot: TransformChannels {
            position: [0., 1., 0.],
            ..channels
        },
        parent_base: Some([
            [1., 0., 0., 10.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ]),
        authored_flags: 0x1c0,
        scale_mode: ScaleFlagMode::Authored,
    };
    let before = state.prepare(None)?;
    assert_eq!(
        [before.world[0][3], before.world[1][3], before.world[2][3]],
        [11., 2., 0.]
    );
    let after = state.prepare(Some(([15., 2., 0.], 0.)))?;
    assert_eq!(state.local.position, [1., 0., 0.]);
    assert_eq!(state.local.scale, [2.; 3]);
    assert_ne!(state.local.rotation, channels.rotation);
    assert!((after.world[0][1] - 2.).abs() < 1e-5);
    assert!((after.world[0][3] - 13.).abs() < 1e-5);
    let retained = state.prepare(None)?;
    assert_eq!(after.world, retained.world);
    Ok(())
}

#[test]
fn target_quaternion_aims_plus_y_and_keeps_roll() -> std::io::Result<()> {
    use lycoris_assets::lights::{euler_y_quaternion, target_quaternion};
    assert_eq!(euler_y_quaternion([0.; 3])?, [0., 0., 0., 1.]);
    let mut matrices = Vec::new();
    for roll in [0., 1.2] {
        let quaternion = target_quaternion([0.; 3], [1., 2., 3.], roll)?;
        let square: f32 = quaternion.iter().map(|v| v * v).sum();
        assert!((square - 1.).abs() < 1e-6);
        let matrix = lycoris_assets::transform::quaternion_translation_rows(quaternion, [0.; 3]);
        for i in 0..3 {
            assert!((matrix[i][1] - [1., 2., 3.][i] / 14f32.sqrt()).abs() < 1e-5);
        }
        matrices.push(matrix);
    }
    assert!((matrices[0][0][0] - matrices[1][0][0]).abs() > 0.1);
    assert!(euler_y_quaternion([f32::NAN, 0., 0.]).is_err());
    Ok(())
}

#[test]
fn target_angles_preserve_axis_branches_roll_and_translation() -> std::io::Result<()> {
    use lycoris_assets::lights::target_angles;
    let half_pi = f32::from_bits(0x3fc9_0fdb);
    assert_eq!(
        target_angles([0.; 3], [0., 0., -1.], 0.3)?,
        [half_pi, 0.3, 0., 1.]
    );
    assert_eq!(
        target_angles([0.; 3], [0., 0., 1.], 0.3)?,
        [-half_pi, 0.3, 0., 1.]
    );
    assert_eq!(
        target_angles([2.; 3], [2.; 3], 0.3)?,
        [-half_pi, 0.3, 0., 1.]
    );
    let diagonal = target_angles([0.; 3], [1., 1., 0.], -0.)?;
    assert!(diagonal[0].abs() < 1e-6);
    assert!((diagonal[2] - std::f32::consts::FRAC_PI_4).abs() < 1e-6);
    assert_eq!(diagonal[1].to_bits(), 0x8000_0000);
    assert_eq!(
        target_angles([10., 20., 30.], [11., 21., 30.], -0.)?,
        diagonal
    );
    assert!((target_angles([0.; 3], [-1., 0., 0.], 0.)?[2] + half_pi).abs() < 1e-6);
    assert!(target_angles([0.; 3], [f32::MAX, 0., 0.], 0.).is_err());
    assert!(target_angles([0.; 3], [1.; 3], f32::NAN).is_err());
    Ok(())
}

#[test]
fn runtime_cache_copies_plus_y_and_translation_without_normalizing() -> std::io::Result<()> {
    use lycoris_assets::{lights::BaseParameters, shadow::Light};
    let world = [
        [9., 2., 8., 10.],
        [7., -3., 6., 20.],
        [5., 4., 1., 30.],
        [0., 0., 0., 17.],
    ];
    let cache = BaseParameters::from_world(&world)?;
    assert_eq!(cache.position, [10., 20., 30., 1.]);
    assert_eq!(cache.direction, [2., -3., 4., 1.]);
    match cache.shadow_light(0)? {
        Light::Directional(direction) => assert_eq!(direction, [2., -3., 4.]),
        _ => return Err(std::io::Error::other("wrong directional mapping")),
    }
    for kind in [1, 2] {
        match cache.shadow_light(kind)? {
            Light::Omni(position) => assert_eq!(position, cache.position),
            _ => return Err(std::io::Error::other("wrong positional mapping")),
        }
    }
    assert!(cache.shadow_light(3).is_err());
    let mut invalid = world;
    invalid[1][1] = f32::NAN;
    assert!(BaseParameters::from_world(&invalid).is_err());
    Ok(())
}

#[test]
fn bindings_keep_shared_payload_nodes_and_target_roll() -> std::io::Result<()> {
    let mut record = [0u8; 0x60];
    record[20..24].copy_from_slice(&1u32.to_le_bytes());
    let mut data = [0u8; 0x90];
    data[15] = 2;
    data[0x24..0x28].copy_from_slice(&0x8000_0000u32.to_le_bytes());
    let tree = Tree {
        flags: 0,
        commands: vec![],
        nodes: (0..2)
            .map(|_| Node {
                offset: 0,
                data: &data,
                name: None,
            })
            .collect(),
    };
    let segment = Segment {
        magic: *b"TGIL",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &record,
    };
    let bindings = lycoris_assets::lights::bind(&tree, &[segment], 2)?;
    assert_eq!(
        bindings.iter().map(|b| b.node_index).collect::<Vec<_>>(),
        [0, 1]
    );
    assert!(
        bindings
            .iter()
            .all(|b| b.segment_index == 0 && b.target_node == Some(1))
    );
    assert_eq!(bindings[0].target_roll.map(f32::to_bits), Some(0x8000_0000));
    let segment = |data| Segment {
        magic: *b"TGIL",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data,
    };
    assert!(lycoris_assets::lights::bind(&tree, &[segment(&record)], 1).is_err());
    assert!(lycoris_assets::lights::bind(&tree, &[], 2).is_err());
    let mut invalid = record;
    invalid[20..24].copy_from_slice(&2u32.to_le_bytes());
    assert!(lycoris_assets::lights::bind(&tree, &[segment(&invalid)], 2).is_err());
    Ok(())
}
