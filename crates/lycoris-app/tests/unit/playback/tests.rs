use super::*;

#[path = "tests/native_room.rs"]
mod native_room;

#[path = "tests/debug_room.rs"]
mod debug_room;
#[path = "tests/guard_dialogue.rs"]
mod guard_dialogue;
#[path = "tests/phonobox.rs"]
mod phonobox;
#[path = "tests/playtest_bgm.rs"]
mod playtest_bgm;
#[cfg(feature = "step2-debug")]
#[path = "tests/playtest_camp_use.rs"]
mod playtest_camp_use;
#[path = "tests/playtest_cursor.rs"]
mod playtest_cursor;
#[path = "tests/playtest_particle.rs"]
mod playtest_particle;
#[path = "tests/playtest_replay.rs"]
mod playtest_replay;
#[path = "tests/playtest_visual.rs"]
mod playtest_visual;
#[path = "tests/playtest_voice.rs"]
mod playtest_voice;

fn route_fixture(name: &str) -> io::Result<PathBuf> {
    let root = std::env::var_os("LYCORIS_APP_REFERENCES")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_APP_REFERENCES is required for route fixtures"))?;
    Ok(root.join("routes").join(name))
}

/// Explicit headless renderer fixture: first observe the real capture
/// request and prove its authored wait survives another Run without host
/// feedback, then submit capture completion for the next Sync boundary.
fn run_title_with_capture_fixture(
    session: &mut PlaybackSession,
) -> io::Result<lycoris_engine::session::RunOutcome> {
    let outcome = session.run()?;
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        session.run()?;
        assert!(
            session
                .world()
                .dissolve_frame
                .is_some_and(|next| next.id == frame.id && next.capture_pending)
        );
        assert_eq!(
            session
                .world()
                .dissolve
                .as_ref()
                .map(|effect| effect.working()),
            Some(5)
        );
        assert!(
            session
                .interpreter()
                .slots()
                .iter()
                .any(|slot| slot.script_number == 256 && slot.cursor.0 == Some(496)),
            "authored capture-pending trigger must hold cursor496 without actual host feedback"
        );
        session.set_dissolve_capture_ready(frame.id);
    }
    Ok(outcome)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn real_native_field_kick_startup() -> io::Result<()> {
    let mut request = real_native_title_request()?;
    request.field_entry = Some(lycoris_engine::game_state::SeedSource::FreshR1);
    let (mut session, _) = start_session(&request, || false)?;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut kicks = [false; 2];
    let mut contacts = [false; 2];
    let mut idle_pose = None;
    let mut idle_published = None;
    let mut changed_leg = false;
    let mut contact_pose = None;
    for tick in 0..360 {
        let held = if (120..150).contains(&tick) || (300..330).contains(&tick) {
            lycoris_engine::pad::CROSS
        } else {
            0
        };
        pad.sample(true, held, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        run_title_with_capture_fixture(&mut session)?;
        let world = session.world();
        let hero = world
            .actors
            .find_any_variant(1)
            .and_then(|id| world.actors.get(id));
        if let Some(hero) = hero {
            if tick == 119 {
                idle_pose = Some(hero.animation.pose.clone());
            }
            if tick == 132 {
                let pose = &hero.animation.pose;
                contact_pose = Some((hero.id, pose.clone()));
                let idle = idle_pose.as_ref().unwrap();
                eprintln!(
                    "KICK_POSE clip={:?} frame={} len={} idleclip={:?}",
                    pose.clip(),
                    pose.frame(),
                    pose.len(),
                    idle.clip()
                );
                for index in 0..pose.len() {
                    let name = pose.name(index).unwrap_or_default();
                    if name.windows(5).any(|part| part == b"Thigh")
                        || name
                            .windows(4)
                            .any(|part| part == b"Calf" || part == b"Foot")
                    {
                        let row = pose.row(index).unwrap();
                        let before = (0..idle.len())
                            .find(|&i| idle.name(i) == Some(name))
                            .and_then(|i| idle.row(i));
                        eprintln!(
                            "KICK_LEG name={} rotation={:?} before={:?}",
                            String::from_utf8_lossy(name),
                            row.rotation,
                            before.map(|p| p.rotation)
                        );
                        changed_leg |= before.is_some_and(|before| {
                            before.rotation != row.rotation || before.position != row.position
                        });
                    }
                }
            }
            let attempt = usize::from(tick >= 300);
            kicks[attempt] |= hero.anim.running().is_some_and(|clip| clip.index == 8);
            contacts[attempt] |= hero.kick_contact;
            if matches!(tick, 120 | 126 | 132 | 140 | 300 | 306 | 312 | 320) {
                eprintln!(
                    "APP_KICK tick={tick} flags={:?} stage={} time={:?} anim={:?} counter={} contact={}",
                    [0, 99, 892].map(|flag| (flag, session.interpreter().flags.get(flag))),
                    world.persons.rebuild_stage,
                    world.map.time_transition,
                    hero.anim.running(),
                    hero.anim.counter(),
                    hero.kick_contact,
                );
            }
        }
        if tick == 119 {
            let published = session.latest().unwrap();
            let hero = published
                .snapshot()
                .actors
                .iter()
                .find(|actor| actor.character == 1)
                .unwrap();
            idle_published = published
                .snapshot()
                .poses
                .iter()
                .find(|pose| pose.actor == hero.id)
                .cloned();
        }
        if tick == 132 {
            let (actor, pose) = contact_pose.as_ref().unwrap();
            let published = session.latest().unwrap();
            let published_pose = published
                .snapshot()
                .poses
                .iter()
                .find(|row| row.actor == *actor)
                .unwrap();
            assert_eq!(published_pose.clip, pose.clip());
            assert_eq!(published_pose.frame, pose.frame());
            let presented = published
                .snapshot()
                .actors
                .iter()
                .find(|row| row.id == *actor)
                .unwrap();
            let disk = presented.file.unwrap();
            let selector = presented.modelling_selector.unwrap();
            let source = lycoris_formats::source::open_source(
                &request.game_path,
                lycoris_formats::source::DEFAULT_READ_LIMIT,
            )?;
            let address = format!("{}#0.{selector}/1~0", disk.0);
            let bytes = lycoris_formats::vfs::Vfs::new(
                source.as_ref(),
                lycoris_formats::source::DEFAULT_READ_LIMIT as usize,
            )
            .read(&address.parse().map_err(io::Error::other)?)?;
            let segments = lycoris_formats::chain::segments(&bytes, 65536)?;
            let segment = segments
                .iter()
                .find(|segment| segment.magic == *b"FSS\0")
                .unwrap();
            let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
            let (bound, stats) = lycoris_render::pose::ScenePose::from_published(
                &tree,
                segment.offset,
                &lycoris_render::published::PublishedActor::from_pose(published_pose),
            )?;
            eprintln!(
                "KICK_BIND model={address} bound={} unbound={} axis={}",
                stats.bound, stats.unbound, stats.rotation_axis_lanes
            );
            let (idle_bound, _) = lycoris_render::pose::ScenePose::from_published(
                &tree,
                segment.offset,
                &lycoris_render::published::PublishedActor::from_pose(
                    idle_published.as_ref().unwrap(),
                ),
            )?;
            let root = lycoris_render::published::placement_matrix(presented.placement)?;
            let evaluate = |pose: &lycoris_render::pose::ScenePose| {
                lycoris_render::pose::evaluate_tree_posed(
                    &tree,
                    segment.offset,
                    root,
                    lycoris_assets::transform::ScaleFlagMode::ForceInherit,
                    65536,
                    pose,
                )
            };
            let kick_worlds = evaluate(&bound)?;
            let idle_worlds = evaluate(&idle_bound)?;
            let foot = lycoris_render::pose::search_name_cached(
                &tree,
                b"Bip01 R Foot",
                lycoris_render::pose::name_hash(b"Bip01 R Foot"),
                0,
            )
            .unwrap();
            let kick_foot = kick_worlds[foot].unwrap().world;
            let idle_foot = idle_worlds[foot].unwrap().world;
            let foot_travel = (0..3)
                .map(|axis| (kick_foot[axis][3] - idle_foot[axis][3]).powi(2))
                .sum::<f32>()
                .sqrt();
            eprintln!(
                "KICK_WORLD foot_travel={foot_travel} idle={idle_foot:?} kick={kick_foot:?} dynamics={:?}",
                published_pose
                    .dynamics
                    .iter()
                    .map(|row| String::from_utf8_lossy(&row.name).into_owned())
                    .collect::<Vec<_>>()
            );
            assert!(
                foot_travel > 10.0,
                "kick must visibly move its right foot world position"
            );
            let prepare_skin = |pose: &lycoris_render::pose::ScenePose| {
                lycoris_render::pose::prepare_posed(
                    &segments,
                    root,
                    lycoris_assets::transform::ScaleFlagMode::ForceInherit,
                    lycoris_formats::model::Limits {
                        records: 65536,
                        vertices: 1_000_000,
                        triangles: 1_000_000,
                    },
                    pose,
                )
            };
            let kick_meshes = prepare_skin(&bound)?;
            let idle_meshes = prepare_skin(&idle_bound)?;
            let mut max_vertex_travel = 0.0f32;
            let mut compared_vertices = 0;
            for (kick, idle) in kick_meshes.iter().zip(&idle_meshes) {
                for (kick, idle) in kick.prepared.meshes.iter().zip(&idle.prepared.meshes) {
                    for (kick, idle) in kick.geometry.positions.iter().zip(&idle.geometry.positions)
                    {
                        let distance = (0..3)
                            .map(|axis| (kick[axis] - idle[axis]).powi(2))
                            .sum::<f32>()
                            .sqrt();
                        max_vertex_travel = max_vertex_travel.max(distance);
                        compared_vertices += 1;
                    }
                }
            }
            eprintln!(
                "KICK_SKIN compared_vertices={compared_vertices} max_vertex_travel={max_vertex_travel}"
            );
            assert!(compared_vertices > 0);
            assert!(
                max_vertex_travel > 10.0,
                "kick must deform rendered source geometry"
            );

            for name in [b"Bip01 R Thigh".as_slice(), b"Bip01 R Calf".as_slice()] {
                let row = published_pose
                    .tracks
                    .iter()
                    .find(|row| row.name() == name)
                    .unwrap();
                let node = lycoris_render::pose::search_name_cached(
                    &tree,
                    name,
                    lycoris_render::pose::name_hash(name),
                    0,
                )
                .unwrap();
                eprintln!(
                    "KICK_BOUND name={} source={:?} node={:?}",
                    String::from_utf8_lossy(name),
                    row.pose,
                    bound.node(node)
                );
                assert_eq!(bound.node(node).rotation, row.pose.rotation);
            }

            for row in published_pose.tracks.iter() {
                if row.name().windows(5).any(|part| part == b"Thigh")
                    || row
                        .name()
                        .windows(4)
                        .any(|part| part == b"Calf" || part == b"Foot")
                {
                    let index = (0..pose.len())
                        .find(|&i| pose.name(i) == Some(row.name()))
                        .unwrap();
                    assert_eq!(row.pose.rotation, pose.row(index).unwrap().rotation);
                }
            }
        }
    }
    assert_eq!(kicks, [true, true]);
    assert_eq!(contacts, [true, true]);
    assert!(
        changed_leg,
        "kick must change a named leg/foot skeletal track"
    );
    Ok(())
}

fn real_native_title_request() -> io::Result<PlayRequest> {
    let game_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH USA source is required"))?;
    Ok(PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
        game_path,
        file: 990,
        script: 256,
        mode: 3,
        seed: 0,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: false,
        world_clock_start_ticks: DEFAULT_WORLD_CLOCK_TICKS,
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
        debug_block: false,
        player_attached: true,
        window_auto_confirm: None,
        message_auto_advance: false,
        preload_trigger_map: false,
        starting_map: Some(990),
    })
}
fn print_title_failure(label: &str, session: &PlaybackSession) {
    println!(
        "{label} tick={:?} state={:?} animation={:?}",
        session.tick(),
        session.state(),
        session.world().map.animation
    );
    for slot in session
        .interpreter()
        .slots()
        .iter()
        .filter(|slot| slot.live())
        .take(8)
    {
        println!(
            "slot{} script{} cursor{:?} locals{:?} mode{} triggers{:?}",
            slot.index,
            slot.script_number,
            slot.cursor.0,
            slot.values.local,
            slot.values.mode,
            slot.triggers
        );
    }
    let mut seen = std::collections::BTreeSet::new();
    for diagnostic in session.diagnostics() {
        if seen.len() >= 24 {
            break;
        }
        if seen.insert(diagnostic.code.as_str()) {
            println!(
                "{}: {}",
                diagnostic.code,
                diagnostic.message.chars().take(300).collect::<String>()
            );
        }
    }
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; no movie completion is synthesized"]
fn real_native_title_authored_bgm23_and_idle_movie6() -> io::Result<()> {
    use lycoris_engine::{movie::MovieRequestKind, world::AudioRequestKind};
    let (mut session, facts) = start_session(&real_native_title_request()?, || false)?;
    assert_eq!(facts.build, GameBuild::Usa);
    assert_eq!(session.world().map.displayed, Some(990));
    assert_eq!(session.world().map.visibility.display(0), Some(true));
    let mut bgm23 = false;
    let mut movie6 = false;
    for _ in 0..6_000 {
        let outcome = run_title_with_capture_fixture(&mut session)?;
        if matches!(session.tick().0, 78 | 417 | 3277) {
            eprintln!(
                "TITLE_MAP_PUBLICATION tick={} map={:?} visible={:?} animation_frame={} named_visibility_ops={}",
                session.tick().0,
                session.world().map.displayed,
                session.world().map.visibility.display(0),
                session.world().map.animation.frame,
                session.world().map.visibility.ops().len(),
            );
            assert_eq!(session.world().map.visibility.display(0), Some(true));
        }
        bgm23 |= outcome
            .audio
            .requests
            .iter()
            .any(|row| matches!(row.kind, AudioRequestKind::BgmSet { music: 23, .. }));
        movie6 |= outcome
            .movie
            .requests
            .iter()
            .any(|row| matches!(row.kind, MovieRequestKind::Play(play) if play.id == 6));
        if movie6 {
            break;
        }
    }
    if !bgm23 || !movie6 {
        print_title_failure("TITLE_IDLE", &session);
    }
    assert!(bgm23, "authored map990/script256 must request BGM23");
    assert!(
        movie6,
        "authored idle path must request movie6 within the bounded source sequence"
    );
    // This test stops at the actual host Play request; it neither claims
    // MPEG presentation parity nor supplies fabricated movie completion.
    assert_eq!(
        u8::from(session.interpreter().flags.get(930))
            | (u8::from(session.interpreter().flags.get(931)) << 1),
        2
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; explicit decoder feedback fixture"]
fn real_native_title_movie_feedback_gate() -> io::Result<()> {
    use lycoris_engine::movie::{MovieFeedback, MovieFeedbackKind, MovieRequestKind};
    for terminal in [
        MovieFeedbackKind::NaturalEnd,
        MovieFeedbackKind::StartFailed,
    ] {
        let (mut session, _) = start_session(&real_native_title_request()?, || false)?;
        let mut token = None;
        for _ in 0..6_000 {
            let outcome = run_title_with_capture_fixture(&mut session)?;
            token = outcome
                .movie
                .requests
                .iter()
                .find(|row| matches!(row.kind, MovieRequestKind::Play(play) if play.id == 6))
                .map(|row| (row.generation, row.serial));
            if token.is_some() {
                break;
            }
        }
        let (generation, serial) =
            token.ok_or_else(|| io::Error::other("missing authored movie6 Play request"))?;
        for kind in [
            MovieFeedbackKind::Started,
            MovieFeedbackKind::Presented { frames: 1 },
            MovieFeedbackKind::Presented { frames: 3 },
            MovieFeedbackKind::Presented { frames: 10 },
        ] {
            session.submit_movie_feedback(MovieFeedback {
                generation,
                serial,
                kind,
            })?;
            for _ in 0..8 {
                let outcome = run_title_with_capture_fixture(&mut session)?;
                assert!(
                    outcome.movie.state.state_4c,
                    "priming/presentation feedback must retain active movie"
                );
                assert!(
                    outcome
                        .movie
                        .requests
                        .iter()
                        .all(|row| !matches!(row.kind, MovieRequestKind::Stop { .. })),
                    "priming must not request Stop"
                );
                assert!(
                    session
                        .interpreter()
                        .slots()
                        .iter()
                        .any(|slot| slot.script_number == 256 && slot.cursor.0 == Some(1496)),
                    "native active-movie trigger must hold cursor1496"
                );
            }
        }
        // Explicit fixture terminal, not inferred decoder completion.
        session.submit_movie_feedback(MovieFeedback {
            generation,
            serial,
            kind: terminal,
        })?;
        let outcome = run_title_with_capture_fixture(&mut session)?;
        assert!(!outcome.movie.state.state_4c);
        assert!(
            !session
                .interpreter()
                .slots()
                .iter()
                .any(|slot| slot.script_number == 256 && slot.cursor.0 == Some(1496)),
            "terminal feedback must release authored movie wait"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; validates captured load-menu return flags"]
fn real_native_title_load_cancel_preserves_captured_flags_and_checkpoint() -> io::Result<()> {
    let flags = lycoris_engine::boot::TitleScriptFlags {
        progress: 3,
        selection: 1,
    }
    .after_opening_title_end();
    let mut request = real_native_title_request()?;
    request.title_resume_flags = Some(flags);
    // Resume flags take precedence over an obsolete directory observation.
    request.title_save_available = Some(false);
    let (mut session, _) = start_session(&request, || false)?;
    assert_eq!(
        lycoris_engine::boot::TitleScriptFlags::from_event_flags(&session.interpreter().flags),
        flags
    );
    // The windowed worker publishes its initial picture through this seek.
    session.seek(Tick(0), |_| false)?;
    assert_eq!(
        lycoris_engine::boot::TitleScriptFlags::from_event_flags(&session.interpreter().flags),
        flags
    );
    run_title_with_capture_fixture(&mut session)?;
    for _ in 0..9 {
        run_title_with_capture_fixture(&mut session)?;
    }
    print_title_failure("TITLE_LOAD_CANCEL_BRANCH", &session);
    assert!(
        session.world().map.animation.frame >= 3109.0,
        "USA map990/script256 return branch must jump directly to authored menu animation3109"
    );
    assert!(session.set_title_resume_flags(flags).is_err());
    session.seek(Tick(0), |_| false)?;
    assert_eq!(
        lycoris_engine::boot::TitleScriptFlags::from_event_flags(&session.interpreter().flags),
        flags
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; validates native repeat launch boundary"]
fn real_native_title_return_state_preserves_tick_zero_checkpoint() -> io::Result<()> {
    let (mut session, _) = start_session(&real_native_title_request()?, || false)?;
    session.set_title_return_state()?;
    assert!(!session.interpreter().flags.get(930));
    assert!(session.interpreter().flags.get(931));
    run_title_with_capture_fixture(&mut session)?;
    assert!(
        session.set_title_return_state().is_err(),
        "return launch state must be refused after a native Run"
    );
    session.seek(Tick(0), |_| false)?;
    assert!(!session.interpreter().flags.get(930));
    assert!(
        session.interpreter().flags.get(931),
        "seek must preserve the native repeat launch state"
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; explicit headless capture fixture"]
fn real_native_title_early_cross_engages_authored_skip() -> io::Result<()> {
    let (mut session, _) = start_session(&real_native_title_request()?, || false)?;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut accepted_tick = None;
    let mut dissolve_tick = None;
    let mut jump_tick = None;
    let mut menu_tick = None;
    for _ in 0..2_000 {
        let early_hold = session.tick().0 == 5;
        let poll_ready =
            session.tick().0 > 6
                && session
                    .world()
                    .fade
                    .get(0)
                    .is_none_or(|fade| fade.working() == 0)
                && session.interpreter().slots().iter().any(|slot| {
                    slot.script_number == 256 && matches!(slot.cursor.0, Some(236 | 420))
                });
        let held = if accepted_tick.is_none() && (early_hold || poll_ready) {
            lycoris_engine::pad::CROSS
        } else {
            0
        };
        pad.sample(true, held, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        run_title_with_capture_fixture(&mut session)?;
        if accepted_tick.is_none()
            && session
                .world()
                .fade
                .get(0)
                .is_some_and(|fade| fade.target_color() == 0x80000000)
        {
            accepted_tick = Some(session.tick().0);
            eprintln!(
                "TITLE_EARLY_CROSS accepted_tick={} early_edge_tick=5 then_fresh_native_poll_edge",
                session.tick().0
            );
        }
        if dissolve_tick.is_none() && session.world().dissolve_frame.is_some() {
            assert_eq!(
                session.world().fade_colors[0],
                Some([0x80000000; 4]),
                "developer skip must complete its held black fade before the common dissolve capture request"
            );
            dissolve_tick = Some(session.tick().0);
            eprintln!("TITLE_EARLY_CROSS dissolve_tick={}", session.tick().0);
        }
        if jump_tick.is_none() && session.world().map.animation.frame >= 3109. {
            jump_tick = Some(session.tick().0);
            eprintln!("TITLE_EARLY_CROSS animation3109_tick={}", session.tick().0);
        }
        if session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.script_number == 256 && slot.cursor.0 == Some(796))
        {
            menu_tick = Some(session.tick().0);
            break;
        }
    }
    assert!(
        accepted_tick.is_some(),
        "a fresh Cross edge at the native poll boundary must engage the authored offset300 skip fade, rather than complete the normal intro"
    );
    assert!(
        dissolve_tick.is_some(),
        "engaged skip must request native capture dissolve"
    );
    assert!(
        jump_tick.is_some(),
        "capture completion must release the authored jump to animation3109"
    );
    assert!(
        menu_tick.is_some(),
        "early Cross skip must reach the native menu"
    );
    assert!(accepted_tick < dissolve_tick && dissolve_tick < jump_tick && jump_tick <= menu_tick);
    eprintln!("TITLE_EARLY_CROSS menu_tick={menu_tick:?}");
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; full analog wall recovery"]
fn real_native_field_full_stick_wall_recovery() -> io::Result<()> {
    let mut request = real_native_title_request()?;
    request.field_entry = Some(lycoris_engine::game_state::SeedSource::FreshR1);
    let (mut session, _) = start_session(&request, || false)?;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut positions = Vec::new();
    for tick in 0..600 {
        let sticks = if (180..300).contains(&tick) {
            [128, 0, 128, 128]
        } else if (360..480).contains(&tick) {
            [128, 255, 128, 128]
        } else {
            [128; 4]
        };
        pad.sample(true, 0, sticks, [0; 12]);
        session.set_pad_state(pad);
        run_title_with_capture_fixture(&mut session)?;
        if [
            179, 180, 200, 220, 260, 299, 359, 360, 380, 420, 479, 539, 599,
        ]
        .contains(&tick)
        {
            let hero = session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id))
                .ok_or_else(|| io::Error::other("missing field hero"))?;
            eprintln!(
                "FIELD_RECOVERY_DIAG tick={tick} counter={} lasting={:?} root={:?} floor={:?} posture={:?} rotate={:?}",
                hero.anim.counter(),
                hero.animation.field_lasting,
                hero.animation.root_delta,
                hero.floor,
                hero.placement.posture,
                hero.rotate
            );
        }
        if [179, 299, 359, 479, 539, 599].contains(&tick) {
            let hero = session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id))
                .ok_or_else(|| io::Error::other("missing field hero"))?;
            positions.push(hero.placement.position);
            eprintln!(
                "FIELD_FULL_STICK tick={tick} position={:?} motion={:?} flags99={}",
                hero.placement.position,
                hero.anim.running(),
                session.interpreter().flags.get(99)
            );
        }
    }
    assert_ne!(positions[0], positions[1], "full cardinal input must move");
    assert_eq!(positions[1], positions[2], "released input must settle");
    let dx = positions[3].x - positions[2].x;
    let dz = positions[3].z - positions[2].z;
    assert!(
        dx * dx + dz * dz > 1.0,
        "reversing full stick must escape the blocked direction"
    );
    assert_eq!(
        positions[4], positions[5],
        "arrival must remain settled after the native exit completes"
    );
    assert_eq!(
        session.world().map.displayed,
        Some(740),
        "full-stick reversal must reach the authored room exit"
    );
    assert!(!session.interpreter().flags.get(99));
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; alternate debug field entry"]
fn real_native_field_r2_preserves_entry_and_runs_map_script() -> io::Result<()> {
    let mut request = real_native_title_request()?;
    request.field_entry = Some(lycoris_engine::game_state::SeedSource::DebugR2);
    let (mut session, _) = start_session(&request, || false)?;
    assert!(session.is_field());
    assert_eq!(session.world().map.displayed, Some(994));
    let seed = session
        .world()
        .session_seed
        .as_ref()
        .ok_or_else(|| io::Error::other("missing R2 seed"))?;
    assert_eq!(seed.entry.global_status & 0x40, 0x40);
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    for _ in 0..240 {
        pad.sample(true, 0, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        run_title_with_capture_fixture(&mut session)?;
    }
    assert_eq!(session.world().map.displayed, Some(994));
    assert!(session.world().actors.find_any_variant(1).is_some());
    eprintln!(
        "FIELD_R2 tick={} map={:?}",
        session.tick().0,
        session.world().map.displayed
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; real field initializer and map"]
fn real_native_field_bootstrap_and_movement() -> io::Result<()> {
    let mut request = real_native_title_request()?;
    request.field_entry = Some(lycoris_engine::game_state::SeedSource::FreshR1);
    let (mut session, _) = start_session(&request, || false)?;
    assert!(session.is_field());
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut positions = Vec::new();
    for tick in 0..420 {
        pad.sample(
            true,
            if (180..240).contains(&tick) {
                lycoris_engine::pad::UP
            } else {
                0
            },
            [128; 4],
            [0; 12],
        );
        session.set_pad_state(pad);
        run_title_with_capture_fixture(&mut session)?;
        if [179, 239, 359, 419].contains(&tick) {
            let id = session
                .world()
                .actors
                .find_any_variant(1)
                .ok_or_else(|| io::Error::other("native hero missing"))?;
            positions.push(
                session
                    .world()
                    .actors
                    .get(id)
                    .ok_or_else(|| io::Error::other("native hero missing"))?
                    .placement
                    .position,
            );
        }
        if tick % 60 == 0 {
            let hero = session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id));
            eprintln!(
                "FIELD tick={tick} map={:?} hero={:?} active={:?}",
                session.world().map.displayed,
                hero.map(|a| (a.placement.position, a.anim.counter(), a.movement.state())),
                session
                    .interpreter()
                    .slots()
                    .iter()
                    .filter(|s| s.cursor.0.is_some())
                    .map(|s| (s.script_number, s.cursor.0))
                    .collect::<Vec<_>>()
            );
        }
    }
    assert_eq!(positions.len(), 4);
    let travel = (positions[1].x - positions[0].x).hypot(positions[1].z - positions[0].z);
    assert!(
        travel > 1.0,
        "real field input must produce root-motion displacement: {positions:?}"
    );
    assert!(
        (positions[3].x - positions[2].x).abs() < 0.001
            && (positions[3].z - positions[2].z).abs() < 0.001,
        "released input must settle into stationary idle: {positions:?}"
    );
    assert_eq!(
        session.state(),
        lycoris_engine::session::SessionState::Running
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and LYCORIS_APP_REFERENCES route fixtures"]
fn real_native_field_walked_exit() -> io::Result<()> {
    #[derive(serde::Deserialize)]
    struct Route {
        waypoints: Vec<[f32; 2]>,
        grid: f32,
        return_stand: [f32; 2],
        door_stand: [f32; 2],
    }
    let route_path = route_fixture("map754-test-route.json")?;
    let route: Route =
        serde_json::from_slice(&std::fs::read(route_path)?).map_err(io::Error::other)?;
    assert!(route.waypoints.len() >= 2);
    let mut request = real_native_title_request()?;
    request.field_entry = Some(lycoris_engine::game_state::SeedSource::FreshR1);
    let (mut session, _) = start_session(&request, || false)?;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut waypoint = 1usize;
    let mut previous_sticks = [128; 4];
    let mut previous_held = 0;
    let mut previous_map = session.world().map.displayed;
    let mut arrived740 = None;
    let mut return_ready_since = None;
    let mut return_probe: Option<(usize, lycoris_engine::placement::Vector3)> = None;
    let mut return_probe_max = 0.0f32;
    let mut saw_door_script23 = false;
    let mut saw_door_approach = false;
    let return_route = [[-3300., -732.], [-3271., -732.]];
    let tick_limit = std::env::var("LYCORIS_FIELD_TEST_TICKS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(4_800);
    for tick in 0..tick_limit {
        let map = session.world().map.displayed;
        if map == Some(740)
            && session
                .interpreter()
                .slots()
                .iter()
                .any(|slot| slot.cursor.0.is_some() && slot.mode() == 3 && slot.script_number == 23)
        {
            saw_door_script23 = true;
            if let Some(hero) = session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id))
                && hero.movement.state() == 2
                && hero
                    .anim
                    .running()
                    .is_some_and(|request| request.index == 3)
                && (hero.placement.position.x - route.door_stand[0])
                    .hypot(hero.placement.position.z - route.door_stand[1])
                    < 20.0
            {
                saw_door_approach = true;
            }
        }
        if map == Some(740) && arrived740.is_none() {
            arrived740 = Some(tick);
            waypoint = 0;
            eprintln!("FIELD_EXIT reached740 tick={tick}; settling180 ticks before return");
        }
        let position = session
            .world()
            .actors
            .find_any_variant(1)
            .and_then(|id| session.world().actors.get(id))
            .map(|hero| hero.placement.position);
        if tick % 120 == 0
            && let Some(hero) = session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id))
        {
            eprintln!(
                "FIELD_EXIT_DIAG tick={tick} floor={:?} running={:?} counter={} root_delta={:?} root_world={} placement={:?} rotate={:?} movement_state={} walk={:?} render={:?}",
                hero.floor,
                hero.anim.running(),
                hero.anim.counter(),
                hero.animation.root_delta,
                hero.animation.root_delta_world_space,
                hero.placement,
                hero.rotate,
                hero.movement.state(),
                hero.camera_walk,
                hero.render
            );
            eprintln!(
                "FIELD_EXIT_SCRIPTS tick={tick} active={:?} flags={:?}",
                session
                    .interpreter()
                    .slots()
                    .iter()
                    .filter(|slot| slot.cursor.0.is_some())
                    .map(|slot| (slot.script_number, slot.cursor.0))
                    .collect::<Vec<_>>(),
                [0, 22, 99, 220, 916].map(|flag| (flag, session.interpreter().flags.get(flag)))
            );
            for other in session.world().actors.iter().filter(|other| {
                other.id != hero.id
                    && (other.placement.position.x - hero.placement.position.x)
                        .hypot(other.placement.position.z - hero.placement.position.z)
                        <= 100.
            }) {
                eprintln!(
                    "FIELD_EXIT_NEAR tick={tick} number={} position={:?} floor={:?} walk={:?} render={:?} attached={}",
                    other.number,
                    other.placement.position,
                    other.floor,
                    other.camera_walk,
                    other.render,
                    other.data_attached
                );
            }
        }
        let mut sticks = [128; 4];
        if let Some(position) = position {
            if let Some((started, origin)) = return_probe {
                if map != Some(754) {
                    return Err(io::Error::other(
                        "post-return movement probe unexpectedly left Jack's house",
                    ));
                }
                return_probe_max =
                    return_probe_max.max((position.x - origin.x).hypot(position.z - origin.z));
                sticks = if tick.saturating_sub(started) < 15 {
                    [128, 0, 128, 128]
                } else {
                    [128, 255, 128, 128]
                };
                if tick >= started + 30 {
                    assert!(
                        return_probe_max > 1.0,
                        "Jack returned to map754 but remained movement-locked"
                    );
                    assert!(
                        saw_door_script23,
                        "the roundtrip must pass through authored map740 door script23"
                    );
                    assert!(
                        saw_door_approach,
                        "map740 script23 must approach authored stand136 with move position state2 and clip3 before EVA_DOOR22"
                    );
                    let stale = session
                        .interpreter()
                        .slots()
                        .iter()
                        .filter(|slot| {
                            slot.cursor.0.is_some()
                                && slot.mode() == 3
                                && matches!(slot.script_number, 23 | 297)
                        })
                        .map(|slot| slot.script_number)
                        .collect::<Vec<_>>();
                    assert!(
                        stale.is_empty(),
                        "old map740 mode-3 scripts survived return: {stale:?}"
                    );
                    return Ok(());
                }
            } else {
                let returning = arrived740.is_some();
                let points = if returning {
                    &return_route[..]
                } else {
                    &route.waypoints[..]
                };
                let tolerance = if returning { 2. } else { route.grid };
                let mut goal = points[waypoint];
                if (position.x - goal[0]).hypot(position.z - goal[1]) <= tolerance
                    && waypoint + 1 < points.len()
                {
                    waypoint += 1;
                    goal = points[waypoint];
                    eprintln!(
                        "FIELD_EXIT waypoint={waypoint} tick={tick} position={position:?} goal={goal:?} returning={returning}"
                    );
                }
                let ready = if let Some(arrival) = arrived740 {
                    map == Some(740) && tick >= arrival + 180
                } else {
                    map == Some(754) && tick >= 180
                };
                if ready && session.world().field_transition.is_none() {
                    let camera = session.world().camera;
                    let base = lycoris_engine::field_control::camera_base_yaw(
                        camera.target.x - camera.position.x,
                        camera.target.z - camera.position.z,
                    );
                    let angle = (goal[0] - position.x).atan2(goal[1] - position.z) - base
                        + std::f32::consts::FRAC_PI_2;
                    // Encode real native radius24 through the retail32-unit raw dead zone.
                    let encode = |component: f32| -> u8 {
                        if component.abs() < 0.5 {
                            128
                        } else {
                            (128. + component.signum() * (32. + component.abs())).round() as u8
                        }
                    };
                    sticks[0] = encode(24. * angle.cos());
                    sticks[1] = encode(24. * angle.sin());
                }
                if arrived740.is_some()
                    && map == Some(754)
                    && session.world().field_transition.is_none()
                    && session.world().map.transition.is_none()
                    && !session.interpreter().flags.get(99)
                    && !session.interpreter().flags.get(22)
                {
                    let since = *return_ready_since.get_or_insert(tick);
                    if tick >= since + 60 {
                        let stand_error = (position.x - route.return_stand[0])
                            .hypot(position.z - route.return_stand[1]);
                        assert!(
                            stand_error < 5.0,
                            "map754 return must use authored stand1 {:?}, actual {:?}",
                            route.return_stand,
                            position
                        );
                        eprintln!(
                            "FIELD_EXIT returned754 settled tick={tick} position={position:?}; probing movement"
                        );
                        return_probe = Some((tick, position));
                        sticks = [128, 0, 128, 128];
                    }
                } else {
                    return_ready_since = None;
                }
            }
        } else if tick % 60 == 0 {
            eprintln!("FIELD_EXIT hero_missing tick={tick} map={map:?}; neutral pad");
        }
        // Actual USA map740/script23 requires an interaction edge while
        // contacting exit21. Supply pad input, never a transition override.
        let on_return_exit = map == Some(740)
            && session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id))
                .is_some_and(|hero| (hero.floor.land_normal >> 16) & 0xff == 21);
        let held = if on_return_exit && previous_held == 0 {
            lycoris_engine::pad::CIRCLE
        } else {
            0
        };
        if sticks != previous_sticks || held != previous_held || tick % 60 == 0 {
            eprintln!(
                "FIELD_EXIT tick={tick} mask={held} sticks={sticks:?} waypoint={waypoint} position={position:?} map={map:?} transition={:?}",
                session.world().field_transition
            );
            previous_sticks = sticks;
        }
        previous_held = held;
        pad.sample(true, held, sticks, [0; 12]);
        session.set_pad_state(pad);
        run_title_with_capture_fixture(&mut session)?;
        if session.world().map.displayed != previous_map {
            eprintln!(
                "FIELD_EXIT map_changed tick={tick} from={previous_map:?} to={:?} transition={:?}",
                session.world().map.displayed,
                session.world().field_transition
            );
            if previous_map == Some(740) && session.world().map.displayed == Some(754) {
                use lycoris_engine::world::EventAssets;
                let world = session.world();
                let hero = world
                    .actors
                    .find_any_variant(1)
                    .and_then(|id| world.actors.get(id))
                    .ok_or_else(|| io::Error::other("returned hero missing"))?;
                let (mut expected, _, _) =
                    lycoris_session_assets::SourceAssets::open(&request.game_path)?;
                expected.prepare_map_for_script(754, || false)?;

                expected.update_field_landscape(
                    754,
                    world.map.animation.evaluated_frame(),
                    world.map.world_clock.day_frame(),
                    &world.map.object_animation.frames,
                    &world.map.visibility,
                    &world.map.landscape_visibility,
                )?;
                let position = hero.placement.position;
                let ground = expected
                    .ground_height(Some(754), [position.x, position.y, position.z])?
                    .ok_or_else(|| io::Error::other("return stand ground missing"))?;
                assert_eq!(
                    world.camera_system.rail_forced, None,
                    "outgoing city camera contact re-forced a house rail"
                );
                let solve = world
                    .camera_system
                    .rail_solve
                    .ok_or_else(|| io::Error::other("return rail solve missing"))?;
                assert_eq!(solve.index, 1, "return must choose nearby house RailCam01");
                let pose = expected
                    .camera_rail_sample(Some(754), solve.camera, solve.frame)?
                    .ok_or_else(|| io::Error::other("source house rail sample missing"))?;
                let frame = world
                    .camera_system
                    .frame
                    .ok_or_else(|| io::Error::other("return camera frame missing"))?;
                for (actual, source) in frame
                    .eye
                    .into_iter()
                    .zip(pose.camera)
                    .chain(frame.target.into_iter().zip(pose.target))
                {
                    assert!(
                        (actual - source).abs() < 0.001,
                        "first returned camera differs from destination source: {actual} vs {source}"
                    );
                }
                eprintln!(
                    "FIELD_EXIT_RETURN_CAMERA tick={tick} contact={ground:?} solve={solve:?} eye={:?} target={:?}",
                    frame.eye, frame.target
                );

                let high = u32::from(hero.floor.attribute & 4 == 0)
                    | (u32::from(hero.floor.touched) << 1)
                    | (((hero.floor.attribute >> 8) & 1) << 2);
                if lycoris_engine::movement::take_height(ground.payload, high) {
                    assert_eq!(
                        hero.floor.land_normal, ground.payload,
                        "accepted destination floor differs from source"
                    );
                } else {
                    assert!(
                        lycoris_engine::movement::take_height(hero.floor.land_normal, high),
                        "rejected barrier must leave a permitted cached floor"
                    );
                }
                assert_eq!(
                    (hero.floor.land_event, hero.floor.land_camera),
                    (ground.land_event, ground.camera_payload),
                    "first destination camera Run must see destination event/camera contact"
                );
            }
            previous_map = session.world().map.displayed;
        }
    }
    Err(io::Error::other(format!(
        "ordinary analog pad did not complete native754->740->754 walked exits; waypoint={waypoint} arrived740={arrived740:?} map={:?} transition={:?}",
        session.world().map.displayed,
        session.world().field_transition
    )))
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and LYCORIS_APP_REFERENCES route fixtures"]
fn real_native_field_walked_exit_740_to_560() -> io::Result<()> {
    #[derive(serde::Deserialize)]
    struct Route {
        waypoints: Vec<[f32; 2]>,
        grid: f32,
    }
    let route754: Route =
        serde_json::from_slice(&std::fs::read(route_fixture("map754-test-route.json")?)?)
            .map_err(io::Error::other)?;
    let route740: Route = serde_json::from_slice(&std::fs::read(route_fixture(
        "map740-exit2-test-route.json",
    )?)?)
    .map_err(io::Error::other)?;
    assert!(route754.waypoints.len() >= 2 && route740.waypoints.len() >= 2);

    let mut request = real_native_title_request()?;
    request.field_entry = Some(lycoris_engine::game_state::SeedSource::FreshR1);
    let (mut session, _) = start_session(&request, || false)?;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut waypoint = 1usize;
    let mut arrived740 = None;
    let mut arrived560 = None;
    let mut saw_state6_preload_hold = false;
    let mut last_progress_tick = 0usize;
    let tick_limit = std::env::var("LYCORIS_FIELD_TEST_TICKS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(10_000);

    for tick in 0..tick_limit {
        let map = session.world().map.displayed;
        if map == Some(740) && arrived740.is_none() {
            arrived740 = Some(tick);
            waypoint = 1;
            last_progress_tick = tick;
            eprintln!("FIELD_BROAD reached740 tick={tick}; steering to authored exit2");
        }
        if map == Some(560) && arrived560.is_none() {
            arrived560 = Some(tick);
            eprintln!("FIELD_BROAD reached560 tick={tick}; waiting for native settle");
        }
        if session
            .world()
            .map
            .transition
            .is_some_and(|transition| transition.state == 6)
            && session
                .world()
                .field_transition
                .is_some_and(|transition| transition.attach_data_held)
        {
            saw_state6_preload_hold = true;
        }

        let position = session
            .world()
            .actors
            .find_any_variant(1)
            .and_then(|id| session.world().actors.get(id))
            .map(|hero| hero.placement.position);
        let mut sticks = [128; 4];
        if let Some(position) = position {
            if let Some(arrival) = arrived560 {
                let settled = tick >= arrival + 120
                    && session.world().field_transition.is_none()
                    && session.world().map.transition.is_none()
                    && !session.interpreter().flags.get(99)
                    && session
                        .world()
                        .fade
                        .get(0)
                        .is_none_or(|fade| fade.working() == 0)
                    && session
                        .world()
                        .actors
                        .find_any_variant(1)
                        .and_then(|id| session.world().actors.get(id))
                        .is_some_and(|hero| hero.data_attached);
                if settled {
                    assert!(
                        saw_state6_preload_hold,
                        "ordinary field travel must hold map state 6 for Step3 preloads"
                    );
                    eprintln!(
                        "FIELD_BROAD settled560 tick={tick} position={position:?} fade={:?}",
                        session.world().fade.get(0).map(|fade| fade.working())
                    );
                    return Ok(());
                }
            } else {
                let (route, ready) = if let Some(arrival) = arrived740 {
                    (&route740, map == Some(740) && tick >= arrival + 180)
                } else {
                    (&route754, map == Some(754) && tick >= 180)
                };
                let mut goal = route.waypoints[waypoint];
                if (position.x - goal[0]).hypot(position.z - goal[1]) <= route.grid
                    && waypoint + 1 < route.waypoints.len()
                {
                    waypoint += 1;
                    last_progress_tick = tick;
                    goal = route.waypoints[waypoint];
                    eprintln!(
                        "FIELD_BROAD waypoint={waypoint} tick={tick} map={map:?} position={position:?} goal={goal:?}"
                    );
                }
                if ready && session.world().field_transition.is_none() {
                    let camera = session.world().camera;
                    let base = lycoris_engine::field_control::camera_base_yaw(
                        camera.target.x - camera.position.x,
                        camera.target.z - camera.position.z,
                    );
                    let angle = (goal[0] - position.x).atan2(goal[1] - position.z) - base
                        + std::f32::consts::FRAC_PI_2;
                    let encode = |component: f32| -> u8 {
                        if component.abs() < 0.5 {
                            128
                        } else {
                            (128. + component.signum() * (32. + component.abs())).round() as u8
                        }
                    };
                    sticks[0] = encode(24. * angle.cos());
                    sticks[1] = encode(24. * angle.sin());
                }
            }
        }
        pad.sample(true, 0, sticks, [0; 12]);
        session.set_pad_state(pad);
        run_title_with_capture_fixture(&mut session)?;
        if arrived740.is_some()
            && arrived560.is_none()
            && tick.saturating_sub(last_progress_tick) > 300
        {
            return Err(io::Error::other(format!(
                "map740 authored route made no waypoint progress for 300 ticks; waypoint={waypoint} position={position:?}"
            )));
        }
        if tick % 120 == 0 {
            eprintln!(
                "FIELD_BROAD tick={tick} map={:?} waypoint={waypoint} position={position:?} transition={:?} fade={:?}",
                session.world().map.displayed,
                session.world().field_transition,
                session.world().fade.get(0).map(|fade| fade.working())
            );
        }
    }
    Err(io::Error::other(format!(
        "ordinary analog pad did not complete real USA 754->740->560 route; waypoint={waypoint} arrived740={arrived740:?} arrived560={arrived560:?} map={:?} transition={:?} fade={:?}",
        session.world().map.displayed,
        session.world().field_transition,
        session.world().fade.get(0).map(|fade| fade.working())
    )))
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and LYCORIS_APP_REFERENCES route fixtures"]
fn real_native_field_exit2_contact_loads_map560() -> io::Result<()> {
    #[derive(serde::Deserialize)]
    struct ContactFixture {
        map: u32,
        exit: u8,
        destination: u32,
        contact_position: [f32; 3],
        contact_target: [f32; 3],
        destination_stand: [f32; 3],
    }
    let path = route_fixture("map740-exit2-test-route.json")?;
    let fixture: ContactFixture =
        serde_json::from_slice(&std::fs::read(path)?).map_err(io::Error::other)?;
    assert_eq!(
        (fixture.map, fixture.exit, fixture.destination),
        (740, 2, 560)
    );

    // Reuse the executed fresh-R1 initializer, changing only its explicit
    // field-entry tuple to the USA RLF2 exit-2 stand. The test-only seed
    // hook above is compiled out of production builds.
    let mut request = real_native_title_request()?;
    request.field_entry = Some(lycoris_engine::game_state::SeedSource::FreshR1);
    let (seed_session, _) = start_session(&request, || false)?;
    let mut seed = lycoris_engine::game_state::SessionSeed::Ready(Box::new(
        seed_session
            .world()
            .session_seed
            .clone()
            .ok_or_else(|| io::Error::other("fresh R1 field seed missing"))?,
    ));
    let ready = seed
        .ready_mut()
        .ok_or_else(|| io::Error::other("fresh R1 field seed is not ready"))?;
    let return_location = lycoris_engine::game_state::ReturnLocation {
        map: fixture.map,
        position: fixture
            .contact_position
            .map(|component| component.round() as i32),
    };
    let position = [
        fixture.contact_position[0],
        fixture.contact_position[1],
        fixture.contact_position[2],
        1.0,
    ];
    ready.entry.active_map = Some(fixture.map);
    ready.entry.return_location = Some(return_location);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.state.config.set_return_location(return_location);
    ready.state.config.set_hero_position(position);
    request.session_seed = Some(seed);

    let (mut session, _) = start_session(&request, || false)?;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut arrived = None;
    let mut saw_state6_preload_hold = false;
    let mut movement_probe: Option<(usize, lycoris_engine::placement::Vector3)> = None;
    let mut movement_probe_max = 0.0f32;
    for tick in 0usize..2_400 {
        let map = session.world().map.displayed;
        if session
            .world()
            .map
            .transition
            .is_some_and(|transition| transition.state == 6)
            && session
                .world()
                .field_transition
                .is_some_and(|transition| transition.attach_data_held)
        {
            saw_state6_preload_hold = true;
        }
        if map == Some(fixture.destination) && arrived.is_none() {
            arrived = Some(tick);
            eprintln!("FIELD_CONTACT reached{} tick={tick}", fixture.destination);
        }
        let sticks = if let Some((started, _)) = movement_probe {
            if tick.saturating_sub(started) < 30 {
                [128, 0, 128, 128]
            } else {
                [128, 255, 128, 128]
            }
        } else if map == Some(fixture.map) && tick >= 180 {
            let position = session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id))
                .map(|hero| hero.placement.position)
                .ok_or_else(|| io::Error::other("contact-fixture hero missing"))?;
            let camera = session.world().camera;
            let base = lycoris_engine::field_control::camera_base_yaw(
                camera.target.x - camera.position.x,
                camera.target.z - camera.position.z,
            );
            let angle = (fixture.contact_target[0] - position.x)
                .atan2(fixture.contact_target[2] - position.z)
                - base
                + std::f32::consts::FRAC_PI_2;
            let encode = |component: f32| -> u8 {
                if component.abs() < 0.5 {
                    128
                } else {
                    (128. + component.signum() * (32. + component.abs())).round() as u8
                }
            };
            [
                encode(24. * angle.cos()),
                encode(24. * angle.sin()),
                128,
                128,
            ]
        } else {
            [128; 4]
        };
        pad.sample(true, 0, sticks, [0; 12]);
        session.set_pad_state(pad);
        run_title_with_capture_fixture(&mut session)?;
        if tick % 120 == 0
            && let Some(hero) = session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id))
        {
            eprintln!(
                "FIELD_CONTACT tick={tick} map={:?} position={:?} floor={:?} flags99={} transition={:?}",
                session.world().map.displayed,
                hero.placement.position,
                hero.floor,
                session.interpreter().flags.get(99),
                session.world().field_transition
            );
        }
        if let Some((started, origin)) = movement_probe {
            if session.world().map.displayed != Some(fixture.destination) {
                return Err(io::Error::other("movement probe unexpectedly left map560"));
            }
            let position = session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id))
                .map(|hero| hero.placement.position)
                .ok_or_else(|| io::Error::other("movement-probe hero missing"))?;
            movement_probe_max =
                movement_probe_max.max((position.x - origin.x).hypot(position.z - origin.z));
            if tick >= started + 60 {
                assert!(
                    movement_probe_max > 1.0,
                    "map560 arrival accepted opposing full-stick input but remained movement-locked"
                );
                return Ok(());
            }
        }
        if let Some(arrival) = arrived
            && tick >= arrival + 120
            && movement_probe.is_none()
            && session.world().field_transition.is_none()
            && session.world().map.transition.is_none()
            && !session.interpreter().flags.get(99)
            && session
                .world()
                .fade
                .get(0)
                .is_none_or(|fade| fade.working() == 0)
        {
            let hero = session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id))
                .ok_or_else(|| io::Error::other("destination hero missing"))?;
            let stand_error = (hero.placement.position.x - fixture.destination_stand[0])
                .hypot(hero.placement.position.z - fixture.destination_stand[2]);
            assert!(
                stand_error < 5.0,
                "map560 arrival must use authored stand3: expected {:?}, actual {:?}",
                fixture.destination_stand,
                hero.placement.position
            );
            assert!(hero.data_attached, "destination hero data must be attached");
            assert!(
                saw_state6_preload_hold,
                "map state6 must hold until Step3 completes hero/model preloads"
            );
            movement_probe = Some((tick, hero.placement.position));
        }
    }
    Err(io::Error::other(format!(
        "source-derived map740 exit2 did not settle on map560; arrived={arrived:?} map={:?} transition={:?} flags99={} fade={:?}",
        session.world().map.displayed,
        session.world().field_transition,
        session.interpreter().flags.get(99),
        session.world().fade.get(0).map(|fade| fade.working())
    )))
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; explicit headless capture fixture"]
fn real_native_title_later_cross_captures_sequence_without_held_black() -> io::Result<()> {
    let (mut session, _) = start_session(&real_native_title_request()?, || false)?;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut pressed_tick = None;
    let mut dissolve_seen = false;
    let mut menu_seen = false;
    for _ in 0..4_000 {
        let later_poll = pressed_tick.is_none()
            && session
                .interpreter()
                .slots()
                .iter()
                .any(|slot| slot.script_number == 256 && slot.cursor.0 == Some(420));
        if later_poll {
            pressed_tick = Some(session.tick().0 + 1);
        }
        pad.sample(
            true,
            if later_poll {
                lycoris_engine::pad::CROSS
            } else {
                0
            },
            [128; 4],
            [0; 12],
        );
        session.set_pad_state(pad);
        run_title_with_capture_fixture(&mut session)?;
        assert!(
            session
                .world()
                .fade
                .get(0)
                .is_none_or(|fade| fade.target_color() != 0x80000000),
            "later sequence Cross must bypass the developer held-black fade at offset300"
        );
        if !dissolve_seen && session.world().dissolve_frame.is_some() {
            assert!(
                pressed_tick.is_some(),
                "capture must follow an actual Cross edge at the later native poll"
            );
            assert!(
                session
                    .world()
                    .fade_colors
                    .iter()
                    .flatten()
                    .all(|colors| colors.iter().all(|color| color >> 24 == 0)),
                "later sequence capture must have no opaque held-black colour overlay"
            );
            dissolve_seen = true;
            eprintln!(
                "TITLE_LATER_CROSS pressed_tick={pressed_tick:?} dissolve_tick={}",
                session.tick().0
            );
        }
        if session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.script_number == 256 && slot.cursor.0 == Some(796))
        {
            menu_seen = true;
            break;
        }
    }
    assert!(
        pressed_tick.is_some(),
        "actual later sequence input boundary must be observed"
    );
    assert!(
        dissolve_seen,
        "later Cross must request the common captured-image dissolve"
    );
    assert!(menu_seen, "later Cross must reach the native menu");
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; physical pad answers the native menu"]
fn real_native_title_menu_pad_confirms_authored_branch() -> io::Result<()> {
    let (mut session, _) = start_session(&real_native_title_request()?, || false)?;
    let mut menu_seen = false;
    for _ in 0..4_000 {
        run_title_with_capture_fixture(&mut session)?;
        if session
            .interpreter()
            .slots()
            .iter()
            // 792 is a yielding nop. Its next cursor796 is the actual
            // input-poll boundary, so press after that authored yield.
            .any(|slot| slot.script_number == 256 && slot.cursor.0 == Some(796))
        {
            menu_seen = true;
            break;
        }
    }
    if !menu_seen {
        print_title_failure("TITLE_MENU", &session);
    }
    assert!(
        menu_seen,
        "native menu input-poll boundary at authored offset796 was not reached"
    );
    assert!(
        session.session_seed().is_none(),
        "title must not need a field seed"
    );
    let flags =
        lycoris_engine::boot::TitleScriptFlags::from_event_flags(&session.interpreter().flags);
    for (held, expected) in [
        (
            lycoris_engine::pad::R1,
            lycoris_engine::game_state::SeedSource::FreshR1,
        ),
        (
            lycoris_engine::pad::R2,
            lycoris_engine::game_state::SeedSource::DebugR2,
        ),
        (
            lycoris_engine::pad::R1 | lycoris_engine::pad::R2,
            lycoris_engine::game_state::SeedSource::FreshR1,
        ),
    ] {
        assert_eq!(flags.development_entry(held), Some(expected));
    }
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let menu_choice = |session: &PlaybackSession| {
        u8::from(session.interpreter().flags.get(928))
            | (u8::from(session.interpreter().flags.get(929)) << 1)
    };
    assert_eq!(
        menu_choice(&session),
        0,
        "no save service defaults to New Game"
    );
    for (button, sticks, expected) in [
        (0, [128, 255, 128, 128], 1),
        (0, [128, 0, 128, 128], 0),
        (lycoris_engine::pad::DOWN, [128; 4], 1),
        (lycoris_engine::pad::UP, [128; 4], 0),
    ] {
        pad.sample(true, button, sticks, [0; 12]);
        session.set_pad_state(pad);
        run_title_with_capture_fixture(&mut session)?;
        pad.sample(true, 0, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        let mut settled = false;
        for _ in 0..300 {
            run_title_with_capture_fixture(&mut session)?;
            if menu_choice(&session) == expected
                && session
                    .interpreter()
                    .slots()
                    .iter()
                    .any(|slot| slot.script_number == 256 && slot.cursor.0 == Some(796))
            {
                settled = true;
                break;
            }
        }
        if !settled {
            print_title_failure("TITLE_MENU_NAVIGATION", &session);
        }
        assert!(
            settled,
            "physical navigation must select authored menu choice{expected}"
        );
    }
    pad.sample(true, lycoris_engine::pad::CROSS, [128; 4], [0; 12]);
    session.set_pad_state(pad);
    let mut confirmed = false;
    for _ in 0..120 {
        run_title_with_capture_fixture(&mut session)?;
        let flags = &session.interpreter().flags;
        if flags.get(930) && flags.get(931) {
            confirmed = true;
            break;
        }
    }
    if !confirmed {
        print_title_failure("TITLE_MENU_AFTER_PAD", &session);
        println!(
            "PAD held{:04x} edge{:04x} answered{} fades{:?}",
            session.world().pad.held,
            session.world().pad.edge,
            session.world().pad.answered,
            (0..3)
                .map(|slot| session.world().fade.get(slot).map(|fade| fade.working()))
                .collect::<Vec<_>>()
        );
    }
    assert!(
        confirmed,
        "physical Cross edge must take authored confirm branch and set930/931=3"
    );
    assert_eq!(
        menu_choice(&session),
        0,
        "confirm preserves ordinary New Game endpoint selector"
    );
    Ok(())
}

#[test]
fn gpu_stage_is_one_ordered_playing_successor_without_explicit_holds() {
    let playing = PlaybackPhase::Playing;
    assert_eq!(
        next_staging_tick(&playing, 7, Some((7, Tick(40))), Tick(40), None),
        Some(Tick(41)),
        "eligible + 1 may be rendered offscreen"
    );
    assert_eq!(
        next_staging_tick(&playing, 7, Some((7, Tick(40))), Tick(39), None),
        None,
        "lookahead never exceeds one tick beyond current eligibility"
    );
    assert_eq!(
        next_staging_tick(&playing, 7, Some((7, Tick(40))), Tick(80), None),
        Some(Tick(41)),
        "a late host still stages the immediate successor, never the newest packet"
    );
    assert_eq!(
        next_staging_tick(&playing, 8, Some((7, Tick(40))), Tick(40), None),
        None,
        "a stale painted epoch cannot select a new epoch's packet"
    );
    assert_eq!(
        next_staging_tick(
            &PlaybackPhase::Paused,
            7,
            Some((7, Tick(40))),
            Tick(40),
            None
        ),
        None
    );
    assert_eq!(
        next_staging_tick(&playing, 7, Some((7, Tick(40))), Tick(40), Some(Tick(41))),
        None,
        "first-picture and capture holds remain on the synchronous exact path"
    );
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; prints bounded real manifest receipts"]
fn real_implicit_map_manifest_contains_501_actor_without_running_a_tick() -> io::Result<()> {
    let game_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other("LYCORIS_GAME_PATH is required; fixture check cannot skip")
        })?;
    for (file, script) in [(501, 1), (757, 2)] {
        let request = PlayRequest {
            dialogue_mode: Default::default(),
            sound_output: 0,
            accuracy_preview: false,
            // The dual-voice lane is off in these fixtures (owner's enhancement, off by default).
            voice_source_2: None,
            primary_voice_source: None,
            dual_voice_wait: false,
            game_path: game_path.clone(),
            file,
            script,
            mode: 1,
            seed: 0,
            fast_seed: Some(0),
            current_character: DEFAULT_CURRENT_CHARACTER,
            widescreen: false,
            world_clock_start_ticks: DEFAULT_WORLD_CLOCK_TICKS,
            ticks: Some(0),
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
            debug_block: false,
            player_attached: false,
            window_auto_confirm: None,
            message_auto_advance: false,
            preload_trigger_map: true,
            starting_map: None,
        };
        let (session, facts) = start_session(&request, || false)?;
        assert_eq!(facts.build, GameBuild::Usa);
        assert_eq!(session.tick(), Tick(0));
        assert!(
            !facts.truncated,
            "real manifest exceeds configured discovery bounds"
        );
        let prepared = session.prepared();
        let actor = prepared
            .dependencies
            .characters
            .iter()
            .any(|row| row.value == 2215 && row.disk == Some(DiskIndex(1903)));
        println!(
            "MANIFEST {file}/{script}: source {}, build {:?}, scripts {}, bytes {}, commands {}, characters {}, maps {:?}, unresolved {}, actor2215/disk1903 {actor}, tick {}",
            game_path.display(),
            facts.build,
            facts.scripts_walked,
            prepared.discovery.bytes_walked,
            facts.commands_walked,
            facts.characters,
            facts.map_ids,
            facts.unresolved,
            session.tick().0
        );
        assert!(prepared.discovery.scripts_walked <= DiscoveryLimits::default().scripts);
        assert!(prepared.discovery.bytes_walked <= DiscoveryLimits::default().bytes);
        if file == 501 {
            assert!(actor, "implicit map500/script99 literal dependency missing");
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn real_501_packet15_fades_jack_and_keeps_clive_opaque() -> io::Result<()> {
    let game_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?;
    let request = PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        // The dual-voice lane is off in these fixtures (owner's enhancement, off by default).
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
        game_path,
        file: 501,
        script: 1,
        mode: 1,
        seed: 0,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: true,
        world_clock_start_ticks: world_clock_ticks(1, 7, 0),
        ticks: Some(4250),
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
        debug_block: false,
        player_attached: false,
        window_auto_confirm: None,
        message_auto_advance: false,
        preload_trigger_map: true,
        starting_map: None,
    };
    let (mut session, _) = start_session(&request, || false)?;
    session.advance(4250)?;
    let jack = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 1)
        .ok_or_else(|| io::Error::other("Jack absent"))?;
    let clive = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 68)
        .ok_or_else(|| io::Error::other("Clive absent"))?;
    assert_eq!(jack.camera_fade.value, 0.0);
    assert_eq!(clive.camera_fade.value, 1.0);
    assert_eq!(
        jack.placement.position.as_array(),
        [2242.0, -0.054_198_98, 19.0]
    );
    assert_eq!(
        clive.placement.position.as_array(),
        [2217.0, -0.054_198_98, 39.0]
    );
    Ok(())
}

/// One resolved placement, for the layout and content fixtures. Only the
/// fields those two read are meaningful here.
fn placement(model_index: u32, disk: u32, position: [f32; 3]) -> ScenePlacement {
    let root = lycoris_render::published::placement_matrix(lycoris_engine::placement::Placement {
        position: lycoris_engine::placement::Vector3::new(position[0], position[1], position[2]),
        posture: lycoris_engine::placement::Posture::default(),
    })
    .unwrap_or(lycoris_assets::transform::NodeMatrices {
        base: [[0.0; 4]; 4],
        world: [[0.0; 4]; 4],
    });
    ScenePlacement {
        model_camera_binding: None,
        object_registration: 0,
        actor: ActorId {
            index: model_index as u16,
            generation: 1,
        },
        character: model_index,
        variant: 0,
        disk: Some(DiskIndex(disk)),
        selector: Some(1),
        address: Some(format!("{disk}#0.1/1~0")),
        package: Some(Arc::new(vec![0u8; 16])),
        prepared_materials: None,
        tree_segment: 0,
        tree_offset: 0,
        root,
        pose: None,
        pose_word: 0,
        page: None,
        pose_tracks: 0,
        pose_bound: 0,
        pose_unbound: 0,
        yaw_only: true,
        model_index,
        position,
        yaw: 0.0,
        visible: true,
        items: 1,
        triangles: 1,
        hidden_at_spawn: 0,
        unresolved: None,
        palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
        colour_rate: [1.0; 4],
        node_colour_rates: Vec::new(),
        node_palette_morphs: Vec::new(),
        texture_modifiers: Vec::new(),
        shadow_colour_rate: [1.0; 4],
        bustup: None,
    }
}

/// Plan section 3's reuse rule: a picture whose actors only moved keeps its
/// layout generation, because a generation is topology and a placement is
/// not.
#[test]
fn a_layout_generation_survives_every_tick_whose_topology_is_unchanged() {
    let mut tracker = LayoutTracker::default();
    let mut packet = FramePacket::default();
    packet.placements.push(placement(3, 1207, [0.0, 0.0, 0.0]));
    packet.placements.push(placement(7, 1029, [1.0, 0.0, 0.0]));
    let mut key = Vec::new();
    packet.write_layout_key(&mut key);
    let (first, reused) = tracker.observe(&key);
    assert_eq!(
        (first, reused),
        (1, false),
        "the first picture has no predecessor"
    );
    // Sixty ticks of motion: the same actors, moving.
    for tick in 1..=60 {
        packet.placements.clear();
        packet
            .placements
            .push(placement(3, 1207, [tick as f32, 0.0, 0.0]));
        packet
            .placements
            .push(placement(7, 1029, [1.0, tick as f32, 0.0]));
        packet.write_layout_key(&mut key);
        let (generation, reused) = tracker.observe(&key);
        assert_eq!(generation, first, "tick {tick} kept the generation");
        assert!(reused, "tick {tick} reused it");
    }
    assert_eq!((tracker.reused(), tracker.replaced()), (60, 1));
    assert_eq!(tracker.reuse_rate(), Some(60.0 / 61.0));
}

/// Topology, ordering and ownership each replace it.
#[test]
fn a_topology_change_replaces_the_generation() {
    let mut tracker = LayoutTracker::default();
    let one: Vec<LayoutEntry> = vec![(3, 1207, Some(1), 0), (7, 1029, Some(1), 0)];
    let (first, _) = tracker.observe(&one);
    // An actor appears.
    let (added, reused) = tracker.observe(&[
        (3, 1207, Some(1), 0),
        (7, 1029, Some(1), 0),
        (9, 3154, Some(1), 0),
    ]);
    assert!(!reused);
    assert_ne!(added, first);
    // The same actors in a different order — the console's object
    // registration order is the paint-order tie-break, so this is a
    // different scene and not the same one re-sorted.
    let (reordered, reused) = tracker.observe(&[
        (7, 1029, Some(1), 0),
        (3, 1207, Some(1), 0),
        (9, 3154, Some(1), 0),
    ]);
    assert!(!reused);
    assert_ne!(reordered, added);
    // A slot that changed owner: same index, different package.
    let (owner, reused) = tracker.observe(&[
        (7, 1029, Some(1), 0),
        (3, 1208, Some(1), 0),
        (9, 3154, Some(1), 0),
    ]);
    assert!(!reused);
    assert_ne!(owner, reordered);

    let (model, reused) = tracker.observe(&[
        (7, 1029, Some(1), 0),
        (3, 1208, Some(43), 0),
        (9, 3154, Some(1), 0),
    ]);
    assert!(!reused);
    assert_ne!(model, owner);
    // And back to the first topology: a generation is never reused by
    // value, because the geometry it named has been retired.
    let (again, reused) = tracker.observe(&one);
    assert!(!reused);
    assert_ne!(again, first);
    assert_eq!((tracker.reused(), tracker.replaced()), (0, 6));
    assert_eq!(tracker.reuse_rate(), Some(0.0));
}

/// The content word is what the presenter compares: it moves when a
/// placement moves and is stable when nothing does, so an upload decision
/// never depends on holding the previous packet.
#[test]
fn the_content_word_tracks_the_placements_and_not_the_topology() {
    let mut packet = FramePacket::default();
    packet.placements.push(placement(3, 1207, [0.0, 0.0, 0.0]));
    let still = packet.content_word();
    assert_eq!(
        still,
        packet.content_word(),
        "it is a function of the packet"
    );
    packet.placements.clear();
    packet.placements.push(placement(3, 1207, [0.0, 0.0, 0.25]));
    assert_ne!(
        still,
        packet.content_word(),
        "a moved actor is a new picture"
    );
    // A layout change is not required for the content to move, and an
    // unresolved placement contributes nothing either way.
    packet.placements.clear();
    packet.placements.push(placement(3, 1207, [0.0, 0.0, 0.0]));
    let mut unresolved = placement(9, 3154, [5.0, 0.0, 0.0]);
    unresolved.package = None;
    packet.placements.push(unresolved);
    assert_eq!(still, packet.content_word());
}

#[test]
fn map_only_animation_changes_the_presenters_content_word() {
    let scene = Arc::new(crate::picture_worker::map_scene_fixture(6, 1, 0, false));
    let mut packet = FramePacket {
        map: Some(MapPlacement {
            renderer_constructor_flags_59d: None,
            object_registration: 0,
            object_alphas: Vec::new(),
            object_rates: Vec::new(),
            map: 6,
            disk: 212,
            revision: 1,
            address: "212/3~0".into(),
            receiver: false,
            items: 0,
            hidden_by_script: 0,
            hidden_nodes: Vec::new(),
            display_visible: true,
            colour_rate: [1.0; 4],
            environment_colour: None,
            fog: None,
            transition: None,
            scene,
            lights: None,
            animation_frame: Some(283.0),
            pose: None,
            pose_digest: 1,
            pose_parts: lycoris_render::map_pose::PoseDigestParts::default(),
        }),
        ..Default::default()
    };
    let still = packet.content_word();
    let mut layout = Vec::new();
    packet.write_layout_key(&mut layout);
    if let Some(map) = &mut packet.map {
        map.pose_digest = 2;
    }
    assert_ne!(still, packet.content_word());
    let mut after_layout = Vec::new();
    packet.write_layout_key(&mut after_layout);
    assert_eq!(layout, after_layout);
    assert!(packet.placements.is_empty());
    assert_eq!(packet.particle_content, 0);
    let animated = packet.content_word();
    packet.map.as_mut().unwrap().renderer_constructor_flags_59d = Some(0x09);
    let born_off = packet.content_word();
    assert_ne!(animated, born_off);
    packet.map.as_mut().unwrap().renderer_constructor_flags_59d = Some(0x0b);
    assert_ne!(born_off, packet.content_word());
}

#[test]
fn fog_uniforms_stay_out_of_content_but_the_baked_classification_does_not()
-> Result<(), &'static str> {
    let scene = Arc::new(crate::picture_worker::map_scene_fixture(6, 1, 0, false));
    let mut packet = FramePacket {
        map: Some(MapPlacement {
            renderer_constructor_flags_59d: None,
            object_registration: 0,
            object_alphas: Vec::new(),
            object_rates: Vec::new(),
            map: 6,
            disk: 212,
            revision: 1,
            address: "212/3~0".into(),
            receiver: false,
            items: 0,
            hidden_by_script: 0,
            hidden_nodes: Vec::new(),
            display_visible: true,
            colour_rate: [1.0; 4],
            environment_colour: None,
            fog: Some(crate::scene_pass::SceneFog {
                enabled: true,
                a: -195.0,
                b: 675_000.0,
                colour: [30, 51, 46],
                always: true,
                threshold: None,
            }),
            transition: None,
            scene,
            lights: None,
            animation_frame: Some(486.0),
            pose: None,
            pose_digest: 0,
            pose_parts: lycoris_render::map_pose::PoseDigestParts::default(),
        }),
        ..Default::default()
    };
    let baseline = packet.content_word();
    let fog = packet
        .map
        .as_mut()
        .and_then(|map| map.fog.as_mut())
        .ok_or("the fixture carries fog")?;
    fog.a = -100.0;
    fog.b = 200_000.0;
    fog.colour = [4, 29, 35];
    assert_eq!(baseline, packet.content_word());

    let fog = packet
        .map
        .as_mut()
        .and_then(|map| map.fog.as_mut())
        .ok_or("the fixture carries fog")?;
    fog.always = false;
    fog.threshold = Some(1_500.0);
    assert_ne!(baseline, packet.content_word());
    let finite = packet.content_word();
    packet
        .map
        .as_mut()
        .and_then(|map| map.fog.as_mut())
        .ok_or("the fixture carries fog")?
        .threshold = Some(1_499.0);
    assert_ne!(finite, packet.content_word());
    Ok(())
}

#[test]
fn selection_prefers_the_audio_timeline_and_names_the_fallback() {
    let selector = PictureSelector::default();
    // 48,000 frames at 48 kHz is one second, which is tick 60 at 60 Hz.
    let (tick, basis) = selector.eligible(Some((48_000, 48_000)), 0);
    assert_eq!((tick.0, basis), (60, SelectionBasis::AudioTimeline));
    // Half a tick of audio still selects the tick that has elapsed.
    let (tick, _) = selector.eligible(Some((48_000 / 120, 48_000)), 0);
    assert_eq!(tick.0, 0);
    let (tick, basis) = selector.eligible(Some((48_000 * 2 - 1, 48_000)), 0);
    assert_eq!((tick.0, basis), (119, SelectionBasis::AudioTimeline));
    // No audio: the session's own active nanoseconds, and the report must
    // be able to see that it was the fallback.
    let (tick, basis) = selector.eligible(None, 1_000_000_000);
    assert_eq!((tick.0, basis), (60, SelectionBasis::WallClock));
    // A zero sample rate cannot silently divide; it is the same fallback.
    let (_, basis) = selector.eligible(Some((100, 0)), 0);
    assert_eq!(basis, SelectionBasis::WallClock);
}

#[test]
fn a_silent_timeline_says_so() {
    let timeline = SilentTimeline;
    assert_eq!(timeline.position_frames(), None);
    assert!(timeline.describe().contains("wall clock"));
    let clock = SampleClockTimeline::new(48_000, "test".to_owned());
    assert_eq!(clock.position_frames(), None);
    clock.publish(4800);
    assert_eq!(clock.position_frames(), Some(4800));
    clock.silence();
    assert_eq!(clock.position_frames(), None);
}

#[test]
fn frame_buffer_sets_are_exactly_three_and_stall_explicitly() {
    let sets = FrameBufferSets::new(FRAME_BUFFER_SETS);
    assert_eq!(sets.total(), 3);
    let held: Vec<_> = (0..3).filter_map(|_| sets.acquire()).collect();
    assert_eq!(held.len(), 3);
    assert!(sets.acquire().is_none(), "a fourth set is never allocated");
    assert_eq!(sets.stalls(), 1);
    for packet in held {
        sets.release(packet);
    }
    assert_eq!(sets.free_sets(), 3);
}

#[test]
fn the_packet_slot_keeps_the_newest_and_returns_the_rest() {
    let sets = Arc::new(FrameBufferSets::new(FRAME_BUFFER_SETS));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let mut first = sets.acquire().unwrap_or_default();
    first.tick = Tick(1);
    let mut second = sets.acquire().unwrap_or_default();
    second.tick = Tick(2);
    let now = Instant::now();
    assert!(slot.publish(first, now).is_none());
    assert!(slot.publish(second, now).is_none());
    assert_eq!(
        slot.dropped(),
        0,
        "publication preserves the due predecessor"
    );
    let taken = slot.take().unwrap_or_default();
    assert_eq!(taken.tick.0, 2);
    assert_eq!(
        slot.dropped(),
        1,
        "collection explicitly supersedes the older due tick"
    );
    assert!(slot.take().is_none());
    sets.release(taken);
    assert_eq!(sets.free_sets(), 3);
}

/// The transition is gated on the tick's own deadline, which is what lets the
/// picture worker prepare a tick early: the packet waits here until the
/// audio clock reaches it, so no frame shows a tick that is not yet due and
/// no frame waits on a preparation that has not started.
#[test]
fn a_packet_is_not_collected_before_its_tick_falls_due() {
    let sets = Arc::new(FrameBufferSets::new(FRAME_BUFFER_SETS));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let mut packet = sets.acquire().unwrap_or_default();
    packet.tick = Tick(9);
    assert!(
        slot.publish(packet, Instant::now() + Duration::from_secs(30))
            .is_none()
    );
    assert!(slot.take().is_none(), "not due for another thirty seconds");
    assert_eq!(slot.dropped(), 0);
    // The worker re-reads the clock and moves the deadline onto now.
    assert!(slot.refresh_due(0, |_| Instant::now()));
    let taken = slot.take().unwrap_or_default();
    assert_eq!(taken.tick.0, 9);
    assert!(slot.take().is_none());
    sets.release(taken);
    assert_eq!(sets.free_sets(), 3);
}

#[test]
fn two_pending_pictures_preserve_due_and_future_ownership() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let now = Instant::now();
    let later = now + Duration::from_millis(17);
    for (tick, due) in [(117, now), (118, later)] {
        let mut packet = sets.acquire().ok_or("missing initial set")?;
        packet.tick = Tick(tick);
        packet.epoch = 7;
        assert!(slot.publish(packet, due).is_none());
    }
    assert_eq!(sets.free_sets(), 1);
    let mut third = sets.acquire().ok_or("missing third set")?;
    third.tick = Tick(119);
    third.epoch = 7;
    let third = slot
        .publish(third, later)
        .ok_or("queue accepted a third pending packet")?;
    assert_eq!(third.tick, Tick(119));
    assert!(
        sets.acquire().is_none(),
        "two queued plus one owned exhaust three sets"
    );
    assert_eq!(
        slot.dropped(),
        0,
        "capacity returns ownership without superseding"
    );
    let due = slot
        .take_at(now)
        .ok_or("tick 117 was lost to future tick 118")?;
    assert_eq!(due.tick, Tick(117));
    assert!(slot.take_at(now).is_none(), "future picture remains gated");
    sets.release(third);
    sets.release(due);
    let future = slot
        .take_at(later)
        .ok_or("prepared successor was not retained")?;
    assert_eq!(future.tick, Tick(118));
    sets.release(future);
    assert_eq!(slot.dropped(), 0);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn ahead_owner_recycles_on_drop_and_restore_keeps_the_earliest_two() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let now = Instant::now();
    for tick in [11, 12] {
        let mut packet = sets.acquire().ok_or("missing queued set")?;
        packet.epoch = 7;
        packet.tick = Tick(tick);
        assert!(slot.publish(packet, now).is_none());
    }
    let mut packet = sets.acquire().ok_or("missing ahead set")?;
    packet.epoch = 7;
    packet.tick = Tick(10);
    let ahead = AheadPacket {
        packet: Some(packet),
        due_at: now,
        sets: Arc::clone(&sets),
    };
    slot.restore_ahead(ahead);
    let ticks = slot
        .inner
        .lock()
        .map_err(|_| "ahead slot fixture poisoned")?
        .packets
        .iter()
        .map(|(packet, _)| packet.tick.0)
        .collect::<Vec<_>>();
    assert_eq!(ticks, vec![10, 11]);
    assert_eq!(slot.dropped(), 1, "the furthest successor was retired");
    drop(slot);
    assert_eq!(sets.free_sets(), 3, "every lease returned after shutdown");

    let mut packet = sets.acquire().ok_or("missing drop-guard set")?;
    packet.tick = Tick(20);
    drop(AheadPacket {
        packet: Some(packet),
        due_at: now,
        sets: Arc::clone(&sets),
    });
    assert_eq!(sets.free_sets(), 3, "dropping the guard recycles its set");
    Ok(())
}

