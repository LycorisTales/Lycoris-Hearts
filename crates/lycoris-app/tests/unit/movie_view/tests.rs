use super::*;

#[test]
fn completed_script_movie_releases_picture_and_saved_media_ownership() {
    let mut workspace = MovieWorkspace::default();
    workspace.script_token = Some(crate::movie_service::ScriptOwnerToken {
        session_generation: 1,
        request_serial: 1,
    });
    assert!(workspace.script_picture_pending_or_owned());
    workspace.script_terminal_sent = true;
    assert!(!workspace.script_picture_pending_or_owned());
    assert!(workspace.capture_media_state().unwrap().is_none());
}

#[test]
fn primary_movie_policy_omits_only_admitted_usa_attract_without_decoder_or_paint()
-> Result<(), String> {
    use crate::audio_language::PrimaryMoviePolicy;
    use lycoris_engine::movie::{MovieFeedbackKind, MovieManager, PlayMovieCommand, PlayOutcome};

    for (policy, id, omitted) in [
        (PrimaryMoviePolicy::ActiveSource, 6, false),
        (PrimaryMoviePolicy::OmitUsaAttract, 6, true),
        (PrimaryMoviePolicy::OmitUsaAttract, 7, false),
    ] {
        let mut workspace = MovieWorkspace::default();
        workspace.set_primary_movie_policy(policy);
        let bridge = workspace.bridge();
        let mut manager = MovieManager::default();
        let PlayOutcome::Started { serial } = manager.play(
            41,
            12,
            PlayMovieCommand {
                id,
                x: 0,
                y: 0,
                extra: 0,
            },
            false,
            4,
        ) else {
            return Err("native movie fixture did not accept its request".into());
        };
        let request = manager.take_publication(41, 12, 1.0).requests[0];
        bridge.publish(request)?;
        let settings = AppSettings::default();
        workspace.poll_script_requests_when(&settings, || false);
        assert!(bridge.has_pending_request());
        assert!(bridge.take_feedback().is_none());
        assert!(workspace.service.status().movie_id.is_none());

        workspace.poll_script_requests_when(&settings, || true);
        assert!(!bridge.has_pending_request());
        let feedback = bridge
            .take_feedback()
            .ok_or("native terminal feedback missing")?;
        assert_eq!((feedback.generation, feedback.serial), (12, serial));
        if omitted {
            assert_eq!(feedback.kind, MovieFeedbackKind::Omitted);
            assert_eq!(workspace.script_movie_completion(), Ok(false));
            assert!(workspace.picture_stamp().is_none());
            assert!(!workspace.has_script_owner());
            let status = workspace.service.status();
            assert!(status.movie_id.is_none());
            assert_eq!(status.decoded_frames, 0);
            assert_eq!(status.presented_frames, 0);
            assert_eq!(status.decoded_audio_frames, 0);
            assert_eq!(workspace.media.counters().movie_frames_submitted, 0);
        } else {
            // The fixture has no attached source. Reaching the normal refusal
            // proves active-language movie 6 and every other id still start.
            assert_eq!(feedback.kind, MovieFeedbackKind::StartFailed);
            assert!(
                workspace
                    .script_movie_completion()
                    .unwrap_err()
                    .contains("source is not attached")
            );
        }
        manager.run(42, 1.0, Default::default(), Some(feedback), 4);
        assert!(!manager.state().state_4c);
        assert_eq!(
            manager.state().presented_5c,
            lycoris_engine::movie::MOVIE_FINISHED
        );
    }
    Ok(())
}

