use super::*;

#[test]
#[ignore = "requires LYCORIS_GAME_PATH and LYCORIS_APP_TEST_OUTPUT; source pickup geometry"]
fn source_item_pop_publishes_animated_geometry() -> Result<(), Box<dyn std::error::Error>> {
    use crate::geometry_view::{CaptureTarget, FrameRequest, GeometryView};
    use crate::scene_pass::{LivePlacement, PreparedSceneContent, SceneOptions, ScenePackage};
    use egui_wgpu::wgpu;
    use lycoris_engine::game_state::{ReturnLocation, SeedSource};
    use lycoris_formats::{chain, source, ssf, vfs};
    let mut request = real_native_title_request()?;
    let (assets, _, _) = lycoris_session_assets::SourceAssets::open(&request.game_path)?;
    let (mut seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
    assert!(report.finished);
    let ready = seed.ready_mut().unwrap();
    let debug_chest = std::env::var_os("LYCORIS_ITEM_POP_DEBUG_CHEST").is_some();
    let location = if debug_chest {
        ReturnLocation {
            map: 994,
            position: [15, -10, 590],
        }
    } else {
        ReturnLocation {
            map: 121,
            position: [-3010, 782, -1833],
        }
    };
    let position = [
        location.position[0] as f32,
        location.position[1] as f32,
        location.position[2] as f32,
        1.,
    ];
    let posture = [0., 0., 0., 1.];
    ready.entry.active_map = Some(location.map);
    ready.entry.return_location = Some(location);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.entry.hero_posture = posture.map(f32::to_bits);
    ready.state.config.set_return_location(location);
    ready.state.config.set_hero_position(position);
    ready.state.config.set_hero_posture(posture);
    ready.state.config.set_startup_script(0, 0);
    ready.state.set_config_event_flag(0, false);
    ready
        .state
        .set_config_event_flag(lycoris_engine::flags::GAME_MODE_CHANGED_FLAG, false);
    request.accuracy_preview = true;
    request.widescreen = std::env::var_os("LYCORIS_ITEM_POP_WIDESCREEN").is_some();
    request.field_entry = Some(SeedSource::DebugR2);
    request.session_seed = Some(seed);
    let (mut session, _) = start_session(&request, || false)?;
    let output =
        PathBuf::from(std::env::var_os("LYCORIS_APP_TEST_OUTPUT").ok_or("output required")?);
    std::fs::create_dir_all(&output)?;
    let source = source::open_source(&request.game_path, source::DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), source::DEFAULT_READ_LIMIT as usize);
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let target = CaptureTarget::console_draw_target();
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut samples = Vec::new();
    let mut captured = Vec::new();
    let mut model_bytes = None;
    let mut retained_content = PreparedSceneContent::default();
    let mut retained_view: Option<GeometryView> = None;
    for tick in 0..650 {
        let mask = if tick == 240 {
            lycoris_engine::pad::CROSS
        } else {
            0
        };
        pad.sample(true, mask, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        session.run()?;
        if let Some(frame) = session
            .world()
            .dissolve_frame
            .filter(|frame| frame.capture_pending)
        {
            session.set_dissolve_capture_ready(frame.id);
        }
        let Some(snapshot) = session.latest() else {
            continue;
        };
        let snapshot = snapshot.snapshot();
        let Some(actor) = snapshot
            .actors
            .iter()
            .find(|actor| actor.character == 4013 && actor.animation_index == Some(4))
        else {
            continue;
        };
        let Some(published) = snapshot.poses.iter().find(|pose| pose.actor == actor.id) else {
            continue;
        };
        let frame = published.frame as u32;
        if ![0, 5, 10, 17, 24, 35, 50, 70].contains(&frame) || captured.contains(&frame) {
            continue;
        }
        captured.push(frame);
        let mut particle_frames = Vec::new();
        for owner in snapshot
            .particle_actors
            .iter()
            .filter(|owner| owner.actor == actor.id)
        {
            for binding in &owner.bindings {
                let engine = &session.world().particles.engines[binding.engine];
                for emitter_id in &engine.emitters {
                    let emitter = &session.world().particles.emitters[*emitter_id];
                    use lycoris_engine::particles::math;
                    let origin = math::transform([0., 0., 0., 1.], &emitter.frame.emitter);
                    let returned = math::transform(
                        math::transform(origin, &emitter.frame.engine_inverse),
                        &engine.matrix,
                    );
                    let error = origin
                        .into_iter()
                        .zip(returned)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0., f32::max);
                    particle_frames.push(serde_json::json!({"node":owner.pack.tree[binding.material].node_index,"emitter":emitter.frame.emitter,"engine":engine.matrix,"inverse":emitter.frame.engine_inverse,"origin":origin,"returned":returned,"roundtrip_error":error}));
                    assert!(
                        error < 0.01,
                        "particle engine frame displaces emission origin by {error}: {origin:?} -> {returned:?}"
                    );
                }
            }
        }

        let address = format!(
            "{}#0.{}/1~0",
            actor.file.unwrap().0,
            actor.modelling_selector.unwrap()
        );
        if model_bytes.is_none() {
            model_bytes = Some(files.read(&address.parse()?)?);
        }
        let bytes = model_bytes.as_ref().unwrap();
        let segments = chain::segments(&bytes, 65536)?;
        let segment = segments
            .iter()
            .find(|segment| segment.magic == *b"FSS\0")
            .ok_or("effect tree required")?;
        let tree = ssf::parse(segment, 65536, 65536)?;
        let (pose, stats) = lycoris_render::pose::ScenePose::from_published(
            &tree,
            segment.offset,
            &lycoris_render::published::PublishedActor::from_pose(published),
        )?;
        assert_eq!(stats.unbound, 0);
        let root = lycoris_render::published::placement_matrix(actor.placement)?;
        let worlds = lycoris_render::pose::evaluate_tree_posed(
            &tree,
            segment.offset,
            root,
            lycoris_assets::transform::ScaleFlagMode::ForceInherit,
            65536,
            &pose,
        )?;
        let geometry = lycoris_render::pose::prepare_posed(
            &segments,
            root,
            lycoris_assets::transform::ScaleFlagMode::ForceInherit,
            lycoris_formats::model::Limits {
                records: 65536,
                vertices: 1000000,
                triangles: 1000000,
            },
            &pose,
        )?;
        samples.push(serde_json::json!({"tick":snapshot.tick.0,"frame":frame,"position":actor.placement.position.as_array(),
            "geometry":geometry.iter().map(|instance|serde_json::json!({"node":instance.attachment.map(|attachment|attachment.node),"meshes":instance.prepared.meshes.iter().map(|mesh|serde_json::json!({"positions":mesh.geometry.positions,"triangles":mesh.geometry.triangles,"uvs":mesh.geometry.uvs})).collect::<Vec<_>>()})).collect::<Vec<_>>(),
            "particle_frames":particle_frames,"sprites":snapshot.sprites.iter().filter(|sprite|snapshot.particle_actors.iter().filter(|owner|owner.actor == actor.id).any(|owner|owner.bindings.iter().any(|binding|binding.engine == sprite.engine))).map(|sprite|format!("{sprite:?}")).collect::<Vec<_>>(),
            "effect_actors":snapshot.actors.iter().filter(|entry|entry.character == 4013).map(|entry|format!("{entry:?}")).collect::<Vec<_>>(),
            "published":format!("{published:?}"),"nodes":tree.nodes.iter().enumerate().map(|(index,node)|serde_json::json!({
                "name":String::from_utf8_lossy(node.name.unwrap_or_default()).trim_end_matches('\0'),
                "pose":format!("{:?}",pose.node(index)),"world":worlds[index].map(|matrix|matrix.world)
            })).collect::<Vec<_>>() }));
        let packages = [ScenePackage {
            model_camera_binding: None,
            renderer_constructor_flags_59d: None,
            filter_capture_mode: None,
            prepared_materials: None,
            label: "source pickup effect".into(),
            bytes: &bytes,
            position: [0.; 3],
            model_index: 1,
            receiver: false,
            focus: true,
            hidden_nodes: &[],
            palette_morph: actor.palette_morph,
            node_palette_morphs: &[],
            texture_modifiers: &[],
            static_texture_comparison: false,
            colour_rate: actor.colour_rate,
            bustup: None,
        }];
        let live = [Some(LivePlacement {
            root,
            pose: &pose,
            page: u64::from(frame) + 1,
            colour_page: 0,
            node_colour_rates: &[],
            shadow_colour_rate: [1.; 4],
        })];
        let mut prepared = PreparedSceneContent::default();
        let mut particle_sources = Vec::new();
        for owner in snapshot
            .particle_actors
            .iter()
            .filter(|owner| owner.actor == actor.id && owner.drawn)
        {
            let pack = lycoris_render::particle_draw::prepare_pack(&owner.pack)?;
            let bindings = owner
                .bindings
                .iter()
                .map(|binding| (binding.engine, binding.material))
                .collect::<Vec<_>>();
            let mut draws = lycoris_render::particle_draw::map_draws_of(
                &owner.pack,
                &pack,
                &bindings,
                &snapshot.sprites,
                1,
                &mut Vec::new(),
                false,
            )?;
            for draw in &mut draws {
                let rate = owner
                    .bindings
                    .iter()
                    .enumerate()
                    .find_map(|(index, binding)| {
                        (owner.pack.tree.get(binding.material)?.node_index
                            == draw.node_index as usize)
                            .then(|| owner.object_colour_rates.get(index).copied())
                            .flatten()
                    })
                    .unwrap_or(owner.colour_rate);
                draw.set_programmable_colour_rate(rate);
            }
            particle_sources.push(crate::scene_pass::ParticleSourceDraws {
                pack: Arc::clone(&owner.pack),
                draws,
            });
        }
        let particles = crate::scene_pass::SceneParticles {
            tick: snapshot.tick.0,
            page: Some(Arc::new(snapshot.sprites.clone())),
            sources: particle_sources,
            tails: snapshot.tails.clone(),
            notes: Vec::new(),
        };
        prepared.prepare_picture(
            &packages,
            &live,
            None,
            Some(&particles),
            SceneOptions::default(),
            None,
        )?;
        let view = GeometryView::new_with_scene_content(
            &device,
            &queue,
            &packages,
            &live,
            target,
            SceneOptions::default(),
            None,
            Some(&prepared),
        )?;
        let camera = lycoris_render::view::camera_from_frame(
            &lycoris_assets::camera::CameraProjectionState::background_defaults(640, 448),
            snapshot
                .camera_frame
                .as_ref()
                .ok_or("field camera required")?,
        )?;
        view.render_frame(
            &device,
            &queue,
            &FrameRequest {
                projected: &[],
                clip: camera.wgpu_clip()?,
                view: *camera.view(),
                viewport: None,
                background: wgpu::Color {
                    r: 0.1,
                    g: 0.1,
                    b: 0.1,
                    a: 1.,
                },
                shadows: &[],
                camera: Some(&camera),
                focus: None,
                shadow_clip: None,
            },
        )?;
        let pixels = view.read_pixels(&device, &queue)?;
        let mut encoder = png::Encoder::new(
            std::fs::File::create(output.join(format!("item-pop-{frame:02}.png")))?,
            target.width,
            target.height,
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&pixels)?;
        retained_content.prepare_picture(
            &packages,
            &live,
            None,
            Some(&particles),
            SceneOptions::default(),
            None,
        )?;
        match retained_view.as_mut() {
            None => {
                retained_view = Some(GeometryView::new_with_scene_content(
                    &device,
                    &queue,
                    &packages,
                    &live,
                    target,
                    SceneOptions::default(),
                    None,
                    Some(&retained_content),
                )?)
            }
            Some(view) => {
                view.rewrite_scene_content(
                    &device,
                    &queue,
                    &packages,
                    &live,
                    None,
                    Some(&retained_content),
                )?;
            }
        }
        let retained = retained_view.as_ref().unwrap();
        retained.render_frame(
            &device,
            &queue,
            &FrameRequest {
                projected: &[],
                clip: camera.wgpu_clip()?,
                view: *camera.view(),
                viewport: None,
                background: wgpu::Color {
                    r: 0.1,
                    g: 0.1,
                    b: 0.1,
                    a: 1.,
                },
                shadows: &[],
                camera: Some(&camera),
                focus: None,
                shadow_clip: None,
            },
        )?;
        let retained_pixels = retained.read_pixels(&device, &queue)?;
        let mut encoder = png::Encoder::new(
            std::fs::File::create(output.join(format!("item-pop-{frame:02}-retained.png")))?,
            target.width,
            target.height,
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&retained_pixels)?;
        assert!(
            pixels == retained_pixels,
            "retained pickup effect diverged at frame {frame}: {}",
            crate::geometry_view::pixel_diff_summary(&pixels, &retained_pixels, target.width)
        );
    }
    std::fs::write(
        output.join("source-item-pop.json"),
        serde_json::to_vec_pretty(&samples)?,
    )?;
    assert!(
        captured.contains(&35),
        "source pickup never reached midpoint: {captured:?}"
    );
    Ok(())
}
