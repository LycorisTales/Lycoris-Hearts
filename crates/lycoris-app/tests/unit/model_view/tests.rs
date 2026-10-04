use super::*;

include!("../p12_material_restore_gpu_tests.rs");

#[test]
fn request_names_reverse_the_ez_motion_tables() {
    assert_eq!(
        request_for(AnimationKind::FieldBasic, 2, 0),
        Some((3, "walk"))
    );
    assert_eq!(
        request_for(AnimationKind::FieldBasic, 1, 0),
        Some((1, "idle"))
    );
    assert_eq!(
        request_for(AnimationKind::FieldBasic, 2, 5),
        Some((12, "fly move"))
    );
    assert_eq!(
        request_for(AnimationKind::BattleBasic, 0, 0),
        Some((0x1E, "stop"))
    );
    assert_eq!(
        request_for(AnimationKind::BattleBasic, 1, 1),
        Some((0x24, "idle tired"))
    );
    // Event clips carry no group and no request table.
    assert_eq!(request_for(AnimationKind::Event, 1, 0), None);
}

#[test]
fn a_looping_clip_wraps_to_its_start_frame_with_the_overshoot() -> io::Result<()> {
    let mut transport = Transport {
        repeat: true,
        speed: 1.0,
        blend: 0.0,
        ..Transport::default()
    };
    let facts = ClipFacts {
        length: 10.0,
        ..ClipFacts::default()
    };
    transport.select(0, facts, true)?;
    assert_eq!(transport.frame(), 0.0);
    let mut wrapped = 0;
    for _ in 0..25 {
        if transport.tick() == TickState::Looped {
            wrapped += 1;
        }
    }
    assert_eq!(
        wrapped, 2,
        "two laps of a ten-frame clip in twenty-five Runs"
    );
    let (before, after) = transport
        .last_boundary
        .ok_or_else(|| other("a lap must record its boundary"))?;
    // The wrapping Run starts at 9, reaches the ten-frame end and is
    // rewound to the request's start frame; the overshoot of an integral
    // speed is zero, so it lands exactly on it.
    assert_eq!(before, 9.0);
    assert_eq!(after, 0.0, "the overshoot of an integral speed is zero");
    assert_eq!(transport.frame(), 5.0);
    Ok(())
}

#[test]
fn play_once_finishes_at_the_end_frame() -> io::Result<()> {
    let mut transport = Transport {
        repeat: false,
        blend: 0.0,
        ..Transport::default()
    };
    transport.select(
        0,
        ClipFacts {
            length: 4.0,
            ..ClipFacts::default()
        },
        true,
    )?;
    let mut finished = false;
    for _ in 0..10 {
        if transport.tick() == TickState::Finished {
            finished = true;
        }
    }
    assert!(finished);
    assert_eq!(transport.laps, 0);
    Ok(())
}

#[test]
fn a_blended_switch_starts_at_minus_t() -> io::Result<()> {
    let mut transport = Transport {
        blend: 10.0,
        ..Transport::default()
    };
    let facts = ClipFacts {
        length: 30.0,
        ..ClipFacts::default()
    };
    transport.select(0, facts, false)?;
    assert_eq!(transport.frame(), -10.0);
    assert!(transport.blending());
    transport.select(1, facts, true)?;
    assert_eq!(
        transport.frame(),
        0.0,
        "a hard cut starts at the start frame"
    );
    assert!(!transport.blending());
    Ok(())
}

