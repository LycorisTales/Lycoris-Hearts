//! Actual map163/music6 field launch and production LycoState cold replay.
//! The historical tick23657 wait13 caller is unknown. This file runs the
//! original map initializer and qualifies its source prefix/held cuts only.
//! Source output is observed before endpoint delivery; no device tail, timer,
//! cached readiness or fabricated music catalog supplies the reference.
//! The authored Command78 argument2 still has no retained room/reverb owner.
//! Its production Strict refusal is checked separately; the PCM fixture uses
//! explicit Preview and retains the omission through portable cold replay.
//! Native room work shares task+110 with BGM admission, so this does not prove
//! native map163 startup ordering or independence from that omitted task.
use super::*;
use crate::lycostate::LycoState;
use lycoris_core::sha256::Sha256;
use lycoris_engine::{
    bgm_control::{BgmControlSnapshot, BgmPhase, StampedBgmEffect},
    bgm_service::{
        BgmBarrierKind, BgmBatchAck, BgmBatchDisposition, BgmCommittedBatch, BgmCreditJournal,
        BgmCreditKind, BgmDispatch, BgmFrozenCut, BgmServicePort,
    },
    bgm_source::BgmOutputSpan,
    game_state::SeedSource,
    session::ReplayTranscript,
};
use lycoris_formats::evd::Script;
use lycoris_session_assets::SourceAssets;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

const MAP: u32 = 163;
const RUN_LIMIT: usize = 96;
const SCRIPT_HASH: &str = "e1e84db033b003a98880b98d20cecb00bf397bf24d34cfabd53c52f0c95518c6";
const MUSIC_HASH: &str = "17e1b2a9093e1a4e198e2c08ad254d1dc6a0110a53ec80a590b079f93c3b3cee";
const PREFIX_SCHEMA: &str = "playtest_bgm_source_pcm_v1";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn game_path() -> io::Result<PathBuf> {
    std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other(
                "original USA source required: set LYCORIS_USA_ISO or LYCORIS_GAME_PATH",
            )
        })
}

fn output_directory() -> io::Result<PathBuf> {
    let root = std::env::var_os("LYCORIS_APP_TEST_OUTPUT")
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other("LYCORIS_APP_TEST_OUTPUT is required for portable BGM fixtures")
        })?;
    let output = root.join(format!("playtest-bgm-source-{}", std::process::id()));
    std::fs::create_dir_all(&output)?;
    Ok(output)
}

fn request() -> io::Result<PlayRequest> {
    let game_path = game_path()?;
    let (mut assets, build, _) = SourceAssets::open(&game_path)?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_map_for_script(MAP, || false)?;
    let payload = assets
        .map_script(MAP, 0)?
        .ok_or_else(|| io::Error::other("map163/script0 is missing"))?;
    assert_eq!(payload.len(), 816);
    assert_eq!(Sha256::digest_hex(&payload), SCRIPT_HASH);
    let script = Script::parse(&payload, 1 << 20, 65_536)?;
    let set = script.instruction(0x110)?;
    let play = script.instruction(0x11c)?;
    let e0 = script.instruction(0x148)?;
    assert_eq!(set.header, 0x8000_0270);
    assert_eq!(set.operands, &[6, 0, 168, 97, 30, 0, 0, 0]);
    assert_eq!(play.header, 0x8000_0071);
    assert!(play.operands.is_empty());
    assert_eq!(e0.header, 0x8002_0078);
    assert!(e0.operands.is_empty());
    let prepared = assets
        .prepare_bgm_source(6)?
        .ok_or_else(|| io::Error::other("SourceAssets::open did not qualify retail music6"))?;
    prepared.validate()?;
    assert_eq!(prepared.descriptor.disk, 47);
    assert_eq!(prepared.descriptor.bytes, 2_555_904);
    assert_eq!(Sha256::digest_hex(prepared.work.input()), MUSIC_HASH);
    assert_eq!(prepared.work.checkpoint().full_returns, 0);
    assert!(!prepared.work.checkpoint().first_on);
    let pose = assets
        .map_stand_position(MAP, 1)?
        .filter(|pose| !pose.empty)
        .ok_or_else(|| io::Error::other("map163 authored stand1 is missing"))?;
    assert_eq!(pose.authored, [-43.0, -3.0, -302.0]);
    assert_eq!(pose.rotation, [0.0; 3]);
    let seed = crate::game::verification_field_seed(&mut assets, SeedSource::FreshR1, MAP, 1)?;
    let ready = seed
        .ready()
        .ok_or_else(|| io::Error::other("source field seed is not ready"))?;
    assert!(ready.state.config.startup_script().is_none());
    assert_eq!(ready.entry.active_map, Some(MAP));
    Ok(PlayRequest {
        game_path,
        file: MAP,
        script: 0,
        mode: 3,
        seed: 17,
        fast_seed: Some(17),
        current_character: 1,
        widescreen: false,
        world_clock_start_ticks: DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        session_seed: Some(seed),
        field_entry: Some(SeedSource::FreshR1),
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: None,
        message_auto_advance: false,
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
        preload_trigger_map: false,
        starting_map: Some(MAP),
        dialogue_mode: Default::default(),
        accuracy_preview: true,
    })
}

