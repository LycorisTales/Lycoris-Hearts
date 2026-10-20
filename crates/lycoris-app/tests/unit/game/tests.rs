use super::movie_cycle_failure;

#[test]
fn native_history_capture_is_opt_in_and_keeps_the_window_requests() {
    use clap::Parser;
    assert!(super::Args::try_parse_from(["lycoris-game", "--capture-native-history"]).is_err());
    for native in [false, true] {
        let mut argv = vec![
            "lycoris-game",
            "--capture-ticks",
            "7,7,8",
            "--capture-dir",
            "captures",
        ];
        if native {
            argv.push("--capture-native-history");
        }
        let game = super::Game::with_settings(
            super::Args::try_parse_from(argv).unwrap(),
            crate::settings_service::SettingsService::from_settings(
                Default::default(),
                Default::default(),
                Default::default(),
            ),
        );
        assert_eq!(
            game.captures
                .iter()
                .map(|request| request.tick)
                .collect::<Vec<_>>(),
            [7, 8]
        );
        assert_eq!(
            game.captures[0].path,
            std::path::Path::new("captures/tick-000007.png")
        );
        if native {
            assert_eq!(
                game.native_history_captures
                    .iter()
                    .map(|request| request.tick)
                    .collect::<Vec<_>>(),
                [7, 8]
            );
            assert_eq!(
                game.native_history_captures[0].path,
                std::path::Path::new("captures/tick-000007.native-h.png")
            );
        } else {
            assert!(game.native_history_captures.is_empty());
        }
    }
}

#[test]
fn game_backend_option_is_explicit_and_defaults_to_existing_auto_policy() {
    use crate::backend_selection::BackendRequest;
    use clap::Parser;
    assert_eq!(
        super::Args::try_parse_from(["lycoris-game"])
            .unwrap()
            .backend,
        BackendRequest::Auto
    );
    for (name, expected) in [
        ("dx12", BackendRequest::Dx12),
        ("vulkan", BackendRequest::Vulkan),
    ] {
        let args = super::Args::try_parse_from(["lycoris-game", "--backend", name]).unwrap();
        let game = super::Game::with_settings(
            args,
            crate::settings_service::SettingsService::from_settings(
                Default::default(),
                Default::default(),
                Default::default(),
            ),
        );
        assert_eq!(game.backend, expected);
    }
    assert!(super::Args::try_parse_from(["lycoris-game", "--backend", "unknown"]).is_err());
}

