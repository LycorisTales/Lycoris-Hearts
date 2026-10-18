use super::*;

#[test]
fn live_visibility_composes_entry_prefix_children_and_group_override() -> std::io::Result<()> {
    use lycoris_engine::{
        background::{
            BackgroundVisibility, LandscapeVisibility, LandscapeVisibilityRequest,
            VisibilityRequest, VisibilityTarget,
        },
        commands::DecodedCommand,
    };

    let nodes = vec![
        lycoris_render::map_scene::RuntimeVisibilityNode {
            node_index: 0,
            parent: None,
            name: Some(b"EVA_gate".to_vec()),
            object_flags: 0,
            world: None,
            local_sphere: None,
        },
        lycoris_render::map_scene::RuntimeVisibilityNode {
            node_index: 1,
            parent: Some(0),
            name: Some(b"gate_child".to_vec()),
            object_flags: 0,
            world: None,
            local_sphere: None,
        },
    ];
    let placements = [PlacementFacts {
        model_index: 0,
        tree_index: 0,
        segment_index: 0,
        nodes: 2,
        items: 2,
        hidden_at_spawn: 0,
        hidden_by_script: 1,
        hidden_by_script_nodes: vec![0],
        hidden_by_script_named: Vec::new(),
        visibility_nodes: nodes,
        lod_groups: Vec::new(),
        hidden_at_spawn_named: Vec::new(),
        zone_named: Vec::new(),
        hidden_by_zone_named: Vec::new(),
        lights: 0,
        receiver: true,
    }];
    let terrain = [TerrainFacts {
        group: 0,
        kind: Some(GroupKind::Normal),
        id: 2,
        triangles: 1,
        disabled: false,
        selected: true,
        attached_tree: Some(0),
        attached_node: Some(1),
        attached_name: Some("gate_child".into()),
    }];
    let mut name = [0; lycoris_engine::background::VISIBILITY_NAME_BYTES];
    name[..8].copy_from_slice(b"EVA_gate");
    let mut visibility = BackgroundVisibility::default();

    visibility.push(
        VisibilityRequest {
            slot: 0,
            target: VisibilityTarget::Named,
            value: 1.0,
            with_children: true,
            light_shadow_mode: None,
            name,
            name_len: 8,
        },
        8,
    )?;
    let mut groups = LandscapeVisibility::default();

    groups.push(
        LandscapeVisibilityRequest {
            slot: 0,
            kind: 0,
            id: 2,
            hidden: true,
        },
        8,
    )?;
    assert_eq!(
        compose_live_hidden_nodes(&placements, &terrain, vec![(0, 0)], &visibility, &groups,),
        vec![(0, 1)]
    );

    // Keep DecodedCommand in this test's imports intentional: the engine
    // publication is typed, never reconstructed from raw script words in
    // the renderer.
    let _typed_boundary: Option<DecodedCommand> = None;
    Ok(())
}