/// The pan is a clip-space translation and nothing else: with no pan the
/// transform is byte-identical to the shared inspection orbit's.
#[test]
fn the_pan_only_translates_the_inspection_clip_rows() -> io::Result<()> {
    let orbit = crate::geometry_view::Camera::default();
    let centre = [1.0, 2.0, 3.0];
    let (plain, plain_view) = crate::inspection_camera::matrices(orbit, centre, 4.0)?;
    let (same, same_view) = ViewControls {
        orbit,
        pan: [0.0; 2],
    }
    .matrices(centre, 4.0)?;
    assert_eq!(plain, same);
    assert_eq!(plain_view, same_view);
    let (panned, panned_view) = ViewControls {
        orbit,
        pan: [0.25, -0.5],
    }
    .matrices(centre, 4.0)?;
    assert_eq!(panned_view, plain_view, "the view transform never pans");
    assert_eq!(panned[0][3], plain[0][3] + 0.25);
    assert_eq!(panned[1][3], plain[1][3] - 0.5);
    assert_eq!(panned[2], plain[2]);
    Ok(())
}

#[test]
fn the_identity_transform_is_the_identity_root() -> io::Result<()> {
    let root = ModelTransform::default().root()?;
    assert_eq!(root.world[0], [1.0, 0.0, 0.0, 0.0]);
    assert_eq!(root.world[1], [0.0, 1.0, 0.0, 0.0]);
    assert_eq!(root.world[2], [0.0, 0.0, 1.0, 0.0]);
    assert_eq!(root.base[3], [0.0, 0.0, 0.0, 1.0]);
    let moved = ModelTransform {
        position: [10.0, -2.0, 4.0],
        rotation: [0.0; 3],
    }
    .root()?;
    assert_eq!(
        [moved.world[0][3], moved.world[1][3], moved.world[2][3]],
        [10.0, -2.0, 4.0]
    );
    Ok(())
}

/// A hide is a set operation that asks for a rebuild, because
/// `hidden_nodes` is part of the scene pass's content key.
#[test]
fn hiding_a_node_asks_for_a_rebuild() {
    let mut state = ModelViewState {
        rebuild: false,
        dirty: false,
        ..ModelViewState::default()
    };
    state.set_hidden(0, 7, true);
    assert!(state.rebuild && state.dirty);
    assert_eq!(state.hidden_list, vec![(0, 7)]);
    state.rebuild = false;
    state.set_hidden(0, 7, true);
    assert!(!state.rebuild, "an unchanged set asks for nothing");
    state.show_all_nodes();
    assert!(state.hidden_list.is_empty() && state.rebuild);
}

#[test]
fn the_transport_parks_a_legal_block() -> io::Result<()> {
    let mut transport = Transport::default();
    transport.select(
        3,
        ClipFacts {
            length: 12.0,
            ..ClipFacts::default()
        },
        true,
    )?;
    assert_eq!(transport.playing_clip, Some(3));
    assert_eq!(transport.end_frame(), Some(12.0));
    Ok(())
}

#[test]
fn a_clip_address_splits_into_the_set_id_and_the_animation_index() -> io::Result<()> {
    let clip = ClipReference::parse("1207#1.43/6")?;
    assert_eq!(
        (clip.disk, clip.kind, clip.entry, clip.member),
        (1207, 1, 43, 6)
    );
    assert_eq!(clip.index(), 3);
    assert_eq!(ActorSession::animation_set(clip.kind, clip.entry), 1067);
    assert!(ClipReference::parse("1207#1.43").is_err());
    Ok(())
}

// -- The engine session, on real assets ---------------------------------

/// The game source, or a printed skip so the suite still runs without it.
fn game_path() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("LYCORIS_GAME_PATH")?);
    if !path.exists() {
        println!("skipped: LYCORIS_GAME_PATH does not exist");
        return None;
    }
    Some(path)
}

/// Character 1, model selector 43: the Models workspace fixture.
const JACK_ENTITY: u32 = 1;
const JACK_MODEL: &str = "1207#0.43/1~0";
const JACK_WALK: &str = "1207#1.43/6";

fn joint_world(frame: &ActorFrame, name: &[u8]) -> Option<[f32; 3]> {
    let published = frame.pose.as_ref()?;
    published
        .dynamics
        .iter()
        .find(|row| {
            let end = row
                .name
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(row.name.len());
            row.name.get(..end) == Some(name)
        })
        .map(|row| {
            let world = row.world;
            [world[0][3], world[1][3], world[2][3]]
        })
}

