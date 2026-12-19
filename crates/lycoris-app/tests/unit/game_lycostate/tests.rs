use super::*;

fn shutdown_game() -> Game {
    let args = Args::try_parse_from(["LycorisTales", "--smoke-frames", "1"]).unwrap();
    Game::with_settings(
        args,
        SettingsService::from_settings(
            GameSettings::default(),
            config::AppSettings::default(),
            SettingsOverrides::default(),
        ),
    )
}

#[test]
fn new_game_settings_can_pause_and_load_but_have_no_state_to_save() {
    use crate::settings_service::SettingsCaller;

    let mut game = shutdown_game();
    game.endpoint = Some(TitleEndpoint::NewGame);
    game.open_settings(SettingsCaller::NewGame);
    game.input_context = InputContext::Menus;
    assert!(game.runtime.is_none());
    assert!(game.shortcut_allowed(ApplicationAction::Pause));
    assert!(game.shortcut_allowed(ApplicationAction::LoadState));
    assert!(!game.shortcut_allowed(ApplicationAction::SaveState));
    game.keyboard_shortcuts(KeyCode::F5, "F5".into());
    assert!(!game.state_io.busy());
    assert!(game.state_io.message.is_none());

    game.keyboard_shortcuts(KeyCode::F6, "F6".into());
    game.poll_settings();
    assert!(game.state_io.paused() && game.settings_audio_paused);
    assert!(game.shortcut_allowed(ApplicationAction::LoadState));

    // A failed load must leave the paused menu in place.
    let (send, read) = mpsc::channel();
    game.state_io.read = Some(read);
    game.state_io.was_paused = true;
    game.state_io.busy = true;
    send.send(Err("invalid state".into())).unwrap();
    game.poll_state_io();
    assert!(!game.state_io.busy());
    assert!(game.state_io.paused());
    assert_eq!(
        game.settings_session.as_ref().unwrap().caller(),
        SettingsCaller::NewGame
    );
    game.keyboard_shortcuts(KeyCode::F6, "F6".into());
    game.poll_settings();
    assert!(!game.state_io.paused() && !game.settings_audio_paused);
}

#[test]
fn shutdown_collects_a_manual_write_and_only_runs_once() {
    let mut game = shutdown_game();
    let (tx, rx) = mpsc::sync_channel(0);
    game.state_io.write = Some(rx);
    let path = PathBuf::from("completed.lycostate");
    let worker_path = path.clone();
    let worker = std::thread::spawn(move || tx.send(Ok(worker_path)));
    game.shutdown();
    worker.join().unwrap().unwrap();
    assert!(game.state_io.write.is_none());
    assert_eq!(game.state_io.last_path, Some(path));
    assert!(game.shutdown);
    assert!(game.error.is_none());

    // A second pass through the fallback path must not reset the session again.
    game.field_mode = true;
    game.shutdown();
    assert!(game.field_mode);
}

#[test]
fn shutdown_reports_a_pending_game_save_failure_before_releasing_the_store() {
    let mut game = shutdown_game();
    let (tx, rx) = mpsc::channel();
    game.automatic_game_save = Some((3, 1, lycoris_engine::normal_save::SaveDecision::SaveIfEmpty));
    game.normal_save_capture = Some(rx);
    tx.send(Err("capture failed".into())).unwrap();
    game.shutdown();
    assert_eq!(
        game.error.as_deref(),
        Some("Could not save slot 3: capture failed")
    );
    assert!(game.normal_save_capture.is_none());
}

#[test]
fn shutdown_preserves_automatic_write_results_for_the_playtest_report() {
    let mut game = shutdown_game();
    let (tx, rx) = mpsc::channel();
    game.state_io.automatic_write = Some(AutomaticWrite { id: 7, result: rx });
    tx.send(Err("write failed".into())).unwrap();
    game.finish_automatic_state_on_exit();
    let outcome = game.take_automatic_state_result().unwrap();
    assert_eq!(outcome.id, 7);
    assert_eq!(outcome.result.err().as_deref(), Some("write failed"));
    assert!(game.state_io.automatic_write.is_none());
}