#[test]
fn the_tick_light_rate_rewrites_the_prepared_manager_list() -> std::io::Result<()> {
    use lycoris_render::lighting::{LightAnimationClock, LiveLightRate, LiveLightRates};
    let record = lycoris_formats::tgil::LightRecord {
        kind: 0,
        per_object_direction: 0,
        distance_attenuation: 0,
        guaranteed_row: 0,
        target_node: 0,
        colour: [1.0, 1.0, 1.0],
        intensity: 0.4295018,
        inner_angle: 30.0,
        outer_angle: 60.0,
        attenuation_start: 1.0,
        authored_cone_coefficients: [1.0, 1.0],
        spot_cutoff: 0.0,
        attenuation_end: 2.0,
        group_mask: 1,
        attenuation_kind: 0,
        casts_shadow: 1,
        attenuation_cull: 0,
        additional_only: 0,
        shadow_weight_scale: 70.0,
        additional_enabled: 0,
        flag_41: 0,
        require_above: 0,
        reserved: [0; 13],
    };
    let base = crate::materials::LightBindings::new(
        "212/3~0".to_owned(),
        vec![crate::materials::SceneLight {
            // The map-6 light the room's walls and floor are lit by.
            name: Some("Omni_c01".to_owned()),
            node_index: 1,
            record,
            base: lycoris_assets::lights::BaseParameters {
                position: [0.0, 10.0, 0.0, 1.0],
                direction: [0.0, 1.0, 0.0, 1.0],
            },
        }],
    )?;
    assert_eq!(base.prepared[0].intensity, 0.4295018);
    let rates = LiveLightRates {
        day_frame: 34.29516,
        map_animation_frame: Some(407.0),
        lights: vec![LiveLightRate {
            name: "Omni_c01".to_owned(),
            clock: LightAnimationClock::MapAnimation,
            frame: 407.0,

            intensity: Some(0.3308794),
            colour: None,
            colour_lanes: [None; 3],
            refusals: Vec::new(),
        }],
    };
    let (applied, notes) = super::tick_map_lighting(&base, None, Some(&rates));
    // The authored-rate measurement switch suppresses it; without one it
    // applies. `day` is supplied to this helper as a day-only sample by
    // the caller and therefore remains a valid live rewrite.
    if std::env::var_os("LYCORIS_LIGHT_RATE")
        .is_some_and(|value| value.to_string_lossy().eq_ignore_ascii_case("off"))
    {
        return Ok(());
    }
    assert_eq!(applied.prepared[0].intensity, 0.3308794);
    assert_ne!(applied.shading_digest(), base.shading_digest());
    // The preparation's own list is untouched, so the next tick re-applies
    // from the same authored baseline rather than compounding.
    assert_eq!(base.prepared[0].intensity, 0.4295018);
    assert!(
        notes.iter().any(|note| note.contains("Omni_c01")
            && note.contains("map-animation")
            && note.contains("407")),
        "{notes:?}"
    );
    Ok(())
}

#[test]
fn the_world_clock_resolves_the_day_frame_the_engine_builds() {
    assert_eq!(day_frame_from_world_clock(0), 0.0);
    // A whole day is 5,184,000 ticks and wraps to 0.
    assert_eq!(day_frame_from_world_clock(0x004F_1A00), 0.0);
    // Midday is half the day's ticks.
    let noon = day_frame_from_world_clock(0x004F_1A00 / 2);
    assert!(
        (noon - (0x004F_1A00 / 2) as f64 / 43563.0).abs() < 1e-3,
        "{noon}"
    );
    // `1 - Map6`'s live counter, and the frame `console-compare` resolves
    // its ambient at.
    let map6 = day_frame_from_world_clock(8_538_780);
    assert!((map6 - 77.0098).abs() < 1e-3, "{map6}");
    // The frame stays inside the 0..120 band the controls are documented at.
    for ticks in [
        1,
        3_600,
        216_000,
        0x004F_1A00 - 1,
        0x70C8_1200u32 as i32 - 1,
    ] {
        let frame = day_frame_from_world_clock(ticks);
        assert!((0.0..=120.0).contains(&frame), "{ticks} -> {frame}");
    }
}

#[test]
fn the_preparation_revision_covers_what_changes_a_prepared_scene() {
    let controls = EnvironmentControls::default();
    assert_eq!(
        controls.revision(),
        EnvironmentControls::default().revision()
    );
    let evening = EnvironmentControls {
        day_frame: 60.0,
        ..controls
    };
    assert_eq!(controls.revision(), evening.revision());
    assert!(!controls.requires_preparation(&evening));
    let authored = EnvironmentControls {
        script_visibility: ScriptVisibility::Ignore,
        ..controls
    };
    assert_ne!(controls.revision(), authored.revision());
    let ground = EnvironmentControls {
        groups: GroupSelection::none().with(GROUP_NORMAL),
        ..controls
    };
    assert_ne!(controls.revision(), ground.revision());
    assert!(controls.requires_preparation(&ground));
    let background = EnvironmentControls {
        background: BackgroundColour { rgb: [1, 2, 3] },
        ..controls
    };
    assert_eq!(controls.revision(), background.revision());
    assert!(!controls.requires_preparation(&background));
    let widescreen = EnvironmentControls {
        display: DisplayMode::SixteenNine,
        ..controls
    };
    assert_eq!(
        controls.revision(),
        widescreen.revision(),
        "the aspect is not a preparation input"
    );
    assert!(!controls.requires_preparation(&widescreen));
}

fn state_with_map(map: u32) -> MapViewState {
    let mut state = MapViewState {
        console: Vec::new(),
        console_refusals: Vec::new(),
        ..MapViewState::default()
    };
    assert!(state.select(map));
    state
}

