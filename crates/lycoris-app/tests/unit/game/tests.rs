use super::movie_cycle_failure;

/// Run alone with a fresh, isolated config directory and the release assets.
#[test]
#[ignore = "requires an isolated config directory, game disc and FinalMix ZIP"]
fn final_mix_boot_waits_for_a_readable_archive() -> std::io::Result<()> {
    use clap::Parser;
    use std::{fs, path::PathBuf};
    let iso = PathBuf::from(std::env::var_os("FINALMIX_ISO").unwrap());
    let zip = PathBuf::from(std::env::var_os("FINALMIX_ZIP").unwrap());
    let dir = crate::mods_state::mods_dir().unwrap();
    assert!(dir.starts_with(PathBuf::from(
        std::env::var_os("FINALMIX_TEST_ROOT").unwrap()
    )));
    let root = PathBuf::from(std::env::var_os("FINALMIX_TEST_ROOT").unwrap());
    assert_eq!(dir, root.join("Lycoris Hearts/mods"));
    assert!(!dir.exists());
    let regular = root.join("Lycoris Tales/mods");
    fs::create_dir_all(&regular)?;
    fs::copy(&zip, regular.join("regular.zip"))?;
    let args = super::Args::try_parse_from(["LycorisTales", "--no-mods"]).unwrap();
    let mut game = super::Game::new(args);
    assert_eq!(game.save_root, root.join("Lycoris Hearts/saves"));
    game.persist_boot_source = false;
    // No menu over the picker or before a valid disc has been identified.
    assert!(game.required_mod_wait.is_none() && game.settings_session.is_none());
    game.attach(root.join("invalid.iso"));
    let (path, _) = game.pending_source_setup.take().unwrap();
    game.finish_source_setup(path);
    assert!(game.source.is_none() && game.required_mod_wait.is_none());
    assert!(game.settings_session.is_none() && !dir.exists());
    game.attach(iso.clone());
    assert!(game.required_mod_wait.is_none() && game.settings_session.is_none());
    let (path, _) = game.pending_source_setup.take().unwrap();
    game.finish_source_setup(path);
    assert_eq!(game.normal_save_build, Some(lycoris_core::GameBuild::Usa));
    assert_eq!(
        game.settings_session.as_ref().unwrap().caller(),
        crate::settings_service::SettingsCaller::Application
    );
    assert!(
        game.native_settings.artwork_mut().is_some(),
        "{:?}",
        game.native_settings.artwork_error
    );
    assert!(game.required_mod_wait.is_some() && game.paused && game.logo.is_none());
    // A valid older .zip does not open the gate or conflict with the new file.
    fs::copy(&zip, dir.join("old.zip"))?;
    std::thread::sleep(std::time::Duration::from_millis(400));
    game.poll_required_mod();
    assert!(game.required_mod_wait.is_some() && game.logo.is_none());
    let dest = dir.join("renamed.LycoHearts");
    fs::write(&dest, b"incomplete")?;
    std::thread::sleep(std::time::Duration::from_millis(400));
    game.poll_required_mod();
    assert!(game.required_mod_wait.is_some() && game.settings_session.is_some());
    fs::copy(zip, &dest)?;
    std::thread::sleep(std::time::Duration::from_millis(400));
    game.poll_required_mod();
    assert!(game.required_mod_wait.is_none() && !game.paused);
    assert!(game.settings_session.is_none());
    let (path, _) = game.pending_source_setup.take().unwrap();
    assert_eq!(path, iso);
    game.finish_source_setup(path);
    assert!(game.required_mod_wait.is_none() && game.error.is_none());
    assert!(crate::mods_state::feature_enabled("kh2-combo"));
    assert!(game.logo.is_some());
    let view = crate::mods_page::view();
    assert_eq!(view.mods.len(), 1);
    assert_eq!(view.mods[0].file_name, "renamed.LycoHearts");
    assert_eq!(view.mods[0].name, "Lycoris Hearts");
    assert_eq!(
        view.mods[0].description.as_deref(),
        Some("Dependency mod for Lycoris Hearts")
    );
    assert!(!crate::settings_screens::toggle_mod(1));
    assert!(!crate::mods_page::has_pending());
    game.reset_source_session();
    // With the pack already installed, the first load goes straight to the logo.
    game.attach(iso);
    let (path, _) = game.pending_source_setup.take().unwrap();
    game.finish_source_setup(path);
    assert!(game.required_mod_wait.is_none() && game.settings_session.is_none());
    assert!(game.logo.is_some());
    game.reset_source_session();
    Ok(())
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
fn ios_screenshot_gap_does_not_make_due_pictures_wait_another_refresh() {
    use super::{RedrawDispatch, redraw_dispatch};
    use crate::frame_pacing::RedrawAdmission::{Picture, Wait};
    use clap::Parser;
    use std::time::{Duration, Instant};

    let args = super::Args::try_parse_from(["LycorisTales", "--smoke-frames", "1"]).unwrap();
    let mut game = super::Game::new(args);
    let start = Instant::now();
    let period = Duration::from_nanos(16_666_667);
    game.observe_ios_poll(start);
    game.next_ui_paint = start + period;
    game.redraw_retried = Some(start);
    game.present_pacer.last_picture = Some((2, 1979));
    game.ui_redraw_pending = false;
    for _ in 0..29 {
        assert_eq!(game.picture_catch_up.retire(Some(3)), None);
    }

    // Recorded screenshot editor gap. No focus or resume event is required.
    let resumed = start + Duration::from_millis(5841);
    game.observe_ios_poll(resumed);
    assert_eq!(game.next_ui_paint, resumed);
    assert_eq!(game.redraw_retried, None);
    assert_eq!(game.picture_catch_up.retire(Some(3)), None);
    assert_eq!(game.present_pacer.last_picture, Some((2, 1979)));
    assert!(game.ui_redraw_pending);

    // UIKit can deliver a requested redraw 16.47 ms later. Poll at 1 ms
    // intervals for the next 14 seconds without delivering any such event.
    let mut paints = 0;
    for ms in 0..14_000 {
        let now = resumed + Duration::from_millis(ms);
        game.observe_ios_poll(now);
        let deadline = game.next_ui_paint;
        assert_eq!(
            redraw_dispatch(Wait, now, deadline, true, false),
            RedrawDispatch::Wait
        );
        match redraw_dispatch(Picture, now, deadline, true, false) {
            RedrawDispatch::Wait => continue,
            RedrawDispatch::Request => panic!("due iOS frame deferred to UIKit"),
            RedrawDispatch::DrawNow => {
                paints += 1;
                game.next_ui_paint = super::next_redraw_deadline(deadline, now);
                assert!(!super::redraw_due(Picture, now, game.next_ui_paint));
            }
        }
    }
    assert_eq!(paints, 14 * 60);
    assert_eq!(
        redraw_dispatch(Picture, start, start, false, false),
        RedrawDispatch::Request
    );
    assert_eq!(
        redraw_dispatch(Picture, start, start, false, true),
        RedrawDispatch::DrawNow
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
fn movie_skip_can_loop_but_cannot_pass_attract_smoke() {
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

fn assert_rect_close(actual: egui::Rect, expected: egui::Rect) {
    let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
    assert!(
        close(actual.min.x, expected.min.x)
            && close(actual.min.y, expected.min.y)
            && close(actual.max.x, expected.max.x)
            && close(actual.max.y, expected.max.y),
        "{actual:?} is not {expected:?}"
    );
}

/// A mod's logo is as wide as the disc's (398 of 640 at 448 lines), takes its
/// height from the PNG's shape, stays centred, and shrinks to fit.
#[test]
fn mod_logo_is_as_wide_as_the_disc_logo_and_shrinks_to_fit() {
    use super::mod_logo_rect;
    let picture = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(640.0, 448.0));
    let centre = picture.center();
    // The disc logo's own shape at twice its size draws at the disc's size.
    assert_rect_close(
        mod_logo_rect(picture, [796, 124]),
        egui::Rect::from_center_size(centre, egui::vec2(398.0, 62.0)),
    );
    // A square fits as is.
    assert_rect_close(
        mod_logo_rect(picture, [100, 100]),
        egui::Rect::from_center_size(centre, egui::vec2(398.0, 398.0)),
    );
    // Twice as tall as wide would be 796 lines: shrunk to the picture's 448.
    assert_rect_close(
        mod_logo_rect(picture, [100, 200]),
        egui::Rect::from_center_size(centre, egui::vec2(224.0, 448.0)),
    );
    // A doubled picture doubles the logo; an offset picture keeps it centred.
    let large = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(1280.0, 896.0));
    assert_rect_close(
        mod_logo_rect(large, [398, 62]),
        egui::Rect::from_center_size(large.center(), egui::vec2(796.0, 124.0)),
    );
    // A picture narrower than the logo shrinks it to the picture's width.
    let narrow = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(300.0, 448.0));
    assert_rect_close(
        mod_logo_rect(narrow, [398, 62]),
        egui::Rect::from_center_size(narrow.center(), egui::vec2(300.0, 62.0 * 300.0 / 398.0)),
    );
    // An empty texture or picture draws nothing.
    assert_eq!(mod_logo_rect(picture, [0, 10]).size(), egui::Vec2::ZERO);
    let empty = egui::Rect::from_min_size(egui::pos2(5.0, 5.0), egui::Vec2::ZERO);
    assert_eq!(mod_logo_rect(empty, [398, 62]).size(), egui::Vec2::ZERO);
}

fn encode_png(
    size: [u32; 2],
    color: png::ColorType,
    depth: png::BitDepth,
    palette: Option<(Vec<u8>, Option<Vec<u8>>)>,
    data: &[u8],
) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, size[0], size[1]);
        encoder.set_color(color);
        encoder.set_depth(depth);
        if let Some((palette, trns)) = palette {
            encoder.set_palette(palette);
            if let Some(trns) = trns {
                encoder.set_trns(trns);
            }
        }
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();
    }
    bytes
}

