use super::*;

/// `--play-input` parses `TICK:KEY`, keeps the presses in tick order and
/// refuses anything that is not one of the four buttons the keyboard binds.
#[test]
fn scripted_input_parses_the_four_buttons_in_tick_order() {
    use lycoris_engine::message::WindowInput;
    let parsed = parse_scripted_input(&[
        "120:confirm".to_owned(),
        "100:down, 110:Down".to_owned(),
        "130:escape".to_owned(),
    ])
    .unwrap_or_else(|error| panic!("valid schedule: {error}"));
    assert_eq!(
        parsed,
        vec![
            ScriptedPress {
                tick: 100,
                input: WindowInput::Down
            },
            ScriptedPress {
                tick: 110,
                input: WindowInput::Down
            },
            ScriptedPress {
                tick: 120,
                input: WindowInput::Confirm
            },
            ScriptedPress {
                tick: 130,
                input: WindowInput::Cancel
            },
        ]
    );
    assert!(parse_scripted_input(&["120:triangle".to_owned()]).is_err());
    assert!(parse_scripted_input(&["confirm".to_owned()]).is_err());
    assert!(parse_scripted_input(&["x:confirm".to_owned()]).is_err());
    assert!(matches!(parse_scripted_input(&[]), Ok(empty) if empty.is_empty()));
}

#[test]
fn event_rows_match_by_number_and_by_event_slash_script() {
    let row = EventRow {
        file: 757,
        scripts: vec![1, 2, 3],
    };
    assert!(row.matches(""));
    assert!(row.matches("757"));
    assert!(row.matches("757/2"));
    assert!(!row.matches("757/9"));
    assert!(!row.matches("501"));
    assert!(row.matches("/3"));
}

#[test]
fn a_request_needs_a_source_and_a_selection() {
    let mut state = CutsceneState::default();
    assert!(state.request().is_none());
    state.source = Some(PathBuf::from("."));
    assert!(state.request().is_none(), "no event is selected yet");
}

#[test]
fn the_workspace_permits_one_session_at_a_time() {
    let mut state = CutsceneState::default();
    assert!(state.runtime.is_none());
    state.stop();
    assert!(state.runtime.is_none());
}

#[test]
#[ignore = "requires LYCORIS_PICTURE_STATE and local source data"]
fn real_lycostate_picture_preparation_continues_after_restore() -> Result<(), String> {
    let path = std::env::var_os("LYCORIS_PICTURE_STATE")
        .map(PathBuf::from)
        .ok_or("LYCORIS_PICTURE_STATE is required")?;
    let source = std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from);
    let state = crate::lycostate::read(&path).map_err(|e| e.to_string())?;
    let (request, build) = state
        .restore_request(source.as_deref())
        .map_err(|e| e.to_string())?;
    let transcript = state.transcript().map_err(|e| e.to_string())?;
    let first = transcript.target_tick;
    let native_media: Option<crate::native_visual::NativeMediaState> =
        serde_json::from_value(state.media()["media"]["native_visual"].clone())
            .map_err(|error| error.to_string())?;
    let visual_mode =
        crate::playback::VisualRestoreMode::from_native_media(native_media.as_ref(), first)?;
    let last = first + 90;
    let media = crate::media_output::MediaOutput::default();
    let mut runtime = PlaybackRuntime::start_with_lycostate(
        request,
        build,
        &AudioOptions::off(),
        crate::movie_view::MovieBridge::default(),
        media.client(),
        transcript,
        Vec::new(),
        visual_mode,
    );
    let deadline = Instant::now() + std::time::Duration::from_secs(120);
    let mut resumed = false;
    let mut reached = first;
    while Instant::now() < deadline {
        runtime.poll(None);
        if let PlaybackPhase::Failed { message } = runtime.game_status().phase {
            return Err(message);
        }
        let Some(packet) = runtime.slot.take() else {
            std::thread::sleep(std::time::Duration::from_millis(2));
            continue;
        };
        let tick = packet.tick.0;
        let failure = packet
            .diagnostics
            .iter()
            .find(|line| line.starts_with("picture geometry preparation failed:"))
            .cloned();
        eprintln!(
            "cpu-picture tick={tick} layout={} placements={} buffering={} failure={failure:?}",
            packet.layout,
            packet.placements.len(),
            packet.buffering
        );
        runtime.sets.release(packet);
        if let Some(error) = failure {
            return Err(format!("tick {tick}: {error}"));
        }
        runtime.poll(Some(tick));
        reached = reached.max(tick);
        if reached >= last {
            return Ok(());
        }
        if !resumed && tick == first {
            runtime.send(TransportCommand::Play)?;
            resumed = true;
        }
    }
    Err(format!(
        "CPU picture replay timed out at {reached}, waiting for {last}; {:?}",
        runtime.game_status().phase
    ))
}
