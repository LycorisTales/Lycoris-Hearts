//! Root-only diagnosis of the original tick263 portable restore mismatch.
//! This comparator executes every recorded credit. It produces no live FPS claim.
use super::*;
use crate::playback::start_session;
use lycoris_engine::{
    bgm_service::{BgmBatchAck, BgmBatchDisposition, BgmCreditKind, BgmServicePort},
    session::PlaybackSession,
};

fn folded(f: impl FnOnce(&mut dyn FnMut(u32))) -> String {
    let mut hash = Sha256::new();
    f(&mut |word| hash.update(&word.to_le_bytes()));
    hash.finish_hex()
}

fn components(session: &PlaybackSession, historical_revision: &str) -> io::Result<Value> {
    let snapshot = session
        .history()
        .peek(session.tick())
        .ok_or_else(|| invalid("restore comparator has no current snapshot"))?;
    // Normalize source-location metadata only in this diagnostic clone, just
    // as transcript admission labels the cold world's seed. Neither engine
    // input nor a saved expected digest is changed.
    let mut world = session.world().clone();
    if let Some(seed) = world.session_seed.as_mut() {
        seed.provenance.source_revision = historical_revision.to_owned();
    }
    let snapshot_digest = snapshot.digest();
    let mut seed_hash = Sha256::new();
    if let Some(seed) = &world.session_seed {
        seed.fold_digest(&mut seed_hash);
    }
    let digest = session
        .interpreter()
        .signal_digest(world.seeded_digest(snapshot_digest.clone()));
    Ok(serde_json::json!({
        "tick": session.tick().0,
        "canonical_run_digest": digest,
        "snapshot": snapshot_digest,
        "retained_world": world.seeded_digest("restore-comparator-component".into()),
        "script_signals": session.interpreter().signal_digest("restore-comparator-component".into()),
        "seed": seed_hash.finish_hex(),
        "bgm": world.bgm_work.as_ref().map(|cut| folded(|f| cut.fold_digest(f))),
        "audio": folded(|f| world.audio.fold_digest(f)),
        "pad": format!("{:?}", world.pad),
        "clock": format!("{:?}", world.map.world_clock),
        "playtime": format!("{:?}", world.playtime),
        "bgm_credit": world.bgm_work.as_ref().map(|cut| cut.cut.accepted_credit),
        "map": world.map.displayed,
    }))
}

fn drain_held_output(port: &dyn BgmServicePort) -> io::Result<()> {
    while let Some(batch) = port.peek_batch()? {
        // Same explicit silent physical disposition as a headless production
        // transcript reconstruction; source samples and all guards executed.
        port.ack_batch(BgmBatchAck {
            session_generation: batch.session_generation,
            service_serial: batch.service_serial,
            disposition: BgmBatchDisposition::Discarded,
        })?;
    }
    Ok(())
}