/// A minimal prepared map, for the state machine tests. It carries no
/// bytes: nothing here builds a scene.
fn stub(map: u32, cameras: usize) -> Box<PreparedMap> {
    Box::new(PreparedMap {
        animation: None,
        scripts: None,
        map,
        disk: map + 206,
        address: format!("{}/3~0", map + 206),
        scene: Vec::new(),
        capture_mode: 1,
        retain_camera_visibility: true,
        terrain_data: None,
        terrain_present: true,
        controls: EnvironmentControls::default(),
        placements: Vec::new(),
        terrain: Vec::new(),
        lights: Vec::new(),
        schedules: Vec::new(),
        live_day: None,
        cameras: (0..cameras)
            .map(|index| AuthoredCamera {
                index,
                tree_segment: 0,
                node_index: index,
                name: Some(format!("Camera{index:02}")),
                projection: CameraProjectionState::background_defaults(640, 448),
                world: IDENTITY,
                target_node: None,
            })
            .collect(),
        ambient: None,
        live_lights: None,
        pose: None,
        report: map_scene::MapSceneReport {
            map,
            ..Default::default()
        },
        blocked: None,
        unsupported: Vec::new(),
    })
}

#[test]
fn map_package_publishes_the_cached_capture_mode_without_reparsing() {
    let mut prepared = stub(6, 0);
    assert_eq!(
        map_package(&prepared, &[], false).filter_capture_mode,
        Some(1)
    );
    prepared.capture_mode = 0;
    // Invalid chain bytes establish that the picture transition does not
    // re-read a package whose loader already settled the capture mode.
    prepared.scene = vec![0xff];
    assert_eq!(
        map_package(&prepared, &[], false).filter_capture_mode,
        Some(0)
    );
}

#[test]
#[ignore = "requires USA source; classify fountain map for retained visibility"]
fn fountain_map_supports_retained_camera_visibility() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| other("LYCORIS_GAME_PATH is required"))?;
    let source = open_source(std::path::Path::new(&path), DEFAULT_READ_LIMIT)?;
    let mut vfs = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let bytes = vfs.read(&"610/3~0".parse()?)?;
    assert!(supports_retained_camera_visibility(&bytes)?);
    Ok(())
}

#[test]
fn selection_is_a_request_and_a_late_reply_for_another_map_is_dropped() {
    let mut state = state_with_map(6);
    assert_eq!(state.state(), LoadState::Loading);
    assert!(!state.select(6), "selecting the same map is not a reload");
    assert!(state.select(312), "another map is");
    // The map 6 preparation finishes after the user moved to 312.
    state.finish(6, Ok(stub(6, 1)));
    assert!(state.prepared().is_none());
    assert_eq!(state.state(), LoadState::Loading);
    state.finish(312, Ok(stub(312, 2)));
    assert_eq!(state.state(), LoadState::Ready);
    assert_eq!(state.prepared().map(|map| map.map), Some(312));
    assert!(state.needs_build());
    state.mark_built(None);
    assert!(!state.needs_build());
}

#[test]
fn cancel_stops_a_load_in_flight_and_a_failure_is_kept_with_its_reason() {
    let mut state = state_with_map(6);
    state.cancel();
    assert_eq!(state.state(), LoadState::Cancelled);
    assert!(state.requested().is_none());
    assert!(state.message().is_some());
    // Cancelling twice is not an error and does not resurrect a request.
    state.cancel();
    assert_eq!(state.state(), LoadState::Cancelled);

    let mut state = state_with_map(6);
    state.finish(6, Err("slot 3 is not an SLZ block".to_owned()));
    assert_eq!(state.state(), LoadState::Failed);
    assert_eq!(state.message(), Some("slot 3 is not an SLZ block"));
    assert!(state.prepared().is_none());
    // A failed map still shows no scene, so nothing is built.
    assert!(!state.needs_build());
}

#[test]
fn a_preset_that_does_not_exist_is_refused_and_the_previous_one_stays() {
    let mut state = state_with_map(6);
    state.finish(6, Ok(stub(6, 2)));
    assert!(state.set_preset(CameraPreset::Authored(1)).is_ok());
    assert_eq!(state.preset(), &CameraPreset::Authored(1));
    let refused = state.set_preset(CameraPreset::Authored(9));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(state.preset(), &CameraPreset::Authored(1));
    assert!(
        state
            .set_preset(CameraPreset::Console("camera_move".into()))
            .is_err()
    );
    // Switching maps drops a preset that belonged to the previous one and
    // falls back to the map's own entry camera, which every map has.
    assert!(state.select(312));
    assert_eq!(state.preset(), &CameraPreset::Entry);
}

