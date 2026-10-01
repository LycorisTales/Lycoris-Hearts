use super::*;
#[test]
fn returning_title_waits_for_its_initialized_picture_before_starting() {
    let mut boot = BootController::return_from_load_menu();
    let pad = Ps2PadState::default();
    boot.tick(&pad, BootFeedback::default());
    assert_eq!(boot.state(), BootState::LoadTitle);

    // A queued PrepareInitialPicture still exposes the worker's idle epoch0.
    // Then preparation can finish before the presenter or its acknowledgment.
    for (runtime, picture, tick, preparing, awaiting_paint) in [
        (0, 0, None, false, false),
        (0, 0, Some(0), false, false),
        (2, 1, Some(90), false, false),
        (2, 2, None, true, false),
        (2, 2, Some(0), true, false),
        (2, 2, Some(0), false, true),
    ] {
        let ready = title_initial_picture_ready(runtime, picture, tick, preparing, awaiting_paint);
        assert!(
            !ready,
            "title startup must wait for its own acknowledged initial picture"
        );
        let requests = boot.tick(
            &pad,
            BootFeedback {
                map_loading: !ready,
                ..Default::default()
            },
        );
        assert!(requests.is_empty());
        assert_eq!(boot.state(), BootState::LoadTitle);
    }
    assert!(title_initial_picture_ready(2, 2, Some(0), false, false));
    assert!(matches!(
        boot.tick(&pad, BootFeedback::default()).as_slice(),
        [BootRequest::ChangeMap { .. }]
    ));
    assert!(
        boot.tick(&pad, BootFeedback::default())
            .iter()
            .any(|request| matches!(request, BootRequest::StartTitleScript { .. }))
    );
    // The existing second barrier still waits for the native post-start camera.
    assert!(!title_picture_ready(Some(2), 2, Some(0), true));
    assert!(title_picture_ready(Some(2), 2, Some(1), true));
}
#[test]
fn title_transition_rejects_warmup_stale_epoch_and_unpublished_camera() {
    assert!(!title_picture_ready(Some(4), 4, Some(0), true));
    assert!(!title_picture_ready(Some(4), 3, Some(100), true));
    assert!(!title_picture_ready(Some(4), 4, Some(1), false));
    assert!(!title_picture_ready(Some(4), 4, None, true));
    assert!(title_picture_ready(Some(4), 4, Some(1), true));
    assert!(!title_picture_ready(None, 4, Some(1), true));
}
#[test]
fn new_game_and_interactive_continue_retain_audio_at_title_script_eof() {
    let flags = lycoris_engine::boot::TitleScriptFlags {
        progress: 3,
        selection: 1,
    };
    assert!(
        worker_audio_completion_request(false).is_none(),
        "title EOF must remain open until the host selects its next owner"
    );
    assert!(matches!(
        worker_audio_completion_request(true),
        Some(TransportCommand::FinishAudioOnCompletion)
    ));
    assert!(retains_title_menu_audio(false, flags, None));
    assert!(!retains_title_menu_audio(true, flags, None));
    assert!(!retains_title_menu_audio(false, flags, Some(1)));
    for selection in [0, 3] {
        let new_game = lycoris_engine::boot::TitleScriptFlags {
            progress: 3,
            selection,
        };
        assert!(retains_title_menu_audio(false, new_game, None));
        assert!(retains_title_menu_audio(false, new_game, Some(1)));
        assert!(!retains_title_menu_audio(true, new_game, None));
    }
    for progress in [0, 1, 2] {
        assert!(!retains_title_menu_audio(
            false,
            lycoris_engine::boot::TitleScriptFlags {
                progress,
                selection: 0
            },
            None
        ));
    }
}
