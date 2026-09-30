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
        })).collect::<Vec<_>>(),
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
    let (mut session, _, target) = open_source_state(&input, &source)?;
    let mut trace_len = 0;
    for _ in 0..target + extra {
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
    }
    eprintln!("SOURCE_STATE final={}", observation(&session));
    Ok(())
}