#[test]
fn every_preset_is_offered_or_explained() {
    let mut state = state_with_map(6);
    state.finish(6, Ok(stub(6, 0)));
    let presets = state.presets();
    assert!(
        presets
            .iter()
            .any(|entry| entry.preset == CameraPreset::Orbit)
    );
    assert!(
        presets
            .iter()
            .any(|entry| entry.preset == CameraPreset::FreeFly)
    );
    for entry in &presets {
        assert!(
            entry.enabled || !entry.reason.is_empty(),
            "{} is disabled with no reason",
            entry.label
        );
    }
    // No authored camera and no console frame: both rows are present and
    // both say why.
    assert_eq!(presets.iter().filter(|entry| !entry.enabled).count(), 2);
}

#[test]
fn preset_names_round_trip_through_the_command_line_spelling() -> io::Result<()> {
    for preset in [
        CameraPreset::Orbit,
        CameraPreset::FreeFly,
        CameraPreset::Authored(3),
        CameraPreset::Console("camera_move".to_owned()),
    ] {
        assert_eq!(CameraPreset::parse(&preset.name())?, preset);
    }
    assert_eq!(CameraPreset::parse("7")?, CameraPreset::Authored(7));
    assert_eq!(
        CameraPreset::parse("camera_move")?,
        CameraPreset::Console("camera_move".to_owned())
    );
    assert!(CameraPreset::parse("authored:x").is_err());
    assert!(CameraPreset::parse("console:").is_err());
    Ok(())
}

#[test]
fn controls_that_change_the_record_set_reprepare_and_live_day_redraws() {
    let mut state = state_with_map(6);
    state.finish(6, Ok(stub(6, 1)));
    state.mark_built(None);
    let mut controls = state.controls;
    controls.background = BackgroundColour { rgb: [0, 0, 0] };
    assert!(
        !state.apply_controls(controls),
        "a clear colour is a redraw"
    );
    assert!(state.needs_build());
    state.mark_built(None);
    let mut controls = state.controls;
    controls.day_frame = 61.0;

    assert!(!state.apply_controls(controls), "a day frame redraws live");
    assert_eq!(state.state(), LoadState::Ready);
    assert!(state.needs_build());
    // The preset survives the live update of the same map.
    assert_eq!(state.preset(), &CameraPreset::Entry);
}

#[test]
fn the_free_fly_basis_is_orthonormal_and_y_down() -> io::Result<()> {
    let fly = FreeFly {
        position: [1., 2., 3.],
        yaw: 37.,
        pitch: -12.,
        speed: 10.,
    };
    let basis = fly.basis();
    for (name, vector) in [
        ("right", basis[0]),
        ("down", basis[1]),
        ("forward", basis[2]),
    ] {
        let length: f32 = vector.iter().map(|value| value * value).sum();
        assert!((length - 1.).abs() < 1e-5, "{name} length {length}");
    }
    for (a, b) in [(0usize, 1usize), (1, 2), (0, 2)] {
        let dot: f32 = basis[a].iter().zip(&basis[b]).map(|(x, y)| x * y).sum();
        assert!(dot.abs() < 1e-5, "axes {a}/{b} dot {dot}");
    }
    let level = FreeFly::default();
    assert_eq!(level.basis()[1], [0., 1., 0.], "down is +Y at zero pitch");
    assert_eq!(level.basis()[2], [0., 0., 1.], "forward is +Z");
    let world = fly.world()?;
    assert_eq!([world[0][3], world[1][3], world[2][3]], [1., 2., 3.]);
    Ok(())
}

