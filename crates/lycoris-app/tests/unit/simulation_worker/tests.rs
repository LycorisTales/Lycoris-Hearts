use super::*;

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
        play_request(),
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
fn pending_normal_save_gets_terminal_stop_and_pause_replies() -> std::io::Result<()> {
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
    for action in 0..2 {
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

fn play_request() -> PlayRequest {
    PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        speaker_angles: None,
        // The dual-voice lane is off in these fixtures (owner's enhancement, off by default).
        recording: None,
        primary_voice_source: None,
        primary_voice_plan: Default::default(),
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
        lens_flare_coverage: LensFlareCoverageSender::default(),
        view_extent: ViewExtentSlot::default(),
        host_frames: HostFrameSlot::default(),
        host_frames_seen: 0,
        host_frame_at: None,
        hold_clock_at: Instant::now(),
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: VecDeque::new(),
        window_capture_fast_forward_lead: None,
        scripted_pad: Vec::new(),
        confirm_swapped: false,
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
        request: play_request(),
        mailbox: Arc::new(SnapshotMailbox::new(3)),
        audio: AudioAttachment::default(),
        bgm: None,
        title_bgm: None,
        bgm_frozen_for_host: false,
        settings_music_retained: false,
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
        cancel_start: Arc::new(AtomicBool::new(false)),
        freeze_for_capture: Arc::new(AtomicBool::new(false)),
        epoch: Arc::new(AtomicU64::new(epoch)),
        session: Some(session),
        pending_normal_save_reply: None,
        pending_native_save_reply: None,
        clock: clock(),
        playing: true,
        halted: false,
        run_recoveries: Default::default(),
        awaiting_preparation: Some(epoch),
        first_picture_policy: FirstPicturePolicy::Unobserved,
        first_picture_armed: false,
        awaiting_first_picture: None,
        first_picture_started: None,
        first_picture_timeout: FIRST_PICTURE_TIMEOUT,
        initial_picture_requested: false,
        step_budget: 0,
        resync: true,
        measuring: std::cell::Cell::new(false),
        interrupted_runs: std::cell::Cell::new(0),
        runs_measured: 0,
        restore_snapshot: None,
        restored: None,
        event_skipping: false,
        event_skip_runs: 0,
        event_skip_started: None,
        event_skip_resume: false,
        run_observer: None,
        preparation: None,
    })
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
    let before = worker.session.as_ref().unwrap().last_digest().to_owned();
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
        worker.session.as_ref().unwrap().last_digest().to_owned(),
        before
    );
    assert_eq!(worker.clock.executed(), executed);
    assert_eq!(worker.status.lock().unwrap().phase, status.phase);
    assert!(!worker.playing);
    worker.halted = true;
    assert!(
        worker.settings_music(31).is_err(),
        "a runtime stop cannot restart sound"
    );
    Ok(())
}

/// Run `body` on a thread with the simulation worker's own stack
/// (`SIMULATION_STACK_BYTES`). Saving and loading a whole-session snapshot
/// recurses deeper than the default 2 MB test thread allows; the worker
/// itself always has the larger stack.
fn on_worker_stack<T: Send + 'static>(body: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .name("simulation-test".to_owned())
        .stack_size(SIMULATION_STACK_BYTES)
        .spawn(body)
        .expect("test thread")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[test]
fn tick_zero_accuracy_stop_captures_and_restores_without_advancing() -> std::io::Result<()> {
    on_worker_stack(|| {
        let mut source = preparing_worker(1)?;
        source
            .session
            .as_mut()
            .expect("source session")
            .halt_for_accuracy(lycoris_engine::accuracy::UnsupportedBehavior::new(
                "SC17",
                "unowned loading manager bit 0x0040",
                1,
            ));
        let (reply, receiver) = sync_channel(1);
        source.capture_lycostate(reply);
        let saved = receiver
            .recv()
            .map_err(std::io::Error::other)?
            .map_err(std::io::Error::other)?;
        assert_eq!(saved.tick, 0);
        assert!(!saved.digest.is_empty());
        assert!(!saved.bytes.is_empty());

        // A load installs into a fresh session before visual preparation and
        // publishes the boundary after it; no Run executes in between.
        let mut restored = preparing_worker(2)?;
        let installed = restored
            .session
            .as_mut()
            .expect("restored session")
            .install_snapshot(&saved.bytes, lycoris_snapshot::CODEC)?;
        assert_eq!(installed.tick, 0);
        restored.restored = Some(RestoredBoundary {
            tick: installed.tick,
            saved_digest: saved.digest.clone(),
        });
        let generation = restored
            .session
            .as_ref()
            .expect("restored session")
            .generation();
        restored.mailbox.retire(generation, 2);
        restored.restore_lycostate();
        assert!(restored.restored.is_none());
        assert!(restored.halted, "the saved runtime stop is session state");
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
    })
}