/// Every published joint name, in publication order.
fn joint_names(frame: &ActorFrame) -> Vec<String> {
    frame
        .pose
        .as_ref()
        .map(|published| {
            published
                .dynamics
                .iter()
                .map(|row| {
                    let end = row
                        .name
                        .iter()
                        .position(|byte| *byte == 0)
                        .unwrap_or(row.name.len());
                    String::from_utf8_lossy(row.name.get(..end).unwrap_or(&[])).into_owned()
                })
                .collect()
        })
        .unwrap_or_default()
}

fn jack_walking(path: &Path, dynamics: bool) -> io::Result<SessionRig> {
    let mut rig = build_session(path, JACK_ENTITY, JACK_MODEL, dynamics)?;
    let clip = ClipReference::parse(JACK_WALK)?;
    let set = ActorSession::animation_set(clip.kind, clip.entry);
    rig.session.load_animation_set(rig.slot, set)?;
    rig.session.switch_direct(
        rig.slot,
        clip.index(),
        behaviour::REPLACE,
        -1,
        0.0,
        0.0,
        1.0,
        0.0,
    )?;
    Ok(rig)
}

#[test]
fn jacks_walk_moves_a_hair_joint_through_the_engines_own_solver() -> io::Result<()> {
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let mut rig = jack_walking(&path, true)?;
    let mut rows: Vec<[f32; 3]> = Vec::new();
    let mut names = Vec::new();
    let mut joints = 0usize;
    let mut applied = 0usize;
    for _ in 0..60 {
        rig.session.run()?;
        let Some(frame) = rig.session.frame() else {
            continue;
        };
        joints = frame.dynamics_joints;
        applied = applied.max(frame.dynamics_applied);
        if names.is_empty() {
            names = joint_names(&frame);
        }
        if let Some(name) = names.first()
            && let Some(world) = joint_world(&frame, name.as_bytes())
        {
            rows.push(world);
        }
    }
    assert!(
        joints > 0,
        "the provider resolved no NDNC rig for {JACK_MODEL}; create tree builds one per FSS node whose type byte is 0x17"
    );
    assert!(
        applied > 0,
        "the solver produced no output that reached a track of the running clip"
    );
    assert_eq!(rows.len(), 60, "one published row per Run");
    let travel = rows
        .iter()
        .skip(1)
        .zip(&rows)
        .map(|(after, before)| distance3(*after, *before))
        .sum::<f32>();
    println!(
        "session hair: {} joints, {applied} on tracks, joint {} travelled {travel:.4} units \
         over 60 Runs",
        joints,
        names.first().map(String::as_str).unwrap_or("?"),
    );
    assert!(
        travel > 1.0,
        "the hair joint stood still over sixty Runs (travel {travel})"
    );
    Ok(())
}

/// Turning dynamics off is the engine's own no-rig state, not a second
/// solver: no joint matrix is published and nothing else about the Run
/// changes.
#[test]
fn dynamics_off_publishes_no_joint_matrix() -> io::Result<()> {
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let mut rig = jack_walking(&path, false)?;
    rig.session.advance(30)?;
    let frame = rig
        .session
        .frame()
        .ok_or_else(|| other("no publication with dynamics off"))?;
    assert_eq!(frame.dynamics_joints, 0);
    assert_eq!(frame.pose.as_ref().map_or(0, |pose| pose.dynamics.len()), 0);
    assert!(
        frame.pose.is_some(),
        "the clip still runs with the solver off"
    );
    Ok(())
}

