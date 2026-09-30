use super::{
    Args, AudioPresentPacer, BackendRequest, PacingPhase, RedrawAdmission,
    configured_picture_policy, finish, paced_redraw_admission, play_request,
    presentation_work_state, request_redraw_from_event, retry_picture_before_acquire,
    simulation_worker::SimulationStatus,
};
use clap::Parser;

#[test]
fn cutscene_picture_policy_defaults_and_control_overrides() {
    assert_eq!(configured_picture_policy("policy", None), Ok(true));
    assert_eq!(configured_picture_policy("policy", Some("1")), Ok(true));
    assert_eq!(configured_picture_policy("policy", Some("0")), Ok(false));
    assert!(configured_picture_policy("policy", Some("2")).is_err());
}

#[test]
fn an_empty_preacquire_retries_without_a_surface_slot_only_for_picture_work() {
    assert!(retry_picture_before_acquire(
        RedrawAdmission::Picture,
        true,
        false
    ));
    assert!(!retry_picture_before_acquire(
        RedrawAdmission::Picture,
        true,
        true
    ));
    assert!(!retry_picture_before_acquire(
        RedrawAdmission::Picture,
        false,
        false
    ));
    assert!(
        !retry_picture_before_acquire(RedrawAdmission::Ui, true, false),
        "transport, workspace and resize UI paints even if packet collection is temporarily empty"
    );
}

#[test]
fn mailbox_pacer_requires_a_new_due_tick() {
    let mut pacer = AudioPresentPacer {
        enabled: true,
        ..Default::default()
    };
    assert!(pacer.permits(None), "startup remains unblocked");
    pacer.record(1, 7, 10, Some((100, 1_000)));
    assert!(!pacer.permits(None));
    assert!(!pacer.permits(Some((7, lycoris_core::Tick(10)))));
    assert!(pacer.permits(Some((7, lycoris_core::Tick(11)))));
    assert!(
        pacer.permits(Some((8, lycoris_core::Tick(0)))),
        "a new epoch may restart its numeric tick"
    );
}

#[test]
fn redraw_callback_never_requeues_itself() {
    let redraw = egui_winit::winit::event::WindowEvent::RedrawRequested;
    assert!(!request_redraw_from_event(true, &redraw));
    let input = egui_winit::winit::event::WindowEvent::Focused(true);
    assert!(request_redraw_from_event(true, &input));
    assert!(!request_redraw_from_event(false, &input));
}