#[test]
fn render_faults_never_pause_playback() -> std::io::Result<()> {
    let mut worker = preparing_worker(7)?;
    for (epoch, fault) in [
        (
            6,
            lycoris_engine::accuracy::UnsupportedBehavior::new(
                "RP01",
                "draw from retired picture epoch",
                3,
            ),
        ),
        (
            7,
            lycoris_engine::accuracy::UnsupportedBehavior::new("RP01", "current picture draw", 4),
        ),
    ] {
        worker.apply_accuracy_fault(epoch, fault);
        assert!(worker.playing && !worker.halted);
        assert!(
            worker
                .session
                .as_ref()
                .expect("live session")
                .accuracy_stop()
                .is_none()
        );
        let status = worker
            .status
            .lock()
            .map_err(|error| io::Error::other(error.to_string()))?;
        assert!(status.unsupported_pause.is_none());
        assert!(matches!(status.phase, PlaybackPhase::Preparing));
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
fn pause_and_play_during_skip_wait_for_the_restored_boundary() -> io::Result<()> {
    use lycoris_audio::playback_service::{
        AudioPlaybackService, ServiceConfig, SimulatedSink, session_publication_channel,
    };
    let (sender, source, link) = session_publication_channel(1);
    let service = AudioPlaybackService::start(
        ServiceConfig::default(),
        source,
        SimulatedSink::try_new(48_000, 48_000, 8192)?,
    )?;
    let lane = crate::audio_lane::AudioLane::from_test_service(service, sender, link);
    let audio = lane.control_handle().unwrap();
    let wait_paused = |paused| {
        let deadline = Instant::now() + Duration::from_secs(3);
        while audio.bgm_delivery_paused() != paused {
            assert!(
                Instant::now() < deadline,
                "audio pause state did not become {paused}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let mut worker = preparing_worker(4)?;
    worker.awaiting_preparation = None;
    worker.audio.control = Some(audio.clone());
    for tick in [Tick(2365), Tick(6769)] {
        worker.begin_event_skip();
        wait_paused(true);
        worker.apply(TransportCommand::Pause);
        worker.apply(TransportCommand::Play);
        assert!(worker.event_skipping);
        worker.event_skipping = false;
        worker.playing = false;
        worker.event_skip_resume = true;
        worker.awaiting_first_picture = Some((4, tick));
        worker.apply(TransportCommand::Pause);
        assert!(!worker.event_skip_resume);
        worker.apply(TransportCommand::Play);
        assert!(audio.bgm_delivery_paused());
        worker.finish_first_picture(4, tick, Ok(()));
        wait_paused(false);
        assert!(worker.playing);
        assert!(!worker.status.lock().unwrap().event_skip);
    }

    // A real pause must win if there was no later Play.
    worker.awaiting_first_picture = Some((4, Tick(7000)));
    worker.event_skip_resume = true;
    worker.update(|status| status.event_skip = true);
    worker.apply(TransportCommand::Pause);
    wait_paused(true);
    worker.finish_first_picture(4, Tick(7000), Ok(()));
    assert!(!worker.playing && !worker.status.lock().unwrap().event_skip);

    // When the movie owns the screen there is no first picture to release.
    worker.restored = Some(RestoredBoundary {
        tick: 7001,
        saved_digest: Default::default(),
    });
    worker.update(|status| status.event_skip = true);
    worker.apply(TransportCommand::Play);
    assert!(!worker.playing && worker.event_skip_resume);
    worker.restored = None;
    worker.finish_restored_playback();
    wait_paused(false);
    assert!(worker.playing && !worker.status.lock().unwrap().event_skip);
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

/// Run the actual command/debt loop, including a Step budget interrupted by
/// the wait for the first picture. The bounded sleep models a host that has not painted yet.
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
fn opaque_fade_hold_stops_runs_and_debt_until_exact_acknowledgement() -> std::io::Result<()> {
    assert_transition_picture_hold(TransitionPicture::OpaqueFade)
}

#[test]
fn a_transition_hold_keeps_its_time_while_the_game_picture_is_not_shown() -> io::Result<()> {
    let mut worker = preparing_worker(5)?;
    worker.awaiting_preparation = None;
    let now = Instant::now();
    let (Some(last_frame), Some(armed)) = (
        now.checked_sub(Duration::from_secs(30)),
        now.checked_sub(Duration::from_secs(20)),
    ) else {
        return Ok(());
    };
    // Settings has covered the game for 30 seconds; the hold armed 20 seconds ago.
    worker.host_frame_at = Some(last_frame);
    worker.hold_clock_at = armed;
    worker.awaiting_transition_picture = Some((5, Tick(3), TransitionPicture::OpaqueFade));
    worker.transition_picture_started = Some(armed);
    worker.stop_hold_clocks_while_unseen(now);
    worker.expire_transition_picture(now);
    assert!(worker.awaiting_transition_picture.is_some());
    assert!(!matches!(
        worker.status.lock().unwrap().phase,
        PlaybackPhase::Failed { .. }
    ));

    // The game picture shows again: the hold's clock runs from here.
    worker.host_frames.mark();
    worker.stop_hold_clocks_while_unseen(now);
    worker.expire_transition_picture(now + FIRST_PICTURE_TIMEOUT);
    assert!(worker.awaiting_transition_picture.is_none());
    Ok(())
}

#[test]
fn a_hidden_window_releases_picture_holds_at_once() -> io::Result<()> {
    let mut worker = preparing_worker(7)?;
    worker.awaiting_preparation = None;
    worker.awaiting_transition_picture = Some((7, Tick(5), TransitionPicture::OpaqueFade));
    worker.transition_picture_started = Some(Instant::now());
    // Visible: the hold waits for its painted picture.
    worker.release_holds_while_hidden();
    assert!(worker.awaiting_transition_picture.is_some());
    // On another Space nothing can be painted: the game carries on.
    worker.host_frames.set_hidden(true);
    worker.release_holds_while_hidden();
    assert!(worker.awaiting_transition_picture.is_none());
    assert!(worker.playing);
    assert!(!matches!(
        worker.status.lock().unwrap().phase,
        PlaybackPhase::Failed { .. }
    ));
    Ok(())
}

#[test]
fn an_unacknowledged_transition_hold_releases_without_failing_playback() -> io::Result<()> {
    let mut worker = preparing_worker(6)?;
    worker.awaiting_preparation = None;
    let now = Instant::now();
    let Some(armed) = now.checked_sub(FIRST_PICTURE_TIMEOUT + Duration::from_secs(1)) else {
        return Ok(());
    };
    worker.awaiting_transition_picture = Some((6, Tick(4), TransitionPicture::OpaqueFade));
    worker.transition_picture_started = Some(armed);
    worker.stop_hold_clocks_while_unseen(now);
    worker.expire_transition_picture(now);
    assert!(worker.awaiting_transition_picture.is_none());
    assert!(worker.playing);
    let status = worker.status.lock().unwrap();
    assert!(!matches!(status.phase, PlaybackPhase::Failed { .. }));
    assert!(
        status
            .diagnostics
            .iter()
            .any(|note| note.contains("OpaqueFade picture admission")
                && note.contains("playback continued"))
    );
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
    let before = worker.session.as_ref().unwrap().last_digest().to_owned();
    assert!(!worker.execute_one());
    assert_eq!(worker.clock.executed(), 6);
    assert_eq!(
        worker.session.as_ref().unwrap().last_digest().to_owned(),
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
fn rebasing_puts_the_clock_at_the_restored_tick() {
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

#[test]
fn reset_title_transport_refuses_a_world_without_a_reset_receipt() -> io::Result<()> {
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
fn scheduled_pad_edges_land_on_the_entry_tick() {
    let schedule = [(209_240, 0x0008, [128; 4]), (209_244, 0, [128; 4])];
    let before = scheduled_pad(&schedule, 209_239);
    assert_eq!((before.held, before.pressed, before.released), (0, 0, 0));
    assert!(before.connected);
    let press = scheduled_pad(&schedule, 209_240);
    assert_eq!(
        (press.held, press.pressed, press.released),
        (0x0008, 0x0008, 0)
    );
    let held = scheduled_pad(&schedule, 209_241);
    assert_eq!((held.held, held.pressed, held.released), (0x0008, 0, 0));
    let release = scheduled_pad(&schedule, 209_244);
    assert_eq!(
        (release.held, release.pressed, release.released),
        (0, 0, 0x0008)
    );
    let cross = scheduled_pad(&[(5, 0x4000, [128, 0, 128, 128])], 5);
    assert_eq!((cross.pressure[6], cross.sticks[1]), (255, 0));
}
