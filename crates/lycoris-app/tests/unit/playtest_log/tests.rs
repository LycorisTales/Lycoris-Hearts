use super::*;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let base = workspace.join("target").join("playtest-log-tests");
        fs::create_dir_all(&base)?;
        let root = base.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root)?;
        Ok(Self(fs::canonicalize(root)?))
    }

    fn recorder(&self) -> io::Result<Recorder> {
        Recorder::start_with_archive(&self.0, false)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn barrier(recorder: &Recorder) {
    let (sender, receiver) = mpsc::sync_channel(1);
    recorder.sender.send(Command::Barrier(sender)).unwrap();
    receiver.recv_timeout(Duration::from_secs(10)).unwrap();
}

fn report(directory: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(directory.join("session.json")).unwrap()).unwrap()
}

fn preview(code: &str, reason: &str, count: u64, tick: u64, map: u32, opcode: u8) -> String {
    format!(
        "accuracy limitation mode=preview code={code} tick={tick} map=Some({map}) opcode=Some({opcode}) offset=Some(28) slot=Some(2) script=Some(17) count={count} reason={reason} continuation=omit unsupported output qualification=preview-fallback-not-engine-accurate"
    )
}

fn fixture_state(path: &Path, request: &CaptureRequest, tick: u64) -> io::Result<()> {
    let digest = "00".repeat(32);
    let mut boundary = request.requested_context.clone();
    boundary.tick = Some(tick);
    if boundary.map.is_some() {
        boundary.map_tick = Some(tick);
    }
    let value = serde_json::json!({
        "format_version": 1,
        "application_build": crate::lycostate::executable_identity()?,
        "source": { "build": "Debug", "revision": "journal-fixture", "fingerprint": null, "original_hint": path.parent().unwrap(), "leaf_hint": null },
        "launch": {
            "file": 650, "script": 1, "mode": 1, "seed": 2,
            "accuracy_preview": true, "current_character": 1,
            "widescreen": false, "world_clock_start_ticks": 0,
            "window_capture_holds": [], "preload_trigger_map": false,
            "session_seed": { "kind": "none" }, "debug_block": false,
            "player_attached": true, "message_auto_advance": false, "dual_voice_wait": false
        },
        "transcript": {
            "version": lycoris_engine::session::REPLAY_TRANSCRIPT_VERSION,
            "generation": 7, "target_tick": tick, "target_digest": digest,
            "initial_config_flags": [], "boundaries": []
        },
        "media": { "playtest_capture": { "request_id": request.id, "tick": tick, "digest": digest, "displayed_map": 144, "timing": "next_safe_boundary", "boundary_context": boundary, "generation": 7, "epoch": boundary.playback_epoch } },
        "saved_tick": tick, "saved_digest": digest
    });
    let state: crate::lycostate::LycoState =
        serde_json::from_value(value).map_err(io::Error::other)?;
    crate::lycostate::LycoState::write(path, &state)
}

#[test]
fn sparse_counts_are_lower_bounds_and_semantic_operands_distinguish_issues() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let recorder = fixture.recorder()?;
    let reason = "unowned loading mask 0x0020";
    for (count, tick) in [(1, 10), (2, 20), (4, 40)] {
        recorder.record(&preview("SC17", reason, count, tick, 144, 3));
    }
    recorder.record(&preview("SC17", reason, 1, 41, 145, 3));
    recorder.record(&preview(
        "SC17",
        "unowned loading mask 0x0040",
        1,
        42,
        145,
        3,
    ));
    recorder.record(&preview("SC17", reason, 1, 43, 145, 0x79));
    recorder.record(&preview("TEST_FIXTURE", "fixture", 1, 44, 145, 3));
    recorder.record("run failed: unavailable archive");
    barrier(&recorder);
    let status = recorder.status().unwrap();
    assert_eq!(
        (
            status.unique_issues,
            status.new_issues,
            status.pending_captures
        ),
        (3, 3, 1)
    );
    let capture = recorder.take_capture_request().unwrap();
    assert_eq!(capture.kind, CaptureKind::Issue);
    assert_eq!(
        capture.issue_ids.len(),
        3,
        "nearby new issues share one bounded capture"
    );
    let directory = recorder.stop()?;
    let report = report(&directory);
    assert_eq!(report["finalized"], true);
    assert_eq!(report["filtered_fixture_diagnostics"], 1);
    assert_eq!(report["auxiliary"].as_array().unwrap().len(), 1);
    let issues = report["issues"].as_object().unwrap();
    let matching = issues
        .values()
        .find(|issue| issue["identity"]["reason"] == reason && issue["identity"]["opcode"] == 3)
        .unwrap();
    assert_eq!(matching["diagnostic_messages"], 4);
    assert_eq!(
        matching["reported_occurrence_lower_bound"], 5,
        "4 in map 144 plus at least 1 in map 145, not 1+2+4"
    );
    assert_eq!(matching["first"]["context"]["tick"], 10);
    assert_eq!(matching["last"]["context"]["map"], 145);
    assert_eq!(matching["last"]["context"]["script"], 17);
    assert_eq!(
        matching["last"]["context"]["qualification"],
        "preview-fallback-not-engine-accurate"
    );
    assert_eq!(report["captures"][0]["status"], "failed");
    Ok(())
}

#[test]
fn strict_and_preview_share_semantics_but_keep_mode_and_audio_operands() {
    let strict = parse_diagnostic("accuracy pause: accuracy stop [SC17] tick 13 opcode 0x03 offset 0x1c slot 2 script 17: unowned loading mask 0x0020").unwrap();
    let preview = parse_diagnostic(&preview(
        "SC17",
        "unowned loading mask 0x0020",
        4,
        99,
        144,
        3,
    ))
    .unwrap();
    assert_eq!(
        strict.identity.fingerprint(),
        preview.identity.fingerprint()
    );
    assert_eq!(strict.context.mode, "strict");
    assert_eq!(strict.context.offset, Some(28));
    assert_eq!(strict.context.script, Some(17));
    assert_eq!(
        semantic_reason("audio block tick 123: channel 2 mask 4"),
        semantic_reason("audio block tick 999: channel 2 mask 4")
    );
    assert_ne!(
        semantic_reason("audio block tick 123: channel 2 mask 4"),
        semantic_reason("audio block tick 123: channel 3 mask 4")
    );
    assert_ne!(
        semantic_reason("condition operand 123"),
        semantic_reason("condition operand 999")
    );
    let recovery = parse_diagnostic("mode=preview code=WG10 tick=500 map=Some(144) operation=battle-transition sequence=7 action=reconstruct the current field from live persistent state").unwrap();
    assert_eq!(recovery.identity.finding, "WG10");
    assert_eq!(recovery.context.tick, Some(500));
    assert_eq!(recovery.context.map, Some(144));
}

