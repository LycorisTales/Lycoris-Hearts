//! Real combat snapshots through the ordinary application renderer.
//! The declared encounter matches the CPU acceptance test: every resource,
//! action, camera, window and return path is loaded from the original USA source.
use super::*;
use lycoris_engine::{
    combat::runtime::BattlePhase,
    flags::EventFlags,
    game_state::ReturnLocation,
    pad::{CIRCLE, CROSS, Ps2PadState},
    rng::EngineRandom,
    session::{
        DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
        PreparedIdentity, SessionOptions,
    },
    world::EventAssets,
};
use lycoris_session_assets::SourceAssets;
use std::path::Path;

// Use a normal field initializer for visible return acceptance. Fresh R1's
// map754 belongs to the opening story event and can legitimately retain black
// while that event owns the fade, even after the field task is ready.
const STARTING_FIELD_MAP: u16 = 163;

fn command(words: &mut Vec<u32>, opcode: u8, argument: u8, operands: &[u32]) {
    words.push(u32::from(opcode) | ((operands.len() as u32) << 8) | (u32::from(argument) << 16));
    words.extend_from_slice(operands);
}

fn scenario() -> Arc<[u8]> {
    outcome_scenario([2, 3, 6])
}

fn outcome_scenario(finish: [u8; 3]) -> Arc<[u8]> {
    let mut words = vec![0x0144_5645, 0, 0];
    // Complete the untouched field initializer before the declared encounter.
    command(&mut words, 0x04, 0x83, &[0]);
    command(&mut words, 0x03, 0, &[9]);
    // Supplied capture's arena241, with the original level1 Bitty Ant1008.
    // This declared encounter suits fresh R1 Jack and keeps native victory,
    // defeat and escape observable without modifying any combat state.
    let codes = u32::from(finish[0]) | (u32::from(finish[1]) << 8) | (u32::from(finish[2]) << 16);
    let mut settings = vec![241 | (1 << 16), 0, codes];
    settings.extend(finish.into_iter().filter(|code| *code != 0).map(|_| 0));
    settings.extend_from_slice(&[1, 0, 0]);
    command(&mut words, 0x16, 0, &settings);
    command(&mut words, 0x17, 1, &[1, 150, 0, 0x10]);
    // Command17's second placement word bits16..23 select MODEL3, which
    // matches Bitty Ant's sole battle animation alias00C0 (kind3/list1).
    command(&mut words, 0x17, 1, &[1008, 151, 3 << 16, 0x11]);
    // Ordinary mode2 exercises the live native BattleIn capture and fade as
    // well as fighter rendering, Results and the field's own return fade.
    command(&mut words, 0x0a, 2, &[]);
    command(&mut words, 0, 0, &[]);
    words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}

fn start() -> io::Result<PlaybackSession> {
    start_outcome(scenario(), None, false)
}

/// The scenario declares its starting persistent loadout before session entry.
/// Every action and outcome thereafter runs through production owners.
fn start_outcome(
    entry: Arc<[u8]>,
    jack_hp: Option<i32>,
    flee_balls: bool,
) -> io::Result<PlaybackSession> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let path = Path::new(&path);
    let (mut assets, build, revision) = SourceAssets::open(path)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_map_for_script(u32::from(STARTING_FIELD_MAP), || false)?;
    let pose = assets
        .map_stand_position(u32::from(STARTING_FIELD_MAP), 1)?
        .filter(|pose| !pose.empty)
        .ok_or_else(|| io::Error::other("USA field163 stand1 is absent"))?;
    assert_eq!(pose.authored, [-43.0, -3.0, -302.0]);
    let (mut seed, report) = assets.session_initializer_assets()?.fresh_r1_executed()?;
    assert!(report.finished);
    let ready = seed.ready_mut().unwrap();
    let position = [pose.authored[0], pose.authored[1], pose.authored[2], 1.0];
    let posture = [pose.rotation[0], pose.rotation[1], pose.rotation[2], 1.0];
    let returned = ReturnLocation {
        map: u32::from(STARTING_FIELD_MAP),
        position: pose.authored.map(|value| value as i32),
    };
    ready.entry.active_map = Some(returned.map);
    ready.entry.return_location = Some(returned);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.entry.hero_posture = posture.map(f32::to_bits);
    let state = &mut ready.state;
    state.config.set_current_character(1);
    state.config.set_party([1, 0, 0, 0, 0]);
    state.config.set_field_map_and_stand(STARTING_FIELD_MAP, 1);
    state.config.set_return_location(returned);
    state.config.set_hero_position(position);
    state.config.set_hero_posture(posture);
    // Enter the declared event through native CGame startup, which owns the
    // application pause inputs and installs real field/camp tasks first.
    state.config.set_startup_script(500, 1);
    if let Some(hp) = jack_hp {
        state.people.get_mut(1).unwrap().prefix_mut()[..4].copy_from_slice(&hp.to_le_bytes());
    }
    if flee_balls {
        // Item866's USA parameter row is Flee Ball (SE907A), not a test-only
        // escape operation. Keep multiple charges for its native RNG refusal.
        let items = lycoris_formats::item_parameters::ItemParameters::parse(
            &ready.resources.item_parameters,
            1024,
        )?;
        assert_eq!(
            state
                .people
                .get_mut(1)
                .unwrap()
                .inventory
                .set_possession_item(&items, 866, 8)?,
            0
        );
    }
    let mut prepared = PreparedEvent::discover_with_files(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: 500,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        entry,
        DiscoveryLimits::default(),
        |entry| match (entry.map, entry.mode) {
            (map, 3) => {
                assets.map_script(map.unwrap_or(u32::from(STARTING_FIELD_MAP)), entry.script)
            }
            (_, 1) => assets.event_script(entry.file.unwrap_or(500), entry.script),
            _ => Ok(None),
        },
    )?;
    prepared.add_map_dependency(241);
    prepared.add_map_dependency(u32::from(STARTING_FIELD_MAP));
    assets.prepare_script_resource_metadata()?;
    assets.prewarm(&prepared.dependencies, || false)?;
    let mut options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(17),
    );
    options.policy.accuracy = lycoris_engine::accuracy::AccuracyPolicy::Strict;
    options.policy.preload_trigger_map = false;
    options.policy.message_auto_advance = true;
    options.policy.window_auto_confirm = Some(30);
    options.checkpoints.interval = 60;
    let session = PlaybackSession::start_field(prepared, Box::new(assets), options, &seed)?;
    assert!(session.world().application.installed);
    assert!(session.world().global_visual.source_qualified_host_aa());
    assert!(!session.world().global_visual.source_qualified_video());
    Ok(session)
}

