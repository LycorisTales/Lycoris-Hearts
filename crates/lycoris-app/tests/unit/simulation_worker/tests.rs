use super::*;

#[path = "playtest_bgm.rs"]
mod playtest_bgm;

#[path = "vibration.rs"]
mod vibration;

#[test]
fn completed_boundary_map_replaces_stale_status_and_clears_on_stop() -> io::Result<()> {
    let mut worker = preparing_worker(41)?;
    worker.awaiting_preparation = None;
    worker.status.lock().unwrap().preparation_pending = false;
    worker
        .status
        .lock()
        .unwrap()
        .publish_boundary(Tick(0), Some(754));
    assert_eq!(worker.session.as_ref().unwrap().world().map.displayed, None);
    assert!(worker.execute_one());
    {
        let status = worker.status.lock().unwrap();
        assert_eq!(status.boundary_map, None);
        assert_eq!(status.boundary_map_tick, Some(status.tick));
    }
    worker
        .status
        .lock()
        .unwrap()
        .publish_boundary(Tick(1), Some(740));
    assert!(worker.execute_one());
    {
        let status = worker.status.lock().unwrap();
        assert_eq!(status.boundary_map, None);
        assert_eq!(status.boundary_map_tick, Some(status.tick));
        assert_eq!(status.tick, Tick(2));
    }
    worker.release();
    let status = worker.status.lock().unwrap();
    assert_eq!(status.boundary_map, None);
    assert_eq!(status.boundary_map_tick, None);
    Ok(())
}

#[test]
fn spawned_worker_handles_failed_load_with_default_thread_stack() -> io::Result<()> {
    const CHILD_ENV: &str = "LYCORIS_SIMULATION_STACK_TEST_CHILD";
    if std::env::var_os(CHILD_ENV).is_none() {
        // A stack overflow aborts the process, so isolate this regression and
        // remove the larger stack commonly configured for the rest of the suite.
        let output = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "simulation_worker::tests::spawned_worker_handles_failed_load_with_default_thread_stack",
                "--nocapture",
            ])
            .env_remove("RUST_MIN_STACK")
            .env(CHILD_ENV, "1")
            .output()?;
        assert!(
            output.status.success(),
            "simulation worker failed without a stack override:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        return Ok(());
    }

    let worker = SimulationWorker::spawn_with_audio(
        play_request(false),
        Arc::new(SnapshotMailbox::new(3)),
        AudioAttachment::default(),
        None,
        FirstPicturePolicy::Unobserved,
        MovieBridge::default(),
    );
    worker.send(TransportCommand::Play).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let PlaybackPhase::Failed { message } = worker.status().phase {
            assert!(!message.is_empty());
            break;
        }
        assert!(Instant::now() < deadline, "source load did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

#[test]
fn pending_normal_save_gets_terminal_stop_and_seek_replies() -> std::io::Result<()> {
    let mut stopped = preparing_worker(21)?;
    stopped
        .session
        .as_mut()
        .unwrap()
        .request_prepare_normal_save()?;
    let (reply, receiver) = sync_channel(1);
    stopped.pending_normal_save_reply = Some(reply);
    stopped.release();
    assert!(
        receiver
            .recv()
            .unwrap()
            .unwrap_err()
            .contains("session stopped")
    );
    assert!(stopped.session.is_none());

    let mut seeking = preparing_worker(22)?;
    seeking
        .session
        .as_mut()
        .unwrap()
        .request_prepare_normal_save()?;
    let (reply, receiver) = sync_channel(1);
    seeking.pending_normal_save_reply = Some(reply);
    seeking.seek(Tick(0));
    assert!(
        receiver
            .recv()
            .unwrap()
            .unwrap_err()
            .contains("session seeked")
    );
    seeking
        .session
        .as_mut()
        .unwrap()
        .request_prepare_normal_save()?;

    let mut paused = preparing_worker(23)?;
    paused
        .session
        .as_mut()
        .unwrap()
        .request_prepare_normal_save()?;
    let (reply, receiver) = sync_channel(1);
    paused.pending_normal_save_reply = Some(reply);
    paused.apply(TransportCommand::Pause);
    assert!(
        receiver
            .recv()
            .unwrap()
            .unwrap_err()
            .contains("session paused")
    );
    paused
        .session
        .as_mut()
        .unwrap()
        .request_prepare_normal_save()?;
    Ok(())
}

#[test]
fn native_save_requests_get_terminal_transport_replies() -> io::Result<()> {
    use lycoris_engine::normal_save_native::{NativeSaveRequest, NativeSaveTimestamp};
    let request = NativeSaveRequest {
        slot: 99,
        timestamp: NativeSaveTimestamp {
            year: 2026,
            month: 9,
            day: 27,
            hour: 12,
            minute: 34,
            second: 56,
        },
        encoding: lycoris_formats::save::SaveEncoding::Native,
        bgm_state: 2,
    };
    for action in 0..3 {
        let mut worker = preparing_worker(30 + action)?;
        worker
            .session
            .as_mut()
            .unwrap()
            .request_native_save(request)?;
        let (reply, receiver) = sync_channel(1);
        worker.pending_native_save_reply = Some(reply);
        let expected = match action {
            0 => {
                worker.release();
                "stopped"
            }
            1 => {
                worker.seek(Tick(0));
                "seeked"
            }
            _ => {
                worker.apply(TransportCommand::Pause);
                "paused"
            }
        };
        assert!(receiver.recv().unwrap().unwrap_err().contains(expected));
        assert!(worker.pending_native_save_reply.is_none());
        if let Some(session) = worker.session.as_mut() {
            session.request_native_save(request)?;
        }
    }
    Ok(())
}

#[test]
fn queued_steps_rebase_after_a_transport_discontinuity() {
    let mut status = SimulationStatus {
        runs_executed: 0,
        step_target_runs: None,
        step_runs_pending: 5,
        ..SimulationStatus::default()
    };
    acknowledge_step_application(&mut status, 2, 2);
    assert_eq!(status.step_runs_pending, 3);
    assert_eq!(status.step_target_runs, Some(5));

    acknowledge_step_application(&mut status, 5, 3);
    assert_eq!(status.step_runs_pending, 0);
    assert_eq!(status.step_target_runs, Some(5));
}

fn clock() -> FixedStepClock {
    FixedStepClock::new(TickRate::default())
}

fn play_request(preview: bool) -> PlayRequest {
    PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: preview,
        // The dual-voice lane is off in these fixtures (owner's enhancement, off by default).
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
        game_path: std::path::PathBuf::new(),
        file: 0,
        script: 1,
        mode: 1,
        seed: 7,
        fast_seed: Some(0),
        current_character: crate::playback::DEFAULT_CURRENT_CHARACTER,
        widescreen: false,
        world_clock_start_ticks: crate::playback::DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: Some(1),
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        session_seed: None,
        field_entry: None,
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        preload_trigger_map: true,
        starting_map: None,
        debug_block: false,
        // This fixture has no window or keyboard input.
        player_attached: false,
        window_auto_confirm: None,
        message_auto_advance: false,
    }
}

/// Host-machinery fixture: no disc, loader, GPU, or wall-clock sleeps.
fn preparing_worker(epoch: u64) -> std::io::Result<Worker> {
    preparing_worker_with_end(epoch, false)
}

fn preparing_worker_with_end(epoch: u64, terminal_script: bool) -> std::io::Result<Worker> {
    preparing_worker_with_policy(epoch, terminal_script, false)
}

fn preparing_worker_with_policy(
    epoch: u64,
    terminal_script: bool,
    preview: bool,
) -> std::io::Result<Worker> {
    let payload: Vec<u8> = [0x0144_5645u32, 0, 0]
        .into_iter()
        .chain(std::iter::repeat_n(0x0f, 20))
        .chain(terminal_script.then_some(0x00))
        .flat_map(u32::to_le_bytes)
        .collect();
    preparing_worker_with_payload(epoch, payload, preview)
}

fn preparing_worker_with_payload(
    epoch: u64,
    payload: Vec<u8>,
    preview: bool,
) -> std::io::Result<Worker> {
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        flags::EventFlags,
        rng::EngineRandom,
        session::{EventEntry, LAYOUT_VERSION, PreparedEvent, PreparedIdentity, SessionOptions},
        world::EventAssets,
    };
    struct EmptyAssets;
    impl EventAssets for EmptyAssets {}
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "loading-test".to_owned(),
            build: GameBuild::Debug,
            semantic_version: "test",
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload: Arc::from(payload),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: Vec::new(),
    };
    let mut options =
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(7));
    if preview {
        options.policy.accuracy = lycoris_engine::accuracy::AccuracyPolicy::Preview;
    }
    let session = PlaybackSession::start(prepared, Box::new(EmptyAssets), options)?;
    let playback_policy = Arc::new(session.world().policy.clone());
    Ok(Worker {
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: VecDeque::new(),
        window_capture_fast_forward_lead: None,
        awaiting_capture: None,
        capture_hold_started: None,
        capture_holds_released: 0,
        capture_holds_expired: 0,
        displayed_map: None,
        awaiting_transition_picture: None,
        transition_picture_started: None,
        previous_opaque_fade: false,
        fast_forward_runs: 0,
        live_state_tick: 0,
        request: play_request(preview),
        mailbox: Arc::new(SnapshotMailbox::new(3)),
        audio: AudioAttachment::default(),
        audio_lifecycle_fault: None,
        bgm: None,
        bgm_frozen_for_host: false,
        committed_motor: None,
        committed_motor_unpaced: false,
        finish_audio_on_completion: false,
        preparing_native_title: false,
        native_title_admission_pending: false,
        movie: MovieBridge::default(),
        overlay: None,
        status: Arc::new(Mutex::new(SimulationStatus {
            phase: PlaybackPhase::Preparing,
            preparation_pending: true,
            playback_policy: Some(playback_policy),
            epoch,
            ..SimulationStatus::default()
        })),
        cancel_seek: Arc::new(AtomicBool::new(false)),
        freeze_for_capture: Arc::new(AtomicBool::new(false)),
        epoch: Arc::new(AtomicU64::new(epoch)),
        session: Some(session),
        pending_normal_save_reply: None,
        pending_native_save_reply: None,
        clock: clock(),
        playing: true,
        strict_paused: false,
        awaiting_preparation: Some(epoch),
        first_picture_policy: FirstPicturePolicy::Unobserved,
        first_picture_armed: false,
        awaiting_first_picture: None,
        first_picture_started: None,
        first_picture_timeout: FIRST_PICTURE_TIMEOUT,
        deferred_seek: None,
        initial_picture_requested: false,
        step_budget: 0,
        resync: true,
        measuring: std::cell::Cell::new(false),
        interrupted_runs: std::cell::Cell::new(0),
        seeks: 0,
        silent_replays: 0,
        runs_measured: 0,
        restore_transcript: None,
        restore_audio_holds: Vec::new(),
        restore_visual_mode: crate::playback::VisualRestoreMode::Host,
        preparation: None,
    })
}

