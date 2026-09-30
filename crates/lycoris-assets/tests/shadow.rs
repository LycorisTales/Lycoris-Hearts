use lycoris_assets::shadow::resolve_rgb;
use lycoris_assets::shadow::{CandidateLight, select_lights};

#[test]
fn culling_depth_preserves_branch_and_unprojected_z() -> std::io::Result<()> {
    use lycoris_assets::shadow::{ShadowDepthUpdate, update_shadow_depth};
    // Deliberately distinct XY scales and a rotated/translated depth row.
    let mut matrix = [[0.; 4]; 4];
    matrix[0][0] = 480.;
    matrix[1][1] = 960.;
    matrix[2] = [2., -3., 4., -10.];
    let transformed = update_shadow_depth(
        99.,
        ShadowDepthUpdate::BoundingSphere {
            center: [5., 2., 8.],
            culling_transform: &matrix,
        },
    )?;
    assert_eq!(transformed, 26.);
    assert_eq!(
        update_shadow_depth(transformed, ShadowDepthUpdate::Preserve)?,
        26.
    );
    assert_eq!(
        update_shadow_depth(transformed, ShadowDepthUpdate::LocalPosition([5., 2., -8.]))?,
        -8.
    );
    assert_eq!(
        update_shadow_depth(1., ShadowDepthUpdate::LocalPosition([0., 0., -0.]))?.to_bits(),
        (-0.0f32).to_bits()
    );
    matrix[2][0] = f32::NAN;
    assert!(
        update_shadow_depth(
            99.,
            ShadowDepthUpdate::BoundingSphere {
                center: [5., 2., 8.],
                culling_transform: &matrix,
            }
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn camera_scale_uses_viewport_span_and_half_angle() -> std::io::Result<()> {
    use lycoris_assets::shadow::CameraProjectionFields;
    let mut fields = CameraProjectionFields {
        field_254: 2.,
        field_258: 0.5,
        angle_260: std::f32::consts::FRAC_PI_2,
        viewport_290: 100.,
        viewport_2a0: 1060.,
    };
    assert!((fields.scale_278()? - 480.).abs() < 0.0001);
    let inverse_view = [
        [1., 0., 0., 10.],
        [0., 0., 1., 20.],
        [0., -1., 0., 30.],
        [0., 0., 0., 1.],
    ];
    let camera =
        lycoris_assets::shadow::PreparedShadowCamera::from_engine_fields(&inverse_view, &fields)?;
    assert_eq!(camera.culling_transform[2], inverse_view[2]);
    assert_eq!(camera.culling_transform[3], inverse_view[3]);
    assert_eq!(camera.culling_transform[0][3], 10. * camera.scale_278);
    assert_eq!(camera.culling_transform[1][3], 20. * camera.scale_278);
    let world = [
        [0., 0., 2., 10.],
        [0., 3., 0., 20.],
        [-4., 0., 0., 30.],
        [0., 0., 0., 1.],
    ];
    let evaluated =
        lycoris_assets::shadow::PreparedShadowCamera::from_evaluated_world(&world, &fields)?;
    // InverseRotate transposes the basis without removing scale.
    assert_eq!(evaluated.culling_transform[2], [2., 0., 0., -20.]);
    assert_eq!(
        evaluated.culling_transform[0][3],
        120. * evaluated.scale_278
    );
    assert_eq!(
        evaluated.culling_transform[1][3],
        -60. * evaluated.scale_278
    );
    fields.viewport_290 += 50.;
    fields.viewport_2a0 += 50.;
    assert!((fields.scale_278()? - 480.).abs() < 0.0001);
    fields.angle_260 = 0.;
    assert!(fields.scale_278().is_err());
    fields.angle_260 = f32::NAN;
    assert!(fields.scale_278().is_err());
    Ok(())
}

#[test]
fn projection_preparation_keeps_plane_before_colour_gate() -> std::io::Result<()> {
    use lycoris_assets::shadow::*;
    let mut parameters = lycoris_formats::ssf::VolumeShadowParameters {
        caster_node: 0,
        flag_91: true,
        height_fade_enabled: false,
        max_shadows: 2,
        projection_mode: 2,
        parameter_98: 2.,
        plane: [9.; 4],
        colour_scale: 100.,
        height_fade_scale: 1.,
        colour_rgb: [19, 51, 43],
    };
    let runtime = ShadowPreparationRuntime {
        plane: PlaneRuntime {
            caster_position: [0.; 3],
            flat_direction_threshold: 0.2,
            probe_y_offset: 0.,
            flat_bias: 10.,
            sideways_distance: SidewaysDistance {
                object_850: 1.,
                object_78: 1.,
                camera_278: 1.,
            },
        },
        shadow_world_position: [0.; 3],
        weight: 0.8,
        shared_rate: 0.5,
    };
    let mut calls = 0;
    let prepared = prepare_projection(
        &parameters,
        [0.; 4],
        Light::Directional([0., 1., 0.]),
        runtime,
        |_| {
            calls += 1;
            Ok(0.)
        },
    )?;
    assert_eq!(calls, 2);
    assert_eq!(prepared.plane, [0., -1., 0., 10.]);
    match prepared.colour_rate {
        ColourRateUpdate::Set(v) => assert!((v - 0.4).abs() < 1e-6),
        _ => return Err(std::io::Error::other("missing colour update")),
    }
    assert!(prepared.projection.is_some());
    let mut persistent = VolumeShadowState::from_loaded(parameters);
    assert_eq!(persistent.colour_rate, 1.);
    assert_eq!(persistent.plane, parameters.plane);
    let defaults = persistent.plane_runtime([1., 2., 3.], 4., 5., 6.);
    assert_eq!(defaults.flat_bias, 10.);
    assert_eq!(defaults.flat_direction_threshold.to_bits(), 0x3e4c_cccd);
    assert_eq!(defaults.sideways_distance.object_850, 480.);
    assert_eq!(defaults.probe_y_offset, 4.);
    persistent.apply_prepared(&prepared);
    assert_eq!(persistent.plane, prepared.plane);
    let retained_rate = persistent.colour_rate;
    let suppressed = prepare_projection(
        &parameters,
        [0.; 4],
        Light::Directional([0., 1., 0.]),
        ShadowPreparationRuntime {
            weight: 0.,
            ..runtime
        },
        |_| Ok(2.),
    )?;
    assert_eq!(suppressed.plane, [0., -1., 0., 12.]);
    assert_eq!(suppressed.colour_rate, ColourRateUpdate::Suppress);
    assert!(suppressed.projection.is_none());
    persistent.apply_prepared(&suppressed);
    assert_eq!(persistent.plane, suppressed.plane);
    assert_eq!(persistent.colour_rate, retained_rate);
    let mut secondary = VolumeShadowState::from_loaded(parameters);
    secondary.colour_rate = 0.73;
    persistent.flat_bias = 17.;
    persistent.flat_direction_threshold = 0.33;
    persistent.sideways_object_850 = 250.;
    secondary.copy_projection_from(&persistent);
    assert_eq!(secondary.colour_rate, 0.73);
    assert_eq!(secondary.plane, persistent.plane);
    assert_eq!(secondary.flat_bias, 17.);
    assert_eq!(secondary.flat_direction_threshold, 0.33);
    assert_eq!(secondary.sideways_object_850, 250.);
    parameters.projection_mode = 0;
    // Suppression avoids singular projection arithmetic after preserving plane.
    let suppressed = prepare_projection(
        &parameters,
        [0.; 4],
        Light::Directional([0.; 3]),
        ShadowPreparationRuntime {
            weight: 0.,
            ..runtime
        },
        |_| Err(std::io::Error::other("unexpected height query")),
    )?;
    assert!(suppressed.projection.is_none());
    parameters.flag_91 = false;
    let preserved = prepare_projection(
        &parameters,
        [0., -1., 0., 7.],
        Light::Directional([0., 1., 0.]),
        runtime,
        |_| Err(std::io::Error::other("unexpected height query")),
    )?;
    assert_eq!(preserved.colour_rate, ColourRateUpdate::Preserve);
    assert!(preserved.projection.is_some());
    Ok(())
}

#[test]
fn plane_dispatch_preserves_mode_zero_and_threshold_equality() -> std::io::Result<()> {
    use lycoris_assets::shadow::{Light, PlaneRuntime, SidewaysDistance, prepare_plane};
    let runtime = PlaneRuntime {
        caster_position: [0.; 3],
        flat_direction_threshold: 0.2,
        probe_y_offset: 0.,
        flat_bias: 10.,
        sideways_distance: SidewaysDistance {
            object_850: 1.,
            object_78: 1.,
            camera_278: 1.,
        },
    };
    let mut queries = 0;
    let plane = prepare_plane(
        2,
        [0.; 4],
        Light::Directional([0., 0.2, 1.]),
        runtime,
        |_| {
            queries += 1;
            Ok(0.)
        },
    )?;
    assert_eq!(queries, 2);
    assert_eq!(plane, [0., -1., 0., 10.]);
    let preserved = prepare_plane(
        0,
        [1., 2., 3., 4.],
        Light::Directional([f32::NAN; 3]),
        runtime,
        |_| Err(std::io::Error::other("unexpected query")),
    )?;
    assert_eq!(preserved, [1., 2., 3., 4.]);
    // Mode 1 follows the same nonzero volume branch, not projected-class mode semantics.
    let sideways = prepare_plane(
        1,
        [0.; 4],
        Light::Directional([1., 0., 0.]),
        runtime,
        |_| Err(std::io::Error::other("sideways queried terrain")),
    )?;
    assert!((sideways[3] + 1.).abs() < 1e-5);
    assert_eq!(
        prepare_plane(2, [0.; 4], Light::Omni([0., -1., 0., 1.]), runtime, |_| Ok(
            0.
        ))?,
        [0., -1., 0., 10.]
    );
    assert!(
        prepare_plane(2, [0.; 4], Light::Omni([0., 0., 0., 1.]), runtime, |_| Ok(
            0.
        ))
        .is_err()
    );
    Ok(())
}

#[test]
fn sideways_plane_places_light_oriented_points_with_runtime_distance() -> std::io::Result<()> {
    use lycoris_assets::shadow::{SidewaysDistance, sideways_plane};
    let distance = SidewaysDistance {
        object_850: 4.,
        object_78: 3.,
        camera_278: 2.,
    };
    for (direction, x) in [([1., 0., 0.], 16.), ([2., 0., 0.], 22.)] {
        let plane = sideways_plane([10., 20., 30.], direction, distance)?;
        assert!((plane[0] - 1.).abs() < 1e-5);
        assert!(plane[1].abs() < 1e-5 && plane[2].abs() < 1e-5);
        assert!((plane[3] + x).abs() < 1e-4);
    }
    let zero_distance = SidewaysDistance {
        object_850: 0.,
        ..distance
    };
    assert!(sideways_plane([0.; 3], [0., 0., 1.], zero_distance)?[3].abs() < 1e-5);
    assert!(
        sideways_plane(
            [0.; 3],
            [1., 0., 0.],
            SidewaysDistance {
                camera_278: 0.,
                ..distance
            }
        )
        .is_err()
    );
    assert!(sideways_plane([0.; 3], [0.; 3], distance).is_err());
    assert!(
        sideways_plane(
            [0.; 3],
            [1., 0., 0.],
            SidewaysDistance {
                object_850: f32::MAX,
                ..distance
            }
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn shadow_zero_roll_retains_custom_polynomial_residual() -> std::io::Result<()> {
    use lycoris_assets::shadow::{shadow_look_at, shadow_zero_roll};
    let [cosine, sine] = shadow_zero_roll();
    // Host-f32 engine-formula evidence, not a VU bit-parity assertion.
    assert_eq!(cosine.to_bits(), 0x3f7f_fffe);
    assert_eq!(sine, 0.);
    let matrix = shadow_look_at([2., 3., 4.], [0., 0., 1.])?;
    assert_eq!(
        matrix,
        [
            [cosine, 0., 0., -2.],
            [0., cosine, 0., -3.],
            [0., 0., 1., -4.],
            [0., 0., 0., 1.]
        ]
    );
    Ok(())
}

#[test]
fn look_at_frame_uses_vertical_fallback_and_inverse_translation() -> std::io::Result<()> {
    use lycoris_assets::shadow::look_at_unrolled;
    assert_eq!(
        look_at_unrolled([2., 3., 4.], [0., 0., 2.])?,
        [
            [1., 0., 0., -2.],
            [0., 1., 0., -3.],
            [0., 0., 1., -4.],
            [0., 0., 0., 1.],
        ]
    );
    assert_eq!(
        look_at_unrolled([0.; 3], [0., 1., 0.])?,
        [
            [1., 0., 0., 0.],
            [0., 0., 1., 0.],
            [0., -1., 0., 0.],
            [0., 0., 0., 1.],
        ]
    );
    for direction in [[1., 2., 3.], [0.01, -1., 0.], [0.01, 1., 0.]] {
        let matrix = look_at_unrolled([0.; 3], direction)?;
        for i in 0..3 {
            for j in 0..3 {
                let dot: f32 = (0..3).map(|k| matrix[i][k] * matrix[j][k]).sum();
                assert!((dot - if i == j { 1. } else { 0. }).abs() < 1e-5);
            }
        }
    }
    assert!(look_at_unrolled([0.; 3], [0.; 3]).is_err());
    assert!(look_at_unrolled([f32::NAN; 3], [0., 0., 1.]).is_err());
    Ok(())
}

#[test]
fn fitted_plane_normalizes_edges_but_not_resulting_normal() -> std::io::Result<()> {
    use lycoris_assets::shadow::plane_from_points;
    let points = [[0., 0., 2.], [2., 0., 2.], [2., 2., 2.]];
    let plane = plane_from_points(points)?;
    assert!((plane[2] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    assert!((plane[3] + 2. * plane[2]).abs() < 1e-6);
    for point in points {
        assert!(
            (plane[0] * point[0] + plane[1] * point[1] + plane[2] * point[2] + plane[3]).abs()
                < 1e-6
        );
    }
    let reversed = plane_from_points([points[0], points[2], points[1]])?;
    for i in 0..4 {
        assert!((plane[i] + reversed[i]).abs() < 1e-6);
    }

    assert_eq!(
        plane_from_points([[0.; 3], [1., 0., 0.], [2., 0., 0.]])?,
        [0.; 4]
    );
    assert!(plane_from_points([[0.; 3]; 3]).is_err());
    assert!(plane_from_points([[f32::NAN; 3]; 3]).is_err());
    Ok(())
}

#[test]
fn authored_flags_preserve_or_update_rate_without_reading_skipped_inputs() -> std::io::Result<()> {
    use lycoris_assets::shadow::{ColourRateUpdate, prepare_colour_rate};
    let mut parameters = lycoris_formats::ssf::VolumeShadowParameters {
        caster_node: 0,
        flag_91: false,
        height_fade_enabled: false,
        max_shadows: 3,
        projection_mode: 2,
        parameter_98: 2.,
        plane: [0.; 4],
        colour_scale: f32::NAN,
        height_fade_scale: 1.,
        colour_rgb: [19, 51, 43],
    };
    assert_eq!(
        prepare_colour_rate(
            &parameters,
            f32::NAN,
            f32::NAN,
            [f32::NAN; 4],
            [f32::NAN; 3]
        )?,
        ColourRateUpdate::Preserve
    );
    parameters.height_fade_enabled = true;
    let plane = [0., -1., 0., 0.];
    let position = [0., 2000., 0.];
    assert_eq!(
        prepare_colour_rate(&parameters, f32::NAN, f32::NAN, plane, position)?,
        ColourRateUpdate::Set(0.5)
    );
    parameters.flag_91 = true;
    parameters.colour_scale = 100.;
    assert_eq!(
        prepare_colour_rate(&parameters, 0.5, 1., plane, position)?,
        ColourRateUpdate::Set(0.25)
    );
    parameters.height_fade_enabled = false;
    assert_eq!(
        prepare_colour_rate(&parameters, 0.5, 1., [f32::NAN; 4], [f32::NAN; 3])?,
        ColourRateUpdate::Set(0.5)
    );
    assert_eq!(
        prepare_colour_rate(&parameters, 0., 1., plane, position)?,
        ColourRateUpdate::Suppress
    );
    Ok(())
}

#[test]
fn flat_ground_queries_projected_probe_and_uses_lower_ground() -> std::io::Result<()> {
    use lycoris_assets::shadow::{Light, flat_ground_plane};
    let mut probes = Vec::new();
    let plane = flat_ground_plane(
        Light::Directional([1., 1., 0.]),
        [0., 5., 0.],
        1.,
        10.,
        |position| {
            probes.push(position);
            Ok(if probes.len() == 1 { 10. } else { 20. })
        },
    )?;
    assert_eq!(probes, [[0., 4., 0.], [6., 10., 0.]]);
    assert_eq!(plane, [0., -1., 0., 30.]);
    let mut count = 0;
    let plane = flat_ground_plane(
        Light::Directional([0., 1., 0.]),
        [0., 5., 0.],
        0.,
        3.,
        |_| {
            count += 1;
            Ok(if count == 1 { 20. } else { 10. })
        },
    )?;
    assert_eq!(count, 2);
    assert_eq!(plane[3], 23.);
    assert!(
        flat_ground_plane(Light::Directional([0., 1., 0.]), [0.; 3], 0., 10., |_| Err(
            std::io::Error::other("missing terrain")
        ))
        .is_err()
    );
    assert!(
        flat_ground_plane(Light::Directional([0., 1., 0.]), [0.; 3], 0., 10., |_| Ok(
            f32::NAN
        ))
        .is_err()
    );
    Ok(())
}

#[test]
fn colour_rate_obeys_fade_order_and_inclusive_threshold() -> std::io::Result<()> {
    use lycoris_assets::shadow::{HeightFade, colour_rate};
    assert_eq!(colour_rate(0., 1., 100., None)?, None);
    assert_eq!(colour_rate(1., 1., 0.1, None)?, None);
    assert_eq!(colour_rate(1., 1., 100., None)?, Some(1.));
    assert_eq!(colour_rate(2., 1., 100., None)?, Some(1.));
    let fade = HeightFade {
        plane: [0., -1., 0., 0.],
        shadow_world_position: [0., 2000., 0.],
        scale: 1.,
    };
    // Fade precedes the upper clamp: 2 / 2 = 1, not clamp(2) / 2.
    assert_eq!(colour_rate(2., 1., 100., Some(fade))?, Some(1.));
    assert_eq!(colour_rate(1., 1., 100., Some(fade))?, Some(0.5));
    let nonunit = HeightFade {
        plane: [0., -2., 0., 0.],
        ..fade
    };
    assert_eq!(colour_rate(1., 1., 100., Some(nonunit))?, Some(0.0625));
    let behind = HeightFade {
        shadow_world_position: [0., -2000., 0.],
        ..fade
    };
    assert_eq!(colour_rate(1., 1., 100., Some(behind))?, Some(1.));
    assert!(colour_rate(f32::MAX, 2., 1., None).is_err());
    assert!(
        colour_rate(
            1.,
            1.,
            100.,
            Some(HeightFade {
                scale: f32::NAN,
                ..fade
            })
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn negative_weights_reduce_shared_rate_only_after_light_gates() -> std::io::Result<()> {
    use lycoris_assets::shadow::prepare_lights;
    let light = |weight| CandidateLight {
        casts_shadow: true,
        require_above: false,
        world_y: 0.,
        weight,
    };
    let lights = [light(2.), light(-0.25), light(1.), light(-0.5)];
    let selected = prepare_lights(&lights, 0., 4, 4, 1.)?;
    assert_eq!(selected.indices, [0, 2]);
    assert_eq!(selected.rate, 0.25);
    let suppressed = prepare_lights(&lights, 0., 4, 4, 0.5)?;
    assert!(suppressed.indices.is_empty());
    assert_eq!(suppressed.rate, 0.);
    let mut gated = lights;
    gated[1].casts_shadow = false;
    gated[3].require_above = true;
    gated[3].world_y = 1.;
    assert_eq!(prepare_lights(&gated, 0., 4, 4, 1.)?.rate, 1.);
    assert!(prepare_lights(&lights, 0., 4, 4, f32::NAN).is_err());
    assert!(prepare_lights(&[light(-f32::MAX)], 0., 4, 4, -f32::MAX).is_err());
    Ok(())
}
use lycoris_assets::shadow::{CounterSetup, counter_step, resolve_alpha, resolve_applies};

#[test]
fn selection_matches_nonadjacent_engine_exchanges() -> std::io::Result<()> {
    let light = |weight| CandidateLight {
        casts_shadow: true,
        require_above: false,
        world_y: 0.,
        weight,
    };
    // Pairwise exchange moves index 2 across equal weights, reversing 0 and 1.
    let lights = [light(1.), light(1.), light(2.)];
    assert_eq!(select_lights(&lights, 0., 4, 4)?, [2, 1, 0]);
    assert_eq!(select_lights(&lights, 0., 4, 2)?, [2, 1]);
    assert_eq!(select_lights(&lights, 0., 1, 4)?, [2]);
    assert!(select_lights(&lights, 0., 0, 4)?.is_empty());
    assert_eq!(select_lights(&[light(1.)], 0., 0, 0)?, [0]);
    assert_eq!(select_lights(&[light(1.); 4], 0., 4, 4)?, [0, 1, 2, 3]);
    assert!(select_lights(&[light(1.); 5], 0., 4, 4).is_err());
    assert!(select_lights(&[light(f32::NAN)], 0., 4, 4).is_err());
    Ok(())
}

#[test]
fn selection_uses_shadow_world_height_and_positive_weights() -> std::io::Result<()> {
    let lights = [
        CandidateLight {
            casts_shadow: true,
            require_above: true,
            world_y: 10.,
            weight: 1.,
        },
        CandidateLight {
            casts_shadow: true,
            require_above: true,
            world_y: 11.,
            weight: 4.,
        },
        CandidateLight {
            casts_shadow: false,
            require_above: false,
            world_y: 0.,
            weight: 5.,
        },
        CandidateLight {
            casts_shadow: true,
            require_above: false,
            world_y: 11.,
            weight: 2.,
        },
    ];
    assert_eq!(select_lights(&lights, 10., 4, 4)?, [3, 0]);
    let mut changed = lights;
    changed[0].weight = 0.;
    changed[3].weight = -1.;
    assert!(select_lights(&changed, 10., 4, 4)?.is_empty());
    assert!(select_lights(&[], f32::INFINITY, 4, 4).is_err());
    Ok(())
}

#[test]
fn resolve_colour_uses_gs_scale_and_truncates() -> std::io::Result<()> {
    assert_eq!(
        resolve_rgb([19, 51, 43], [128, 160, 192], 56)?,
        [80, 112, 126]
    );
    assert_eq!(resolve_rgb([255; 3], [0; 3], 64)?, [127; 3]);
    assert_eq!(resolve_rgb([0; 3], [255; 3], 64)?, [127; 3]);
    assert_eq!(
        resolve_rgb([19, 51, 43], [128, 160, 192], 0)?,
        [128, 160, 192]
    );
    assert_eq!(
        resolve_rgb([19, 51, 43], [128, 160, 192], 128)?,
        [19, 51, 43]
    );
    assert!(resolve_rgb([0; 3], [0; 3], 129).is_err());
    Ok(())
}
use lycoris_assets::shadow::{Light, flatten_matrix};
use lycoris_assets::shadow::{prism, volume_vertices};

#[test]
fn counter_preserves_priming_gates_and_wraps_only_top_nibble() {
    let ordinary = CounterSetup {
        destination_alpha_test: false,
        prime_seven: true,
    };
    let tested = CounterSetup {
        destination_alpha_test: true,
        prime_seven: true,
    };
    let paired = CounterSetup {
        destination_alpha_test: false,
        prime_seven: false,
    };
    for alpha in 0u8..=255 {
        assert_eq!(ordinary.prime(alpha), 0x70);
        assert_eq!(tested.prime(alpha), if alpha < 128 { 0x20 } else { 0x70 });
        assert_eq!(paired.prime(alpha), alpha);
        assert_eq!(counter_step(counter_step(alpha, true), false), alpha & 0xf0);
        assert_eq!(counter_step(alpha, true) & 15, 0);
        assert_eq!(resolve_applies(alpha), alpha >= 128);
    }
    assert_eq!(counter_step(0xff, true), 0);
    assert_eq!(counter_step(0x0f, false), 0xf0);
    assert!(resolve_applies(counter_step(0x70, true)));
    assert!(!resolve_applies(counter_step(0x80, false)));
}

#[test]
fn resolve_alpha_matches_recorded_live_bytes() -> std::io::Result<()> {
    for (rate, byte) in [
        (0.885567, 56),
        (0.653010, 41),
        (0.609228, 38),
        (-1., 0),
        (3., 128),
    ] {
        assert_eq!(resolve_alpha(rate)?, byte);
    }
    assert!(resolve_alpha(f32::NAN).is_err());
    Ok(())
}

#[test]
fn prism_has_outward_caps_and_closed_oriented_edges() -> std::io::Result<()> {
    let near = [[0., 0., 1.], [2., 0., 1.], [0., 2., 1.]];
    let far = [[0., 0., 0.], [2., 0., 0.], [0., 2., 0.]];
    let strip = prism(near, far)?;
    assert_eq!(
        strip,
        prism([near[0], near[2], near[1]], [far[0], far[2], far[1]])?
    );
    // Identify duplicated strip vertices geometrically, then require every
    // directed boundary edge to have exactly one reverse edge.
    let ids = strip.map(|p| [p[0] as i32, p[1] as i32, p[2] as i32]);
    let mut edges = std::collections::BTreeMap::new();
    let mut area_sum = [0f32; 3];
    for i in 0..8 {
        let order = if i % 2 == 0 {
            [i, i + 1, i + 2]
        } else {
            [i + 1, i, i + 2]
        };
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            *edges.entry((ids[order[a]], ids[order[b]])).or_insert(0) += 1;
        }
        let [a, b, c] = order.map(|j| strip[j]);
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let center = [2. / 3., 2. / 3., 0.5];
        let mut outward = 0.;
        for axis in 0..3 {
            area_sum[axis] += n[axis];
            outward += n[axis] * ((a[axis] + b[axis] + c[axis]) / 3. - center[axis]);
        }
        assert!(outward > 0.);
    }
    assert_eq!(area_sum, [0.; 3]);
    for (&(a, b), &count) in &edges {
        assert_eq!(count, 1);
        assert_eq!(edges.get(&(b, a)), Some(&1));
    }
    Ok(())
}

#[test]
fn volume_expansion_is_bounded_and_projects_far_vertices() -> std::io::Result<()> {
    let matrix = flatten_matrix(Light::Directional([0., 0., 1.]), [0., 0., 1., 0.])?;
    let positions = [[0., 0., 1.], [2., 0., 1.], [0., 2., 1.]];
    let triangles = [[0, 1, 2]];
    let vertices = volume_vertices(&positions, &triangles, &matrix, 1)?;
    assert_eq!(vertices.len(), 24);
    assert!(vertices.iter().any(|p| p[2] == 0.));
    assert!(volume_vertices(&positions, &triangles, &matrix, 0).is_err());
    assert!(volume_vertices(&positions, &[[0, 1, 3]], &matrix, 1).is_err());
    let mut singular = matrix;
    singular[3] = [0.; 4];
    assert!(volume_vertices(&positions, &triangles, &singular, 1).is_err());
    Ok(())
}

fn project(matrix: [[f32; 4]; 4], point: [f32; 3]) -> [f32; 3] {
    let p = [point[0], point[1], point[2], 1.];
    let q = matrix.map(|row| row.iter().zip(p).map(|(a, b)| a * b).sum::<f32>());
    [q[0] / q[3], q[1] / q[3], q[2] / q[3]]
}

#[test]
fn directional_projection_lands_on_inclined_plane_along_light() -> std::io::Result<()> {
    // x+y=2. (4,4,5) travels -2*(1,2,0) to (2,0,5).
    let matrix = flatten_matrix(Light::Directional([1., 2., 0.]), [1., 1., 0., -2.])?;
    let point = project(matrix, [4., 4., 5.]);
    for (value, expected) in point.into_iter().zip([2., 0., 5.]) {
        assert!((value - expected).abs() < 0.000001);
    }
    let on_plane = project(matrix, [2., 0., 5.]);
    for (value, expected) in on_plane.into_iter().zip([2., 0., 5.]) {
        assert!((value - expected).abs() < 0.000001);
    }
    assert_eq!(matrix[3], [0., 0., 0., 1.]);
    Ok(())
}

#[test]
fn omni_projection_uses_perspective_divide_and_homogeneous_light() -> std::io::Result<()> {
    let plane = [0., 1., 0., 0.];
    let matrix = flatten_matrix(Light::Omni([0., 10., 0., 1.]), plane)?;
    assert_eq!(project(matrix, [2., 5., 3.]), [4., 0., 6.]);
    let scaled = flatten_matrix(Light::Omni([0., 20., 0., 2.]), plane)?;
    assert_eq!(project(scaled, [2., 5., 3.]), [4., 0., 6.]);
    assert!(flatten_matrix(Light::Directional([1., 0., 0.]), plane).is_err());
    assert!(flatten_matrix(Light::Omni([1., 0., 2., 1.]), plane).is_err());
    assert!(flatten_matrix(Light::Directional([0., f32::NAN, 0.]), plane).is_err());
    Ok(())
}

#[test]
fn calc_colour_rate_multiplies_every_programmable_slot() -> std::io::Result<()> {
    use lycoris_assets::shadow::{
        ProgrammableColourRate, calc_colour_rate, final_colour_rate, resolve_alpha,
    };
    let identity = ProgrammableColourRate::IDENTITY;
    assert_eq!(identity, ProgrammableColourRate::default());
    assert!(identity.is_identity());
    // With every slot at the constructor value, +0x58C == +0x56C exactly.
    let base = [0.25, 0.5, 0.75, 0.7433719];
    assert_eq!(calc_colour_rate(base, &identity)?, base);
    assert_eq!(final_colour_rate(base[3], &identity)?, base[3]);

    let single = ProgrammableColourRate::single([1., 1., 1., 0.5]);
    assert_eq!(final_colour_rate(0.7433719, &single)?, 0.7433719 * 0.5);
    assert_eq!(single.slots[1], [1.; 4]);
    assert_eq!(single.slots[2], [1.; 4]);

    let triple =
        ProgrammableColourRate::triple([1., 1., 1., 0.5], [1., 1., 1., 0.5], [2., 1., 1., 0.5]);
    assert!(!triple.is_identity());
    assert_eq!(
        calc_colour_rate([1., 1., 1., 1.], &triple)?,
        [2., 1., 1., 0.125]
    );

    let zero = ProgrammableColourRate::single([1., 1., 1., 0.]);
    assert_eq!(resolve_alpha(final_colour_rate(0.7433719, &zero)?)?, 0);
    assert!(final_colour_rate(f32::MAX, &ProgrammableColourRate::single([1.; 4])).is_ok());
    assert!(final_colour_rate(f32::NAN, &ProgrammableColourRate::IDENTITY).is_err());
    Ok(())
}

#[test]
fn live_shadow_objects_quantize_to_their_recorded_alpha() -> std::io::Result<()> {
    use lycoris_assets::shadow::{ProgrammableColourRate, final_colour_rate, resolve_alpha};
    for (rate, alpha) in [
        (0.7433719f32, 47u8),
        (0.7999998, 51), // 4 - Map312 and 7 - 16x9 Map312
        (0.6999999, 44), // 1 - Map6 secondary
        (0.753_782, 48), // 3 - Jacks Place primary
        (0.1786342, 11), // 3 - Jacks Place secondary
        (0.6530104, 41), // every map-6 WLD_TL01 secondary
        (0.8855674, 56), // 6 - 500_13 Fade in primary
        (0.8310467, 53), // 500_13 - 2 - Char primary
        (0.2999999, 19), // 8 - Nuevo Night
        (1.0, 64),       // a primary whose rate the frame never recomputed
    ] {
        let identity = ProgrammableColourRate::IDENTITY;
        assert_eq!(resolve_alpha(final_colour_rate(rate, &identity)?)?, alpha);
        assert_eq!(resolve_alpha(rate)?, alpha);
    }
    Ok(())
}

#[test]
fn clone_copies_the_programmable_slots_but_the_projection_half_does_not() -> std::io::Result<()> {
    use lycoris_assets::shadow::{ProgrammableColourRate, VolumeShadowState};
    let parameters = lycoris_formats::ssf::VolumeShadowParameters {
        caster_node: 0,
        flag_91: true,
        height_fade_enabled: false,
        max_shadows: 3,
        projection_mode: 1,
        parameter_98: 0.,
        plane: [0., -1., 0., 10.],
        colour_scale: 100.,
        height_fade_scale: 1.,
        colour_rgb: [19, 51, 43],
    };
    let mut source = VolumeShadowState::from_loaded(parameters);
    assert!(source.programmable_colour_rate.is_identity());
    assert_eq!(source.final_colour_rate()?, 1.0);
    source.colour_rate = 0.6530104;
    source.programmable_colour_rate = ProgrammableColourRate::single([1., 1., 1., 0.5]);
    assert_eq!(source.final_colour_rate()?, 0.6530104 * 0.5);

    let mut projection_only = VolumeShadowState::from_loaded(parameters);
    projection_only.copy_projection_from(&source);
    assert_eq!(projection_only.colour_rate, 1.0);
    assert!(projection_only.programmable_colour_rate.is_identity());

    let mut renderer = VolumeShadowState::from_loaded(parameters);
    renderer.copy_renderer_colour_rate_from(&source);
    assert_eq!(renderer.colour_rate, source.colour_rate);
    assert_eq!(
        renderer.programmable_colour_rate,
        source.programmable_colour_rate
    );
    Ok(())
}