#[test]
fn completion_validates_real_states_records_metadata_and_rejects_invalid_bytes() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let recorder = fixture.recorder()?;
    recorder.record(&preview("SC17", "unowned camera operand 6", 1, 19, 144, 3));
    barrier(&recorder);
    let request = recorder.take_capture_request().unwrap();
    fixture_state(&request.path, &request, 20)?;
    assert!(recorder.complete_capture(&request, Ok(())));
    barrier(&recorder);
    assert_eq!(recorder.status().unwrap().captures, 1);
    assert!(recorder.request_capture(CaptureKind::Manual, "visible problem"));
    barrier(&recorder);
    let invalid = recorder.take_capture_request().unwrap();
    fs::write(&invalid.path, b"not a state")?;
    assert!(recorder.complete_capture(&invalid, Ok(())));
    barrier(&recorder);
    assert!(
        invalid.path.exists(),
        "a failed destination may predate the writer and must be preserved"
    );
    let directory = recorder.stop()?;
    let report = report(&directory);
    let issue = report["issues"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert_eq!(issue["first"]["context"]["tick"], 19);
    assert_eq!(issue["evidence"]["saved_tick"], 20);
    assert_eq!(issue["evidence"]["saved_digest"], "00".repeat(32));
    assert_eq!(issue["evidence"]["capture_metadata"]["displayed_map"], 144);
    assert_eq!(issue["evidence"]["timing"], CAPTURE_TIMING);
    assert_eq!(report["captures"][1]["status"], "failed");
    assert!(
        report["captures"][1]["error"]
            .as_str()
            .unwrap()
            .contains("magic")
    );
    assert!(
        report["captures"][0]["evidence"]["sha256"]
            .as_str()
            .unwrap()
            .len()
            == 64
    );
    Ok(())
}

#[test]
fn catalog_needs_usable_evidence_and_reopens_resolved_cases() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let message = preview("SC17", "unowned camera operand 6", 1, 19, 144, 3);
    let diagnostic = parse_diagnostic(&message).unwrap();
    let id = diagnostic.identity.fingerprint();
    let first = fixture.recorder()?;
    first.record(&message);
    barrier(&first);
    first.stop()?;
    let second = fixture.recorder()?;
    second.record(&message);
    barrier(&second);
    assert_eq!(second.status().unwrap().new_issues, 0);
    assert!(
        second.take_capture_request().is_some(),
        "catalog-only issue needs useful state evidence"
    );
    second.stop()?;

    // Model a previously verified historical capture: its recorded file hash
    // and matching preserved executable remain the cross-build integrity proof.
    let mut catalog = load_catalog(&fixture.0.join("known-issues-v2.json"))?;
    let previous = fixture.0.join("sessions").join("session-historical");
    fs::create_dir_all(previous.join("captures"))?;
    let state = previous
        .join("captures")
        .join("capture-0001-issue.lycostate");
    fs::write(&state, b"previously validated historical capture")?;
    let exe_bytes = b"historical executable fixture";
    let hash = Sha256::digest_hex(exe_bytes);
    let archive = fixture.0.join("builds").join(&hash);
    fs::create_dir_all(&archive)?;
    fs::write(archive.join("lycoris-game.exe"), exe_bytes)?;
    catalog.issues.get_mut(&id).unwrap().evidence = Some(Evidence {
        path: state.clone(),
        bytes: ordinary_file(&state)?.len(),
        sha256: hash_file(&state)?,
        application_identity: format!("{}:{hash}", env!("CARGO_PKG_VERSION")),
        saved_tick: 20,
        saved_digest: "00".repeat(32),
        source_hint: fixture.0.clone(),
        source_fingerprint: None,
        timing: CAPTURE_TIMING.into(),
        capture_metadata: None,
    });
    atomic_json(&fixture.0.join("known-issues-v2.json"), &catalog)?;
    let known = fixture.recorder()?;
    known.record(&message);
    barrier(&known);
    assert!(
        known.take_capture_request().is_none(),
        "unchanged usable evidence suppresses duplicate full captures"
    );
    known.record(&preview("SC17", "unowned camera operand 4", 1, 20, 144, 3));
    barrier(&known);
    assert!(
        known.take_capture_request().is_some(),
        "same finding with a new operand remains a new issue"
    );
    known.stop()?;

    let mut catalog = load_catalog(&fixture.0.join("known-issues-v2.json"))?;
    catalog.issues.get_mut(&id).unwrap().resolved = true;
    atomic_json(&fixture.0.join("known-issues-v2.json"), &catalog)?;
    let reopened = fixture.recorder()?;
    reopened.record(&message);
    barrier(&reopened);
    assert_eq!(reopened.status().unwrap().new_issues, 1);
    assert!(reopened.take_capture_request().is_some());
    let directory = reopened.stop()?;
    assert_eq!(report(&directory)["issues"][&id]["reopened"], true);
    let catalog = load_catalog(&fixture.0.join("known-issues-v2.json"))?;
    assert!(!catalog.issues[&id].resolved);
    assert_eq!(catalog.issues[&id].reopened_count, 1);
    Ok(())
}

#[test]
fn missing_or_corrupt_evidence_and_replay_executable_do_not_suppress_capture() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let session = fixture
        .0
        .join("sessions")
        .join("session-old")
        .join("captures");
    fs::create_dir_all(&session)?;
    let state = session.join("capture-0001-issue.lycostate");
    fs::write(&state, b"stored capture")?;
    let hash = Sha256::digest_hex(b"replay build");
    let archive = fixture
        .0
        .join("builds")
        .join(&hash)
        .join("lycoris-game.exe");
    fs::create_dir_all(archive.parent().unwrap())?;
    fs::write(&archive, b"replay build")?;
    let evidence = Evidence {
        path: state.clone(),
        bytes: ordinary_file(&state)?.len(),
        sha256: hash_file(&state)?,
        application_identity: format!("0.1.0:{hash}"),
        saved_tick: 1,
        saved_digest: "00".repeat(32),
        source_hint: fixture.0.clone(),
        source_fingerprint: None,
        timing: CAPTURE_TIMING.into(),
        capture_metadata: None,
    };
    assert!(usable_evidence(&fixture.0, &evidence));
    fs::write(&archive, b"wrong build!")?;
    assert!(!usable_evidence(&fixture.0, &evidence));
    fs::write(&archive, b"replay build")?;
    fs::write(&state, b"broken capture")?;
    assert!(!usable_evidence(&fixture.0, &evidence));
    fs::remove_file(&state)?;
    assert!(!usable_evidence(&fixture.0, &evidence));
    Ok(())
}