#[test]
fn shutdown_checks_pending_frames_and_preserves_prior_failures() {
    let mut game = shutdown_game();
    game.check_exit_captures(&[]);
    assert!(game.error.is_none());
    game.check_exit_captures(&[8, 15]);
    assert_eq!(
        game.error.as_deref(),
        Some("requested captures were not completed: [8, 15]")
    );
    game.error = Some("device lost".into());
    game.check_exit_captures(&[16]);
    assert_eq!(game.error.as_deref(), Some("device lost"));

    let mut interrupted = shutdown_game();
    interrupted.shutdown_reason = Some(lycoris_platform::shutdown::Reason::Interrupt);
    interrupted.check_exit_captures(&[8]);
    assert!(interrupted.error.is_none());
}

fn directory() -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("test timestamp")
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "lycoris-auto-state-test-{}-{stamp}",
        std::process::id()
    ));
    std::fs::create_dir(&directory).expect("test directory");
    directory
}

#[test]
fn rejected_state_load_preserves_the_open_menu_and_its_draft() {
    let args = Args::try_parse_from(["LycorisTales", "--smoke-frames", "1"]).unwrap();
    let mut game = Game::with_settings(
        args,
        SettingsService::from_settings(
            GameSettings::default(),
            config::AppSettings::default(),
            SettingsOverrides::default(),
        ),
    );
    game.open_settings(crate::settings_service::SettingsCaller::Camp);
    let session = game.settings_session.as_mut().unwrap();
    session.draft.app.audio.mute = !session.draft.app.audio.mute;
    let draft = session.draft.clone();
    let (tx, rx) = mpsc::channel();
    game.state_io.busy = true;
    game.state_io.read = Some(rx);
    game.poll_settings();
    assert!(game.settings_audio_paused);
    tx.send(Err("invalid file".into())).unwrap();
    game.poll_state_io();
    game.poll_settings();
    assert!(!game.state_io.busy());
    assert!(!game.settings_audio_paused);
    assert!(game.paused);
    assert!(game.settings_finishing.is_none());
    assert_eq!(game.settings_session.as_ref().unwrap().draft, draft);
}

#[test]
fn automatic_capture_holds_media_without_requesting_manual_pause() {
    let mut io = StateIo::new(None, false, None);
    io.busy = true;
    assert!(io.paused(), "a manual state dialog still pauses its caller");
    io.automatic_capture = Some(AutomaticCapture {
        id: 1,
        path: PathBuf::from("capture.lycostate"),
        max_bytes: 1024,
        epoch: 1,
        generation: 1,
        was_running: true,
        started: Instant::now(),
        previous_message: None,
    });
    assert!(io.automatic_snapshot_pending());
    assert!(io.busy_for_settings());
    assert!(
        !io.paused(),
        "automatic snapshots preserve the caller's input state"
    );
    io.manual_pause = true;
    assert!(
        io.paused(),
        "the player's Pause choice still owns the transport"
    );
}

#[test]
fn automatic_release_preserves_strict_manual_and_failed_stops() {
    assert!(automatic_resume_allowed(
        true,
        true,
        false,
        false,
        false,
        &PlaybackPhase::Paused
    ));
    assert!(!automatic_resume_allowed(
        true,
        true,
        false,
        false,
        true,
        &PlaybackPhase::Paused
    ));
    assert!(!automatic_resume_allowed(
        true,
        true,
        true,
        false,
        false,
        &PlaybackPhase::Paused
    ));
    assert!(!automatic_resume_allowed(
        true,
        false,
        false,
        false,
        false,
        &PlaybackPhase::Paused
    ));
    assert!(!automatic_resume_allowed(
        false,
        true,
        false,
        false,
        false,
        &PlaybackPhase::Paused
    ));
    assert!(!automatic_resume_allowed(
        true,
        true,
        false,
        false,
        false,
        &PlaybackPhase::Failed {
            message: "picture refused".into()
        }
    ));
}