#[test]
fn accuracy_halt_waits_for_final_frame_commit_and_rejects_later_frames() {
    let bridge = MovieBridge::default();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let frame_bridge = bridge.clone();
    let frame = std::thread::spawn(move || {
        frame_bridge.commit_frame_if_running(|| {
            entered_tx.send(()).expect("announce frame commit");
            release_rx.recv().expect("release frame commit");
        })
    });
    entered_rx.recv().expect("frame commit entered");
    let (halted_tx, halted_rx) = std::sync::mpsc::channel();
    let halt_bridge = bridge.clone();
    let halt = std::thread::spawn(move || {
        halt_bridge.halt_for_accuracy().expect("halt movie");
        halted_tx.send(()).expect("announce halt");
    });
    assert!(
        halted_rx.recv_timeout(Duration::from_millis(30)).is_err(),
        "accuracy halt must wait for an in-flight visible frame commit"
    );
    release_tx.send(()).expect("release frame");
    assert!(frame.join().expect("frame thread"));
    halted_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("halt completed");
    halt.join().expect("halt thread");
    assert!(!bridge.commit_frame_if_running(|| panic!("frame committed after halt")));
}

#[test]
fn strict_accuracy_stop_halts_movie_decode_and_audio_before_ui_poll()
-> Result<(), Box<dyn std::error::Error>> {
    let output = crate::media_output::MediaOutput::default();
    let media = output.client();
    let settings = crate::config::AudioSettings {
        enabled: false,
        ..Default::default()
    };
    media.claim_movie(7, &settings)?;
    let bridge = MovieBridge::default();
    let decoder = Arc::new(AtomicBool::new(false));
    bridge.register_accuracy_movie(Arc::clone(&decoder), media.clone(), 7)?;
    bridge.halt_for_accuracy()?;
    assert!(bridge.accuracy_halted());
    assert!(decoder.load(Ordering::Acquire));
    let block = crate::movie_service::MovieAudioBlock {
        epoch: 7,
        codec: crate::movie_service::MovieAudioCodec::Pcm,
        start_sample: 0,
        pts: None,
        source_primed: false,
        frames: vec![[0, 0]].into_boxed_slice(),
    };
    assert_eq!(
        media.submit_movie(&block)?,
        crate::media_output::MovieSubmit::Paused
    );
    bridge.clear_accuracy_movie();
    assert!(
        bridge.accuracy_halted(),
        "clearing ownership cannot resume the stopped session"
    );
    bridge.reset_accuracy_stop();
    assert!(!bridge.accuracy_halted());
    Ok(())
}

#[test]
fn movie_strips_cover_nonstandard_decoded_rasters_without_gaps() {
    for frame in [[320, 240], [322, 242]] {
        for display in [
            lycoris_render::view::DisplayMode::FourThree,
            lycoris_render::view::DisplayMode::SixteenNine,
        ] {
            let strips = movie_strips(frame, MovieFrameLaw::manual(display));
            assert_eq!(strips.len(), 40, "{frame:?} {display:?}");
            assert_eq!(strips.first().unwrap().uv.left(), 0.0);
            assert_eq!(strips.last().unwrap().uv.right(), 1.0);
            for strip in &strips {
                assert!(strip.destination.width() > 0.0 && strip.destination.height() > 0.0);
                assert!(strip.destination.min.x >= 0.0 && strip.destination.max.x <= 1.0);
                assert!(strip.destination.min.y >= 0.0 && strip.destination.max.y <= 1.0);
                assert!(strip.uv.top().abs() < 1e-6);
                assert!((strip.uv.bottom() - 1.0).abs() < 1e-6);
            }
            for adjacent in strips.windows(2) {
                assert!(
                    (adjacent[0].destination.right() - adjacent[1].destination.left()).abs() < 1e-6
                );
                assert!((adjacent[0].uv.right() - adjacent[1].uv.left()).abs() < 1e-6);
            }
        }
    }
    let strips = movie_strips([320, 240], MovieFrameLaw::default());
    assert!((strips.first().unwrap().destination.left() - 0.25).abs() < 1e-6);
    assert!((strips.last().unwrap().destination.right() - 0.75).abs() < 1e-6);
}