#[test]
fn queues_auxiliary_retention_and_oversized_messages_are_bounded() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let recorder = fixture.recorder()?;
    for index in 0..MAX_AUXILIARY + 3 {
        recorder.record(&format!("run failed: auxiliary {index}"));
    }
    recorder.record(&format!(
        "{}{}",
        preview("SC17", "a", 1, 1, 144, 3),
        "x".repeat(MAX_MESSAGE_BYTES)
    ));
    for _ in 0..MAX_PENDING + 3 {
        assert!(recorder.request_capture(CaptureKind::Manual, "same pending mark"));
    }
    barrier(&recorder);
    assert_eq!(
        recorder.status().unwrap().pending_captures,
        MAX_PENDING - 1,
        "each manual mark has its own admission; a checkpoint queue slot is reserved"
    );
    assert!(recorder.request_capture(CaptureKind::Manual, "different marked tick"));
    barrier(&recorder);
    assert_eq!(
        recorder.status().unwrap().pending_captures,
        MAX_PENDING - 1,
        "full state admission keeps every distinct durable mark"
    );
    let directory = recorder.stop()?;
    let report = report(&directory);
    assert_eq!(
        report["issues"].as_object().unwrap().len(),
        0,
        "truncated diagnostics must not create ambiguous fingerprints"
    );
    assert_eq!(report["auxiliary"].as_array().unwrap().len(), MAX_AUXILIARY);
    assert_eq!(report["auxiliary_discarded"], 4);
    assert_eq!(
        report["auxiliary"].as_array().unwrap().last().unwrap()["truncated"],
        true
    );
    assert!(
        report["auxiliary"].as_array().unwrap().last().unwrap()["message"]
            .as_str()
            .unwrap()
            .len()
            <= MAX_MESSAGE_BYTES
    );

    // Exercise producer overflow deterministically with an owned bounded queue,
    // rather than racing the global recorder or changing process environment.
    let (sender, _receiver) = mpsc::sync_channel(1);
    let shared = Arc::new(Shared {
        started: Instant::now(),
        status: Mutex::new(Status {
            session_dir: fixture.0.clone(),
            elapsed: Duration::ZERO,
            unique_issues: 0,
            new_issues: 0,
            captures: 0,
            historical_captures: 0,
            capture_attempts: 0,
            manual_marks: 0,
            event_overflow: 0,
            capture_bytes: 0,
            pending_captures: 0,
            dropped_diagnostics: 0,
            last_error: None,
        }),
        requests: Mutex::new(VecDeque::new()),
        dropped: AtomicU64::new(0),
        boundary: Mutex::new(BoundaryContext::default()),
        events: Mutex::new(VecDeque::new()),
        event_overflow: AtomicU64::new(0),
        next_mark: AtomicU64::new(1),
        screenshot_bytes: AtomicU64::new(0),
        unfinished_manual_marks: AtomicU64::new(0),
        clock_ms: Mutex::new(None),
    });
    let recorder = Recorder {
        sender,
        shared,
        worker: None,
        session_dir: fixture.0.clone(),
    };
    recorder.record("first");
    recorder.record("second");
    assert_eq!(recorder.status().unwrap().dropped_diagnostics, 1);
    Ok(())
}

#[test]
fn atomic_reports_replace_existing_files_without_leftover_temporaries() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let path = fixture.0.join("report.json");
    atomic_json(&path, &serde_json::json!({"revision": 1}))?;
    atomic_json(&path, &serde_json::json!({"revision": 2}))?;
    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(&path)?).map_err(io::Error::other)?;
    assert_eq!(value["revision"], 2);
    assert_eq!(fs::read_dir(&fixture.0)?.count(), 1);
    let temporary = fixture
        .0
        .join(format!(".report.json.{}.tmp", std::process::id()));
    fs::write(&temporary, b"preexisting temporary")?;
    assert!(atomic_json(&path, &serde_json::json!({"revision": 3})).is_err());
    assert_eq!(fs::read(&temporary)?, b"preexisting temporary");
    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(&path)?).map_err(io::Error::other)?;
    assert_eq!(value["revision"], 2);
    Ok(())
}

#[test]
fn corrupt_catalog_is_preserved_and_root_lock_excludes_other_recorders() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let catalog = fixture.0.join("known-issues.json");
    fs::write(&catalog, b"catalog needing repair")?;
    assert!(fixture.recorder().is_err());
    assert_eq!(fs::read(&catalog)?, b"catalog needing repair");
    fs::remove_file(&catalog)?;
    let recorder = fixture.recorder()?;
    assert!(
        fixture.recorder().is_err(),
        "concurrent recorder cannot replace catalog or spend the same root budget"
    );
    recorder.stop()?;
    fixture.recorder()?.stop()?;
    Ok(())
}

fn isolated_shared(started: Instant) -> Arc<Shared> {
    Arc::new(Shared {
        started,
        status: Mutex::new(Status {
            session_dir: PathBuf::new(),
            elapsed: Duration::ZERO,
            unique_issues: 0,
            new_issues: 0,
            captures: 0,
            historical_captures: 0,
            capture_attempts: 0,
            manual_marks: 0,
            event_overflow: 0,
            capture_bytes: 0,
            pending_captures: 0,
            dropped_diagnostics: 0,
            last_error: None,
        }),
        requests: Mutex::new(VecDeque::new()),
        dropped: AtomicU64::new(0),
        boundary: Mutex::new(BoundaryContext::default()),
        events: Mutex::new(VecDeque::new()),
        event_overflow: AtomicU64::new(0),
        next_mark: AtomicU64::new(1),
        screenshot_bytes: AtomicU64::new(0),
        unfinished_manual_marks: AtomicU64::new(0),
        clock_ms: Mutex::new(None),
    })
}

fn take_request(journal: &Journal) -> CaptureRequest {
    journal.shared.requests.lock().unwrap().pop_front().unwrap()
}

fn complete_valid_state(
    journal: &mut Journal,
    request: &CaptureRequest,
    tick: u64,
) -> io::Result<()> {
    fixture_state(&request.path, request, tick)?;
    let mut boundary = request.requested_context.clone();
    boundary.tick = Some(tick);
    if boundary.map.is_some() {
        boundary.map_tick = Some(tick);
    }
    journal.complete_at(request.id, &request.path, Ok(()), boundary);
    assert_eq!(
        journal
            .report
            .captures
            .iter()
            .find(|capture| capture.id == request.id)
            .unwrap()
            .status,
        "saved"
    );
    Ok(())
}

#[test]
fn actual_playtest_surviving_reports_coalesce_108_forms_into_17_without_losing_raw_context()
-> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    let fixture_data: serde_json::Value =
        serde_json::from_str(include_str!("playtest1-surviving.json")).map_err(io::Error::other)?;
    let cases = fixture_data["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 108);
    let mut raw_forms = std::collections::BTreeSet::new();
    let mut observations = 0;
    // The source report retained first/last messages, not a complete 378-message
    // stream. Replay precisely those surviving messages in their elapsed order.
    let mut messages = Vec::new();
    for case in cases {
        raw_forms.insert(case["identity"]["reason"].as_str().unwrap().to_owned());
        messages.push((
            case["first"]["elapsed_ms"].as_u64().unwrap(),
            case["first"]["message"].as_str().unwrap().to_owned(),
        ));
        if case["last"] != case["first"] {
            messages.push((
                case["last"]["elapsed_ms"].as_u64().unwrap(),
                case["last"]["message"].as_str().unwrap().to_owned(),
            ));
        }
    }
    messages.sort_by_key(|(elapsed, _)| *elapsed);
    for (_, message) in messages {
        journal.record_message(message, false);
        observations += 1;
    }
    assert_eq!(journal.issues.len(), 17);
    let forms: std::collections::BTreeSet<_> = journal
        .issues
        .values()
        .flat_map(|issue| issue.report.raw_forms.values().cloned())
        .collect();
    assert_eq!(forms, raw_forms);
    assert_eq!(
        journal
            .issues
            .values()
            .map(|issue| issue.report.diagnostic_messages)
            .sum::<u64>(),
        observations
    );
    assert_eq!(journal.report.diagnostic_journal_dropped, 0);
    let ledger = fs::read_to_string(fixture.0.join(&journal.report.diagnostic_journal))?;
    assert_eq!(ledger.lines().count() as u64, observations);
    let mut codes = BTreeMap::new();
    for issue in journal.issues.values() {
        *codes
            .entry(issue.report.identity.finding.as_str())
            .or_insert(0usize) += 1;
    }
    assert_eq!(
        codes,
        BTreeMap::from([
            ("AM02", 1),
            ("CB10c", 3),
            ("CB10d", 2),
            ("FL02", 1),
            ("LC01", 2),
            ("MA01", 2),
            ("MA07", 1),
            ("SC12", 1),
            ("SC17", 4)
        ])
    );
    Ok(())
}

