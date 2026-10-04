//! Explicit source-fixture -> ordinary app -> loadable research-state bridge.
//! This module is compiled only for tests. Production restore stays strict.
use super::*;
use crate::playback::start_session;
use lycoris_engine::{
    flags::EventFlags,
    game_state::{ConfigState, ReturnLocation},
    personal::{PERSONAL_BYTES, PERSONAL_COUNT, PersonalStore},
    session::PlaybackSession,
};

fn hex_bytes(text: &str) -> io::Result<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return Err(invalid("odd-length native seed hex"));
    }
    text.as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let pair = std::str::from_utf8(pair).map_err(io::Error::other)?;
            u8::from_str_radix(pair, 16).map_err(io::Error::other)
        })
        .collect()
}

fn field_seed(source: &Path, json: &Value) -> io::Result<SessionSeed> {
    let (assets, build, revision) = SourceAssets::open(source)?;
    assert_eq!(build, GameBuild::Usa);
    let exported_revision = String::from_utf8(hex_bytes(
        json["source_revision_utf8_hex"]
            .as_str()
            .ok_or_else(|| invalid("source revision missing"))?,
    )?)
    .map_err(io::Error::other)?;
    assert_eq!(
        exported_revision, revision,
        "research seed belongs to a different source locator"
    );
    let (mut seed, report) = assets.session_initializer_assets()?.debug_r2_executed()?;
    assert!(report.finished);
    let ready = seed
        .ready_mut()
        .ok_or_else(|| invalid("initializer missing"))?;
    let config = hex_bytes(
        json["config_hex"]
            .as_str()
            .ok_or_else(|| invalid("config missing"))?,
    )?;
    ready.state.config = ConfigState::from_bytes(&config)?;
    let flags: Vec<u32> =
        serde_json::from_value(json["flags"].clone()).map_err(io::Error::other)?;
    let globals: Vec<u32> =
        serde_json::from_value(json["globals"].clone()).map_err(io::Error::other)?;
    ready.state.flags =
        EventFlags::from_words(flags.try_into().map_err(|_| invalid("flag extent"))?);
    ready.state.global_values = globals.try_into().map_err(|_| invalid("global extent"))?;
    let records = json["personal_records_hex"]
        .as_array()
        .ok_or_else(|| invalid("personal records missing"))?;
    assert_eq!(records.len(), PERSONAL_COUNT);
    let mut personal = Vec::with_capacity(PERSONAL_COUNT * PERSONAL_BYTES);
    for row in records {
        let row = hex_bytes(
            row.as_str()
                .ok_or_else(|| invalid("personal row is not hex"))?,
        )?;
        assert_eq!(row.len(), PERSONAL_BYTES);
        personal.extend(row);
    }
    ready.state.people = PersonalStore::from_parameter_bytes(&personal, true)?;
    ready.entry.active_map =
        Some(json["map"].as_u64().ok_or_else(|| invalid("map missing"))? as u32);
    ready.entry.hero_position =
        serde_json::from_value(json["hero_position_bits"].clone()).map_err(io::Error::other)?;
    ready.entry.hero_posture =
        serde_json::from_value(json["hero_posture_bits"].clone()).map_err(io::Error::other)?;
    ready.entry.global_status = json["entry_global_status"]
        .as_u64()
        .ok_or_else(|| invalid("entry status missing"))?;
    ready.entry.return_location = if json["entry_return_location"].is_null() {
        None
    } else {
        Some(ReturnLocation {
            map: json["entry_return_location"]["map"]
                .as_u64()
                .ok_or_else(|| invalid("return map missing"))? as u32,
            position: serde_json::from_value(json["entry_return_location"]["position"].clone())
                .map_err(io::Error::other)?,
        })
    };
    assert_eq!(
        ready.entry.hero_position,
        ready.state.config.hero_position()
    );
    assert_eq!(ready.entry.hero_posture, ready.state.config.hero_posture());
    Ok(seed)
}

