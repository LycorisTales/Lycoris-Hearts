//! Root-only bounded CPU attribution; no GPU or gameplay acceptance claim.
use super::*;
use crate::{
    audio_lane::AudioOptions,
    cutscene_view::PlaybackRuntime,
    metrics::StageSamples,
    playback::{PlaybackPhase, TransportCommand, VisualRestoreMode},
};
use std::time::{Duration, Instant};

fn summary(values: impl IntoIterator<Item = f64>) -> Value {
    let mut samples = StageSamples::new(512);
    for value in values {
        samples.record(value);
    }
    serde_json::json!({
        "count": samples.count(), "mean_ms": samples.mean_ms(),
        "p95_ms": samples.p95_ms(), "p99_ms": samples.p99_ms(),
        "max_ms": samples.max_ms(), "dropped": samples.dropped(),
    })
}

/// Preserve every container/source/transcript check. The sole adaptation is
/// the cloned executable identity because a test binary differs from game.exe.
fn diagnostic_envelope(input: &Path) -> io::Result<(LycoState, String, String)> {
    let bytes = fs::read(input)?;
    if bytes.len() as u64 > MAX_FILE_BYTES
        || bytes.len() < HEADER_BYTES
        || bytes.get(..MAGIC.len()) != Some(MAGIC.as_slice())
    {
        return Err(invalid("performance capture size/magic mismatch"));
    }
    let mut cursor = MAGIC.len();
    if take_u32(&bytes, &mut cursor)? != FORMAT_VERSION {
        return Err(invalid("unsupported performance capture container"));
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
        return Err(invalid("performance capture length/checksum mismatch"));
    }
    let mut json = Vec::new();
    GzDecoder::new(compressed)
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut json)?;
    if json.len() as u64 != json_len {
        return Err(invalid("performance capture decoded length mismatch"));
    }
    let mut state: LycoState = serde_json::from_slice(&json).map_err(io::Error::other)?;
    let historical_identity = state.application_build.clone();
    state.application_build = executable_identity()?;
    state.loaded_from = Some(input.to_path_buf());
    state.validate_envelope()?;
    state.transcript()?;
    Ok((state, historical_identity, Sha256::digest_hex(&bytes)))
}