#[test]
fn interactive_pacer_separates_ui_transport_and_due_pictures() {
    use lycoris_core::Tick;
    let decide = |ui, visible, phase, epoch: Option<u64>, last, ready| {
        paced_redraw_admission(true, ui, visible, false, epoch.zip(phase), last, ready)
    };
    assert_eq!(
        paced_redraw_admission(
            true,
            false,
            true,
            true,
            Some((8, PacingPhase::Paused)),
            Some((8, 20)),
            None,
        ),
        RedrawAdmission::Picture,
        "a pre-acquired exact Step/capture picture must reach mark_painted even after leaving the slot",
    );
    assert_eq!(
        decide(
            true,
            true,
            Some(PacingPhase::Playing),
            Some(7),
            Some((7, 10)),
            None
        ),
        RedrawAdmission::Ui,
        "input and workspace UI never wait for the audio clock"
    );
    assert_eq!(
        decide(
            false,
            false,
            Some(PacingPhase::Playing),
            Some(7),
            Some((7, 10)),
            None
        ),
        RedrawAdmission::Ui,
        "a hidden cutscene cannot gate another workspace"
    );
    assert_eq!(
        decide(
            false,
            true,
            Some(PacingPhase::Preparing),
            Some(8),
            Some((7, 10)),
            None
        ),
        RedrawAdmission::Ui
    );
    assert_eq!(
        decide(
            false,
            true,
            Some(PacingPhase::Seeking),
            Some(8),
            Some((7, 10)),
            None
        ),
        RedrawAdmission::Ui
    );
    assert_eq!(
        decide(
            false,
            true,
            Some(PacingPhase::Playing),
            Some(7),
            Some((7, 10)),
            Some((7, Tick(10)))
        ),
        RedrawAdmission::Wait
    );
    assert_eq!(
        decide(
            false,
            true,
            Some(PacingPhase::Playing),
            Some(7),
            Some((7, 10)),
            Some((7, Tick(11)))
        ),
        RedrawAdmission::Picture
    );
    assert_eq!(
        decide(
            false,
            true,
            Some(PacingPhase::Playing),
            Some(8),
            Some((7, 900)),
            Some((8, Tick(0)))
        ),
        RedrawAdmission::Picture,
        "the first canonical packet arms a new epoch even when ticks restart"
    );
    assert_eq!(
        decide(
            false,
            true,
            Some(PacingPhase::Playing),
            Some(8),
            Some((7, 900)),
            Some((7, Tick(901)))
        ),
        RedrawAdmission::Wait,
        "an old epoch can never reopen picture admission"
    );
    assert_eq!(
        decide(
            false,
            true,
            Some(PacingPhase::Paused),
            Some(8),
            Some((8, 20)),
            Some((8, Tick(21)))
        ),
        RedrawAdmission::Picture,
        "Step and a completed seek may publish one picture while paused"
    );
    assert_eq!(
        decide(
            false,
            true,
            Some(PacingPhase::Completed),
            Some(8),
            Some((8, 21)),
            Some((8, Tick(22)))
        ),
        RedrawAdmission::Picture,
        "natural completion drains its already prepared final picture"
    );
    assert_eq!(
        decide(
            false,
            true,
            Some(PacingPhase::Failed),
            Some(8),
            Some((8, 21)),
            None
        ),
        RedrawAdmission::Wait
    );
}

#[test]
fn paused_step_and_completed_drain_poll_until_their_picture_is_painted() {
    use crate::simulation_worker::{PresentationPhase, PresentationStatus};
    use lycoris_core::Tick;
    let status = |phase, runs, tick, step| PresentationStatus {
        phase,
        accuracy_paused: false,
        epoch: 8,
        tick: Tick(tick),
        runs_executed: runs,
        seek_reports: 0,
        step_runs_pending: 0,
        step_target_runs: step,
        preparation_pending: false,
        first_picture_pending: None,
        capture_hold_pending: None,
        transition_picture_pending: None,
    };
    let pending = status(PresentationPhase::Paused, 20, 20, Some(22));
    assert_eq!(
        presentation_work_state(pending, Some((8, 20)), None),
        (true, None)
    );

    let mut queued = status(PresentationPhase::Stopped, 20, 20, None);
    queued.step_runs_pending = 2;
    assert!(presentation_work_state(queued, Some((8, 20)), None).0);

    let prepared = status(PresentationPhase::Paused, 22, 22, Some(22));
    assert_eq!(
        presentation_work_state(prepared, Some((8, 20)), None),
        (true, None)
    );
    assert_eq!(
        presentation_work_state(prepared, Some((8, 22)), None),
        (false, Some((8, 22)))
    );
    assert_eq!(
        presentation_work_state(prepared, Some((8, 22)), Some((8, 22))),
        (false, Some((8, 22))),
        "an acknowledged Step returns the paused window to idle Wait"
    );

    let completed = status(PresentationPhase::Completed, 24, 24, None);
    assert!(presentation_work_state(completed, Some((8, 23)), None).0);
    assert!(!presentation_work_state(completed, Some((8, 24)), None).0);

    let mut held = status(PresentationPhase::Paused, 22, 22, Some(22));
    held.first_picture_pending = Some(Tick(22));
    assert!(presentation_work_state(held, Some((8, 22)), None).0);
}

#[test]
fn backend_cli_defaults_to_auto_and_named_requests_remain_exact() -> Result<(), clap::Error> {
    let automatic = Args::try_parse_from(["lycoris-viewer"])?;
    assert_eq!(automatic.backend, BackendRequest::Auto);
    assert!(automatic.console_frames.is_none());

    let vulkan = Args::try_parse_from(["lycoris-viewer", "--backend", "vulkan"])?;
    assert_eq!(vulkan.backend, BackendRequest::Vulkan);

    let dx12 = Args::try_parse_from(["lycoris-viewer", "--backend", "dx12"])?;
    assert_eq!(dx12.backend, BackendRequest::Dx12);
    Ok(())
}