#[test]
fn ahead_owner_never_crosses_runtime_pools() -> Result<(), String> {
    let old_sets = Arc::new(FrameBufferSets::new(3));
    let new_sets = Arc::new(FrameBufferSets::new(3));
    let new_slot = PacketSlot::new(Arc::clone(&new_sets));
    assert!(new_slot.refresh_due(7, |_| Instant::now()));
    let mut packet = old_sets.acquire().ok_or("missing old-runtime lease")?;
    packet.epoch = 7;
    packet.tick = Tick(2);
    let ahead = AheadPacket {
        packet: Some(packet),
        due_at: Instant::now(),
        sets: Arc::clone(&old_sets),
    };
    assert_eq!(
        new_slot.ahead_readiness(&ahead),
        AheadReadiness::Discard,
        "a coincident epoch cannot make an old runtime's lease current"
    );
    new_slot.restore_ahead(ahead);
    assert_eq!(old_sets.free_sets(), 3, "the old pool recovered its lease");
    assert_eq!(new_sets.free_sets(), 3, "the new pool was not polluted");
    assert!(new_slot.take_at(Instant::now()).is_none());
    Ok(())
}

#[test]
fn queue_refresh_retires_old_epochs_and_never_admits_a_stale_producer() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let now = Instant::now();
    for tick in [117, 118] {
        let mut packet = sets.acquire().ok_or("missing epoch fixture set")?;
        packet.tick = Tick(tick);
        packet.epoch = 7;
        assert!(slot.publish(packet, now).is_none());
    }
    let mut in_flight = sets.acquire().ok_or("missing in-flight set")?;
    in_flight.epoch = 7;
    assert!(slot.refresh_due(8, |_| now));
    assert_eq!(slot.dropped(), 2);
    assert_eq!(sets.free_sets(), 2);
    let stale = slot
        .publish(in_flight, now)
        .ok_or("stale producer was admitted")?;
    slot.discard(stale);
    assert!(!slot.refresh_due(7, |_| now));
    assert!(slot.take_at(now).is_none());
    assert_eq!(slot.dropped(), 3);
    let mut current = sets.acquire().ok_or("missing current set")?;
    current.epoch = 8;
    current.tick = Tick(1);
    assert!(slot.publish(current, now).is_none());
    let current = slot
        .take_at(now)
        .ok_or("new epoch did not admit tick one")?;
    assert_eq!((current.epoch, current.tick), (8, Tick(1)));
    sets.release(current);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn exact_tick_deadlines_survive_backward_clock_basis_changes() -> Result<(), String> {
    let selector = PictureSelector::default();
    assert_eq!(
        selector.until_tick(Tick(4), Some((0, 48_000)), 0),
        Duration::from_nanos(66_666_667)
    );
    assert_eq!(
        selector.until_tick(Tick(1), Some((800, 48_000)), 0),
        Duration::ZERO
    );
    let sets = Arc::new(FrameBufferSets::new(3));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let now = Instant::now();
    for tick in [4, 5] {
        let mut packet = sets.acquire().ok_or("missing clock fixture set")?;
        packet.tick = Tick(tick);
        assert!(slot.publish(packet, now).is_none());
    }
    assert!(!slot.refresh_due(0, |tick| now
        + selector.until_tick(tick, Some((0, 48_000)), 0)));
    assert!(slot.take_at(now + Duration::from_millis(17)).is_none());
    let fourth = slot
        .take_at(now + Duration::from_nanos(66_666_667))
        .ok_or("tick four not due")?;
    assert_eq!(fourth.tick, Tick(4));
    sets.release(fourth);
    assert_eq!(slot.dropped(), 0);
    drop(slot);
    assert_eq!(
        sets.free_sets(),
        3,
        "shutdown returns the uncollected future set"
    );
    Ok(())
}