#[test]
fn semantic_coalescing_keeps_independent_producers_resets_and_runtime_epochs() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    let reason_a = "life controller actor ActorId { index: 3, generation: 1 } condition 1 type 6 flags 0x0080 target 0x00090fad has an unowned predicate";
    let reason_b = reason_a.replace("generation: 1", "generation: 2");
    let epoch = BoundaryContext {
        runtime_epoch: Some(1),
        playback_epoch: Some(7),
        ..BoundaryContext::default()
    };
    for (reason, count, tick) in [
        (reason_a, 1, 10),
        (reason_a, 2, 11),
        (reason_a, 4, 12),
        (reason_b.as_str(), 1, 13),
        (reason_a, 1, 14),
        (reason_b.as_str(), 2, 15),
    ] {
        journal.record_message_at(
            preview("LC01", reason, count, tick, 740, 3),
            false,
            epoch.clone(),
        );
    }
    journal.record_message_at(
        preview("LC01", reason_a, 1, 1, 740, 3),
        false,
        BoundaryContext {
            runtime_epoch: Some(2),
            ..epoch
        },
    );
    let issue = journal.issues.values().next().unwrap();
    assert_eq!(journal.issues.len(), 1);
    assert_eq!(issue.report.reported_occurrence_lower_bound, 8);
    assert_eq!(issue.report.counter_resets_observed, 1);
    assert_eq!(issue.report.producer_counters.len(), 3);
    assert!(
        issue
            .report
            .contexts
            .iter()
            .any(|context| context.actor_generation == Some(2))
    );
    assert_eq!(issue.report.last.context.runtime_epoch, Some(2));
    let other = parse_diagnostic(&preview(
        "LC01",
        &reason_b.replace("0x00090fad", "0x00000fad"),
        1,
        1,
        740,
        3,
    ))
    .unwrap();
    assert_ne!(other.identity.fingerprint(), issue.report.id);
    let voice = |alias: u64| {
        format!(
            "live dialogue voice alias {alias} was stopped logically, but the voice playback schedule received no stop type se(2, 6) fade"
        )
    };
    journal.record_message(preview("MA07", &voice(100), 1, 20, 393, 0), false);
    journal.record_message(preview("MA07", &voice(101), 1, 21, 393, 0), false);
    let voice_issue = journal
        .issues
        .values()
        .find(|issue| issue.report.identity.finding == "MA07")
        .unwrap();
    assert_eq!(voice_issue.report.reported_occurrence_lower_bound, 2);
    assert_eq!(voice_issue.report.producer_counters.len(), 2);
    assert_eq!(voice_issue.report.contexts[1].voice_alias, Some(101));
    Ok(())
}

#[test]
fn completed_automatic_pool_cannot_consume_reserved_manual_state_or_checkpoint_capacity()
-> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    for index in 0..MAX_AUTOMATIC_CAPTURES {
        assert!(
            journal
                .queue_capture(
                    CaptureKind::Issue,
                    format!("validated automatic issue {index}"),
                    Vec::new()
                )
                .is_some()
        );
        let request = take_request(&journal);
        complete_valid_state(&mut journal, &request, index as u64)?;
    }
    assert!(
        journal
            .queue_capture(
                CaptureKind::Issue,
                "automatic pool exhausted".into(),
                Vec::new()
            )
            .is_none()
    );
    journal.manual_mark(
        1,
        "late manual moment".into(),
        BoundaryContext::default(),
        2_000_000,
        1,
    );
    let request = take_request(&journal);
    assert_eq!(request.kind, CaptureKind::Manual);
    assert_eq!(request.manual_mark_id, Some(1));
    assert!(
        journal.mark_path(1).exists(),
        "manual record precedes state admission"
    );
    complete_valid_state(&mut journal, &request, 5000)?;
    assert_eq!(journal.load_mark(1).unwrap().state_status, "saved");
    assert!(
        journal
            .queue_capture(
                CaptureKind::Periodic,
                "reserved rolling checkpoint".into(),
                Vec::new()
            )
            .is_some()
    );
    let checkpoint = take_request(&journal);
    complete_valid_state(&mut journal, &checkpoint, 5100)?;
    let events = journal.shared.events.lock().unwrap();
    let durable = events
        .iter()
        .position(|event| matches!(event, RecorderEvent::ManualMarkDurable { mark_id: 1, .. }))
        .unwrap();
    let admitted = events
        .iter()
        .position(|event| {
            matches!(
                event,
                RecorderEvent::CaptureAdmitted {
                    manual_mark_id: Some(1),
                    ..
                }
            )
        })
        .unwrap();
    assert!(durable < admitted);
    Ok(())
}

#[test]
fn more_than_64_completed_checkpoint_cycles_keep_recording_and_bounded_history() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let shared = isolated_shared(Instant::now());
    let mut journal = Journal::new(&fixture.0, shared.clone(), false)?;
    for cycle in 0..90 {
        *shared.clock_ms.lock().unwrap() = Some(cycle * 120_000);
        assert!(
            journal
                .queue_capture_at(
                    CaptureKind::Periodic,
                    "simulated two-minute checkpoint".into(),
                    Vec::new(),
                    None,
                    BoundaryContext::default(),
                    cycle * 120_000
                )
                .is_some()
        );
        let request = take_request(&journal);
        complete_valid_state(&mut journal, &request, cycle * 100)?;
        assert!(journal.report.captures.len() <= MAX_ATTEMPTS);
        assert!(journal.report.retained_state_bytes <= STATE_BUDGET);
    }
    journal.publish_status();
    let status = shared.status.lock().unwrap();
    assert_eq!(status.captures, MAX_ROLLING_CHECKPOINTS);
    assert_eq!(status.historical_captures, 90);
    assert_eq!(status.capture_attempts, 90);
    assert_eq!(
        journal.report.capture_history_discarded,
        90 - MAX_ATTEMPTS as u64
    );
    assert!(shared.elapsed_ms() >= 30 * 60 * 1000);
    let retained = fs::read_dir(journal.report.session_dir.join("captures"))?.count();
    assert_eq!(retained, MAX_ROLLING_CHECKPOINTS);
    Ok(())
}

#[test]
fn referenced_checkpoint_survives_rotation_and_new_epochs_do_not_inherit_it() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let shared = isolated_shared(Instant::now());
    let epoch_one = BoundaryContext {
        runtime_epoch: Some(1),
        playback_epoch: Some(3),
        tick: Some(10),
        map: Some(754),
        map_tick: Some(10),
        ..BoundaryContext::default()
    };
    *shared.boundary.lock().unwrap() = epoch_one.clone();
    let mut journal = Journal::new(&fixture.0, shared.clone(), false)?;
    journal.queue_capture(CaptureKind::Periodic, "first checkpoint".into(), Vec::new());
    let pinned = take_request(&journal);
    complete_valid_state(&mut journal, &pinned, 10)?;
    journal.record_message(preview("SC17", "first issue", 1, 11, 754, 3), false);
    for tick in 20..30 {
        journal.queue_capture(CaptureKind::Periodic, "later checkpoint".into(), Vec::new());
        let request = take_request(&journal);
        complete_valid_state(&mut journal, &request, tick)?;
    }
    assert!(pinned.path.exists());
    let epoch_two = BoundaryContext {
        runtime_epoch: Some(2),
        playback_epoch: Some(9),
        map: Some(740),
        tick: Some(1),
        map_tick: Some(1),
        ..BoundaryContext::default()
    };
    *shared.boundary.lock().unwrap() = epoch_two.clone();
    journal.record_message_at(
        preview("SC17", "new epoch issue", 1, 1, 740, 3),
        false,
        epoch_two.clone(),
    );
    let issue = journal
        .issues
        .values()
        .find(|issue| issue.report.identity.reason == "new epoch issue")
        .unwrap();
    assert!(issue.report.previous_checkpoint.is_none());
    journal.manual_mark(1, "replacement during state wait".into(), epoch_one, 10, 1);
    let request = take_request(&journal);
    fixture_state(&request.path, &request, 2)?;
    journal.complete_at(request.id, &request.path, Ok(()), epoch_two);
    let mark = journal.load_mark(1).unwrap();
    assert_eq!(mark.state_status, "failed");
    assert!(mark.state_error.unwrap().contains("runtime changed"));
    assert!(request.path.exists(), "failed evidence is preserved");
    Ok(())
}