#[test]
fn the_orbit_and_free_fly_presets_resolve_without_a_prepared_map() -> io::Result<()> {
    let mut state = MapViewState {
        console: Vec::new(),
        console_refusals: Vec::new(),
        ..MapViewState::default()
    };
    // The workspace opens on the map's own entry camera, which is resolved
    // from the prepared map; with none prepared it refuses with its reason
    // rather than inventing a pose.
    assert_eq!(state.preset(), &CameraPreset::Entry);
    assert!(
        state
            .resolve_camera([0.; 3], 100., CaptureTarget::default())
            .is_err()
    );
    state.set_preset(CameraPreset::Orbit).map_err(other)?;
    let orbit = state.resolve_camera([0.; 3], 100., CaptureTarget::default())?;
    assert!(!orbit.game_projection);
    assert!(orbit.viewport.is_none());
    state.set_preset(CameraPreset::FreeFly).map_err(other)?;
    let fly = state.resolve_camera([0.; 3], 100., CaptureTarget::default())?;
    assert!(fly.game_projection);
    // 4:3 inside a 1280x720 target leaves two exact 160-pixel bars.
    assert_eq!(fly.viewport, Some([160, 0, 960, 720]));
    state.controls.display = DisplayMode::SixteenNine;
    let wide = state.resolve_camera([0.; 3], 100., CaptureTarget::default())?;
    assert_eq!(wide.viewport, Some([0, 0, 1280, 720]));
    Ok(())
}

/// The console report reader, against the exact shape
/// `savestate-camera` writes.
#[test]
fn a_console_camera_report_is_read_field_by_field() -> io::Result<()> {
    let text = r#"{
  "camera": {
    "aspect_27c": 1.0317459106445312,
    "auto_near_3dd": 1,
    "factor_274": 0.5,
    "far_2a8": 16770000.0,
    "fov_260": 0.6981316804885864,
    "near_298": 39.56367492675781,
    "scale_x_278": 633.018798828125,
    "screen_centre_284": 2048.0,
    "screen_centre_288": 2048.0,
    "shake_3f0": 0.0,
    "shake_3f4": 0.0,
    "viewport_max_2a0": [2336.0, 2256.0, 16770000.0, 1.0],
    "viewport_min_290": [1760.0, 1840.0, 39.56367492675781, 1.0],
    "world_matrix_90": [
      1.0, 0.0, 0.0, 671.0,
      0.0, 1.0, 0.0, 1187.0,
      0.0, 0.0, 1.0, -3927.0,
      0.0, 0.0, 0.0, 1.0
    ],
    "zmax_3d0": 15728639,
    "zmin_3cc": 0,
    "zoom_254": 1.0,
    "zoom_258": 0.800000011920929
  },
  "map": {
    "map_file_number": 518,
    "map_id": 312,
    "map_id_source": "u16 at gpBackGround+0x04"
  }
}"#;
    let camera = parse_console_camera("camera_move", text)?;
    assert_eq!(camera.map, 312, "map_id_source must not be read as map_id");
    assert_eq!(camera.stored_scale_x, 633.018_8);
    assert_eq!(camera.projection.flag_3dd, 1);
    assert_eq!(camera.world[1][3], 1187.0);
    assert_eq!(camera.placement.depth_3d0, 15_728_639.0);

    let deviation = camera.scale_deviation()?;
    assert!(deviation < 0.001, "sx deviates by {deviation}");
    assert!(parse_console_camera("x", "{}").is_err());
    Ok(())
}