fn research_request(source: PathBuf, seed: SessionSeed, json: &Value) -> io::Result<PlayRequest> {
    let ready = seed
        .ready()
        .ok_or_else(|| invalid("field seed not ready"))?;
    let map = ready
        .entry
        .active_map
        .ok_or_else(|| invalid("field map absent"))?;
    Ok(PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        game_path: source,
        file: map,
        script: 0,
        mode: 3,
        seed: json["rng_seed"]
            .as_u64()
            .ok_or_else(|| invalid("fixture RNG seed absent"))? as u32,
        fast_seed: Some(0),
        current_character: ready.state.config.current_character(),
        widescreen: false,
        world_clock_start_ticks: ready.state.config.world_clock().counters[0],
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: true,
        starting_map: Some(map),
        session_seed: Some(seed),
        field_entry: Some(SeedSource::DebugR2),
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: Some(json["window_auto_confirm"].as_i64().unwrap_or(-1)),
        message_auto_advance: json["message_auto_advance"]
            .as_bool()
            .ok_or_else(|| invalid("message policy missing"))?,
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
    })
}

fn apply_boundary(session: &mut PlaybackSession, boundary: &ReplayBoundary) -> io::Result<()> {
    session.set_movie_input(boundary.movie_input);
    if let Some(feedback) = boundary.movie_feedback {
        session.submit_movie_feedback(feedback)?;
    }
    if let Some(pad) = boundary.pad {
        session.set_pad_state(pad);
    }
    if let Some(capture) = boundary.dissolve_capture {
        session.set_dissolve_capture_ready(capture);
    }
    if let Some(wide) = boundary.wide_display {
        session.set_wide_display(wide);
    }
    for input in &boundary.window_inputs {
        session.push_window_input(*input);
    }
    Ok(())
}

fn verify_picture_state(session: &PlaybackSession, expected: &Value) -> io::Result<Value> {
    let world = session.world();
    let actor = if expected["actor"].is_null() {
        Value::Null
    } else {
        let number = expected["actor"]["number"]
            .as_u64()
            .ok_or_else(|| invalid("expected actor number missing"))?;
        let actor = world
            .actors
            .iter()
            .find(|actor| actor.number == number as u32 && actor.packed & 255 == 0)
            .ok_or_else(|| invalid("expected picture actor absent"))?;
        let person = world
            .persons
            .get(number as u16)
            .ok_or_else(|| invalid("expected person absent"))?;
        let actual = serde_json::json!({
            "number": number,
            "motion": actor.anim.running().map(|r| r.index),
            "repeats": actor.anim.running().map(|r| r.repeats),
            "position": actor.placement.position.as_array(),
            "person_phase": person.phase,
        });
        assert_eq!(actual["motion"], expected["actor"]["motion"]);
        assert_eq!(actual["repeats"], expected["actor"]["repeats"]);
        assert_eq!(actual["person_phase"], expected["actor"]["person_phase"]);
        let position: [f32; 3] = serde_json::from_value(expected["actor"]["position"].clone())
            .map_err(io::Error::other)?;
        for (actual, expected) in actor
            .placement
            .position
            .as_array()
            .into_iter()
            .zip(position)
        {
            assert!(
                (actual - expected).abs() < 0.01,
                "research replay moved the selected actor: {actual} != {expected}"
            );
        }
        actual
    };
    let mission = world
        .talk
        .snapshot
        .windows
        .mission
        .as_ref()
        .map_or(Value::Null, |m| {
            serde_json::json!({
                "phase": format!("{:?}", m.phase), "focus": format!("{:?}", m.focus),
            })
        });
    let actual = serde_json::json!({
        "actor": actor,
        "mission": mission,
        "current_mission": session.interpreter().values.global[19],
        "control_flag0": session.interpreter().flags.get(0),
        "input_context": format!("{:?}", world.input_context()),
    });
    for key in [
        "mission",
        "current_mission",
        "control_flag0",
        "input_context",
    ] {
        assert_eq!(
            actual[key], expected[key],
            "research replay disagrees at {key}"
        );
    }
    Ok(actual)
}