fn screenshot(context: BoundaryContext, frame: u64, tick: u64) -> PresentedScreenshot {
    PresentedScreenshot {
        width: 2,
        height: 1,
        rgba: vec![255, 0, 0, 255, 0, 255, 0, 255],
        presented_context: context,
        presented_frame: frame,
        presented_elapsed_ms: 120,
        picture_tick: Some(tick),
        movie_frame: None,
        picture_kind: "field".into(),
    }
}

#[test]
fn durable_refused_mark_keeps_png_and_distinct_request_picture_and_state_timing() -> io::Result<()>
{
    let fixture = Fixture::new()?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    let context = BoundaryContext {
        runtime_epoch: Some(1),
        playback_epoch: Some(2),
        tick: Some(10),
        map: Some(740),
        presented_frame: Some(7),
        ..BoundaryContext::default()
    };
    journal.report.retained_state_bytes = STATE_BUDGET;
    journal.manual_mark(1, "state budget full".into(), context.clone(), 100, 1);
    assert!(journal.shared.requests.lock().unwrap().is_empty());
    assert_eq!(journal.load_mark(1).unwrap().state_status, "refused");
    journal.complete_screenshot(1, Ok(screenshot(context.clone(), 8, 11)));
    let mark = journal.load_mark(1).unwrap();
    assert_eq!(mark.screenshot_status, "saved");
    let image = mark.screenshot.unwrap();
    assert_eq!(mark.requested_context.tick, Some(10));
    assert_eq!(image.picture_tick, Some(11));
    assert_eq!(
        image.relation_to_request,
        "later_presented_frame_after_request"
    );
    let bytes = fs::read(fixture.0.join(&image.path))?;
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(Sha256::digest_hex(&bytes), image.sha256);
    journal.report.retained_state_bytes = 0;
    journal.manual_mark(
        2,
        "state and image are separate boundaries".into(),
        context.clone(),
        100,
        1,
    );
    journal.complete_screenshot(2, Ok(screenshot(context, 7, 10)));
    let request = take_request(&journal);
    complete_valid_state(&mut journal, &request, 20)?;
    let mark = journal.load_mark(2).unwrap();
    assert_eq!(
        mark.screenshot.unwrap().relation_to_request,
        "requested_presented_frame"
    );
    assert_eq!(mark.state_evidence.unwrap().saved_tick, 20);
    assert_eq!(mark.state_boundary.unwrap().tick, Some(20));
    Ok(())
}

#[test]
fn queue_saturation_and_mark_disk_failure_never_acknowledge_unpersisted_marks() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let shared = isolated_shared(Instant::now());
    let (sender, _receiver) = mpsc::sync_channel(1);
    let recorder = Recorder {
        sender,
        shared: shared.clone(),
        worker: None,
        session_dir: fixture.0.clone(),
    };
    recorder.record("occupy the command queue");
    let refusal = recorder
        .request_manual_mark(BoundaryContext::default(), "full command queue")
        .unwrap_err();
    assert!(refusal.contains("not persisted"));
    assert!(shared.events.lock().unwrap().is_empty());
    let mut journal = Journal::new(&fixture.0, shared, false)?;
    fs::remove_dir(journal.report.session_dir.join("marks"))?;
    fs::write(
        journal.report.session_dir.join("marks"),
        b"unwritable mark directory fixture",
    )?;
    journal.manual_mark(2, "disk failure".into(), BoundaryContext::default(), 10, 1);
    assert_eq!(journal.report.manual_marks, 0);
    assert!(journal.shared.requests.lock().unwrap().is_empty());
    let events = journal.shared.events.lock().unwrap();
    assert!(matches!(
        events.front(),
        Some(RecorderEvent::ManualMarkFailed { mark_id: 2, .. })
    ));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, RecorderEvent::ManualMarkDurable { .. }))
    );
    Ok(())
}

#[test]
fn archive_and_byte_refusals_preserve_marks_and_specific_reasons() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    journal.evidence_allowed = false;
    journal.manual_mark(
        1,
        "archive failure".into(),
        BoundaryContext::default(),
        1,
        1,
    );
    assert!(
        journal
            .load_mark(1)
            .unwrap()
            .state_error
            .unwrap()
            .contains("archive unavailable")
    );
    journal.evidence_allowed = true;
    journal.report.retained_state_bytes =
        STATE_BUDGET - MANUAL_BYTE_RESERVE - CHECKPOINT_BYTE_RESERVE;
    assert!(
        journal
            .queue_capture(
                CaptureKind::Issue,
                "automatic cannot spend reserves".into(),
                Vec::new()
            )
            .is_none()
    );
    journal.manual_mark(
        2,
        "manual can use its byte reserve".into(),
        BoundaryContext::default(),
        2,
        1,
    );
    let request = take_request(&journal);
    assert_eq!(request.max_bytes, MANUAL_BYTE_RESERVE);
    complete_valid_state(&mut journal, &request, 20)?;
    journal.report.retained_screenshot_bytes = SCREENSHOT_BUDGET;
    journal.complete_screenshot(2, Ok(screenshot(BoundaryContext::default(), 1, 20)));
    let mark = journal.load_mark(2).unwrap();
    assert_eq!(mark.state_status, "saved");
    assert_eq!(mark.screenshot_status, "failed");
    assert!(
        mark.screenshot_error
            .unwrap()
            .contains("screenshot byte budget")
    );
    Ok(())
}

#[test]
fn original_v1_catalog_migration_preserves_all_rows_evidence_and_resolution_history()
-> io::Result<()> {
    let fixture = Fixture::new()?;
    let original = include_bytes!("catalog-v1.json");
    let path = fixture.0.join("known-issues.json");
    fs::write(&path, original)?;
    let catalog = load_catalog(&path)?;
    assert_eq!(catalog.schema_version, 2);
    assert_eq!(catalog.legacy_issues.len(), 108);
    assert_eq!(catalog.issues.len(), 17);
    let evidence_count = catalog
        .issues
        .values()
        .flat_map(|issue| issue.evidence.iter().chain(issue.evidence_history.iter()))
        .count();
    let source: serde_json::Value = serde_json::from_slice(original).map_err(io::Error::other)?;
    let source_evidence = source["issues"]
        .as_object()
        .unwrap()
        .values()
        .filter(|issue| !issue["evidence"].is_null())
        .count();
    assert_eq!(evidence_count, source_evidence);
    assert_eq!(
        catalog
            .issues
            .values()
            .map(|issue| issue.raw_issue_ids.len())
            .sum::<usize>(),
        108
    );
    assert_eq!(
        catalog
            .issues
            .values()
            .map(|issue| issue.resolution_history.len())
            .sum::<usize>(),
        108
    );
    let recorder = fixture.recorder()?;
    recorder.stop()?;
    assert_eq!(fs::read(&path)?, original);
    assert!(fixture.0.join("known-issues-v2.json").exists());
    for known in catalog.issues.values() {
        for evidence in known.evidence.iter().chain(known.evidence_history.iter()) {
            assert!(!evidence.path.is_absolute());
        }
    }
    Ok(())
}

