use super::{
    AudioPresentPacer, PacingPhase, RedrawAdmission, even_present_interval, exclusive_mode_rank,
    holds_pictures_evenly, minimum_present_duration, paced_redraw_admission,
    presentation_work_state, request_redraw_from_event, retry_picture_before_acquire,
};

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
        "Step and a restored boundary may publish one picture while paused"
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
        boundary_reports: 0,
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
fn only_whole_multiples_of_sixty_hold_pictures_evenly() {
    for even in [
        60_000, 59_000, 59_940, 120_000, 119_000, 119_880, 180_000, 240_000, 239_000,
    ] {
        assert!(holds_pictures_evenly(even), "{even}");
    }
    for uneven in [
        0, 30_000, 50_000, 75_000, 100_000, 143_000, 144_000, 165_000,
    ] {
        assert!(!holds_pictures_evenly(uneven), "{uneven}");
    }
}

#[test]
fn an_even_refresh_holds_each_picture_for_its_multiple() {
    for (refresh, interval) in [
        (60_000, 1),
        (59_000, 1),
        (59_940, 1),
        (120_000, 2),
        (119_000, 2),
        (119_880, 2),
        (180_000, 3),
        (240_000, 4),
        (239_000, 4),
        (144_000, 1),
        (165_000, 1),
        (75_000, 1),
        (0, 1),
    ] {
        assert_eq!(even_present_interval(refresh), interval, "{refresh}");
    }
}

#[test]
fn a_held_picture_waits_just_under_its_refreshes() {
    for refresh in [0, 59_000, 60_000, 75_000, 144_000, 165_000] {
        assert_eq!(minimum_present_duration(refresh), None, "{refresh}");
    }
    for (refresh, seconds) in [
        (120_000, 2.0 / 120.0 - 0.002),
        (119_000, 2.0 / 119.0 - 0.002),
        (180_000, 3.0 / 180.0 - 0.002),
        (240_000, 4.0 / 240.0 - 0.002),
        // Half a refresh is the smaller margin here.
        (480_000, 8.0 / 480.0 - 0.5 / 480.0),
    ] {
        let held = minimum_present_duration(refresh);
        assert!(
            held.is_some_and(|held| (held - seconds).abs() < 1e-9),
            "{refresh}: {held:?}"
        );
        let interval = f64::from(even_present_interval(refresh));
        let period = 1000.0 / f64::from(refresh);
        assert!(
            held.is_some_and(|held| held > (interval - 1.0) * period && held < interval * period),
            "{refresh}: {held:?}"
        );
    }
    assert!(minimum_present_duration(120_000).is_some_and(|held| (held - 0.014_667).abs() < 1e-6));
}

#[test]
fn exclusive_fullscreen_prefers_an_even_refresh_over_a_higher_one() {
    let pick = |modes: &[(u32, u16)]| {
        modes
            .iter()
            .copied()
            .max_by_key(|&(refresh, depth)| exclusive_mode_rank(refresh, depth))
            .map(|(refresh, _)| refresh)
    };
    assert_eq!(
        pick(&[(144_000, 8), (120_000, 8), (119_000, 8), (60_000, 8)]),
        Some(120_000)
    );
    assert_eq!(
        pick(&[(144_000, 10), (119_000, 8), (59_000, 8)]),
        Some(119_000)
    );
    assert_eq!(
        pick(&[(240_000, 8), (144_000, 8), (120_000, 8)]),
        Some(240_000)
    );
    // No even rate: the highest, as before.
    assert_eq!(pick(&[(165_000, 8), (144_000, 8)]), Some(165_000));
}