/// The movie clock tracks the endpoint's rate and rejects its step.
///
/// A device that renders in 480-frame callbacks while the presenter samples
/// every 800 frames of timeline is the case that made a correct movie look
/// irregular. The filter must: start on the first observation; follow a
/// perfectly regular endpoint exactly; stay inside a fraction of one
/// callback of the truth while the observation steps; never run backwards;
/// and resynchronise on a real discontinuity rather than crawl to it.
#[test]
fn the_movie_clock_tracks_the_endpoint_rate_and_rejects_its_callback_step() {
    const RATE: f64 = 48_000.0;
    const PASS: f64 = 1.0 / 60.0;
    // Two pictures at 30 fps, the presenter's own tolerance.
    const TOLERANCE: f64 = 2.0 * RATE / 30.0;

    assert_eq!(
        MovieClockFilter::step(None, 0.0, 12_345.0, RATE, TOLERANCE),
        12_345.0,
        "the first observation is taken as it stands"
    );

    // A perfectly regular endpoint is followed exactly.
    let mut position = 0.0;
    for pass in 1..=600 {
        let truth = f64::from(pass) * PASS * RATE;
        position = MovieClockFilter::step(Some(position), PASS, truth, RATE, TOLERANCE);
        assert!(
            (position - truth).abs() < 1.0,
            "pass {pass}: {position} vs {truth}"
        );
    }

    // A stepped observation: the device renders 480 frames at a time, so
    // what the presenter reads is the truth floored to a callback.
    let mut position = 0.0;
    let mut previous = 0.0;
    let mut worst: f64 = 0.0;
    for pass in 1..=600 {
        let truth = f64::from(pass) * PASS * RATE;
        let observed = (truth / 480.0).floor() * 480.0;
        position = MovieClockFilter::step(Some(position), PASS, observed, RATE, TOLERANCE);
        assert!(position >= previous, "pass {pass} ran backwards");
        previous = position;
        if pass > 120 {
            worst = worst.max((position - truth).abs());
        }
    }
    assert!(
        worst < 480.0,
        "the tracked position stayed within one callback of the truth: {worst}"
    );

    // A discontinuity past the tolerance is taken, not crawled to.
    let jumped = MovieClockFilter::step(Some(100_000.0), PASS, 5_000.0, RATE, TOLERANCE);
    assert_eq!(jumped, 5_000.0);
    let far = MovieClockFilter::step(Some(0.0), PASS, 400_000.0, RATE, TOLERANCE);
    assert_eq!(far, 400_000.0);
}

