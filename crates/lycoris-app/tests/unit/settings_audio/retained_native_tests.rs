fn retained_settings_cut(
    port: &dyn lycoris_engine::bgm_service::BgmServicePort,
) -> io::Result<lycoris_engine::bgm_service::BgmFrozenCut> {
    use lycoris_engine::bgm_service::BgmBarrierKind;
    let was_frozen = port.status()?.frozen;
    let cut = port.freeze(BgmBarrierKind::Checkpoint)?;
    if !was_frozen {
        port.resume(cut.cut)?;
    }
    assert!(
        cut.failure.is_none(),
        "native source failed: {:?}",
        cut.failure
    );
    Ok(cut)
}

fn retained_settings_title_cue(
    assets: &mut lycoris_session_assets::SourceAssets,
    build: lycoris_core::GameBuild,
    revision: String,
) -> io::Result<AudioPublication> {
    use lycoris_engine::{
        flags::EventFlags,
        rng::EngineRandom,
        session::{EventEntry, PreparedEvent, PreparedIdentity, SessionOptions},
        world::EventAssets,
    };
    let payload = assets
        .map_script(990, 256)?
        .ok_or_else(|| io::Error::other("original title EVD absent"))?;
    let script = lycoris_formats::evd::Script::parse(&payload, 4096, 1024)?;
    assert_eq!(script.instruction(0x570)?.opcode(), 0x10);
    // Run the actual New Game endpoint records, including the title's
    // KEEP0 confirm and Stop0/45, without rewriting their sound parameters.
    let endpoint = payload[..12]
        .iter()
        .chain(payload[0x570..0x598].iter())
        .copied()
        .collect::<Vec<_>>();
    struct EndpointAssets;
    impl EventAssets for EndpointAssets {}
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: "retained-native-settings-test",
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
        Box::new(EndpointAssets),
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0)),
    )?;
    let publication = session.run()?.audio;
    assert_eq!(publication.requests.len(), 2);
    assert!(matches!(
        publication.requests[0].kind,
        AudioRequestKind::SePlay { bank: 0, id: 1, .. }
    ));
    assert!(matches!(
        publication.requests[1].kind,
        AudioRequestKind::BgmStop { bank: 0, fade: 45 }
    ));
    Ok(publication)
}

