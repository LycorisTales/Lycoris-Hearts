use super::*;

fn character() -> LiveCharacter {
    // `4 - Map312`'s live character 1, field for field out of its own
    // `world.json`.
    LiveCharacter {
        slot: 0,
        number: 1,
        category: "Character".to_owned(),
        disk: 1207,
        modelling_member: 1,
        visible: true,
        no_render: false,
        object_matrix: [
            -0.995494,
            0.0,
            -0.09482563,
            205.24469,
            0.0,
            1.0,
            0.0,
            2070.0,
            0.09482563,
            0.0,
            -0.995494,
            -2860.0054,
            0.0,
            0.0,
            0.0,
            1.0,
        ],
        world_position: [205.24469, 2070.0, -2860.0054],
        identity_pivot: true,
        frame_pixel: Some([335.36566, 164.85455]),
        draw_target_pixel: Some([301.8291, 306.15845]),
        inside_viewport: true,
        behind_eye: false,
        data_slots: vec![
            DataSlot {
                slot: 0,
                kind: 1,
                member: 1,
                packed_set: 1025,
            },
            DataSlot {
                slot: 1,
                kind: 2,
                member: 1,
                packed_set: 2049,
            },
        ],
        running: Some(RunningBlock {
            clip_word: 0x0000_0001,
            animation_slot: 0,
            clip_index: 1,
            kods_member: 2,
            blend_frames_t: 10.0,
        }),
        frame_counter: 98.0,
        blending: false,
        controller_entries: Some(221),
        controller_length: Some(100.0),
        equipment: Vec::new(),
    }
}

#[test]
fn a_null_projection_pixel_is_read_rather_than_refused() -> io::Result<()> {
    let base = r#"{
      "map": {"map_id": 6},
      "characters": [{
        "slot": 0, "number": 1, "modelling_member_08": 1,
        "visible": true, "no_render": false,
        "file": {"category": "Character", "disk": 1207},
        "placement": {
          "object_matrix_90": [1,0,0,4, 0,1,0,5, 0,0,1,6, 0,0,0,1],
          "world_position_9c_ac_bc": [4, 5, 6],
          "pivot_position_1d0": [0,0,0,1],
          "pivot_posture_1e0": [0,0,0,1],
          "pivot_scale_1f0": [1,1,1,1]
        },
        "projection": {
          "frame_pixel": FRAME, "draw_target_pixel": DRAW,
          "inside_viewport": false, "behind_eye": true
        },
        "animation": {"frame_counter_98": 0.0}
      }]
    }"#;
    let directory = std::env::temp_dir().join("lycoris-live-actors-null-projection");
    std::fs::create_dir_all(&directory)?;
    let write = |name: &str, frame: &str, draw: &str| -> io::Result<PathBuf> {
        let path = directory.join(name);
        std::fs::write(&path, base.replace("FRAME", frame).replace("DRAW", draw))?;
        Ok(path)
    };

    let null = write("null.world.json", "null", "null")?;
    let report = read_world(&null)?;
    let character = report
        .characters
        .first()
        .ok_or_else(|| other("no character"))?;
    assert_eq!(character.frame_pixel, None);
    assert_eq!(character.draw_target_pixel, None);
    assert!(character.behind_eye && character.submits());
    assert_eq!(
        ActorPackage::pixel_text(character.frame_pixel),
        "none (the origin is behind the eye)"
    );

    // A present pair still reads as one, and a value that is neither null
    // nor a pair of numbers is still refused: only the report's own
    // explicit null is accepted.
    let present = write("present.world.json", "[12.5, 34.25]", "[1.0, 2.0]")?;
    let read = read_world(&present)?;
    assert_eq!(
        read.characters.first().and_then(|entry| entry.frame_pixel),
        Some([12.5, 34.25])
    );
    let wrong = write("wrong.world.json", "\"behind\"", "null")?;
    assert!(read_world(&wrong).is_err());
    let short = write("short.world.json", "[7.0]", "null")?;
    assert!(read_world(&short).is_err());
    Ok(())
}