#[test]
fn relocated_v1_evidence_is_verified_inside_supplied_root_and_resolved_raw_form_reopens()
-> io::Result<()> {
    let fixture = Fixture::new()?;
    let original: serde_json::Value =
        serde_json::from_slice(include_bytes!("catalog-v1.json")).map_err(io::Error::other)?;
    let raw = original["issues"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(_, issue)| issue["identity"]["finding"] == "LC01" && !issue["evidence"].is_null())
        .unwrap();
    let mut row = raw.1.clone();
    row["resolved"] = serde_json::json!(true);
    let path = PathBuf::from(row["evidence"]["path"].as_str().unwrap());
    let relative = portable_capture_path(&fixture.0, &path).unwrap();
    let state_path = fixture.0.join(&relative);
    fs::create_dir_all(state_path.parent().unwrap())?;
    fs::write(&state_path, b"historical state integrity fixture")?;
    let hash = Sha256::digest_hex(b"historical executable");
    let archive = fixture
        .0
        .join("builds")
        .join(&hash)
        .join("lycoris-game.exe");
    fs::create_dir_all(archive.parent().unwrap())?;
    fs::write(&archive, b"historical executable")?;
    row["evidence"]["bytes"] = serde_json::json!(fs::metadata(&state_path)?.len());
    row["evidence"]["sha256"] = serde_json::json!(hash_file(&state_path)?);
    row["evidence"]["application_identity"] = serde_json::json!(format!("0.1.0:{hash}"));
    let mut rows = serde_json::Map::new();
    rows.insert(raw.0.clone(), row);
    atomic_json(
        &fixture.0.join("known-issues.json"),
        &serde_json::json!({"schema_version":1, "issues": rows}),
    )?;
    let catalog = load_catalog(&fixture.0.join("known-issues.json"))?;
    let known = catalog.issues.values().next().unwrap();
    let evidence = known.evidence.as_ref().unwrap();
    assert!(usable_evidence(&fixture.0, evidence));
    assert_eq!(evidence.path, relative);
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    journal.record_message(
        preview(
            "LC01",
            raw.1["identity"]["reason"].as_str().unwrap(),
            1,
            10,
            740,
            3,
        )
        .replace("opcode=Some(3)", "opcode=None"),
        false,
    );
    let issue = journal.issues.values().next().unwrap();
    assert!(issue.report.reopened);
    assert!(issue.needs_capture);
    let known = journal.catalog.issues.values().next().unwrap();
    assert!(!known.resolved);
    assert_eq!(known.reopened_count, 1);
    assert!(known.resolved_raw_issue_ids.is_empty());
    assert_eq!(
        known.evidence_history.len(),
        1,
        "resolved evidence remains preserved"
    );
    assert!(
        portable_capture_path(
            &fixture.0,
            Path::new("sessions/session-x/captures/../capture-x.lycostate")
        )
        .is_none()
    );
    Ok(())
}

#[test]
fn finalization_updates_durable_marks_after_recent_summary_eviction() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    for id in 1..=MAX_MARK_SUMMARIES as u64 + 10 {
        journal.manual_mark(
            id,
            format!("independent mark {id}"),
            BoundaryContext::default(),
            id,
            1,
        );
    }
    assert_eq!(journal.report.marks.len(), MAX_MARK_SUMMARIES);
    assert!(!journal.report.marks.iter().any(|mark| mark.id == 1));
    journal.finalize_marks();
    let first = journal.load_mark(1).unwrap();
    assert_eq!(first.state_status, "failed");
    assert_eq!(first.screenshot_status, "failed");
    assert!(first.screenshot_error.unwrap().contains("recording ended"));
    for id in 1..=MAX_MARK_SUMMARIES as u64 + 10 {
        let mark = journal.load_mark(id).unwrap();
        assert_ne!(mark.state_status, "pending");
        assert_ne!(mark.screenshot_status, "pending");
    }
    Ok(())
}

#[test]
fn saved_png_with_failed_mark_receipt_is_preserved_and_never_acknowledged_as_saved()
-> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    journal.manual_mark(
        1,
        "receipt failure".into(),
        BoundaryContext::default(),
        1,
        1,
    );
    let path = journal.mark_path(1);
    let original = fs::read(&path)?;
    let blocker = path
        .parent()
        .unwrap()
        .join(format!(".mark-000001.json.{}.tmp", std::process::id()));
    fs::write(&blocker, b"pre-existing receipt blocker")?;
    journal.complete_screenshot(1, Ok(screenshot(BoundaryContext::default(), 1, 10)));
    let image = journal
        .report
        .session_dir
        .join("captures/capture-mark-000001.png");
    assert!(image.exists());
    assert_eq!(
        fs::read(&path)?,
        original,
        "durable original pending mark remains intact"
    );
    assert_eq!(fs::read(&blocker)?, b"pre-existing receipt blocker");
    assert_eq!(journal.load_mark(1).unwrap().screenshot_status, "pending");
    assert!(
        journal
            .report
            .last_error
            .as_ref()
            .unwrap()
            .contains("PNG result could not be persisted")
    );
    assert!(
        journal
            .shared
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(
                event,
                RecorderEvent::ScreenshotCompleted {
                    mark_id: 1,
                    result: Err(_),
                    ..
                }
            ))
    );
    assert!(
        !journal
            .shared
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(
                event,
                RecorderEvent::ScreenshotCompleted {
                    mark_id: 1,
                    result: Ok(()),
                    ..
                }
            ))
    );
    fs::remove_file(blocker)?;
    Ok(())
}

#[test]
fn screenshot_queue_byte_admission_rolls_back_when_command_queue_refuses() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let shared = isolated_shared(Instant::now());
    let (sender, _receiver) = mpsc::sync_channel(1);
    let recorder = Recorder {
        sender,
        shared: shared.clone(),
        worker: None,
        session_dir: fixture.0.clone(),
    };
    shared
        .screenshot_bytes
        .store(MAX_QUEUED_SCREENSHOT_BYTES, Ordering::Relaxed);
    assert!(
        !recorder.complete_manual_screenshot(1, Ok(screenshot(BoundaryContext::default(), 1, 10)))
    );
    assert_eq!(
        shared.screenshot_bytes.load(Ordering::Relaxed),
        MAX_QUEUED_SCREENSHOT_BYTES
    );
    shared.screenshot_bytes.store(0, Ordering::Relaxed);
    recorder.record("queue occupied");
    assert!(
        !recorder.complete_manual_screenshot(1, Ok(screenshot(BoundaryContext::default(), 1, 10)))
    );
    assert_eq!(shared.screenshot_bytes.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn caller_cannot_override_frozen_state_epoch_or_boundary_metadata() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    let context = BoundaryContext {
        runtime_epoch: Some(1),
        playback_epoch: Some(2),
        tick: Some(10),
        ..BoundaryContext::default()
    };
    journal.manual_mark(1, "verify frozen context".into(), context.clone(), 1, 1);
    let request = take_request(&journal);
    fixture_state(&request.path, &request, 20)?;
    let state = crate::lycostate::LycoState::read(&request.path)?;
    let mut value = serde_json::to_value(state).map_err(io::Error::other)?;
    value["media"]["playtest_capture"]["boundary_context"]["runtime_epoch"] =
        serde_json::json!(999);
    let state: crate::lycostate::LycoState =
        serde_json::from_value(value).map_err(io::Error::other)?;
    fs::remove_file(&request.path)?;
    crate::lycostate::LycoState::write(&request.path, &state)?;
    let boundary = BoundaryContext {
        tick: Some(20),
        ..context
    };
    journal.complete_at(request.id, &request.path, Ok(()), boundary);
    let mark = journal.load_mark(1).unwrap();
    assert_eq!(mark.state_status, "failed");
    assert!(mark.state_error.unwrap().contains("metadata disagrees"));
    assert!(request.path.exists());
    Ok(())
}

