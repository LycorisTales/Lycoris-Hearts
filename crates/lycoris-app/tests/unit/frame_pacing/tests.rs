use super::{
    AudioPresentPacer, PacingPhase, PictureCatchUp, PictureSkip, PictureSkipChange,
    RedrawAdmission, even_present_interval, exclusive_mode_rank, holds_pictures_evenly,
    minimum_present_duration, paced_redraw_admission, presentation_work_state,
    request_redraw_from_event, retry_picture_before_acquire,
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

struct Clock {
    now: std::time::Instant,
    epoch: u64,
    tick: u64,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            now: std::time::Instant::now(),
            epoch: 1,
            tick: 0,
        }
    }
}

/// How far apart pictures are taken, and how many ticks pass between them.
#[derive(Clone, Copy)]
struct Pace {
    micros: u64,
    ticks: u64,
}

/// Takes `count` pictures at `pace` and returns every change.
fn take_pictures(
    skip: &mut PictureSkip,
    clock: &mut Clock,
    count: u32,
    pace: Pace,
) -> Vec<PictureSkipChange> {
    (0..count)
        .filter_map(|_| {
            clock.now += std::time::Duration::from_micros(pace.micros);
            clock.tick += pace.ticks;
            skip.consumed(clock.now, clock.epoch, clock.tick)
        })
        .collect()
}

/// Every tick's picture taken as it is made.
const ON_TIME: Pace = Pace {
    micros: 16_667,
    ticks: 1,
};
/// The game held to one tick for each of thirty pictures a second.
const HALF_RATE: Pace = Pace {
    micros: 33_333,
    ticks: 1,
};

#[test]
fn a_game_that_already_passes_over_pictures_is_not_held_and_never_skips() {
    let mut skip = PictureSkip::default();
    let mut now = Clock::default();
    let two_ticks_a_picture = Pace {
        micros: 33_333,
        ticks: 2,
    };
    assert!(take_pictures(&mut skip, &mut now, 600, two_ticks_a_picture).is_empty());
    assert!(!skip.skipping());
}

/// Shows `count` pictures at `pace`, each after `wait` for its screen image.
fn show_pictures(
    skip: &mut PictureSkip,
    clock: &mut Clock,
    count: u32,
    pace: Pace,
    wait: std::time::Duration,
) -> Vec<PictureSkipChange> {
    (0..count)
        .filter_map(|_| {
            assert_eq!(skip.shown_after(wait), None);
            take_pictures(skip, clock, 1, pace).pop()
        })
        .collect()
}

#[test]
fn pictures_held_back_by_the_screen_start_skipping_within_a_few() {
    let held = std::time::Duration::from_millis(29);
    let mut skip = PictureSkip::default();
    let mut now = Clock::default();
    // The first picture and the run after it settle.
    let first = PictureSkip::RUN + PictureSkip::SLOW_SHOWS;
    assert!(show_pictures(&mut skip, &mut now, first, HALF_RATE, held).is_empty());
    let changes = show_pictures(&mut skip, &mut now, 1, HALF_RATE, held);
    assert!(matches!(changes[..], [PictureSkipChange::On { .. }]));

    // A game that passes over pictures waits on the screen too, but its
    // ticks are not held.
    let mut skip = PictureSkip::default();
    let two_ticks_a_picture = Pace {
        micros: 33_333,
        ticks: 2,
    };
    assert!(show_pictures(&mut skip, &mut now, 600, two_ticks_a_picture, held).is_empty());

    // One late picture among prompt ones is a hitch.
    let prompt = std::time::Duration::from_millis(2);
    let mut skip = PictureSkip::default();
    for _ in 0..50 {
        assert!(show_pictures(&mut skip, &mut now, 7, ON_TIME, prompt).is_empty());
        assert!(show_pictures(&mut skip, &mut now, 1, HALF_RATE, held).is_empty());
    }
    assert!(!skip.skipping());
}

#[test]
fn a_new_session_measures_afresh() {
    let mut skip = PictureSkip::default();
    let mut now = Clock::default();
    take_pictures(&mut skip, &mut now, 4 * PictureSkip::RUN + 1, HALF_RATE);
    assert!(!skip.skipping(), "no gain, so skipping stopped");
    assert!(take_pictures(&mut skip, &mut now, 200, HALF_RATE).is_empty());
    now.epoch = 2;
    now.tick = 0;
    assert_eq!(
        take_pictures(&mut skip, &mut now, 2 * PictureSkip::RUN + 2, HALF_RATE).len(),
        1
    );
    assert!(skip.skipping());
}