#[test]
fn the_clip_word_resolves_to_a_fas_package_member() -> io::Result<()> {
    // `(slot << 24) | index`: slot 0 picks data slot 0, whose packed set
    // 1025 is `(1 << 10) | 1` — kind 1, member 1 — and index 1 names Kods
    // member 2. So Map312's Jack runs `1207#1.1/2`.
    let jack = character();
    let clip = ClipReference::resolve(&jack)?.ok_or_else(|| other("no clip"))?;
    assert_eq!(clip.slot, 0);
    assert_eq!(clip.kind, 1);
    assert_eq!(clip.member, 1);
    assert_eq!(clip.kods_member, 2);
    assert_eq!(clip.address, "1207#1.1/2");
    assert_eq!(jack.model_address(), "1207#0.1/1~0");
    assert_eq!(1025u32, (1 << 10) | 1);

    let event = LiveCharacter {
        modelling_member: 43,
        data_slots: vec![
            DataSlot {
                slot: 0,
                kind: 1,
                member: 43,
                packed_set: (1 << 10) | 43,
            },
            DataSlot {
                slot: 3,
                kind: 5,
                member: 154,
                packed_set: (5 << 10) | 154,
            },
        ],
        running: Some(RunningBlock {
            clip_word: 0x0300_0014,
            animation_slot: 3,
            clip_index: 20,
            kods_member: 40,
            blend_frames_t: 0.0,
        }),
        ..character()
    };
    let clip = ClipReference::resolve(&event)?.ok_or_else(|| other("no clip"))?;
    assert_eq!(clip.address, "1207#5.154/40");
    assert_eq!(event.model_address(), "1207#0.43/1~0");

    // A weapon: clip word zero, no data slots, so no clip and the stored
    // pose stands.
    let weapon = LiveCharacter {
        disk: 2093,
        number: 3154,
        data_slots: Vec::new(),
        running: Some(RunningBlock {
            clip_word: 0,
            animation_slot: 0,
            clip_index: 0,
            kods_member: 0,
            blend_frames_t: 0.0,
        }),
        controller_entries: None,
        controller_length: None,
        ..character()
    };
    assert!(ClipReference::resolve(&weapon)?.is_none());

    // A clip word whose high byte names an unattached slot is refused, not
    // resolved to a nearby package.
    let orphan = LiveCharacter {
        running: Some(RunningBlock {
            clip_word: 0x0400_0002,
            animation_slot: 4,
            clip_index: 2,
            kods_member: 4,
            blend_frames_t: 0.0,
        }),
        ..character()
    };
    assert!(ClipReference::resolve(&orphan).is_err());
    // And a report whose own split disagrees with the word is refused.
    let inconsistent = LiveCharacter {
        running: Some(RunningBlock {
            clip_word: 0x0000_0001,
            animation_slot: 1,
            clip_index: 1,
            kods_member: 2,
            blend_frames_t: 0.0,
        }),
        ..character()
    };
    assert!(ClipReference::resolve(&inconsistent).is_err());
    Ok(())
}

#[test]
fn the_placement_is_the_recorded_object_matrix() -> io::Result<()> {
    let matrix = [
        0.0, 0.0, 2.0, 10.0, //
        0.0, 1.0, 0.0, 20.0, //
        -1.0, 0.0, 0.0, 30.0, //
        0.0, 0.0, 0.0, 1.0,
    ];
    let root = root_matrices(&matrix)?;
    assert_eq!(root.world[0], [0.0, 0.0, 2.0, 10.0]);
    assert_eq!(root.world[3], [0.0, 0.0, 0.0, 1.0]);
    // The children's inherited base is the same rows with the fourth reset,
    // which for an engine-composed matrix is the identity change it already
    // has.
    assert_eq!(root.base[3], [0.0, 0.0, 0.0, 1.0]);
    for row in 0..3 {
        assert_eq!(root.base[row], root.world[row]);
    }

    // A child at the model origin lands on the recorded translation, and a
    // child one unit along local +X lands two units along world +Z: the
    // matrix is applied as rows against a column vector, the same order
    // `assembly::prepare` transforms a vertex with.
    let apply = |point: [f32; 3]| -> [f32; 3] {
        std::array::from_fn(|row| {
            let r = root.world[row];
            ((r[0] * point[0] + r[1] * point[1]) + r[2] * point[2]) + r[3]
        })
    };
    assert_eq!(apply([0.0, 0.0, 0.0]), [10.0, 20.0, 30.0]);
    assert_eq!(apply([1.0, 0.0, 0.0]), [10.0, 20.0, 29.0]);
    assert_eq!(apply([0.0, 0.0, 1.0]), [12.0, 20.0, 30.0]);

    // Map312's Jack: the recorded matrix's translation is the world
    // position the same report publishes separately.
    let jack = character();
    let root = root_matrices(&jack.object_matrix)?;
    for axis in 0..3 {
        assert!(
            (root.world[axis][3] - jack.world_position[axis]).abs() < 1e-3,
            "axis {axis}"
        );
    }
    // A non-finite matrix is refused rather than composed.
    assert!(root_matrices(&[f32::NAN; 16]).is_err());
    Ok(())
}