#[test]
fn settings_picture_refresh_preserves_tick_digest_and_transport_ownership() -> io::Result<()> {
    for (playing, strict_paused) in [(false, false), (true, false), (false, true)] {
        let mut worker = preparing_worker(31)?;
        worker.awaiting_preparation = None;
        worker.session.as_mut().unwrap().run()?;
        worker.playing = playing;
        worker.strict_paused = strict_paused;
        worker.step_budget = 2;
        let tick = worker.session.as_ref().unwrap().tick();
        worker.awaiting_capture = Some((31, tick));
        let before = worker.session.as_ref().unwrap().export_replay_transcript();
        worker.refresh_picture(31).map_err(io::Error::other)?;
        let first = worker.mailbox.take_exact_in_epoch(tick, 31).unwrap();
        assert_eq!(first.tick(), tick);
        drop(first);
        let offered = worker.mailbox.stats().offered;
        assert!(worker.refresh_picture(30).is_err());
        assert_eq!(worker.mailbox.stats().offered, offered);
        worker.refresh_picture(31).map_err(io::Error::other)?;
        let redrawn = worker.mailbox.take_exact_in_epoch(tick, 31).unwrap();
        assert_eq!(redrawn.tick(), tick);
        assert_eq!(
            worker.session.as_ref().unwrap().export_replay_transcript(),
            before
        );
        assert_eq!(worker.playing, playing);
        assert_eq!(worker.strict_paused, strict_paused);
        assert_eq!(worker.step_budget, 2);
        assert_eq!(worker.awaiting_capture, Some((31, tick)));
        assert_eq!(worker.epoch.load(Ordering::Acquire), 31);
    }
    Ok(())
}

#[test]
fn native_settings_picture_refresh_retains_predecessors_and_refuses_full_fifo() -> io::Result<()> {
    for capacity in [2, 3] {
        let mut worker = preparing_worker(31)?;
        worker.awaiting_preparation = None;
        worker.mailbox = Arc::new(SnapshotMailbox::new(capacity));
        let session = worker.session.as_mut().unwrap();
        session.configure_native_visual(
            lycoris_engine::world::global_visual::ORDINARY_USA_VIRTUAL_GS,
        )?;
        worker.mailbox.retire(session.generation(), 31);
        for tick in 1..=3 {
            let outcome = session.run()?;
            assert_eq!(outcome.tick, Tick(tick));
            if tick <= capacity as u64 {
                worker
                    .mailbox
                    .offer(session.lease(outcome.tick).unwrap(), 31)
                    .map_err(|error| {
                        io::Error::other(format!("fixture offer refused: {error:?}"))
                    })?;
            }
        }
        worker.playing = false;
        worker.step_budget = 2;
        worker.awaiting_capture = Some((31, Tick(3)));
        let before = worker.session.as_ref().unwrap().export_replay_transcript();
        let executed = worker.clock.executed();
        let offered = worker.mailbox.stats().offered;
        let refresh = worker.refresh_picture(31);
        if capacity == 2 {
            assert!(
                refresh.is_err(),
                "a full native FIFO must refuse the refresh"
            );
        } else {
            refresh.map_err(io::Error::other)?;
        }
        assert!(worker.mailbox.native_fifo());
        assert_eq!(worker.mailbox.stats().offered, offered);
        assert_eq!(worker.mailbox.stats().superseded, 0);
        assert!(worker.refresh_picture(30).is_err());
        for tick in 1..=capacity as u64 {
            let lease = worker
                .mailbox
                .take_exact_in_epoch(Tick(3), 31)
                .ok_or_else(|| io::Error::other("refresh erased a native predecessor"))?;
            assert_eq!(lease.tick(), Tick(tick));
            assert_eq!(lease.snapshot().global_visual.main_loop_serial, tick);
        }
        assert!(worker.mailbox.take_exact_in_epoch(Tick(3), 31).is_none());
        worker.refresh_picture(31).map_err(io::Error::other)?;
        let duplicate = worker.mailbox.take_exact_in_epoch(Tick(3), 31).unwrap();
        assert_eq!(duplicate.tick(), Tick(3));
        assert_eq!(duplicate.snapshot().global_visual.main_loop_serial, 3);
        assert_eq!(
            worker.session.as_ref().unwrap().export_replay_transcript(),
            before,
        );
        assert_eq!(worker.clock.executed(), executed);
        assert!(!worker.playing);
        assert!(!worker.strict_paused);
        assert_eq!(worker.step_budget, 2);
        assert_eq!(worker.awaiting_capture, Some((31, Tick(3))));
        assert_eq!(worker.epoch.load(Ordering::Acquire), 31);
        assert_eq!(worker.mailbox.stats().superseded, 0);
    }
    Ok(())
}

#[test]
fn camp_music_handoff_requires_a_paused_matching_boundary_without_executing_a_run() -> io::Result<()>
{
    let mut worker = preparing_worker(31)?;
    worker.awaiting_preparation = None;
    worker.session.as_mut().unwrap().run()?;
    assert!(
        worker.settings_music(31).is_err(),
        "a live caller cannot lend audio"
    );
    worker.apply(TransportCommand::Pause);
    let before = worker.session.as_ref().unwrap().export_replay_transcript();
    let executed = worker.clock.executed();
    let status = worker.status.lock().unwrap().clone();
    assert!(
        worker.settings_music(30).is_err(),
        "a stale caller cannot lend audio"
    );
    assert!(
        worker.settings_music(31).unwrap().is_none(),
        "detached audio requires no hold"
    );
    assert_eq!(
        worker.session.as_ref().unwrap().export_replay_transcript(),
        before
    );
    assert_eq!(worker.clock.executed(), executed);
    assert_eq!(worker.status.lock().unwrap().phase, status.phase);
    assert!(!worker.playing);
    worker.strict_paused = true;
    assert!(
        worker.settings_music(31).is_err(),
        "accuracy stop cannot restart sound"
    );
    Ok(())
}

#[test]
fn tick_zero_accuracy_stop_captures_and_restores_without_advancing() -> std::io::Result<()> {
    let mut source = preparing_worker(1)?;
    let mut initial = source
        .session
        .as_ref()
        .expect("source session")
        .export_replay_transcript();
    initial.accuracy_stop = Some(lycoris_engine::accuracy::UnsupportedBehavior::new(
        "SC17",
        "unowned loading manager bit 0x0040",
        1,
    ));
    source
        .session
        .as_mut()
        .expect("source session")
        .install_replay_transcript(initial)?;
    let (reply, receiver) = sync_channel(1);
    source.capture_lycostate(reply);
    let saved = receiver
        .recv()
        .map_err(std::io::Error::other)?
        .map_err(std::io::Error::other)?;
    assert_eq!(saved.target_tick, 0);
    assert!(!saved.target_digest.is_empty());
    assert_eq!(
        saved
            .accuracy_stop
            .as_ref()
            .map(|stop| stop.finding.as_str()),
        Some("SC17")
    );

    let mut restored = preparing_worker(2)?;
    restored
        .session
        .as_mut()
        .expect("restored session")
        .install_replay_transcript(saved.clone())?;
    restored.restore_transcript = Some(saved);
    let generation = restored
        .session
        .as_ref()
        .expect("restored session")
        .generation();
    restored.mailbox.retire(generation, 2);
    restored.restore_lycostate();
    assert!(restored.strict_paused);
    let status = restored
        .status
        .lock()
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    assert_eq!(status.tick, Tick(0));
    assert!(
        matches!(status.phase, PlaybackPhase::Paused),
        "phase={:?} diagnostics={:?}",
        status.phase,
        status.diagnostics
    );
    assert!(
        status
            .unsupported_pause
            .as_deref()
            .is_some_and(|message| message.contains("SC17"))
    );
    Ok(())
}