#[test]
fn failure_before_freeze_preserves_specific_reason_and_unknown_boundary() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    let context = BoundaryContext {
        runtime_epoch: Some(1),
        playback_epoch: Some(2),
        tick: Some(10),
        ..BoundaryContext::default()
    };
    journal.manual_mark(1, "capture admission timeout".into(), context, 1, 1);
    let request = take_request(&journal);
    journal.complete_at(
        request.id,
        &request.path,
        Err("No safe picture became available within 15 seconds".into()),
        BoundaryContext::default(),
    );
    let mark = journal.load_mark(1).unwrap();
    assert_eq!(
        mark.state_error.as_deref(),
        Some("No safe picture became available within 15 seconds")
    );
    assert!(mark.state_boundary.is_none());
    assert!(!request.path.exists());
    Ok(())
}

#[test]
fn same_path_conflicting_evidence_receipts_are_qualified_independently() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let first = fixture.recorder()?;
    let messages = [
        preview("SC17", "valid historical receipt", 1, 10, 144, 3),
        preview("SC17", "same path wrong state hash", 1, 11, 144, 3),
        preview("SC17", "same path wrong executable identity", 1, 12, 144, 3),
    ];
    for message in &messages {
        first.record(message);
    }
    barrier(&first);
    first.stop()?;
    let state = fixture
        .0
        .join("sessions/session-receipt-fixture/captures/capture-0001-issue.lycostate");
    fs::create_dir_all(state.parent().unwrap())?;
    fs::write(&state, b"historical state integrity fixture")?;
    let build_hash = Sha256::digest_hex(b"correct historical executable");
    let archive = fixture
        .0
        .join("builds")
        .join(&build_hash)
        .join("lycoris-game.exe");
    fs::create_dir_all(archive.parent().unwrap())?;
    fs::write(&archive, b"correct historical executable")?;
    let evidence = Evidence {
        path: relative_path(&fixture.0, &state),
        bytes: fs::metadata(&state)?.len(),
        sha256: hash_file(&state)?,
        application_identity: format!("0.1.0:{build_hash}"),
        saved_tick: 10,
        saved_digest: "00".repeat(32),
        source_hint: fixture.0.clone(),
        source_fingerprint: None,
        timing: CAPTURE_TIMING.into(),
        capture_metadata: None,
    };
    let mut catalog = load_catalog(&fixture.0.join("known-issues-v2.json"))?;
    for (index, message) in messages.iter().enumerate() {
        let id = parse_diagnostic(message).unwrap().identity.fingerprint();
        let mut receipt = evidence.clone();
        if index == 1 {
            receipt.sha256 = "ff".repeat(32);
        }
        if index == 2 {
            receipt.application_identity = format!("0.1.0:{}", "11".repeat(32));
        }
        catalog.issues.get_mut(&id).unwrap().evidence = Some(receipt);
    }
    atomic_json(&fixture.0.join("known-issues-v2.json"), &catalog)?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    for message in &messages {
        journal.record_message(message.clone(), false);
    }
    for (index, message) in messages.iter().enumerate() {
        let id = parse_diagnostic(message).unwrap().identity.fingerprint();
        assert_eq!(journal.issues[&id].report.evidence.is_some(), index == 0);
        assert_eq!(journal.issues[&id].needs_capture, index != 0);
    }
    Ok(())
}

#[test]
fn automatic_event_overflow_preserves_manual_lifecycle_acknowledgments() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    journal.manual_mark(
        1,
        "must retain acknowledgments".into(),
        BoundaryContext::default(),
        1,
        1,
    );
    journal.complete_screenshot(1, Err("no presented frame available".into()));
    for id in 0..MAX_EVENTS as u64 + 10 {
        journal.event(RecorderEvent::CaptureRefused {
            manual_mark_id: None,
            kind: CaptureKind::Issue,
            error: "automatic pool full".into(),
            requested_elapsed_ms: id,
            completed_elapsed_ms: id,
        });
    }
    let events = journal.shared.events.lock().unwrap();
    assert_eq!(events.len(), MAX_EVENTS);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, RecorderEvent::ManualMarkDurable { mark_id: 1, .. }))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        RecorderEvent::CaptureAdmitted {
            manual_mark_id: Some(1),
            ..
        }
    )));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, RecorderEvent::ScreenshotCompleted { mark_id: 1, .. }))
    );
    assert!(journal.shared.event_overflow.load(Ordering::Relaxed) > 0);
    Ok(())
}