/// Real-asset coverage. Skips with a printed reason when
/// `LYCORIS_GAME_PATH` is unset, so the suite still runs without data.
///
/// Map 6 is the archive `scene-pass.md` and `map-scene.md` both record:
/// 365 draw items after the entry script's `EVA_kabe01` prefix hide takes
/// three nodes, and three authored lights. The 63 objects / 20 accepted
/// LIGHTSTATE rows the wave-3 capture logs record are the map drawn with
/// model 1209, so both halves are asserted here.
#[test]
fn map_six_prepares_with_its_recorded_counts() -> Result<(), Box<dyn std::error::Error>> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    if !Path::new(&path).exists() {
        println!("skipped: LYCORIS_GAME_PATH does not exist");
        return Ok(());
    }
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let source = open_source(Path::new(&path), DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let archive = catalog::map_archive(source.as_ref(), 6, limit)?;
    assert_eq!(archive.file.disk.0, 212, "map 6 is disk 212");
    let prepared = prepare(&archive, &EnvironmentControls::default(), limit)?;
    assert_eq!(prepared.report.objects_placed, 365);
    assert_eq!(prepared.report.lights, 3);
    assert_eq!(prepared.report.shadow_lights, 2);
    assert_eq!(prepared.report.hidden_by_script, 3);
    // The resolved hide list is what `ScenePackage::hidden_nodes` carries,
    // so the submission drops exactly these three nodes rather than the
    // count. All three are in the chain's first `FSS\0` tree.
    let hidden = prepared.script_hidden_nodes();
    assert_eq!(hidden.len(), 3, "{hidden:?}");
    assert!(hidden.iter().all(|(tree, _)| *tree == 0), "{hidden:?}");
    let mut nodes: Vec<u32> = hidden.iter().map(|(_, node)| *node).collect();
    nodes.sort_unstable();
    nodes.dedup();
    assert_eq!(nodes.len(), 3, "the hide list names three distinct nodes");
    // `ScriptVisibility::Ignore` is the authored-visibility configuration
    // `render_baseline.json` was frozen under: no hide is resolved, so the
    // submission is the baseline-comparable one.
    let ignored = prepare(
        &archive,
        &EnvironmentControls {
            script_visibility: ScriptVisibility::Ignore,
            ..EnvironmentControls::default()
        },
        limit,
    )?;
    assert_eq!(ignored.report.hidden_by_script, 0);
    assert!(ignored.script_hidden_nodes().is_empty());
    assert_eq!(ignored.report.objects_placed, 377);
    assert!(
        prepared.is_receiver(),
        "map 6's terrain binds scene objects"
    );
    assert!(
        prepared.unsupported.is_empty(),
        "{:?}",
        prepared.unsupported
    );

    let morning_day = 34.295_158_7;
    let later_day = 77.009_8;
    let morning_ambient = prepared
        .live_ambient_at(morning_day)?
        .ok_or("map 6 retained no ambient bindings")?;
    let later_ambient = prepared
        .live_ambient_at(later_day)?
        .ok_or("map 6 retained no ambient bindings")?;
    assert!((morning_ambient.day_frame - morning_day).abs() < 1e-6);
    assert!((later_ambient.day_frame - later_day).abs() < 1e-6);
    assert_ne!(
        morning_ambient.manager_310, later_ambient.manager_310,
        "map 6's live ambient channel changes across these recorded clocks"
    );
    let morning_rates =
        prepared.live_light_rates_with_objects_for_day(morning_day, Some(407.0), &[])?;
    let later_rates =
        prepared.live_light_rates_with_objects_for_day(later_day, Some(407.0), &[])?;
    assert_eq!(morning_rates.day_frame, morning_day as f32);
    assert_eq!(later_rates.day_frame, later_day as f32);
    let morning_pose = prepared
        .map_pose_with_objects_for_day(morning_day, Some(407.0), &[])?
        .ok_or("map 6 retained no live pose")?;
    let later_pose = prepared
        .map_pose_with_objects_for_day(later_day, Some(407.0), &[])?
        .ok_or("map 6 retained no live pose")?;
    assert_ne!(
        lycoris_render::map_pose::pose_digest(&morning_pose.pose),
        lycoris_render::map_pose::pose_digest(&later_pose.pose),
        "map 6's WLD pose must follow the live day frame"
    );
    let morning_fog = prepared
        .live_fog_at(morning_day)?
        .ok_or("map 6 retained no fog bindings")?;
    let later_fog = prepared
        .live_fog_at(later_day)?
        .ok_or("map 6 retained no fog bindings")?;
    assert_eq!(morning_fog.channels.frame, morning_day as f32);
    assert_eq!(later_fog.channels.frame, later_day as f32);

    let model = catalog::package_bytes(source.as_ref(), "1209#0.1/1~0", limit)?;
    let (objects, rows) = light_state_counts(
        &[&prepared.scene, &model],
        &prepared.address,
        &[&prepared.scene],
        prepared.ambient.as_ref(),
    )?;
    assert_eq!(
        (objects, rows),
        (63, 20),
        "scene-pass.md's wave-3 map6+1209 lighting stage"
    );
    Ok(())
}

