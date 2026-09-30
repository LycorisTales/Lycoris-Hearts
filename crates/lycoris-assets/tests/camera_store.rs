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
#[ignore = "requires LYCORIS_CAMERA_SOURCE pointing to immutable USA source"]
fn real_bound_volume_uses_owned_camera_and_rejects_replacement_scene() -> std::io::Result<()> {
    use lycoris_assets::{
        terrain_scene::{RuntimeRoot, StaticTerrainScene},
        terrain_shadow::{BoundVolumeInstance, TerrainHeightProvider},
        transform::{NodeMatrices, ScaleFlagMode},
        visibility::VisibilityNode,
    };
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let path = std::env::var_os("LYCORIS_CAMERA_SOURCE")
        .ok_or_else(|| std::io::Error::other("missing source"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let data = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize)
        .read(&"1585#0.1/1~0".parse()?)?;
    let segments = lycoris_formats::chain::segments(&data, 65536)?;
    let mode = ScaleFlagMode::ForceInherit;
    let matrices = NodeMatrices {
        base: world(),
        world: world(),
    };
    let instances = lycoris_assets::assembly::prepare(
        &segments,
        matrices,
        mode,
        lycoris_formats::model::Limits {
            records: 65536,
            vertices: 1_000_000,
            triangles: 1_000_000,
        },
    )?;
    let instance = instances
        .iter()
        .find(|i| {
            i.attachment
                == Some(lycoris_assets::assembly::AttachmentSource {
                    tree_segment: 5,
                    node: 72,
                })
        })
        .ok_or_else(|| std::io::Error::other("fixture shadow missing"))?;
    let tree = lycoris_formats::ssf::parse(&segments[5], 65536, 65536)?;
    let root = || RuntimeRoot {
        visibility: VisibilityNode::plain_hierarchy(),
        local_position: [0.; 3],
        matrices,
    };
    let mut scene =
        StaticTerrainScene::from_tree_with_volumes(&tree, root(), mode, 50, 65536, &[], &[72])?;
    let mut replacement =
        StaticTerrainScene::from_tree_with_volumes(&tree, root(), mode, 51, 65536, &[], &[72])?;
    let bound = BoundVolumeInstance::bind(instance, &segments, &scene)?;
    let caster_instance = instances
        .iter()
        .find(|i| {
            i.attachment
                == Some(lycoris_assets::assembly::AttachmentSource {
                    tree_segment: 5,
                    node: 69,
                })
        })
        .ok_or_else(|| std::io::Error::other("fixture caster missing"))?;
    let renderer =
        lycoris_assets::assembly::BoundRenderer::bind(caster_instance, &segments, &scene, 0)?;
    let sphere = renderer.cone_object(&scene, 0x100)?;
    assert!(sphere.radius.is_finite() && sphere.radius > 0.);
    assert!(sphere.center.into_iter().all(f32::is_finite));
    assert!(renderer.cone_object(&replacement, 0x100).is_err());
    assert!(renderer.prepare_frustum(&replacement, None, 0.25).is_err());
    let (_, no_camera) = renderer.prepare_frustum(&scene, None, 0.25)?;
    assert!(matches!(
        no_camera,
        lycoris_assets::camera::ObjectFrustumPreparation::Rejected
            | lycoris_assets::camera::ObjectFrustumPreparation::Skipped
    ));
    assert!(lycoris_assets::assembly::BoundRenderer::bind(instance, &segments, &scene, 0).is_err());
    assert!(
        lycoris_assets::assembly::BoundRenderer::bind(
            caster_instance,
            &segments,
            &scene,
            usize::MAX
        )
        .is_err()
    );
    let mut map_vfs = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let landscape_data = map_vfs.read(&"960/5~0".parse()?)?;
    let landscape = lycoris_formats::rlf::parse(&landscape_data, 255, 1_000_000)?;
    let map_data = map_vfs.read(&"960/3~0".parse()?)?;
    let map_segments = lycoris_formats::chain::segments(&map_data, 65536)?;
    let mut lights = Vec::new();
    for segment in map_segments.iter().filter(|s| s.magic == *b"FSS\0") {
        let map_tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
        let worlds =
            lycoris_assets::lights::evaluate_tree(&map_tree, &map_segments, matrices, mode, 65536)?;
        for light in lycoris_assets::lights::bind(&map_tree, &map_segments, 65536)? {
            let world = worlds[light.node_index]
                .ok_or_else(|| std::io::Error::other("map light pose missing"))?
                .world;
            lights.push(lycoris_assets::lights::PreparedLight::from_loaded_record(
                &light.record,
                lycoris_assets::lights::BaseParameters::from_world(&world)?,
            )?);
        }
    }
    let mut terrain = lycoris_assets::landscape::TerrainInstance::new(&landscape)?;
    let mut cache = None;
    let mut provider = TerrainHeightProvider {
        terrain: &mut terrain,
        scene: &mut scene,
        query_object: None,
        enabled: true,
        max_triangles_per_group: 1_000_000,
        cache: &mut cache,
    };
    let cameras = CameraStore::new(50, 1, camera())?;
    // Explicit comparison light; real RLF retains authored origins with no runtime attachments.
    let selection = lycoris_assets::lights::PreparedShadowLights {
        lights: vec![lycoris_assets::lights::SelectedShadowLight {
            index: 2,
            weight: 1.,
            projection: lycoris_assets::shadow::Light::Directional([0., 1., 0.]),
        }],
        shared_rate: 1.,
    };
    assert!(
        provider
            .prepare_bound_camera_volume(&bound, &selection, 0, &cameras, 37)
            .is_err()
    );
    let result = provider.prepare_bound_camera_volume(&bound, &selection, 0, &cameras, 38)?;
    assert_eq!(result.vertices.len(), 912);
    assert_eq!(result.projection.manager_light_index, 2);
    assert!(result.vertices.iter().flatten().all(|v| v.is_finite()));
    let selected = provider.prepare_bound_volume_lighting(
        &bound,
        &lights,
        lycoris_assets::terrain_shadow::VolumeLightingInputs {
            caster_mask: u32::MAX,
            hemisphere: false,
            max_manager_lights: 65536,
            global_shadow_limit: 4,
            base_shadow_rate: 1.,
        },
    )?;
    println!(
        "Loaded map754: {} lights, {} terrain groups, {} selected volume rows",
        lights.len(),
        landscape.groups.len(),
        selected.lights.len()
    );
    assert_eq!(lights.len(), 2);
    assert_eq!(landscape.groups.len(), 5);
    assert_eq!(selected.lights.len(), 1);
    assert_eq!(selected.lights[0].index, 1);
    for row in 0..selected.lights.len() {
        let draw = provider
            .prepare_bound_volume_draw(&bound, &selected, row, &cameras, 38)?
            .ok_or_else(|| std::io::Error::other("loaded light unexpectedly suppressed"))?;
        assert_eq!(draw.rgb, [19, 51, 43]);
        assert_eq!(
            draw.alpha,
            lycoris_assets::shadow::resolve_alpha(
                provider
                    .scene
                    .volume(provider.scene.object_id(72)?)?
                    .projection
                    .colour_rate
            )?
        );
        let actual = draw.geometry;
        assert!(actual.vertices.iter().flatten().all(|v| v.is_finite()));
        assert_eq!(actual.vertices.len(), 912);
        println!(
            "Selected row {row}, manager {}, volume vertices {}",
            actual.projection.manager_light_index,
            actual.vertices.len()
        );
    }
    let shadow = provider.scene.object_id(72)?;
    let plane = provider.scene.volume(shadow)?.projection.plane;
    provider.scene.apply_volume_projection(
        shadow,
        &lycoris_assets::shadow::PreparedProjection {
            plane,
            colour_rate: lycoris_assets::shadow::ColourRateUpdate::Set(0.25),
            projection: None,
        },
    )?;
    let controls = lycoris_assets::terrain_shadow::VolumeManagerInputs::initial(65536);
    assert!(!controls.hemisphere);
    assert!(controls.cone_culling);
    assert_eq!(controls.global_shadow_limit, 4);
    let retained = provider.prepare_bound_scene_lighting(&bound, &lights, controls)?;
    assert_eq!(retained.shared_rate, 0.25);
    assert!(!retained.lights.is_empty());
    let caster = provider.scene.volume(shadow)?.caster;
    let original_mask = provider.scene.light_mask(caster)?;
    provider.scene.set_light_mask(caster, 0)?;
    let excluded = provider.prepare_bound_scene_lighting(
        &bound,
        &lights,
        lycoris_assets::terrain_shadow::VolumeManagerInputs::initial(65536),
    )?;
    assert!(excluded.lights.is_empty());
    provider.scene.set_light_mask(caster, original_mask)?;
    let restored = provider.prepare_bound_scene_lighting(
        &bound,
        &lights,
        lycoris_assets::terrain_shadow::VolumeManagerInputs::initial(65536),
    )?;
    assert_eq!(restored.lights.len(), retained.lights.len());
    assert_eq!(restored.shared_rate, retained.shared_rate);
    provider.scene = &mut replacement;
    assert!(provider.scene.set_light_mask(caster, 0).is_err());
    assert!(
        provider
            .prepare_bound_camera_volume(&bound, &selection, 0, &cameras, 38)
            .is_err()
    );
    source.validate_revision(&revision)?;
    Ok(())
}

/// Local source evidence only: no game assets are distributed with this test.
#[test]
#[ignore = "requires LYCORIS_CAMERA_SOURCE pointing to immutable USA source"]
fn real_scene_camera_loading_selection_and_target_ownership() -> std::io::Result<()> {
    use lycoris_assets::{
        terrain_scene::{RuntimeRoot, StaticTerrainScene},
        transform::{NodeMatrices, ScaleFlagMode},
        visibility::VisibilityNode,
    };
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let path = std::env::var_os("LYCORIS_CAMERA_SOURCE").ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "LYCORIS_CAMERA_SOURCE missing",
        )
    })?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let mut vfs = lycoris_formats::vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    for (address, expected_cameras) in [("212/3~0", 2), ("960/3~0", 3)] {
        let data = vfs.read(&address.parse()?)?;
        let segments = lycoris_formats::chain::segments(&data, 65536)?;
        let mut count = 0;
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
            let bound = lycoris_assets::camera::bind(&tree, &segments, 65536)?;
            let mut required = Vec::new();
            for binding in &bound {
                if let Some(target) = binding.target_node {
                    required.push(target);
                }
                let parent = tree.nodes[binding.node_index].parent()?;
                if parent >= 0 && (parent as usize) < binding.node_index {
                    required.push(parent as usize);
                }
            }
            let root = || RuntimeRoot {
                visibility: VisibilityNode::plain_hierarchy(),
                local_position: [0.; 3],
                matrices: NodeMatrices {
                    base: world(),
                    world: world(),
                },
            };
            let mode = ScaleFlagMode::ForceInherit;
            let mut scene =
                StaticTerrainScene::from_tree(&tree, root(), mode, 40, 65536, &required)?;
            let mut replacement =
                StaticTerrainScene::from_tree(&tree, root(), mode, 41, 65536, &required)?;
            let mut combined = StaticTerrainScene::from_tree(&tree, root(), mode, 39, 65536, &[])?;
            let offset = combined.append_static(scene)?;
            scene = combined;
            // Explicit test basis/control state; this does not claim full background initialization.
            let mut store = CameraStore::new(40, bound.len() + 1, camera())?;
            let mut handlers = vec![None; tree.nodes.len()];
            for binding in &bound {
                assert!(
                    store
                        .load_imported_scene_camera(
                            &tree,
                            binding.node_index,
                            &binding.record,
                            &scene,
                            usize::MAX
                        )
                        .is_err()
                );
                let id = store.load_imported_scene_camera(
                    &tree,
                    binding.node_index,
                    &binding.record,
                    &scene,
                    offset,
                )?;
                handlers[binding.node_index] = Some(id);
            }
            for binding in &bound {
                let id = handlers[binding.node_index]
                    .ok_or_else(|| std::io::Error::other("missing loaded handler"))?;
                let node = &tree.nodes[binding.node_index];
                let found = lycoris_assets::camera::search_camera(&tree, &handlers, node.name)?;
                assert_eq!(found, Some(id));
                store.select(found, controls())?;
                let result = store.rebuild_from_scene(
                    id,
                    node.authored_render_flags()?,
                    mode,
                    &mut scene,
                )?;
                let prepared = store
                    .prepare_active()?
                    .ok_or_else(|| std::io::Error::other("missing selected camera"))?;
                assert!(prepared.scale_278 > 0.);
                assert!(result.world.iter().flatten().all(|f| f.is_finite()));
                // A replacement scene cannot reinterpret the previous target IDs.
                assert!(
                    store
                        .rebuild_from_scene(id, 0, mode, &mut replacement)
                        .is_err()
                );
                assert!(store.prepare_active().is_err());
                store.rebuild_from_scene(id, node.authored_render_flags()?, mode, &mut scene)?;
                println!(
                    "{address} camera {} target {:?}: scale278={}",
                    binding.node_index, binding.target_node, prepared.scale_278
                );
                count += 1;
            }
        }
        assert_eq!(count, expected_cameras);
    }
    source.validate_revision(&revision)?;
    Ok(())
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