#[test]
fn unfinished_manual_limit_covers_legacy_api_and_releases_after_terminal_receipt() -> io::Result<()>
{
    let fixture = Fixture::new()?;
    let shared = isolated_shared(Instant::now());
    let (sender, _receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
    let recorder = Recorder {
        sender,
        shared: shared.clone(),
        worker: None,
        session_dir: fixture.0.clone(),
    };
    for _ in 0..MAX_UNFINISHED_MANUAL_MARKS {
        assert!(
            recorder.request_capture(CaptureKind::Manual, "legacy manual uses same bounded lane")
        );
    }
    assert!(!recorder.request_capture(CaptureKind::Manual, "too many unfinished manual marks"));
    assert!(
        recorder
            .request_manual_mark(BoundaryContext::default(), "typed API same guard")
            .unwrap_err()
            .contains("unfinished manual")
    );
    assert_eq!(
        shared.unfinished_manual_marks.load(Ordering::Relaxed),
        MAX_UNFINISHED_MANUAL_MARKS
    );
    shared
        .events
        .lock()
        .unwrap()
        .push_back(RecorderEvent::ScreenshotCompleted {
            mark_id: 1,
            result: Err("no frame".into()),
            completed_elapsed_ms: 1,
        });
    assert!(recorder.take_event().is_some());
    assert_eq!(
        shared.unfinished_manual_marks.load(Ordering::Relaxed),
        MAX_UNFINISHED_MANUAL_MARKS - 1
    );
    assert!(
        recorder
            .request_manual_mark(BoundaryContext::default(), "space released")
            .is_ok()
    );
    Ok(())
}

#[test]
fn automatic_capture_waits_for_current_epoch_observation_after_runtime_replacement()
-> io::Result<()> {
    let fixture = Fixture::new()?;
    let shared = isolated_shared(Instant::now());
    let first_epoch = BoundaryContext {
        runtime_epoch: Some(1),
        playback_epoch: Some(2),
        ..BoundaryContext::default()
    };
    let new_epoch = BoundaryContext {
        runtime_epoch: Some(2),
        playback_epoch: Some(3),
        ..BoundaryContext::default()
    };
    let mut journal = Journal::new(&fixture.0, shared.clone(), false)?;
    journal.record_message_at(
        preview("SC17", "unowned original runtime form", 1, 10, 740, 3),
        false,
        first_epoch,
    );
    *shared.boundary.lock().unwrap() = new_epoch.clone();
    journal.schedule_issues(true);
    assert!(shared.requests.lock().unwrap().is_empty());
    assert!(
        journal
            .issues
            .values()
            .next()
            .unwrap()
            .report
            .capture_error
            .as_deref()
            .unwrap()
            .contains("different runtime epoch")
    );
    journal.record_message_at(
        preview("SC17", "unowned original runtime form", 1, 1, 740, 3),
        false,
        new_epoch.clone(),
    );
    journal.schedule_issues(true);
    let request = take_request(&journal);
    assert_eq!(request.requested_context, new_epoch);
    complete_valid_state(&mut journal, &request, 2)?;
    Ok(())
}

#[test]
fn shared_overflow_counter_preserves_raw_values_without_attributing_other_forms() -> io::Result<()>
{
    let fixture = Fixture::new()?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    for (reason, count, tick) in [
        ("overflow form A", 1, 10),
        ("overflow form B", 2, 11),
        ("overflow form A", 4, 12),
        ("overflow form A", 4, 12),
        ("overflow form A", 1, 13),
    ] {
        journal.record_message(
            preview("SC17", reason, count, tick, 740, 3)
                .replace(" reason=", " counter_scope=shared_overflow reason="),
            false,
        );
    }
    let first = journal
        .issues
        .values()
        .find(|issue| issue.report.identity.reason == "overflow form A")
        .unwrap();
    let second = journal
        .issues
        .values()
        .find(|issue| issue.report.identity.reason == "overflow form B")
        .unwrap();
    assert_eq!(first.report.diagnostic_messages, 4);
    assert_eq!(
        first.report.reported_occurrence_lower_bound, 3,
        "a changed shared count proves at most one observation of this form; repeated count is duplicate"
    );
    assert_eq!(first.report.counter_resets_observed, 1);
    assert_eq!(
        second.report.reported_occurrence_lower_bound, 1,
        "shared count=2 includes another form"
    );
    assert_eq!(second.report.first.context.reported_counter_value, Some(2));
    assert_eq!(
        second.report.first.context.counter_scope.as_deref(),
        Some("shared_overflow")
    );
    assert!(second.report.counter_context_overflow);
    assert!(second.report.producer_counters.is_empty());
    assert_eq!(
        second
            .report
            .shared_counter_observations
            .values()
            .next()
            .unwrap()
            .lower_bound,
        1
    );
    journal.record_message(
        preview("SC17", "ordinary form counter", 8, 20, 740, 3)
            .replace(" reason=", " counter_scope=form reason="),
        false,
    );
    let ordinary = journal
        .issues
        .values()
        .find(|issue| issue.report.identity.reason == "ordinary form counter")
        .unwrap();
    assert_eq!(ordinary.report.reported_occurrence_lower_bound, 8);
    assert!(!ordinary.report.counter_context_overflow);
    Ok(())
}

#[test]
fn migration_and_reopening_preserve_same_path_conflicting_evidence_receipts() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let original: serde_json::Value =
        serde_json::from_slice(include_bytes!("catalog-v1.json")).map_err(io::Error::other)?;
    let (raw_id, row) = original["issues"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(_, issue)| issue["identity"]["finding"] == "LC01" && !issue["evidence"].is_null())
        .unwrap();
    let mut first = row.clone();
    let state_path = fixture.0.join(
        portable_capture_path(
            &fixture.0,
            Path::new(row["evidence"]["path"].as_str().unwrap()),
        )
        .unwrap(),
    );
    fs::create_dir_all(state_path.parent().unwrap())?;
    fs::write(&state_path, b"valid historical state integrity fixture")?;
    let build_hash = Sha256::digest_hex(b"valid historical build");
    let archive = fixture
        .0
        .join("builds")
        .join(&build_hash)
        .join("lycoris-game.exe");
    fs::create_dir_all(archive.parent().unwrap())?;
    fs::write(&archive, b"valid historical build")?;
    first["evidence"]["bytes"] = serde_json::json!(fs::metadata(&state_path)?.len());
    first["evidence"]["sha256"] = serde_json::json!(hash_file(&state_path)?);
    first["evidence"]["application_identity"] = serde_json::json!(format!("0.1.0:{build_hash}"));
    first["resolved"] = serde_json::json!(true);
    let mut second = first.clone();
    let old_reason = first["identity"]["reason"].as_str().unwrap().to_owned();
    let ((index, generation), _) = actor_form(&old_reason).unwrap();
    let new_reason = old_reason.replace(
        &format!("index: {index}, generation: {generation}"),
        &format!("index: {index}, generation: {}", generation + 100),
    );
    second["identity"]["reason"] = serde_json::json!(new_reason);
    second["evidence"]["bytes"] = serde_json::json!(row["evidence"]["bytes"].as_u64().unwrap() + 1);
    second["evidence"]["sha256"] = serde_json::json!("ff".repeat(32));
    second["evidence"]["application_identity"] =
        serde_json::json!(format!("0.1.0:{}", "11".repeat(32)));
    let new_id = Identity {
        version: 1,
        finding: "LC01".into(),
        opcode: None,
        reason: new_reason,
    }
    .fingerprint();
    let mut rows = serde_json::Map::new();
    rows.insert(raw_id.clone(), first);
    rows.insert(new_id, second);
    atomic_json(
        &fixture.0.join("known-issues.json"),
        &serde_json::json!({"schema_version":1,"issues":rows}),
    )?;
    let mut journal = Journal::new(&fixture.0, isolated_shared(Instant::now()), false)?;
    let known = journal.catalog.issues.values_mut().next().unwrap();
    assert_eq!(
        known.evidence_history.len(),
        1,
        "same path retains differing size/hash/build receipts"
    );
    // Put a conflicting receipt in history and a distinct active receipt at
    // the same path, so reopening must preserve both full integrity claims.
    let receipts: Vec<_> = known
        .evidence
        .iter()
        .chain(known.evidence_history.iter())
        .cloned()
        .collect();
    let active = receipts
        .iter()
        .find(|receipt| usable_evidence(&fixture.0, receipt))
        .unwrap()
        .clone();
    let conflicting = receipts
        .iter()
        .find(|receipt| !same_evidence_receipt(receipt, &active))
        .unwrap()
        .clone();
    assert!(usable_evidence(&fixture.0, &active));
    known.evidence_history.clear();
    known.evidence_history.push(conflicting);
    known.evidence = Some(active.clone());
    journal.record_message(
        preview("LC01", &old_reason, 1, 20, 740, 3).replace("opcode=Some(3)", "opcode=None"),
        false,
    );
    let known = journal.catalog.issues.values().next().unwrap();
    assert_eq!(known.evidence_history.len(), 2);
    assert!(
        known
            .evidence_history
            .iter()
            .any(|old| same_evidence_receipt(old, &active))
    );
    Ok(())
}