#[test]
fn nonzero_external_audio_stop_restores_for_inspection() -> std::io::Result<()> {
    let mut source = preparing_worker(1)?;
    source.awaiting_preparation = None;
    source.playing = false;
    source.session.as_mut().expect("source session").run()?;
    let tick = source.session.as_ref().expect("source session").tick();
    assert!(tick.0 > 0);
    source
        .session
        .as_mut()
        .expect("source session")
        .halt_for_accuracy(lycoris_engine::accuracy::UnsupportedBehavior::new(
            "MA06",
            "reached sequence LFO",
            tick.0,
        ));
    let saved = source
        .session
        .as_ref()
        .expect("source session")
        .export_replay_transcript();
    assert_eq!(saved.target_tick, tick.0);

    let mut restored = preparing_worker(2)?;
    restored
        .session
        .as_mut()
        .expect("restored session")
        .install_replay_transcript(saved.clone())?;
    restored.restore_transcript = Some(saved);
    let generation = restored
        .session
        .as_ref()
        .expect("restored session")
        .generation();
    restored.mailbox.retire(generation, 2);
    restored.restore_lycostate();
    assert!(restored.strict_paused);
    assert_eq!(
        restored.session.as_ref().expect("restored session").tick(),
        tick
    );
    assert_eq!(
        restored
            .session
            .as_ref()
            .expect("restored session")
            .accuracy_stop()
            .map(|fault| fault.finding.as_str()),
        Some("MA06")
    );
    let status = restored
        .status
        .lock()
        .map_err(|error| io::Error::other(error.to_string()))?;
    assert!(
        matches!(status.phase, PlaybackPhase::Paused),
        "phase={:?} diagnostics={:?}",
        status.phase,
        status.diagnostics
    );
    Ok(())
}

#[test]
fn stale_render_fault_cannot_pause_a_new_epoch() -> std::io::Result<()> {
    let mut worker = preparing_worker(7)?;
    let stale = lycoris_engine::accuracy::UnsupportedBehavior::new(
        "RP01",
        "draw from retired picture epoch",
        3,
    );
    worker.apply_accuracy_fault(6, stale);
    assert!(!worker.strict_paused);
    assert!(
        worker
            .session
            .as_ref()
            .expect("new session")
            .accuracy_stop()
            .is_none()
    );
    let status = worker
        .status
        .lock()
        .map_err(|error| io::Error::other(error.to_string()))?;
    assert!(status.unsupported_pause.is_none());
    drop(status);
    worker.apply_accuracy_fault(
        7,
        lycoris_engine::accuracy::UnsupportedBehavior::new("RP01", "current picture draw", 4),
    );
    assert!(worker.strict_paused);
    assert!(matches!(
        worker.status.lock().expect("status").phase,
        PlaybackPhase::Paused
    ));
    assert_eq!(
        worker
            .session
            .as_ref()
            .expect("new session")
            .accuracy_stop()
            .map(|fault| fault.finding.as_str()),
        Some("RP01"),
    );
    Ok(())
}

#[test]
fn preview_output_limitations_log_and_leave_future_runs_available() -> std::io::Result<()> {
    let mut worker = preparing_worker_with_policy(9, false, true)?;
    worker.awaiting_preparation = None;
    for _ in 0..32 {
        worker.apply_accuracy_fault(
            9,
            lycoris_engine::accuracy::UnsupportedBehavior::new(
                "RP01",
                "test unsupported output",
                0,
            ),
        );
    }
    assert!(!worker.strict_paused);
    assert!(worker.playing);
    assert!(worker.session.as_ref().unwrap().accuracy_stop().is_none());
    assert_eq!(
        worker
            .session
            .as_ref()
            .unwrap()
            .world()
            .preview_limitations
            .counts()
            .values()
            .sum::<u64>(),
        32
    );
    worker.apply_audio_accuracy_fault(lycoris_audio::timeline::UnsupportedAudioEffect {
        finding: "MA06",
        tick: 0,
        detail: "test stopped audio consumer".into(),
    });
    assert!(!worker.strict_paused);
    assert!(worker.playing);
    assert!(worker.audio_lifecycle_fault.is_none());
    assert!(worker.status.lock().unwrap().unsupported_pause.is_none());
    let session = worker.session.as_mut().unwrap();
    let before = session.tick();
    session.run_once()?;
    assert!(session.tick() > before);
    Ok(())
}

#[test]
fn strict_audio_limitation_keeps_the_completed_boundary_stopped() -> std::io::Result<()> {
    let mut worker = preparing_worker(9)?;
    let before = worker.session.as_ref().unwrap().tick();
    worker.apply_audio_accuracy_fault(lycoris_audio::timeline::UnsupportedAudioEffect {
        finding: "MA06",
        tick: 0,
        detail: "test stopped audio consumer".into(),
    });
    assert!(worker.strict_paused);
    assert!(!worker.playing);
    assert!(worker.session.as_mut().unwrap().run_once().is_err());
    assert_eq!(worker.session.as_ref().unwrap().tick(), before);
    Ok(())
}

#[test]
fn strict_accuracy_pause_blocks_advancement_but_keeps_stop_available() -> std::io::Result<()> {
    let mut worker = preparing_worker(1)?;
    worker.awaiting_preparation = None;
    worker.playing = false;
    worker.strict_paused = true;
    worker.update(|status| {
        status.phase = PlaybackPhase::Paused;
        status.unsupported_pause = Some("accuracy stop [SC17] tick 1".to_owned());
        status.step_runs_pending = 2;
    });
    assert!(worker.apply(TransportCommand::Play));
    assert!(!worker.playing);
    assert!(worker.session.is_some());
    assert!(worker.apply(TransportCommand::Step(2)));
    assert_eq!(worker.step_budget, 0);
    let status = worker
        .status
        .lock()
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    assert!(matches!(status.phase, PlaybackPhase::Paused));
    assert_eq!(status.step_runs_pending, 0);
    drop(status);
    assert!(worker.apply(TransportCommand::Stop));
    assert!(worker.session.is_none());
    Ok(())
}

#[test]
fn dead_audio_service_cannot_be_reused_by_direct_restart_or_stop_then_play() -> std::io::Result<()>
{
    let mut worker = preparing_worker(1)?;
    worker.awaiting_preparation = None;
    worker.playing = false;
    worker.strict_paused = true;
    worker.audio_lifecycle_fault = Some(lycoris_audio::timeline::UnsupportedAudioEffect {
        finding: "MA06",
        tick: 3,
        detail: "active sequence modulation".to_owned(),
    });
    let original_epoch = worker.epoch.load(Ordering::Acquire);
    let original_tick = worker.session.as_ref().expect("inspectable World").tick();
    assert!(worker.apply(TransportCommand::Restart));
    assert!(
        worker.session.is_some(),
        "direct restart must preserve the stopped World"
    );
    assert_eq!(worker.epoch.load(Ordering::Acquire), original_epoch);
    assert_eq!(
        worker.session.as_ref().expect("World").tick(),
        original_tick
    );
    assert!(worker.strict_paused);
    assert!(matches!(
        worker.status.lock().expect("status").phase,
        PlaybackPhase::Paused
    ));

    assert!(worker.apply(TransportCommand::Stop));
    assert!(worker.session.is_none());
    assert!(worker.apply(TransportCommand::Play));
    assert!(
        worker.session.is_none(),
        "Stop then Play must not build a World against a dead audio service"
    );
    assert!(!worker.playing);
    let status = worker.status.lock().expect("status");
    assert!(matches!(status.phase, PlaybackPhase::Failed { .. }));
    assert!(
        status
            .diagnostics
            .iter()
            .any(|note| note.contains("fresh playback runtime"))
    );
    Ok(())
}

#[test]
fn stopped_policy_is_retained_but_a_failed_new_start_cannot_reuse_it() -> std::io::Result<()> {
    let mut worker = preparing_worker(1)?;
    let policy = worker
        .session
        .as_ref()
        .ok_or_else(|| std::io::Error::other("fixture session missing"))?
        .world()
        .policy
        .clone();
    assert!(worker.apply(TransportCommand::Stop));
    assert!(worker.session.is_none());
    {
        let status = worker
            .status
            .lock()
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        assert_eq!(status.playback_policy.as_deref(), Some(&policy));
    }
    // A Rust source file cannot be opened as a valid game source. This
    // exercises failure after the old session's report policy was retained.
    worker.request.game_path = std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/simulation_worker.rs"
    ));
    worker.start();
    let status = worker
        .status
        .lock()
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    assert!(matches!(status.phase, PlaybackPhase::Failed { .. }));
    assert!(status.playback_policy.is_none());
    Ok(())
}

#[test]
fn title_flags_publish_without_a_field_seed() -> std::io::Result<()> {
    use lycoris_engine::{boot::TitleScriptFlags, game_state::SeedSource, pad};
    let mut worker = preparing_worker(1)?;
    worker.finish_preparation(1, Ok(()));
    for (progress, selection) in [(1u8, 0u8), (1, 1), (2, 1), (3, 0)] {
        let session = worker
            .session
            .as_mut()
            .ok_or_else(|| std::io::Error::other("fixture session missing"))?;
        assert!(session.session_seed().is_none());
        for (index, value) in [
            (930, progress & 1 != 0),
            (931, progress & 2 != 0),
            (928, selection & 1 != 0),
            (929, selection & 2 != 0),
        ] {
            assert!(session.set_config_event_flag(index, value));
        }
        assert!(worker.execute_one());
        let status = worker
            .status
            .lock()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        assert!(status.live_state.is_none());
        assert_eq!(
            status.title_flags,
            TitleScriptFlags {
                progress,
                selection
            }
        );
        for (held, entry) in [
            (pad::R1, SeedSource::FreshR1),
            (pad::R2, SeedSource::DebugR2),
            (pad::R1 | pad::R2, SeedSource::FreshR1),
        ] {
            assert_eq!(
                status.title_flags.development_entry(held),
                (progress == 1).then_some(entry)
            );
        }
        assert_eq!(status.title_flags.development_entry(0), None);
    }
    Ok(())
}

#[test]
fn terminal_audio_opt_in_closes_only_after_final_publication() -> std::io::Result<()> {
    use lycoris_audio::playback_service::{AudioRequestSource, session_publication_channel};
    for terminal in [false, true] {
        let mut worker = preparing_worker_with_end(1, true)?;
        let (sender, mut source, link) = session_publication_channel(1);
        worker.audio.sender = Some(sender);
        if terminal {
            assert!(worker.apply(TransportCommand::FinishAudioOnCompletion));
        }
        worker.finish_preparation(1, Ok(()));
        for _ in 0..100 {
            if !worker.execute_one() {
                break;
            }
            assert!(!link.stats().closed);
        }
        let status = worker
            .status
            .lock()
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        assert!(matches!(status.phase, PlaybackPhase::Completed));
        assert_eq!(link.stats().closed, terminal);
        let mut last_tick = None;
        while let Some(batch) = source.next_tick() {
            last_tick = Some(batch.tick);
        }
        assert_eq!(last_tick, Some(status.tick.0));
        assert_eq!(source.finished(), terminal);
    }
    Ok(())
}