#[test]
fn collection_reads_the_current_clock_after_pause_and_defers_on_contention() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "collection fixture".to_owned());
    clock.publish(800);
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock.clone())));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 7,
        active_nanos: 1_000_000_000u128.div_ceil(60),
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        Arc::clone(&timeline),
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    for tick in [1, 2] {
        let mut packet = sets.acquire().ok_or("missing collection fixture set")?;
        packet.epoch = 7;
        packet.tick = Tick(tick);
        // Both predictions have expired. Actual eligibility must prevail.
        assert!(slot.publish(packet, Instant::now()).is_none());
    }
    assert_eq!(slot.newest_due_tick(), Some((7, Tick(1))));
    let first = slot.take().ok_or("due picture was not collected")?;
    assert_eq!(first.tick, Tick(1));
    sets.release(first);
    clock.silence();
    assert_eq!(slot.newest_due_tick(), None);
    assert!(
        slot.take().is_none(),
        "paused clock must not admit tick two on an expired prediction"
    );
    assert_eq!(slot.dropped(), 0);
    clock.publish(1_600);
    let held_clock = timeline.lock().map_err(|_| "clock fixture poisoned")?;
    assert_eq!(slot.newest_due_tick(), None);
    assert!(
        slot.take().is_none(),
        "clock contention must defer, not select from wall time"
    );
    drop(held_clock);
    assert_eq!(slot.newest_due_tick(), Some((7, Tick(2))));
    let second = slot.take().ok_or("resumed clock did not admit tick two")?;
    assert_eq!(second.tick, Tick(2));
    sets.release(second);
    let mut stale = sets.acquire().ok_or("missing stale fixture set")?;
    stale.epoch = 7;
    assert!(slot.publish(stale, Instant::now()).is_none());
    simulation
        .lock()
        .map_err(|_| "status fixture poisoned")?
        .epoch = 8;
    assert_eq!(slot.newest_due_tick(), None);
    assert!(
        slot.take().is_none(),
        "collection must reject old-epoch packets before worker refresh"
    );
    assert!(slot.refresh_due(8, |_| Instant::now()));
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn staged_successor_rechecks_pause_hold_and_epoch_before_promotion() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "ahead fixture".to_owned());
    clock.publish(800); // audio has reached tick 1
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock)));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 7,
        tick: Tick(2),
        active_nanos: 1_000_000_000u128.div_ceil(60),
        phase: PlaybackPhase::Playing,
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    let mut packet = sets.acquire().ok_or("missing ahead fixture set")?;
    packet.epoch = 7;
    packet.tick = Tick(2);
    assert!(slot.publish(packet, Instant::now()).is_none());
    let ahead = slot
        .take_next_for_stage(Some((7, Tick(1))))
        .ok_or("successor was not staged")?;
    assert_eq!(slot.ahead_readiness(&ahead), AheadReadiness::Waiting);
    simulation
        .lock()
        .map_err(|_| "ahead status fixture poisoned")?
        .phase = PlaybackPhase::Paused;
    assert_eq!(slot.ahead_readiness(&ahead), AheadReadiness::Restore);
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "ahead status fixture poisoned")?;
        status.phase = PlaybackPhase::Playing;
        status.capture_hold_pending = Some(Tick(2));
    }
    assert_eq!(
        slot.ahead_readiness(&ahead),
        AheadReadiness::Restore,
        "exact capture holds stay on ordinary synchronous collection"
    );
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "ahead status fixture poisoned")?;
        status.capture_hold_pending = None;
        status.epoch = 8;
    }
    assert_eq!(slot.ahead_readiness(&ahead), AheadReadiness::Discard);
    drop(ahead);
    assert_eq!(sets.free_sets(), 3, "stale staged lease was recycled");
    Ok(())
}