/// A minimal draw item; only the paint-order key fields matter here.
fn item(model_index: u32, node_index: u32, bucket: u8) -> lycoris_render::paint::DrawItem {
    lycoris_render::paint::DrawItem {
        name: None,
        model_index,
        node_index,
        record_index: 0,
        render_pass: 0,
        clone_passes: 0,
        bucket,
        blend: lycoris_render::blend::BlendMode::Opaque,
        texture: None,
        triangles: 1,
        inherits_state: false,
        textured: false,
        two_sided: false,
        zmsk: Some(false),
        lit: false,
        second_pass: false,
        sphere_map: false,
        shadow: false,
        screen_locked: false,
        colour_sum: 0.0,
        sphere: None,
        forced_sort_depth: None,
    }
}

#[test]
fn live_actors_paint_after_the_map_in_the_composed_scene_order() -> io::Result<()> {
    let actors = PreparedActors {
        actors: vec![
            ActorPackage {
                label: "1207#0.1/1~0".to_owned(),
                character_slot: 0,
                number: 1,
                category: "Character".to_owned(),
                disk: 1207,
                bytes: Vec::new(),
                pose: ScenePose::stored(),
                root: root_matrices(&character().object_matrix)?,
                model_index: 1,
                clip: None,
                frame: 0.0,
                frame_pixel: Some([0.0; 2]),
                draw_target_pixel: Some([0.0; 2]),
                inside_viewport: true,
                unbound_tracks: 0,
                refused_channels: 0,
                tracks: 0,
                notes: Vec::new(),
            },
            ActorPackage {
                label: "1540#0.1/1~0".to_owned(),
                character_slot: 1,
                number: 1029,
                model_index: 2,
                disk: 1540,
                bytes: Vec::new(),
                pose: ScenePose::stored(),
                root: root_matrices(&character().object_matrix)?,
                category: "Character".to_owned(),
                clip: None,
                frame: 0.0,
                frame_pixel: Some([0.0; 2]),
                draw_target_pixel: Some([0.0; 2]),
                inside_viewport: true,
                unbound_tracks: 0,
                refused_channels: 0,
                tracks: 0,
                notes: Vec::new(),
            },
        ],
        ..PreparedActors::default()
    };
    let (packages, live) = actors.packages();
    assert_eq!(packages.len(), 2);
    assert_eq!(live.len(), 2);
    // A character is a caster, never a receiver, and carries no root
    // translation of its own: the whole placement is the object matrix.
    for package in &packages {
        assert!(!package.receiver);
        assert!(!package.focus);
        assert_eq!(package.position, [0.0; 3]);
        assert!(package.hidden_nodes.is_empty());
    }
    assert_eq!(
        packages
            .iter()
            .map(|package| package.model_index)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert!(live.iter().all(Option::is_some));

    // Bucket 0 is unsorted, so its order is the object array's: the map's
    // items first, then each character's in slot order.
    let list = lycoris_render::paint::PaintList {
        items: vec![
            item(2, 4, 0),
            item(0, 9, 0),
            item(1, 3, 0),
            item(0, 1, 0),
            item(1, 0, 0),
        ],
    };
    let order = list.paint_order([0.0; 3], lycoris_render::paint::DepthPolicy::default())?;
    let models: Vec<u32> = order
        .iter()
        .filter_map(|index| list.items.get(*index).map(|item| item.model_index))
        .collect();
    assert_eq!(models, vec![0, 0, 1, 1, 2]);

    let nodes: Vec<u32> = order
        .iter()
        .filter_map(|index| list.items.get(*index).map(|item| item.node_index))
        .collect();
    assert_eq!(nodes, vec![1, 9, 0, 3, 4]);
    Ok(())
}

#[test]
fn map312s_jack_renders_inside_the_region_the_map_alone_left_empty() -> io::Result<()> {
    // The posed character must cover the reference mask's previously empty
    // region when using the captured placement and animation frame.
    let Some(root) = std::env::var_os("LYCORIS_APP_REFERENCES") else {
        eprintln!("skipped: set LYCORIS_APP_REFERENCES to run the live actor comparison");
        return Ok(());
    };
    let root = PathBuf::from(root).join("live-actors");
    let source_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| other("LYCORIS_GAME_PATH is required for the live actor comparison"))?;
    let world_path = root.join("world.json");
    let camera_path = root.join("camera.json");
    let mask_path = root.join("excluded-content.mask.json");
    let rectangle = lycoris_validation::mask::Mask::load(&mask_path)?
        .regions
        .into_iter()
        .find(|region| region.name == "excluded_content_1" && region.applies_to(640, 224))
        .ok_or_else(|| other("no excluded_content_1 rectangle for a 640x224 frame"))?;

    let source = lycoris_formats::source::open_source(
        &source_path,
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let world = read_world(&world_path)?;
    let prepared = prepare(
        source.as_ref(),
        &world,
        lycoris_formats::source::DEFAULT_READ_LIMIT as usize,
        1,
    )?;
    let jack = prepared
        .actors
        .iter()
        .find(|actor| actor.number == 1)
        .ok_or_else(|| other("live character 1 is not in the prepared actors"))?;
    assert_eq!(jack.label, "1207#0.1/1~0");
    assert_eq!(
        jack.clip.as_ref().map(|clip| clip.address.as_str()),
        Some("1207#1.1/2")
    );
    assert!((jack.frame - 98.0).abs() < 1e-6);

    // The posed, skinned, world-space geometry — the same call the scene
    // pass makes for a live placement.
    let segments = chain::segments(&jack.bytes, SEGMENT_LIMIT)?;
    let instances = lycoris_render::pose::prepare_posed(
        &segments,
        jack.root,
        lycoris_assets::transform::ScaleFlagMode::ForceInherit,
        lycoris_formats::model::Limits {
            records: 65536,
            vertices: 4 * 1024 * 1024,
            triangles: 4 * 1024 * 1024,
        },
        &jack.pose,
    )?;
    assert!(!instances.is_empty(), "Jack's package produced no instance");

    let camera_text = std::fs::read_to_string(&camera_path)?;
    let console = crate::map_view::parse_console_camera("4 - Map312", &camera_text)?;
    let camera = lycoris_render::view::GameCamera::new(
        &console.projection,
        console.placement,
        &console.world,
    )?;
    let offset = camera.gs_offset();
    // `console-compare.md`'s blit: source [0,0,576,416] over destination
    // [0,0,640,224], both whole rectangles.
    let to_frame = |window: [f32; 3]| -> [f32; 2] {
        [
            (window[0] - offset[0]) * 640.0 / 576.0,
            (window[1] - offset[1]) * 224.0 / 416.0,
        ]
    };

    // The node origin first: two independent routes to the same pixel —
    // the world report's own `+0x2C0`/`+0x300` projection and this one.
    let origin = [
        jack.root.world[0][3],
        jack.root.world[1][3],
        jack.root.world[2][3],
    ];
    let projected = camera
        .project_to_window(origin)?
        .ok_or_else(|| other("Jack's origin is behind the eye"))?;
    let frame_origin = to_frame(projected);
    let reported_pixel = jack
        .frame_pixel
        .ok_or_else(|| other("Jack's report carries no frame pixel"))?;
    for (axis, (mine, reported)) in frame_origin.iter().zip(reported_pixel).enumerate() {
        assert!(
            (mine - reported).abs() < 1.0,
            "frame pixel axis {axis}: {mine} against the report's {reported}"
        );
    }

    let mut inside = 0usize;
    let mut total = 0usize;
    let mut minimum = [f32::INFINITY; 2];
    let mut maximum = [f32::NEG_INFINITY; 2];
    for instance in &instances {
        for mesh in &instance.prepared.meshes {
            for point in &mesh.geometry.positions {
                let Some(window) = camera.project_to_window(*point)? else {
                    continue;
                };
                let pixel = to_frame(window);
                total += 1;
                for axis in 0..2 {
                    minimum[axis] = minimum[axis].min(pixel[axis]);
                    maximum[axis] = maximum[axis].max(pixel[axis]);
                }
                if pixel[0] >= rectangle.x as f32
                    && pixel[0] < (rectangle.x + rectangle.width) as f32
                    && pixel[1] >= rectangle.y as f32
                    && pixel[1] < (rectangle.y + rectangle.height) as f32
                {
                    inside += 1;
                }
            }
        }
    }
    assert!(total > 0, "no vertex projected in front of the eye");
    println!(
        "Jack: {inside} of {total} projected vertices inside {}x{} at ({}, {}); the model's \
         own frame-pixel box is x {:.1}..{:.1} y {:.1}..{:.1}",
        rectangle.width,
        rectangle.height,
        rectangle.x,
        rectangle.y,
        minimum[0],
        maximum[0],
        minimum[1],
        maximum[1],
    );
    // The rectangle the map-only render left empty is where this character
    // now draws. A majority of its vertices is the claim; the rest are the
    // parts of the model that reach outside a rectangle estimated from an
    // 8x8 block grid.
    assert!(
        inside * 2 > total,
        "{inside} of {total} vertices are inside the previously excluded rectangle"
    );
    Ok(())
}

#[test]
fn a_hidden_or_no_render_character_is_not_submitted() {
    // `1 - Map6`'s object 2213 carries both bits; either alone is enough.
    assert!(character().submits());
    assert!(
        !LiveCharacter {
            visible: false,
            ..character()
        }
        .submits()
    );
    assert!(
        !LiveCharacter {
            no_render: true,
            ..character()
        }
        .submits()
    );
}
