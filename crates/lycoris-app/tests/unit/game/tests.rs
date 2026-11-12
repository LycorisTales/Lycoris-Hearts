use super::movie_cycle_failure;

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
            "LycorisTales",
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

    let args = super::Args::try_parse_from(["LycorisTales", "--smoke-frames", "1"]).unwrap();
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
        super::Args::try_parse_from(["LycorisTales", "--save-dir", "test-save-root"]).unwrap();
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
fn mouse_flood_and_picture_backlog_cannot_bypass_frame_deadline() {
    let start = std::time::Instant::now();
    let mut deadline = start;
    let mut paints = 0;
    for microsecond in (0..1_000_000).step_by(125) {
        let now = start + std::time::Duration::from_micros(microsecond);
        let admission = if microsecond % 250 == 0 {
            crate::frame_pacing::RedrawAdmission::Ui
        } else {
            crate::frame_pacing::RedrawAdmission::Picture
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
        crate::frame_pacing::RedrawAdmission::Wait,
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

#[test]
fn hot_plug_follows_a_new_controller_or_the_one_left() {
    use crate::game_settings::ControllerDeviceView;
    let pad = |id: &str| ControllerDeviceView {
        id: id.to_owned(),
        name: id.to_owned(),
        buttons: Vec::new(),
        axes: Vec::new(),
        hats: Vec::new(),
        available_buttons: Vec::new(),
        available_axes: Vec::new(),
        available_hats: Vec::new(),
        connected: false,
        kind: lycoris_input_windows::DeviceKind::Generic,
    };
    let target = |known: Option<&[&str]>, now: &[&str], selected: Option<&str>| {
        let known = known.map(|ids| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>());
        let devices: Vec<_> = now.iter().map(|id| pad(id)).collect();
        super::hot_plug_target(known.as_deref(), &devices, selected).map(|device| device.id.clone())
    };
    // The first refresh keeps an attached saved choice.
    assert_eq!(
        target(None, &["xinput:0", "xinput:1"], Some("xinput:1")),
        None
    );
    // Plugging one in selects it, even from No Controller.
    assert_eq!(
        target(
            Some(&["xinput:0"]),
            &["xinput:0", "xinput:1"],
            Some("xinput:0")
        ),
        Some("xinput:1".into())
    );
    assert_eq!(
        target(Some(&[]), &["xinput:0"], None),
        Some("xinput:0".into())
    );
    // Unplugging the selected one falls back to one still attached.
    assert_eq!(
        target(
            Some(&["xinput:0", "xinput:1"]),
            &["xinput:1"],
            Some("xinput:0")
        ),
        Some("xinput:1".into())
    );
    // Nothing left: the saved choice stays for its profile.
    assert_eq!(target(Some(&["xinput:0"]), &[], Some("xinput:0")), None);
}

#[test]
fn touch_controls_give_way_only_to_a_pressed_controller() {
    use crate::game_settings::ControllerDeviceView;
    let touch = crate::touch_overlay::DEVICE_ID;
    let target = |now: &[&str], selected: Option<&str>, pressed: Option<&str>, tapped: bool| {
        let devices: Vec<_> = now
            .iter()
            .map(|id| ControllerDeviceView {
                id: (*id).to_owned(),
                name: (*id).to_owned(),
                buttons: Vec::new(),
                axes: Vec::new(),
                hats: Vec::new(),
                available_buttons: Vec::new(),
                available_axes: Vec::new(),
                available_hats: Vec::new(),
                connected: false,
                kind: lycoris_input_windows::DeviceKind::Generic,
            })
            .collect();
        super::touch_hot_plug_target(&devices, selected, pressed, tapped)
            .map(|device| device.id.clone())
    };
    let both = ["gc:MFi:Gamepad", touch];
    // A controller that appears is not followed until it is pressed.
    assert_eq!(target(&both, Some(touch), None, false), None);
    assert_eq!(
        target(&both, Some(touch), Some("gc:MFi:Gamepad"), false),
        Some("gc:MFi:Gamepad".into())
    );
    // A tap on the game, or the selected controller leaving, returns to touch.
    assert_eq!(
        target(&both, Some("gc:MFi:Gamepad"), None, true),
        Some(touch.into())
    );
    assert_eq!(
        target(&[touch], Some("gc:MFi:Gamepad"), None, false),
        Some(touch.into())
    );
    assert_eq!(target(&both, Some("gc:MFi:Gamepad"), None, false), None);
}

#[test]
fn macos_launcher_arguments_are_dropped_before_parsing() {
    let args = |list: &[&str]| -> Vec<std::ffi::OsString> {
        list.iter().map(std::ffi::OsString::from).collect()
    };
    let launched = args(&[
        "/Applications/Lycoris Tales.app/Contents/MacOS/LycorisTales",
        "-psn_0_12345",
        "-NSDocumentRevisionsDebugMode",
        "YES",
        "--game-path",
        "/Users/me/game.iso",
        "-AppleLanguages",
        "(en)",
        "--playtest",
    ]);
    assert_eq!(
        super::launch_args_from(launched.clone(), true),
        args(&[
            "/Applications/Lycoris Tales.app/Contents/MacOS/LycorisTales",
            "--game-path",
            "/Users/me/game.iso",
            "--playtest",
        ])
    );
    assert_eq!(super::launch_args_from(launched.clone(), false), launched);
}

#[test]
fn mac_shortcuts_open_settings_and_toggle_full_screen() {
    use super::{ApplicationAction, KeyCode, ModifiersState, apple_shortcut};
    let command = ModifiersState::SUPER;
    let control_command = ModifiersState::SUPER | ModifiersState::CONTROL;
    assert_eq!(
        apple_shortcut(true, command, KeyCode::Comma),
        Some(ApplicationAction::Settings)
    );
    assert_eq!(
        apple_shortcut(true, control_command, KeyCode::KeyF),
        Some(ApplicationAction::Fullscreen)
    );
    // Plain or partly modified keys stay with the remappable bindings.
    assert_eq!(
        apple_shortcut(true, ModifiersState::empty(), KeyCode::Comma),
        None
    );
    assert_eq!(apple_shortcut(true, command, KeyCode::KeyF), None);
    assert_eq!(apple_shortcut(false, command, KeyCode::Comma), None);
}

/// Fit to window frames the title phase at once: `hold` puts the bars fully
/// in from the first picture, and once play starts they ease out over half a
/// second.
#[test]
fn title_bars_hold_at_once_and_ease_out_after() {
    use std::time::{Duration, Instant};
    let mut bars = super::EventBars::default();
    let start = Instant::now();
    assert_eq!(bars.hold(start), 1.0);
    let easing = bars.follow(false, start + Duration::from_millis(125));
    assert!(easing > 0.0 && easing < 1.0, "{easing}");
    assert_eq!(bars.follow(false, start + Duration::from_millis(700)), 0.0);
}

#[test]
fn mods_load_for_ordinary_launches_only() {
    use clap::Parser;
    let allowed = |flags: &[&str]| {
        let mut args = vec!["LycorisTales"];
        args.extend_from_slice(flags);
        super::Args::try_parse_from(args).unwrap().mods_allowed()
    };
    assert!(allowed(&[]));
    assert!(allowed(&[
        "--playtest",
        "--debug-menu",
        "--continue-slot",
        "3"
    ]));
    assert!(allowed(&[
        "--game-path",
        "game.iso",
        "--window-size",
        "800x600"
    ]));
    assert!(!allowed(&["--no-mods"]));
    assert!(!allowed(&["--smoke-frames", "1"]));
    assert!(!allowed(&["--capture-ticks", "5", "--capture-dir", "out"]));
    assert!(!allowed(&[
        "--game-path",
        "game.iso",
        "--field-pad",
        "5:16"
    ]));
    assert!(!allowed(&["--load-state", "a.lycostate"]));
    assert!(!allowed(&[
        "--save-state",
        "a.lycostate",
        "--save-state-tick",
        "9"
    ]));
    assert!(!allowed(&["--settings-open"]));
}