#[test]
fn automatic_admission_waits_for_title_startup_transport_and_picture() {
    let mut io = StateIo::new(None, false, None);
    // ChangeTitle has queued Play, but the worker still reports its warm-up
    // Paused tick 0. Capturing here would consume Play with was_running=false.
    assert!(!io.automatic_boundary_ready(&PlaybackPhase::Paused, false, true));
    assert!(!io.automatic_boundary_ready(&PlaybackPhase::Paused, false, false));
    // Applying Play alone is insufficient: retain the opaque boot image until
    // the title's native camera picture finishes its own host handshake.
    assert!(!io.automatic_boundary_ready(&PlaybackPhase::Playing, false, true));
    assert!(io.automatic_boundary_ready(&PlaybackPhase::Playing, false, false));
    // A strict first-Run stop can never deliver the future camera picture.
    // Its boundary and a user-owned pause remain inspectable without resume.
    assert!(io.automatic_boundary_ready(&PlaybackPhase::Paused, true, true));
    io.manual_pause = true;
    assert!(io.automatic_boundary_ready(&PlaybackPhase::Paused, false, true));
    assert!(!automatic_resume_allowed(
        false,
        true,
        true,
        false,
        false,
        &PlaybackPhase::Paused
    ));
}

#[test]
fn automatic_publish_never_replaces_an_existing_destination() {
    let directory = directory();
    let staged = directory.join("staged.lycostate");
    let destination = directory.join("captured.lycostate");
    std::fs::write(&staged, b"new state").expect("stage");
    std::fs::write(&destination, b"existing user state").expect("existing state");
    assert!(publish_automatic_state(&staged, &destination, 1024).is_err());
    assert_eq!(
        std::fs::read(&destination).expect("existing bytes"),
        b"existing user state"
    );
    std::fs::remove_file(staged).expect("remove stage");
    std::fs::remove_file(destination).expect("remove destination");
    std::fs::remove_dir(directory).expect("remove test directory");
}

#[test]
fn automatic_publish_budget_failure_leaves_no_fake_destination() {
    let directory = directory();
    let staged = directory.join("staged.lycostate");
    let destination = directory.join("captured.lycostate");
    std::fs::write(&staged, b"state bytes").expect("stage");
    let error = publish_automatic_state(&staged, &destination, 3).expect_err("budget refusal");
    assert!(error.to_string().contains("exceeding"));
    assert!(!destination.exists());
    publish_automatic_state(&staged, &destination, 11).expect("publish complete stage");
    std::fs::remove_file(staged).expect("remove stage");
    assert_eq!(
        std::fs::read(&destination).expect("published bytes"),
        b"state bytes"
    );
    std::fs::remove_file(destination).expect("remove destination");
    std::fs::remove_dir(directory).expect("remove test directory");
}

#[test]
fn a_finished_save_or_load_message_leaves_after_its_hold() {
    let mut io = StateIo::new(None, false, None);
    io.show_result("Saved state.lycostate".into());
    assert!(!io.expire_result(Instant::now()), "a fresh result stays");
    assert!(io.expire_result(Instant::now() + STATE_RESULT_HOLD));
    assert_eq!(
        io.message, None,
        "running play shows nothing after the hold"
    );

    // Still paused: the pause hint comes back in its place.
    io.manual_pause = true;
    io.show_result(format!("State loaded · {PAUSE_HINT}"));
    assert!(io.expire_result(Instant::now() + STATE_RESULT_HOLD));
    assert_eq!(io.message.as_deref(), Some(PAUSE_HINT));

    // A newer message (another save's progress) is not the timed one.
    io.manual_pause = false;
    io.show_result("Saved state.lycostate".into());
    io.message = Some("Pausing to capture state…".into());
    assert!(!io.expire_result(Instant::now() + STATE_RESULT_HOLD));
    assert_eq!(io.message.as_deref(), Some("Pausing to capture state…"));
}