#[test]
fn transition_endpoint_preserves_the_fade_pictures_due_before_it() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "transition collection fixture".to_owned());
    clock.publish(800);
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock.clone())));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 7,
        tick: Tick(3),
        active_nanos: 3_000_000_000u128.div_ceil(60),
        transition_picture_pending: Some((
            Tick(3),
            crate::simulation_worker::TransitionPicture::OpaqueFade,
        )),
        ..Default::default()
    }));
    assert_eq!(
        held_picture_admission_tick(&simulation.lock().unwrap()),
        None
    );
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    for tick in [1, 2] {
        let mut packet = sets.acquire().ok_or("missing transition fixture set")?;
        packet.epoch = 7;
        packet.tick = Tick(tick);
        assert!(slot.publish(packet, Instant::now()).is_none());
    }
    for tick in 1..=3 {
        assert!(
            !slot.discard_due_unheld_picture(),
            "a pending movie must retain every due fade picture until its endpoint paints"
        );
        assert_eq!(slot.newest_due_tick(), Some((7, Tick(tick))));
        let packet = slot.take().ok_or("fade picture was skipped")?;
        assert_eq!(packet.tick, Tick(tick));
        sets.release(packet);
        if tick == 1 {
            let mut endpoint = sets.acquire().ok_or("missing endpoint fixture set")?;
            endpoint.epoch = 7;
            endpoint.tick = Tick(3);
            assert!(slot.publish(endpoint, Instant::now()).is_none());
        }
        assert!(
            slot.take().is_none(),
            "transition admitted a future picture"
        );
        clock.publish((tick + 1) * 800);
    }
    assert_eq!(slot.dropped(), 0);
    assert_eq!(sets.free_sets(), 3);
    simulation.lock().unwrap().transition_picture_pending = None;
    let mut hidden_event = sets.acquire().ok_or("missing movie-owned fixture set")?;
    hidden_event.epoch = 7;
    hidden_event.tick = Tick(4);
    assert!(slot.publish(hidden_event, Instant::now()).is_none());
    assert!(slot.discard_due_unheld_picture());
    assert_eq!(slot.dropped(), 1);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn ordered_field_packets_retain_fades_without_a_simulation_paint_hold() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "field transition fixture".to_owned());
    clock.publish(800);
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock.clone())));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 7,
        tick: Tick(10),
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        simulation,
        PictureSelector::default(),
    );
    for tick in 1..=2 {
        let mut packet = sets.acquire().ok_or("missing field packet")?;
        packet.epoch = 7;
        packet.tick = Tick(tick);
        packet.ordered_presentation = true;
        assert!(slot.publish(packet, Instant::now()).is_none());
    }
    let first = slot.take().ok_or("missing first field picture")?;
    assert_eq!(first.tick, Tick(1));
    sets.release(first);
    assert!(
        slot.take().is_none(),
        "field ordering must still respect audio time"
    );
    let mut third = sets.acquire().ok_or("missing third field packet")?;
    third.epoch = 7;
    third.tick = Tick(3);
    third.ordered_presentation = true;
    assert!(slot.publish(third, Instant::now()).is_none());
    clock.publish(8_000); // A delayed consumer must not supersede either fade.
    for tick in 2..=3 {
        assert_eq!(slot.newest_due_tick(), Some((7, Tick(tick))));
        let packet = slot.take().ok_or("field fade was superseded")?;
        assert_eq!(packet.tick, Tick(tick));
        sets.release(packet);
    }
    assert_eq!(slot.dropped(), 0);
    assert_eq!(sets.free_sets(), 3);
    assert!(
        !slot.native_fifo(),
        "host ordering must not enable native GS rendering"
    );
    Ok(())
}