struct SourceLoader(Arc<LoadingService>);
impl Drop for SourceLoader {
    fn drop(&mut self) {
        self.0.close();
    }
}

fn gpu() -> Result<egui_wgpu::RenderState, Box<dyn std::error::Error>> {
    use egui_wgpu::wgpu;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    eprintln!("COMBAT_GPU adapter={:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let renderer =
        egui_wgpu::Renderer::new(&device, wgpu::TextureFormat::Rgba8Unorm, Default::default());
    Ok(egui_wgpu::RenderState {
        adapter,
        available_adapters: Vec::new(),
        instance,
        device,
        queue,
        target_format: wgpu::TextureFormat::Rgba8Unorm,
        renderer: Arc::new(egui::epaint::mutex::RwLock::new(renderer)),
        surface_config: egui_wgpu::SurfaceConfig::LOW_LATENCY,
    })
}

fn map_light_diagnostics(map: &crate::playback::MapPlacement) -> Option<serde_json::Value> {
    let bindings = map.lights()?;
    let rows: Vec<_> = bindings
        .prepared
        .iter()
        .enumerate()
        .map(|(index, light)| {
            let source = bindings.lights.get(index);
            serde_json::json!({
                "manager_index": index,
                "name": source.and_then(|source| source.name.as_deref()),
                "node": source.map(|source| source.node_index),
                "kind": light.kind,
                "active": light.eligibility.active,
                "group_mask": light.eligibility.group_mask,
                "additional_only": light.eligibility.additional_only,
                "additional_enabled": light.eligibility.additional_enabled,
                "guaranteed": light.guaranteed,
                "intensity": light.intensity,
                "shadow_weight_scale": light.shadow_weight_scale,
                "casts_shadow": light.casts_shadow,
                "require_above": light.require_above,
                "position": light.base.position,
                "direction": light.base.direction,
            })
        })
        .collect();
    Some(serde_json::json!({
        "source": bindings.source,
        "ambient": bindings.ambient,
        "ambient_source": bindings.ambient_source.name(),
        "hemisphere": bindings.hemisphere.is_some(),
        "manager_colour_rate": bindings.manager_340,
        "renderer_colour_rate": bindings.renderer_580,
        "max_manager_lights": bindings.max_manager_lights,
        "rows": rows,
    }))
}

fn diagnostic_point_bounds(points: &[[f32; 3]]) -> io::Result<Option<[[f32; 3]; 2]>> {
    let Some(first) = points.first().copied() else {
        return Ok(None);
    };
    let mut bounds = [first; 2];
    for point in points {
        if !point.iter().all(|value| value.is_finite()) {
            return Err(io::Error::other("Ant diagnostic found nonfinite geometry"));
        }
        for lane in 0..3 {
            bounds[0][lane] = bounds[0][lane].min(point[lane]);
            bounds[1][lane] = bounds[1][lane].max(point[lane]);
        }
    }
    Ok(Some(bounds))
}

/// Inspect the same selected package, published pose and skinned world vertices
/// used by ScenePass. This does not mutate the live scene or advance a Run.
fn ant_geometry_diagnostics(
    packet: &crate::playback::FramePacket,
    placement: &crate::playback::ScenePlacement,
) -> io::Result<Option<serde_json::Value>> {
    use lycoris_formats::{chain, model, ssf, texture};
    use lycoris_render::{map_scene, pose, scene};

    if placement.character != 1008 {
        return Ok(None);
    }
    let Some(package) = placement.package.as_deref() else {
        return Ok(Some(serde_json::json!({"package_absent": true})));
    };
    let segments = chain::segments(package, 65536)?;
    let scale_mode =
        map_scene::package_scale_flag_mode(&segments, &map_scene::MapSceneLimits::default())?;
    let fss = segments
        .get(placement.tree_segment)
        .ok_or_else(|| io::Error::other("Ant diagnostic selected tree is outside its package"))?;
    let tree = ssf::parse(fss, 65536, 65536)?;
    let stored = pose::ScenePose::stored();
    let posed = placement
        .pose
        .and_then(|index| packet.poses.get(index))
        .unwrap_or(&stored);
    let matrices =
        pose::evaluate_tree_posed(&tree, fss.offset, placement.root, scale_mode, 65536, posed)?;
    let mut nodes = Vec::with_capacity(tree.nodes.len());
    for (index, node) in tree.nodes.iter().enumerate() {
        let local = node.local_transform()?;
        nodes.push(serde_json::json!({
            "index": index,
            "name": node.name.map(|name| String::from_utf8_lossy(
                name.split(|byte| *byte == 0).next().unwrap_or(name)
            ).into_owned()),
            "category": node.category(),
            "type": node.node_type(),
            "parent": node.parent()?,
            "render_flags": node.authored_render_flags()?,
            "attributes": node.attributes()?,
            "object_flags": node.object_flags()?,
            "source_position": local.position,
            "source_rotation": local.rotation,
            "source_scale": local.scale,
            "pose": format!("{:?}", posed.node(index)),
            "world": matrices[index].map(|matrix| matrix.world),
        }));
    }
    let options = scene::BuildOptions {
        model_index: placement.model_index,
        ..Default::default()
    };
    let plan =
        scene::build_tree_posed(package, &segments, placement.tree_segment, &options, posed)?;
    let camera = crate::presentation::published_game_camera(packet);
    let instances =
        pose::prepare_posed(&segments, placement.root, scale_mode, options.limits, posed)?;
    let mut records = Vec::new();
    let mut textures = Vec::new();
    for instance in &instances {
        let entries = texture::entries(package, &segments[instance.segment_index], 65536)?;
        let decoded = instance.prepared.decode_textures(
            package,
            &entries,
            model::TextureLimits {
                image_bytes: 16 * 1024 * 1024,
                total_pixels: 4 * 1024 * 1024,
                vram_bytes: 4 * 1024 * 1024,
            },
        )?;
        for asset in decoded.assets {
            let decoded = match asset.decoded {
                Ok(image) => serde_json::json!({
                    "dimensions": image.dimensions,
                    "alpha_scale": format!("{:?}", image.alpha),
                    "alpha_bounds": image.pixels.iter().map(|pixel| pixel[3]).min()
                        .zip(image.pixels.iter().map(|pixel| pixel[3]).max()),
                }),
                Err(error) => serde_json::json!({"error": error}),
            };
            textures.push(serde_json::json!({
                "segment": instance.segment_index,
                "reference": asset.reference,
                "decoded": decoded,
            }));
        }
        for (record, mesh) in instance.prepared.meshes.iter().enumerate() {
            let mut projected = Vec::new();
            if let Some(camera) = camera.as_ref() {
                for point in &mesh.geometry.positions {
                    if let Some(point) = camera.project_to_window(*point)? {
                        projected.push(point);
                    }
                }
            }
            let mut cross_squared = Vec::with_capacity(mesh.geometry.triangles.len());
            for triangle in &mesh.geometry.triangles {
                let vertex = |index: u32| {
                    mesh.geometry
                        .positions
                        .get(index as usize)
                        .copied()
                        .ok_or_else(|| {
                            io::Error::other("Ant diagnostic triangle references no vertex")
                        })
                };
                let [a, b, c] = [
                    vertex(triangle[0])?,
                    vertex(triangle[1])?,
                    vertex(triangle[2])?,
                ];
                let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let cross = [
                    u[1] * v[2] - u[2] * v[1],
                    u[2] * v[0] - u[0] * v[2],
                    u[0] * v[1] - u[1] * v[0],
                ];
                cross_squared.push(cross.iter().map(|value| value * value).sum::<f32>());
            }
            let material = mesh
                .material
                .and_then(|index| instance.prepared.materials.get(index));
            let colours = mesh.geometry.colours.as_deref().unwrap_or(&[]);
            records.push(serde_json::json!({
                "segment": instance.segment_index,
                "node": instance.attachment.map(|source| source.node),
                "record": record,
                "vertices": mesh.geometry.positions.len(),
                "triangles": mesh.geometry.triangles.len(),
                "world_bounds": diagnostic_point_bounds(&mesh.geometry.positions)?,
                "gs_projected_bounds": diagnostic_point_bounds(&projected)?,
                "vertices_in_front": projected.len(),
                "triangle_cross_squared_bounds": cross_squared.iter().copied().reduce(f32::min)
                    .zip(cross_squared.iter().copied().reduce(f32::max)),
                "vertex_alpha_bounds": colours.iter().map(|colour| colour[3]).min()
                    .zip(colours.iter().map(|colour| colour[3]).max()),
                "texture": material.map(|material| material.texture),
                "second_texture": material.and_then(|material| material.second_texture),
            }));
        }
    }
    Ok(Some(serde_json::json!({
        "root_base": placement.root.base,
        "root_world": placement.root.world,
        "scale_mode": format!("{scale_mode:?}"),
        "pose_applies_to_selected_tree": posed.applies_to(fss.offset),
        "pose_word": placement.pose_word,
        "pose_tracks": placement.pose_tracks,
        "pose_bound": placement.pose_bound,
        "pose_unbound": placement.pose_unbound,
        "camera_gs_window": camera.as_ref().map(|camera| camera.window()),
        "nodes": nodes,
        "draw_items": plan.list.items.iter().map(|item| format!("{item:?}")).collect::<Vec<_>>(),
        "hidden_nodes": plan.hidden_at_spawn,
        "draw_diagnostics": plan.diagnostics.iter().map(|entry| format!("{entry:?}")).collect::<Vec<_>>(),
        "records": records,
        "textures": textures,
    })))
}

fn ant_runtime_diagnostics(session: &PlaybackSession) -> serde_json::Value {
    let world = session.world();
    let actors: Vec<_> = world
        .actors
        .iter()
        .filter(|actor| actor.number == 1008)
        .map(|actor| {
            let tracks: Vec<_> = actor
                .animation
                .pose
                .rows()
                .iter()
                .enumerate()
                .filter_map(|(index, pose)| {
                    let name = actor.animation.pose.name(index)?;
                    let name = name.split(|byte| *byte == 0).next().unwrap_or(name);
                    matches!(name, b"Root" | b"MoveBox" | b"Ant_Da").then(|| {
                        serde_json::json!({
                            "name": String::from_utf8_lossy(name),
                            "pose": format!("{pose:?}"),
                        })
                    })
                })
                .collect();
            let battle = world
                .battle
                .characters
                .iter()
                .find(|row| row.actor == actor.id);
            serde_json::json!({
                "actor": format!("{:?}", actor.id),
                "placement": format!("{:?}", actor.placement),
                "display_world": format!("{:?}", actor.display_world),
                "floor": format!("{:?}", actor.floor),
                "floor_hit": actor.floor_hit,
                "floor_regrounded": actor.floor_regrounded,
                "fall": format!("{:?}", actor.fall),
                "fall_character_bits": actor.fall_character_bits,
                "ground_airborne_mask": actor.ground_airborne_mask,
                "root_delta": actor.animation.root_delta,
                "root_delta_world_space": actor.animation.root_delta_world_space,
                "root_delta_native_frame": actor.animation.root_delta_native_frame,
                "motion_status": actor.animation.motion_status,
                "motion_controller": format!("{:?}", actor.anim.running()),
                "proxy_tracks": tracks,
                "battle": battle.map(|row| serde_json::json!({
                    "airborne": row.airborne,
                    "position": row.position,
                    "action": format!("{:?}", row.action),
                    "collision": format!("{:?}", row.collision),
                })),
            })
        })
        .collect();
    serde_json::json!({
        "tick": world.tick(),
        "battle_flag220": session.interpreter().flags.get(220),
        "field_flags": ([99, 220, 270].map(|flag| (flag, session.interpreter().flags.get(flag)))),
        "field_initializers": session.interpreter().slots().iter()
            .filter(|slot| slot.mode() == 3 && slot.script_number == 0)
            .map(|slot| serde_json::json!({
                "slot": slot.index,
                "live": slot.live(),
                "status": slot.defaults.status,
                "cursor": slot.cursor.0,
                "waits": format!("{:?}", slot.triggers),
                "pause_mask": slot.pause_mask,
            }))
            .collect::<Vec<_>>(),
        "battle_phase": format!("{:?}", world.battle.runtime.as_ref().map(|runtime| runtime.phase())),
        "battle_result": world.battle.result_word,
        "field_active": world.field_active,
        "field_boot": format!("{:?}", world.battle.field_boot),
        "field_return": format!("{:?}", world.battle.field_return),
        "field_transition": format!("{:?}", world.field_transition),
        "map_transition": world.map.transition.is_some(),
        "displayed_map": world.map.displayed,
        "field_task": world.application.task_readiness(2),
        "application_flags": [world.application.flags_174, world.application.flags_176],
        "camera_halted": world.clock_environment.camera_halted,
        "camera_suspended": world.camera_system.system.is_suspended(),
        "fade_colors": world.fade_colors,
        "fade_owners": (0..3).map(|slot| format!("{:?}", world.fade.get(slot))).collect::<Vec<_>>(),
        "dissolve": format!("{:?}", world.dissolve),
        "background_query": format!("{:?}", world.background_query),
        "actors": actors,
    })
}

fn draw_snapshot(
    picture: &mut Picture,
    presenter: &mut crate::presentation::Presenter,
    render: &egui_wgpu::RenderState,
    snapshot: &TickSnapshot,
    capture: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    // Source reads hold this exact snapshot; they never advance a combat Run.
    let deadline = Instant::now() + Duration::from_secs(30);
    while picture.outstanding_dependencies(snapshot) != 0 {
        if Instant::now() >= deadline {
            return Err(io::Error::other("combat GPU source preparation timed out").into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut packet = picture
        .slot
        .sets()
        .acquire()
        .ok_or("combat GPU packet absent")?;
    packet.tick = snapshot.tick;
    packet.epoch = 1;
    picture.fill(snapshot, &mut packet);
    assert_eq!(packet.buffering, 0, "{:?}", packet.diagnostics);
    for placement in &packet.placements {
        assert!(
            !placement.visible || placement.unresolved.is_none(),
            "combat visible placement unresolved: {:?}",
            placement.unresolved,
        );
    }
    if let Some(fault) = picture.prepare_scene(&mut packet) {
        return Err(io::Error::other(format!("combat scene refused: {fault}")).into());
    }
    assert!(
        !packet
            .diagnostics
            .iter()
            .any(|line| line.contains("preparation failed")),
        "{:?}",
        packet.diagnostics,
    );
    eprintln!(
        "COMBAT_GPU tick={} actors={} map={:?} huds={} results={}",
        snapshot.tick.0,
        packet.placements.len(),
        packet.map.as_ref().map(|map| map.map),
        packet
            .overlay
            .battle_windows
            .as_ref()
            .map_or(0, |frame| frame.huds.len()),
        packet
            .overlay
            .battle_windows
            .as_ref()
            .map_or(0, |frame| frame.results.len()),
    );
    if let Some(map) = packet.map.as_ref() {
        eprintln!(
            "COMBAT_GPU_LIGHTS tick={} map={} visible={} receiver={} source={:?} rows={} active_casting_rows={}",
            snapshot.tick.0,
            map.map,
            map.display_visible,
            map.receiver,
            map.lights().map(|bindings| bindings.source.as_str()),
            map.lights().map_or(0, |bindings| bindings.prepared.len()),
            map.lights().map_or(0, |bindings| bindings
                .prepared
                .iter()
                .filter(|light| light.eligibility.active && light.casts_shadow)
                .count()),
        );
    }
    let mut capture_report = None;
    if let Some(path) = capture.as_ref() {
        let placements: Vec<_> = packet
            .placements
            .iter()
            .map(|placement| -> io::Result<serde_json::Value> {
                let ant_animation = if placement.character == 1008 {
                    let actor = snapshot
                        .actors
                        .iter()
                        .find(|actor| actor.id == placement.actor)
                        .ok_or_else(|| {
                            io::Error::other("Ant capture placement has no snapshot actor")
                        })?;
                    Some(serde_json::json!({
                        "clip": actor.animation_clip.map(|clip| serde_json::json!({
                            "source": format!("{}#{}.{}/{}", clip.disk.0,
                                clip.kind(), clip.entry(), clip.member()),
                            "packed_set": clip.set,
                            "motion": clip.index,
                            "slot": clip.slot,
                        })),
                        "motion": actor.animation_index,
                        "counter": actor.animation_counter,
                        "blend": actor.animation_blend,
                        "serial": actor.animation_serial,
                        "sub_animation": actor.sub_animation.as_ref().map(|sub| format!("{sub:?}")),
                    }))
                } else {
                    None
                };
                Ok(serde_json::json!({
                    "actor": format!("{:?}", placement.actor),
                    "character": placement.character,
                    "address": placement.address,
                    "selector": placement.selector,
                    "position": placement.position,
                    "visible": placement.visible,
                    "items": placement.items,
                    "triangles": placement.triangles,
                    "colour_rate": placement.colour_rate,
                    "unresolved": placement.unresolved,
                    "ant_animation": ant_animation,
                    "ant_geometry": ant_geometry_diagnostics(&packet, placement)?,
                }))
            })
            .collect::<io::Result<_>>()?;
        let report = serde_json::json!({
            "tick": snapshot.tick.0,
            "camera": format!("{:?}", packet.camera),
            "actors": placements,
            "map": packet.map.as_ref().map(|map| serde_json::json!({
                "map": map.map,
                "disk": map.disk,
                "visible": map.display_visible,
                "receiver": map.receiver,
                "items": map.items,
                "hidden": map.hidden_by_script,
                "colour_rate": map.colour_rate,
                "fog": format!("{:?}", map.fog),
                "animation_frame": map.animation_frame,
                "lights": map_light_diagnostics(map),
            })),
            "global_visual": format!("{:?}", packet.global_visual),
            "fade": packet.overlay.fade,
            "dissolve": format!("{:?}", packet.dissolve),
            "battle_in": format!("{:?}", packet.battle_in),
            "diagnostics": packet.diagnostics,
        });
        std::fs::write(
            path.with_extension("json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
        capture_report = Some(report);
    }
    presenter.capture = capture.as_ref().map(|path| (snapshot.tick.0, path.clone()));
    assert!(picture.slot.publish(packet, Instant::now()).is_none());
    while !presenter.present(render, &picture.slot, 1) {
        if let crate::presentation::PresentationState::Failed { message } = presenter.state() {
            return Err(io::Error::other(format!(
                "combat picture {} refused: {message}",
                snapshot.tick.0,
            ))
            .into());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other("combat overlay source preparation timed out").into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(presenter.uploaded_tick(), Some(snapshot.tick.0));
    assert!(
        !presenter.notes().iter().any(|note| {
            note.starts_with("camera.frame-refused")
                || note.starts_with("camera.script-unpublished")
                || note.starts_with("playback.map-shadows: the map's shadow pass was refused")
        }),
        "combat camera or shadow ownership was refused: {:?}",
        presenter.notes(),
    );
    let shadow_selection = presenter.map_shadows();
    eprintln!(
        "COMBAT_GPU_SHADOWS tick={} selection={shadow_selection:?} volume_stats={:?}",
        snapshot.tick.0,
        presenter.shadow_volume_stats(),
    );
    if let (Some(path), Some(mut report)) = (capture.as_ref(), capture_report) {
        // GeometryView's earlier "Pending shadow pass" message precedes the
        // map light/terrain binding. These counts are from the uploaded frame's
        // actual Presenter pass; the accompanying notes are retained history.
        report["shadow_selection"] = serde_json::json!(shadow_selection.map(
            |(volumes, selected_casters, (attached, total))| serde_json::json!({
                "volume_draws": volumes,
                "selected_casters": selected_casters,
                "attached_terrain_groups": attached,
                "total_terrain_groups": total,
            }),
        ));
        report["shadow_volume_stats"] =
            serde_json::json!(format!("{:?}", presenter.shadow_volume_stats()));
        report["shadow_notes_observed"] = serde_json::json!(
            presenter
                .notes()
                .iter()
                .filter(|note| note.starts_with("playback.map-shadows:"))
                .collect::<Vec<_>>()
        );
        std::fs::write(
            path.with_extension("json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
    }
    if let Some(path) = capture {
        assert!(
            path.is_file(),
            "combat screenshot absent: {}",
            path.display()
        );
    }
    // Admit one actual headless display event after this prepared image. The
    // ordinary virtual GS owns its FIELD/copy history, independently of Run.
    presenter.mark_painted(true);
    Ok(())
}

#[test]
#[ignore = "original USA ISO, DX12 GPU and LYCORIS_APP_TEST_OUTPUT; live combat renderer acceptance"]
fn ordinary_combat_scene_hud_results_and_return_render_from_live_snapshots()
-> Result<(), Box<dyn std::error::Error>> {
    let game = PathBuf::from(std::env::var_os("LYCORIS_GAME_PATH").ok_or("USA source required")?);
    let output =
        PathBuf::from(std::env::var_os("LYCORIS_APP_TEST_OUTPUT").ok_or("output required")?)
            .join("combat-live");
    std::fs::create_dir_all(&output)?;
    let mut session = start()?;
    let loader = SourceLoader(LoadingService::spawn(game.clone(), GameBuild::Usa));
    let mut picture = idle_picture(&loader.0);
    // Both source simulation and scene preparation use Strict admission.
    picture.accuracy_preview = false;
    let render = gpu()?;
    let assets = Arc::new(crate::live_message::OverlayAssets::load_with_font(
        &game,
        &Default::default(),
    )?);
    assert!(assets.battle_in.is_some());
    assert!(assets.battle_results.is_some());
    let mut presenter = crate::presentation::Presenter::with_script_camera();
    let overlay = Arc::new(crate::live_message::LiveOverlayChannel::new());
    presenter.set_overlay(Some(assets), Some(Arc::clone(&overlay)));
    let mut pad = Ps2PadState::default();
    let mut captures = std::collections::BTreeSet::<String>::new();
    let mut control = false;
    let mut damage = false;
    let mut results = false;
    let mut returned = false;
    let mut first_hp = None;
    let mut first_camera_frames = None;
    let mut final_tick = 0;
    let mut checked_diagnostics = 0;
    let mut field_ready_runs = 0;
    let mut hud_ready_runs = 0;
    for run in 0..3600 {
        let phase = session
            .world()
            .battle
            .runtime
            .as_ref()
            .map(|runtime| runtime.phase());
        let buttons =
            if matches!(session.world().application.task_readiness(5), 3 | 4) && run % 30 == 0 {
                CROSS
            } else if phase == Some(BattlePhase::BattleLoop) && run >= 300 && run % 12 == 0 {
                CIRCLE
            } else {
                0
            };
        pad.sample(true, buttons, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        session.run()?;
        if let Some(fault) = session.accuracy_stop() {
            return Err(io::Error::other(format!("combat CPU refusal: {fault:?}")).into());
        }
        for diagnostic in session.diagnostics().iter().skip(checked_diagnostics) {
            let unsupported = diagnostic.code == "accuracy.preview.fallback"
                || diagnostic.code.contains("unimplemented")
                || diagnostic.code.ends_with(".unowned");
            assert!(!unsupported, "{diagnostic:?}");
        }
        checked_diagnostics = session.diagnostics().len();
        let world = session.world();
        let phase = world.battle.runtime.as_ref().map(|runtime| runtime.phase());
        let in_control = phase == Some(BattlePhase::BattleLoop);
        let hp = world
            .battle
            .characters
            .iter()
            .filter(|character| character.team == 1)
            .map(|character| character.hp)
            .sum::<u32>();
        if in_control {
            assert_eq!(
                world.map.visibility.display(0),
                Some(true),
                "native ChangeMapWait must expose the battle arena",
            );
            first_hp.get_or_insert(hp);
            first_camera_frames.get_or_insert(world.camera_system.stats.frames);
        }
        let hit = in_control && first_hp.is_some_and(|initial| hp < initial);
        let field_ready = world
            .battle
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.finished() && runtime.teardown_complete())
            && world
                .battle
                .field_boot
                .is_none_or(|boot| boot.stage >= 6 && world.application.flags_174 & 1 == 0)
            && world.battle.field_return.is_none()
            && world.field_active
            && world.field_transition.is_none()
            && world.map.transition.is_none()
            && world.map.displayed == Some(u32::from(STARTING_FIELD_MAP))
            && !world.clock_environment.camera_halted
            && !world.camera_system.system.is_suspended()
            && world
                .fade_colors
                .iter()
                .flatten()
                .flatten()
                .all(|rgba| rgba >> 24 == 0)
            && world.dissolve_frame.is_none()
            && world.battle.presentation.battle_in_frame().is_none()
            && world.map.visibility.display(0) == Some(true)
            && world
                .actors
                .find(1, 0)
                .and_then(|id| world.actors.get(id))
                .is_some_and(|actor| actor.data_attached)
            && world.application.task_readiness(2) == 4;
        field_ready_runs = if field_ready { field_ready_runs + 1 } else { 0 };
        // Native MainLoop displays the retained source from earlier Draws.
        // Three ready boundaries put the restored field into that display.
        let returned_now = field_ready_runs >= 3;
        let result_state = world
            .battle
            .presentation
            .results
            .as_ref()
            .map(|manager| format!("results-{:?}", manager.state));
        let camera_frames = world.camera_system.stats.frames;
        let camera_halted = world.clock_environment.camera_halted;
        let camera_suspended = world.camera_system.system.is_suspended();
        let snapshot = session
            .latest()
            .ok_or("combat snapshot absent")?
            .snapshot()
            .clone();
        let entry_pending = snapshot
            .battle_in
            .is_some_and(|frame| frame.capture_pending);
        let dissolve_pending = snapshot.dissolve.is_some_and(|frame| frame.capture_pending);
        let has_results = snapshot
            .battle_windows
            .as_ref()
            .is_some_and(|frame| !frame.results.is_empty());
        let has_hud = snapshot.battle_windows.as_ref().is_some_and(|frame| {
            frame
                .huds
                .iter()
                .any(|hud| hud.hp_max != 0 && hud.pose.primitive_count != 0)
        });
        hud_ready_runs = if in_control && has_hud {
            hud_ready_runs + 1
        } else {
            0
        };
        // BattleLoop can begin before HUD publication. Require the actual
        // source HUD and enough Draw boundaries to enter retained video.
        let rendered_control = hud_ready_runs >= 3;
        let label = if returned_now && !returned {
            Some("field-return".to_owned())
        } else if phase == Some(BattlePhase::Finished) && run % 120 == 0 {
            Some(format!("field-await-{}", snapshot.tick.0))
        } else if run == 3599 {
            Some("unfinished-final".to_owned())
        } else if rendered_control && !control {
            Some("hud".to_owned())
        } else if in_control && run % 120 == 0 {
            Some(format!("combat-{}", snapshot.tick.0))
        } else if hit && !damage {
            Some("attack-hit".to_owned())
        } else if has_results && run % 15 == 0 {
            result_state.filter(|state| !captures.contains(state))
        } else if snapshot.battle_in.is_some() && run % 30 == 0 {
            Some(format!("entry-{}", snapshot.tick.0))
        } else {
            None
        };
        if snapshot.global_visual.source_qualified_aa()
            || entry_pending
            || dissolve_pending
            || label.is_some()
        {
            eprintln!(
                "COMBAT_WORLD tick={} camera_frames={} camera_halted={} camera_suspended={}",
                snapshot.tick.0, camera_frames, camera_halted, camera_suspended,
            );
            if hit {
                assert!(
                    first_camera_frames.is_some_and(|initial| camera_frames > initial),
                    "battle camera did not resume after map loading",
                );
            }
            let talk = &session.world().talk;
            if talk.snapshot.window_open() {
                overlay.publish(crate::live_message::LivePage {
                    epoch: 1,
                    tick: snapshot.tick.0,
                    page: talk.runtime.page().cloned(),
                    name_character: talk
                        .snapshot
                        .name_window
                        .and_then(|window| window.speaker)
                        .and_then(|index| talk.speakers.get(index))
                        .map(|entry| u32::from(entry.character)),
                    name_packet: talk.name_packet(),
                    local_tiles: talk.local_name_tiles(),
                });
            }
            let path = label
                .as_ref()
                .map(|label| output.join(format!("{label}.png")));
            if let Some(label) = &label {
                std::fs::write(
                    output.join(format!("{label}.state.json")),
                    serde_json::to_vec_pretty(&ant_runtime_diagnostics(&session))?,
                )?;
            }
            draw_snapshot(&mut picture, &mut presenter, &render, &snapshot, path)?;
            if let Some(label) = label {
                captures.insert(label);
            }
            if let Some(id) = presenter.take_battle_capture_ready() {
                session.set_battle_capture_ready(id);
            }
            if let Some(id) = presenter.take_dissolve_capture_ready() {
                session.set_dissolve_capture_ready(id);
            }
            control |= rendered_control;
            damage |= hit;
            results |= has_results;
            returned |= returned_now;
        }
        if returned {
            final_tick = snapshot.tick.0;
            break;
        }
    }
    assert!(control, "actual combat HUD was not rendered");
    assert!(damage, "actual attack damage was not rendered");
    assert!(results, "actual native Results was not rendered");
    assert!(returned, "actual field return was not rendered");
    assert_eq!(
        session.world().map.displayed,
        Some(u32::from(STARTING_FIELD_MAP))
    );
    assert_eq!(session.world().battle.result_word, 0x0102);
    assert!(!presenter.native_video_active());
    assert!(
        presenter.host_aa_active(),
        "ordinary startup lost its progressive host AA owner"
    );
    assert_eq!(presenter.display_dimensions(), [1280, 720]);
    assert!(
        presenter
            .export_native_media(&render, final_tick)?
            .is_none()
    );
    let media = presenter
        .export_host_aa_media(&render, final_tick)?
        .ok_or("ordinary combat lost its full-resolution AA history")?;
    media.validate(final_tick)?;
    assert_eq!(media.cut_tick, final_tick);
    assert_eq!(media.pixels.dimensions, [1280, 720]);
    assert!(
        media
            .pixels
            .pixels
            .chunks_exact(4)
            .skip(1280 * 360)
            .any(|pixel| pixel[..3].iter().any(|channel| *channel != 0)),
        "returned field contains no visible scene below the debug text"
    );
    assert!(
        !presenter
            .notes()
            .iter()
            .any(|note| note.starts_with("overlay.")
                && (note.contains("failed") || note.contains("unavailable"))),
        "combat overlay refused: {:?}",
        presenter.notes(),
    );
    std::fs::write(
        output.join("manifest.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "final_tick": final_tick,
            "result": session.world().battle.result_word,
            "captures": captures,
            "presenter_notes": presenter.notes(),
            "scene_shadow_stats": format!("{:?}", presenter.shadow_volume_stats()),
        }))?,
    )?;
    presenter.retire(Some(&render));
    Ok(())
}