#[test]
fn a_look_target_turns_the_neck_and_the_hair_follows_it() -> io::Result<()> {
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };

    let mut plain = jack_walking(&path, true)?;
    plain.session.advance(60)?;
    let plain_frame = plain
        .session
        .frame()
        .ok_or_else(|| other("no publication without a look target"))?;
    let mut looking = jack_walking(&path, true)?;
    looking.session.look_at([300.0, 40.0, 300.0], -1.0)?;
    looking.session.advance(60)?;
    let look_frame = looking
        .session
        .frame()
        .ok_or_else(|| other("no publication with a look target"))?;
    assert_eq!(plain_frame.head_look.current, [0.0, 0.0]);
    assert!(
        look_frame.head_look.current[1].abs() > 0.01,
        "the head-look yaw did not ease toward the target: {:?}",
        look_frame.head_look.current
    );
    assert!(
        look_frame.head_look.joints > 0,
        "InverseKinematics turned no joint; the RCAD record resolved none"
    );
    let names = joint_names(&look_frame);
    let mut moved = 0usize;
    let mut largest = 0.0f32;
    for name in &names {
        let (Some(before), Some(after)) = (
            joint_world(&plain_frame, name.as_bytes()),
            joint_world(&look_frame, name.as_bytes()),
        ) else {
            continue;
        };
        let distance = distance3(after, before);
        if distance > 0.1 {
            moved += 1;
        }
        largest = largest.max(distance);
    }
    println!(
        "look target: head-look current {:?} over {} joints; {moved} of {} hair joints moved, \
         largest {largest:.3} units",
        look_frame.head_look.current,
        look_frame.head_look.joints,
        names.len(),
    );
    assert!(
        moved > 0,
        "the head turned and not one hair joint followed it"
    );
    Ok(())
}

#[test]
fn the_face_lane_publishes_blink_and_mouth_weights() -> io::Result<()> {
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let mut rig = build_session(&path, JACK_ENTITY, JACK_MODEL, true)?;
    let mut request = rig.session.face_request();

    request.blink = Some(1);
    request.mouth = Some((1, 0, lycoris_engine::face::PARAMETER_NONE));
    rig.session.set_face_request(request);
    let mut weights = 0usize;
    let mut speaking = 0u16;
    // The Run at which the lane is furthest from rest, so a capture can be
    // taken where the eyelid or the mouth is actually open rather than at
    // an arbitrary tick.
    let mut peak = (0u32, 0.0f32, 0u32, 0u8);
    for run in 1..=120u32 {
        rig.session.run()?;
        let Some(frame) = rig.session.frame() else {
            continue;
        };
        if let Some(face) = frame.face.as_ref() {
            weights = weights.max(face.weights.len());
            speaking |= face.speak_mask;
            for weight in &face.weights {
                if weight.weight.abs() > peak.1 {
                    peak = (run, weight.weight, weight.morph_id, weight.channel);
                }
            }
        }
    }
    println!(
        "face lane: {weights} morph weights, speak mask {speaking:#06x}; largest weight \
         {:.4} on morph id {} (channel {}) at Run {}",
        peak.1, peak.2, peak.3, peak.0,
    );
    assert!(
        weights > 0,
        "expression control published no morph weight; the package resolved no expression data"
    );
    Ok(())
}

