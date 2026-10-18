use super::research_state::{observation, open_source_state, replay_source_step};
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
};

#[test]
#[ignore = "requires source state and game data"]
fn source_field_actor_diagnostics() -> io::Result<()> {
    let required = |key: &str| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other(format!("{key} required")))
    };
    let source = required("LYCORIS_GAME_PATH")?;
    let state = required("LYCORIS_RESEARCH_STATE")?;
    let output = required("LYCORIS_RESEARCH_OUT")?;
    let trace_from = std::env::var("LYCORIS_RESEARCH_FROM")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    fs::create_dir_all(&output)?;
    let mut observations = io::BufWriter::new(fs::File::create(output.join("field-actors.jsonl"))?);
    let mut commands = io::BufWriter::new(fs::File::create(output.join("commands.txt"))?);
    let (mut session, _, target) = open_source_state(&state, &source)?;
    let mut trace_len = 0;
    for _ in 0..target {
        replay_source_step(&mut session, target)?;
        let trace = session.interpreter().trace();
        if session.tick().0 >= trace_from {
            let mut row = observation(&session);
            row["actors"] = serde_json::json!(session.world().actors.iter().map(|a| serde_json::json!({
                "number": a.number, "variant": a.packed, "position": a.placement.position.as_array(),
                "posture": format!("{:?}", a.placement.posture), "rotate": format!("{:?}", a.rotate), "floor": format!("{:?}", a.floor),
                "walk": format!("{:?}", a.camera_walk), "attributes": format!("{:?}", a.attributes),
                "movement": format!("{:?}", a.movement), "motion": format!("{:?}", a.anim.running()),
                "field_motion": format!("{:?}", a.animation.field_lasting),
                "parameters": a.script_parameters, "action": a.action,
                "attached": a.data_attached, "hold": a.event_leave_hold, "collision_present": a.collision_present,
                "root": format!("{:?}", a.animation.root_delta),
            })).collect::<Vec<_>>());
            row["script_vectors"] = serde_json::json!(session.interpreter().slots().iter().filter(|slot| slot.live()).map(|slot| serde_json::json!({"slot": slot.index, "float": slot.float_slot.map(f32::from_bits), "angle": slot.angle_slot.map(f32::from_bits)})).collect::<Vec<_>>());
            serde_json::to_writer(&mut observations, &row).map_err(io::Error::other)?;
            writeln!(observations)?;
            for row in trace.iter().skip(trace_len) {
                writeln!(commands, "{row:?}")?;
            }
        }
        trace_len = trace.len();
    }
    eprintln!("FIELD_STATE final={}", observation(&session));
    Ok(())
}

