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
    assert_eq!(report.diagnostics.seeks, 0);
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

fn native_source() -> io::Result<(
    std::path::PathBuf,
    Box<dyn lycoris_formats::source::AssetSource>,
)> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH USA source required"))?;
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    Ok((path, source))
}

fn native_bank(source: &dyn lycoris_formats::source::AssetSource) -> io::Result<SeBank> {
    let disk = lycoris_core::DiskIndex(lycoris_formats::seqw::KEEP_SE_DISK);
    SeBank::load(
        0,
        "original USA KEEPSE",
        source.read_range(disk, 0, source.size(disk)?)?,
    )
}

fn native_music(
    path: &Path,
    source: &dyn lycoris_formats::source::AssetSource,
    ids: &[u32],
) -> io::Result<Vec<(u32, lycoris_audio::sac_playback::PreparedSac)>> {
    let tables = crate::audio_assets::resolve_sac_tables(None, Some(path))?.tables;
    ids.iter()
        .map(|id| {
            let disk = lycoris_core::DiskIndex(
                lycoris_audio::bgm_schedule::music_disk_index(*id).unwrap(),
            );
            let bytes = source.read_range(disk, 0, source.size(disk)?)?;
            Ok((
                *id,
                lycoris_audio::sac_playback::PreparedSac::new(bytes.into(), Arc::clone(&tables))?,
            ))
        })
        .collect()
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; original title EVD, KEEPSE and SAC PCM"]
fn native_new_game_selection_handoff_preserves_pcm_through_settings_and_back() -> io::Result<()> {
    use lycoris_engine::{
        flags::EventFlags,
        rng::EngineRandom,
        session::{EventEntry, PreparedEvent, PreparedIdentity, SessionOptions},
        world::EventAssets,
    };
    let (path, source) = native_source()?;
    let (mut provider, build, revision) = lycoris_session_assets::SourceAssets::open(&path)?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    let payload = provider
        .map_script(990, 256)?
        .ok_or_else(|| io::Error::other("title EVD missing"))?;
    let script = lycoris_formats::evd::Script::parse(&payload, 4096, 1024)?;
    assert_eq!(script.instruction(0x570)?.opcode(), 0x10);
    // Execute only the original New Game endpoint block, without UI bypass
    // inputs or reconstructed sound parameters; all command bytes are native.
    let endpoint = payload[..12]
        .iter()
        .chain(payload[0x570..0x598].iter())
        .copied()
        .collect::<Vec<_>>();
    struct EmptyAssets;
    impl EventAssets for EmptyAssets {}
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: "native-title-cue-test",
            layout_version: lycoris_engine::session::LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 990,
            script: 256,
            mode: 3,
            schedule_percent: 0.0,
        },
        payload: endpoint.into(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: Vec::new(),
    };
    let mut session = lycoris_engine::session::PlaybackSession::start(
        prepared,
        Box::new(EmptyAssets),
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0)),
    )?;
    let cue = session.run()?.audio;
    eprintln!("original USA NewGame endpoint requests: {:?}", cue.requests);
    assert_eq!(cue.requests.len(), 2);
    assert!(matches!(
        cue.requests[0].kind,
        AudioRequestKind::SePlay {
            bank: 0,
            id: 1,
            packed,
            positional: false,
            params: SeParams {
                p5: 0,
                p6: 127,
                p7: 64,
                p8: 0
            },
            ..
        } if packed & 0x8000_0000 != 0
    ));
    assert!(matches!(
        cue.requests[1].kind,
        AudioRequestKind::BgmStop { bank: 0, fade: 45 }
    ));
    let native_journal = session.export_replay_transcript();
    let music = native_music(&path, source.as_ref(), &[0x17, 0x26])?;
    for dwell in [0, 5] {
        assert_title_handoff_preserves_pcm(
            native_bank(source.as_ref())?,
            cue.clone(),
            music.clone(),
            dwell,
        )?;
    }
    assert_eq!(session.export_replay_transcript(), native_journal);
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; renders original SAC with held world ticks"]
fn native_camp_music_hold_continues_pcm_and_preserves_resume_and_snapshot_position()
-> io::Result<()> {
    const PREFIX: u64 = 8;
    const RETURN: u64 = 5;
    let (path, source) = native_source()?;
    let music = native_music(&path, source.as_ref(), &[25])?;
    let make_assets = || AudioAssets {
        bgm: music.clone(),
        ..Default::default()
    };
    let (mut caller, pcm) = captured_lane(make_assets())?;
    let control = caller.seeker().unwrap();
    control.pause();
    control.host_holds()?; // Boundary acknowledgment, no sleep-based inference.
    let sender = caller.sender().unwrap();
    for tick in 0..PREFIX {
        let publication = if tick == 0 {
            music_publication(tick, 25)
        } else {
            menu_audio_publication(tick, false, false, Vec::new())
        };
        sender.publish_with_map(&publication, None)?;
    }
    let before_publication = caller.status().publication;
    let hold = control.settings_music_hold()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let frames = control
            .host_holds()?
            .iter()
            .map(|hold| hold.frames)
            .sum::<u64>();
        if frames >= 96_000 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Camp music stopped with its paused world"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    control.pause();
    let holds = control.host_holds()?;
    let held_frames = holds.iter().map(|hold| hold.frames).sum::<u64>();
    assert!(holds.iter().all(|hold| hold.tick == PREFIX));
    let after_publication = caller.status().publication;
    assert_eq!(after_publication.published, before_publication.published);
    assert_eq!(
        after_publication.requests_published,
        before_publication.requests_published
    );
    let progress = hold.progress();
    assert!(progress.music_frames > 0 && progress.music_energy > 0);
    drop(hold);
    control.host_holds()?;
    assert_eq!(caller.counters().state, "paused");
    let before_resume = pcm.lock().unwrap().len();
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(
        pcm.lock().unwrap().len(),
        before_resume,
        "return resumed a debug-paused caller"
    );

    // Replay the same hold into a silent restored service before admitting
    // the next original EE tick; neither a new BGM command nor a seek restart
    // is substituted for continuing the current decoder.
    let (mut restored, restored_pcm) = captured_lane(make_assets())?;
    let restored_control = restored.seeker().unwrap();
    let completed = restored_control.reconstruct_with_holds(PREFIX, holds.clone())?;
    let restored_sender = restored.sender().unwrap();
    for tick in 0..PREFIX {
        restored_sender.publish_with_map(
            &if tick == 0 {
                music_publication(tick, 25)
            } else {
                menu_audio_publication(tick, false, false, Vec::new())
            },
            None,
        )?;
    }
    completed
        .recv_timeout(Duration::from_secs(10))
        .map_err(io::Error::other)??;
    assert!(restored_pcm.lock().unwrap().is_empty());
    for tick in PREFIX..PREFIX + RETURN {
        let publication = menu_audio_publication(tick, false, false, Vec::new());
        sender.publish_with_map(&publication, None)?;
        restored_sender.publish_with_map(&publication, None)?;
    }
    caller.complete();
    restored.complete();
    control.resume();
    restored_control.resume();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !caller.is_drained() || !restored.is_drained() {
        assert!(Instant::now() < deadline, "Camp return PCM did not drain");
        std::thread::sleep(Duration::from_millis(1));
    }
    caller.finish();
    restored.finish();
    let actual = pcm.lock().unwrap();
    let restored_samples = restored_pcm.lock().unwrap();
    assert_eq!(
        &actual[actual.len() - RETURN as usize * 800..],
        &*restored_samples
    );
    assert_eq!(
        caller.test_service_report().unwrap().final_positions.tick,
        PREFIX + RETURN
    );
    let mut reference = AudioTimeline::try_new(48_000, 60, 1, 800).map_err(io::Error::other)?;
    let prepared = &music[0].1;
    reference
        .bgm_library_mut()
        .insert(lycoris_audio::bgm_schedule::BgmSource {
            music: 25,
            input: prepared.input(),
            tables: prepared.tables(),
        });
    let banks = SeBankSet::new();
    submit_publication(&mut reference, &music_publication(0, 25));
    let mut expected = Vec::new();
    for index in 0..PREFIX + held_frames / 800 + RETURN {
        let mut block = [0i16; 1600];
        if (PREFIX..PREFIX + held_frames / 800).contains(&index) {
            reference.render_host_hold_dual(&banks, &mut block, None)?;
            assert_eq!(reference.clock().tick(), PREFIX);
        } else {
            reference.render_tick(&banks, &mut block)?;
        }
        expected.extend(block.as_chunks::<2>().0.iter().copied());
    }
    assert_eq!(
        *actual, expected,
        "Camp BGM paused, restarted, or lost samples during the hold"
    );
    assert!(
        actual[PREFIX as usize * 800..(PREFIX * 800 + held_frames) as usize]
            .iter()
            .any(|frame| *frame != [0, 0])
    );
    eprintln!(
        "native Camp BGM: original_tick={PREFIX} held_frames={held_frames} music_frames={} music_energy={} return_ticks={RETURN} exact_pcm=true restored_tail_equal=true",
        progress.music_frames, progress.music_energy
    );
    Ok(())
}
