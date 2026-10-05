/// A prepared map scene with no geometry, for the rules that do not depend on
/// one.
///
/// The cache's keying, its shared byte budget and its unreferenced-only
/// eviction are properties of the service; the paint order is a property of the
/// composition. Neither reads the archive, so this states the fields they do
/// read and nothing else, and every figure a report quotes still comes from a
/// real preparation. It lives beside the type it builds, not inside one test
/// module, because `presentation` composes the same scene this one caches.
pub(crate) fn map_scene_fixture(
    map: u32,
    revision: u64,
    bytes: usize,
    receiver: bool,
) -> PreparedMapScene {
    let mut report = lycoris_render::map_scene::MapSceneReport {
        map,
        ..Default::default()
    };
    // `PreparedMap::is_receiver` is `terrain_attached != 0`: a map whose `RLF2`
    // groups bound to scene objects is the package painted before the resolve.
    report.terrain_attached = usize::from(receiver);
    PreparedMapScene {
        map,
        revision,
        prepared: Arc::new(PreparedMap {
            animation: None,
            scripts: None,
            map,
            disk: map + 206,
            address: format!("{}/3~0", map + 206),
            scene: Vec::new(),
            capture_mode: 1,
            retain_camera_visibility: true,
            terrain_data: None,
            terrain_present: receiver,
            controls: playback_map_controls(crate::playback::DEFAULT_WORLD_CLOCK_TICKS),
            placements: Vec::new(),
            terrain: Vec::new(),
            lights: Vec::new(),
            schedules: Vec::new(),
            live_day: None,
            cameras: Vec::new(),
            ambient: None,
            live_lights: None,
            pose: None,
            report,
            blocked: None,
            unsupported: Vec::new(),
        }),
        prepared_materials: None,
        lights: None,
        hidden_nodes: Vec::new(),
        notes: Vec::new(),
        bytes,
    }
}

/// Diagnostic only: feeds a real historical Game Over publication through the
/// ordinary CPU pose/preparation consumers, without a graphics device.
#[test]
#[ignore = "requires private LYCORIS_GAMEOVER_MODEL, source state, USA source and output"]
fn source_gameover_glyph_cpu_preparation() -> io::Result<()> {
    source_gameover_glyph_cpu_preparation_inner(false)
}

/// Regression for the real USA 4175 model and the session-3 mark-6 capture.
/// Eight authored alpha-zero modifiers are written to one by motion 16, then
/// its apply-once channel is absent from later SAF samples. A fresh picture
/// must still consume the model's retained multiplier.
#[test]
#[ignore = "requires private session-3 mark-6 state, USA source, model and output"]
fn source_gameover_4175_retains_once_alpha_into_prepared_colour() -> io::Result<()> {
    source_gameover_glyph_cpu_preparation_inner(true)
}