fn light_state_counts(
    packages: &[&[u8]],
    light_label: &str,
    light_packages: &[&[u8]],
    ambient: Option<&MapAmbient>,
) -> io::Result<(usize, usize)> {
    let Some(mut bindings) =
        crate::materials::LightBindings::from_packages(light_label, light_packages)?
    else {
        return Ok((0, 0));
    };
    if let Some(map) = ambient {
        bindings.ambient = map.selected(bindings.hemisphere.map(|_| map.manager_310));
    }
    let limits = lycoris_formats::model::Limits {
        records: NODE_LIMIT,
        vertices: 4 * 1024 * 1024,
        triangles: 4 * 1024 * 1024,
    };
    let (mut objects, mut rows) = (0usize, 0usize);
    for package in packages {
        let segments = chain::segments(package, NODE_LIMIT)?;
        let root = lycoris_assets::transform::translated_root([0.; 3])?;
        let instances = lycoris_assets::assembly::prepare(
            &segments,
            root,
            ScaleFlagMode::ForceInherit,
            limits,
        )?;
        let mut world = std::collections::BTreeMap::new();
        let mut mask = std::collections::BTreeMap::new();
        for (tree_segment, segment) in segments
            .iter()
            .enumerate()
            .filter(|(_, segment)| segment.magic == *b"FSS\0")
        {
            let tree = ssf::parse(segment, NODE_LIMIT, NODE_LIMIT)?;
            let worlds = lycoris_assets::transform::evaluate_tree(
                &tree,
                root,
                ScaleFlagMode::ForceInherit,
                NODE_LIMIT,
            )?;
            for (node_index, node) in tree.nodes.iter().enumerate() {
                if let Some(matrices) = worlds.get(node_index).copied().flatten() {
                    world.insert(
                        (tree_segment, node_index),
                        [
                            matrices.world[0][3],
                            matrices.world[1][3],
                            matrices.world[2][3],
                        ],
                    );
                }
                mask.insert((tree_segment, node_index), node.light_mask()?);
            }
        }
        for instance in &instances {
            let Some(source) = instance.attachment else {
                continue;
            };
            let key = (source.tree_segment, source.node);
            let (Some(position), Some(light_mask)) =
                (world.get(&key).copied(), mask.get(&key).copied())
            else {
                continue;
            };
            let state = bindings.object_state(light_mask, position)?;
            objects += 1;
            rows += state.rows.len();
        }
    }
    Ok((objects, rows))
}

/// The completeness dump names one reason per absent node and reports the
/// near-plane outcome the frame actually produced.
#[test]
fn node_draw_rows_name_one_reason_per_absent_node() {
    let mut prepared = stub(6, 0);
    prepared.report.zone_nodes = 1;
    prepared.placements.push(PlacementFacts {
        model_index: MAP_MODEL_INDEX,
        tree_index: 0,
        segment_index: 0,
        nodes: 5,
        items: 3,
        hidden_at_spawn: 1,
        hidden_by_script: 1,
        hidden_by_script_nodes: vec![2],
        hidden_by_script_named: vec![(2, Some("EVA_kabe01x".to_owned()))],
        visibility_nodes: Vec::new(),
        lod_groups: Vec::new(),
        hidden_at_spawn_named: vec![(1, Some("Landscape".to_owned()))],
        zone_named: vec![(4, Some("Zone1_wall".to_owned()))],
        hidden_by_zone_named: vec![(4, Some("Zone1_wall".to_owned()))],
        lights: 0,
        receiver: true,
    });
    let census = vec![
        (0, 0, Some("yuka".to_owned())),
        (0, 1, Some("Landscape".to_owned())),
        (0, 2, Some("EVA_kabe01x".to_owned())),
        (0, 3, Some("AnimCam01".to_owned())),
        (0, 4, Some("Zone1_wall".to_owned())),
        (0, 5, Some("cover02".to_owned())),
    ];
    // `yuka` draws, `cover02` is submitted but wholly near-plane rejected.
    let outcomes = vec![
        (MAP_MODEL_INDEX, 0, 0, 40u32, 37usize),
        (MAP_MODEL_INDEX, 0, 1, 12, 12),
        (MAP_MODEL_INDEX, 5, 0, 227, 0),
    ];
    let rows = node_draw_rows(&prepared, &census, &outcomes);
    let reasons: Vec<Option<&str>> = rows.iter().map(|row| row.absent).collect();
    assert_eq!(
        reasons,
        vec![
            None,
            Some(ABSENT_HIDDEN_AT_SPAWN),
            Some(ABSENT_HIDDEN_BY_SCRIPT),
            Some(ABSENT_NO_RECORDS),
            Some(ABSENT_HIDDEN_BY_ZONE),
            Some(ABSENT_NEAR_PLANE),
        ]
    );
    assert_eq!(rows[0].submissions, 2);
    assert_eq!(rows[0].triangles, 52);
    assert_eq!(rows[0].kept_triangles, 49);
    assert_eq!(rows[5].triangles, 227);
    assert_eq!(rows[5].kept_triangles, 0);
}
