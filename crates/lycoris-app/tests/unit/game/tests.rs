use super::movie_cycle_failure;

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
