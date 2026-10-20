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
    assert!(startup_splash_visible(false, BootState::Init, false));
    assert!(startup_splash_visible(false, BootState::LogoFadeIn, true));
    assert!(!startup_splash_visible(false, BootState::LogoFadeIn, false));
    // An event's GameMode 5 or a game over restarts the boot at Init, but the
    // reset's masked black display stays until the Enix logo.
    assert!(!startup_splash_visible(true, BootState::Init, false));
    assert!(!startup_splash_visible(true, BootState::Init, true));
    assert!(!startup_splash_visible(true, BootState::LogoFadeIn, true));
}

#[test]
fn a_reset_title_runs_from_admission_until_its_first_run_reports_playing() {
    // Before StartTitleAfterReset's admission Run the retained session still
    // reads Completed. The pending receipt keeps the boot in TitleScript.
    assert!(title_script_running(&PlaybackPhase::Completed, true, true));
    assert!(title_script_running(&PlaybackPhase::Playing, true, true));
    assert!(title_script_running(&PlaybackPhase::Playing, true, false));
    // Once admitted, Completed again is the authored title script ending.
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

#[test]
fn a_reset_from_play_always_boots_the_enix_logo() {
    // Ordinary play: no reset title is running.
    assert!(reset_restarts_boot(false, true));
    // A stale reset flag carried into the field (R1/R2 development entry, or
    // a state saved after it) must still start EnixLogoInit.
    assert!(reset_restarts_boot(true, true));
    // Only a state restored during the reset's own logo/title keeps its phase.
    assert!(!reset_restarts_boot(true, false));
}