#[test]
fn only_the_current_explicit_capture_hold_bypasses_audio_collection() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "capture collection fixture".to_owned());
    clock.publish(800); // audio has reached tick 1
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock)));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 7,
        tick: Tick(2),
        active_nanos: 2_000_000_000u128.div_ceil(60),
        capture_hold_pending: Some(Tick(2)),
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );

    let mut predecessor = sets.acquire().ok_or("missing predecessor packet")?;
    predecessor.epoch = 7;
    predecessor.tick = Tick(1);
    assert!(slot.publish(predecessor, Instant::now()).is_none());
    let mut held = sets.acquire().ok_or("missing held packet")?;
    held.epoch = 7;
    held.tick = Tick(2);
    assert!(slot.publish(held, Instant::now()).is_none());
    assert_eq!(slot.newest_due_tick(), Some((7, Tick(2))));
    let held = slot
        .take()
        .ok_or("the explicit current capture hold stayed behind audio")?;
    assert_eq!((held.epoch, held.tick), (7, Tick(2)));
    sets.release(held);
    assert_eq!(
        slot.dropped(),
        1,
        "the held tick supersedes its predecessor"
    );

    // Two older prepared packets can occupy the whole pending queue. The
    // exact target has no buffer until capture admission retires them.
    for tick in [3, 4] {
        let mut old = sets.acquire().ok_or("missing full-queue predecessor")?;
        old.epoch = 7;
        old.tick = Tick(tick);
        assert!(slot.publish(old, Instant::now()).is_none());
    }
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "capture status fixture poisoned")?;
        status.tick = Tick(5);
        status.capture_hold_pending = Some(Tick(5));
    }
    assert!(slot.refresh_for_held_picture(7, Tick(5)));
    assert_eq!(
        sets.free_sets(),
        3,
        "capture admission frees target capacity"
    );
    let mut target = sets.acquire().ok_or("missing exact target packet")?;
    target.epoch = 7;
    target.tick = Tick(5);
    assert!(slot.publish(target, Instant::now()).is_none());
    let target = slot
        .take()
        .ok_or("full-queue capture target was not admitted")?;
    assert_eq!(target.tick, Tick(5));
    sets.release(target);

    let mut future = sets.acquire().ok_or("missing future packet")?;
    future.epoch = 7;
    future.tick = Tick(6);
    assert!(slot.publish(future, Instant::now()).is_none());
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "capture status fixture poisoned")?;
        status.capture_hold_pending = None;
    }
    assert!(
        slot.take().is_none(),
        "a released hold admitted a future tick"
    );
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "capture status fixture poisoned")?;
        status.capture_hold_pending = Some(Tick(6));
        status.tick = Tick(5);
    }
    assert!(
        slot.take().is_none(),
        "a hold that was not on the current tick bypassed audio"
    );
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "capture status fixture poisoned")?;
        status.tick = Tick(6);
        status.epoch = 8;
    }
    assert!(
        slot.take().is_none(),
        "a current hold admitted a packet from a retired epoch"
    );
    assert!(slot.refresh_due(8, |_| Instant::now()));
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn native_packet_fifo_drains_predecessors_through_capture_and_retained_draw() -> Result<(), String>
{
    let sets = Arc::new(FrameBufferSets::new(3));
    let slot = PacketSlot::new(Arc::clone(&sets));
    let mut visual = lycoris_engine::world::global_visual::GlobalVisualState::default();
    visual
        .install_virtual_gs(lycoris_engine::world::global_visual::ORDINARY_USA_VIRTUAL_GS)
        .map_err(|error| error.to_string())?;
    for tick in [1, 2] {
        let mut packet = sets.acquire().ok_or("native packet set missing")?;
        packet.epoch = 7;
        packet.tick = Tick(tick);
        packet.global_visual = visual.clone();
        assert!(slot.publish(packet, Instant::now()).is_none());
    }
    assert!(slot.native_fifo());
    assert!(
        !slot.refresh_for_held_picture(7, Tick(3)),
        "full FIFO must await predecessor consumption"
    );
    assert!(
        !slot.discard_due_unheld_picture(),
        "a movie cannot erase an ordinary retained S dependency"
    );
    let first = slot
        .take_matching(CollectionEligibility::Exact {
            epoch: 7,
            tick: Tick(3),
        })
        .ok_or("first retained predecessor missing")?;
    assert_eq!(first.tick, Tick(1));
    let retained = RetainedPicture::new(first, Arc::clone(&sets));
    let mut target = sets.acquire().ok_or("third native packet set missing")?;
    target.epoch = 7;
    target.tick = Tick(3);
    target.global_visual = visual;
    assert!(slot.publish(target, Instant::now()).is_none());
    assert!(
        sets.acquire().is_none(),
        "the previous prepared list owns its buffer until Draw/retirement"
    );
    for tick in [2, 3] {
        let packet = slot
            .take_matching(CollectionEligibility::Exact {
                epoch: 7,
                tick: Tick(3),
            })
            .ok_or("held dependency missing")?;
        assert_eq!(packet.tick, Tick(tick));
        sets.release(packet);
    }
    assert_eq!(slot.dropped(), 0);
    drop(retained);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn only_a_first_picture_from_the_current_successful_seek_bypasses_audio() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "seek picture fixture".to_owned());
    clock.publish(800); // audio has reached tick 1
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock)));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 8,
        tick: Tick(2),
        active_nanos: 2_000_000_000u128.div_ceil(60),
        first_picture_pending: Some(Tick(2)),
        seek_reports: vec![crate::simulation_worker::SeekOutcome {
            epoch: 7,
            target: 2,
            from_checkpoint: 0,
            replayed: 2,
            digest: "old target".to_owned(),
            cancelled: false,
        }],
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    let mut target = sets.acquire().ok_or("missing seek target packet")?;
    target.epoch = 8;
    target.tick = Tick(2);
    assert!(slot.publish(target, Instant::now()).is_none());
    assert!(
        slot.take().is_none(),
        "an earlier seek record authorized a new epoch's first picture"
    );
    simulation
        .lock()
        .map_err(|_| "seek picture status fixture poisoned")?
        .seek_reports
        .push(crate::simulation_worker::SeekOutcome {
            epoch: 8,
            target: 2,
            from_checkpoint: 0,
            replayed: 2,
            digest: "current target".to_owned(),
            cancelled: false,
        });
    let target = slot
        .take()
        .ok_or("the current seek's first picture stayed behind paused audio")?;
    assert_eq!((target.epoch, target.tick), (8, Tick(2)));
    sets.release(target);
    Ok(())
}

