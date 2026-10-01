//! Explicit diagnostics for source states produced by an earlier executable.
//! This test-only reader preserves the original input and reports digest drift.
use super::*;
use crate::playback::start_session;
use lycoris_engine::session::PlaybackSession;

pub(crate) fn open_source_state(
    path: &Path,
    source: &Path,
) -> io::Result<(PlaybackSession, PlayRequest, u64)> {
    let bytes = fs::read(path)?;
    let compressed = bytes
        .get(HEADER_BYTES..)
        .ok_or_else(|| invalid("source state header truncated"))?;
    let mut json = Vec::new();
    GzDecoder::new(compressed)
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut json)?;
    if json.len() as u64 > MAX_JSON_BYTES {
        return Err(invalid("source state payload exceeds bound"));
    }
    let mut state: LycoState = serde_json::from_slice(&json).map_err(io::Error::other)?;
    eprintln!(
        "SOURCE_STATE original_build={} original_transcript={} original_digest={}",
        state.application_build, state.transcript.version, state.saved_digest
    );
    state.application_build = executable_identity()?;
    state.transcript.version = REPLAY_TRANSCRIPT_VERSION;
    let (mut request, _) = state.restore_request(Some(source))?;
    if let Some(path) = std::env::var_os("LYCORIS_RESEARCH_VOICE_SOURCE") {
        request.primary_voice_source = Some(PathBuf::from(path));
    }
    request.accuracy_preview = true;
    let (mut session, _) = start_session(&request, || false)?;
    session.install_replay_transcript(state.transcript()?)?;
    Ok((session, request, state.saved_tick))
}

