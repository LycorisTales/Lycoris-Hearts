fn native_camp_confirm(tick: u64) -> io::Result<AudioPublication> {
    // World contains the full native application state, so use the same large
    // stack as the other direct-world fixtures rather than a test-thread ABI.
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(move || {
            use lycoris_engine::{
                accuracy::AccuracyPolicy,
                flags::EventFlags,
                interpreter::Interpreter,
                pad::Ps2PadState,
                rng::EngineRandom,
                world::{PlaybackPolicy, World},
            };
            let mut world = World::new(
                lycoris_core::GameBuild::Usa,
                PlaybackPolicy {
                    accuracy: AccuracyPolicy::Preview,
                    ..Default::default()
                },
            );
            assert!(world.game_mode.menu.start(3));
            assert!(world.game_mode.menu.select_tag(5));
            let mut interpreter =
                Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
            for _ in 0..8 {
                world.run_application_mode(&mut interpreter, Ps2PadState::default(), 1.0)?;
            }
            world.run_application_mode(
                &mut interpreter,
                Ps2PadState {
                    connected: true,
                    held: lycoris_engine::pad::CROSS,
                    pressed: lycoris_engine::pad::CROSS,
                    ..Default::default()
                },
                1.0,
            )?;
            let mut publication = world.take_audio_publication(1, 1.0);
            assert_eq!(publication.requests.len(), 1);
            assert_eq!(publication.camp_settings_opening_order, Some(0));
            assert!(matches!(
                publication.requests[0].kind,
                AudioRequestKind::SePlay {
                    bank: 0,
                    id: 1,
                    packed: 0,
                    positional: false,
                    in_world: false,
                    spatial: None,
                    params: SeParams {
                        p5: 0,
                        p6: 112,
                        p7: 64,
                        p8: 0
                    },
                }
            ));
            // Schedule the actual native request after the test's BGM prefix.
            publication.tick = tick;
            for record in &mut publication.requests {
                record.tick = tick;
            }
            Ok(publication)
        })?
        .join()
        .map_err(|_| io::Error::other("native Camp cue fixture panicked"))?
}

/// Wait until the caller's audio worker has acknowledged a pause: no held
/// block renders after that.
fn await_paused(control: &crate::audio_lane::AudioControl) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !control.bgm_delivery_paused() {
        if Instant::now() >= deadline {
            return Err(io::Error::other("the caller audio worker did not pause"));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

/// Camp publishes its Confirm on the caller's lane, fades out, and holds that
/// lane while Settings runs on its own. The hold publishes nothing on the
/// caller, the menu lane carries no request, and the caller's clock resumes at
/// the held tick with no lost frame.
#[test]
fn camp_entry_keeps_the_callers_lane_through_fades_and_settings_hold() -> io::Result<()> {
    const CUE_TICK: u64 = 8;
    const CAMP_FADE_OUT_TICKS: u64 = 20;
    const SETTINGS_FADE_IN_TICKS: u64 = 15;
    const CAMP_FADE_IN_TICKS: u64 = 15;
    const HOLD_TICK: u64 = CUE_TICK + 1 + CAMP_FADE_OUT_TICKS;
    let cadence = Duration::from_nanos(16_666_667);
    let cue = native_camp_confirm(CUE_TICK)?;
    let (mut caller, pcm) = captured_lane()?;
    let control = caller.control_handle().unwrap();
    let sender = caller.sender().unwrap();
    let mut pacer = TickPacer::new(cadence);
    for tick in 0..HOLD_TICK {
        let publication = if tick == CUE_TICK {
            cue.clone()
        } else {
            menu_audio_publication(tick, false, false, Vec::new())
        };
        sender.publish(&publication)?;
        pacer.wait();
    }
    control.pause();
    await_paused(&control)?;
    let before_publication = caller.status().publication;
    let (menu_lane, menu_pcm) = captured_lane()?;
    let mut settings = audio_for_lane(menu_lane);
    settings.retain_caller_music(Some(control.settings_music_hold()?));
    assert!(
        settings.sounds.is_empty(),
        "Camp entry queued another Confirm"
    );
    let mut pacer = TickPacer::new(cadence);
    for _ in 0..SETTINGS_FADE_IN_TICKS {
        settings.tick()?;
        pacer.wait();
    }
    settings.close();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !settings.is_drained() {
        assert!(
            Instant::now() < deadline,
            "Camp Settings menu did not drain"
        );
        settings.tick()?;
        pacer.wait();
    }
    // The caller still has no new EE Run.
    settings.set_paused(true)?;
    await_paused(&control)?;
    assert!(control.host_audio_progress().frames > 0);
    let after_publication = caller.status().publication;
    assert_eq!(after_publication.published, before_publication.published);
    assert_eq!(
        after_publication.requests_published,
        cue.requests.len() as u64,
        "the Settings hold published another caller cue"
    );
    assert_eq!(settings.lane.status().publication.requests_published, 0);
    settings.finish();
    assert_eq!(caller.counters().state, "paused");
    assert!(
        menu_pcm
            .lock()
            .unwrap()
            .iter()
            .all(|frame| *frame == [0, 0])
    );

    let return_start = pcm.lock().unwrap().len();
    let mut pacer = TickPacer::new(cadence);
    for tick in HOLD_TICK..HOLD_TICK + CAMP_FADE_IN_TICKS {
        // Ordinary caller Runs release their host-work scope before audio
        // publication.
        drop(control.host_work());
        sender.publish(&menu_audio_publication(tick, false, false, Vec::new()))?;
        if tick == HOLD_TICK {
            control.resume();
        }
        pacer.wait();
    }
    caller.complete();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !caller.is_drained() {
        assert!(Instant::now() < deadline, "Camp return PCM did not drain");
        std::thread::sleep(Duration::from_millis(1));
    }
    // Whether a held tick renders after the last publication depends on
    // thread timing.
    let tail_held =
        pcm.lock().unwrap().len() as u64 - return_start as u64 - CAMP_FADE_IN_TICKS * 800;
    assert!(tail_held % 800 == 0 && tail_held <= 2 * 800, "{tail_held}");
    caller.finish();
    let report = caller.test_service_report().unwrap();
    assert_eq!(report.totals.missing_frames, 0);
    assert_eq!(report.diagnostics.snapshot_restores, 0);
    assert_eq!(report.diagnostics.late_se, 0);
    assert_eq!(report.final_generation, 1);
    assert_eq!(report.final_positions.tick, HOLD_TICK + CAMP_FADE_IN_TICKS);
    assert_eq!(caller.status().publication.out_of_order, 0);
    Ok(())
}