#[test]
fn a_reset_packet_keeps_its_capacity() {
    let mut packet = FramePacket::default();
    packet.accuracy_preview = true;
    packet.diagnostics.push("one".to_owned());
    packet.overlay.open_windows.push(7);
    packet.dissolve = Some(lycoris_engine::fade::DissolveFrame {
        id: 1,
        color: 0x80808080,
        capture_pending: true,
    });
    let capacity = packet.diagnostics.capacity();
    packet.reset();
    assert!(
        !packet.accuracy_preview,
        "a reused packet inherited Preview admission"
    );
    assert!(packet.diagnostics.is_empty());
    assert!(packet.overlay.open_windows.is_empty());
    assert!(packet.dissolve.is_none());
    assert_eq!(packet.diagnostics.capacity(), capacity);
}

#[test]
fn a_windowed_play_waits_for_the_player() {
    assert_eq!(window_auto_confirm(true), None);
    assert_eq!(
        window_auto_confirm(false),
        Some(HEADLESS_WINDOW_AUTO_CONFIRM_RUNS)
    );
}

#[test]
fn an_event_address_is_parsed_or_named() {
    assert_eq!(PlayRequest::parse_event("757/2"), Ok((757, 2)));
    assert!(PlayRequest::parse_event("757").is_err());
    assert!(PlayRequest::parse_event("757/x").is_err());
}

