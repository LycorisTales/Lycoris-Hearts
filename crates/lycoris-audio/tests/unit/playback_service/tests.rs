use super::*;

fn voice_test_shared() -> Shared {
    Shared {
        host: Arc::new(HostAudioState::default()),
        haptic_owner: 0,
        cell: Arc::new(ClockCell::default()),
        counters: Arc::new(Counters::default()),
        unsupported: Arc::new(Mutex::new(None)),
        bgm_overrun: Arc::new(Mutex::new(None)),
        failure: Arc::new(Mutex::new(None)),
    }
}

#[test]
fn a_publication_keeps_se_voice_order_and_pause_and_carries_no_music_record() -> io::Result<()> {
    use lycoris_engine::world::audio::{AudioRequestRecord, SeParams};
    let native = crate::bgm_output::tests::batch(9, 1, 3, Vec::new());
    let kinds = vec![
        EngineAudioRequestKind::BgmSet {
            bank: 0,
            music: 25,
            volume: 100,
            field_08: 12,
            field_0c: 34,
            flags: 3,
        },
        EngineAudioRequestKind::BgmPlay { bank: 0 },
        EngineAudioRequestKind::Voice {
            base_word: 10101,
            page_voice: 1,
            alias: 10101001,
            key: 0x2123_4567,
            params: SeParams {
                p5: -7,
                p6: 106,
                p7: 21,
                p8: -37,
            },
            spatial: None,
        },
        EngineAudioRequestKind::BgmVolume {
            bank: 0,
            volume: 40,
            time: 6,
        },
        EngineAudioRequestKind::SeStack {
            pushed: true,
            fade: 12,
        },
        EngineAudioRequestKind::BgmPause { bank: 0, fade: 45 },
        EngineAudioRequestKind::BgmStop { bank: -1, fade: 6 },
        EngineAudioRequestKind::SeStop {
            key: 0x2000_0000,
            mask: 0x7000_0000,
            fade: 6,
        },
    ];
    let mut publication = EngineAudioPublication {
        tick: 3,
        generation: 77,
        sync: 2.5,
        pause: InGameAudioPause {
            scene_held: true,
            master_volume: 0x17ff,
        },
        requests: kinds
            .iter()
            .copied()
            .enumerate()
            .map(|(order, kind)| AudioRequestRecord {
                tick: 3,
                generation: 77,
                order,
                kind,
            })
            .collect(),
        bgm_dispatch: BgmDispatch::NativeCommitted(native.clone()),
        ..Default::default()
    };
    let converted = session_batch(&publication);
    assert_eq!(converted.bgm_dispatch, publication.bgm_dispatch);
    assert_eq!(
        (converted.tick, converted.generation, converted.sync_count),
        (3, 77, 2.5)
    );
    assert_eq!(converted.pause, publication.pause);
    assert_eq!(converted.requests.len(), 3);
    for (request, order) in converted.requests.iter().zip([2, 4, 7]) {
        assert_eq!((request.tick, request.order), (3, order));
        assert_eq!(Some(request.kind.clone()), session_request(&kinds[order]));
    }
    // Without the sound service the same records arrive, and no music ones.
    publication.bgm_dispatch = BgmDispatch::LegacyRequests;
    assert_eq!(session_batch(&publication).requests, converted.requests);
    Ok(())
}

