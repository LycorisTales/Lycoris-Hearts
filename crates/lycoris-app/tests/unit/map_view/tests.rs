use super::*;
use crate::catalog;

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
            class: (0, 1),
            object_flags: 0,
            world: None,
            local_sphere: None,
        },
        lycoris_render::map_scene::RuntimeVisibilityNode {
            node_index: 1,
            parent: Some(0),
            name: Some(b"gate_child".to_vec()),
            class: (0, 1),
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

/// SetBgDisp 274328 hid the map, then ChangeBgZone 273D60 showed "Zone1":
/// the map draws per object, the shown Zone object alone. With no object
/// shown the whole-map hide stands.
#[test]
fn a_zone_shown_after_a_hide_draws_the_map_per_object() {
    use lycoris_engine::background::{BackgroundVisibility, LandscapeVisibility};
    let node = |index: u32, name: &[u8]| lycoris_render::map_scene::RuntimeVisibilityNode {
        node_index: index,
        parent: None,
        name: Some(name.to_vec()),
        class: (0, 1),
        object_flags: 0,
        world: None,
        local_sphere: None,
    };
    let placements = [PlacementFacts {
        model_index: 0,
        tree_index: 0,
        segment_index: 0,
        nodes: 2,
        items: 2,
        hidden_at_spawn: 0,
        hidden_by_script: 0,
        hidden_by_script_nodes: Vec::new(),
        hidden_by_script_named: Vec::new(),
        visibility_nodes: vec![node(0, b"Zone1"), node(1, b"Floor")],
        lod_groups: Vec::new(),
        hidden_at_spawn_named: Vec::new(),
        zone_named: Vec::new(),
        hidden_by_zone_named: Vec::new(),
        lights: 0,
        receiver: true,
    }];
    let landscape = LandscapeVisibility::default();
    let mut visibility = BackgroundVisibility::default();
    visibility.set_display(0, false);
    visibility.change_zone(0, 1);
    assert!(zone_draws_while_hidden(&placements, &visibility));
    assert_eq!(
        compose_live_hidden_nodes(&placements, &[], Vec::new(), &visibility, &landscape),
        vec![(0, 1)]
    );
    visibility.change_zone(0, 2);
    assert!(!zone_draws_while_hidden(&placements, &visibility));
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