#[test]
fn the_playback_clock_input_uses_the_console_counter_units() {
    let console_501 = world_clock_ticks(1, 7, 0);
    assert_eq!(console_501, 6_696_000);
    assert_eq!(
        lycoris_engine::commands::flow::clock_index(console_501),
        7 * 60 * 60,
        "opcode 0x0d selector 3 reads seconds within the day"
    );
    assert_eq!(DEFAULT_WORLD_CLOCK_TICKS, world_clock_ticks(0, 13, 0));
}

#[test]
fn both_playback_aspects_reach_the_engine_policy() {
    let mut request = PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        // The dual-voice lane is off in these fixtures (owner's enhancement, off by default).
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
        game_path: std::path::PathBuf::from("."),
        file: 501,
        script: 1,
        mode: 1,
        seed: 0,
        fast_seed: Some(0),
        current_character: DEFAULT_CURRENT_CHARACTER,
        widescreen: false,
        world_clock_start_ticks: 6_696_000,
        ticks: Some(1),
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
        debug_block: false,
        player_attached: false,
        window_auto_confirm: None,
        message_auto_advance: false,
        preload_trigger_map: true,
        starting_map: None,
    };
    assert_eq!(
        playback_policy(&request, 0).accuracy,
        lycoris_engine::accuracy::AccuracyPolicy::Strict
    );
    request.accuracy_preview = true;
    assert_eq!(
        playback_policy(&request, 0).accuracy,
        lycoris_engine::accuracy::AccuracyPolicy::Preview
    );
    request.accuracy_preview = false;
    assert!(!playback_policy(&request, 0).widescreen);
    request.widescreen = true;
    let wide = playback_policy(&request, 0);
    assert!(wide.widescreen);
    assert_eq!(wide.current_character, DEFAULT_CURRENT_CHARACTER);
    assert_eq!(wide.world_clock_start_ticks, Some(6_696_000));
}