fn source_gameover_glyph_cpu_preparation_inner(assert_retained: bool) -> io::Result<()> {
    let required = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other(format!("{name} required")))
    };
    let source = required("LYCORIS_GAME_PATH")?;
    let input = required("LYCORIS_RESEARCH_STATE")?;
    let model = required("LYCORIS_GAMEOVER_MODEL")?;
    let output = required("LYCORIS_GAMEOVER_OUT")?;
    let (mut session, _, saved_tick) =
        crate::lycostate::research_state::open_source_state(&input, &source)?;
    let target = std::env::var("LYCORIS_GAMEOVER_TICK")
        .ok()
        .map(|text| text.parse::<u64>().map_err(io::Error::other))
        .transpose()?
        .unwrap_or(saved_tick);
    if target > saved_tick || target > 5000 {
        return Err(io::Error::other(
            "Game Over diagnostic tick exceeds source/bound",
        ));
    }
    while session.tick().0 < target {
        crate::lycostate::research_state::replay_source_step(&mut session, saved_tick)?;
    }
    let snapshot = session
        .history()
        .peek(Tick(target))
        .ok_or_else(|| io::Error::other("Game Over publication absent"))?;
    let actor = snapshot
        .actors
        .iter()
        .find(|actor| actor.character == 4175)
        .ok_or_else(|| io::Error::other("Game Over 4175 actor absent"))?;
    let published = snapshot.poses.iter().find(|pose| pose.actor == actor.id);
    let face = snapshot
        .face
        .actors
        .iter()
        .find(|row| row.actor == actor.id);
    let bytes = std::fs::read(&model)?;
    let mut poses = lycoris_render::published::PublishedPoses::default();
    let posed = apply_pose(
        &bytes,
        published,
        &actor.shadows,
        Some(&actor.head_look),
        actor.eye_uv.as_ref(),
        face,
        actor.camera_alpha,
        &actor.node_colour_rates,
        &actor.node_scales,
        &actor.node_visibility,
        &actor.texture_modifiers,
        &mut poses,
    )?;
    let segments = lycoris_formats::chain::segments(&bytes, 65536)?;
    let tree = lycoris_formats::ssf::parse(&segments[posed.tree_segment], 65536, 65536)?;
    let pose = poses
        .get(posed.pose)
        .ok_or_else(|| io::Error::other("posed glyph tree absent"))?;
    let options = lycoris_render::scene::BuildOptions {
        specified_camera: actor.model_camera_binding().map(|_| false),
        specified_camera_sets_bucket: actor
            .model_camera_binding()
            .is_none_or(lycoris_engine::session::ModelCameraBinding::sets_screen_bucket),
        ..Default::default()
    };
    let prepared = lycoris_render::scene::build_tree_posed(
        &bytes,
        &segments,
        posed.tree_segment,
        &options,
        pose,
    )?;
    let nodes = tree
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            serde_json::json!({
                "node": index,
                "name": node.name.map(|name| String::from_utf8_lossy(name).into_owned()),
                "pose": format!("{:?}", pose.node(index)),
            })
        })
        .collect::<Vec<_>>();
    let rows = prepared
        .list
        .items
        .iter()
        .map(|item| {
            serde_json::json!({
                "name": item.name, "node": item.node_index, "record": item.record_index,
                "triangles": item.triangles, "screen_locked": item.screen_locked,
                "bucket": format!("{:?}", item.bucket), "blend": format!("{:?}", item.blend),
                "render_pass": item.render_pass, "clone_passes": item.clone_passes,
                "shadow": item.shadow, "two_sided": item.two_sided, "textured": item.textured,
                "texture": format!("{:?}", item.texture), "colour_sum": item.colour_sum,
            })
        })
        .collect::<Vec<_>>();
    let mut glyph_rgba = Vec::new();
    for mesh_node in [7usize, 9, 11, 13, 15, 17, 19, 21] {
        let modifier_node = mesh_node + 1;
        let source = tree
            .nodes
            .get(modifier_node)
            .ok_or_else(|| io::Error::other("Game Over modifier absent"))?;
        let offset = usize::try_from(source.segment_offset()?).map_err(io::Error::other)?;
        let segment = segments
            .iter()
            .find(|segment| segment.offset == offset)
            .ok_or_else(|| io::Error::other("Game Over modifier segment absent"))?;
        let modifier = lycoris_formats::physique::parse_rgba(
            segment,
            lycoris_formats::physique::ModifierLimits::default(),
        )?;
        let retained = published.and_then(|published| {
            published.tracks.rgba_modifiers().iter().find(|row| {
                row.mesh.tree_offset == segments[posed.tree_segment].offset
                    && row.mesh.node == mesh_node
                    && row.modifier.node == modifier_node
            })
        });
        glyph_rgba.push(serde_json::json!({
            "mesh": mesh_node, "modifier": modifier_node,
            "initial": modifier.initial,
            "retained": retained.map(|row| row.value),
            "effective": pose.node(mesh_node).rgba_scale(modifier.initial),
        }));
    }
    let report = serde_json::json!({
        "regression_assertions": assert_retained,
        "model_sha256": lycoris_core::sha256::Sha256::digest_hex(&bytes),
        "retained_rgba": glyph_rgba,
        "live_modifiers": session.world().actors.get(actor.id)
            .map(|live| format!("{:?}", live.animation.modifiers)),
        "qualification": "historical source replay plus ordinary CPU pose/preparation; no GPU or visual acceptance",
        "tick": target, "actor": format!("{actor:?}"),
        "source_model": model,
        "local_transforms": published.map(|p| format!("{:?}", p.tracks.local_transforms())),
        "nodes": nodes, "items": rows,
        "hidden_at_spawn": prepared.hidden_at_spawn,
        "raised_by_pose": prepared.raised_by_pose,
        "diagnostics": format!("{:?}", prepared.diagnostics),
    });
    let bytes = serde_json::to_vec_pretty(&report).map_err(io::Error::other)?;
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?;
    file.write_all(&bytes)?;
    if assert_retained {
        assert_eq!(target, 3784, "use session-3 mark-6 saved state");
        assert_eq!(
            report["model_sha256"],
            "8528056e54b2c262136343e67240af7a5e8244ca9594cc8fc3241c6b56694af2"
        );
        assert_eq!(actor.modelling_selector, Some(1));
        assert_eq!(actor.animation_index, Some(16));
        let published = published.expect("4175 pose publication");
        assert_eq!(published.tracks.rgba_modifiers().len(), 8);
        for row in report["retained_rgba"].as_array().unwrap() {
            assert_eq!(row["initial"], serde_json::json!([1.0, 1.0, 1.0, 0.0]));
            assert_eq!(row["retained"], serde_json::json!([1.0, 1.0, 1.0, 1.0]));
            assert_eq!(row["effective"], serde_json::json!([1.0, 1.0, 1.0, 1.0]));
        }
        for mesh_node in [7usize, 9, 11, 13, 15, 17, 19, 21] {
            let items = prepared
                .list
                .items
                .iter()
                .filter(|item| item.node_index == u32::try_from(mesh_node).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(items.len(), 1, "glyph {mesh_node}");
            assert_eq!(items[0].triangles, 2, "glyph {mesh_node}");
            assert!(items[0].screen_locked, "glyph {mesh_node}");
            assert_eq!(
                items[0].colour_sum, 13.65625,
                "glyph {mesh_node} vertex RGBA sum"
            );
            assert_eq!(pose.node(mesh_node).visibility, Some(1.0));
        }
        for track in published
            .tracks
            .iter()
            .filter(|row| row.name().starts_with(b"logo_"))
        {
            assert_eq!(
                track.pose.rgba, [None; 4],
                "the captured current sample is a no-store"
            );
        }
        assert!(prepared.diagnostics.is_empty());
    }
    Ok(())
}