fn unmultiplied(pixels: &[[u8; 4]]) -> Vec<egui::Color32> {
    pixels
        .iter()
        .map(|&[red, green, blue, alpha]| {
            egui::Color32::from_rgba_unmultiplied(red, green, blue, alpha)
        })
        .collect()
}

/// Every PNG colour type and bit depth decodes to the same RGBA picture.
#[test]
fn mod_logo_png_decodes_every_color_type_to_rgba() {
    use crate::game_assets::{MOD_LOGO_MAX_SIDE, decode_logo_png};
    use png::{BitDepth, ColorType};
    let decode = |bytes: &[u8]| decode_logo_png(bytes, MOD_LOGO_MAX_SIDE).unwrap();
    let cases: Vec<(&str, Vec<u8>, Vec<[u8; 4]>)> = vec![
        (
            "rgba",
            encode_png(
                [2, 1],
                ColorType::Rgba,
                BitDepth::Eight,
                None,
                &[10, 20, 30, 40, 50, 60, 70, 255],
            ),
            vec![[10, 20, 30, 40], [50, 60, 70, 255]],
        ),
        (
            "rgb",
            encode_png(
                [2, 1],
                ColorType::Rgb,
                BitDepth::Eight,
                None,
                &[10, 20, 30, 40, 50, 60],
            ),
            vec![[10, 20, 30, 255], [40, 50, 60, 255]],
        ),
        (
            "gray",
            encode_png(
                [2, 1],
                ColorType::Grayscale,
                BitDepth::Eight,
                None,
                &[0, 200],
            ),
            vec![[0, 0, 0, 255], [200, 200, 200, 255]],
        ),
        (
            "gray with alpha",
            encode_png(
                [2, 1],
                ColorType::GrayscaleAlpha,
                BitDepth::Eight,
                None,
                &[90, 0, 200, 128],
            ),
            vec![[90, 90, 90, 0], [200, 200, 200, 128]],
        ),
        (
            "one-bit gray",
            encode_png(
                [8, 1],
                ColorType::Grayscale,
                BitDepth::One,
                None,
                &[0b1010_0000],
            ),
            vec![
                [255, 255, 255, 255],
                [0, 0, 0, 255],
                [255, 255, 255, 255],
                [0, 0, 0, 255],
                [0, 0, 0, 255],
                [0, 0, 0, 255],
                [0, 0, 0, 255],
                [0, 0, 0, 255],
            ],
        ),
        (
            "16-bit rgb",
            encode_png(
                [1, 1],
                ColorType::Rgb,
                BitDepth::Sixteen,
                None,
                &[0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc],
            ),
            vec![[0x12, 0x56, 0x9a, 255]],
        ),
        (
            "palette",
            encode_png(
                [2, 1],
                ColorType::Indexed,
                BitDepth::Eight,
                Some((vec![1, 2, 3, 4, 5, 6], None)),
                &[1, 0],
            ),
            vec![[4, 5, 6, 255], [1, 2, 3, 255]],
        ),
        (
            "palette with tRNS",
            encode_png(
                [2, 1],
                ColorType::Indexed,
                BitDepth::Eight,
                Some((vec![1, 2, 3, 4, 5, 6], Some(vec![0x80]))),
                &[0, 1],
            ),
            vec![[1, 2, 3, 0x80], [4, 5, 6, 255]],
        ),
    ];
    for (name, bytes, expected) in cases {
        let image = decode(&bytes);
        assert_eq!(image.size, [expected.len(), 1], "{name}");
        assert_eq!(image.pixels, unmultiplied(&expected), "{name}");
    }
}