#[test]
fn ordinary_play_derives_the_fast_seed_from_the_startup_random_draw() {
    let mut expected = EngineRandom::from_seed(37);
    let first = expected.draw();
    let second = expected.draw();

    let (mut ordinary, fast) = startup_random(37, None);
    assert_eq!(fast, first);
    assert_eq!(ordinary.draw(), second);

    let (mut overridden, fast) = startup_random(37, Some(0x1234_5678));
    assert_eq!(fast, 0x1234_5678);
    assert_eq!(overridden.draw(), second);
}

#[test]
fn phase_labels_state_the_buffering_reason() {
    let phase = PlaybackPhase::Buffering {
        reason: "character 1061 package not loaded".to_owned(),
    };
    assert!(phase.label().contains("character 1061"));
    assert!(phase.is_active());
    assert!(!PlaybackPhase::Paused.is_active());
}

// -----------------------------------------------------------------------
// The eligibility rule under a staircase device position
// -----------------------------------------------------------------------

/// Synthetic 48 kHz endpoint with 480-frame (10 ms) callbacks.
const CALLBACK_FRAMES: u64 = 480;
const TICK_FRAMES: u64 = 800;

/// The device's own report at `elapsed`: the staircase, floored onto the
/// callback grid, exactly as `rendered_frames` moves.
fn staircase(elapsed: Duration) -> u64 {
    let frames = (elapsed.as_nanos() * 48_000 / 1_000_000_000) as u64;
    frames / CALLBACK_FRAMES * CALLBACK_FRAMES
}

/// The measured defect, stated as a test so it cannot come back silently:
/// selecting straight off the device's staircase makes the eligible tick
/// advance twice on some vsyncs and not at all on others.
#[test]
fn the_raw_device_staircase_does_not_advance_one_tick_per_vsync() {
    let selector = PictureSelector::default();
    let mut advances = Vec::new();
    let mut previous = 0u64;
    for frame in 0..120u64 {
        // A 60 Hz vsync grid, in nanoseconds, without accumulating error.
        let at = Duration::from_nanos(frame * 1_000_000_000 / 60);
        let (tick, basis) = selector.eligible(Some((staircase(at), 48_000)), 0);
        assert_eq!(basis, SelectionBasis::AudioTimeline);
        advances.push(tick.0 - previous);
        previous = tick.0;
    }
    let stalled = advances.iter().filter(|step| **step == 0).count();
    let doubled = advances.iter().filter(|step| **step >= 2).count();
    assert!(
        stalled > 20 && doubled > 20,
        "a 10 ms tread under a 16.7 ms grid must stall and double, got {stalled} stalls and \
         {doubled} doubles"
    );
}

/// The fix: the same staircase through [`DevicePositionFilter`] advances
/// the eligible tick exactly once per vsync. This is the whole cadence
/// gate — a frame that finds no new tick is a redraw, and a frame that
/// finds two due pictures supersedes the older one at collection.
#[test]
fn the_filtered_position_advances_exactly_one_tick_per_vsync() {
    let selector = PictureSelector::default();
    let filter = DevicePositionFilter::default();
    let origin = Instant::now();
    let mut previous: Option<u64> = None;
    for frame in 0..600u64 {
        let at = Duration::from_nanos(frame * 1_000_000_000 / 60);
        let now = origin + at;
        let position = filter.position(staircase(at), CALLBACK_FRAMES, 48_000, now);
        let (tick, _) = selector.eligible(Some((position, 48_000)), 0);
        if let Some(previous) = previous {
            assert_eq!(
                tick.0,
                previous + 1,
                "frame {frame} advanced {} ticks, not one",
                tick.0 - previous
            );
        }
        previous = Some(tick.0);
    }
}

/// The bracket is the device's, so the filter can never claim more than the
/// endpoint has reported plus the one callback it has not reported yet —
/// the same bound `AudioClockReading::uncertainty_frames` publishes.
#[test]
fn the_filter_stays_inside_the_device_bracket_and_never_steps_back() {
    let filter = DevicePositionFilter::default();
    let origin = Instant::now();
    let mut last = 0u64;
    // A device that has stopped calling back: the position must hold, not
    // run away, however long this side keeps asking.
    for millis in 0..200u64 {
        let now = origin + Duration::from_millis(millis);
        let position = filter.position(9_600, CALLBACK_FRAMES, 48_000, now);
        assert!((9_600..=9_600 + CALLBACK_FRAMES).contains(&position));
        assert!(position >= last);
        last = position;
    }
    // And a device that jumps forward is followed, not averaged.
    let jumped = filter.position(
        48_000,
        CALLBACK_FRAMES,
        48_000,
        origin + Duration::from_millis(200),
    );
    assert_eq!(jumped, 48_000);
}

/// A tread of zero is a sink that reports no callback period. The filter
/// then answers the device verbatim, which is what this pipeline did before
/// it existed.
#[test]
fn a_zero_tread_answers_the_device_verbatim() {
    let filter = DevicePositionFilter::default();
    let origin = Instant::now();
    assert_eq!(filter.position(800, 0, 48_000, origin), 800);
    assert_eq!(
        filter.position(800, 0, 48_000, origin + Duration::from_millis(10)),
        800
    );
}

/// `until_next_tick` is what the picture worker sleeps for. It must be the
/// time to the next boundary on whichever clock decided the eligible tick,
/// and never longer than one tick.
#[test]
fn the_wait_is_the_time_to_the_next_tick_boundary() {
    let selector = PictureSelector::default();
    let tick = Duration::from_nanos(1_000_000_000 / 60);
    // Audio basis: exactly on a boundary, a whole tick remains.
    assert_eq!(
        selector.until_next_tick(Some((TICK_FRAMES * 7, 48_000)), 0),
        tick
    );
    // Half a tick in, half remains.
    assert_eq!(
        selector.until_next_tick(Some((TICK_FRAMES * 7 + 400, 48_000)), 0),
        Duration::from_nanos(1_000_000_000 / 120)
    );
    // One frame short of the boundary: one frame of time.
    assert_eq!(
        selector.until_next_tick(Some((TICK_FRAMES * 8 - 1, 48_000)), 0),
        Duration::from_nanos(1_000_000_000 / 48_000)
    );
    // No audio: the same arithmetic on the session's active nanoseconds.
    // The division truncates, so the answer is at most one nanosecond
    // short — early, never late, which is the only safe direction for a
    // wait that must not overshoot the boundary it is aimed at.
    assert_eq!(selector.until_next_tick(None, 0), tick);
    assert_eq!(
        selector.until_next_tick(None, 1_000_000_000 / 120),
        Duration::from_nanos(1_000_000_000 / 120)
    );
    // Never more than one tick, on either basis.
    for frames in [0u64, 1, 799, 800, 801, 48_000, 123_457] {
        assert!(selector.until_next_tick(Some((frames, 48_000)), 0) <= tick);
    }
}

/// A device that reports no rate cannot master selection, and the wait must
/// still be bounded rather than zero (a spin) or unbounded (a stall).
#[test]
fn a_rateless_timeline_falls_back_to_the_wall_clock() {
    let selector = PictureSelector::default();
    let (tick, basis) = selector.eligible(Some((48_000, 0)), 2_000_000_000);
    assert_eq!((tick.0, basis), (120, SelectionBasis::WallClock));
    assert!(
        selector.until_next_tick(Some((48_000, 0)), 2_000_000_000)
            <= Duration::from_nanos(1_000_000_000 / 60)
    );
}

#[path = "tests/item_pop.rs"]
mod item_pop;

#[test]
fn startup_first_picture_receipt_admits_its_exact_tick_without_advancing_audio()
-> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "held startup audio fixture".to_owned());
    clock.publish(0); // Real held PCM has a constant logical picture position.
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock.clone())));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 17,
        tick: Tick(1),
        first_picture_pending: Some(Tick(1)),
        first_picture_admission: Some((17, Tick(1))),
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    let mut first = sets.acquire().ok_or("missing startup picture set")?;
    first.epoch = 17;
    first.tick = Tick(1);
    assert!(
        slot.publish(first, Instant::now() + Duration::from_secs(60))
            .is_none()
    );
    assert_eq!(slot.newest_due_tick(), Some((17, Tick(1))));
    let first = slot
        .take()
        .ok_or("the live first picture stayed behind held audio")?;
    assert_eq!((first.epoch, first.tick), (17, Tick(1)));
    sets.release(first);
    assert_eq!(clock.position_frames(), Some(0));

    // Once acknowledged, an ordinary next picture still needs real audio time.
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "startup status fixture poisoned")?;
        status.first_picture_pending = None;
        status.first_picture_admission = None;
        status.tick = Tick(2);
    }
    let mut next = sets.acquire().ok_or("missing ordinary picture set")?;
    next.epoch = 17;
    next.tick = Tick(2);
    assert!(slot.publish(next, Instant::now()).is_none());
    assert!(slot.newest_due_tick().is_none());
    assert!(slot.take().is_none());
    clock.publish(1600);
    let next = slot
        .take()
        .ok_or("ordinary picture missing after its real audio credit")?;
    assert_eq!(next.tick, Tick(2));
    sets.release(next);

    // A transition is a separate wait and must preserve its intervening fades.
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "startup status fixture poisoned")?;
        status.tick = Tick(3);
        status.transition_picture_pending =
            Some((Tick(3), crate::simulation_worker::TransitionPicture::FadeIn));
        status.first_picture_admission = Some((17, Tick(1))); // Retired receipt is harmless.
    }
    let mut transition = sets.acquire().ok_or("missing transition picture set")?;
    transition.epoch = 17;
    transition.tick = Tick(3);
    assert!(slot.publish(transition, Instant::now()).is_none());
    assert!(slot.take().is_none());
    clock.publish(2400);
    let transition = slot
        .take()
        .ok_or("transition missing at its real audio boundary")?;
    assert_eq!(transition.tick, Tick(3));
    sets.release(transition);
    assert_eq!(slot.dropped(), 0);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}

#[test]
fn stale_first_picture_receipts_do_not_authorize_a_matching_numeric_tick() -> Result<(), String> {
    let sets = Arc::new(FrameBufferSets::new(3));
    let clock = SampleClockTimeline::new(48_000, "stale startup receipt fixture".to_owned());
    clock.publish(0);
    let timeline: SharedTimeline = Arc::new(Mutex::new(Box::new(clock)));
    let simulation = Arc::new(Mutex::new(crate::simulation_worker::SimulationStatus {
        epoch: 8,
        tick: Tick(1),
        first_picture_pending: Some(Tick(1)),
        ..Default::default()
    }));
    let slot = PacketSlot::with_clock(
        Arc::clone(&sets),
        timeline,
        Arc::clone(&simulation),
        PictureSelector::default(),
    );
    let mut first = sets.acquire().ok_or("missing stale-receipt picture set")?;
    first.epoch = 8;
    first.tick = Tick(1);
    assert!(slot.publish(first, Instant::now()).is_none());

    for receipt in [
        None,
        Some((7, Tick(1))),
        Some((8, Tick(0))),
        Some((8, Tick(2))),
    ] {
        simulation
            .lock()
            .map_err(|_| "receipt status fixture poisoned")?
            .first_picture_admission = receipt;
        assert!(slot.newest_due_tick().is_none());
        assert!(
            slot.take().is_none(),
            "stale receipt {receipt:?} admitted the packet"
        );
    }
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "receipt status fixture poisoned")?;
        status.first_picture_admission = Some((8, Tick(1)));
        status.tick = Tick(2);
    }
    assert!(
        slot.take().is_none(),
        "the simulation already left the held tick"
    );
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "receipt status fixture poisoned")?;
        status.tick = Tick(1);
        status.epoch = 9;
    }
    assert!(slot.take().is_none(), "a new epoch reused the old receipt");
    {
        let mut status = simulation
            .lock()
            .map_err(|_| "receipt status fixture poisoned")?;
        status.epoch = 8;
        status.first_picture_pending = None;
    }
    assert!(
        slot.take().is_none(),
        "a retired pending hold reused its receipt"
    );
    simulation
        .lock()
        .map_err(|_| "receipt status fixture poisoned")?
        .first_picture_pending = Some(Tick(1));
    let first = slot
        .take()
        .ok_or("current exact worker receipt was not admitted")?;
    assert_eq!((first.epoch, first.tick), (8, Tick(1)));
    sets.release(first);
    assert_eq!(slot.dropped(), 0);
    assert_eq!(sets.free_sets(), 3);
    Ok(())
}
