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
            // A retired key older states still carry; loading ignores it.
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