#[test]
fn static_palette_diagnostic_requires_a_model_session() -> Result<(), clap::Error> {
    let args = Args::try_parse_from([
        "lycoris-viewer",
        "--game-path",
        "source",
        "--model",
        "1696#0.1/1~0",
        "--model-session",
        "--model-static-palette",
    ])?;
    assert!(args.model_static_palette);
    assert!(
        Args::try_parse_from([
            "lycoris-viewer",
            "--game-path",
            "source",
            "--model",
            "1696#0.1/1~0",
            "--model-static-palette",
        ])
        .is_err()
    );
    Ok(())
}

#[test]
fn movie_cli_uses_path_ffmpeg_without_requiring_an_override() -> Result<(), clap::Error> {
    let args = Args::try_parse_from(["lycoris-viewer", "--game-path", "source", "--movie", "7"])?;
    assert_eq!(args.movie, Some(7));
    assert_eq!(args.movie_decoder, None);
    Ok(())
}

#[test]
fn window_capture_cli_is_bounded_ordered_and_builds_one_hold_schedule()
-> Result<(), Box<dyn std::error::Error>> {
    let args = Args::try_parse_from([
        "lycoris-viewer",
        "--game-path",
        "source",
        "--play",
        "500/1",
        "--ticks",
        "5660",
        "--play-gui",
        "--play-audio",
        "off",
        "--play-window-capture-ticks",
        "5517,5520,5600,5660",
        "--play-window-capture-dir",
        "captures",
    ])?;
    let (request, _) = play_request(&args, "500/1").map_err(std::io::Error::other)?;
    assert_eq!(request.window_capture_holds, [5517, 5520, 5600, 5660]);
    assert_eq!(request.window_capture_fast_forward_lead, Some(30));
    assert_eq!(request.fast_forward, None);

    let unordered = Args::try_parse_from([
        "lycoris-viewer",
        "--game-path",
        "source",
        "--play",
        "500/1",
        "--ticks",
        "5660",
        "--play-gui",
        "--play-audio",
        "off",
        "--play-window-capture-ticks",
        "5520,5517",
        "--play-window-capture-dir",
        "captures",
    ])?;
    assert!(play_request(&unordered, "500/1").is_err());
    Ok(())
}

#[test]
fn final_report_retains_playback_rows_but_uses_live_cache_ownership() {
    let cache = lycoris_engine::world::ParsedClipCacheStats {
        retained_bytes: 128,
        clips: 1,
        fallbacks: 0,
        allocation_refusals: 0,
        budget_bytes: 1024,
    };
    let particle_cache = lycoris_engine::world::ParticleCacheStats {
        maps: 1,
        active_bytes: 256,
        evictable_bytes: 128,
    };
    let latched = SimulationStatus {
        particle_cache: Some(particle_cache),
        runs_executed: 300,
        parsed_clip_cache: Some(cache),
        ..SimulationStatus::default()
    };
    let larger = lycoris_engine::world::ParsedClipCacheStats {
        retained_bytes: 256,
        clips: 2,
        ..cache
    };
    for (live_cache, live_particles) in [
        (
            Some(larger),
            Some(lycoris_engine::world::ParticleCacheStats {
                active_bytes: 0,
                evictable_bytes: 384,
                ..particle_cache
            }),
        ),
        (None, None),
    ] {
        let live = SimulationStatus {
            runs_executed: 180,
            parsed_clip_cache: live_cache,
            particle_cache: live_particles,
            ..SimulationStatus::default()
        };
        let report = finish(Some(latched.clone()), live);
        assert_eq!(report.runs_executed, 300);
        assert_eq!(report.parsed_clip_cache, live_cache);
        assert_eq!(report.particle_cache, live_particles);
    }
}