pub(crate) fn replay_source_step(session: &mut PlaybackSession, target: u64) -> io::Result<()> {
    match session.replay_transcript_step() {
        Ok(_) => Ok(()),
        Err(error)
            if session.tick().0 == target
                && error
                    .to_string()
                    .starts_with("replay transcript digest mismatch") =>
        {
            eprintln!("SOURCE_STATE expected historical digest drift: {error}");
            Ok(())
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn observation(session: &PlaybackSession) -> Value {
    let world = session.world();
    serde_json::json!({
        "tick": session.tick().0,
        "map": world.map.displayed,
        "map_slots": world.map.slots.slots().iter().map(|slot| serde_json::json!({
            "map": slot.map, "status": slot.status, "flags": slot.flags,
            "resource": format!("{:?}", slot.resource),
        })).collect::<Vec<_>>(),
        "map_transition": format!("{:?}", world.map.transition),
        "time_transition": format!("{:?}", world.map.time_transition),
        "field_transition": format!("{:?}", world.field_transition),
        "flags": ([0, 99, 220, 562].map(|flag| (flag, session.interpreter().flags.get(flag)))),
        "scripts": session.interpreter().slots().iter().filter(|slot| slot.live()).map(|slot| {
            serde_json::json!({
                "slot": slot.index, "mode": slot.mode(), "script": slot.script_number,
                "cursor": slot.cursor.0, "status": slot.defaults.status,
                "character": slot.defaults.character, "locals": slot.values.local,
                "triggers": format!("{:?}", slot.triggers),
            })
        }).collect::<Vec<_>>(),
        "actors": world.actors.iter().map(|actor| serde_json::json!({
            "number": actor.number, "variant": actor.packed,
            "position": actor.placement.position.as_array(),
            "motion": actor.anim.running().map(|run| run.index),
            "posture": format!("{:?}", actor.placement.posture),
            "floor": format!("{:?}", actor.floor),
            "airborne": actor.ground_airborne_mask,
            "clone_of": format!("{:?}", actor.clone_of),
            "render": format!("{:?}", actor.render),
            "attributes": format!("{:?}", actor.attributes),
            "node_visibility": (0..actor.animation.applied.len()).filter_map(|node| {
                let value = actor.animation.applied.object_fields(node)?.visibility_200?;
                (value < 0.5).then(|| (node, actor.animation.applied.raw_name(node), value))
            }).collect::<Vec<_>>(),
            "movement": format!("{:?}", actor.movement),
        })).collect::<Vec<_>>(),
        "obi": format!("{:?}", world.messages.obi),
        "movie": format!("{:?}", world.movie.state()),
        "camp": format!("{:?}", world.game_mode.menu.status_personal),
        "windows": world.messages.windows.open_ids(),
        "window_input": world.messages.windows.accepting_input(),
        "fade": (0..3).map(|slot| world.fade.get(slot).map(|fade| {
            serde_json::json!({"working": fade.working(), "target": fade.target_color()})
        })).collect::<Vec<_>>(),
        "events": format!("{:?}", world.events()),
    })
}

#[test]
#[ignore = "requires LYCORIS_RESEARCH_STATE, LYCORIS_RESEARCH_OUT and game source"]
fn real_source_state_diagnostics() -> io::Result<()> {
    let required_path = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| invalid(format!("{name} required")))
    };
    let source = required_path("LYCORIS_GAME_PATH")?;
    let input = required_path("LYCORIS_RESEARCH_STATE")?;
    let output = required_path("LYCORIS_RESEARCH_OUT")?;
    let extra = std::env::var("LYCORIS_RESEARCH_EXTRA")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let trace_from = std::env::var("LYCORIS_RESEARCH_FROM")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    fs::create_dir_all(&output)?;
    let mut observations =
        std::io::BufWriter::new(File::create(output.join("observations.jsonl"))?);
    let mut commands = std::io::BufWriter::new(File::create(output.join("commands.txt"))?);
    let (mut session, request, target) = open_source_state(&input, &source)?;
    if let Some(seed) = &session.world().session_seed {
        let build = session.world().build;
        let directory = output
            .join("saves")
            .join(if build == lycoris_core::GameBuild::Usa {
                "eng"
            } else {
                "jpn"
            });
        lycoris_engine::normal_save::SaveStore::new(directory).save(
            1,
            build,
            &seed.state,
            22,
            lycoris_engine::normal_save::SaveDecision::ConfirmOverwrite,
        )?;
    }
    let until = std::env::var("LYCORIS_RESEARCH_UNTIL")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(target + extra);
    let checkpoints = std::env::var("LYCORIS_RESEARCH_CHECKPOINTS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|value| value.parse::<u64>().ok())
        .collect::<Vec<_>>();
    let mut trace_len = 0;
    for _ in 0..until {
        if session.tick().0 < target {
            replay_source_step(&mut session, target)?;
        } else {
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
        }
        let trace = session.interpreter().trace();
        if session.tick().0 >= trace_from {
            serde_json::to_writer(&mut observations, &observation(&session))
                .map_err(io::Error::other)?;
            writeln!(observations)?;
            for row in trace.iter().skip(trace_len) {
                writeln!(commands, "{row:?}")?;
            }
        }
        trace_len = trace.len();
        if checkpoints.contains(&session.tick().0) && !session.world().movie.state().state_4c {
            let media = serde_json::json!({
                "field_mode": true, "boot": "TitleScript", "logo_frames": 121,
                "logo_visible": false, "fade": null, "black": 0.0, "endpoint": null,
                "widescreen": request.widescreen,
                "media": { "movie": null, "dissolve": null, "audio_holds": [] },
            });
            let state = LycoState::capture(&request, session.export_replay_transcript(), media)?;
            LycoState::write(
                &output.join(format!("tick-{}.lycostate", session.tick().0)),
                &state,
            )?;
        }
    }
    eprintln!("SOURCE_STATE final={}", observation(&session));
    Ok(())
}

#[test]
#[ignore = "requires a supplied source state and game data; records a fresh native event"]
fn real_source_event_diagnostics() -> io::Result<()> {
    let path = |key| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .ok_or_else(|| invalid(format!("{key} required")))
    };
    let source = path("LYCORIS_GAME_PATH")?;
    let output = path("LYCORIS_RESEARCH_OUT")?;
    fs::create_dir_all(&output)?;
    let (_, mut request, _) = open_source_state(&path("LYCORIS_RESEARCH_STATE")?, &source)?;
    request.file = 515;
    request.script = std::env::var("LYCORIS_RESEARCH_SCRIPT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(6);
    request.mode = 1;
    let seed = request
        .session_seed
        .as_mut()
        .ok_or_else(|| invalid("source seed absent"))?;
    let ready = seed
        .ready_mut()
        .ok_or_else(|| invalid("source seed not ready"))?;
    ready
        .state
        .config
        .set_startup_script(515, request.script as u16);
    if let Ok(map) = std::env::var("LYCORIS_RESEARCH_MAP") {
        ready.entry.active_map = Some(map.parse().map_err(io::Error::other)?);
    }
    request.field_entry = Some(ready.provenance.source);
    request.starting_map = None;
    request.preload_trigger_map = true;
    request.ticks = None;
    let (mut session, _) = start_session(&request, || false)?;
    let mut observations = io::BufWriter::new(File::create(output.join("observations.jsonl"))?);
    let mut commands = io::BufWriter::new(File::create(output.join("commands.txt"))?);
    let mut audio = io::BufWriter::new(File::create(output.join("audio.txt"))?);
    let mut trace_len = 0;
    let mut pad = Ps2PadState::default();
    let until = std::env::var("LYCORIS_RESEARCH_UNTIL")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(20_000);
    for _ in 0..until {
        let held =
            if session.world().messages.windows.accepting_input() && session.tick().0 % 60 == 30 {
                lycoris_engine::pad::CROSS
            } else {
                0
            };
        pad.sample(true, held, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        if let Some(frame) = session
            .world()
            .dissolve_frame
            .filter(|frame| frame.capture_pending)
        {
            session.set_dissolve_capture_ready(frame.id);
        }
        let outcome = session.run()?;
        for request in &outcome.audio.requests {
            writeln!(audio, "tick={} {request:?}", outcome.tick.0)?;
        }
        serde_json::to_writer(&mut observations, &observation(&session))
            .map_err(io::Error::other)?;
        writeln!(observations)?;
        let trace = session.interpreter().trace();
        for row in trace.iter().skip(trace_len) {
            writeln!(commands, "{row:?}")?;
        }
        trace_len = trace.len();
        if session.world().movie.state().state_4c {
            eprintln!("NATIVE_EVENT movie starts at {}", session.tick().0);
            return Ok(());
        }
        if session.tick().0 % 30 == 0 {
            let media = serde_json::json!({
                "field_mode": true, "boot": "TitleScript", "logo_frames": 121,
                "logo_visible": false, "fade": null, "black": 0.0, "endpoint": null,
                "widescreen": request.widescreen,
                "media": { "movie": null, "dissolve": null, "audio_holds": [] },
            });
            let state = LycoState::capture(&request, session.export_replay_transcript(), media)?;
            LycoState::write(&output.join("before-movie.lycostate"), &state)?;
        }
    }
    if std::env::var_os("LYCORIS_RESEARCH_UNTIL").is_some() {
        Ok(())
    } else {
        Err(invalid("native event did not reach a movie"))
    }
}