fn strict_e0_refusal(request: &PlayRequest) -> io::Result<Value> {
    let mut strict_request = request.clone();
    strict_request.accuracy_preview = false;
    let (mut strict, _) = start_session(&strict_request, || false)?;
    for _ in 0..3 {
        match strict.run() {
            Ok(outcome) => assert!(
                outcome.tick.0 < 3,
                "Strict unexpectedly admitted source Command78"
            ),
            Err(error) => {
                let fault = error
                    .get_ref()
                    .and_then(|inner| {
                        inner.downcast_ref::<lycoris_engine::accuracy::UnsupportedBehavior>()
                    })
                    .ok_or_else(|| {
                        io::Error::other(format!(
                            "source launch refused before its expected IN01: {error}"
                        ))
                    })?;
                assert_eq!(fault.finding, "IN01");
                assert_eq!(fault.tick, 3);
                assert_eq!(fault.opcode, Some(0x78));
                assert_eq!(fault.offset, Some(328));
                assert_eq!(fault.slot, Some(0));
                assert_eq!(fault.script, Some(0));
                assert_eq!(
                    fault.form,
                    "opcode 0x78 positional/stack admission has no native owner"
                );
                return Ok(json!({"finding": fault.finding, "tick": fault.tick,
                    "opcode": fault.opcode, "offset": fault.offset, "slot": fault.slot,
                    "script": fault.script, "production_reason": fault.form,
                    "actual_source_form": "Command78 argument2, no operands; unowned room/reverb request through gpRadiSound+E0",
                    "possible_bgm_admission_dependency": "omitted SetRoom/Main work shares task+110 with PlayMusic"}));
            }
        }
    }
    Err(io::Error::other(
        "Strict did not retain the source Command78 refusal",
    ))
}

