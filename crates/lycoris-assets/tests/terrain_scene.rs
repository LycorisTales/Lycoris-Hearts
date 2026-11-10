use lycoris_assets::{
    landscape::TerrainScene,
    terrain_scene::StaticTerrainScene,
    transform::{NodeMatrices, ScaleFlagMode},
    visibility::VisibilityNode,
};
use lycoris_formats::ssf::{Node, Tree};

#[test]
fn volume_loading_requires_explicit_class_and_keeps_caster_identity() -> std::io::Result<()> {
    let mut root = [0u8; 0x90];
    root[14] = 3;
    let mut body = [0u8; 0xc0];
    body[15] = 1;
    body[0x10..0x14].copy_from_slice(&0x80000002u32.to_le_bytes());
    for offset in [0x20, 0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
        body[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    let mut shadow = body;
    shadow[4..8].copy_from_slice(&1i32.to_le_bytes());
    shadow[0x1c..0x20].copy_from_slice(&0x88u32.to_le_bytes());
    shadow[0x93] = 2;
    shadow[0x91] = 1;
    shadow[0x92] = 1;
    shadow[0xb8..0xbc].copy_from_slice(&100.0f32.to_le_bytes());
    shadow[0xa0..0xa4].copy_from_slice(&1.0f32.to_le_bytes());
    let tree = Tree {
        flags: 0,
        commands: vec![],
        nodes: vec![
            Node {
                offset: 0,
                data: &root,
                name: None,
            },
            Node {
                offset: 0,
                data: &body,
                name: None,
            },
            Node {
                offset: 0,
                data: &shadow,
                name: None,
            },
        ],
    };
    let root_state = || lycoris_assets::terrain_scene::RuntimeRoot {
        visibility: VisibilityNode::plain_hierarchy(),
        local_position: [0.; 3],
        matrices: NodeMatrices {
            base: [
                [1., 0., 0., 0.],
                [0., 1., 0., 0.],
                [0., 0., 1., 0.],
                [0., 0., 0., 1.],
            ],
            world: [
                [1., 0., 0., 0.],
                [0., 1., 0., 0.],
                [0., 0., 1., 0.],
                [0., 0., 0., 1.],
            ],
        },
    };
    // Without the explicit volume class the shadow-flagged record still loads
    // its visibility (CreateTree USA 23ADC0 joins every type-1 branch), but no
    // volume is attached to it.
    let plain = StaticTerrainScene::from_tree(
        &tree,
        &[],
        root_state(),
        ScaleFlagMode::ForceInherit,
        1,
        4,
        &[2],
    )?;
    assert!(plain.volume(plain.object_id(2)?).is_err());
    let mut scene = StaticTerrainScene::from_tree_with_volumes(
        &tree,
        &[],
        root_state(),
        ScaleFlagMode::ForceInherit,
        1,
        4,
        &[],
        &[2],
    )?;
    let loaded = scene.volume(scene.object_id(2)?)?;
    assert_eq!(scene.light_mask(loaded.caster)?, 0x80000002);
    assert!(scene.light_mask(scene.object_id(0)?).is_err());
    assert_eq!(loaded.projection.parameters.caster_node, 1);
    assert_eq!(loaded.projection.parameters.projection_mode, 2);
    assert_eq!(loaded.projection.colour_rate, 1.);
    assert!(scene.flags(loaded.caster).is_ok());
    assert!(scene.volume(scene.object_id(1)?).is_err());
    {
        use lycoris_assets::camera::{PreparedFrustumSphere, SphereFrustumClass::*};
        let caster = scene.object_id(1)?;
        let shadow = scene.object_id(2)?;
        let original_flags = scene.flags(caster)?;
        let inside = PreparedFrustumSphere {
            class: Inside,
            projected_center: [2., 3., 10., 1.],
            near_depth: 9.,
            far_depth: 11.,
        };
        let outside = PreparedFrustumSphere {
            class: Outside,
            projected_center: [200., 3., 30., 1.],
            near_depth: 29.,
            far_depth: 31.,
        };
        assert!(scene.frustum_state(caster)?.is_none());
        assert!(
            scene
                .publish_frustum_spheres(&[(caster, outside)], 4)?
                .is_empty()
        );
        assert_eq!(
            scene.frustum_state(caster)?.and_then(|s| s.near_depth),
            None
        );
        assert_eq!(scene.flags(caster)?, original_flags | 0x10);
        let accepted = scene.publish_frustum_spheres(&[(shadow, inside), (caster, inside)], 4)?;
        assert_eq!(accepted.len(), 2);
        assert!(scene.frustum_state(accepted[0])?.is_some());
        // Distinguish list order through owner-issued IDs without exposing indices.
        assert!(scene.volume(accepted[0]).is_ok());
        assert!(scene.volume(accepted[1]).is_err());
        scene.publish_frustum_spheres(&[(caster, outside)], 4)?;
        let retained = scene
            .frustum_state(caster)?
            .ok_or_else(|| std::io::Error::other("missing frustum state"))?;
        assert_eq!(retained.projected_center, outside.projected_center);
        assert_eq!(retained.near_depth, Some(9.));
        assert!(!retained.needs_clipping);
        assert!(
            scene
                .publish_frustum_spheres(&[(caster, inside), (caster, inside)], 4)
                .is_err()
        );
        assert!(
            scene
                .publish_frustum_spheres(&[(caster, inside)], 0)
                .is_err()
        );
        let invalid = PreparedFrustumSphere {
            near_depth: f32::NAN,
            ..inside
        };
        assert!(
            scene
                .publish_frustum_spheres(&[(caster, inside), (shadow, invalid)], 4)
                .is_err()
        );
        assert_eq!(scene.frustum_state(caster)?, Some(retained));
        assert_eq!(scene.flags(caster)?, original_flags | 0x10);
        let clipping = PreparedFrustumSphere {
            class: NeedsClipping,
            ..inside
        };
        scene.publish_frustum_spheres(&[(caster, clipping)], 4)?;
        assert!(
            scene
                .frustum_state(caster)?
                .is_some_and(|s| s.needs_clipping)
        );
        assert_eq!(scene.flags(caster)?, original_flags & !0x10);
        use lycoris_assets::camera::ObjectFrustumPreparation as Gate;
        let before_gate = scene.frustum_state(caster)?;
        scene.publish_frustum_preparations(&[(caster, Gate::Skipped)], 4)?;
        assert_eq!(scene.flags(caster)?, original_flags & !0x10);
        assert!(
            scene
                .publish_frustum_preparations(&[(caster, Gate::Rejected)], 4)?
                .is_empty()
        );
        assert_eq!(scene.frustum_state(caster)?, before_gate);
        assert_eq!(scene.flags(caster)?, original_flags | 0x10);
        for unsupported in [
            Gate::Special,
            Gate::Sphere {
                sphere: inside,
                fade: Some(0.5),
            },
        ] {
            assert!(
                scene
                    .publish_frustum_preparations(
                        &[
                            (
                                caster,
                                Gate::Sphere {
                                    sphere: inside,
                                    fade: None
                                }
                            ),
                            (shadow, unsupported),
                        ],
                        4
                    )
                    .is_err()
            );
            assert_eq!(scene.frustum_state(caster)?, before_gate);
            assert_eq!(scene.flags(caster)?, original_flags | 0x10);
        }
        assert!(
            scene
                .publish_frustum_preparations(
                    &[(caster, Gate::Skipped), (caster, Gate::Rejected)],
                    4
                )
                .is_err()
        );
        assert!(
            scene
                .publish_frustum_preparations(&[(caster, Gate::Rejected)], 0)
                .is_err()
        );
        let admitted = scene.publish_frustum_preparations(
            &[
                (shadow, Gate::Skipped),
                (
                    caster,
                    Gate::Sphere {
                        sphere: inside,
                        fade: None,
                    },
                ),
            ],
            4,
        )?;
        assert_eq!(admitted.len(), 1);
        assert!(scene.renderer_colour(caster)?.is_none());
        scene.initialize_renderer_colour(caster, 0x40, 1)?;
        assert!(scene.initialize_renderer_colour(caster, 0, 0).is_err());
        assert!(scene.initialize_renderer_colour(shadow, 0, 0).is_err());
        assert_eq!(scene.renderer_transparency(caster)?, Some((0, 0)));
        assert_eq!(
            scene.refresh_renderer_transparency(caster, || Ok(Some(
                lycoris_formats::fps::TransparencyHeader {
                    field_04: 1,
                    kind_3c: 4,
                    flags_54: 0
                }
            )))?,
            6
        );
        assert_eq!(scene.renderer_transparency(caster)?, Some((6, 6)));
        assert_eq!(
            scene.refresh_renderer_transparency(caster, || panic!("cached header read"))?,
            6
        );
        assert!(
            scene
                .refresh_renderer_transparency(shadow, || panic!("uninitialized renderer"))
                .is_err()
        );
        let initial_colour = scene.renderer_colour(caster)?;
        let invalid_sphere = PreparedFrustumSphere {
            near_depth: f32::NAN,
            ..inside
        };
        assert!(
            scene
                .publish_frustum_preparations(
                    &[(
                        caster,
                        Gate::Sphere {
                            sphere: invalid_sphere,
                            fade: Some(0.25)
                        }
                    )],
                    4
                )
                .is_err()
        );
        assert_eq!(scene.renderer_colour(caster)?, initial_colour);
        assert!(
            scene
                .publish_frustum_preparations(
                    &[(
                        caster,
                        Gate::Sphere {
                            sphere: outside,
                            fade: Some(0.25)
                        }
                    )],
                    4
                )?
                .is_empty()
        );
        let faded = scene
            .renderer_colour(caster)?
            .ok_or_else(|| std::io::Error::other("missing renderer colour"))?;
        assert_eq!(faded.combined_580, [1., 1., 1., 0.25]);
        assert_eq!(faded.transparency_210, 2);
        assert_eq!(faded.flags_59d, 0x4b);
        assert!(
            scene
                .refresh_renderer_transparency(caster, || Err(std::io::Error::other("bad header")))
                .is_err()
        );
        assert_eq!(scene.renderer_transparency(caster)?, Some((6, 6)));
        assert_eq!(scene.renderer_colour(caster)?, Some(faded));
        assert_eq!(scene.refresh_renderer_transparency(caster, || Ok(None))?, 2);
        assert_eq!(scene.renderer_transparency(caster)?, Some((2, 2)));
        scene.publish_frustum_preparations(
            &[(
                caster,
                Gate::Sphere {
                    sphere: inside,
                    fade: Some(1.),
                },
            )],
            4,
        )?;
        assert_eq!(
            scene.renderer_colour(caster)?.map(|c| c.transparency_210),
            Some(0)
        );
        assert_eq!(
            scene.frustum_state(caster)?.map(|s| s.projected_center),
            Some(inside.projected_center)
        );
        assert_eq!(scene.flags(caster)?, original_flags & !0x10);
    }
    {
        use lycoris_assets::camera::{
            ObjectFrustumPreparation as Gate, PreparedFrustumSphere, SphereFrustumClass,
        };
        let caster = scene.object_id(1)?;
        let special = scene.object_id(2)?;
        let sphere = PreparedFrustumSphere {
            class: SphereFrustumClass::Inside,
            projected_center: [0., 0., 10., 1.],
            near_depth: 9.,
            far_depth: 11.,
        };
        let before = scene.frustum_state(special)?.and_then(|s| s.near_depth);
        let fog =
            lycoris_assets::camera::PreparedFogCulling::from_camera_fields(1, 0., 100., 10., 255.)?;
        scene.publish_frustum_fog(&[(caster, Gate::Sphere { sphere, fade: None })], &fog, 4)?;
        assert_eq!(
            scene.frustum_state(caster)?.and_then(|s| s.fog_67),
            Some(true)
        );
        let rejected = PreparedFrustumSphere {
            class: SphereFrustumClass::Outside,
            ..sphere
        };
        let disabled =
            lycoris_assets::camera::CameraFogCullingFields::from_constructor().prepare()?;
        scene.publish_frustum_preparations(
            &[(
                caster,
                Gate::Sphere {
                    sphere: rejected,
                    fade: None,
                },
            )],
            4,
        )?;
        scene.publish_frustum_fog(
            &[(
                caster,
                Gate::Sphere {
                    sphere: rejected,
                    fade: None,
                },
            )],
            &disabled,
            4,
        )?;
        assert_eq!(
            scene.frustum_state(caster)?.and_then(|s| s.fog_67),
            Some(true)
        );
        assert!(
            scene
                .publish_frustum_fog(
                    &[
                        (caster, Gate::Sphere { sphere, fade: None }),
                        (caster, Gate::Skipped)
                    ],
                    &disabled,
                    4
                )
                .is_err()
        );
        assert_eq!(
            scene.frustum_state(caster)?.and_then(|s| s.fog_67),
            Some(true)
        );
        scene.publish_frustum_fog(
            &[(caster, Gate::Sphere { sphere, fade: None })],
            &disabled,
            4,
        )?;
        assert_eq!(
            scene.frustum_state(caster)?.and_then(|s| s.fog_67),
            Some(false)
        );
        let list = scene.publish_frustum_preparations(
            &[
                (
                    special,
                    Gate::SpecialReady {
                        local_position: [3., 4., 55., -2.],
                        preserve_depth: true,
                    },
                ),
                (caster, Gate::Sphere { sphere, fade: None }),
            ],
            4,
        )?;
        assert_eq!(list.len(), 2);
        assert!(scene.volume(list[0]).is_ok());
        assert!(scene.volume(list[1]).is_err());
        let retained = scene
            .frustum_state(special)?
            .ok_or_else(|| std::io::Error::other("missing special state"))?;
        assert_eq!(retained.projected_center, [3., 4., 55., -2.]);
        assert_eq!(retained.near_depth, before);
        assert!(retained.needs_clipping);
        assert_eq!(scene.flags(special)? & 0x10, 0);
        assert!(
            scene
                .publish_frustum_preparations(
                    &[
                        (
                            special,
                            Gate::SpecialReady {
                                local_position: [1.; 4],
                                preserve_depth: false
                            }
                        ),
                        (
                            caster,
                            Gate::SpecialReady {
                                local_position: [f32::NAN; 4],
                                preserve_depth: false
                            }
                        ),
                    ],
                    4
                )
                .is_err()
        );
        assert_eq!(scene.frustum_state(special)?, Some(retained));
        scene.publish_frustum_preparations(
            &[(
                special,
                Gate::SpecialReady {
                    local_position: [3., 4., 55., -2.],
                    preserve_depth: false,
                },
            )],
            4,
        )?;
        assert_eq!(
            scene.frustum_state(special)?.and_then(|s| s.near_depth),
            Some(55.)
        );
    }
    let shadow_id = scene.object_id(2)?;
    let landscape = lycoris_formats::rlf::Landscape {
        groups: vec![],
        vertices: &[],
        stand_table: None,
        source: &[],
    };
    let mut terrain = lycoris_assets::landscape::TerrainInstance::new(&landscape)?;
    let mut cache = None;
    let mut provider = lycoris_assets::terrain_shadow::TerrainHeightProvider {
        terrain: &mut terrain,
        scene: &mut scene,
        query_object: None,
        enabled: true,
        max_triangles_per_group: 1,
        cache: &mut cache,
    };
    let mut selection = lycoris_assets::lights::PreparedShadowLights {
        lights: vec![lycoris_assets::lights::SelectedShadowLight {
            index: 17,
            weight: 0.8,
            projection: lycoris_assets::shadow::Light::Directional([0., 1., 0.]),
        }],
        shared_rate: 0.5,
    };
    let inputs = || lycoris_assets::terrain_shadow::ProjectionInputs {
        probe_y_offset: 0.,
        object_78: 1.,
        camera_278: 1.,
    };
    let prepared = provider.prepare_loaded_volume(shadow_id, &selection, 0, inputs())?;
    assert_eq!(prepared.manager_light_index, 17);
    assert_eq!(
        provider.scene.volume(shadow_id)?.projection.plane,
        [0., -1., 0., 10.]
    );
    let rate = provider.scene.volume(shadow_id)?.projection.colour_rate;
    assert!((rate - 0.4).abs() < 1e-6);
    selection.lights[0].weight = 0.;
    let suppressed = provider.prepare_loaded_volume(shadow_id, &selection, 0, inputs())?;
    assert!(suppressed.prepared.projection.is_none());
    assert_eq!(
        provider.scene.volume(shadow_id)?.projection.colour_rate,
        rate
    );
    // Loaded TGIL state and actual scene height now feed selection before the
    // same persistent volume/terrain preparation path.
    let mut record = lycoris_formats::tgil::parse(&[0u8; 80])?;
    record.intensity = 1.;
    record.casts_shadow = 1;
    record.require_above = 1;
    record.attenuation_start = 1.;
    record.attenuation_end = 2.;
    let light = lycoris_assets::lights::PreparedLight::from_loaded_record(
        &record,
        lycoris_assets::lights::BaseParameters {
            position: [0., 0., 0., 1.],
            direction: [0., 1., 0., 1.],
        },
    )?;
    let lights = [
        lycoris_assets::lights::PreparedLight {
            casts_shadow: false,
            ..light
        },
        light,
        light,
    ];
    let rows = [
        lycoris_assets::lights::SelectedLight {
            index: 0,
            rate: 10.,
            shadow_weight: 10.,
        },
        lycoris_assets::lights::SelectedLight {
            index: 2,
            rate: 0.8,
            shadow_weight: 0.8,
        },
        lycoris_assets::lights::SelectedLight {
            index: 1,
            rate: 0.2,
            shadow_weight: 0.2,
        },
    ];
    let actual_selection =
        provider.select_loaded_volume_lights(shadow_id, &lights, &rows, 4, 0.5)?;
    assert_eq!(actual_selection.lights.len(), 1); // FSS limit, not global limit
    assert_eq!(actual_selection.lights[0].index, 2);
    let actual = provider.prepare_loaded_volume(shadow_id, &actual_selection, 0, inputs())?;
    assert_eq!(actual.manager_light_index, 2);
    assert!(actual.prepared.projection.is_some());
    assert!((provider.scene.volume(shadow_id)?.projection.colour_rate - 0.4).abs() < 1e-6);
    assert!(
        provider
            .select_loaded_volume_lights(provider.scene.object_id(1)?, &lights, &rows, 4, 1.)
            .is_err()
    );
    assert!(
        provider
            .prepare_loaded_volume(shadow_id, &selection, 1, inputs())
            .is_err()
    );
    assert_eq!(
        provider.scene.volume(shadow_id)?.projection.colour_rate,
        rate
    );
    record.group_mask = 1;
    record.shadow_weight_scale = 1.;
    let manager_light =
        lycoris_assets::lights::PreparedLight::from_loaded_record(&record, light.base)?;
    let lighting_inputs = || lycoris_assets::terrain_shadow::VolumeLightingInputs {
        caster_mask: 1,
        hemisphere: false,
        max_manager_lights: 4,
        global_shadow_limit: 4,
        base_shadow_rate: 0.5,
    };
    let prepared_rows =
        provider.prepare_loaded_volume_lighting(shadow_id, &[manager_light], lighting_inputs())?;
    assert_eq!(prepared_rows.lights.len(), 1);
    assert_eq!(prepared_rows.lights[0].index, 0);
    assert_eq!(prepared_rows.lights[0].weight, 1.);
    let mut excluded = lighting_inputs();
    excluded.caster_mask = 2;
    assert!(
        provider
            .prepare_loaded_volume_lighting(shadow_id, &[manager_light], excluded)?
            .lights
            .is_empty()
    );
    let camera = lycoris_assets::shadow::PreparedShadowCamera::from_engine_fields(
        &[
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 30.],
            [0., 0., 0., 1.],
        ],
        &lycoris_assets::shadow::CameraProjectionFields {
            field_254: 1.,
            field_258: 1.,
            angle_260: std::f32::consts::FRAC_PI_2,
            viewport_290: 0.,
            viewport_2a0: 960.,
        },
    )?;
    let mut fps = [0u8; 0x2c];
    for (offset, value) in [(0x1c, 2f32), (0x20, 3.), (0x24, 4.), (0x28, 17.5)] {
        fps[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let mesh = lycoris_formats::chain::Segment {
        magic: *b"FPS\0",
        offset: 0,
        previous_size: 0,
        next_delta: 0,
        data: &fps,
    };
    let recovered_inputs = lycoris_assets::terrain_shadow::ProjectionInputs::from_attached_mesh(
        provider.scene,
        shadow_id,
        Some(&mesh),
        &camera,
    )?;
    assert_eq!(recovered_inputs.object_78, 34.);
    assert_eq!(recovered_inputs.probe_y_offset, 17.5);
    assert!((recovered_inputs.camera_278 - 480.).abs() < 0.001);
    let mut sideways = prepared_rows;
    sideways.lights[0].projection = lycoris_assets::shadow::Light::Directional([1., 0., 0.]);
    assert!(
        provider
            .prepare_loaded_volume(shadow_id, &sideways, 0, recovered_inputs)?
            .prepared
            .projection
            .is_some()
    );
    let fallback = lycoris_assets::terrain_shadow::ProjectionInputs::from_attached_mesh(
        provider.scene,
        shadow_id,
        None,
        &camera,
    )?;
    assert_eq!(fallback.object_78, 30.);
    assert_eq!(fallback.probe_y_offset, 0.);
    // Owned active camera now drives ordinary culling, sideways plane and
    // actual closed geometry instead of supplying a manually computed depth.
    use lycoris_assets::camera_store::{CameraInstance, CameraStore, CameraTarget};
    let channels = lycoris_formats::ssf::TransformChannels {
        rotation: [0., 0., 0., 1.],
        position: [0., 0., -30.],
        scale: [1.; 3],
    };
    let mut projection =
        lycoris_assets::camera::CameraProjectionState::background_defaults(960, 448);
    projection.angle_260 = std::f32::consts::FRAC_PI_2;
    let mut cameras = CameraStore::new(
        1,
        1,
        CameraInstance {
            projection,
            parent: None,
            local: channels,
            target: CameraTarget::None,
            pivot: lycoris_formats::ssf::TransformChannels {
                position: [0.; 3],
                ..channels
            },
            target_roll: 0.,
            focus_distance: 1000.,
            aperture: 2.8,
            flag_3de: 1,
            flag_3df: 0,
            flag_3e0: 0,
            flag_3e1: 0,
            field_3d4: 1,
            field_3d8: 3,
            field_3d9: 1,
            world: None,
        },
    )?;
    let active = cameras.fallback();
    let positions = [[0., 0., 0.], [0., 2., 0.], [0., 0., 2.]];
    let triangles = [[0, 1, 2]];
    let geometry = || lycoris_assets::terrain_shadow::VolumeGeometryInput {
        attached_mesh: Some(&mesh),
        world_positions: &positions,
        triangles: &triangles,
        max_triangles: 1,
    };
    let unchanged_plane = provider.scene.volume(shadow_id)?.projection.plane;
    assert!(
        provider
            .prepare_camera_volume_geometry(shadow_id, &sideways, 0, &cameras, geometry())
            .is_err()
    );
    assert_eq!(
        provider.scene.volume(shadow_id)?.projection.plane,
        unchanged_plane
    );
    cameras.rebuild_detached(active, 0, ScaleFlagMode::ForceInherit, None)?;
    let first =
        provider.prepare_camera_volume_geometry(shadow_id, &sideways, 0, &cameras, geometry())?;
    assert_eq!(first.vertices.len(), 24);
    assert!(first.vertices.iter().flatten().all(|v| v.is_finite()));
    assert_eq!(
        first.projection.manager_light_index,
        sideways.lights[0].index
    );
    cameras.set_local(
        active,
        lycoris_formats::ssf::TransformChannels {
            position: [0., 0., -60.],
            ..channels
        },
    )?;
    assert!(
        provider
            .prepare_camera_volume_geometry(shadow_id, &sideways, 0, &cameras, geometry())
            .is_err()
    );
    cameras.rebuild_detached(active, 0, ScaleFlagMode::ForceInherit, None)?;
    let second =
        provider.prepare_camera_volume_geometry(shadow_id, &sideways, 0, &cameras, geometry())?;
    assert_ne!(
        first.projection.prepared.plane,
        second.projection.prepared.plane
    );
    assert_ne!(first.vertices, second.vertices);
    for generated in [&first, &second] {
        let [nx, ny, nz, d] = generated.projection.prepared.plane;
        for point in &generated.vertices {
            // Every prism vertex belongs to the original cap or lies on the
            // recovered projection plane, including camera-dependent extrusion.
            assert!(
                positions.contains(point)
                    || (nx * point[0] + ny * point[1] + nz * point[2] + d).abs() < 0.001
            );
        }
    }
    let mut over_budget = geometry();
    over_budget.max_triangles = 0;
    assert!(
        provider
            .prepare_camera_volume_geometry(shadow_id, &sideways, 0, &cameras, over_budget)
            .is_err()
    );
    sideways.lights[0].weight = 0.;
    let suppressed =
        provider.prepare_camera_volume_geometry(shadow_id, &sideways, 0, &cameras, geometry())?;
    assert!(suppressed.vertices.is_empty());
    assert!(suppressed.projection.prepared.projection.is_none());
    // Import a second static package without invalidating existing handles.
    let make = |generation, max| {
        StaticTerrainScene::from_tree_with_volumes(
            &tree,
            &[],
            root_state(),
            ScaleFlagMode::ForceInherit,
            generation,
            max,
            &[],
            &[2],
        )
    };
    let mut destination = make(80, 8)?;
    let original = destination.object_id(2)?;
    let imported = make(81, 8)?;
    let old_source_id = imported.object_id(2)?;
    let offset = destination.append_static(imported)?;
    assert_eq!(offset, 3);
    assert!(destination.volume(original).is_ok());
    assert!(destination.volume(old_source_id).is_err());
    let imported_volume = destination.volume(destination.object_id(offset + 2)?)?;
    assert!(destination.flags(imported_volume.caster).is_ok());
    assert_eq!(destination.light_mask(imported_volume.caster)?, 0x80000002);
    let imported_caster = imported_volume.caster;
    let attached = destination.cone_object_from_fps(imported_caster, 0x100, &mesh)?;
    assert_eq!(attached.center, [2., 3., 4.]);
    assert_eq!(attached.radius, 17.5);
    assert!(
        destination
            .cone_object_from_fps(old_source_id, 0x100, &mesh)
            .is_err()
    );
    destination.set_light_mask(imported_caster, 0xFFFFFFFF)?;
    assert_eq!(destination.light_mask(imported_caster)?, 0xFFFFFFFF);
    assert!(destination.set_light_mask(old_source_id, 0).is_err());
    assert!(destination.set_light_mask(original, 0).is_err());
    assert!(
        destination
            .set_light_mask(destination.object_id(0)?, 0)
            .is_err()
    );
    assert_eq!(destination.light_mask(imported_caster)?, 0xFFFFFFFF);
    use lycoris_assets::{
        lights::{BaseParameters, CullingCone, PreparedLight},
        terrain_scene::SceneConeObject,
    };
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
    light.eligibility.group_mask = 2;
    let mut lights = [light];
    destination.update_cone_masks(true, &mut lights, &[attached], 8, |_| {
        Ok(CullingCone {
            position: [0.; 3],
            direction: [0., 1., 0.],
            cosine: 1.,
            sine: 0.,
        })
    })?;
    assert_eq!(destination.light_mask(imported_caster)?, 0xffffffff);
    let cone = CullingCone {
        position: [0.; 3],
        direction: [0., 1., 0.],
        cosine: 1.,
        sine: 0.,
    };
    let bounds = |object, center| SceneConeObject {
        object,
        type_6e: 0x100,
        center,
        radius: 0.,
    };
    destination.set_light_mask(imported_caster, 2)?;
    destination.update_cone_masks(
        true,
        &mut lights,
        &[bounds(imported_caster, [0., 5., 0.])],
        8,
        |_| Ok(cone),
    )?;
    assert_eq!(destination.light_mask(imported_caster)?, 0x102);
    assert_eq!(lights[0].eligibility.group_mask, 0x102);
    // Failure after a valid object must leave both owners' masks unchanged.
    for bad in [
        vec![
            bounds(imported_caster, [5., 0., 0.]),
            bounds(old_source_id, [0.; 3]),
        ],
        vec![
            bounds(imported_caster, [5., 0., 0.]),
            bounds(imported_caster, [0.; 3]),
        ],
        vec![bounds(imported_caster, [f32::NAN; 3])],
    ] {
        assert!(
            destination
                .update_cone_masks(true, &mut lights, &bad, 8, |_| Ok(cone))
                .is_err()
        );
        assert_eq!(destination.light_mask(imported_caster)?, 0x102);
        assert_eq!(lights[0].eligibility.group_mask, 0x102);
    }
    destination.update_cone_masks(
        true,
        &mut lights,
        &[bounds(imported_caster, [5., 0., 0.])],
        8,
        |_| Ok(cone),
    )?;
    assert_eq!(destination.light_mask(imported_caster)?, 2);
    lights[0].culling_angle_degrees = 90.;
    destination.update_owned_cone_masks(
        true,
        &mut lights,
        &[bounds(imported_caster, [5., 5., 0.])],
        8,
    )?;
    assert_eq!(destination.light_mask(imported_caster)?, 0x102);
    lights[0].culling_angle_degrees = 0.;
    destination.update_owned_cone_masks(
        true,
        &mut lights,
        &[bounds(imported_caster, [5., 5., 0.])],
        8,
    )?;
    assert_eq!(destination.light_mask(imported_caster)?, 2);
    let mut spare = make(90, 12)?;
    assert!(spare.append_static(make(90, 12)?).is_err());
    spare.clone_prepared_hierarchy(spare.object_id(1)?)?;
    assert!(spare.append_static(make(91, 12)?).is_err());
    assert!(destination.append_static(make(82, 8)?).is_err()); // total9 exceeds8
    assert!(destination.volume(original).is_ok());
    Ok(())
}

#[test]
fn static_scene_applies_visibility_and_rejects_replaced_scene_ids() -> std::io::Result<()> {
    let mut root = [0u8; 0x90];
    root[14] = 3;
    let mut child = [0u8; 0x90];
    child[15] = 9;
    child[0x14..0x16].copy_from_slice(&0x200u16.to_le_bytes());
    child[0x1c..0x20].copy_from_slice(&8u32.to_le_bytes());
    for offset in [0x20, 0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
        child[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    child[0x34..0x38].copy_from_slice(&5.0f32.to_le_bytes());
    let tree = Tree {
        flags: 0,
        commands: vec![],
        nodes: vec![
            Node {
                offset: 0,
                data: &root,
                name: None,
            },
            Node {
                offset: 0,
                data: &child,
                name: Some(b"RLF_Normal01"),
            },
        ],
    };
    let matrix = [
        [1., 0., 0., 10.],
        [0., 1., 0., 20.],
        [0., 0., 1., 30.],
        [0., 0., 0., 1.],
    ];
    let mut root_visibility = VisibilityNode::plain_hierarchy();
    root_visibility.local = 0.25;
    let make = |generation| {
        StaticTerrainScene::from_tree(
            &tree,
            &[],
            lycoris_assets::terrain_scene::RuntimeRoot {
                visibility: root_visibility,
                local_position: [0., 7., 0.],
                matrices: NodeMatrices {
                    base: matrix,
                    world: matrix,
                },
            },
            ScaleFlagMode::ForceInherit,
            generation,
            3,
            &[1],
        )
    };
    let mut scene = make(7)?;
    let id = scene.attach(1, false, 1.)?;
    assert_eq!(scene.flags(id)? & 0x40, 0x40);
    assert_eq!(scene.world_position(id)?, [15., 20., 30.]);
    assert_eq!(
        scene.bounding_center(id, Some([2., 3., 4.]))?,
        [17., 23., 34.]
    );
    // Missing mesh uses the global sphere; the object's translation is skipped.
    assert_eq!(scene.bounding_center(id, None)?, [0.; 3]);
    let mut culling = matrix;
    culling[2] = [1., 2., 3., 4.];
    assert_eq!(
        scene.bounding_center_depth(id, Some([2., 3., 4.]), &culling)?,
        169.
    );
    assert_eq!(scene.bounding_center_depth(id, None, &culling)?, 4.);
    assert!(scene.bounding_center(id, Some([f32::NAN, 0., 0.])).is_err());
    assert_eq!(scene.top_parent_y(id)?, 7.);
    let landscape = lycoris_formats::rlf::Landscape {
        groups: vec![],
        vertices: &[],
        stand_table: None,
        source: &[],
    };
    let mut terrain = lycoris_assets::landscape::TerrainInstance::new(&landscape)?;
    let mut request = lycoris_assets::landscape::BackgroundQuery {
        point: [1., 99., 3.],
        top_parent_y: None,
        enabled: true,
        max_triangles_per_group: 1,
    };
    assert_eq!(
        terrain
            .query_for_object(request, Some(id), &mut scene)?
            .height,
        7.
    );
    assert_eq!(
        terrain.query_for_object(request, None, &mut scene)?.height,
        99.
    );
    request.enabled = false;
    let result = terrain.query_for_object(request, Some(id), &mut scene)?;
    assert_eq!(result.height, 99.);
    assert!(result.cache_update.is_none());
    assert!(
        terrain
            .query_for_object(request, Some(id), &mut make(8)?)
            .is_err()
    );
    assert!(make(8)?.flags(id).is_err());
    assert!(scene.attach(2, false, 1.).is_err());
    {
        use lycoris_assets::shadow::*;
        let mut parameters = lycoris_formats::ssf::VolumeShadowParameters {
            caster_node: 1,
            flag_91: true,
            height_fade_enabled: false,
            max_shadows: 1,
            projection_mode: 2,
            parameter_98: 1.,
            plane: [0., -1., 0., 2.],
            colour_scale: 1.,
            height_fade_scale: 1.,
            colour_rgb: [0; 3],
        };
        let runtime = ShadowPreparationRuntime {
            plane: PlaneRuntime {
                caster_position: [0., 99., 0.],
                flat_direction_threshold: 0.2,
                probe_y_offset: 0.,
                flat_bias: 1.,
                sideways_distance: SidewaysDistance {
                    object_850: 1.,
                    object_78: 1.,
                    camera_278: 1.,
                },
            },
            shadow_world_position: [0.; 3],
            weight: 1.,
            shared_rate: 1.,
        };
        let mut cache = None;
        {
            let mut provider = lycoris_assets::terrain_shadow::TerrainHeightProvider {
                terrain: &mut terrain,
                scene: &mut scene,
                query_object: Some(id),
                enabled: true,
                max_triangles_per_group: 1,
                cache: &mut cache,
            };
            let prepared = prepare_projection_with_provider(
                &parameters,
                parameters.plane,
                Light::Directional([0., 1., 0.]),
                runtime,
                Some(&mut provider),
            )?;
            assert_eq!(prepared.plane, [0., -1., 0., 8.]);
            assert!(prepared.projection.is_some());
            assert_eq!(provider.cache.as_ref().map(|v| v.height), Some(7.));
            provider.enabled = false;
            assert_eq!(provider.height([0., 42., 0.])?, 42.);
            assert_eq!(provider.cache.as_ref().map(|v| v.height), Some(7.));
        }
        // Scope release models interface removal before terrain/map teardown.
        assert!(
            prepare_projection_with_provider(
                &parameters,
                parameters.plane,
                Light::Directional([1., 0., 0.]),
                runtime,
                None
            )
            .is_err()
        );
        parameters.projection_mode = 0;
        assert_eq!(
            prepare_projection_with_provider(
                &parameters,
                parameters.plane,
                Light::Directional([0., 1., 0.]),
                runtime,
                None
            )?
            .plane,
            parameters.plane
        );
    }
    let first_clone = scene.clone_prepared_hierarchy(id)?;
    assert_eq!(
        scene.world_position(first_clone)?,
        scene.world_position(id)?
    );
    assert_eq!(scene.top_parent_y(first_clone)?, 7.);
    assert_eq!(scene.flags(first_clone)?, scene.flags(id)?);
    assert!(scene.clone_prepared_hierarchy(id).is_err());
    assert!(scene.retire_dynamic_hierarchy(id).is_err());
    scene.retire_dynamic_hierarchy(first_clone)?;
    assert!(scene.flags(first_clone).is_err());
    for _ in 0..32 {
        let replacement = scene.clone_prepared_hierarchy(id)?;
        assert!(scene.flags(first_clone).is_err());
        assert!(scene.world_position(replacement).is_ok());
        scene.retire_dynamic_hierarchy(replacement)?;
    }
    let blank = scene.create_plain_hierarchy()?;
    assert_eq!(scene.world_position(blank)?, [0.; 3]);
    assert_eq!(scene.top_parent_y(blank)?, 0.);
    assert_eq!(scene.flags(blank)?, 0x10);
    assert!(scene.flags(first_clone).is_err());
    assert!(scene.create_plain_hierarchy().is_err());
    scene.retire_dynamic_hierarchy(blank)?;
    let replacement = scene.create_plain_hierarchy()?;
    assert!(scene.flags(blank).is_err());
    assert_eq!(scene.world_position(replacement)?, [0.; 3]);
    scene.retire_dynamic_hierarchy(replacement)?;
    Ok(())
}

/// CreateTree USA 23A800 (CLodGroup, category 1 type 7) and 23B3A8 (type-8
/// member, light mask stored at 23B888) as on map 20, plus a type-10 emitter
/// (23C0C8) whose payload byte +0x2c (23C210) sets object flag 4.
#[test]
fn lod_members_and_emitters_load_with_their_package() -> std::io::Result<()> {
    use lycoris_formats::chain::Segment;
    let mut root = [0u8; 0x90];
    root[14] = 3;
    let record = |category: u8, node_type: u8, parent: i32| {
        let mut bytes = [0u8; 0x90];
        bytes[4..8].copy_from_slice(&parent.to_le_bytes());
        bytes[14] = category;
        bytes[15] = node_type;
        bytes[0x10..0x14].copy_from_slice(&0x41u32.to_le_bytes());
        bytes[0x14..0x16].copy_from_slice(&0x3ffu16.to_le_bytes());
        for offset in [0x20, 0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
            bytes[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        bytes
    };
    let group = record(1, 7, 0);
    let member = record(2, 8, 1);
    let mut emitter = record(0, 10, 0);
    emitter[8..12].copy_from_slice(&0x40u32.to_le_bytes());
    let mut package = [0u8; 0x80];
    package[0x40 + 0x10 + 0x2c] = 1;
    let segments = [Segment {
        magic: *b"XXXX",
        offset: 0x40,
        previous_size: 0,
        next_delta: 0,
        data: &package[0x40..],
    }];
    let tree = Tree {
        flags: 0,
        commands: vec![],
        nodes: [&root, &group, &member, &emitter]
            .into_iter()
            .map(|data| Node {
                offset: 0,
                data: &data[..],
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
    let scene = StaticTerrainScene::from_tree(
        &tree,
        &segments,
        lycoris_assets::terrain_scene::RuntimeRoot {
            visibility: VisibilityNode::plain_hierarchy(),
            local_position: [0.; 3],
            matrices: NodeMatrices {
                base: identity,
                world: identity,
            },
        },
        ScaleFlagMode::ForceInherit,
        1,
        4,
        &[2, 3],
    )?;
    assert_eq!(scene.light_mask(scene.object_id(2)?)?, 0x41);
    assert!(scene.light_mask(scene.object_id(1)?).is_err());
    assert_eq!(scene.flags(scene.object_id(1)?)?, 0x10);
    assert_eq!(scene.flags(scene.object_id(3)?)?, 0x10 | 4);
    Ok(())
}