/// Two original-USA FAS controllers reach one selected Mesh: the main
/// writes RGB and the second writes alpha. The published renderer quad
/// must preserve both results rather than replacing all four lanes.
#[test]
fn original_usa_disjoint_main_sub_colour_publishes_one_renderer_quad() -> io::Result<()> {
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let main = ClipReference::parse("2396#6.1/2")?;
    let sub = ClipReference::parse("2396#5.1/2")?;
    let entity = lycoris_formats::datacenter::entity_for_disk(lycoris_core::DiskIndex(2396))
        .ok_or_else(|| other("disk2396 has no character entity"))?;
    let mut rig = build_session(&path, entity, "2396#0.1/1~0", false)?;
    rig.session.run()?;
    rig.session
        .load_animation_set(rig.slot, ActorSession::animation_set(main.kind, main.entry))?;
    rig.session.switch_direct(
        rig.slot,
        main.index(),
        behaviour::REPLACE,
        -1,
        0.0,
        0.0,
        1.0,
        0.0,
    )?;
    rig.session.load_animation_set(
        VIEWER_SUB_ANIMATION_SLOT,
        ActorSession::animation_set(sub.kind, sub.entry),
    )?;
    rig.session.sub_animation(
        VIEWER_SUB_ANIMATION_SLOT,
        sub.index(),
        behaviour::REPLACE,
        -1,
        0.0,
        0.0,
        1.0,
        0.0,
    )?;
    rig.session.advance(31)?;
    let frame = rig
        .session
        .frame()
        .ok_or_else(|| other("no source publication"))?;
    assert!(frame.sub_clip.is_some(), "second controller did not run");
    let pose = frame.pose.as_ref().ok_or_else(|| other("no source pose"))?;
    assert_eq!(
        pose.clip,
        Some(lycoris_engine::animation_driver::ClipAddress {
            disk: lycoris_core::DiskIndex(2396),
            set: 6145,
            index: 1,
            slot: rig.slot,
        })
    );
    let row = pose
        .object_colours
        .as_ref()
        .and_then(|rows| {
            rows.iter()
                .find(|row| row.object.tree_offset == 133584 && row.object.node == 20)
        })
        .ok_or_else(|| other("source light01 renderer was not published"))?;
    for (actual, expected) in row.value[..3]
        .iter()
        .zip([0.06599909, 0.7010013, 0.7947202])
    {
        assert!(
            (actual - expected).abs() < 0.0001,
            "main RGB {:?}",
            row.value
        );
    }
    let actor = rig
        .session
        .world()
        .actors
        .get(frame.actor)
        .ok_or_else(|| other("source actor vanished"))?;
    let main_write = actor
        .animation
        .main_pose
        .colour_writes()
        .iter()
        .find(|write| write.track == 4 && write.channel == 0)
        .ok_or_else(|| other("source main RGB entry was not sampled"))?;
    let sub_write = actor
        .animation
        .sub_pose
        .colour_writes()
        .iter()
        .find(|write| write.track == 13 && write.channel == 1)
        .ok_or_else(|| other("source secondary alpha entry was not sampled"))?;
    assert_eq!(main_write.lanes, 7);
    assert_eq!(sub_write.lanes, 8);
    let colours = actor
        .animation
        .colours
        .as_ref()
        .ok_or_else(|| other("selected model has no colour owner"))?;
    use lycoris_engine::animation_colour::ControllerTarget;
    let bound_node = |sub: bool, track: usize, channel: usize| {
        let entries = if sub {
            &colours.sub_entries
        } else {
            &colours.main_entries
        };
        entries
            .as_ref()
            .and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| entry.track == track && entry.channel == channel)
            })
            .map(|entry| entry.target)
    };
    assert_eq!(bound_node(false, 4, 0), Some(ControllerTarget::Node(20)));
    assert_eq!(bound_node(true, 13, 1), Some(ControllerTarget::Node(20)));
    assert_eq!(row.value[3], 3.0, "secondary alpha must preserve main RGB");
    Ok(())
}