/// Actual retail model and animation commands, isolated from battle outcomes.
/// The first picture is built only after motion 16's one-time alpha receipt has
/// disappeared, so an implementation that depends on drawing that receipt fails.
#[test]
#[ignore = "requires original USA LYCORIS_GAME_PATH"]
fn source_gameover_4175_component_retains_once_alpha_into_prepared_colour() -> io::Result<()> {
    use lycoris_core::{DiskIndex, GameBuild};
    use lycoris_engine::{
        actors::CreateOutcome,
        animation_driver::{AnimationLimits, ClipAddress},
        checkpoint::WorldState,
        commands::{
            DecodedCommand,
            request::{ActorCommand, EngineRequest, RequestOrigin},
        },
        placement::character_file,
        session::PublicationCache,
        world::{EventAssets, PlaybackPolicy, World},
    };
    use lycoris_formats::{fas, kods::Kods};
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = lycoris_session_assets::SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let file = character_file(4175, build).ok_or_else(|| io::Error::other("4175 file absent"))?;
    assert_eq!(file.disk, DiskIndex(2301));
    let model = assets
        .selected_model_chain_for_probe(file.disk, Some(1))?
        .ok_or_else(|| io::Error::other("4175 model1 absent"))?
        .to_vec();
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&model),
        "8528056e54b2c262136343e67240af7a5e8244ca9594cc8fc3241c6b56694af2"
    );
    let source_set = assets
        .animation_set_source(file.disk, 0x1401)?
        .ok_or_else(|| io::Error::other("4175 slot2 source set absent"))?;
    let mut authored_duration = 0.0;
    for index in [15, 16] {
        let address = ClipAddress {
            disk: file.disk,
            set: 0x1401,
            index,
            slot: 2,
        };
        let offset = Kods::parse(&source_set, 0)?
            .internal_address(address.member() as usize)?
            .ok_or_else(|| io::Error::other("4175 motion member absent"))?;
        let animation = fas::parse(&source_set[offset..], 65_536, fas::Limits::default())?
            .ok_or_else(|| io::Error::other("4175 motion FAS absent"))?;
        authored_duration += animation.duration;
        if index == 16 {
            let glyphs = animation
                .tracks
                .iter()
                .filter(|row| row.name_bytes().starts_with(b"logo_"))
                .collect::<Vec<_>>();
            assert_eq!(glyphs.len(), 8);
            for glyph in glyphs {
                let alpha = glyph
                    .channels
                    .iter()
                    .find(|channel| channel.type_id == 73)
                    .expect("authored Game Over alpha channel");
                assert_eq!(alpha.key_count, 1);
                let fas::Keys::Float(keys) = &alpha.keys else {
                    panic!("type73 Float keys");
                };
                assert_eq!((keys[0].time, keys[0].value), (0.0, 1.0));
                assert!(
                    !glyph
                        .channels
                        .iter()
                        .any(|channel| matches!(channel.type_id, 0..=2 | 10..=12))
                );
            }
        }
    }
    let source_script = assets
        .event_script(0x8001, 10)?
        .ok_or_else(|| io::Error::other("retail Game Over event8001/10 absent"))?;
    let script = lycoris_formats::evd::Script::parse_slice(&source_script, 65_536, 4096)?;
    let mut commands = Vec::new();
    let mut motions = Vec::new();
    let mut cursor = lycoris_formats::evd::ENTRY_OFFSET;
    while motions.len() < 2 {
        let instruction = script.script.instruction(cursor)?;
        cursor = instruction.next_offset();
        let mut command = DecodedCommand::from_instruction(&instruction)?;
        if matches!(command.opcode, 0x23 | 0x3b) {
            assert_eq!(command.operands[0], 9954);
            // Resolve event-value1001 to the sole component actor. Every
            // animation/blend operand remains the original retail command.
            command.operands[0] = 4175;
            if command.opcode == 0x23 {
                motions.push(command.operands[2]);
            }
            commands.push(command);
        }
    }
    assert_eq!(motions, [0x0300_000f, 0x0300_0010]);
    let mut world = World::new(build, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(4175, 0, Some(file), 0)? else {
        return Err(io::Error::other("4175 component actor allocation failed"));
    };
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor.modelling_selector = Some(1);
        actor.set_animation_slot(2, 0x1401);
    }
    for command in commands {
        world.execute(
            &mut assets,
            EngineRequest::Actor(ActorCommand {
                origin: RequestOrigin {
                    tick: 0,
                    slot: 0,
                    mode: 1,
                    script: 10,
                },
                command,
            }),
        )?;
    }
    let mut saw_once = false;
    let mut reached_no_store = false;
    // The sum of the two source durations is only a bounded-test cap. Stop on
    // the actual controller receipt transition, never an invented frame time.
    for _ in 0..authored_duration.ceil() as usize {
        world.run_actors(&mut assets, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        if actor
            .animation
            .pose
            .clip()
            .is_none_or(|clip| clip.index != 16)
        {
            continue;
        }
        let rows = (0..actor.animation.pose.len())
            .filter(|&track| actor.animation.pose.raw_name(track).starts_with(b"logo_"))
            .map(|track| actor.animation.pose.row(track).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 8);
        let current_once = rows.iter().all(|row| row.rgba[3] == Some(1.0));
        if saw_once && rows.iter().all(|row| row.rgba == [None; 4]) {
            reached_no_store = true;
            break;
        }
        saw_once |= current_once;
    }
    assert!(
        saw_once && reached_no_store,
        "authored motion16 must apply its sole alpha store and then skip it"
    );
    let saved = WorldState::capture(&world);
    let mut cache = PublicationCache::default();
    let publications = cache.poses(&world.actors, AnimationLimits::default());
    let published = publications
        .iter()
        .find(|row| row.actor == id)
        .expect("4175 published pose");
    assert_eq!(published.tracks.rgba_modifiers().len(), 8);
    for row in published.tracks.rgba_modifiers() {
        assert_eq!(row.value, [1.0; 4]);
    }
    let held = cache.poses(&world.actors, AnimationLimits::default());
    assert!(Arc::ptr_eq(&published.tracks, &held[0].tracks));
    let segments = lycoris_formats::chain::segments(&model, 65_536)?;
    let tree_segment = segments
        .iter()
        .position(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| io::Error::other("4175 FSS absent"))?;
    let tree = lycoris_formats::ssf::parse(&segments[tree_segment], 65_536, 65_536)?;
    let (pose, _) = lycoris_render::pose::ScenePose::from_published(
        &tree,
        segments[tree_segment].offset,
        &lycoris_render::published::PublishedActor::from_pose(published),
    )?;
    // The ordinary worker derives this camera owner from the attached,
    // non-clone actor. BuildOptions::default() is an unattached inspection
    // model and deliberately ignores the source SSF screen-camera bit.
    let actor = world.actors.get(id).unwrap();
    assert!(actor.data_attached);
    assert_eq!(actor.clone_of, None);
    let camera_binding = Some(lycoris_engine::session::ModelCameraBinding::Attached);
    let options = lycoris_render::scene::BuildOptions {
        specified_camera: camera_binding.map(|_| false),
        specified_camera_sets_bucket: camera_binding
            .is_none_or(lycoris_engine::session::ModelCameraBinding::sets_screen_bucket),
        ..Default::default()
    };
    let prepared =
        lycoris_render::scene::build_tree_posed(&model, &segments, tree_segment, &options, &pose)?;
    let mut glyphs = Vec::new();
    for mesh_node in [7usize, 9, 11, 13, 15, 17, 19, 21] {
        let mesh_segment = tree.nodes[mesh_node]
            .referenced_segment(&segments)?
            .expect("source glyph FPS");
        let stored = lycoris_formats::model::prepare(
            &segments[mesh_segment],
            lycoris_formats::fps::POSITION_DIVISOR,
            lycoris_formats::fps::Record::polygon_vif_profile(),
            options.limits,
        )?;
        assert_eq!(stored.meshes.len(), 1);
        let geometry = &stored.meshes[0].geometry;
        assert_eq!(geometry.positions.len(), 4);
        assert_eq!(geometry.triangles.len(), 2);
        assert_eq!(
            geometry
                .colours
                .as_ref()
                .expect("source glyph colour packet")
                .as_slice(),
            &[[128, 128, 128, 53]; 4]
        );
        // Native CRgbaModifier multiplies the authored alpha53. A retained
        // multiplier1 restores 4*(128+128+128+53)/128 = 13.65625, not alpha128.
        assert_eq!(pose.node(mesh_node).effective_colour_rate(), [1.0; 4]);
        let modifier = &tree.nodes[mesh_node + 1];
        let offset = usize::try_from(modifier.segment_offset()?).map_err(io::Error::other)?;
        let segment = segments
            .iter()
            .find(|segment| segment.offset == offset)
            .unwrap();
        let tint = lycoris_formats::physique::parse_rgba(segment, Default::default())?;
        assert_eq!(tint.initial, [1.0, 1.0, 1.0, 0.0]);
        assert_eq!(pose.node(mesh_node).rgba_scale(tint.initial), [1.0; 4]);
        let items = prepared
            .list
            .items
            .iter()
            .filter(|item| item.node_index == mesh_node as u32)
            .collect::<Vec<_>>();
        assert_eq!(items.len(), 1, "glyph {mesh_node}");
        assert_eq!(tree.nodes[mesh_node].floats::<1>(0x20)?, [0.0]);
        assert_eq!(pose.node(mesh_node).visibility, Some(1.0));
        assert_eq!(items[0].triangles, 2);
        assert!(items[0].screen_locked);
        assert_eq!(items[0].bucket, 12);
        assert_eq!(
            items[0].colour_sum, 13.65625,
            "glyph {mesh_node} vertex RGBA"
        );
        glyphs.push(
            serde_json::json!({ "node": mesh_node, "triangles": items[0].triangles,
            "screen_locked": items[0].screen_locked, "colour_sum": items[0].colour_sum,
            "initial": tint.initial, "effective": pose.node(mesh_node).rgba_scale(tint.initial) }),
        );
    }
    assert!(prepared.diagnostics.is_empty());
    world.run_actors(&mut assets, 1.0)?;
    saved.restore(&mut world)?;
    assert_eq!(
        cache.poses(&world.actors, AnimationLimits::default()),
        publications
    );
    println!(
        "GAMEOVER_COMPONENT {}",
        serde_json::json!({
            "source": "USA event8001/10 commands; 4175 model1; slot2 set0x1401 motion15 then16",
            "frame_after_once": world.actors.get(id).unwrap().animation.pose.frame(),
            "first_picture_after_no_store": true, "glyphs": glyphs,
        })
    );
    Ok(())
}