#[test]
fn visual_preparation_never_executes_runs_or_changes_the_first_digest() -> std::io::Result<()> {
    let mut delayed = preparing_worker(1)?;
    let mut immediate = preparing_worker(1)?;
    // Arbitrarily many pending checks cannot mutate scripts/RNG/publication.
    for _ in 0..100 {
        assert!(!delayed.execute_one());
    }
    assert_eq!(
        delayed.session.as_ref().map(PlaybackSession::tick),
        Some(Tick(0))
    );
    assert_eq!(delayed.clock.active_nanos(), 0);
    assert_eq!(delayed.runs_measured, 0);
    delayed.finish_preparation(1, Ok(()));
    immediate.finish_preparation(1, Ok(()));
    assert!(delayed.execute_one());
    assert!(immediate.execute_one());
    let delayed_status = delayed
        .status
        .lock()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let immediate_status = immediate
        .status
        .lock()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    assert_eq!(delayed_status.last_digest, immediate_status.last_digest);
    assert_eq!(delayed_status.runs_executed, 1);
    Ok(())
}

#[test]
fn first_picture_wait_preserves_tick_digest_and_rejects_stale_acknowledgements()
-> std::io::Result<()> {
    let mut worker = preparing_worker(4)?;
    worker.first_picture_policy = FirstPicturePolicy::WaitForPresenter;
    worker.first_picture_armed = true;
    worker.finish_preparation(4, Ok(()));
    assert!(worker.execute_one());
    let tick = worker
        .session
        .as_ref()
        .map(PlaybackSession::tick)
        .ok_or_else(|| std::io::Error::other("session missing"))?;
    assert_eq!(worker.awaiting_first_picture, Some((4, tick)));
    {
        let status = worker
            .status
            .lock()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        assert_eq!(status.first_picture_pending, Some(tick));
        assert_eq!(status.first_picture_admission, Some((4, tick)));
        assert_eq!(
            crate::playback::held_picture_admission_tick(&status),
            Some(tick)
        );
    }
    let active = worker.clock.active_nanos();
    for _ in 0..100 {
        assert!(!worker.execute_one());
    }
    assert_eq!(worker.clock.executed(), 1);
    assert_eq!(worker.clock.active_nanos(), active);
    worker.finish_first_picture(3, tick, Ok(()));
    worker.finish_first_picture(4, Tick(tick.0 + 1), Ok(()));
    assert!(worker.awaiting_first_picture.is_some());
    assert_eq!(
        worker
            .status
            .lock()
            .map_err(|e| std::io::Error::other(e.to_string()))?
            .first_picture_admission,
        Some((4, tick)),
        "a stale acknowledgement cannot retire the live admission",
    );
    worker.finish_first_picture(4, tick, Ok(()));
    assert!(worker.awaiting_first_picture.is_none());
    {
        let status = worker
            .status
            .lock()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        assert_eq!(status.first_picture_pending, None);
        assert_eq!(status.first_picture_admission, None);
        assert_eq!(crate::playback::held_picture_admission_tick(&status), None);
    }
    assert!(worker.resync);
    assert!(worker.execute_one());
    let mut baseline = preparing_worker(4)?;
    baseline.finish_preparation(4, Ok(()));
    assert!(baseline.execute_one());
    assert!(baseline.execute_one());
    let held = worker
        .status
        .lock()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let direct = baseline
        .status
        .lock()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    assert_eq!(held.last_digest, direct.last_digest);
    assert_eq!(held.runs_executed, direct.runs_executed);
    Ok(())
}

#[test]
fn first_picture_failure_and_stop_release_the_wait_without_resuming() -> std::io::Result<()> {
    for failed in [false, true] {
        let mut worker = preparing_worker(1)?;
        worker.first_picture_armed = true;
        worker.finish_preparation(1, Ok(()));
        assert!(worker.execute_one());
        let (_, tick) = worker
            .awaiting_first_picture
            .ok_or_else(|| std::io::Error::other("first picture missing"))?;
        if failed {
            worker.finish_first_picture(1, tick, Err("GPU preparation refused".to_owned()));
        } else {
            assert!(worker.apply(TransportCommand::Stop));
            worker.finish_first_picture(1, tick, Ok(()));
        }
        assert!(worker.session.is_none());
        assert!(worker.awaiting_first_picture.is_none());
        assert!(!worker.playing);
    }
    Ok(())
}

#[test]
fn native_picture_failure_is_epoch_qualified_retains_session_and_cannot_resume()
-> std::io::Result<()> {
    let mut unqualified = preparing_worker(7)?;
    unqualified.fail_native_picture(7, Tick(0), "unqualified GPU error".into());
    assert!(!unqualified.strict_paused);
    let mut worker = preparing_worker(7)?;
    worker
        .session
        .as_mut()
        .ok_or_else(|| io::Error::other("fixture session missing"))?
        .configure_native_visual(lycoris_engine::world::global_visual::ORDINARY_USA_VIRTUAL_GS)?;
    worker.finish_preparation(7, Ok(()));
    worker.awaiting_first_picture = Some((7, Tick(0)));
    worker.first_picture_started = Some(Instant::now());
    worker.awaiting_capture = Some((7, Tick(0)));
    worker.capture_hold_started = Some(Instant::now());
    let (reply, receiver) = std::sync::mpsc::sync_channel(1);
    worker.pending_normal_save_reply = Some(reply);
    worker.step_budget = 3;
    worker.fail_native_picture(6, Tick(0), "stale epoch".into());
    worker.fail_native_picture(7, Tick(1), "unreached future".into());
    assert!(worker.playing && !worker.strict_paused);
    assert!(worker.awaiting_first_picture.is_some());
    worker.fail_native_picture(7, Tick(0), "required overlay refused".into());
    assert!(!worker.playing && worker.strict_paused && worker.bgm_frozen_for_host);
    assert_eq!(worker.step_budget, 0);
    assert!(worker.awaiting_first_picture.is_none() && worker.awaiting_capture.is_none());
    assert_eq!(
        worker.session.as_ref().map(PlaybackSession::tick),
        Some(Tick(0))
    );
    assert!(
        receiver
            .recv_timeout(Duration::from_secs(1))
            .map_err(io::Error::other)?
            .is_err()
    );
    let active = worker.clock.active_nanos();
    for command in [
        TransportCommand::Play,
        TransportCommand::Step(1),
        TransportCommand::Seek(Tick(0)),
    ] {
        assert!(worker.apply(command));
        assert!(!worker.execute_one());
    }
    worker.finish_first_picture(7, Tick(0), Ok(()));
    assert_eq!(worker.clock.active_nanos(), active);
    assert_eq!(
        worker.session.as_ref().map(PlaybackSession::tick),
        Some(Tick(0))
    );
    let status = worker
        .status
        .lock()
        .map_err(|error| io::Error::other(error.to_string()))?;
    assert!(
        matches!(&status.phase, PlaybackPhase::Failed { message } if message == "required overlay refused")
    );
    assert_eq!(status.publication_refusals, 1);
    assert!(status.first_picture_pending.is_none() && status.capture_hold_pending.is_none());
    Ok(())
}

#[test]
fn host_epoch_mint_is_checked_and_old_workers_cannot_admit_new_pictures() -> std::io::Result<()> {
    let counter = AtomicU64::new(0);
    let old_epoch = mint_epoch_from(&counter, 0).map_err(std::io::Error::other)?;
    let new_epoch = mint_epoch_from(&counter, 0).map_err(std::io::Error::other)?;
    assert!(new_epoch > old_epoch);
    let mut worker = preparing_worker(new_epoch)?;
    worker.first_picture_armed = true;
    worker.finish_preparation(new_epoch, Ok(()));
    assert!(worker.execute_one());
    let (_, tick) = worker
        .awaiting_first_picture
        .ok_or_else(|| std::io::Error::other("first picture missing"))?;
    worker.finish_first_picture(old_epoch, tick, Ok(()));
    assert_eq!(worker.awaiting_first_picture, Some((new_epoch, tick)));
    worker.finish_first_picture(new_epoch, tick, Ok(()));
    assert!(worker.awaiting_first_picture.is_none());
    let exhausted = AtomicU64::new(u64::MAX);
    assert!(mint_epoch_from(&exhausted, 0).is_err());
    assert_eq!(exhausted.load(Ordering::Acquire), u64::MAX);
    Ok(())
}

#[test]
fn restored_picture_has_a_separate_finite_deadline_and_does_not_spend_runs() -> std::io::Result<()>
{
    let mut worker = preparing_worker(1)?;
    worker.first_picture_armed = true;
    worker.finish_preparation(1, Ok(()));
    assert!(worker.execute_one());
    worker.first_picture_timeout = RESTORED_PICTURE_TIMEOUT;
    let started = worker.first_picture_started.unwrap();
    worker.expire_first_picture(started + FIRST_PICTURE_TIMEOUT);
    assert!(worker.session.is_some());
    assert_eq!(worker.status.lock().unwrap().runs_executed, 1);
    worker.expire_first_picture(started + RESTORED_PICTURE_TIMEOUT);
    assert!(worker.session.is_none());
    assert_eq!(worker.status.lock().unwrap().runs_executed, 1);
    assert_eq!(worker.first_picture_timeout, FIRST_PICTURE_TIMEOUT);
    Ok(())
}

