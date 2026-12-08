use super::*;

#[test]
fn title_reset_waits_for_the_exact_old_picture_and_actual_paint() {
    assert!(reset_picture_accepted(
        7,
        7,
        900,
        900,
        Some(900),
        false,
        false,
        false
    ));
    for (epoch, completed, upload, paint, preparation, first) in [
        (8, 900, Some(900), false, false, false),
        (7, 901, Some(900), false, false, false),
        (7, 900, Some(899), false, false, false),
        (7, 900, None, false, false, false),
        (7, 900, Some(900), true, false, false),
        (7, 900, Some(900), false, true, false),
        (7, 900, Some(900), false, false, true),
    ] {
        assert!(!reset_picture_accepted(
            epoch,
            7,
            completed,
            900,
            upload,
            paint,
            preparation,
            first
        ));
    }
}

#[test]
fn the_lycoris_splash_never_covers_a_native_title_reset() {
    // App launch: the splash covers Init and the deferred logo warm-up.
    assert!(startup_splash_visible(false, false, BootState::Init, false));
    assert!(startup_splash_visible(
        false,
        false,
        BootState::LogoFadeIn,
        true
    ));
    assert!(!startup_splash_visible(
        false,
        false,
        BootState::LogoFadeIn,
        false
    ));
    // An event's GameMode 5 or a game over restarts the boot at Init, but the
    // reset's masked black display stays until the Enix logo.
    assert!(!startup_splash_visible(false, true, BootState::Init, false));
    assert!(!startup_splash_visible(false, true, BootState::Init, true));
    assert!(!startup_splash_visible(
        false,
        true,
        BootState::LogoFadeIn,
        true
    ));
}

#[test]
fn the_lycoris_splash_covers_only_the_first_title_warm_up() {
    // The title's idle loop (and any other return to Init) after that first
    // warm-up stays black until the Enix logo, like a native reset.
    assert!(!startup_splash_visible(true, false, BootState::Init, false));
    assert!(!startup_splash_visible(
        true,
        false,
        BootState::LogoFadeIn,
        true
    ));
}

#[test]
fn a_reset_title_runs_from_admission_until_its_first_run_reports_playing() {
    // Before StartTitleAfterReset's first accepted Run the kept session still
    // reads Completed. The pending confirmation keeps the boot in TitleScript.
    assert!(title_script_running(&PlaybackPhase::Completed, true, true));
    assert!(title_script_running(&PlaybackPhase::Playing, true, true));
    assert!(title_script_running(&PlaybackPhase::Playing, true, false));
    // Once confirmed, Completed again is the authored title script ending.
    assert!(!title_script_running(
        &PlaybackPhase::Completed,
        true,
        false
    ));
    // An ordinary title never bridges, and a failure is never running.
    assert!(!title_script_running(
        &PlaybackPhase::Completed,
        false,
        true
    ));
    assert!(!title_script_running(
        &PlaybackPhase::Failed {
            message: "x".into()
        },
        true,
        true
    ));
}