#[test]
#[ignore = "root-only bounded USA tick263 restore diagnosis; not an acceptance/FPS test"]
fn source_combat20_restore_path_comparator() -> io::Result<()> {
    let path = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| invalid(format!("{name} required")))
    };
    let input = path("LYCORIS_RESTORE_STATE")?;
    let source = path("LYCORIS_GAME_PATH")?;
    let output = path("LYCORIS_RESTORE_OUT")?;
    let bytes = fs::read(&input)?;
    if bytes.len() as u64 > MAX_FILE_BYTES
        || bytes.len() < HEADER_BYTES
        || bytes.get(..MAGIC.len()) != Some(MAGIC.as_slice())
    {
        return Err(invalid("restore comparator capture size/magic mismatch"));
    }
    let mut cursor = MAGIC.len();
    if take_u32(&bytes, &mut cursor)? != FORMAT_VERSION {
        return Err(invalid("restore comparator container version mismatch"));
    }
    let compressed_len = take_u64(&bytes, &mut cursor)?;
    let json_len = take_u64(&bytes, &mut cursor)?;
    let checksum = std::str::from_utf8(take(&bytes, &mut cursor, 64)?).map_err(io::Error::other)?;
    let compressed = take(
        &bytes,
        &mut cursor,
        usize::try_from(compressed_len).map_err(io::Error::other)?,
    )?;
    if cursor != bytes.len()
        || Sha256::digest_hex(compressed) != checksum
        || json_len > MAX_JSON_BYTES
    {
        return Err(invalid(
            "restore comparator capture checksum/length mismatch",
        ));
    }
    let mut json = Vec::new();
    GzDecoder::new(compressed)
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut json)?;
    if json.len() as u64 != json_len {
        return Err(invalid("restore comparator decoded length mismatch"));
    }
    let mut state: LycoState = serde_json::from_slice(&json).map_err(io::Error::other)?;
    let historical_build = state.application_build.clone();
    let historical_version = state.transcript.version;
    let expected = state.saved_digest.clone();
    // Explicit test-executable compatibility adapter, never saved to disk.
    // Keep the original expected digest and validate the complete envelope,
    // source fingerprint, transcript and accepted credit prefix normally.
    state.application_build = executable_identity()?;
    state.transcript.version = REPLAY_TRANSCRIPT_VERSION;
    state.loaded_from = Some(input.clone());
    state.validate_envelope()?;
    let transcript = state.transcript()?;
    if transcript.target_tick != 263
        || !transcript.map_readiness.is_empty()
        || !transcript.initial_config_flags.is_empty()
        || transcript.accuracy_stop.is_some()
        || transcript.boundaries.iter().any(|r| {
            r.movie_input != MovieInput::default()
                || r.movie_feedback.is_some()
                || r.dissolve_capture.is_some()
                || r.battle_capture.is_some()
                || r.wide_display.is_some()
                || r.dialogue_mode.is_some()
                || r.sound_output.is_some()
                || r.battle_camera_homing.is_some()
                || r.settings_completion.is_some()
                || !r.window_inputs.is_empty()
                || !r.save_load_events.is_empty()
                || r.prepare_normal_save
                || r.native_save.is_some()
                || r.title_after_reset.is_some()
                || r.title_sound_observation.is_some()
        })
    {
        return Err(invalid(
            "restore comparator only supports the original pad-only tick263 capture",
        ));
    }
    let revision = transcript
        .seed_source_revision
        .clone()
        .ok_or_else(|| invalid("historical seed revision missing"))?;
    let (request, _) = state.restore_request(Some(&source))?;
    if request.normal_playtime != transcript.initial_playtime {
        return Err(invalid(
            "launch/transcript initial playtime differs; must investigate separately",
        ));
    }
    let (mut direct, _) = start_session(&request, || false)?;
    let (mut cold, _) = start_session(&request, || false)?;
    cold.install_replay_transcript(transcript.clone())?;
    let port = direct
        .bgm_service_port()
        .ok_or_else(|| invalid("direct source BGM port absent"))?;
    let mut credits = Vec::new();
    for span in &transcript.bgm_credits {
        for index in 0..span.count {
            credits.push(span.credit(index)?);
        }
    }
    let mut credit_index = 0;
    let mut rows = Vec::new();
    let mut first_divergence = None;
    let mut cold_endpoint_error = None;
    for tick in 1..=transcript.target_tick {
        while let Some(credit) = credits
            .get(credit_index)
            .copied()
            .filter(|r| r.kind == BgmCreditKind::Held)
        {
            if credit.ee_tick != tick - 1 {
                return Err(invalid("held credit is not at its original boundary"));
            }
            port.admit_credit(credit)?;
            drain_held_output(port.as_ref())?;
            credit_index += 1;
        }
        let credit = credits
            .get(credit_index)
            .copied()
            .ok_or_else(|| invalid("ordinary credit absent"))?;
        if credit.kind != BgmCreditKind::BeforeRun || credit.ee_tick != tick {
            return Err(invalid("ordinary credit order differs from capture"));
        }
        if let Some(boundary) = transcript.boundaries.iter().find(|r| r.tick == tick) {
            if let Some(pad) = boundary.pad {
                direct.set_pad_state(pad);
            }
        }
        direct.run()?;
        if port.cut()?.accepted_credit != credit.serial {
            return Err(invalid("direct Run accepted another source credit"));
        }
        credit_index += 1;
        match cold.replay_transcript_step() {
            Ok(_) => {}
            Err(error)
                if tick == transcript.target_tick
                    && cold.tick().0 == tick
                    && error
                        .to_string()
                        .starts_with("replay transcript digest mismatch") =>
            {
                cold_endpoint_error = Some(error.to_string());
            }
            Err(error) => return Err(error),
        }
        let a = components(&direct, &revision)?;
        let b = components(&cold, &revision)?;
        let different = a != b;
        if different && first_divergence.is_none() {
            first_divergence = Some(serde_json::json!({
                "tick": tick, "direct": a, "cold": b,
                "direct_observation": super::research_state::observation(&direct),
                "cold_observation": super::research_state::observation(&cold),
            }));
        }
        rows.push(serde_json::json!({"tick": tick, "equal": !different, "direct": a, "cold": b}));
    }
    if credit_index != credits.len() {
        return Err(invalid("unexpected trailing credits in tick263 comparator"));
    }
    let direct_final = components(&direct, &revision)?;
    let cold_final = components(&cold, &revision)?;
    fs::create_dir_all(&output)?;
    let report = serde_json::json!({
        "kind": "diagnostic only; no strict restore acceptance or live FPS claim",
        "input": input, "input_sha256": Sha256::digest_hex(&bytes),
        "historical_build": historical_build, "probe_build": state.application_build,
        "historical_version": historical_version, "probe_version": REPLAY_TRANSCRIPT_VERSION,
        "target_tick": transcript.target_tick, "unchanged_original_expected_digest": expected,
        "direct_matches_historical": direct_final["canonical_run_digest"] == expected,
        "cold_matches_historical": cold_final["canonical_run_digest"] == expected,
        "cold_endpoint_error": cold_endpoint_error,
        "first_divergence": first_divergence, "rows": rows,
        "credits_executed_per_path": credits.len(),
        "limits": ["Direct path admits recorded Held credits before each ordinary Run, preserving every credit/sample/guard but not measuring live scheduling.",
            "RunOutcome outputs/events are not retained by this comparator; World::take_events drains SessionEvents before the state observer. This report compares retained state/digests, not emitted SessionEvent order or application handling.",
            "Current test executable/schema adapter is diagnostic; the original historical digest remains unchanged and mismatch is never accepted as restoration.",
            "Only a diagnostic World clone has source-location provenance normalized to the recorded value for component comparison."]
    });
    fs::write(
        output.join("restore-path-comparison.json"),
        serde_json::to_vec_pretty(&report).map_err(io::Error::other)?,
    )?;
    eprintln!(
        "RESTORE_PATH_COMPARATOR first_divergence={} direct_historical={} cold_historical={} report={}",
        report["first_divergence"]
            .get("tick")
            .unwrap_or(&Value::Null),
        report["direct_matches_historical"],
        report["cold_matches_historical"],
        output.join("restore-path-comparison.json").display()
    );
    Ok(())
}