#[test]
#[ignore = "requires exported native source-test seed/checkpoints, USA source and final game executable"]
fn source_field_checkpoints_export_loadable_research_states() -> io::Result<()> {
    // The two simultaneous cold-session reconstructions need the same generous
    // stack as the other app research harnesses. Keep it local to this ignored
    // fixture instead of depending on the caller's RUST_MIN_STACK environment.
    let worker = std::thread::Builder::new()
        .name("field-state-research-export".to_owned())
        .stack_size(32 * 1024 * 1024)
        .spawn(export_source_field_checkpoints)?;
    match worker.join() {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// Explicit research adaptation. The verified original keeps the test runner's
/// identity and passes the ordinary writer/reader. This separate copy changes
/// only its JSON application_build field and recreates the existing container;
/// production write/read validation is never relaxed.
pub(super) fn write_game_research_copy(
    verified_path: &Path,
    research_path: &Path,
    game_identity: &str,
) -> io::Result<()> {
    let verified = LycoState::read(verified_path)?;
    let mut json = serde_json::to_value(&verified).map_err(io::Error::other)?;
    json["application_build"] = game_identity.into();
    let decoded = serde_json::to_vec(&json).map_err(io::Error::other)?;
    if decoded.len() as u64 > MAX_JSON_BYTES {
        return Err(invalid("research state exceeds decoded byte budget"));
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&decoded)?;
    let compressed = encoder.finish()?;
    let total = HEADER_BYTES
        .checked_add(compressed.len())
        .ok_or_else(|| invalid("research state size overflow"))?;
    if total as u64 > MAX_FILE_BYTES {
        return Err(invalid("research state exceeds compressed byte budget"));
    }
    let mut container = Vec::with_capacity(total);
    container.extend_from_slice(MAGIC);
    container.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    container.extend_from_slice(&(compressed.len() as u64).to_le_bytes());
    container.extend_from_slice(&(decoded.len() as u64).to_le_bytes());
    container.extend_from_slice(Sha256::digest_hex(&compressed).as_bytes());
    container.extend_from_slice(&compressed);
    atomic_write(research_path, &container)
}

fn export_source_field_checkpoints() -> io::Result<()> {
    let source = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_SOURCE")
            .ok_or_else(|| invalid("LYCORIS_GAME_SOURCE required"))?,
    );
    let directory = PathBuf::from(
        std::env::var_os("LYCORIS_PERSON_FIELD_DIR")
            .ok_or_else(|| invalid("LYCORIS_PERSON_FIELD_DIR required"))?,
    );
    let output = PathBuf::from(
        std::env::var_os("LYCORIS_FIELD_STATE_OUT")
            .ok_or_else(|| invalid("LYCORIS_FIELD_STATE_OUT required"))?,
    );
    let game_exe = PathBuf::from(
        std::env::var_os("LYCORIS_FIELD_STATE_EXE")
            .ok_or_else(|| invalid("LYCORIS_FIELD_STATE_EXE required"))?,
    );
    let seed_bytes = fs::read(directory.join("native-field-seed.json"))?;
    let seed_json: Value = serde_json::from_slice(&seed_bytes).map_err(io::Error::other)?;
    let seed = field_seed(&source, &seed_json)?;
    let request = research_request(source.clone(), seed, &seed_json)?;
    let mut markers = fs::read_dir(&directory)?
        .map(|row| row.map(|row| row.path()))
        .collect::<io::Result<Vec<_>>>()?;
    markers.retain(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".visual.json"))
    });
    markers.sort();
    assert!(
        !markers.is_empty(),
        "no source-test visual checkpoints exported"
    );
    fs::create_dir_all(&output)?;
    let verified_output = output.join("verified-app-states");
    fs::create_dir_all(&verified_output)?;
    let executable_hash = Sha256::digest_hex(&fs::read(&game_exe)?);
    let mut receipts = Vec::new();
    for marker_path in markers {
        let marker: Value =
            serde_json::from_slice(&fs::read(&marker_path)?).map_err(io::Error::other)?;
        assert_eq!(
            marker["seed_sha256"].as_str(),
            Some(Sha256::digest_hex(&seed_bytes).as_str())
        );
        let label = marker["label"]
            .as_str()
            .ok_or_else(|| invalid("checkpoint label missing"))?;
        assert!(
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        );
        let dto: TranscriptDto =
            serde_json::from_value(marker["transcript"].clone()).map_err(io::Error::other)?;
        let transcript = ReplayTranscript::try_from(dto)?;
        let (mut session, _) = start_session(&request, || false)?;
        for (flag, value) in &transcript.initial_config_flags {
            assert!(session.set_config_event_flag(*flag, *value));
        }
        let mut boundaries = transcript.boundaries.iter().peekable();
        // The app owns its startup RNG draw and preparation policy. Replay the
        // actual source-test inputs, verify the chosen semantic picture, then
        // capture a new app digest; never copy an incompatible source digest.
        for tick in 1..=transcript.target_tick {
            if boundaries
                .peek()
                .is_some_and(|boundary| boundary.tick == tick)
            {
                apply_boundary(&mut session, boundaries.next().unwrap())?;
            }
            session.run()?;
        }
        assert!(boundaries.next().is_none());
        let observed = verify_picture_state(&session, &marker["expected"])?;
        assert!(
            !session.world().movie.state().state_4c,
            "fixture needs explicit movie media export"
        );
        assert!(
            session.world().dissolve_frame.is_none(),
            "fixture needs explicit dissolve media export"
        );
        let media = serde_json::json!({
            "field_mode": true, "boot": "TitleScript", "logo_frames": 121,
            "logo_visible": false, "fade": null, "black": 0.0, "endpoint": null,
            "widescreen": request.widescreen,
            "media": { "movie": null, "dissolve": null, "audio_holds": [] },
        });
        let state = LycoState::capture(&request, session.export_replay_transcript(), media)?;
        // Exercise the encoded profile and strict target digest before adapting
        // only the research copy's executable envelope to the final game binary.
        let (restored_request, _) = state.restore_request(Some(&source))?;
        let (mut restored, _) = start_session(&restored_request, || false)?;
        restored.install_replay_transcript(state.transcript()?)?;
        while restored.tick().0 < state.saved_tick() {
            restored.replay_transcript_step()?;
        }
        assert_eq!(restored.last_digest(), state.saved_digest());
        verify_picture_state(&restored, &marker["expected"])?;
        let verified_path = verified_output.join(format!("{label}.lycostate"));
        LycoState::write(&verified_path, &state)?;
        let path = output.join(format!("{label}.lycostate"));
        write_game_research_copy(
            &verified_path,
            &path,
            &format!("{}:{executable_hash}", env!("CARGO_PKG_VERSION")),
        )?;
        receipts.push(serde_json::json!({
            "kind": "native-source-test research capture",
            "source_checkpoint": marker_path, "output": path,
            "verified_app_output": verified_path,
            "research_adaptation": "application_build only; container gzip and SHA256 regenerated",
            "source_digest": transcript.target_digest,
            "app_digest": state.saved_digest(), "tick": state.saved_tick(),
            "strict_profile_restore_and_replay_verified": true,
            "game_executable": game_exe, "game_executable_sha256": executable_hash,
            "observed": observed,
        }));
        eprintln!(
            "FIELD_RESEARCH_STATE label={label} tick={} strict_replay=true output={}",
            state.saved_tick(),
            path.display()
        );
    }
    fs::write(
        output.join("research-state-receipt.json"),
        serde_json::to_vec_pretty(&receipts).map_err(io::Error::other)?,
    )?;
    Ok(())
}