/// A PNG wider or taller than allowed, or bytes that are not a PNG, are
/// refused (the caller then shows the disc's logo).
#[test]
fn mod_logo_png_refuses_oversized_or_broken_files() {
    use crate::game_assets::{MOD_LOGO_MAX_SIDE, decode_logo_png};
    use png::{BitDepth, ColorType};
    let wide = vec![0_u8; MOD_LOGO_MAX_SIDE + 1];
    let wide = encode_png(
        [u32::try_from(MOD_LOGO_MAX_SIDE + 1).unwrap(), 1],
        ColorType::Grayscale,
        BitDepth::Eight,
        None,
        &wide,
    );
    assert!(decode_logo_png(&wide, MOD_LOGO_MAX_SIDE).is_err());
    let square = encode_png(
        [4, 4],
        ColorType::Grayscale,
        BitDepth::Eight,
        None,
        &[0; 16],
    );
    assert!(decode_logo_png(&square, 4).is_ok());
    assert!(decode_logo_png(&square, 3).is_err());
    assert!(decode_logo_png(b"not a png", MOD_LOGO_MAX_SIDE).is_err());
    assert!(decode_logo_png(&square[..square.len() / 2], MOD_LOGO_MAX_SIDE).is_err());
    assert!(decode_logo_png(&[], MOD_LOGO_MAX_SIDE).is_err());
}