/// A 30 fps movie on a 60 Hz display shows one picture every second pass.
///
/// The due instants then land on the passes themselves, so without the
/// half-pass lead a few milliseconds of jitter in *when* a pass reads the
/// clock decides whether the picture waits another refresh — and the
/// cadence becomes 16.7 / 33.3 / 50 ms instead of 33.3 ms. This drives the
/// whole rule with a jittering sampler and asserts the cadence that comes
/// out, first without the lead (to show the fault is real) and then with
/// it.
#[test]
fn a_movie_due_on_every_second_pass_is_shown_on_every_second_pass() {
    const RATE: f64 = 48_000.0;
    const FPS: f64 = 30.0;
    const PASS: f64 = 1.0 / 60.0;
    const TOLERANCE: f64 = 2.0 * RATE / FPS;

    /// Drive the real gate over 600 passes of a 60 Hz display whose read
    /// instant wanders by a few milliseconds, against an endpoint counter
    /// that steps one 480-frame callback at a time, with the whole audio
    /// timeline offset by `phase` seconds. Returns the passes between
    /// consecutive shown pictures, after the first second.
    fn cadence(phase: f64, locked: bool) -> Vec<usize> {
        let jitter = [0.0035_f64, -0.0021, 0.0009, -0.0038, 0.0026, -0.0007];
        let mut filter = MovieClockFilter::default();
        let mut position: Option<f64> = None;
        let mut shown: Option<u64> = None;
        let mut shown_at = 0.0_f64;
        let mut gaps = Vec::new();
        let mut since = 0_usize;
        for pass in 0..600_usize {
            let at =
                f64::from(u32::try_from(pass).unwrap_or(0)) * PASS + jitter[pass % jitter.len()];
            let elapsed = if pass == 0 { 0.0 } else { PASS };
            if elapsed > 0.0 {
                filter.pass_period = if filter.pass_period > 0.0 {
                    filter.pass_period + (elapsed - filter.pass_period) * PASS_PERIOD_WEIGHT
                } else {
                    elapsed
                };
            }
            let observed = (((at + phase).max(0.0) * RATE) / 480.0).floor() * 480.0;
            let filtered = MovieClockFilter::step(position, elapsed, observed, RATE, TOLERANCE);
            position = Some(filtered);
            let lead = filter.presentation_lead_samples(RATE);
            let gate = PictureGate {
                has_sequence: true,
                has_clock: true,
                audio_target: Some(((filtered + lead) * FPS / RATE).floor() as u64),
                audio_due: Some((filtered * FPS / RATE).floor() as u64),
                cadence_due: !locked
                    || shown.is_none()
                    || at - shown_at >= 1.0 / FPS - 0.5 * filter.pass_period_seconds(),
                ..PictureGate::default()
            };
            since += 1;
            if gate.eligible(shown, 0) {
                shown = Some(shown.map_or(0, |last| last + 1));
                shown_at = at;
                if pass > 60 {
                    gaps.push(since);
                }
                since = 0;
            }
        }
        gaps
    }

    // Every phase of the audio timeline against the display grid, in
    // sixteenths of a picture. Unlocked, at least one of them must show the
    // fault; locked, none of them may.
    let mut unlocked_faults = 0;
    for step in 0..16 {
        let phase = f64::from(step) / 16.0 / FPS;
        if cadence(phase, false).iter().any(|gap| *gap != 2) {
            unlocked_faults += 1;
        }
        let locked = cadence(phase, true);
        assert!(
            locked.iter().all(|gap| *gap == 2),
            "phase {step}/16: every picture should be shown exactly two \
             passes after the last: {locked:?}"
        );
    }
    assert!(
        unlocked_faults > 0,
        "the sampling-phase fault the lock corrects must be reproducible"
    );
}

/// Polls far shorter than a picture follow the movie clock without drifting.
///
/// Timed from the previous picture alone, each picture waited for the first
/// poll after a picture period less half a poll, so every take landed a
/// little later than the last and a 29.97 fps movie walked a whole picture
/// behind its own audio. This drives the real filter and gate with polls
/// about 0.6 ms apart against a sample-accurate endpoint: every take lands
/// within one poll of its due time and never earlier than the lead allows,
/// and without the clock's due bound the walk is reproduced.
#[test]
fn polls_far_shorter_than_a_picture_follow_the_movie_clock_without_drift() {
    const RATE: f64 = 48_000.0;
    const FPS: f64 = 30_000.0 / 1_001.0;
    const TOLERANCE: f64 = 2.0 * RATE / FPS;
    const POLLS: [f64; 5] = [0.000_55, 0.000_65, 0.000_6, 0.000_7, 0.000_5];
    const LONGEST_POLL: f64 = 0.000_7;
    const PICTURES: usize = 101;

    /// Seconds after its due time each picture was taken.
    fn lateness(bounded: bool) -> Vec<f64> {
        let start = Instant::now();
        let mut filter = MovieClockFilter::default();
        let mut shown: Option<u64> = None;
        let mut shown_at = 0.0_f64;
        let mut late = Vec::new();
        let mut at = 0.0_f64;
        for poll in 0..20_000_usize {
            if late.len() == PICTURES {
                break;
            }
            let smoothed = filter.sample(
                start + Duration::from_secs_f64(at),
                (at * RATE).floor(),
                RATE,
                TOLERANCE,
            );
            let lead = filter.presentation_lead_samples(RATE);
            let gate = PictureGate {
                has_sequence: true,
                has_clock: true,
                audio_target: Some(((smoothed + lead) * FPS / RATE).floor() as u64),
                audio_due: bounded.then(|| (smoothed * FPS / RATE).floor() as u64),
                cadence_due: shown.is_none()
                    || at - shown_at >= 1.0 / FPS - 0.5 * filter.pass_period_seconds(),
                ..PictureGate::default()
            };
            if gate.eligible(shown, 0) {
                let next = shown.map_or(0, |frame| frame + 1);
                late.push(at - next as f64 / FPS);
                shown = Some(next);
                shown_at = at;
            }
            at += POLLS[poll % POLLS.len()];
        }
        late
    }

    // One endpoint sample of slack: the endpoint counts whole samples.
    let slack = 1.0 / RATE;
    let bounded = lateness(true);
    assert_eq!(bounded.len(), PICTURES);
    for (picture, late) in bounded.iter().enumerate() {
        assert!(
            *late > -0.5 * LONGEST_POLL - slack && *late < LONGEST_POLL + slack,
            "picture {picture} was taken {:.3} ms from its due time",
            late * 1_000.0
        );
    }
    let walked = lateness(false);
    assert!(
        walked.last().is_some_and(|late| *late > 0.5 / FPS),
        "timing each picture from the last alone must reproduce the walk: {:?}",
        walked.last()
    );
}

