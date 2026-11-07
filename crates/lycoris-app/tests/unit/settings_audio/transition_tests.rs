fn submit_publication(timeline: &mut AudioTimeline<'_>, publication: &AudioPublication) {
    for request in session_batch(publication).requests {
        match request.kind {
            ServiceRequest::Se(kind) => assert!(
                timeline
                    .submit_se(ScheduledRequest {
                        tick: request.tick,
                        order: request.order,
                        request: kind,
                    })
                    .is_none()
            ),
            ServiceRequest::Bgm(kind) => assert!(
                timeline
                    .submit_bgm(lycoris_audio::bgm_schedule::ScheduledBgm {
                        tick: request.tick,
                        order: request.order,
                        request: kind,
                    },)
                    .is_none()
            ),
            _ => panic!("this transition fixture has no dialogue"),
        }
    }
}

fn music_publication(tick: u64, music: u32) -> AudioPublication {
    let mut publication = menu_audio_publication(tick, true, false, Vec::new());
    let AudioRequestKind::BgmSet { music: slot, .. } = &mut publication.requests[0].kind else {
        unreachable!();
    };
    *slot = music;
    publication
}

fn captured_lane(assets: AudioAssets) -> io::Result<(AudioLane, Arc<Mutex<Vec<StereoFrame>>>)> {
    let (sender, source, link) = session_publication_channel(1);
    let pcm = Arc::new(Mutex::new(Vec::new()));
    let sink = CaptureSink {
        // Native SAC decoding is exercised at the real48k rate. Accelerating
        // consumption would test CPU scheduling under an impossible endpoint.
        sink: SimulatedSink::try_new(48_000, 48_000, 8192)?,
        pcm: Arc::clone(&pcm),
        muted: false,
    };
    let service = AudioPlaybackService::start(
        ServiceConfig {
            block_frames: 800,
            poll_interval: Duration::from_micros(200),
            ..Default::default()
        },
        assets,
        source,
        sink,
    )?;
    Ok((AudioLane::from_test_service(service, sender, link), pcm))
}

fn assert_title_handoff_preserves_pcm(
    bank: SeBank,
    mut cue: AudioPublication,
    music: Vec<(u32, lycoris_audio::sac_playback::PreparedSac)>,
    dwell: u64,
) -> io::Result<()> {
    // The original title plays its cue, stops title BGM over45 ticks, and
    // reaches Settings after the authored20-frame fade. The cue lasts longer.
    const PREFIX_TICKS: u64 = 22;
    cue.tick = 1;
    for record in &mut cue.requests {
        record.tick = 1;
    }
    assert_eq!(cue.camp_settings_opening_order, None);
    let mut assets = AudioAssets {
        bgm: music.clone(),
        ..Default::default()
    };
    assets.banks.insert(bank.clone());
    let (lane, pcm) = captured_lane(assets)?;
    let sender = lane.sender().unwrap();
    for tick in 0..PREFIX_TICKS {
        let publication = if tick == 0 && !music.is_empty() {
            music_publication(tick, 0x17)
        } else if tick == 1 {
            cue.clone()
        } else {
            menu_audio_publication(tick, false, false, Vec::new())
        };
        sender.publish_with_map(&publication, None)?;
        std::thread::sleep(Duration::from_nanos(16_666_667));
    }
    let mut settings = SettingsAudio::from_title_audio(lane, Path::new("unused-legacy-source"))?;
    assert!(
        settings.sounds.is_empty(),
        "the title cue must never be queued again"
    );
    for _ in 0..dwell {
        settings.tick()?;
        std::thread::sleep(Duration::from_nanos(16_666_667));
    }
    settings.close();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !settings.is_drained() {
        assert!(
            Instant::now() < deadline,
            "retained title audio did not drain"
        );
        settings.tick()?;
        std::thread::sleep(Duration::from_nanos(16_666_667));
    }
    let menu_ticks = settings.tick;
    settings.finish();
    let report = settings.lane.test_service_report().unwrap();
    assert_eq!(report.totals.missing_frames, 0);
    assert_eq!(report.diagnostics.snapshot_restores, 0);
    assert_eq!(report.final_generation, 1);
    assert_eq!(report.diagnostics.late_se, 0);
    assert_eq!(settings.lane.status().publication.out_of_order, 0);
    let actual = pcm.lock().unwrap();
    let mut reference = AudioTimeline::try_new(48_000, 60, 1, 800).map_err(io::Error::other)?;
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
    let mut cue_blocks = 0;
    let mut last_cue = 0;
    for tick in 0..PREFIX_TICKS + menu_ticks {
        let mut publication = if tick == 0 && !music.is_empty() {
            music_publication(tick, 0x17)
        } else if tick == 1 {
            cue.clone()
        } else if tick < PREFIX_TICKS {
            menu_audio_publication(tick, false, false, Vec::new())
        } else {
            let local = tick - PREFIX_TICKS;
            menu_audio_publication(local, local == 0 && dwell > 0, local == dwell, Vec::new())
        };
        if tick >= PREFIX_TICKS {
            publication.tick = tick;
            for record in &mut publication.requests {
                record.tick = tick;
            }
        }
        submit_publication(&mut reference, &publication);
        let mut block = [0i16; 1600];
        let rendered = reference.render_tick(&banks, &mut block)?;
        if rendered.se.peak > 0 {
            cue_blocks += 1;
            last_cue = tick;
        }
        expected.extend(block.as_chunks::<2>().0.iter().copied());
    }
    assert!(
        last_cue >= PREFIX_TICKS,
        "the fixture must expose the lost tail after entry"
    );
    assert_eq!(
        *actual, expected,
        "New Game lost or duplicated native title PCM at Settings entry"
    );
    assert_eq!(reference.se_synth().playing(), 0);
    assert_eq!(reference.se_synth().busy_voices(), 0);
    eprintln!(
        "NewGame retained PCM: dwell={dwell} cue_blocks={cue_blocks} last_cue_tick={last_cue} title_prefix_ticks={PREFIX_TICKS} menu_ticks={menu_ticks} rendered_frames={} replayed_confirm=0",
        actual.len()
    );
    Ok(())
}

#[test]
fn new_game_immediate_back_retains_the_title_cue_without_replaying_it() -> io::Result<()> {
    let mut cue = menu_audio_publication(1, false, false, vec![MenuSound::Confirm]);
    let AudioRequestKind::SePlay { params, .. } = &mut cue.requests[0].kind else {
        unreachable!()
    };
    params.p6 = 127; // Authored title cue volume, distinct from Camp112.
    assert_title_handoff_preserves_pcm(confirm_bank()?, cue, Vec::new(), 0)
}