#[test]
fn an_unpainted_first_picture_fails_at_the_named_host_deadline() -> std::io::Result<()> {
    let mut worker = preparing_worker(1)?;
    worker.first_picture_armed = true;
    worker.finish_preparation(1, Ok(()));
    assert!(worker.execute_one());
    let started = worker
        .first_picture_started
        .ok_or_else(|| std::io::Error::other("missing start"))?;
    worker.expire_first_picture(started + FIRST_PICTURE_TIMEOUT - Duration::from_nanos(1));
    assert!(worker.awaiting_first_picture.is_some());
    worker.expire_first_picture(started + FIRST_PICTURE_TIMEOUT);
    assert!(worker.session.is_none());
    let status = worker
        .status
        .lock()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    assert!(
        matches!(&status.phase, PlaybackPhase::Failed { message } if message.contains("timed out after 10 seconds"))
    );
    assert_eq!(status.runs_executed, 1);
    Ok(())
}

#[test]
fn paused_seek_publishes_and_holds_the_exact_target_in_the_new_epoch() -> std::io::Result<()> {
    let mut worker = preparing_worker(1)?;
    worker.first_picture_policy = FirstPicturePolicy::WaitForPresenter;
    worker.first_picture_armed = true;
    worker.finish_preparation(1, Ok(()));
    assert!(worker.execute_one());
    let old = worker
        .awaiting_first_picture
        .ok_or_else(|| std::io::Error::other("no first picture"))?;
    assert!(worker.apply(TransportCommand::Pause));
    worker.finish_first_picture(old.0, old.1, Ok(()));
    assert!(!worker.playing);
    worker.seek(Tick(3));
    let epoch = worker.epoch.load(Ordering::Acquire);
    assert!(epoch > 1);
    assert!(!worker.first_picture_armed);
    let new = worker
        .awaiting_first_picture
        .ok_or_else(|| std::io::Error::other("no exact post-seek first picture"))?;
    assert_eq!(new, (epoch, Tick(3)));
    assert_eq!(worker.awaiting_capture, None);
    assert_eq!(worker.clock.executed(), 3);
    let lease = worker
        .mailbox
        .take_exact_in_epoch(Tick(3), epoch)
        .ok_or_else(|| std::io::Error::other("exact seek target was not published"))?;
    assert_eq!(lease.tick(), Tick(3));
    worker.finish_first_picture(old.0, old.1, Ok(()));
    assert_eq!(worker.awaiting_first_picture, Some(new));
    worker.finish_first_picture(new.0, new.1, Ok(()));
    assert!(worker.awaiting_first_picture.is_none());
    assert!(worker.awaiting_capture.is_none());
    assert!(
        !worker.playing,
        "a paused seek stays paused after its picture"
    );
    assert_eq!(
        worker.session.as_ref().map(PlaybackSession::tick),
        Some(Tick(3))
    );
    Ok(())
}

#[test]
fn initial_picture_publication_failure_stays_failed_after_preparation() -> io::Result<()> {
    let mut worker = preparing_worker(4)?;
    worker.initial_picture_requested = true;
    worker.step_budget = 3;
    // Publication must refuse an already-run session; preparation completion
    // must preserve that exact failure rather than replace it with Paused.
    worker.session.as_mut().unwrap().run()?;
    worker.finish_preparation(4, Ok(()));
    assert!(!worker.playing);
    assert_eq!(worker.step_budget, 0);
    assert_eq!(worker.awaiting_preparation, None);
    assert_eq!(worker.awaiting_first_picture, None);
    assert_eq!(worker.clock.executed(), 0);
    let status = worker.status.lock().unwrap();
    assert!(!status.preparation_pending);
    assert!(matches!(&status.phase, PlaybackPhase::Failed { message }
        if message == "initial picture requires an unrun session"));
    Ok(())
}

#[test]
#[ignore = "requires original USA source; normal title tick0 and eight Worker Runs"]
fn real_native_title_tick_zero_and_first_eight_worker_runs_admit() -> io::Result<()> {
    let game_path = std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("set LYCORIS_USA_ISO to the original USA source"))?;
    for widescreen in [false, true] {
        // Reuse only host machinery; start() creates the real source session.
        let mut worker = preparing_worker(4)?;
        worker.release();
        let mut request = play_request(true);
        request.game_path = game_path.clone();
        request.file = 990;
        request.script = 256;
        request.mode = 3;
        request.seed = 0;
        request.fast_seed = Some(0);
        request.current_character = 1;
        request.widescreen = widescreen;
        request.world_clock_start_ticks = 0;
        request.witness = None;
        request.preload_trigger_map = false;
        request.starting_map = Some(990);
        request.title_save_available = Some(false);
        request.player_attached = true;
        worker.request = request;
        worker.playing = false;
        worker.first_picture_policy = FirstPicturePolicy::WaitForPresenter;
        assert!(worker.apply(TransportCommand::PrepareInitialPicture));
        let epoch = worker.epoch.load(Ordering::Acquire);
        eprintln!(
            "title990 wide={widescreen} startup={:?}",
            worker.status.lock().unwrap().phase
        );
        assert_eq!(worker.awaiting_preparation, Some(epoch));
        {
            let session = worker.session.as_ref().expect("actual title session");
            assert_eq!(
                session.prepared().identity.build,
                lycoris_core::GameBuild::Usa
            );
            assert_eq!(session.tick(), Tick(0));
            assert!(session.session_seed().is_none());
            assert!(session.bgm_service_port().is_none());
            let map = &session.world().map;
            assert_eq!(map.displayed, Some(990));
            let slot = &map.slots.slots()[0];
            assert_ne!(slot.status & 0x40, 0);
            let resource = slot.resource.expect("title resource");
            assert_eq!(resource.map, 990);
            let owner = map
                .background_globals
                .get(&resource.serial)
                .expect("title RBAD owner");
            assert_eq!(owner.resource, resource);
            let rbad = owner.rbad.as_ref().expect("actual title RBAD member1");
            let sha = rbad
                .source
                .sha256
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            assert_eq!(
                sha,
                "c2342f1d43970350f6ef05a27e70969a4f90bf9c35cc4dad11071a9b2b7d02f8"
            );
            assert_eq!(rbad.source.byte_len, 128);
            assert_eq!(rbad.source.flags_30, 7);
            assert_eq!(map.environment_phases()?.unwrap().fog_colour_controls, None);
            eprintln!(
                "title990 wide={widescreen} slot={:#x} resource={resource:?} RBAD={sha} frame={} environment={:?}",
                slot.status,
                map.animation.frame,
                map.environment_phases()
            );
        }
        let audio_before = worker
            .session
            .as_ref()
            .unwrap()
            .world()
            .audio_requests
            .clone();
        // Typed headless host acknowledgment; normal-game QA proves GPU painting.
        worker.finish_preparation(epoch, Ok(()));
        eprintln!(
            "title990 wide={widescreen} initial_picture={:?}",
            worker.status.lock().unwrap().phase
        );
        assert!(matches!(
            worker.status.lock().unwrap().phase,
            PlaybackPhase::Paused
        ));
        assert_eq!(worker.awaiting_first_picture, Some((epoch, Tick(0))));
        assert_eq!(worker.clock.executed(), 0);
        assert_eq!(worker.seeks, 0);
        assert_eq!(worker.epoch.load(Ordering::Acquire), epoch);
        assert_eq!(
            worker.session.as_ref().unwrap().world().audio_requests,
            audio_before
        );
        let first = worker
            .mailbox
            .take_exact_in_epoch(Tick(0), epoch)
            .expect("actual tick-zero lease");
        assert_eq!(first.tick(), Tick(0));
        assert_eq!(first.snapshot().map.displayed, Some(990));
        assert!(first.snapshot().map.background_owner.is_some());
        assert!(first.snapshot().map.environment_phases.is_some());
        drop(first);
        worker.finish_first_picture(epoch, Tick(0), Ok(()));
        assert!(worker.apply(TransportCommand::Play));
        for expected in 1..=8 {
            if let Some(frame) = worker
                .session
                .as_ref()
                .unwrap()
                .world()
                .dissolve_frame
                .filter(|frame| frame.capture_pending)
            {
                assert!(worker.apply(TransportCommand::DissolveCaptureReady {
                    epoch,
                    id: frame.id
                }));
            }
            assert!(
                worker.execute_one(),
                "title Run {expected}: {:?}",
                worker.status.lock().unwrap().phase
            );
            assert_eq!(worker.session.as_ref().unwrap().tick(), Tick(expected));
            assert_eq!(worker.clock.executed(), expected);
            assert_eq!(worker.epoch.load(Ordering::Acquire), epoch);
            let lease = worker
                .mailbox
                .take_exact_in_epoch(Tick(expected), epoch)
                .expect("ordinary title lease");
            assert_eq!(lease.snapshot().map.displayed, Some(990));
            assert!(lease.snapshot().map.background_owner.is_some());
            assert!(lease.snapshot().map.environment_phases.is_some());
            drop(lease);
            if let Some((paint_epoch, paint_tick)) = worker.awaiting_first_picture {
                worker.finish_first_picture(paint_epoch, paint_tick, Ok(()));
            }
            if let Some((paint_epoch, paint_tick, _)) = worker.awaiting_transition_picture {
                worker.finish_transition_picture(paint_epoch, paint_tick, Ok(()));
            }
        }
        assert_eq!(worker.seeks, 0);
        assert_eq!(worker.silent_replays, 0);
        worker.release();
    }
    Ok(())
}