#[test]
#[ignore = "requires game source and field map, position and actor selectors"]
fn source_field_enemy_home_positions() -> io::Result<()> {
    use crate::playback::{PlayRequest, start_session};
    use lycoris_engine::{
        game_state::{ReturnLocation, SeedSource},
        pad::Ps2PadState,
    };
    use std::collections::BTreeMap;

    let source = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_PATH")
            .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?,
    );
    let output = PathBuf::from(
        std::env::var_os("LYCORIS_RESEARCH_OUT")
            .ok_or_else(|| io::Error::other("LYCORIS_RESEARCH_OUT required"))?,
    );
    let map = std::env::var("LYCORIS_RESEARCH_MAP")
        .map_err(io::Error::other)?
        .parse::<u32>()
        .map_err(io::Error::other)?;
    let position: [f32; 4] = serde_json::from_str(
        &std::env::var("LYCORIS_RESEARCH_POSITION").map_err(io::Error::other)?,
    )
    .map_err(io::Error::other)?;
    let selected = std::env::var("LYCORIS_RESEARCH_ACTORS")
        .map_err(io::Error::other)?
        .split(',')
        .map(|number| number.parse::<u16>().map_err(io::Error::other))
        .collect::<io::Result<Vec<_>>>()?;
    let mut startup_random = None;
    let mut seed = if let Some(state) = std::env::var_os("LYCORIS_RESEARCH_STATE") {
        let (mut bootstrap, _, target) = open_source_state(&PathBuf::from(state), &source)?;
        let prefix = std::env::var("LYCORIS_RESEARCH_FROM")
            .map_err(io::Error::other)?
            .parse::<u64>()
            .map_err(io::Error::other)?;
        assert!(
            prefix < target,
            "fresh entry must stop before the historical state target"
        );
        for _ in 0..prefix {
            replay_source_step(&mut bootstrap, target)?;
        }
        eprintln!(
            "FIELD_HOME bootstrap_tick={} previous_map={:?}",
            bootstrap.tick().0,
            bootstrap.world().map.displayed
        );
        startup_random = Some(bootstrap.interpreter().random.clone());
        let runtime = bootstrap
            .session_seed()
            .ok_or_else(|| io::Error::other("source replay produced no persistent seed"))?;
        let (assets, _, _) = lycoris_session_assets::SourceAssets::open(&source)?;
        let (mut seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
        assert!(report.finished);
        let ready = seed.ready_mut().unwrap();
        ready.state = runtime.state.clone();
        ready.entry = runtime.entry;
        seed
    } else {
        let (assets, _, _) = lycoris_session_assets::SourceAssets::open(&source)?;
        let (seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
        assert!(report.finished);
        seed
    };
    let ready = seed.ready_mut().unwrap();
    let location = ReturnLocation {
        map,
        position: [position[0] as i32, position[1] as i32, position[2] as i32],
    };
    ready.entry.active_map = Some(map);
    ready.entry.return_location = Some(location);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.entry.hero_posture = [0.0_f32; 4].map(f32::to_bits);
    ready.state.config.set_return_location(location);
    ready.state.config.set_hero_position(position);
    ready.state.config.set_hero_posture([0.0; 4]);
    ready.state.config.set_startup_script(0, 0);
    let clock = ready.state.config.world_clock().counters[0];
    let request = PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: true,
        game_path: source,
        file: map,
        script: 0,
        mode: 3,
        seed: 17,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: false,
        world_clock_start_ticks: clock,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(map),
        session_seed: Some(seed),
        field_entry: Some(SeedSource::DebugR2),
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: Some(-1),
        message_auto_advance: false,
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
    };
    let (mut session, _) = start_session(&request, || false)?;
    if let Some(random) = startup_random {
        let (mut assets, _, _) = lycoris_session_assets::SourceAssets::open(&request.game_path)?;
        assets.prepare_map_for_script(map, &mut || false)?;
        let options = lycoris_engine::session::SessionOptions {
            flags: session.interpreter().flags.clone(),
            random,
            policy: session.world().policy.clone(),
            history: Default::default(),
            checkpoints: Default::default(),
            rate: Default::default(),
            event_values: Vec::new(),
            playtime: request.normal_playtime,
        };
        session = lycoris_engine::session::PlaybackSession::start_field(
            session.prepared().clone(),
            Box::new(assets),
            options,
            request.session_seed.as_ref().unwrap(),
        )?;
    }
    fs::create_dir_all(&output)?;
    let mut file = io::BufWriter::new(fs::File::create(output.join("fresh-field.jsonl"))?);
    let mut homes = BTreeMap::new();
    for _ in 0..600 {
        let mut pad = Ps2PadState::default();
        pad.sample(true, 0, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        if let Some(frame) = session
            .world()
            .dissolve_frame
            .filter(|frame| frame.capture_pending)
        {
            session.set_dissolve_capture_ready(frame.id);
        }
        session.run()?;
        let mut row = observation(&session);
        row["script_vectors"] = serde_json::json!(session.interpreter().slots().iter().filter(|slot| slot.live()).map(|slot| serde_json::json!({"slot": slot.index, "float": slot.float_slot.map(f32::from_bits), "angle": slot.angle_slot.map(f32::from_bits)})).collect::<Vec<_>>());
        serde_json::to_writer(&mut file, &row).map_err(io::Error::other)?;
        writeln!(file)?;
        for slot in session.interpreter().slots().iter().filter(|slot| {
            slot.live()
                && slot.mode() == 2
                && slot.script_number == 1
                && selected.contains(&slot.defaults.character)
        }) {
            let key = (slot.defaults.character, slot.defaults.variant);
            let home = slot.float_slot.map(f32::from_bits);
            if home[3] != 1.0 {
                continue;
            }
            if let Some(previous) = homes.get(&key) {
                assert_eq!(
                    *previous, slot.float_slot,
                    "saved home changed while the same action remained active"
                );
            } else {
                let actor = session
                    .world()
                    .actors
                    .find(u32::from(key.0), u32::from(key.1))
                    .and_then(|id| session.world().actors.get(id))
                    .unwrap();
                let current = actor.placement.position.as_array();
                let distance = ((current[0] - home[0]).powi(2)
                    + (current[1] - home[1]).powi(2)
                    + (current[2] - home[2]).powi(2))
                .sqrt();
                assert!(
                    distance < 50.0,
                    "action saved an unrelated home: {home:?}, actor {current:?}"
                );
                assert!(
                    home[..3].iter().any(|lane| lane.abs() > 1.0),
                    "source fixture must exercise a nonzero home"
                );
                homes.insert(key, slot.float_slot);
                eprintln!("FIELD_HOME map={map} actor={key:?} home={home:?} initial={current:?}");
            }
        }
    }
    for number in selected {
        assert!(
            homes.keys().any(|(character, _)| *character == number),
            "selected actor {number} never captured its source home"
        );
    }
    assert_eq!(session.world().map.displayed, Some(map));
    eprintln!("FIELD_HOME final={}", observation(&session));
    Ok(())
}