#[test]
fn the_sub_motion_lane_overlays_the_main_clip() -> io::Result<()> {
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let mut rig = jack_walking(&path, true)?;
    rig.session.advance(5)?;
    let before = rig
        .session
        .frame()
        .ok_or_else(|| other("no publication before the sub animation"))?;
    assert!(
        before.sub_clip.is_none(),
        "[anim+0x304] is null until SetSubAnimation is called"
    );
    // A second clip of the same set, overlaid on the walk.
    let sub = ClipReference::parse(JACK_WALK)?;
    let set = ActorSession::animation_set(sub.kind, sub.entry);
    rig.session
        .load_animation_set(VIEWER_SUB_ANIMATION_SLOT, set)?;
    rig.session.sub_animation(
        VIEWER_SUB_ANIMATION_SLOT,
        sub.index(),
        behaviour::REPLACE,
        -1,
        0.0,
        0.0,
        1.0,
        0.0,
    )?;
    let mut frames = Vec::new();
    let mut overlaid = 0usize;
    for _ in 0..20 {
        rig.session.run()?;
        let Some(frame) = rig.session.frame() else {
            continue;
        };
        frames.push(frame.sub_frame);
        overlaid = overlaid.max(frame.sub_overlay.tracks);
    }
    let armed = rig
        .session
        .frame()
        .ok_or_else(|| other("no publication with the sub animation"))?;
    println!(
        "sub motion: clip {:?}, counter {:.2} after {} Runs, {overlaid} tracks overlaid",
        armed.sub_clip,
        armed.sub_frame,
        frames.len(),
    );
    assert!(
        armed.sub_clip.is_some(),
        "SetSubAnimation (0x002A4E60) refused the block"
    );
    assert!(
        frames.last().copied().unwrap_or_default() > frames.first().copied().unwrap_or_default(),
        "the second controller's counter [anim+0x308] did not advance: {frames:?}"
    );
    assert!(overlaid > 0, "no source track of the sub clip found a row");

    rig.session.stop_sub_animation()?;
    rig.session.run()?;
    let stopped = rig
        .session
        .frame()
        .ok_or_else(|| other("no publication after StopSubAnimation"))?;
    assert!(
        stopped.sub_clip.is_none(),
        "StopSubAnimation (0x002A4BF0) left [anim+0x304] set"
    );
    assert_eq!(
        stopped.sub_overlay.tracks, 0,
        "the overlay outlived the sub"
    );
    assert!(
        stopped.end_frame.is_some() && stopped.pose.is_some(),
        "the main clip stopped with the sub one"
    );
    Ok(())
}