#[test]
#[ignore = "requires original USA source; native title/Settings SAC, KEEP0 and physical lifecycle"]
fn retained_native_new_game_settings_waits_for_title_stop_and_preserves_one_owner() -> io::Result<()>
{
    use crate::bgm_bridge::{NativeBgm, RetainedTitleSound};
    use lycoris_engine::{bgm_control::BgmPhase, bgm_service::BgmBarrierKind, world::EventAssets};
    const CADENCE: Duration = Duration::from_nanos(16_666_667);
    let path = std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(std::path::PathBuf::from)
        .ok_or_else(|| io::Error::other("set LYCORIS_USA_ISO to the original USA source"))?;
    for immediate_back in [false, true] {
        let (mut assets, build, revision) = lycoris_session_assets::SourceAssets::open(&path)?;
        assert_eq!(build, lycoris_core::GameBuild::Usa);
        let cue = retained_settings_title_cue(&mut assets, build, revision)?;
        let port = assets
            .bgm_service_port()?
            .ok_or_else(|| io::Error::other("original native sound owner absent"))?;
        let prepared_title = assets.prepare_bgm_source(0x17)?.unwrap();
        let cold = port.freeze(BgmBarrierKind::Checkpoint)?;
        assert!(
            cold.control.sound.is_some(),
            "native KEEP0 must be resident"
        );
        port.restore(cold.clone(), 1)?;
        port.resume(cold.cut)?;
        drop(assets);
        // No legacy SAC or KEEPSE: a dispatch downgrade cannot sound through
        // a fallback decoder and the service must reject it.
        let (mut lane, pcm) = captured_lane(AudioAssets::default())?;
        let owner = RetainedTitleSound::new(
            NativeBgm::attach(Arc::clone(&port), lane.sender(), lane.seeker())?,
            0,
        )?;
        owner.set_driver_activity(false, false)?;
        lane.retain_title_sound(Some(owner.clone()));
        owner.publish(
            &music_publication(0, 0x17),
            None,
            vec![prepared_title],
            None,
        )?;
        for tick in 1..=60 {
            owner.publish(
                &menu_audio_publication(tick, false, false, Vec::new()),
                None,
                Vec::new(),
                None,
            )?;
            std::thread::sleep(CADENCE);
        }
        let sounding_title = retained_settings_cut(port.as_ref())?;
        assert_eq!(sounding_title.control.phase, BgmPhase::Idle);
        assert_eq!(sounding_title.control.current_music(), Some(0x17));
        let title = sounding_title
            .work
            .current
            .as_ref()
            .expect("active original title SAC");
        assert_eq!(title.descriptor.music, 0x17);
        assert!(title.checkpoint.next_frame > 0);
        owner.publish(&cue, None, Vec::new(), None)?;
        // The real title uses a 20-frame visual fade after its Stop0/45.
        // Enter Settings with that native transition still pending.
        for tick in 0..20 {
            owner.publish(
                &menu_audio_publication(tick, false, false, Vec::new()),
                None,
                Vec::new(),
                None,
            )?;
            std::thread::sleep(CADENCE);
        }
        let entry = retained_settings_cut(port.as_ref())?;
        assert_ne!(entry.control.phase, BgmPhase::Idle);
        assert_eq!(entry.control.pending.unwrap().music, 0);
        let mut settings = SettingsAudio::from_title_audio(lane, &path)?;
        assert!(Arc::ptr_eq(
            &settings.lane.retained_title_sound().unwrap().port()?,
            &port
        ));
        assert_eq!(
            port.cut()?.ee_tick,
            entry.cut.ee_tick,
            "immutable preparation ran sound"
        );
        assert_eq!(port.status()?.session_generation, 1);
        assert!(settings.sounds.is_empty(), "title confirm was queued twice");
        owner.set_driver_activity(true, false)?;
        let entry_requests = settings.lane.status().publication.requests_published;
        if immediate_back {
            settings.queue(MenuSound::Cancel);
            settings.close();
            settings.tick()?;
            assert!(settings.prepared_title_music.is_some());
            assert_eq!(
                settings.lane.status().publication.requests_published,
                entry_requests + 1,
                "Back must publish only its Cancel SE to the physical request lane"
            );
            let after_back = port.committed_control()?.unwrap();
            assert_eq!(after_back.pending, entry.control.pending);
            assert_eq!(
                after_back.pending_origin, entry.control.pending_origin,
                "Back during Loading replaced the title stop"
            );
        } else {
            settings.tick()?;
            assert!(settings.opening_pending);
            assert!(settings.prepared_title_music.is_some());
            assert_eq!(
                settings.lane.status().publication.requests_published,
                entry_requests,
                "Settings replaced the title stop before RadiSound+68 became Idle"
            );
            let waiting = port.committed_control()?.unwrap();
            assert_eq!(waiting.pending, entry.control.pending);
            assert_eq!(waiting.pending_origin, entry.control.pending_origin);
            let deadline = Instant::now() + Duration::from_secs(5);
            while settings.opening_pending {
                assert!(
                    Instant::now() < deadline,
                    "native title stop did not release Settings"
                );
                let before = port.committed_control()?.unwrap();
                let ee_tick = port.cut()?.ee_tick;
                settings.tick()?;
                assert_eq!(port.cut()?.ee_tick, ee_tick + 1);
                if !settings.opening_pending {
                    assert_eq!(before.phase, BgmPhase::Idle);
                }
                std::thread::sleep(CADENCE);
            }
            assert!(settings.prepared_title_music.is_none());
            assert_eq!(
                settings.lane.status().publication.requests_published,
                entry_requests,
                "native BGM records must not be replayed by the physical request lane"
            );
            let opening = port.committed_control()?.unwrap();
            let selected = opening
                .pending
                .expect("Settings Set/Play was not committed");
            assert_eq!(selected.bank, 0);
            assert_eq!(selected.music, INITIAL_SETTINGS_BGM);
            assert_eq!(selected.volume, INITIAL_SETTINGS_VOLUME);
            assert_eq!(
                (selected.field_08, selected.field_0c, selected.flags),
                (0, 0, 0)
            );
            assert_eq!(opening.pending_origin.tick, port.cut()?.ee_tick);
            assert_eq!(
                opening.pending_origin.order, 1,
                "Play must follow Set in the same Run"
            );
            for _ in 0..60 {
                settings.tick()?;
                std::thread::sleep(CADENCE);
            }
            let playing = retained_settings_cut(port.as_ref())?;
            assert_eq!(playing.control.current_music(), Some(INITIAL_SETTINGS_BGM));
            let music = playing
                .work
                .current
                .as_ref()
                .expect("active original Settings SAC");
            assert_eq!(music.descriptor.music, INITIAL_SETTINGS_BGM);
            assert!(music.checkpoint.next_frame > 0);
            assert_eq!(
                playing.control.bank(0).unwrap().volume,
                INITIAL_SETTINGS_VOLUME
            );
            let seek = settings.lane.seeker().unwrap();
            settings.set_paused(true)?;
            seek.host_holds()?; // Physical command boundary acknowledgment.
            assert!(seek.bgm_delivery_paused());
            let paused = port.cut()?;
            assert!(port.status()?.frozen);
            std::thread::sleep(Duration::from_millis(40));
            assert_eq!(
                port.cut()?,
                paused,
                "Settings Pause admitted native credits"
            );
            settings.set_paused(false)?;
            seek.host_holds()?;
            assert!(!seek.bgm_delivery_paused());
            let progress = settings.lane.test_host_audio_progress().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while settings
                .lane
                .test_host_audio_progress()
                .unwrap()
                .music_energy
                <= progress.music_energy
            {
                assert!(
                    Instant::now() < deadline,
                    "Settings resume left native music silent"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(
                port.cut()?.ee_tick,
                paused.ee_tick,
                "host resume injected a Settings Run"
            );
            assert!(port.cut()?.accepted_credit > paused.accepted_credit);
            settings.queue(MenuSound::Confirm);
            settings.tick()?;
            settings.queue(MenuSound::Cancel);
            settings.close();
            let requests_before_close = settings.lane.status().publication.requests_published;
            settings.tick()?;
            assert_eq!(
                settings.lane.status().publication.requests_published,
                requests_before_close + 1,
                "owned exit publishes one Cancel SE; native Stop stays on its source"
            );
            let closing = port.committed_control()?.unwrap();
            let stop = closing
                .pending
                .expect("owned Settings stop was not committed");
            assert_eq!((stop.bank, stop.music, stop.field_08), (0, 0, 45));
            assert_eq!(closing.pending_origin.tick, port.cut()?.ee_tick);
            assert_eq!(
                closing.pending_origin.order, 1,
                "Stop must follow Cancel in the same Run"
            );
            assert_eq!(closing.phase, BgmPhase::WaitRampAndStop);
            assert_eq!(f32::from_bits(closing.ramp.duration), 45.0);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while !settings.is_drained() {
            assert!(
                Instant::now() < deadline,
                "native Settings did not finish effects and drain"
            );
            settings.tick()?;
            std::thread::sleep(CADENCE);
        }
        settings.finish();
        assert!(
            owner.port().is_err(),
            "close did not join the retained native owner"
        );
        let stopped = port.cut()?;
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(
            port.cut()?,
            stopped,
            "closed Settings still admitted native credits"
        );
        let status = port.status()?;
        assert!(status.failure.is_none(), "{:?}", status.failure);
        assert!(status.delivery_overrun.is_none());
        assert_eq!(status.session_generation, 1);
        let finished_control = port.committed_control()?.unwrap();
        assert_eq!(
            finished_control.phase,
            BgmPhase::Idle,
            "Exit2 joined before native stop completion"
        );
        assert_eq!(finished_control.current_music(), None);
        let report = settings.lane.test_service_report().unwrap();
        assert_eq!(
            report.state,
            lycoris_audio::playback_service::ServiceState::Stopped
        );
        assert_eq!(report.final_generation, 1);
        assert_eq!(report.diagnostics.seeks, 0);
        assert_eq!(settings.lane.status().publication.out_of_order, 0);
        let consumer = report
            .final_bgm_consumer
            .as_ref()
            .expect("native BGM consumer lost");
        assert!(consumer.overrun.is_none());
        assert!(consumer.consumed_source_frames > 0);
        assert!(
            pcm.lock()
                .unwrap()
                .iter()
                .flatten()
                .any(|sample| *sample != 0)
        );
        eprintln!(
            "retained native Settings: immediate_back={immediate_back} source_generation={} entry_phase={:?} menu_ticks={} final_ee={} final_credit={} source_frames={} pcm_frames={}",
            status.session_generation,
            entry.control.phase,
            settings.tick,
            stopped.ee_tick,
            stopped.accepted_credit,
            consumer.consumed_source_frames,
            pcm.lock().unwrap().len()
        );
        // A stale retained handle is a source error, never a successful
        // physical-only pause. Exercise propagation after the real join.
        settings.lane.retain_title_sound(Some(owner.clone()));
        assert!(settings.set_paused(true).is_err());
        settings.finish();
    }
    Ok(())
}