/// The presenter takes every picture the movie clock has already passed,
/// bounded by the two ready slots, and never more than one on the wall
/// clock. This is the rule that stopped presentation throttling the
/// decoder — and, through the one source worker, the audio.
#[test]
fn the_movie_clock_decides_how_many_ready_pictures_a_pass_consumes() {
    // Four frames behind picture 9: take 10, take 11 in the same pass
    // (discarding 10), and stop — leaving exactly the tolerated lag rather
    // than skipping every picture the clock has passed.
    let behind = PictureGate {
        has_sequence: true,
        has_clock: true,
        audio_target: Some(13),
        cadence_due: true,
        ..PictureGate::default()
    };
    assert!(behind.eligible(Some(9), 0));
    assert!(behind.eligible(Some(10), 1));
    assert!(!behind.eligible(Some(11), 2));
    assert!(behind.eligible(None, 0));
    // A lag inside the tolerance takes exactly one picture per pass, so
    // every picture reaches the texture.
    for lag in 1..=MAX_PICTURE_LAG_FRAMES {
        let tolerated = PictureGate {
            audio_target: Some(9 + lag),
            ..behind
        };
        assert!(tolerated.eligible(Some(8), 0), "lag {lag}");
        assert!(!tolerated.eligible(Some(9), 1), "lag {lag}");
    }
    // The display phase lock. One picture due but the previous one shown
    // less than a picture period ago: wait for the pass nearest its due
    // time. More than one due: a real backlog, taken at once.
    let early = PictureGate {
        cadence_due: false,
        ..behind
    };
    assert!(!early.eligible(Some(12), 0), "one due, but too soon");
    assert!(early.eligible(Some(11), 0), "a backlog is never held back");
    assert!(early.eligible(None, 0), "the first picture never waits");
    // The lock may spend the half-pass lead but never waits past the
    // picture's due time on the clock.
    assert!(
        !PictureGate {
            audio_due: Some(12),
            ..early
        }
        .eligible(Some(12), 0),
        "13 is only inside the lead"
    );
    assert!(
        PictureGate {
            audio_due: Some(13),
            ..early
        }
        .eligible(Some(12), 0),
        "13 is due on the clock"
    );

    let primed = PictureGate {
        has_sequence: true,
        has_clock: true,
        audio_target: None,
        ..PictureGate::default()
    };
    assert!(primed.eligible(None, 0));
    assert!(!primed.eligible(Some(0), 1));

    let no_endpoint = PictureGate {
        has_sequence: true,
        wall_due: true,
        ..PictureGate::default()
    };
    assert!(no_endpoint.eligible(Some(4), 0));
    assert!(!no_endpoint.eligible(Some(4), 1));
    let quiet = PictureGate {
        has_sequence: true,
        wall_due: false,
        ..PictureGate::default()
    };
    assert!(!quiet.eligible(Some(4), 0));

    let draining = PictureGate {
        drain_due: true,
        wall_due: true,
        ..PictureGate::default()
    };
    assert!(draining.eligible(Some(400), 0));
    assert!(!draining.eligible(Some(400), 1));
    assert!(
        !PictureGate {
            wall_due: false,
            ..draining
        }
        .eligible(Some(400), 0),
        "poll frequency cannot accelerate pictures after the audio fence"
    );
}