#[test]
fn supplied_sources_transition_on_the_same_game_and_retire_old_validation() -> std::io::Result<()> {
    use crate::audio_language::AudioLanguage;
    use crate::settings_service::{SettingsCaller, SettingsOverrides, SettingsService};
    use clap::Parser;
    use lycoris_core::GameBuild;
    use lycoris_render::font_glyphs::MessageFont;
    use std::path::PathBuf;
    let (Some(usa), Some(japan)) = (
        std::env::var_os("LYCORIS_USA_ISO"),
        std::env::var_os("LYCORIS_JAPAN_ISO"),
    ) else {
        eprintln!(
            "skipped: supply both regional ISO paths for the in-process source transition test"
        );
        return Ok(());
    };
    let usa = PathBuf::from(usa);
    let japan = PathBuf::from(japan);
    let save_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-fixtures/source-transitions")
        .join(format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    for with_alternate in [true, false] {
        let args = super::Args::try_parse_from([
            "lycoris-game",
            "--smoke-frames",
            "1",
            "--save-dir",
            save_root.to_str().unwrap(),
        ])
        .unwrap();
        let mut app = crate::config::AppSettings::default();
        app.audio.enabled = false;
        app.audio.volume = 0.25;
        app.message_font.mode = MessageFont::TektonPro;
        if with_alternate {
            app.audio.primary_language = Some(AudioLanguage::English);
            app.audio.alternate_voice_source = Some(japan.clone());
        }
        let service = SettingsService::from_settings(
            super::GameSettings::default(),
            app,
            SettingsOverrides::default(),
        );
        let mut game = super::Game::with_settings(args, service);
        game.attach(usa.clone());
        game.pending_source_setup = None;
        game.finish_source_setup(usa.clone());
        assert!(game.error.is_none(), "{:?}", game.error);
        assert_eq!(game.normal_save_build, Some(GameBuild::Usa));
        assert_eq!(
            game.playback_settings.message_font.mode,
            MessageFont::TektonPro
        );
        assert_eq!(
            game.playback_settings.audio.primary_language,
            Some(AudioLanguage::English)
        );
        let mut old_session = game
            .settings_service
            .as_ref()
            .unwrap()
            .begin_session(SettingsCaller::Application);
        old_session.set_blocking_operation(Some("old source validation".into()));
        game.settings_session = Some(old_session);
        let (send, reply) = std::sync::mpsc::channel();
        game.settings_audio_validation =
            Some(super::settings_host::AudioSourceValidation::for_test(
                usa.clone(),
                japan.clone(),
                reply,
            ));
        let old_result = game.settings_alternate_audio.clone();
        game.attach(japan.clone());
        assert!(game.settings_audio_validation.is_none());
        assert!(game.settings_session.is_none());
        assert!(game.settings_audio_status.is_none());
        assert!(game.settings_alternate_audio.is_none());
        assert!(
            send.send(old_result.ok_or_else(|| std::io::Error::other("old source result")))
                .is_err()
        );
        game.pending_source_setup = None;
        game.finish_source_setup(japan.clone());
        assert!(game.error.is_none(), "{:?}", game.error);
        assert_eq!(game.normal_save_build, Some(GameBuild::Japan));
        assert_eq!(
            game.playback_settings.message_font.mode,
            MessageFont::GameGlyphs
        );
        assert_eq!(
            game.playback_settings.audio.primary_language,
            Some(AudioLanguage::Japanese)
        );
        assert_eq!(game.playback_settings.audio.alternate_voice_source, None);
        assert!(game.settings_alternate_audio.is_none());
        let service = game.settings_service.as_ref().unwrap();
        assert_eq!(service.configured().app.audio.primary_language, None);
        assert_eq!(
            service.persisted().app.message_font.mode,
            MessageFont::TektonPro
        );
        assert_eq!(service.persisted().app.audio.alternate_voice_source, None);
        let session = service.begin_session(SettingsCaller::Application);
        assert_eq!(session.draft.app.message_font.mode, MessageFont::GameGlyphs);
        assert!(!session.dirty());
        let resolution =
            crate::audio_language::resolve_primary_source(&japan, &service.configured().app.audio)?;
        assert_eq!(resolution.configured, AudioLanguage::Japanese);
        assert_eq!(resolution.effective, AudioLanguage::Japanese);
        assert_eq!(resolution.primary_voice_source, None);
        let overlay = crate::live_message::OverlayAssets::load_with_font(
            &japan,
            &game.playback_settings.message_font,
        )?;
        assert_eq!(overlay.message_font, MessageFont::GameGlyphs);

        game.attach(usa.clone());
        game.pending_source_setup = None;
        game.finish_source_setup(usa.clone());
        assert!(game.error.is_none(), "{:?}", game.error);
        assert_eq!(
            game.playback_settings.message_font.mode,
            MessageFont::TektonPro
        );
        assert_eq!(
            game.playback_settings.audio.primary_language,
            Some(AudioLanguage::English)
        );
        assert_eq!(game.playback_settings.audio.alternate_voice_source, None);
        assert_eq!(
            game.settings_service
                .as_ref()
                .unwrap()
                .persisted()
                .app
                .audio
                .primary_language,
            None
        );
        assert_eq!(game.playback_settings.audio.volume, 0.25);
        assert!(
            !save_root.exists(),
            "setup must not create normal saves or live preference files"
        );
    }
    Ok(())
}

#[test]
fn late_startup_failure_restores_source_selection_and_retry_restarts_boot() {
    use clap::Parser;
    use lycoris_engine::boot::{BootController, BootRequest, BootState};
    use std::path::PathBuf;

    let args = super::Args::try_parse_from(["lycoris-game", "--smoke-frames", "1"]).unwrap();
    let mut game = super::Game::new(args);
    game.attach(PathBuf::from("first.iso"));
    game.pending_source_setup = None;
    game.boot = BootController::from_snapshot(BootState::LogoFadeIn, 15, None);
    game.logo_visible = true;
    game.fade = Some((false, 15, 30));
    game.deferred_boot_picture.push(BootRequest::ShowLogo);
    game.error = Some("Invalid game source".to_owned());

    game.recover_failed_startup();

    assert!(
        game.source.is_none(),
        "the splash must expose source selection"
    );
    assert!(game.pending_source_setup.is_none());
    assert_eq!(game.boot.state(), BootState::Init);
    assert!(!game.logo_visible);
    assert!(game.fade.is_none());
    assert!(game.deferred_boot_picture.is_empty());
    assert_eq!(game.error.as_deref(), Some("Invalid game source"));

    game.attach(PathBuf::from("retry.iso"));

    assert!(game.error.is_none());
    assert_eq!(
        game.source.as_deref(),
        Some(std::path::Path::new("retry.iso"))
    );
    assert_eq!(game.boot.state(), BootState::Init);
    assert!(game.pending_source_setup.is_some());
}

#[test]
fn save_storage_requires_identity_and_source_changes_clear_pending_saves() -> std::io::Result<()> {
    use clap::Parser;
    use lycoris_core::GameBuild;
    let args =
        super::Args::try_parse_from(["lycoris-game", "--save-dir", "test-save-root"]).unwrap();
    let mut game = super::Game::new(args);
    assert!(game.normal_saves.is_none());
    assert!(game.normal_save_store().is_err());
    game.select_save_store(GameBuild::Usa)?;
    assert_eq!(
        game.normal_save_store()?.directory(),
        std::path::Path::new("test-save-root/eng")
    );
    game.select_save_store(GameBuild::Japan)?;
    assert_eq!(
        game.normal_save_store()?.directory(),
        std::path::Path::new("test-save-root/jpn")
    );
    assert!(game.select_save_store(GameBuild::Unknown).is_err());
    assert!(game.normal_saves.is_none());
    assert_eq!(game.normal_save_build, None);
    game.select_save_store(GameBuild::Usa)?;
    game.automatic_game_save = Some((3, 1, lycoris_engine::normal_save::SaveDecision::SaveIfEmpty));
    let (_sender, receiver) = std::sync::mpsc::channel();
    game.normal_save_capture = Some(receiver);
    game.attach(std::path::PathBuf::from("next-source"));
    assert!(game.normal_saves.is_none());
    assert_eq!(game.normal_save_build, None);
    assert!(game.normal_save_capture.is_none());
    assert!(game.automatic_game_save.is_none());
    Ok(())
}
#[test]
fn first_game_picture_starts_with_wide_projection() {
    use clap::Parser;
    let args = super::Args::try_parse_from(["lycoris-game"]).expect("default args");
    let game = super::Game::new(args);
    assert_eq!(game.settings.aspect_ratio, super::AspectRatio::Wide16x9);
    assert_eq!(
        game.presenter.display,
        lycoris_render::view::DisplayMode::SixteenNine
    );
    assert_eq!(game.boot.state(), lycoris_engine::boot::BootState::Init);
    assert_eq!(game.continue_slot, None);
}
#[test]
fn neutral_verification_transition_allows_later_debug_hold_without_weakening_physical_release() {
    let mut movement_pending = true;
    let mut movement_blocked = 0;
    assert_eq!(
        super::release_held_after_transition(
            lycoris_engine::pad::UP | lycoris_engine::pad::CROSS,
            &mut movement_pending,
            &mut movement_blocked
        ),
        lycoris_engine::pad::UP
    );
    assert_eq!(
        super::release_held_after_transition(
            lycoris_engine::pad::UP | lycoris_engine::pad::CROSS,
            &mut movement_pending,
            &mut movement_blocked
        ),
        lycoris_engine::pad::UP
    );
    assert_eq!(
        super::release_held_after_transition(
            lycoris_engine::pad::UP,
            &mut movement_pending,
            &mut movement_blocked
        ),
        lycoris_engine::pad::UP
    );
    assert_eq!(
        super::release_held_after_transition(
            lycoris_engine::pad::UP | lycoris_engine::pad::CROSS,
            &mut movement_pending,
            &mut movement_blocked
        ),
        lycoris_engine::pad::UP | lycoris_engine::pad::CROSS
    );

    let mut pending = true;
    let mut blocked = 0;
    assert_eq!(
        super::release_held_after_transition(0, &mut pending, &mut blocked),
        0
    );
    for _ in 0..4 {
        assert_eq!(
            super::release_held_after_transition(
                lycoris_engine::pad::R1,
                &mut pending,
                &mut blocked
            ),
            lycoris_engine::pad::R1
        );
    }
    pending = true;
    assert_eq!(
        super::release_held_after_transition(
            lycoris_engine::pad::CROSS,
            &mut pending,
            &mut blocked
        ),
        0
    );
    assert_eq!(
        super::release_held_after_transition(
            lycoris_engine::pad::CROSS,
            &mut pending,
            &mut blocked
        ),
        0
    );
    assert_eq!(
        super::release_held_after_transition(0, &mut pending, &mut blocked),
        0
    );
    assert_eq!(
        super::release_held_after_transition(
            lycoris_engine::pad::CROSS,
            &mut pending,
            &mut blocked
        ),
        lycoris_engine::pad::CROSS
    );
}

#[test]
fn mouse_flood_and_picture_backlog_cannot_bypass_frame_deadline() {
    let start = std::time::Instant::now();
    let mut deadline = start;
    let mut paints = 0;
    for microsecond in (0..1_000_000).step_by(125) {
        let now = start + std::time::Duration::from_micros(microsecond);
        let admission = if microsecond % 250 == 0 {
            crate::RedrawAdmission::Ui
        } else {
            crate::RedrawAdmission::Picture
        };
        if super::redraw_due(admission, now, deadline) {
            paints += 1;
            deadline = super::next_redraw_deadline(deadline, now);
        }
    }
    assert_eq!(paints, 60);
    // A stall never creates an unlimited burst of immediate submissions.
    let after_stall = deadline + std::time::Duration::from_secs(3);
    assert!(super::next_redraw_deadline(deadline, after_stall) > after_stall);
    assert!(!super::redraw_due(
        crate::RedrawAdmission::Wait,
        deadline,
        deadline
    ));
}
#[test]
fn repeated_polls_do_not_fill_transport_and_rejected_edges_survive() -> Result<(), &'static str> {
    let mut delivery = super::PadDelivery::default();
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    pad.sample(true, 0, [128; 4], [0; 12]);
    delivery.pending.accumulate_sample(pad);
    delivery.acknowledge(1, delivery.next(1).ok_or("expected pending input")?);
    for _ in 0..8000 {
        delivery.pending.accumulate_sample(pad);
        assert!(delivery.next(1).is_none());
    }
    pad.sample(true, lycoris_engine::pad::CIRCLE, [128; 4], [0; 12]);
    delivery.pending.accumulate_sample(pad);
    // Simulate a failed enqueue; do not acknowledge the press.
    assert_eq!(
        delivery.next(1).ok_or("expected pending input")?.pressed,
        lycoris_engine::pad::CIRCLE
    );
    pad.sample(true, 0, [128; 4], [0; 12]);
    delivery.pending.accumulate_sample(pad);
    let pending = delivery.next(1).ok_or("expected pending input")?;
    assert_eq!(pending.held, 0);
    assert_eq!(pending.pressed, lycoris_engine::pad::CIRCLE);
    assert_eq!(pending.released, lycoris_engine::pad::CIRCLE);
    delivery.acknowledge(1, pending);
    assert!(delivery.next(1).is_none());
    assert!(delivery.next(2).is_some());
    delivery
        .pending
        .accumulate_sample(lycoris_engine::pad::Ps2PadState::default());
    assert!(!delivery.next(1).ok_or("expected pending input")?.connected);
    Ok(())
}

#[test]
fn native_movie_skip_can_loop_but_cannot_pass_attract_smoke() {
    assert_eq!(movie_cycle_failure(false, &Ok(false)), None);
    assert!(movie_cycle_failure(true, &Ok(false)).is_some());
    assert_eq!(movie_cycle_failure(false, &Ok(true)), None);
    assert_eq!(movie_cycle_failure(true, &Ok(true)), None);
    for smoke in [false, true] {
        assert_eq!(
            movie_cycle_failure(smoke, &Err("decoder failed".into())),
            Some("decoder failed".into())
        );
    }
}

#[test]
fn a_key_repeat_cannot_restore_a_cleared_held_key() {
    let mut held = Vec::new();
    super::track_key_press(&mut held, "KeyX", false);
    super::track_key_press(&mut held, "KeyX", true);
    assert_eq!(held, ["KeyX"]);
    // A native reset clears the set while the key is still down; its repeats
    // must not bring it back past the release gate.
    held.clear();
    super::track_key_press(&mut held, "KeyX", true);
    assert!(held.is_empty());
    super::track_key_press(&mut held, "KeyX", false);
    assert_eq!(held, ["KeyX"]);
}