#[test]
fn initial_picture_mailbox_failure_stays_failed_after_preparation() -> io::Result<()> {
    let mut worker = preparing_worker(4)?;
    worker.initial_picture_requested = true;
    worker.step_budget = 3;
    let generation = worker.session.as_ref().unwrap().generation();
    worker.mailbox.retire(generation, 5); // A newer host epoch owns the mailbox.
    worker.finish_preparation(4, Ok(()));
    assert!(!worker.playing);
    assert_eq!(worker.step_budget, 0);
    assert!(worker.session.is_none());
    assert_eq!(worker.awaiting_first_picture, None);
    assert_eq!(worker.clock.executed(), 0);
    let status = worker.status.lock().unwrap();
    assert!(!status.preparation_pending);
    assert!(matches!(&status.phase, PlaybackPhase::Failed { message }
        if message.starts_with("initial picture refused:")));
    Ok(())
}

#[test]
fn initial_gpu_picture_prepares_without_run_audio_seek_or_epoch_change() -> std::io::Result<()> {
    let mut worker = preparing_worker(4)?;
    let mut baseline = preparing_worker(4)?;
    worker.playing = false;
    // Real Worker::start initializes mailbox identity before admission;
    // this fixture supplies the already-created session directly.
    worker.mailbox.retire(
        worker
            .session
            .as_ref()
            .ok_or_else(|| io::Error::other("prepared GPU fixture session missing"))?
            .generation(),
        4,
    );
    baseline.mailbox.retire(
        baseline
            .session
            .as_ref()
            .ok_or_else(|| io::Error::other("baseline fixture session missing"))?
            .generation(),
        4,
    );
    let audio_before = worker
        .session
        .as_ref()
        .ok_or_else(|| io::Error::other("prepared GPU fixture session missing"))?
        .world()
        .audio_requests
        .clone();
    assert!(worker.apply(TransportCommand::PrepareInitialPicture));
    assert!(worker.initial_picture_requested);
    assert!(worker.mailbox.take_exact_in_epoch(Tick(0), 4).is_none());
    worker.finish_preparation(4, Ok(()));
    assert_eq!(worker.epoch.load(Ordering::Acquire), 4);
    assert_eq!(worker.clock.executed(), 0);
    assert_eq!(
        worker
            .session
            .as_ref()
            .ok_or_else(|| io::Error::other("prepared GPU fixture session missing"))?
            .tick(),
        Tick(0)
    );
    assert!(!worker.playing);
    assert_eq!(worker.seeks, 0);
    assert_eq!(worker.awaiting_first_picture, Some((4, Tick(0))));
    assert_eq!(
        worker
            .session
            .as_ref()
            .ok_or_else(|| io::Error::other("prepared GPU fixture session missing"))?
            .world()
            .audio_requests,
        audio_before
    );
    let lease = worker
        .mailbox
        .take_exact_in_epoch(Tick(0), 4)
        .ok_or_else(|| std::io::Error::other("initial GPU picture missing"))?;
    assert_eq!(lease.tick(), Tick(0));
    drop(lease);
    assert!(!worker.execute_one());
    worker.finish_first_picture(3, Tick(0), Ok(()));
    assert_eq!(worker.awaiting_first_picture, Some((4, Tick(0))));
    worker.finish_first_picture(4, Tick(0), Ok(()));
    assert!(worker.execute_one());
    baseline.finish_preparation(4, Ok(()));
    assert!(baseline.execute_one());
    assert_eq!(
        worker
            .status
            .lock()
            .map_err(|error| io::Error::other(format!("GPU fixture status poisoned: {error}")))?
            .last_digest,
        baseline
            .status
            .lock()
            .map_err(|error| io::Error::other(format!("baseline status poisoned: {error}")))?
            .last_digest
    );
    Ok(())
}
#[test]
fn seek_zero_publishes_the_explicit_initial_picture_without_advancing() -> std::io::Result<()> {
    let mut worker = preparing_worker(1)?;
    worker.first_picture_policy = FirstPicturePolicy::WaitForPresenter;
    worker.first_picture_armed = true;
    worker.capture_hold = Some(0);
    worker.finish_preparation(1, Ok(()));
    assert!(worker.apply(TransportCommand::Pause));
    worker.seek(Tick(0));
    let epoch = worker.epoch.load(Ordering::Acquire);
    let lease = worker
        .mailbox
        .take_exact_in_epoch(Tick(0), epoch)
        .ok_or_else(|| std::io::Error::other("initial seek picture was not published"))?;
    assert_eq!(lease.tick(), Tick(0));
    assert_eq!(worker.awaiting_first_picture, Some((epoch, Tick(0))));
    assert_eq!(worker.awaiting_capture, Some((epoch, Tick(0))));
    assert_eq!(worker.clock.executed(), 0);
    assert!(!worker.playing);
    Ok(())
}

#[test]
fn window_capture_schedule_holds_each_tick_and_reenters_the_next_unpaced_gap() -> std::io::Result<()>
{
    let mut worker = preparing_worker(1)?;
    worker.window_capture_holds = VecDeque::from([2, 5]);
    worker.window_capture_fast_forward_lead = Some(1);
    worker.finish_preparation(1, Ok(()));

    assert_eq!(worker.fast_forward_remaining(), 1);
    assert!(worker.execute_one());
    assert_eq!(worker.clock.executed(), 1);
    assert_eq!(worker.fast_forward_remaining(), 0);
    assert!(worker.execute_one());
    assert_eq!(worker.awaiting_capture, Some((1, Tick(2))));
    assert_eq!(worker.window_capture_holds.front().copied(), Some(2));

    worker.release_capture_hold(1, Tick(2), true);
    assert_eq!(worker.window_capture_holds.front().copied(), Some(5));
    assert_eq!(worker.fast_forward_remaining(), 2);
    assert!(worker.execute_one());
    assert!(worker.execute_one());
    assert_eq!(worker.clock.executed(), 4);
    assert_eq!(worker.fast_forward_remaining(), 0);
    assert!(worker.execute_one());
    assert_eq!(worker.awaiting_capture, Some((1, Tick(5))));
    assert_eq!(worker.window_capture_holds.front().copied(), Some(5));

    worker.release_capture_hold(1, Tick(5), true);
    assert!(worker.window_capture_holds.is_empty());
    assert_eq!(worker.capture_holds_released, 2);
    Ok(())
}