/// The host token is the exact generation/serial pair emitted by the
/// engine movie manager; stale feedback is rejected there. This bridge
/// test proves the app does not reinterpret either half.
#[test]
fn script_bridge_preserves_movie_ownership_token() -> Result<(), String> {
    let bridge = MovieBridge::default();
    let request = lycoris_engine::movie::MovieRequestRecord {
        tick: 7,
        generation: 9,
        serial: 11,
        kind: lycoris_engine::movie::MovieRequestKind::Stop {
            reason: lycoris_engine::movie::MovieStopReason::Script,
        },
    };
    assert!(!bridge.has_pending_request());
    bridge.publish(request)?;
    assert!(
        bridge.has_pending_request(),
        "a queued takeover bypasses scene pacing before the host UI polls"
    );
    assert_eq!(bridge.take_request(), Some(request));
    assert!(!bridge.has_pending_request());
    let feedback = lycoris_engine::movie::MovieFeedback {
        generation: 9,
        serial: 11,
        kind: lycoris_engine::movie::MovieFeedbackKind::Presented { frames: 3 },
    };
    bridge.feedback(feedback)?;
    assert_eq!(bridge.take_feedback(), Some(feedback));
    for _ in 0..SCRIPT_MOVIE_DEPTH {
        bridge.publish(request)?;
    }
    assert!(bridge.publish(request).is_err());
    for _ in 0..SCRIPT_MOVIE_DEPTH {
        assert_eq!(bridge.take_request(), Some(request));
    }
    assert!(
        !bridge.has_pending_request(),
        "a refused full-queue request cannot leave admission permanently bypassed"
    );
    Ok(())
}

/// Decoder completion cannot bypass a still-running audio clock. Movie 5
/// has 151 pictures, so its last picture still needs authored-rate pacing
/// if its PTS is beyond the point where the audio output reaches its end.
#[test]
fn natural_completion_drains_every_decoded_video_picture() {
    assert!(final_video_drain_due(MoviePhase::Draining, 151, 150, true));
    assert!(!final_video_drain_due(
        MoviePhase::Draining,
        151,
        150,
        false
    ));
    assert!(!final_video_drain_due(MoviePhase::Draining, 151, 151, true));
    assert!(!final_video_drain_due(MoviePhase::Playing, 151, 150, true));
    assert!(!final_video_drain_due(
        MoviePhase::Completed,
        151,
        150,
        true
    ));
    assert!(audio_finish_due(MoviePhase::Draining, false));
    assert!(!audio_finish_due(MoviePhase::Draining, true));
}

#[test]
fn natural_end_requires_current_final_picture_paint_ack() {
    let first = (1948, egui::TextureId::Managed(1));
    let last = (1949, egui::TextureId::Managed(1));
    assert!(!final_picture_painted(Some(last), Some(first)));
    assert!(!final_picture_painted(Some(last), None));
    assert!(final_picture_painted(Some(last), Some(last)));
    assert!(!final_picture_painted(
        Some((1949, egui::TextureId::Managed(2))),
        Some(last)
    ));
    assert!(final_picture_painted(None, None));
}