#[test]
#[ignore = "plays 500/13 headless; run explicitly for the evidence rows"]
fn the_sessions_hair_matches_the_same_clip_in_a_cutscene() -> io::Result<()> {
    use lycoris_engine::placement::Placement;
    let Some(path) = game_path() else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let request = crate::playback::PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        // The dual-voice lane is off in these fixtures (disabled by default).
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
        game_path: path.clone(),
        file: 500,
        script: 13,
        mode: 1,
        seed: 0,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: false,
        world_clock_start_ticks: 0,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        session_seed: None,
        field_entry: None,
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        preload_trigger_map: true,
        starting_map: None,
        debug_block: false,
        // The headless evidence session has no window and no pad.
        player_attached: false,
        window_auto_confirm: None,
        message_auto_advance: false,
    };
    let (mut session, _facts) =
        crate::playback::start_session(&request, || false).map_err(io::Error::other)?;
    struct Row {
        counter: f32,
        placement: Placement,
        joints: JointRow,
    }
    let mut rows: Vec<Row> = Vec::new();
    let mut clip = None;
    let mut selector = None;
    for _ in 0..4000 {
        session.run()?;
        let Some(actor) = session
            .world()
            .actors
            .iter()
            .find(|actor| actor.number == JACK_ENTITY)
        else {
            continue;
        };
        let Some(rig) = actor.dynamics.as_ref() else {
            continue;
        };
        let Some(running) = actor.animation.clip else {
            continue;
        };
        if rig.rig.outputs().is_empty() {
            continue;
        }
        match clip {
            None => {
                clip = Some(running);
                selector = actor.modelling_selector;
            }
            Some(previous) if previous != running => break,
            Some(_) => {}
        }
        let joints = rig
            .rig
            .outputs()
            .iter()
            .filter_map(|output| {
                let node = usize::try_from(output.node).ok()?;
                let name = rig.node_names.get(node)?;
                let end = name
                    .iter()
                    .position(|byte| *byte == 0)
                    .unwrap_or(name.len());
                Some((
                    String::from_utf8_lossy(name.get(..end).unwrap_or(&[])).into_owned(),
                    [output.world[0][3], output.world[1][3], output.world[2][3]],
                ))
            })
            .collect();
        rows.push(Row {
            counter: actor.anim.counter(),
            placement: actor.placement,
            joints,
        });
        if rows.len() >= 60 {
            break;
        }
    }
    let Some(clip) = clip else {
        println!("skipped: 500/13 never gave character 1 a live connect-dynamics rig");
        return Ok(());
    };
    let Some(first) = rows.first() else {
        println!("skipped: no rows recorded");
        return Ok(());
    };
    println!(
        "cutscene 500/13: character 1, selector {selector:?}, clip {clip:?}, \
         {} recorded Runs from counter {:.3}",
        rows.len(),
        first.counter,
    );
    // The same package the cutscene loaded, and the same clip word.
    let model = format!("{}#0.{}/1~0", clip.disk.0, selector.unwrap_or(0));
    let mut rig = build_session(&path, JACK_ENTITY, &model, true)?;
    rig.session.load_animation_set(rig.slot, clip.set)?;
    rig.session.switch_direct(
        rig.slot,
        clip.index,
        behaviour::REPLACE,
        -1,
        first.counter.max(0.0),
        0.0,
        1.0,
        0.0,
    )?;

    let mut mine: Vec<(f32, JointRow)> = Vec::new();
    for row in &rows {
        rig.session
            .set_placement(row.placement.position.as_array(), row.placement.posture);
        rig.session.run()?;
        let Some(frame) = rig.session.frame() else {
            continue;
        };
        mine.push((
            frame.counter,
            joint_names(&frame)
                .into_iter()
                .filter_map(|name| {
                    let world = joint_world(&frame, name.as_bytes())?;
                    Some((name, world))
                })
                .collect(),
        ));
    }
    let mut compared = 0usize;
    let mut matched_runs = 0usize;
    let mut total = 0.0f64;
    let mut worst = 0.0f32;
    // How far the hair itself travels over the window, so the residual is
    // read against a scale rather than in the abstract.
    let mut motion = 0.0f64;
    let mut motion_samples = 0usize;
    for row in &rows {
        let Some((_, solved)) = mine
            .iter()
            .find(|(counter, _)| (counter - row.counter).abs() < 1e-3)
        else {
            continue;
        };
        matched_runs += 1;
        for (name, console) in &row.joints {
            if let Some(base) = rows.first().and_then(|first| {
                first
                    .joints
                    .iter()
                    .find(|(other, _)| other == name)
                    .map(|(_, world)| *world)
            }) {
                motion += f64::from(distance3(base, *console));
                motion_samples += 1;
            }
            let Some((_, solved)) = solved.iter().find(|(other, _)| other == name) else {
                continue;
            };
            let distance = distance3(*solved, *console);
            compared += 1;
            total += f64::from(distance);
            worst = worst.max(distance);
        }
    }
    let mean = if compared == 0 {
        0.0
    } else {
        total / compared as f64
    };
    let travel = if motion_samples == 0 {
        0.0
    } else {
        motion / motion_samples as f64
    };
    println!(
        "hair joint agreement: {matched_runs} of {} Runs matched by counter, {compared} joint \
         samples, mean {mean:.4} units, worst {worst:.4} units; the same joints travel \
         {travel:.4} units on average away from the window's first Run",
        rows.len()
    );
    assert!(compared > 0, "no joint was published on both sides");
    assert!(
        matched_runs * 2 >= rows.len(),
        "the two counters never lined up: {matched_runs} of {} Runs",
        rows.len()
    );

    assert!(
        mean < travel.max(1.0),
        "the session's hair is no closer to the cutscene's than the cutscene's hair is to \
         its own first Run (mean {mean:.4} against travel {travel:.4})"
    );
    Ok(())
}

/// One Run's published joint translations, by node name — the shape both
/// sides of the cutscene comparison reduce to.
type JointRow = Vec<(String, [f32; 3])>;

/// Euclidean distance between two published joint translations.
fn distance3(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3)
        .map(|axis| {
            let delta =
                a.get(axis).copied().unwrap_or_default() - b.get(axis).copied().unwrap_or_default();
            delta * delta
        })
        .sum::<f32>()
        .sqrt()
}