/// Run the actual command/debt loop, including a Step budget interrupted by
/// GPU admission. The bounded sleep models a host that has not painted yet.
#[test]
fn step_budget_survives_first_picture_wait_without_clock_debt() -> std::io::Result<()> {
    let status = Arc::new(Mutex::new(SimulationStatus::default()));
    let worker_status = Arc::clone(&status);
    let (sender, receiver) = sync_channel(COMMAND_CAPACITY);
    let thread = std::thread::spawn(move || -> std::io::Result<()> {
        let mut worker = preparing_worker(1)?;
        worker.status = worker_status;
        worker.first_picture_policy = FirstPicturePolicy::WaitForPresenter;
        worker.first_picture_armed = true;
        worker.run(&receiver);
        Ok(())
    });
    let result = (|| -> std::io::Result<()> {
        let send = |command| {
            sender
                .send(command)
                .map_err(|e| std::io::Error::other(e.to_string()))
        };
        send(WorkerCommand::Transport(TransportCommand::Step(3)))?;
        send(WorkerCommand::Prepared {
            epoch: 1,
            result: Ok(()),
        })?;
        let wait_runs = |minimum| -> std::io::Result<SimulationStatus> {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                let observed = status
                    .lock()
                    .map_err(|e| std::io::Error::other(e.to_string()))?
                    .clone();
                if observed.runs_executed >= minimum {
                    return Ok(observed);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(std::io::Error::other(
                "worker did not reach its expected Run",
            ))
        };
        let first = wait_runs(1)?;
        std::thread::sleep(Duration::from_millis(50));
        let held = status
            .lock()
            .map_err(|e| std::io::Error::other(e.to_string()))?
            .clone();
        assert_eq!(held.runs_executed, 1);
        assert_eq!(held.active_nanos, first.active_nanos);
        assert!(held.debt_ticks.abs() < 0.000001);
        send(WorkerCommand::FirstPicture {
            epoch: 1,
            tick: first.tick,
            result: Ok(()),
        })?;
        assert_eq!(wait_runs(3)?.runs_executed, 3);
        Ok(())
    })();
    let _ = sender.send(WorkerCommand::Transport(TransportCommand::Shutdown));
    thread
        .join()
        .map_err(|_| std::io::Error::other("worker panicked"))??;
    result
}

#[test]
fn map_picture_hold_stops_runs_and_debt_until_exact_acknowledgement() -> std::io::Result<()> {
    assert_transition_picture_hold(TransitionPicture::DisplayedMap(548))
}

#[test]
fn opaque_fade_hold_stops_runs_and_debt_until_exact_acknowledgement() -> std::io::Result<()> {
    assert_transition_picture_hold(TransitionPicture::OpaqueFade)
}

#[test]
fn fade_in_picture_holds_runs_and_debt_until_prepared_and_painted() -> std::io::Result<()> {
    assert_transition_picture_hold(TransitionPicture::FadeIn)
}

#[test]
fn movie_request_exposes_its_same_run_opaque_fade_before_picture_ownership() -> io::Result<()> {
    assert_movie_fade_handoff(false, false, false)?;
    assert_movie_fade_handoff(false, true, false)?;
    assert_movie_fade_handoff(false, true, true)?;
    assert_movie_fade_handoff(true, false, false)?;
    assert_movie_fade_handoff(true, false, true)
}

fn assert_movie_fade_handoff(
    native_video: bool,
    ordered: bool,
    delayed_play: bool,
) -> io::Result<()> {
    let mut words = vec![
        0x0144_5645u32,
        0,
        0,
        // Instant held black, then authored movie 6, optionally one Run later.
        0x8000_0267,
        0x0113_0000,
        0,
    ];
    if delayed_play {
        words.push(0x0f);
    }
    words.extend([0x0000_037c, 6, 0, 0, 0x0f, 0x0f]);
    let payload = words.into_iter().flat_map(u32::to_le_bytes).collect();
    let mut worker = preparing_worker_with_payload(7, payload, false)?;
    if native_video {
        worker.session.as_mut().unwrap().configure_native_visual(
            lycoris_engine::world::global_visual::ORDINARY_USA_VIRTUAL_GS,
        )?;
    }
    let mut movies = crate::movie_view::MovieWorkspace::default();
    worker.movie = movies.bridge();
    worker
        .mailbox
        .retire(worker.session.as_ref().unwrap().generation(), 7);
    if ordered {
        worker.mailbox.require_ordered(7);
    }
    worker.first_picture_policy = FirstPicturePolicy::WaitForPresenter;
    worker.finish_preparation(7, Ok(()));
    worker.execute_one();
    if delayed_play {
        assert!(worker.awaiting_transition_picture.is_none());
        let predecessor = worker.mailbox.take_exact_in_epoch(Tick(1), 7).unwrap();
        assert!(
            predecessor
                .snapshot()
                .fade
                .iter()
                .flatten()
                .any(|corners| { corners.iter().all(|colour| colour >> 24 >= 128) })
        );
        worker.execute_one();
    }
    assert!(movies.script_picture_pending_or_owned());
    assert_eq!(
        worker.session.as_ref().unwrap().movie_state().active_id,
        Some(6)
    );
    let status = worker.status.lock().unwrap().clone();
    let tick = status.tick;
    assert_eq!(
        status.transition_picture_pending,
        Some((tick, TransitionPicture::OpaqueFade))
    );
    let status_handle = Arc::clone(&worker.status);
    let settings = crate::config::AppSettings::default();
    let can_admit = || {
        status_handle
            .lock()
            .unwrap()
            .transition_picture_pending
            .is_none()
    };
    movies.poll_script_requests_when(&settings, can_admit);
    assert!(movies.script_picture_pending_or_owned());
    assert!(!movies.has_script_owner());
    assert_eq!(movies.script_movie_completion(), Ok(false));
    let lease = worker.mailbox.take_exact_in_epoch(tick, 7).ok_or_else(|| {
        io::Error::other("the movie handoff omitted its event fade picture lease")
    })?;
    assert_eq!(lease.tick(), tick);
    assert!(
        lease
            .snapshot()
            .fade
            .iter()
            .flatten()
            .any(|corners| { corners.iter().all(|colour| colour >> 24 >= 128) })
    );
    let before = worker.session.as_ref().unwrap().export_replay_transcript();
    assert!(
        !worker.execute_one(),
        "a movie request cannot release its fade hold"
    );
    assert_eq!(
        worker.session.as_ref().unwrap().export_replay_transcript(),
        before
    );
    worker.finish_transition_picture(6, tick, Ok(()));
    assert!(worker.awaiting_transition_picture.is_some());
    worker.finish_transition_picture(7, tick, Ok(()));
    assert!(worker.awaiting_transition_picture.is_none());
    movies.poll_script_requests_when(&settings, can_admit);
    assert!(!movies.script_picture_pending_or_owned());
    // No source was attached to this fixture. Reaching that real startup
    // refusal proves the request was admitted only after its fade painted.
    assert!(
        movies
            .script_movie_completion()
            .unwrap_err()
            .contains("source is not attached")
    );
    worker.execute_one();
    assert!(worker.session.as_ref().unwrap().tick().0 > tick.0);
    Ok(())
}

#[test]
fn ordered_field_backpressure_bounds_the_long_audio_selection_window() -> io::Result<()> {
    let mut worker = preparing_worker(7)?;
    worker.mailbox = Arc::new(SnapshotMailbox::new(123));
    worker
        .mailbox
        .retire(worker.session.as_ref().unwrap().generation(), 7);
    worker.mailbox.require_ordered(7);
    worker.finish_preparation(7, Ok(()));
    for _ in 0..6 {
        worker.execute_one();
    }
    let before = worker.session.as_ref().unwrap().export_replay_transcript();
    assert!(!worker.execute_one());
    assert_eq!(worker.clock.executed(), 6);
    assert_eq!(
        worker.session.as_ref().unwrap().export_replay_transcript(),
        before
    );
    let first = worker.mailbox.take_newest_in_epoch(Tick(100), 7).unwrap();
    assert_eq!(first.tick(), Tick(1));
    worker.execute_one();
    assert_eq!(worker.clock.executed(), 7);
    for tick in 2..=7 {
        assert_eq!(
            worker
                .mailbox
                .take_newest_in_epoch(Tick(100), 7)
                .unwrap()
                .tick(),
            Tick(tick)
        );
    }
    assert_eq!(worker.mailbox.stats().superseded, 0);
    Ok(())
}

#[test]
fn field_fades_keep_running_with_ordered_bounded_picture_retention() -> io::Result<()> {
    check_ordered_fades(false)?;
    check_ordered_fades(true)
}

fn check_ordered_fades(native_video: bool) -> io::Result<()> {
    let payload = [
        0x0144_5645u32,
        0,
        0,
        // Hold black for one Run, then the authored four-Run fade in.
        0x8000_0267,
        0x0113_0000,
        0,
        0x0f,
        0x8000_0267,
        0x0112_0004,
        0,
        0x0f,
        0x0f,
        0x0f,
        0x0f,
        0x0f,
        0x0f,
        0x0f,
        0x0f,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let mut worker = preparing_worker_with_payload(7, payload, false)?;
    if native_video {
        worker.session.as_mut().unwrap().configure_native_visual(
            lycoris_engine::world::global_visual::ORDINARY_USA_VIRTUAL_GS,
        )?;
    }
    worker
        .mailbox
        .retire(worker.session.as_ref().unwrap().generation(), 7);
    worker.mailbox.require_ordered(7);
    worker.first_picture_policy = FirstPicturePolicy::WaitForPresenter;
    worker.finish_preparation(7, Ok(()));
    for _ in 0..3 {
        worker.execute_one();
        assert!(worker.awaiting_transition_picture.is_none());
    }
    assert_eq!(worker.clock.executed(), 3);
    let before = worker.session.as_ref().unwrap().export_replay_transcript();
    assert!(!worker.execute_one(), "a full native mailbox must stop Run");
    assert_eq!(
        worker.session.as_ref().unwrap().export_replay_transcript(),
        before
    );
    let mut alphas = Vec::new();
    for tick in 1..=8 {
        let picture = worker
            .mailbox
            .take_newest_in_epoch(Tick(100), 7)
            .ok_or_else(|| io::Error::other("native fade predecessor was lost"))?;
        assert_eq!(picture.tick(), Tick(tick));
        if native_video {
            assert_eq!(picture.snapshot().global_visual.main_loop_serial, tick);
        }
        alphas.push(picture.snapshot().fade[0].map_or(0, |corners| corners[0] >> 24));
        if tick <= 5 {
            worker.execute_one();
            assert!(worker.awaiting_transition_picture.is_none());
        }
    }
    assert_eq!(alphas, [128, 128, 96, 64, 32, 0, 0, 0]);
    assert_eq!(worker.mailbox.stats().superseded, 0);
    assert_eq!(worker.clock.executed(), 8);
    Ok(())
}

fn assert_transition_picture_hold(boundary: TransitionPicture) -> std::io::Result<()> {
    let status = Arc::new(Mutex::new(SimulationStatus {
        transition_picture_pending: Some((Tick(0), boundary)),
        ..SimulationStatus::default()
    }));
    let worker_status = Arc::clone(&status);
    let (sender, receiver) = sync_channel(COMMAND_CAPACITY);
    let thread = std::thread::spawn(move || -> std::io::Result<()> {
        let mut worker = preparing_worker(1)?;
        worker.status = worker_status;
        worker.awaiting_transition_picture = Some((1, Tick(0), boundary));
        worker.transition_picture_started = Some(Instant::now());
        worker.run(&receiver);
        Ok(())
    });
    let result = (|| -> std::io::Result<()> {
        let send = |command| {
            sender
                .send(command)
                .map_err(|error| std::io::Error::other(error.to_string()))
        };
        send(WorkerCommand::Transport(TransportCommand::Step(2)))?;
        send(WorkerCommand::Prepared {
            epoch: 1,
            result: Ok(()),
        })?;
        send(WorkerCommand::TransitionPicture {
            epoch: 0,
            tick: Tick(0),
            result: Ok(()),
        })?;
        send(WorkerCommand::TransitionPicture {
            epoch: 1,
            tick: Tick(1),
            result: Ok(()),
        })?;
        std::thread::sleep(Duration::from_millis(40));
        let held = status
            .lock()
            .map_err(|error| std::io::Error::other(error.to_string()))?
            .clone();
        assert_eq!(held.runs_executed, 0);
        assert_eq!(held.active_nanos, 0);
        assert!(held.debt_ticks.abs() < 0.000001);

        send(WorkerCommand::TransitionPicture {
            epoch: 1,
            tick: Tick(0),
            result: Ok(()),
        })?;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let observed = status
                .lock()
                .map_err(|error| std::io::Error::other(error.to_string()))?
                .clone();
            if observed.runs_executed >= 2 {
                assert!(observed.transition_picture_pending.is_none());
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Err(std::io::Error::other(
            "worker did not resume after exact transition-picture acknowledgement",
        ))
    })();
    let _ = sender.send(WorkerCommand::Transport(TransportCommand::Shutdown));
    thread
        .join()
        .map_err(|_| std::io::Error::other("worker panicked"))??;
    result
}

#[test]
fn stale_or_cancelled_preparation_cannot_unlock_an_epoch() -> std::io::Result<()> {
    let mut worker = preparing_worker(2)?;
    worker.finish_preparation(1, Ok(()));
    assert_eq!(worker.awaiting_preparation, Some(2));
    assert!(worker.apply(TransportCommand::Stop));
    worker.finish_preparation(2, Ok(()));
    assert!(worker.session.is_none());
    assert!(!worker.playing);
    assert!(!worker.execute_one());
    Ok(())
}

#[test]
fn failed_preparation_releases_the_session_and_reports_the_asset() -> std::io::Result<()> {
    let mut worker = preparing_worker(1)?;
    worker.finish_preparation(1, Err("map 312: missing archive".to_owned()));
    assert!(worker.session.is_none());
    assert!(!worker.playing);
    let status = worker
        .status
        .lock()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    assert!(!status.preparation_pending);
    assert!(
        matches!(&status.phase, PlaybackPhase::Failed { message } if message.contains("map 312"))
    );
    Ok(())
}

#[test]
fn pause_step_and_cancelled_seek_respect_preparation() -> std::io::Result<()> {
    let mut worker = preparing_worker(1)?;
    assert!(worker.apply(TransportCommand::Step(2)));
    assert!(!worker.execute_one());
    assert_eq!(worker.step_budget, 2);
    worker.seek(Tick(8));
    assert_eq!(worker.deferred_seek, Some(Tick(8)));
    assert_eq!(worker.seeks, 0);
    assert!(worker.apply(TransportCommand::CancelSeek));
    assert!(worker.apply(TransportCommand::Pause));
    worker.finish_preparation(1, Ok(()));
    assert!(!worker.playing);
    assert_eq!(worker.seeks, 0);
    assert_eq!(worker.step_budget, 2);
    assert!(worker.execute_one());
    Ok(())
}

#[test]
fn the_clock_never_drops_a_run_under_a_stalled_consumer() {
    let mut clock = clock();
    // One second of active time is exactly 60 Runs at the established rate.
    clock.advance(Duration::from_secs(1));
    assert_eq!(clock.due(), 60);
    // A consumer that stalls for another second does not remove any of
    // them: the outstanding count is the *sum*, never the newest window.
    clock.advance(Duration::from_secs(1));
    assert_eq!(clock.due(), 120);
    for _ in 0..120 {
        clock.completed();
    }
    assert_eq!(clock.due(), 0);
    assert_eq!(clock.executed(), 120);
    assert!(clock.debt_ticks().abs() < 1e-6);
}

#[test]
fn steady_state_debt_stays_within_one_tick() {
    let mut clock = clock();
    // One tick of active time, rounded the way the engine's own deadline
    // is: `ceil(N * 1e9 / 60)`. A floored 16,666,666 ns step would fall one
    // whole tick short over 600 steps, which is a measurement artefact
    // rather than a pacing fault.
    let step = Duration::from_nanos(16_666_667);
    for _ in 0..600 {
        clock.advance(step);
        for _ in 0..clock.due() {
            clock.completed();
        }
        assert!(
            clock.debt_ticks() < 1.0,
            "steady-state debt {} exceeded one tick",
            clock.debt_ticks()
        );
    }
    assert_eq!(clock.executed(), 600);
}

#[test]
fn debt_is_bounded_and_saturation_is_explicit() {
    let mut clock = clock();
    clock.advance(Duration::from_secs(60));
    assert!(clock.saturated());
    // Even saturated, the count offered is a real backlog to execute, and
    // executing it reduces the backlog rather than discarding it.
    assert_eq!(clock.due(), FixedStepClock::MAX_DEBT_TICKS);
    for _ in 0..FixedStepClock::MAX_DEBT_TICKS {
        clock.completed();
    }
    assert_eq!(clock.executed(), FixedStepClock::MAX_DEBT_TICKS);
    assert!(clock.saturated(), "the rest of the backlog is still owed");
}

#[test]
fn a_pause_accrues_no_active_time() {
    let mut clock = clock();
    clock.advance(Duration::from_millis(500));
    let executed = clock.due();
    for _ in 0..executed {
        clock.completed();
    }
    // A pause simply never calls advance; nothing becomes due.
    assert_eq!(clock.due(), 0);
    assert!(clock.until_next() > Duration::ZERO);
}

#[test]
fn rebasing_after_a_seek_puts_the_clock_at_the_destination() {
    let mut clock = clock();
    clock.advance(Duration::from_secs(1));
    clock.rebase(1800);
    assert_eq!(clock.executed(), 1800);
    assert_eq!(clock.due(), 0);
    assert!(clock.debt_ticks().abs() < 1.0);
}

#[test]
fn the_deadline_is_the_exact_rational_the_engine_states() {
    let rate = TickRate::default();
    // ceil(N * 1e9 / 60), the docs/fixed_step_runtime.md formula.
    assert_eq!(rate.deadline_nanos(1), 16_666_667);
    assert_eq!(rate.deadline_nanos(60), 1_000_000_000);
    let mut clock = FixedStepClock::new(rate);
    clock.advance(Duration::from_nanos(16_666_666));
    assert_eq!(clock.due(), 0, "a tick is not due one nanosecond early");
    clock.advance(Duration::from_nanos(1));
    assert_eq!(clock.due(), 1);
}

fn status_with_rows(count: usize, calibration: SimulationCalibration) -> SimulationStatus {
    SimulationStatus {
        stage_rows: (1..=count as i64)
            .map(|tick| RunStageRow {
                tick,
                script_world_ms: 0.20,
                animation_dynamics_ms: 0.30,
                publication_ms: 0.04,
                epilogue_ms: 0.01,
                total_ms: 0.55,
            })
            .collect(),
        calibration,
        ..SimulationStatus::default()
    }
}

#[test]
fn a_status_with_no_stage_rows_keeps_the_upper_bound_note() {
    let mut timings = crate::metrics::StageTimings::default();
    assert!(!record_run_stages(
        &mut timings,
        &SimulationStatus::default()
    ));
    assert_eq!(timings.note_of(Stage::ScriptWorld), Some(RUN_STAGE_NOTE));
    assert!(timings.note_of(Stage::AnimationDynamics).is_some());
    assert!(timings.note_of(Stage::Publication).is_some());
    // A noted row is not exclusive, so it must not be read against a
    // budget; the JSON says so through `exclusive: false`.
    assert_eq!(timings.cpu_proxy(), None);
}

#[test]
fn stage_rows_make_the_three_per_run_rows_exclusive_and_state_their_basis() {
    let mut timings = crate::metrics::StageTimings::default();
    // The fallback note first, so the clear is doing real work.
    annotate_run_stages(&mut timings);
    let status = status_with_rows(
        10,
        SimulationCalibration {
            runs_measured: 10,
            ..SimulationCalibration::default()
        },
    );
    assert!(record_run_stages(&mut timings, &status));
    for stage in [
        Stage::ScriptWorld,
        Stage::AnimationDynamics,
        Stage::Publication,
    ] {
        assert_eq!(timings.note_of(stage), None, "{stage:?} is exclusive now");
        assert_eq!(timings.stage(stage).map(StageSamples::count), Some(10));
    }
    assert_eq!(timings.cpu_proxy(), Some(crate::metrics::CPU_PROXY));
    assert_eq!(timings.calibrated(), Some(true));
    assert_eq!(timings.within_budget(Stage::Publication), Some(true));
}

#[test]
fn an_interrupted_or_seeking_window_is_reported_uncalibrated() {
    let mut timings = crate::metrics::StageTimings::default();
    let status = status_with_rows(
        4,
        SimulationCalibration {
            runs_measured: 4,
            interrupted_runs: 1,
            seeks: 0,
            silent_replays: 0,
        },
    );
    assert!(record_run_stages(&mut timings, &status));
    assert_eq!(timings.calibrated(), Some(false));
    assert!(status.calibration.statement().contains("NOT calibrated"));
}

#[test]
fn reset_title_transport_refuses_a_world_without_a_native_receipt() -> io::Result<()> {
    let mut worker = preparing_worker(31)?;
    worker.awaiting_preparation = None;
    worker.playing = false;
    worker.finish_audio_on_completion = true;
    let epoch = worker.epoch.load(Ordering::Acquire);
    let tick = worker.session.as_ref().unwrap().tick();
    let digest = worker.session.as_ref().unwrap().last_digest().to_owned();
    assert!(worker.apply(TransportCommand::StartTitleAfterReset {
        save_available: false
    }));
    assert_eq!(worker.epoch.load(Ordering::Acquire), epoch);
    assert_eq!(worker.session.as_ref().unwrap().tick(), tick);
    assert_eq!(worker.session.as_ref().unwrap().last_digest(), digest);
    assert!(
        worker.finish_audio_on_completion,
        "a refused reset cannot take the old audio lifetime"
    );
    assert!(!worker.native_title_admission_pending);
    assert!(matches!(
        worker.status.lock().unwrap().phase,
        PlaybackPhase::Failed { .. }
    ));
    Ok(())
}

#[test]
fn validated_native_restore_mode_is_applied_before_any_replayed_run() -> std::io::Result<()> {
    use crate::playback::VisualRestoreMode;
    let mut worker = preparing_worker(3)?;
    let session = worker
        .session
        .as_mut()
        .ok_or_else(|| std::io::Error::other("missing restore session"))?;
    VisualRestoreMode::Host.configure(session)?;
    assert!(!session.world().global_visual.source_qualified_video());
    VisualRestoreMode::NativeReference.configure(session)?;
    assert!(session.world().global_visual.source_qualified_video());
    assert_eq!(session.tick(), Tick(0));
    assert_eq!(session.world().global_visual.main_loop_serial, 0);
    session.run()?;
    let before = session.world().global_visual.clone();
    assert!(
        VisualRestoreMode::NativeReference
            .configure(session)
            .is_err()
    );
    assert_eq!(session.world().global_visual, before);
    Ok(())
}

#[path = "retained_title_handoff.rs"]
mod retained_title_handoff;