#[test]
fn pictures_taken_on_time_are_never_skipped() {
    let mut skip = PictureSkip::default();
    let mut now = Clock::default();
    assert!(take_pictures(&mut skip, &mut now, 600, ON_TIME).is_empty());
    assert!(!skip.skipping());
    assert!(!skip.skip_next());
    // Fifty a second is slow, but not slow enough to give up pictures.
    let fifty = Pace {
        micros: 20_000,
        ticks: 1,
    };
    assert!(take_pictures(&mut skip, &mut now, 600, fifty).is_empty());
    assert!(!skip.skip_next());
}

#[test]
fn a_slow_screen_turns_skipping_on_and_every_second_picture_is_unseen() {
    let mut skip = PictureSkip::default();
    let mut now = Clock::default();
    // The first picture and the run after it settle; the measured run ends
    // twenty pictures on.
    assert!(take_pictures(&mut skip, &mut now, 2 * PictureSkip::RUN, HALF_RATE).is_empty());
    let changes = take_pictures(&mut skip, &mut now, 1, HALF_RATE);
    let [PictureSkipChange::On { ticks_per_second }] = changes[..] else {
        panic!("expected skipping to start, got {changes:?}");
    };
    assert!((ticks_per_second - 30.0).abs() < 0.1);
    assert_eq!(
        [(); 6].map(|()| skip.skip_next()),
        [true, false, true, false, true, false]
    );
    // The game now takes its pictures on time, so skipping stays.
    assert!(take_pictures(&mut skip, &mut now, 600, ON_TIME).is_empty());
    assert!(skip.skipping());
}

#[test]
fn skipping_that_gains_nothing_stops_until_the_window_changes() {
    let mut skip = PictureSkip::default();
    let mut now = Clock::default();
    assert_eq!(
        take_pictures(&mut skip, &mut now, 2 * PictureSkip::RUN + 1, HALF_RATE).len(),
        1
    );
    // One run of grace, then a run that is no faster.
    assert!(take_pictures(&mut skip, &mut now, PictureSkip::RUN, HALF_RATE).is_empty());
    let changes = take_pictures(&mut skip, &mut now, PictureSkip::RUN, HALF_RATE);
    assert!(matches!(changes[..], [PictureSkipChange::NoGain { .. }]));
    assert!(!skip.skip_next());
    assert!(take_pictures(&mut skip, &mut now, 600, HALF_RATE).is_empty());
    assert!(!skip.skipping());
    skip.reset();
    assert_eq!(
        take_pictures(&mut skip, &mut now, 2 * PictureSkip::RUN + 1, HALF_RATE).len(),
        1
    );
    assert!(skip.skipping());
}

#[test]
fn a_load_or_a_pause_is_not_a_slow_screen() {
    let mut skip = PictureSkip::default();
    let mut now = Clock::default();
    for _ in 0..10 {
        assert!(take_pictures(&mut skip, &mut now, PictureSkip::RUN - 1, HALF_RATE).is_empty());
        let load = Pace {
            micros: 300_000,
            ticks: 1,
        };
        assert!(take_pictures(&mut skip, &mut now, 1, load).is_empty());
    }
    assert!(!skip.skipping());
}

#[test]
fn a_screen_still_coming_up_to_speed_after_a_pause_is_not_a_slow_screen() {
    let held = std::time::Duration::from_millis(29);
    let prompt = std::time::Duration::from_millis(2);
    let mut skip = PictureSkip::default();
    let mut now = Clock::default();
    for _ in 0..10 {
        assert!(
            show_pictures(&mut skip, &mut now, 3 * PictureSkip::RUN, ON_TIME, prompt).is_empty()
        );
        let pause = Pace {
            micros: 1_000_000,
            ticks: 1,
        };
        assert!(show_pictures(&mut skip, &mut now, 1, pause, held).is_empty());
        // Held pictures for most of a run while the GPU warms up, then on time.
        let warming = PictureSkip::RUN - 2;
        assert!(show_pictures(&mut skip, &mut now, warming, HALF_RATE, held).is_empty());
    }
    assert!(!skip.skipping());
}

