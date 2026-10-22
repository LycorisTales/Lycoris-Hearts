use lycoris_assets::shadow::{CandidateLight, select_lights};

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

use lycoris_assets::shadow::{Light, flatten_matrix};
use lycoris_assets::shadow::{prism, volume_vertices};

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