/// Each hidden-window edge is one line: which signals hid it, and on return
/// what was retired unseen and the first tick painted again.
#[test]
fn hidden_window_lines_name_their_signals_and_retired_pictures() {
    use super::{EndedHiddenSpan, HiddenSignals, HiddenSpan, hidden_end_line, hidden_start_line};
    assert!(!HiddenSignals::default().any());
    let surface = HiddenSignals {
        surface: true,
        ..Default::default()
    };
    assert!(surface.any());
    assert_eq!(
        hidden_start_line(578, surface),
        "window.hidden: on at world tick 578 (occluded event no, surface occluded yes, minimised no)"
    );
    let mut span = HiddenSpan::new(578);
    span.retired_game_picture(578);
    span.retired_game_picture(579);
    span.retired_game_picture(1450);
    let ended = EndedHiddenSpan {
        span,
        duration: std::time::Duration::from_millis(14_530),
        world_tick: 1456,
    };
    assert_eq!(
        hidden_end_line(&ended, Some(1451)),
        "window.hidden: off after 14.53 s; 3 game picture(s) and 0 movie picture(s) retired \
         unseen (ticks 578..1450); world tick 578 -> 1456; first painted tick 1451"
    );
    let quiet = EndedHiddenSpan {
        span: HiddenSpan::new(9),
        duration: std::time::Duration::from_millis(250),
        world_tick: 9,
    };
    assert_eq!(
        hidden_end_line(&quiet, None),
        "window.hidden: off after 0.25 s; 0 game picture(s) and 0 movie picture(s) retired \
         unseen (ticks none); world tick 9 -> 9; first painted tick none"
    );
}