#[test]
fn quick_shows_try_every_picture_again_and_a_failed_try_waits_longer() {
    let quick = std::time::Duration::from_millis(2);
    let slow = std::time::Duration::from_millis(29);
    let mut skip = PictureSkip::default();
    let mut now = Clock::default();
    assert_eq!(skip.shown_after(quick), None);
    take_pictures(&mut skip, &mut now, 2 * PictureSkip::RUN + 1, HALF_RATE);
    assert!(skip.skipping());
    // A slow show starts the count again.
    for _ in 0..PictureSkip::QUICK_SHOWS - 1 {
        assert_eq!(skip.shown_after(quick), None);
    }
    assert_eq!(skip.shown_after(slow), None);
    for _ in 0..PictureSkip::QUICK_SHOWS - 1 {
        assert_eq!(skip.shown_after(quick), None);
    }
    assert_eq!(skip.shown_after(quick), Some(PictureSkipChange::Probe));
    assert!(!skip.skipping());
    // The screen is still slow: skipping returns and the next try needs
    // twice as many quick shows.
    assert_eq!(
        take_pictures(&mut skip, &mut now, PictureSkip::RUN + 1, HALF_RATE).len(),
        1
    );
    for _ in 0..2 * PictureSkip::QUICK_SHOWS - 1 {
        assert_eq!(skip.shown_after(quick), None);
    }
    assert_eq!(skip.shown_after(quick), Some(PictureSkipChange::Probe));
    // This time the screen keeps up, so the wait returns to its start.
    assert!(take_pictures(&mut skip, &mut now, 4 * PictureSkip::RUN, ON_TIME).is_empty());
    take_pictures(&mut skip, &mut now, PictureSkip::RUN + 1, HALF_RATE);
    assert!(skip.skipping());
    for _ in 0..PictureSkip::QUICK_SHOWS - 1 {
        assert_eq!(skip.shown_after(quick), None);
    }
    assert_eq!(skip.shown_after(quick), Some(PictureSkipChange::Probe));
}

#[test]
fn pictures_shown_as_they_fall_due_are_never_retired() {
    let mut catch_up = PictureCatchUp::default();
    for behind in [0, 1].into_iter().cycle().take(600) {
        assert_eq!(catch_up.retire(Some(behind)), None);
    }
    // One late stretch shorter than the run retires nothing either.
    for _ in 0..PictureCatchUp::RUN - 1 {
        assert_eq!(catch_up.retire(Some(4)), None);
    }
    assert_eq!(catch_up.retire(Some(1)), None);
    for _ in 0..PictureCatchUp::RUN - 1 {
        assert_eq!(catch_up.retire(Some(4)), None);
    }
}

#[test]
fn a_standing_line_is_shortened_one_picture_at_a_time() {
    let mut catch_up = PictureCatchUp::default();
    // Each retired picture leaves the next run one tick less late.
    for behind in [4, 3, 2] {
        for _ in 0..PictureCatchUp::RUN - 1 {
            assert_eq!(catch_up.retire(Some(behind)), None);
        }
        assert_eq!(catch_up.retire(Some(behind)), Some(behind));
    }
    for _ in 0..600 {
        assert_eq!(catch_up.retire(Some(1)), None);
    }
}

#[test]
fn a_line_that_does_not_shorten_is_tried_ever_less_often() {
    let mut catch_up = PictureCatchUp::default();
    let mut retired_after = Vec::new();
    let mut since = 0;
    for _ in 0..PictureCatchUp::RUN * 15 {
        since += 1;
        // A clock that could not be read counts for nothing.
        assert_eq!(catch_up.retire(None), None);
        if catch_up.retire(Some(5)).is_some() {
            retired_after.push(since);
            since = 0;
        }
    }
    let run = PictureCatchUp::RUN;
    assert_eq!(retired_after, [run, run, 2 * run, 4 * run]);
    // Back in step, then late again: the wait is at its start.
    assert_eq!(catch_up.retire(Some(0)), None);
    for _ in 0..run - 1 {
        assert_eq!(catch_up.retire(Some(3)), None);
    }
    assert_eq!(catch_up.retire(Some(3)), Some(3));
}