fn preview_e0_omission(session: &PlaybackSession) -> Value {
    let command = session
        .interpreter()
        .trace()
        .iter()
        .find(|row| row.slot == 0 && row.script == 0 && row.offset == 328 && row.opcode == 0x78)
        .expect("ordinary map163 initializer must execute its actual Command78");
    assert_eq!(command.tick, 3);
    assert_eq!(command.argument, 2);
    assert_eq!(command.operand_count, 0);
    assert!(command.operands.is_empty());
    assert!(session.world().audio.unresolved_commands > 0);
    let diagnostics = session.diagnostics();
    assert!(
        diagnostics
            .iter()
            .any(|row| row.code == "script.command.unimplemented"
                && row.opcode == Some(0x78)
                && row.message.contains("byte 0x148"))
    );
    assert!(
        diagnostics
            .iter()
            .any(|row| row.code == "session.audio.positional" && row.opcode == Some(0x78))
    );
    let other_omissions: Vec<_> = diagnostics
        .iter()
        .filter(|row| {
            (row.code == "accuracy.preview.fallback" || row.code.starts_with("script.command."))
                && row.opcode != Some(0x78)
        })
        .collect();
    assert!(
        other_omissions.is_empty(),
        "additional source limitations need separate qualification: {other_omissions:?}"
    );
    json!({"accuracy_preview": true, "source_header": "0x80020078", "source_argument": 2,
        "source_operands": [], "unresolved_audio_commands": session.world().audio.unresolved_commands,
        "actual_source_form": "unowned room/reverb request; native argument&15 and later SetRoom/Main task are omitted",
        "possible_bgm_admission_dependency": "room-manager work shares task+110 with PlayMusic",
        "native_map_startup_order_qualified": false, "full_mix_qualified": false,
        "diagnostics": diagnostics})
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BatchRow {
    ee_tick: u64,
    service_serial: u64,
    control: BgmControlSnapshot,
    effects: Vec<StampedBgmEffect>,
    output: Vec<BgmOutputSpan>,
}

impl BatchRow {
    fn from_batch(batch: &BgmCommittedBatch) -> io::Result<Self> {
        for span in batch.output.iter() {
            span.validate()?;
            assert_eq!(hex(&span.source_hash()), MUSIC_HASH);
            assert_eq!(span.ee_tick, batch.ee_tick);
            assert_eq!(span.service_serial, batch.service_serial);
        }
        // Transport attachment generation is intentionally absent; source,
        // commands, service credits and PCM remain the canonical reference.
        Ok(Self {
            ee_tick: batch.ee_tick,
            service_serial: batch.service_serial,
            control: batch.control.clone(),
            effects: batch.effects.to_vec(),
            output: batch.output.to_vec(),
        })
    }
}

fn append(rows: &mut Vec<BatchRow>, batch: &BgmCommittedBatch) -> io::Result<()> {
    let row = BatchRow::from_batch(batch)?;
    let expected = rows.last().map_or(1, |last| last.service_serial + 1);
    if row.service_serial != expected {
        return Err(io::Error::other(format!(
            "source prefix skipped or duplicated a committed credit: expected {expected}, got {}",
            row.service_serial
        )));
    }
    rows.push(row);
    Ok(())
}

fn port(session: &PlaybackSession) -> io::Result<Arc<dyn BgmServicePort>> {
    session
        .bgm_service_port()
        .ok_or_else(|| io::Error::other("source field has no native BGM service"))
}

fn freeze(port: &Arc<dyn BgmServicePort>) -> io::Result<BgmFrozenCut> {
    let head = port.freeze(BgmBarrierKind::Hold)?;
    head.validate()?;
    Ok(head)
}

fn head_digest(head: &BgmFrozenCut) -> [u8; 32] {
    let mut sha = Sha256::new();
    head.fold_digest(&mut |word| sha.update(&word.to_le_bytes()));
    sha.finish()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Future {
    head: [u8; 32],
    decoder: [u8; 32],
    control: BgmControlSnapshot,
    full_returns: u64,
    first_on: bool,
    played_counter: u32,
    source_frames_read: u64,
    ring_read: u32,
    ring_write: u32,
    clock: lycoris_engine::bgm_service::BgmClockState,
}

fn future(head: &BgmFrozenCut) -> io::Result<Future> {
    let owner = head
        .work
        .current
        .as_ref()
        .ok_or_else(|| io::Error::other("source SAC owner is absent"))?;
    assert_eq!(owner.descriptor.music, 6);
    assert!(owner.fault.is_none());
    Ok(Future {
        head: head_digest(head),
        decoder: owner.checkpoint.digest(),
        control: head.control.clone(),
        full_returns: owner.checkpoint.full_returns,
        first_on: owner.checkpoint.first_on,
        played_counter: head.work.controls.played_counter,
        source_frames_read: owner.checkpoint.source_frames_read,
        ring_read: owner.checkpoint.ring_read,
        ring_write: owner.checkpoint.ring_write,
        clock: head.clock(),
    })
}

fn ordinary(session: &mut PlaybackSession, rows: &mut Vec<BatchRow>) -> io::Result<BgmFrozenCut> {
    let outcome = session.run()?;
    let batch = match &outcome.audio.bgm_dispatch {
        BgmDispatch::NativeCommitted(batch) => batch,
        _ => {
            return Err(io::Error::other(
                "actual field Run did not publish native BGM",
            ));
        }
    };
    append(rows, batch)?;
    let port = port(session)?;
    assert!(
        port.peek_batch()?.is_none(),
        "ordinary source batch must not also enter held outbox"
    );
    let head = freeze(&port)?;
    assert_eq!(head.cut.ee_tick, outcome.tick.0);
    port.resume(head.cut)?;
    Ok(head)
}

fn held(port: &Arc<dyn BgmServicePort>, rows: &mut Vec<BatchRow>) -> io::Result<BgmFrozenCut> {
    let before = freeze(port)?;
    let credit = before
        .clock()
        .next(BgmCreditKind::Held, before.cut.ee_tick)?;
    port.resume(before.cut)?;
    port.admit_credit(credit)?;
    let after = freeze(port)?;
    assert_eq!(after.cut.ee_tick, before.cut.ee_tick);
    assert_eq!(after.cut.accepted_credit, before.cut.accepted_credit + 1);
    assert_eq!(after.clock().iop_frame, before.clock().iop_frame + 1);
    let batch = port
        .peek_batch()?
        .ok_or_else(|| io::Error::other("held source credit produced no owned batch"))?;
    append(rows, &batch)?;
    port.ack_batch(BgmBatchAck {
        session_generation: batch.session_generation,
        service_serial: batch.service_serial,
        disposition: BgmBatchDisposition::Accepted,
    })?;
    assert!(port.peek_batch()?.is_none());
    port.resume(after.cut)?;
    Ok(after)
}

fn has_waveform(rows: &[BatchRow]) -> bool {
    rows.iter()
        .flat_map(|row| &row.output)
        .flat_map(|span| span.pcm.iter())
        .flatten()
        .any(|sample| *sample != 0)
}

fn pcm_report(rows: &[BatchRow]) -> Value {
    let mut sha = Sha256::new();
    let mut frames = 0usize;
    let mut span_count = 0usize;
    let mut first_span = None;
    let mut last_span = None;
    let mut source_origins = 0usize;
    for span in rows.iter().flat_map(|row| &row.output) {
        span_count += 1;
        frames += span.pcm.len();
        first_span.get_or_insert(span.span_serial);
        last_span = Some(span.span_serial);
        source_origins += span
            .provenance
            .iter()
            .filter(|origin| origin.origin.is_some())
            .count();
        for frame in span.pcm.iter() {
            sha.update(&frame[0].to_le_bytes());
            sha.update(&frame[1].to_le_bytes());
        }
    }
    json!({"schema": PREFIX_SCHEMA, "owner": "committed original SAC source output before endpoint",
        "credits": rows.len(), "frames": frames, "spans": span_count,
        "first_span": first_span, "last_span": last_span,
        "source_origins": source_origins, "pcm_sha256": sha.finish_hex(),
        "waveform": has_waveform(rows), "endpoint_history": false,
        "music6_source_sha256": MUSIC_HASH})
}

struct Saved {
    label: &'static str,
    path: PathBuf,
    transcript: ReplayTranscript,
    future: Future,
    prefix: Vec<BatchRow>,
    next: BatchRow,
    next_future: Future,
}

fn save_and_read_next(
    directory: &Path,
    label: &'static str,
    request: &PlayRequest,
    session: &mut PlaybackSession,
    rows: &mut Vec<BatchRow>,
) -> io::Result<Saved> {
    let port = port(session)?;
    let transcript = session.export_replay_transcript_checked()?;
    assert_eq!(
        transcript.version,
        lycoris_engine::session::REPLAY_TRANSCRIPT_VERSION
    );
    let head = freeze(&port)?;
    let expected = future(&head)?;
    let journal =
        BgmCreditJournal::from_spans(transcript.bgm_credits.clone(), transcript.target_tick)?;
    assert_eq!(journal.clock(), head.clock());
    assert_eq!(journal.clock().accepted_serial as usize, rows.len());
    assert!(
        transcript
            .bgm_credits
            .iter()
            .any(|span| span.kind == BgmCreditKind::Held)
    );
    let prefix = rows.clone();
    let path = directory.join(format!(
        "{label}-tick{}-credit{}.lycostate",
        transcript.target_tick, head.cut.accepted_credit
    ));
    let state = LycoState::capture(
        request,
        transcript.clone(),
        json!({
            "fixture": "executed FreshR1 seed placed at actual map163 stand1; original map163 initializer",
            "historical_wait13_caller_qualified": false, "map": MAP,
            "map_script0_sha256": SCRIPT_HASH, "source_pcm": pcm_report(&prefix),
            "preview_omission": preview_e0_omission(session),
            "frozen": {"head_sha256": hex(&expected.head), "decoder_sha256": hex(&expected.decoder),
                "returns": expected.full_returns, "first_on": expected.first_on,
                "played_counter": expected.played_counter, "ring_read": expected.ring_read,
                "ring_write": expected.ring_write, "ee_tick": expected.clock.ee_tick,
                "accepted_credit": expected.clock.accepted_serial, "iop_frame": expected.clock.iop_frame},
        }),
    )?;
    LycoState::write(&path, &state)?;
    session.resume_bgm_after_export()?;
    let next_head = held(&port, rows)?;
    let next = rows
        .last()
        .cloned()
        .ok_or_else(|| io::Error::other("next credit was not recorded"))?;
    assert_eq!(
        next.ee_tick, transcript.target_tick,
        "next DMA read must preserve the saved held EE tick"
    );
    assert_eq!(next.service_serial, expected.clock.accepted_serial + 1);
    assert!(
        !next.output.is_empty(),
        "the held continuation must own its actual DMA output"
    );
    let next_future = future(&next_head)?;
    Ok(Saved {
        label,
        path,
        transcript,
        future: expected,
        prefix,
        next,
        next_future,
    })
}

#[test]
#[ignore = "requires original USA source and LYCORIS_APP_TEST_OUTPUT; opt-in portable BGM acceptance"]
fn source_bgm_lycostate_cold_reconstructs_every_prefix_span_then_next_held_dma() -> io::Result<()> {
    let directory = output_directory()?;
    let request = request()?;
    let strict_refusal = strict_e0_refusal(&request)?;
    std::fs::write(
        directory.join("strict-command78-refusal.json"),
        serde_json::to_vec_pretty(&strict_refusal)?,
    )?;
    let (mut original, facts) = start_session(&request, || false)?;
    assert_eq!(facts.build, GameBuild::Usa);
    assert!(original.is_field());
    assert!(original.world().audio.native_bgm.is_some());
    let original_port = port(&original)?;
    let mut rows = Vec::new();
    let mut eleven = None;
    for _ in 0..RUN_LIMIT {
        let head = ordinary(&mut original, &mut rows)?;
        if head
            .work
            .current
            .as_ref()
            .is_some_and(|owner| owner.checkpoint.full_returns == 11)
        {
            eleven = Some(head);
            break;
        }
    }
    let eleven = eleven.ok_or_else(|| {
        io::Error::other("original map163 never reached exactly eleven source returns")
    })?;
    assert!(!eleven.work.current.as_ref().unwrap().checkpoint.first_on);
    assert_eq!(eleven.work.controls.played_counter, 0);
    let ee_tick = original.tick();
    let twelve = held(&original_port, &mut rows)?;
    assert_eq!(original.tick(), ee_tick);
    assert_eq!(
        twelve
            .work
            .current
            .as_ref()
            .unwrap()
            .checkpoint
            .full_returns,
        12
    );
    assert!(twelve.work.current.as_ref().unwrap().checkpoint.first_on);
    assert_eq!(twelve.work.controls.played_counter, 0);
    assert_eq!(
        twelve.control, eleven.control,
        "held return cannot execute EE Sound"
    );
    let first = save_and_read_next(
        &directory,
        "twelve-full-returns-held",
        &request,
        &mut original,
        &mut rows,
    )?;
    assert_eq!(
        first.next_future.played_counter, 1,
        "only the later IOP wake sees first-on"
    );
    assert_eq!(first.next_future.control.manager.published_played, 0);
    let mut active_wave = false;
    for _ in 0..RUN_LIMIT {
        let head = ordinary(&mut original, &mut rows)?;
        if head.control.phase == BgmPhase::Idle
            && head.control.active_bank == 0
            && has_waveform(&rows)
        {
            active_wave = true;
            break;
        }
    }
    assert!(
        active_wave,
        "actual source waveform and completed EE publication were never observed"
    );
    let mature_before = freeze(&original_port)?;
    original_port.resume(mature_before.cut)?;
    for _ in 0..3 {
        held(&original_port, &mut rows)?;
    }
    let mature = save_and_read_next(
        &directory,
        "source-waveform-held",
        &request,
        &mut original,
        &mut rows,
    )?;
    assert!(mature.future.full_returns >= 12);
    assert!(mature.future.played_counter > 0);
    assert!(mature.future.control.manager.published_played > 0);
    assert!(has_waveform(&mature.prefix));
    // No original mutable source/provider survives to answer cold reconstruction.
    drop(original_port);
    drop(original);
    for saved in [first, mature] {
        let state = LycoState::read(&saved.path)?;
        assert_eq!(state.saved_tick(), saved.transcript.target_tick);
        assert_eq!(state.saved_digest(), saved.transcript.target_digest);
        assert_eq!(state.media()["source_pcm"], pcm_report(&saved.prefix));
        let (restored_request, build) = state.restore_request(Some(&request.game_path))?;
        assert_eq!(build, GameBuild::Usa);
        assert_eq!(restored_request.field_entry, Some(SeedSource::FreshR1));
        assert_eq!(restored_request.starting_map, Some(MAP));
        assert!(
            restored_request.accuracy_preview,
            "cold replay must preserve the explicit source omission policy"
        );
        let (mut cold, _) = start_session(&restored_request, || false)?;
        let observed = Arc::new(Mutex::new(Vec::<BatchRow>::new()));
        let observer_rows = Arc::clone(&observed);
        cold.set_bgm_reconstruction_sink(Some(Arc::new(move |batch| {
            let mut rows = observer_rows
                .lock()
                .map_err(|_| io::Error::other("source prefix observer poisoned"))?;
            append(&mut rows, batch)
        })));
        cold.install_replay_transcript(state.transcript()?)?;
        while cold.replay_transcript_target().is_some() {
            cold.replay_transcript_step()?;
        }
        let cold_port = port(&cold)?;
        let rebuilt = freeze(&cold_port)?;
        assert_eq!(
            future(&rebuilt)?,
            saved.future,
            "{} cold source head differs",
            saved.label
        );
        assert_eq!(
            *observed.lock().unwrap(),
            saved.prefix,
            "{} omitted or changed a complete source prefix span",
            saved.label
        );
        let retained_omission = preview_e0_omission(&cold);
        let checked = cold.export_replay_transcript_checked()?;
        assert_eq!(checked.target_digest, state.saved_digest());
        assert_eq!(checked.bgm_credits, saved.transcript.bgm_credits);
        assert!(
            cold_port.peek_batch()?.is_none(),
            "through-cut source output must already be consumed"
        );
        cold.set_bgm_reconstruction_sink(None);
        cold.resume_bgm_after_export()?;
        // Continue from the canonical source future. No endpoint tail or saved
        // audio history is appended to this next fresh native DMA credit.
        let mut continuation = saved.prefix.clone();
        let next = held(&cold_port, &mut continuation)?;
        assert_eq!(
            continuation.last().unwrap(),
            &saved.next,
            "{} next actual source DMA output differs",
            saved.label
        );
        assert_eq!(future(&next)?, saved.next_future);
        assert_eq!(next.cut.ee_tick, state.saved_tick());
        let receipt = json!({"label": saved.label, "portable_state": saved.path,
            "source_prefix": pcm_report(&saved.prefix), "future_sha256": hex(&saved.future.head),
            "next_future_sha256": hex(&saved.next_future.head),
            "next_pcm": pcm_report(std::slice::from_ref(&saved.next)),
            "saved_tick": state.saved_tick(), "saved_digest": state.saved_digest(),
            "production_codec": true, "complete_prefix_equal": true, "next_dma_equal": true,
            "historical_wait13_caller_qualified": false, "full_mix_qualified": false,
            "strict_command78_refusal": strict_refusal, "preview_omission": retained_omission});
        std::fs::write(
            directory.join(format!("{}-cold-source-receipt.json", saved.label)),
            serde_json::to_vec_pretty(&receipt)?,
        )?;
    }
    Ok(())
}