#[test]
fn fixed_bgm_lane_preserves_independent_epoch_and_never_moves_the_ee_watermark() -> io::Result<()> {
    let (sender, mut source, link) = session_publication_channel(77);
    let sender = sender.with_tick_origin(20);
    let original = crate::bgm_output::tests::batch(
        9,
        1,
        3,
        vec![crate::bgm_output::tests::span(9, 1, 3, 1, 800)],
    );
    let before = link.stats();
    let complete = sender.publish_bgm_service(&original)?;
    assert_eq!(link.stats(), before);
    assert_eq!(link.last_submitted_tick(), None);
    assert!(source.next_tick().is_none());
    let delivery = source.next_bgm_service().expect("fixed delivery retained");
    assert_eq!(
        delivery.batch.session_generation, 9,
        "BGM epoch must not become SE generation 77"
    );
    assert_eq!(
        (
            delivery.batch.ee_tick,
            delivery.batch.output[0].ee_tick,
            delivery.batch.effects[0].boundary.ee_tick
        ),
        (23, 23, 23)
    );
    assert_eq!(
        delivery.batch.control, original.control,
        "logical controller coordinate is unchanged"
    );
    assert!(delivery.batch.output[0].pcm == original.output[0].pcm);
    assert_eq!(delivery.batch.output[0].token, original.output[0].token);
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut attachment = None;
    let clock = timeline.clock();
    let receipt = apply_committed_bgm(
        &mut timeline,
        &delivery.batch,
        &mut attachment,
        &voice_test_shared(),
        &mut Vec::new(),
    )?;
    delivery.complete.send(Ok(receipt)).unwrap();
    drop(delivery);
    assert_eq!(
        complete.recv().unwrap()?.disposition,
        BgmDeliveryDisposition::Accepted
    );
    assert_eq!(attachment, Some(9));
    assert_eq!(timeline.clock(), clock);
    assert_eq!(link.stats(), before);
    assert_eq!(
        sender.translate_bgm_consumer_cut(BgmConsumerCut {
            ee_tick: 3,
            service_serial: 1,
            span_serial: 1
        })?,
        BgmConsumerCut {
            ee_tick: 23,
            service_serial: 1,
            span_serial: 1
        }
    );
    assert!(translate_bgm_batch_for_delivery(&original, u64::MAX, 9).is_err());
    Ok(())
}

#[test]
fn a_keyed_dialogue_stop_reaches_the_voice_schedule_and_other_classes_do_not() {
    let request = |key, mask| TickAudioRequest {
        tick: 101,
        order: 0,
        kind: AudioRequestKind::Se(AudioRequest::StopSe { key, mask, fade: 6 }),
    };
    assert!(reaches_voice(&request(0x2123_4567, 0x7fff_ffff)));
    assert!(!reaches_voice(&request(0x3000_0000, 0x7000_0000)));
    assert!(reaches_voice(&request(0, 0)));
    assert!(!reaches_voice(&TickAudioRequest {
        tick: 101,
        order: 0,
        kind: AudioRequestKind::Se(AudioRequest::Stack {
            pushed: true,
            fade: 6,
        }),
    }));
}

#[test]
fn late_batch_controls_cannot_rewind_pause() -> io::Result<()> {
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut last = None;
    for (tick, held) in [
        (0, false),
        (4, true),
        (3, false),
        (5, true),
        (8, false),
        (8, true),
    ] {
        let mut batch = TickAudioRequests::empty(tick, 1);
        batch.pause = InGameAudioPause {
            scene_held: held,
            master_volume: if held { 0x17ff } else { 0x3fff },
        };
        submit_batch_state(&mut timeline, &mut last, &batch);
    }
    assert_eq!(last, Some(8));
    let mut out = vec![0; 1_600];
    for tick in 0..9 {
        timeline.render_tick(&mut out)?;
        assert_eq!(timeline.in_game_pause().scene_held, (4..8).contains(&tick));
    }
    Ok(())
}

#[test]
fn folded_host_output_keeps_the_logical_clock_exact() {
    let host = HostAudioState::default();
    let music = crate::timeline::SourceLevels::default();
    for start in [8_000, 16_000, 24_000] {
        host.record(start, 800, music);
    }
    let readings = [17_000, 20_000, 24_400, 30_000];
    let before = readings.map(|sample| host.logical_sample(sample));
    assert_eq!(before, [15_400, 18_400, 22_400, 27_600]);
    host.fold_output_before(17_000);
    assert_eq!(host.output.lock().unwrap().spans, [(24_000, 800)]);
    assert_eq!(readings.map(|sample| host.logical_sample(sample)), before);
    host.clear_output();
    assert_eq!(host.logical_sample(30_000), 30_000);
}

#[test]
fn samples_map_onto_the_tick_that_holds_them() {
    let config = ServiceConfig::default();
    assert_eq!(sample_to_tick(&config, 0), 0);
    assert_eq!(sample_to_tick(&config, 799), 0);
    assert_eq!(sample_to_tick(&config, 800), 1);
    assert_eq!(sample_to_tick(&config, 240_000), 300);
    // 60000/1001 fields: 1000 ticks are exactly 800,800 frames.
    let ntsc = ServiceConfig {
        tick_rate_numerator: 60_000,
        tick_rate_denominator: 1_001,
        ..ServiceConfig::default()
    };
    assert_eq!(sample_to_tick(&ntsc, 800_800), 1_000);
}