/// Exercise the exact actor identity consumed by presentation::compose_scene.
/// Kept test-only; no second copy of the hashing policy in the regression.
pub(crate) fn actor_pose_words_for_test(
    pose: &lycoris_render::pose::ScenePose,
    segments: &[lycoris_formats::chain::Segment<'_>],
) -> io::Result<(u64, u64)> {
    pose_words(pose, segments)
}

/// Original USA4054 onset/loop, sampled by the engine and prepared by the
/// ordinary retained pose bridge. The first picture deliberately misses the
/// only loop visibility store. No effect lifetime or particle is fabricated.
#[test]
#[ignore = "requires original USA LYCORIS_GAME_PATH"]
fn source_full_volty_4054_retains_loop_visibility_in_fresh_pictures() -> io::Result<()> {
    use lycoris_core::{DiskIndex, GameBuild};
    use lycoris_engine::{
        actors::CreateOutcome,
        animation_driver::{AnimationLimits, ClipAddress},
        checkpoint::WorldState,
        commands::{
            DecodedCommand,
            request::{ActorCommand, EngineRequest, RequestOrigin},
        },
        placement::character_file,
        session::PublicationCache,
        world::{EventAssets, PlaybackPolicy, World},
    };
    use lycoris_formats::{chain, fas, kods::Kods, ssf};
    use lycoris_render::{pose::ScenePose, published::PublishedActor, scene};
    const MESHES: [&[u8]; 6] = [
        b"boltyV01",
        b"bolty_wave01",
        b"boltyedge01",
        b"boltyV02",
        b"boltyedge02",
        b"vertical01",
    ];
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = lycoris_session_assets::SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let file = character_file(4054, build).ok_or_else(|| io::Error::other("4054 file absent"))?;
    assert_eq!(file.disk, DiskIndex(2180));
    let model = assets
        .selected_model_chain_for_probe(file.disk, Some(1))?
        .ok_or_else(|| io::Error::other("4054 model1 absent"))?
        .to_vec();
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&model),
        "71bb421f235e5819f34ec40ac4a11d07a5ac54c2b74e78f7a20b2b1abc81ae56"
    );
    let source_set = assets
        .animation_set_source(file.disk, 0x1401)?
        .ok_or_else(|| io::Error::other("4054 source animation set absent"))?;
    let mut durations = Vec::new();
    for index in [1, 2] {
        let address = ClipAddress {
            disk: file.disk,
            set: 0x1401,
            index,
            slot: 0,
        };
        let offset = Kods::parse(&source_set, 0)?
            .internal_address(address.member() as usize)?
            .ok_or_else(|| io::Error::other("4054 source motion absent"))?;
        let animation = fas::parse(&source_set[offset..], 65_536, fas::Limits::default())?
            .ok_or_else(|| io::Error::other("4054 source FAS absent"))?;
        durations.push(animation.duration);
        if index == 2 {
            for name in MESHES {
                let track = animation
                    .tracks
                    .iter()
                    .find(|track| track.name_bytes() == name)
                    .expect("4054 authored mesh track");
                let visibility = track
                    .channels
                    .iter()
                    .find(|channel| channel.type_id == 22)
                    .expect("4054 loop constant visibility");
                assert_eq!(visibility.key_count, 1);
                let fas::Keys::Float(keys) = &visibility.keys else {
                    panic!("4054 type22 Float keys")
                };
                assert_eq!((keys[0].time, keys[0].value), (0.0, 1.0));
            }
        }
    }
    assert_eq!(durations, [36.0, 38.0]);
    let segments = chain::segments(&model, 65_536)?;
    let tree_segment = segments
        .iter()
        .position(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| io::Error::other("4054 FSS absent"))?;
    let tree = ssf::parse(&segments[tree_segment], 65_536, 65_536)?;
    assert_eq!(segments[tree_segment].offset, 33_584);
    assert_eq!(tree.nodes.len(), 16);
    // FSS exposes all sixteen source bytes; FAS name_bytes() above is trimmed.
    // Keep exact padded identity here and in the retained/sample checks below.
    let mesh_names = MESHES.map(|name| {
        let mut raw = [0u8; 16];
        raw[..name.len()].copy_from_slice(name);
        raw
    });
    let mesh_nodes = mesh_names
        .iter()
        .map(|name| {
            tree.nodes
                .iter()
                .position(|node| node.name == Some(name.as_slice()))
                .expect("4054 authored mesh node with exact sixteen-byte identity")
        })
        .collect::<Vec<_>>();
    assert_eq!(mesh_nodes, [1, 3, 5, 7, 9, 12]);
    for &node in &mesh_nodes {
        assert_eq!(tree.nodes[node].floats::<1>(0x20)?, [0.0]);
        assert_ne!(
            tree.nodes[node].attributes()? & scene::RENDER_VISIBILITY_GATE,
            0
        );
    }
    let options = scene::BuildOptions {
        specified_camera: Some(false),
        specified_camera_sets_bucket: false,
        ..Default::default()
    };
    let stored = scene::build_tree(&model, &segments, tree_segment, &options)?;
    for &node in &mesh_nodes {
        assert!(
            !stored
                .list
                .items
                .iter()
                .any(|item| item.node_index == node as u32)
        );
    }
    let mut world = World::new(build, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(4054, 0, Some(file), 0)? else {
        return Err(io::Error::other("4054 component actor allocation failed"));
    };
    {
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.anim.set_data_attached();
        actor.modelling_selector = Some(1);
        actor.set_animation_slot(0, 0x1401);
    }
    // USA38E04C/38E090 calls SwitchMotionDirect2BB590, which also owns
    // the derived Main's direct count. SC23 reaches that same ordinary path;
    // raw AnimationDriver::park only fills the base controller's request ring.
    for (index, behaviour, repeats) in [(1u32, 7u32, 0i32), (2, 6, -1)] {
        world.execute(
            &mut assets,
            EngineRequest::Actor(ActorCommand {
                origin: RequestOrigin {
                    tick: 0,
                    slot: 0,
                    mode: 1,
                    script: 0,
                },
                command: DecodedCommand {
                    offset: 0,
                    header: 0x0021_0423,
                    opcode: 0x23,
                    argument: 0x21,
                    operand_count: 4,
                    keep_going: false,
                    operands: vec![4054, behaviour, 0x0100_0000 | index, repeats as u32],
                },
            }),
        )?;
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.animation.direct_motion_count, index);
        assert_eq!(actor.animation.motion_status, 2);
        assert_eq!(actor.anim.parked(), index as usize);
    }
    let assert_picture =
        |world: &World, cache: &mut PublicationCache, expected: f32| -> io::Result<_> {
            let publications = cache.poses(&world.actors, AnimationLimits::default());
            let published = publications
                .iter()
                .find(|row| row.actor == id)
                .expect("4054 published pose");
            let (pose, _) = ScenePose::from_published(
                &tree,
                segments[tree_segment].offset,
                &PublishedActor::from_pose(published),
            )?;
            let prepared =
                scene::build_tree_posed(&model, &segments, tree_segment, &options, &pose)?;
            for &node in &mesh_nodes {
                let live = published
                    .tracks
                    .object_visibilities()
                    .iter()
                    .find(|row| {
                        row.object.tree_offset == segments[tree_segment].offset
                            && row.object.node == node
                    })
                    .expect("4054 retained mesh visibility");
                assert_eq!(Some(live.name.as_slice()), tree.nodes[node].name);
                assert_eq!(live.value, expected);
                assert_eq!(pose.node(node).visibility, Some(expected));
                assert!(!pose.node(node).visibility_gate_enabled);
                assert_eq!(
                    prepared
                        .list
                        .items
                        .iter()
                        .any(|item| item.node_index == node as u32),
                    expected >= 0.5,
                    "4054 node{node} at frame{}",
                    published.frame
                );
            }
            assert!(prepared.diagnostics.is_empty());
            Ok(publications)
        };
    let mut cache = PublicationCache::default();
    let mut saw_once = false;
    let mut first = None;
    let mut loop_pictures = 0;
    let mut loop_frames = std::collections::BTreeSet::new();
    let mut previous_loop_frame: Option<f32> = None;
    let mut loop_wraps = 0;
    // Authored durations only bound this component regression, not the effect.
    for _ in 0..(durations[0] + 2.0 * durations[1] + 2.0) as usize {
        world.run_actors(&mut assets, 1.0)?;
        let actor = world.actors.get(id).unwrap();
        if actor
            .animation
            .pose
            .clip()
            .is_none_or(|clip| clip.index != 2)
        {
            continue;
        }
        let sampled = mesh_names
            .iter()
            .map(|name| {
                let track = (0..actor.animation.pose.len())
                    .find(|&track| actor.animation.pose.raw_name(track) == *name)
                    .expect("4054 loop sampled track with exact sixteen-byte identity");
                actor.animation.pose.row(track).unwrap().visibility
            })
            .collect::<Vec<_>>();
        saw_once |= sampled.iter().all(|value| *value == Some(1.0));
        let no_store = sampled.iter().all(Option::is_none);
        if first.is_none() && !no_store {
            continue;
        }
        assert!(
            saw_once,
            "sample original constant before its no-store continuation"
        );
        assert!(
            actor.auto_rate.node_visibilities().is_empty(),
            "source loop does not need an AutoRate visibility channel"
        );
        let frame = actor.animation.pose.frame();
        assert_eq!(frame, actor.anim.counter());
        assert_eq!(actor.animation.direct_motion_count, 1);
        assert_eq!(actor.animation.motion_status, 2);
        assert_eq!(actor.anim.running().unwrap().repeats, -1);
        assert_eq!(actor.anim.end_frame(), Some(durations[1]));
        let publications = assert_picture(&world, &mut cache, 1.0)?;
        if first.is_none() {
            assert!(
                no_store,
                "first picture skips the one-time visibility receipt"
            );
            first = Some((WorldState::capture(&world), publications.clone()));
        }
        let held = assert_picture(&world, &mut cache, 1.0)?;
        assert!(Arc::ptr_eq(&publications[0].tracks, &held[0].tracks));
        if let Some(previous) = previous_loop_frame {
            let next = previous + 1.0;
            assert_eq!(
                frame,
                if next == durations[1] { 0.0 } else { next },
                "one native frame per Run, wrapping at the authored loop endpoint"
            );
            loop_wraps += usize::from(frame < previous);
        }
        previous_loop_frame = Some(frame);
        loop_frames.insert(frame.to_bits());
        loop_pictures += 1;
    }
    assert!(
        loop_pictures >= durations[1] as usize,
        "check every phase of a complete source loop: pictures={loop_pictures}, frames={loop_frames:?}"
    );
    assert_eq!(
        loop_frames,
        (0..durations[1] as u32)
            .map(|frame| (frame as f32).to_bits())
            .collect::<std::collections::BTreeSet<_>>(),
        "fresh pictures must cover every authored loop phase, not repeat a held pose"
    );
    assert!(loop_wraps >= 1, "fresh pictures must span a real loop wrap");
    world.actors.get_mut(id).unwrap().anim.stop();
    world.run_actors(&mut assets, 1.0)?;
    assert_picture(&world, &mut cache, 1.0)?;
    let (saved, first_publications) = first.expect("4054 no-store continuation reached");
    saved.restore(&mut world)?;
    assert_eq!(assert_picture(&world, &mut cache, 1.0)?, first_publications);
    let actor = world.actors.get_mut(id).unwrap();
    let colour_model = actor.animation.colours.as_ref().unwrap();
    for &node in &mesh_nodes {
        let ordinal = colour_model
            .layout
            .nodes
            .iter()
            .position(|entry| {
                entry.object.tree_offset == segments[tree_segment].offset
                    && entry.object.node == node
            })
            .expect("4054 retained object identity");
        actor
            .animation
            .applied
            .write_visibility_for_node(colour_model, ordinal as u32, 0.0)?;
    }
    assert_picture(&world, &mut cache, 0.0)?;
    println!(
        "AURA4054_RETAINED_VISIBILITY source=USA model1 set1401 onset1/loop2 first_picture_after_no_store=true loop_pictures={loop_pictures} loop_phases={} loop_wraps={loop_wraps} meshes=6 checkpoint_restore=true explicit_hide=true",
        loop_frames.len()
    );
    Ok(())
}