#[test]
#[ignore = "root-only USA capture CPU attribution; exact 120-tick continuation, no GPU"]
fn source_combat19_cpu_performance_window() -> io::Result<()> {
    let path = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| invalid(format!("{name} is required")))
    };
    let input = path("LYCORIS_PERF_STATE")?;
    let source = path("LYCORIS_GAME_PATH")?;
    let output = path("LYCORIS_PERF_OUT")?;
    // No probe may accidentally inherit expensive logging from another run.
    for name in [
        "LYCORIS_PICTURE_TIMING",
        "LYCORIS_CADENCE_PROBE",
        "LYCORIS_FIELD_SCRIPT_CAPTURE",
        "LYCORIS_PARTICLE_PROBE",
    ] {
        if std::env::var_os(name).is_some() {
            return Err(invalid(format!("unset {name} for the CPU timing window")));
        }
    }
    let (state, historical_identity, input_hash) = diagnostic_envelope(&input)?;
    let (mut request, build) = state.restore_request(Some(&source))?;
    let transcript = state.transcript()?;
    let first = transcript.target_tick;
    let last = first
        .checked_add(120)
        .ok_or_else(|| invalid("tick overflow"))?;
    // SimulationWorker's fixed-step executed clock is restored to target_tick.
    // This cap pauses exactly after the 120th continued Run, independent of
    // test-loop scheduling or how many pictures the worker selected.
    request.ticks = Some(last);
    let native: Option<crate::native_visual::NativeMediaState> =
        serde_json::from_value(state.media()["media"]["native_visual"].clone())
            .map_err(io::Error::other)?;
    let visual =
        VisualRestoreMode::from_native_media(native.as_ref(), first).map_err(io::Error::other)?;
    if native.is_some() {
        return Err(invalid("this CPU probe requires an ordinary host capture"));
    }
    let saved_holds: Vec<(u64, u64)> =
        serde_json::from_value(state.media()["media"]["audio_holds"].clone())
            .map_err(io::Error::other)?;
    let holds = saved_holds
        .into_iter()
        .map(|(tick, frames)| lycoris_audio::playback_service::HostAudioHold { tick, frames })
        .collect();
    let media = crate::media_output::MediaOutput::default();
    let mut runtime = PlaybackRuntime::start_with_lycostate(
        request,
        build,
        &AudioOptions::off(),
        crate::movie_view::MovieBridge::default(),
        media.client(),
        transcript,
        holds,
        visual,
    );
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut baseline = None;
    let mut resumed = None;
    let mut reached = first;
    let mut failure = None;
    let mut packets = Vec::with_capacity(128);
    while Instant::now() < deadline {
        runtime.poll(None);
        let control = runtime.game_status();
        if let PlaybackPhase::Failed { message } = control.phase {
            failure = Some(message);
            break;
        }
        let Some(packet) = runtime.slot().take() else {
            if resumed.is_some()
                && control.tick.0 == last
                && matches!(control.phase, PlaybackPhase::Paused)
                && reached == last
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
            continue;
        };
        let tick = packet.tick.0;
        let refused = packet
            .diagnostics
            .iter()
            .find(|line| {
                line.starts_with("picture geometry preparation failed:")
                    || line.starts_with("preview fallback: omitted unsupported scene output")
            })
            .cloned();
        let needs_gpu = packet
            .dissolve
            .as_ref()
            .is_some_and(|frame| frame.capture_pending)
            || packet
                .battle_in
                .as_ref()
                .is_some_and(|frame| frame.capture_pending);
        if tick > first && tick <= last {
            // Copy a few scalar facts outside the worker's timed fill/prepare.
            // No per-tick string formatting, state dump or filesystem work.
            packets.push((
                tick,
                packet.preparation_ms,
                packet.layout,
                packet.global_visual.persistence.map(|cpp| cpp.enabled),
                packet.buffering,
                packet.placements.len(),
            ));
        }
        runtime.slot().sets().release(packet);
        if let Some(message) = refused {
            failure = Some(format!("picture{tick}: {message}"));
            break;
        }
        if needs_gpu {
            failure = Some(format!(
                "picture{tick} requires actual GPU transition capture; CPU probe stops without fabricating a receipt"
            ));
            break;
        }
        // This probe consumes CPU packets only. It never claims a GPU Draw;
        // the existing first-picture hold is released as in the CPU restore
        // preparation gate, while actual transition captures remain forbidden.
        runtime.poll(Some(tick));
        reached = reached.max(tick);
        if resumed.is_none() && tick == first {
            baseline = Some(runtime.picture_status());
            resumed = Some(Instant::now());
            runtime
                .send(TransportCommand::Play)
                .map_err(io::Error::other)?;
        }
        if reached == last {
            break;
        }
    }
    runtime
        .send(TransportCommand::Pause)
        .map_err(io::Error::other)?;
    let elapsed_ms = resumed.map(|at| at.elapsed().as_secs_f64() * 1000.0);
    let simulation = runtime.status();
    let picture = runtime.picture_status();
    let run_rows: Vec<_> = simulation
        .stage_rows
        .iter()
        .filter(|row| row.tick > first as i64 && row.tick <= last as i64)
        .collect();
    let picture_rows: Vec<_> = picture
        .rows
        .iter()
        .filter(|(tick, _)| *tick > first as i64 && *tick <= last as i64)
        .collect();
    let complete =
        failure.is_none() && simulation.tick.0 == last && run_rows.len() == 120 && reached == last;
    if !complete && failure.is_none() {
        failure = Some(
            "bounded window incomplete; inspect stopped tick/phase and preparation state"
                .to_owned(),
        );
    }
    let run = serde_json::json!({
        "script_world": summary(run_rows.iter().map(|row| row.script_world_ms)),
        "animation_dynamics": summary(run_rows.iter().map(|row| row.animation_dynamics_ms)),
        "publication": summary(run_rows.iter().map(|row| row.publication_ms)),
        "epilogue": summary(run_rows.iter().map(|row| row.epilogue_ms)),
        "total": summary(run_rows.iter().map(|row| row.total_ms)),
        "exclusive_accounting_valid": run_rows.iter().all(|row| row.accounts_for_total()),
        "rows": run_rows.iter().map(|row| [row.tick as f64, row.script_world_ms,
            row.animation_dynamics_ms, row.publication_ms, row.epilogue_ms, row.total_ms]).collect::<Vec<_>>(),
    });
    let base = baseline.unwrap_or_default();
    let record = serde_json::json!({
        "input": input, "input_sha256": input_hash,
        "historical_application_identity": historical_identity,
        "probe_application_identity": state.application_build,
        "transcript_version": state.transcript.version,
        "saved_tick": first, "saved_digest": state.saved_digest,
        "window_first": first + 1, "window_last": last,
        "complete": complete, "failure": failure,
        "stopped_tick": simulation.tick.0, "collected_tick": reached,
        "phase": format!("{:?}", simulation.phase),
        "source": state.source, "last_digest": simulation.last_digest,
        "run": run,
        "picture_preparation": summary(picture_rows.iter().filter_map(|(_, ms)| *ms)),
        "picture_rows": picture_rows,
        "packet_columns": ["tick", "preparation_ms", "layout", "cpp_enabled", "buffering", "placements"],
        "packets": packets,
        "layout_reused": picture.layout_reused.saturating_sub(base.layout_reused),
        "layout_replaced": picture.layout_replaced.saturating_sub(base.layout_replaced),
        "paint_reused": picture.paint_reused.saturating_sub(base.paint_reused),
        "paint_built": picture.paint_built.saturating_sub(base.paint_built),
        "buffering_pictures": picture.buffering_pictures.saturating_sub(base.buffering_pictures),
        "preparation_ms_excludes": "probe scalar reads/serialization, packet recycling, runtime polling, cold transcript replay and initial restored picture",
        "run_ms_excludes": "probe observations/serialization and worker publication outside PlaybackSession::run_once; includes real engine checkpoints",
        "resumed_window_wall_ms_not_game_fps": elapsed_ms,
        "limits": "CPU-only diagnostic with audio output off; no GPU upload/Draw/host-AA/CPP execution or real painted cadence. Exact transcript/digest validation is retained. Last recorded pad continues, no invented input or capture receipts. CPU packet polling and audio-off selection may change host scheduling. Timings are wall-time proxies. Partial windows are not a passing performance claim.",
    });
    fs::create_dir_all(&output)?;
    fs::write(
        output.join("cpu-window.json"),
        serde_json::to_vec_pretty(&record).map_err(io::Error::other)?,
    )?;
    assert_eq!(
        Sha256::digest_hex(&fs::read(&input)?),
        input_hash,
        "performance probe must preserve original capture"
    );
    eprintln!(
        "COMBAT19_CPU_WINDOW complete={complete} start={} stop={} runs={} output={}",
        first + 1,
        simulation.tick.0,
        run_rows.len(),
        output.display()
    );
    if !complete {
        return Err(invalid(
            "CPU performance window incomplete; result recorded",
        ));
    }
    Ok(())
}
