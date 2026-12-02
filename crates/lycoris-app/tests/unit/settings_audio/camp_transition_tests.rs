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

fn assert_camp_handoff_preserves_pcm(
    bank: SeBank,
    music: Vec<(u32, lycoris_audio::sac_playback::PreparedSac)>,
    dwell: u64,
    identical_script_confirm: bool,
) -> io::Result<()> {
    const CUE_TICK: u64 = 8;
    const CAMP_FADE_OUT_TICKS: u64 = 20;
    const SETTINGS_FADE_IN_TICKS: u64 = 15;
    const CAMP_FADE_IN_TICKS: u64 = 15;
    const HOLD_TICK: u64 = CUE_TICK + 1 + CAMP_FADE_OUT_TICKS;
    let cadence = Duration::from_nanos(16_666_667);
    let mut cue = native_camp_confirm(CUE_TICK)?;
    if identical_script_confirm {
        let record = cue.requests[0];
        cue.requests.push(AudioRequestRecord {
            order: cue.requests.len(),
            ..record
        });
    }
    let native_journal = cue.clone();
    let history = (0..HOLD_TICK)
        .map(|tick| {
            if tick == 0 && !music.is_empty() {
                music_publication(tick, 25)
            } else if tick == CUE_TICK {
                cue.clone()
            } else {
                menu_audio_publication(tick, false, false, Vec::new())
            }
        })
        .collect::<Vec<_>>();
    let make_assets = || {
        let mut assets = AudioAssets {
            bgm: music.clone(),
            ..Default::default()
        };
        assets.banks.insert(bank.clone());
        assets
    };
    let (mut caller, pcm) = captured_lane(make_assets())?;
    let control = caller.control_handle().unwrap();
    let sender = caller.sender().unwrap();
    // The original TopConfirm is published on the original caller before the
    // authored twenty-tick outgoing Camp fade. Nothing is removed or replayed.
    let mut pacer = TickPacer::new(cadence);
    for publication in &history {
        sender.publish_with_map(publication, None)?;
        pacer.wait();
    }
    control.pause();
    await_paused(&control)?;
    let before_publication = caller.status().publication;
    let (menu_lane, menu_pcm) = captured_lane(make_assets())?;
    let mut settings = audio_for_lane(menu_lane);
    settings.retain_caller_music(Some(control.settings_music_hold()?));
    assert!(
        settings.sounds.is_empty(),
        "Camp entry queued another Confirm"
    );
    let mut pacer = TickPacer::new(cadence);
    for _ in 0..SETTINGS_FADE_IN_TICKS + dwell {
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
    // The pause acknowledgment fixes the held sample boundary for exact
    // comparison. The caller still has no new EE Run.
    settings.set_paused(true)?;
    await_paused(&control)?;
    let held_frames = control.host_audio_progress().frames;
    assert!(held_frames > 0);
    let after_publication = caller.status().publication;
    assert_eq!(after_publication.published, before_publication.published);
    assert_eq!(
        after_publication.requests_published, before_publication.requests_published,
        "the Settings hold published another caller cue"
    );
    let expected_requests = cue.requests.len() as u64 + if music.is_empty() { 0 } else { 2 };
    assert_eq!(after_publication.requests_published, expected_requests);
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
        // publication. Settings intentionally retains the hold until then so
        // the native sound producer keeps draining across the return gap.
        drop(control.host_work());
        let publication = menu_audio_publication(tick, false, false, Vec::new());
        sender.publish_with_map(&publication, None)?;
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
    // The caller keeps its retained host work across the return, so whether
    // it renders a held tick after the last publication depends on thread
    // timing. Count those ticks here and check their content against the
    // reference's held render below.
    let tail_held = pcm.lock().unwrap().len() as u64
        - return_start as u64
        - CAMP_FADE_IN_TICKS * 800;
    assert!(tail_held % 800 == 0 && tail_held <= 2 * 800, "{tail_held}");
    caller.finish();
    let report = caller.test_service_report().unwrap();
    assert_eq!(report.totals.missing_frames, 0);
    assert_eq!(report.diagnostics.snapshot_restores, 0);
    assert_eq!(report.diagnostics.late_se, 0);
    assert_eq!(report.final_generation, 1);
    assert_eq!(report.final_positions.tick, HOLD_TICK + CAMP_FADE_IN_TICKS);
    assert_eq!(caller.status().publication.out_of_order, 0);
    let actual = pcm.lock().unwrap();

    let mut reference = timeline();
    for (id, prepared) in &music {
        reference
            .bgm_library_mut()
            .insert(lycoris_audio::bgm_schedule::BgmSource {
                music: *id,
                input: prepared.input(),
                tables: prepared.tables(),
            });
    }
    let mut banks = SeBankSet::new();
    banks.insert(bank);
    let mut expected = Vec::new();
    let mut fade_cue_blocks = 0;
    let mut held_cue_blocks = 0;
    for publication in &history {
        submit_publication(&mut reference, publication);
        let mut block = [0i16; 1600];
        let rendered = reference.render_tick(&banks, &mut block)?;
        fade_cue_blocks += usize::from(rendered.se.peak > 0);
        expected.extend(block.as_chunks::<2>().0.iter().copied());
    }
    for _ in 0..held_frames / 800 {
        let mut block = [0i16; 1600];
        let rendered = reference.render_host_hold_dual(&banks, &mut block, [None, None, None])?;
        assert_eq!(reference.clock().tick(), HOLD_TICK);
        held_cue_blocks += usize::from(rendered.se.peak > 0);
        expected.extend(block.as_chunks::<2>().0.iter().copied());
    }
    assert!(
        fade_cue_blocks > 0,
        "TopConfirm did not sound during the Camp fade"
    );
    assert!(
        held_cue_blocks > 0,
        "the fixture must expose TopConfirm's tail after entry"
    );
    assert_eq!(reference.se_synth().playing(), 0);
    assert_eq!(reference.se_synth().busy_voices(), 0);
    for _ in 0..CAMP_FADE_IN_TICKS {
        let mut block = [0i16; 1600];
        let rendered = reference.render_tick(&banks, &mut block)?;
        assert_eq!(
            rendered.se.peak, 0,
            "return replayed the completed TopConfirm tail"
        );
        expected.extend(block.as_chunks::<2>().0.iter().copied());
    }
    for _ in 0..tail_held / 800 {
        let mut block = [0i16; 1600];
        reference.render_host_hold_dual(&banks, &mut block, [None, None, None])?;
        expected.extend(block.as_chunks::<2>().0.iter().copied());
    }
    assert_eq!(
        *actual, expected,
        "Camp entry lost or duplicated caller SE/BGM PCM"
    );
    assert_eq!(
        cue, native_journal,
        "audio routing changed the native Camp journal"
    );
    eprintln!(
        "Camp retained caller PCM: dwell={dwell} identical_script_confirm={identical_script_confirm} fade_ticks={CAMP_FADE_OUT_TICKS} fade_cue_blocks={fade_cue_blocks} held_cue_blocks={held_cue_blocks} held_frames={held_frames} return_ticks={CAMP_FADE_IN_TICKS} caller_confirm_requests={} replayed_confirm=0 exact_pcm=true restored_tail_equal=true",
        cue.requests.len()
    );
    Ok(())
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

#[test]
fn camp_entry_cue_continues_on_caller_through_fades_and_settings_hold() -> io::Result<()> {
    assert_camp_handoff_preserves_pcm(confirm_bank()?, Vec::new(), 0, false)
}
