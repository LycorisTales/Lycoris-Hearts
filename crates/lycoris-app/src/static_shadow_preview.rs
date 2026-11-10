//! Explicit static integration profile, not event placement or runtime controls.
use lycoris_assets::{
    camera::CameraProjectionState,
    camera_store::{CameraInstance, CameraStore, CameraTarget},
    terrain_scene::{RuntimeRoot, StaticTerrainScene},
    terrain_shadow::{
        BoundVolumeInstance, PreparedVolumeDraw, TerrainHeightProvider, VolumeManagerInputs,
    },
    transform::{NodeMatrices, ScaleFlagMode},
    visibility::VisibilityNode,
};
use lycoris_formats::{chain, model, ssf};
use std::io;

pub fn prepare(
    model_data: &[u8],
    map_data: &[u8],
    terrain_data: &[u8],
    attachment: lycoris_assets::assembly::AttachmentSource,
    model_position: [f32; 3],
    camera_request: Option<[u32; 2]>,
) -> io::Result<Vec<PreparedVolumeDraw>> {
    let identity = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let matrices = NodeMatrices {
        base: identity,
        world: identity,
    };
    let mode = ScaleFlagMode::ForceInherit;
    let model_root = lycoris_assets::transform::translated_root(model_position)?;
    let segments = chain::segments(model_data, 65536)?;
    let instances = lycoris_assets::assembly::prepare(
        &segments,
        model_root,
        mode,
        model::Limits {
            records: 65536,
            vertices: 1_000_000,
            triangles: 1_000_000,
        },
    )?;
    let instance = instances
        .iter()
        .find(|i| i.attachment == Some(attachment))
        .ok_or_else(|| io::Error::other("volume preview attachment missing"))?;
    let tree = ssf::parse(
        segments
            .get(attachment.tree_segment)
            .ok_or_else(|| io::Error::other("volume tree missing"))?,
        65536,
        65536,
    )?;
    let ordinary: Vec<_> = instances
        .iter()
        .filter(|instance| {
            instance.shadow_flags == 0
                && instance
                    .attachment
                    .is_some_and(|source| source.tree_segment == attachment.tree_segment)
        })
        .collect();
    let required: Vec<_> = ordinary
        .iter()
        .filter_map(|instance| instance.attachment.map(|source| source.node))
        .collect();
    let mut scene = StaticTerrainScene::from_tree_with_volumes(
        &tree,
        &segments,
        RuntimeRoot {
            visibility: VisibilityNode::plain_hierarchy(),
            local_position: model_position,
            matrices: model_root,
        },
        mode,
        1,
        65536,
        &required,
        &[attachment.node],
    )?;
    let bound = BoundVolumeInstance::bind(instance, &segments, &scene)?;
    let mut renderers = Vec::new();
    renderers
        .try_reserve_exact(ordinary.len())
        .map_err(io::Error::other)?;
    for instance in ordinary {
        renderers.push(lycoris_assets::assembly::BoundRenderer::bind(
            instance, &segments, &scene, 0,
        )?);
    }
    let map_segments = chain::segments(map_data, 65536)?;
    let landscape = lycoris_formats::rlf::parse(terrain_data, 255, 1_000_000)?;
    let mut terrain = lycoris_assets::landscape::TerrainInstance::new(&landscape)?;
    if map_segments.iter().filter(|s| s.magic == *b"FSS\0").count() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "terrain preview requires one map handler tree",
        ));
    }
    let channels = ssf::TransformChannels {
        rotation: [0., 0., 0., 1.],
        position: [0.; 3],
        scale: [1.; 3],
    };
    let mut cameras = CameraStore::new(
        1,
        65536,
        CameraInstance {
            projection: CameraProjectionState::background_defaults(640, 448),
            parent: None,
            target: CameraTarget::None,
            local: channels,
            pivot: channels,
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
            world: Some(identity),
        },
    )?;
    let mut lights = Vec::new();
    for (tree_segment, segment) in map_segments
        .iter()
        .enumerate()
        .filter(|(_, s)| s.magic == *b"FSS\0")
    {
        let tree = ssf::parse(segment, 65536, 65536)?;
        use lycoris_assets::landscape::{AttachmentUpdate, SceneObjectName, attachment_update};
        let mut names = Vec::new();
        names
            .try_reserve_exact(tree.nodes.len())
            .map_err(io::Error::other)?;
        names.extend(tree.nodes.iter().map(|node| SceneObjectName {
            present: true,
            name: node.name,
        }));
        let mut required = Vec::new();
        required
            .try_reserve_exact(landscape.groups.len())
            .map_err(io::Error::other)?;
        for group in &landscape.groups {
            if let AttachmentUpdate::Attach { object_index, .. } =
                attachment_update(group.flags, group.id, Some(&names), 65536)?
            {
                required.push(object_index);
            }
        }
        let terrain_matches = required.len();
        let mut map_renderers = Vec::new();
        for (node_index, node) in tree.nodes.iter().enumerate() {
            if matches!(node.category(), 0 | 2)
                && node.node_type() == 1
                && node.shadow_flags()? == 0
                && !node.suppresses_spf_attach()?
            {
                map_renderers.try_reserve(1).map_err(io::Error::other)?;
                required.try_reserve(1).map_err(io::Error::other)?;
                map_renderers.push(lycoris_assets::assembly::AttachmentSource {
                    tree_segment,
                    node: node_index,
                });
                required.push(node_index);
            }
        }
        let map_cameras = lycoris_assets::camera::bind(&tree, &map_segments, 65536)?;
        if camera_request.is_some() {
            required
                .try_reserve_exact(map_cameras.len() * 2)
                .map_err(io::Error::other)?;
            for camera in &map_cameras {
                if let Some(target) = camera.target_node {
                    required.push(target);
                }
                let parent = tree.nodes[camera.node_index].parent()?;
                if parent >= 0 && (parent as usize) < camera.node_index {
                    required.push(parent as usize);
                }
            }
        }
        let map_scene = StaticTerrainScene::from_tree(
            &tree,
            &map_segments,
            RuntimeRoot {
                visibility: VisibilityNode::plain_hierarchy(),
                local_position: [0.; 3],
                matrices,
            },
            mode,
            2,
            65536,
            &required,
        )?;
        let offset = scene.append_static(map_scene)?;
        renderers
            .try_reserve(map_renderers.len())
            .map_err(io::Error::other)?;
        for source in map_renderers {
            renderers.push(lycoris_assets::assembly::BoundRenderer::bind_source(
                source,
                &map_segments,
                &scene,
                offset,
            )?);
        }
        if let Some([kind, number]) = camera_request {
            let mut camera_handlers = Vec::new();
            camera_handlers
                .try_reserve_exact(tree.nodes.len())
                .map_err(io::Error::other)?;
            camera_handlers.resize(tree.nodes.len(), None);
            for camera in &map_cameras {
                camera_handlers[camera.node_index] = Some(cameras.load_imported_scene_camera(
                    &tree,
                    camera.node_index,
                    &camera.record,
                    &scene,
                    offset,
                )?);
            }
            let selected = cameras.select_from_scene(
                Some((&tree, &camera_handlers)),
                kind,
                number,
                lycoris_assets::camera_store::SelectionControls {
                    aperture: 2.8,
                    focus_distance: 1000.,
                    flag_3de: 1,
                    flag_3e0: 0,
                    flag_3e1: 0,
                },
            )?;
            let node = camera_handlers.iter().position(|&id| id == Some(selected));
            let flags = node
                .map(|i| tree.nodes[i].authored_render_flags())
                .transpose()?
                .unwrap_or(0);
            cameras.rebuild_from_scene(selected, flags, mode, &mut scene)?;
            println!(
                "Culling camera request {kind}/{number}: map node {node:?}, fallback={}",
                selected == cameras.fallback()
            );
        }
        let mut handlers = Vec::new();
        handlers
            .try_reserve_exact(offset + names.len())
            .map_err(io::Error::other)?;
        handlers.resize_with(offset, || SceneObjectName {
            present: false,
            name: None,
        });
        handlers.extend(names);
        terrain.bind(Some(&handlers), 65536, &mut scene)?;
        println!(
            "Terrain preview: {} authored group matches bound through imported map objects",
            terrain_matches
        );
        let worlds =
            lycoris_assets::lights::evaluate_tree(&tree, &map_segments, matrices, mode, 65536)?;
        for light in lycoris_assets::lights::bind(&tree, &map_segments, 65536)? {
            if lights.len() >= 65536 {
                return Err(io::Error::other("preview light budget"));
            }
            let world = worlds[light.node_index]
                .ok_or_else(|| io::Error::other("preview light pose missing"))?
                .world;
            lights.try_reserve(1).map_err(io::Error::other)?;
            lights.push(lycoris_assets::lights::PreparedLight::from_loaded_record(
                &light.record,
                lycoris_assets::lights::BaseParameters::from_world(&world)?,
            )?);
        }
    }
    let controls = VolumeManagerInputs::initial(65536);
    if let Some(camera) = cameras.prepare_active_culling()? {
        let mut prepared = Vec::new();
        prepared
            .try_reserve_exact(renderers.len())
            .map_err(io::Error::other)?;
        for renderer in &renderers {
            // ObjectManager ctor2087A8/2087CC initializes facing range to0.25.
            let (id, result) = renderer.prepare_frustum(&scene, Some(&camera), 0.25)?;
            if matches!(
                &result,
                lycoris_assets::camera::ObjectFrustumPreparation::Sphere { .. }
            ) {
                // Explicit static profile: zeroed allocation and manager toggle.
                scene.initialize_renderer_colour(id, 0, 0)?;
            }
            prepared.push((id, result));
        }
        let candidates = scene.publish_frustum_preparations(&prepared, 65536)?;
        if let Some(fog) = cameras.prepare_active_fog()? {
            scene.publish_frustum_fog(&prepared, &fog, 65536)?;
        }
        for (renderer, (_, result)) in renderers.iter().zip(&prepared) {
            if matches!(
                result,
                lycoris_assets::camera::ObjectFrustumPreparation::Sphere { .. }
            ) {
                renderer.refresh_transparency(&mut scene)?;
            }
        }
        println!(
            "Static frustum culling: {} bound renderers, {} candidates",
            renderers.len(),
            candidates.len()
        );
    }
    let mut culling_objects = Vec::new();
    culling_objects
        .try_reserve_exact(renderers.len())
        .map_err(io::Error::other)?;
    for renderer in &renderers {
        culling_objects.push(renderer.cone_object(&scene, 0x100)?);
    }
    scene.update_owned_cone_masks(controls.cone_culling, &mut lights, &culling_objects, 65536)?;
    println!(
        "Static cone culling: {} bound model/map renderers",
        culling_objects.len()
    );
    let mut cache = None;
    let mut provider = TerrainHeightProvider {
        terrain: &mut terrain,
        scene: &mut scene,
        query_object: None,
        enabled: true,
        max_triangles_per_group: 1_000_000,
        cache: &mut cache,
    };
    let caster = provider
        .scene
        .volume(provider.scene.object_id(attachment.node)?)?
        .caster;
    println!(
        "Loaded caster light mask: {:#010x}",
        provider.scene.light_mask(caster)?
    );
    let selection = provider.prepare_bound_scene_lighting(&bound, &lights, controls)?;
    let mut draws = Vec::new();
    draws
        .try_reserve_exact(selection.lights.len())
        .map_err(io::Error::other)?;
    for row in 0..selection.lights.len() {
        if let Some(draw) =
            provider.prepare_bound_volume_draw(&bound, &selection, row, &cameras, 1_000_000)?
        {
            draws.push(draw);
        }
    }
    println!(
        "Static volume preview: {} loaded lights, {} terrain groups, {} draw packets; identity map root, explicit model/camera request, 640x448 basis, loaded caster mask, bound terrain attachments, explicit volume class",
        lights.len(),
        landscape.groups.len(),
        draws.len()
    );
    Ok(draws)
}
