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
fn native_dispatch_keeps_full_se_voice_order_and_pause_without_legacy_bgm_demand() -> io::Result<()>
{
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
    let (delivery, _inbox) = asset_channel();
    let (demand_sender, demands) = mpsc::channel();
    let demand = AssetDemandSender::new(demand_sender, delivery);
    demand.declare(&publication);
    let observed: Vec<_> = demands.try_iter().collect();
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].key, AssetKey::Voice(10101001));
    publication.bgm_dispatch = BgmDispatch::LegacyRequests;
    assert_eq!(session_batch(&publication).requests.len(), kinds.len());
    demand.declare(&publication);
    assert!(
        demands
            .try_iter()
            .any(|demand| demand.key == AssetKey::Bgm(25)),
        "legacy title/source-less publications retain their existing music preparation"
    );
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
fn keyed_dialogue_stop_domain_covers_all_identity_bits_and_keeps_other_classes_independent() {
    let request = |key, mask| TickAudioRequest {
        tick: 101,
        order: 0,
        kind: AudioRequestKind::Se(AudioRequest::StopSe { key, mask, fade: 6 }),
    };
    assert_eq!(
        request_domain(&request(0x2123_4567, 0x7fff_ffff)),
        HoldDomain::SeAndVoice
    );
    assert!(request_domain(&request(0x2123_4567, 0x7fff_ffff)).overlaps(HoldDomain::Voice));
    assert_eq!(
        request_domain(&request(0x3000_0000, 0x7000_0000)),
        HoldDomain::Se
    );
    assert!(!HoldDomain::Se.overlaps(HoldDomain::Voice));
    assert_eq!(request_domain(&request(0, 0)), HoldDomain::SeAndVoice);
}

/// The former 4,096-receipt bound refused the next delivery and stopped the
/// service. A full history now admits it on either lane, and folding at a
/// tick keeps only the receipt that tick selects.
#[test]
fn a_full_completion_history_still_admits_both_lanes_and_folds() -> io::Result<()> {
    for secondary in [false, true] {
        let (delivery, inbox) = asset_channel();
        let key = if secondary {
            AssetKey::VoiceSecondary(1001)
        } else {
            AssetKey::Voice(1001)
        };
        let mut history = VoiceCompletionHistory::default();
        for _ in 0..VOICE_COMPLETION_BUDGET {
            history.record(0, key, VoiceCompletion::Pending);
        }
        let mut lazy = LazyAssets {
            inbox: Some(inbox),
            slots: &[],
            pending: HashSet::from([key]),
            banks: BankHistory::default(),
            voices: history,
        };
        let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
        if secondary {
            timeline.arm_secondary_voice_lane(0);
        } else {
            timeline.voice_library_mut().insert(1001, vec![1, 2, 3]);
        }
        let container = crate::voice_schedule::tests::looping_container([0x77, 0x25, 0xb3]);
        let expected = VoiceLibrary::prepare(container.clone()).1;
        delivery.send(if secondary {
            AssetEvent::VoiceSecondary {
                alias: 1001,
                containers: [Some(container), None, None],
            }
        } else {
            AssetEvent::Voice {
                alias: 1001,
                container,
            }
        })?;
        let mut banks = SeBankSet::new();
        let mut notes = Vec::new();
        drain_assets(
            &mut lazy,
            &mut timeline,
            &mut banks,
            &voice_test_shared(),
            &mut notes,
            1,
        )?;
        lazy.voices.apply_at(0, &mut timeline, &mut lazy.pending);
        let identity = |timeline: &mut AudioTimeline<'_>| {
            if secondary {
                timeline.arm_secondary_voice_lane(0).identity(1001)
            } else {
                timeline.voice_library_mut().identity(1001)
            }
        };
        assert_eq!(identity(&mut timeline), Some(expected));
        assert!(lazy.pending.is_empty());
        assert_eq!(lazy.voices.receipts.len(), VOICE_COMPLETION_BUDGET + 1);
        assert!(lazy.voices.over_budget());
        // Every Pending arrived before the delivery the floor selects.
        assert_eq!(lazy.voices.trim_before(0), VOICE_COMPLETION_BUDGET);
        assert_eq!(lazy.voices.receipts.len(), 1);
        assert!(!lazy.voices.over_budget());
        assert!(lazy.voices.bytes > 0);
        lazy.voices.restore_at(0, &mut timeline, &mut lazy.pending);
        assert_eq!(identity(&mut timeline), Some(expected));
        assert!(lazy.pending.is_empty());
    }
    Ok(())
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
    let banks = SeBankSet::new();
    let mut out = vec![0; 1_600];
    for tick in 0..9 {
        timeline.render_tick(&banks, &mut out)?;
        assert_eq!(timeline.in_game_pause().scene_held, (4..8).contains(&tick));
    }
    Ok(())
}

fn residency_bank(slot: i32, label: &str) -> io::Result<SeBank> {
    let mut bytes = vec![0u8; 0x40];
    bytes[..4].copy_from_slice(b"SEQW");
    bytes[4..8].copy_from_slice(&0x20u32.to_le_bytes());
    bytes[0x20..0x24].copy_from_slice(b"WAV ");
    bytes[0x28..0x2c].copy_from_slice(&0x20u32.to_le_bytes());
    SeBank::load(slot, label, bytes)
}

#[test]
fn bank_activation_follows_ticks_across_repeated_map_visits() -> io::Result<()> {
    let mut banks = SeBankSet::new();
    banks.insert(residency_bank(9, "event")?);
    let mut history = BankHistory::default();
    for (generation, revision, tick, label) in [
        (1, 0, 1, "map:A"),
        (1, 1, 5, "map:B"),
        (1, 2, 10, "map:A"),
        // A generation the service has left behind never activates.
        (0, 3, 2, "map:C"),
    ] {
        history.changes.push(BankChange {
            stamp: BankStamp {
                generation,
                slot: 8,
                revision,
                tick,
            },
            ready: Some(Some(residency_bank(8, label)?)),
        });
    }
    for (tick, label, left) in [
        (0, None, 3),
        (1, Some("map:A"), 2),
        (4, Some("map:A"), 2),
        (5, Some("map:B"), 1),
        (9, Some("map:B"), 1),
        (10, Some("map:A"), 0),
    ] {
        history.apply(1, tick, &mut banks, None)?;
        assert_eq!(banks.slot(8).map(SeBank::label), label);
        assert_eq!(history.changes.len(), left, "applied changes are dropped");
    }
    assert_eq!(banks.index_of_slot(9), Some(0));
    Ok(())
}

// --- dialogue receipts -------------------------------------------------------

const FLOOR_KEYS: [AssetKey; 6] = [
    AssetKey::Voice(1),
    AssetKey::VoiceSecondary(1),
    AssetKey::Voice(2),
    AssetKey::Voice(3),
    AssetKey::Voice(4),
    AssetKey::Voice(5),
];

/// Receipts in arrival order. The second group arrives after a snapshot
/// restore at tick 20, so it carries smaller ticks than the old future before
/// it.
fn forked_voice_history() -> VoiceCompletionHistory {
    let body = |wave| {
        VoiceCompletion::Ready(VoiceLibrary::prepare(
            crate::voice_schedule::tests::looping_container(wave),
        ))
    };
    let lanes = |wave| {
        VoiceCompletion::ReadyLanes([
            Some(VoiceLibrary::prepare(
                crate::voice_schedule::tests::looping_container(wave),
            )),
            None,
            None,
        ])
    };
    let mut history = VoiceCompletionHistory::default();
    for (tick, key, completion) in [
        (10, AssetKey::Voice(1), VoiceCompletion::Pending),
        (10, AssetKey::VoiceSecondary(1), VoiceCompletion::Pending),
        (12, AssetKey::Voice(1), body([1, 2, 3])),
        (15, AssetKey::VoiceSecondary(1), lanes([4, 5, 6])),
        (30, AssetKey::Voice(2), VoiceCompletion::Pending),
        (40, AssetKey::Voice(2), VoiceCompletion::Unavailable),
        (50, AssetKey::Voice(3), VoiceCompletion::Pending),
        (70, AssetKey::Voice(3), body([7, 8, 9])),
        (80, AssetKey::Voice(4), VoiceCompletion::Pending),
        (22, AssetKey::Voice(2), VoiceCompletion::Pending),
        (26, AssetKey::Voice(2), body([1, 1, 1])),
        (24, AssetKey::Voice(5), VoiceCompletion::Pending),
        (90, AssetKey::Voice(5), body([2, 2, 2])),
        (85, AssetKey::Voice(4), body([3, 3, 3])),
    ] {
        history.record(tick, key, completion);
    }
    history
}

fn voice_residency(
    timeline: &mut AudioTimeline<'_>,
    pending: &HashSet<AssetKey>,
) -> Vec<(AssetKey, Option<[u8; 32]>, bool)> {
    FLOOR_KEYS
        .iter()
        .map(|key| {
            let identity = match *key {
                AssetKey::Voice(alias) => timeline.voice_library_mut().identity(alias),
                AssetKey::VoiceSecondary(alias) => {
                    timeline.arm_secondary_voice_lane(0).identity(alias)
                }
                _ => unreachable!(),
            };
            (*key, identity, pending.contains(key))
        })
        .collect()
}

#[test]
fn incremental_voice_application_matches_a_full_pass() -> io::Result<()> {
    let mut incremental = forked_voice_history();
    let mut full = forked_voice_history();
    let mut stepped = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut restored = AudioTimeline::engine_default().map_err(clock_error)?;
    let (mut stepped_pending, mut restored_pending) = (HashSet::new(), HashSet::new());
    let late = VoiceLibrary::prepare(crate::voice_schedule::tests::looping_container([9, 9, 9]));
    for (step, tick) in [
        0, 5, 10, 11, 12, 15, 26, 30, 31, 45, 70, 50, 85, 90, 120, 20, 21, 121, 60,
    ]
    .into_iter()
    .enumerate()
    {
        if step == 9 {
            // New observations between passes, one with an earlier tick.
            for history in [&mut incremental, &mut full] {
                history.record(45, AssetKey::Voice(3), VoiceCompletion::Unavailable);
                history.record(44, AssetKey::Voice(5), VoiceCompletion::Ready(late.clone()));
            }
        }
        if step == 14 {
            assert!(incremental.trim_before(90) > 0);
            full.trim_before(90);
        }
        incremental.apply_at(tick, &mut stepped, &mut stepped_pending);
        full.restore_at(tick, &mut restored, &mut restored_pending);
        assert_eq!(
            voice_residency(&mut stepped, &stepped_pending),
            voice_residency(&mut restored, &restored_pending),
            "step {step}, tick {tick}"
        );
    }
    Ok(())
}

/// A long lazy session: a fresh dialogue alias every Run, a map bank change
/// every fourth Run and one request per Run. The former bounds (4,096
/// receipts, 512 bank changes) stopped the service near Run 2,048. Now applied
/// bank changes are dropped, dialogue receipts fold at the current tick, and
/// the service renders to the end.
#[test]
fn a_long_lazy_session_keeps_its_live_histories_bounded() -> io::Result<()> {
    struct LongSession {
        delivery: AssetDelivery,
        next: u64,
        end: u64,
        revision: u64,
        alias: u32,
    }
    impl AudioRequestSource for LongSession {
        fn next_tick(&mut self) -> Option<TickAudioRequests> {
            if self.next >= self.end {
                return None;
            }
            let tick = self.next;
            self.next += 1;
            self.alias += 1;
            let _ = self.delivery.pending(AssetKey::Voice(self.alias));
            let _ = self.delivery.send(AssetEvent::Voice {
                alias: self.alias,
                container: crate::voice_schedule::tests::looping_container([0x77, 0x25, 0xb3]),
            });
            if tick.is_multiple_of(4) {
                let stamp = BankStamp {
                    tick,
                    generation: 1,
                    revision: self.revision,
                    slot: 8,
                };
                self.revision += 1;
                let label = if tick.is_multiple_of(8) {
                    "map:A"
                } else {
                    "map:B"
                };
                let _ = self.delivery.send(AssetEvent::BankPending(stamp));
                let _ = self.delivery.send(AssetEvent::BankReady {
                    stamp,
                    bank: residency_bank(8, label).ok(),
                    reason: None,
                });
            }
            let mut batch = TickAudioRequests::empty(tick, 1);
            batch.requests.push(TickAudioRequest {
                tick,
                order: 0,
                kind: AudioRequestKind::Se(AudioRequest::StopSe {
                    key: 0x1000_0000,
                    mask: 0x7000_0000,
                    fade: 0,
                }),
            });
            Some(batch)
        }
        fn finished(&self) -> bool {
            self.next >= self.end
        }
    }

    let (delivery, inbox) = asset_channel();
    let source = LongSession {
        delivery,
        next: 0,
        end: 3_000,
        revision: 0,
        alias: 0,
    };
    let config = ServiceConfig {
        poll_interval: Duration::from_micros(200),
        ..ServiceConfig::default()
    };
    let sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?.with_consume_speed(40);
    let service = AudioPlaybackService::start_with_inbox(
        config,
        AudioAssets::default(),
        Some(inbox),
        source,
        sink,
    )?;
    let report = service.join()?;
    assert_eq!(report.final_positions.tick, 3_000);
    assert_eq!(report.diagnostics.assets_refused, 0);
    // 6,000 receipts were observed; the folded history keeps far fewer.
    assert!(
        report.voice_completion_receipts.len() < 6_000,
        "{} receipts",
        report.voice_completion_receipts.len()
    );
    Ok(())
}

/// The first ordinary publication after a snapshot restore carries the
/// restored logical state; the legacy path re-declares the SE banks loaded
/// before the save point and restarts the playing BGM, once.
#[test]
fn the_first_publication_after_a_snapshot_restore_redeclares_banks_and_music() -> io::Result<()> {
    let (delivery, _inbox) = asset_channel();
    let (demand_sender, demands) = mpsc::channel();
    let (sender, mut source, link) = session_publication_channel(1);
    let sender = sender.with_demand(AssetDemandSender::new(demand_sender, delivery));
    assert!(link.begin_snapshot_generation(2, 500));
    assert_eq!(link.last_submitted_tick(), Some(500));
    assert_eq!(link.published_bgm_state()?, None);
    let mut publication = EngineAudioPublication {
        tick: 501,
        generation: 1,
        sync: 1.0,
        ..Default::default()
    };
    publication.state.event_bank_alias = Some(4_321);
    publication.state.battle_bank_aliases[6] = Some(77);
    publication.state.bgm_playing_bank = Some(1);
    publication.state.bgm[1].staged_music = Some(25);
    publication.state.bgm[1].staged_volume = 90;
    publication.state.bgm[1].committed = true;
    sender.publish_with_map(&publication, Some(3))?;

    let batch = source
        .next_tick()
        .ok_or_else(|| io::Error::other("restored batch absent"))?;
    assert_eq!((batch.tick, batch.generation), (501, 2));
    let kinds: Vec<_> = batch.requests.iter().map(|request| &request.kind).collect();
    assert_eq!(
        kinds,
        [
            &AudioRequestKind::Bgm(BgmRequest::Set(crate::bgm_schedule::BgmInfo {
                bank: 1,
                music: 25,
                volume: 90,
                field_08: 0,
                field_0c: 0,
                flags: 0,
            })),
            &AudioRequestKind::Bgm(BgmRequest::Play { bank: 1 }),
        ]
    );
    let observed: Vec<AssetDemand> = demands.try_iter().collect();
    let banks: Vec<(i32, u64, BankSource)> = observed
        .iter()
        .filter_map(|demand| demand.bank)
        .map(|load| (load.stamp.slot, load.stamp.generation, load.source))
        .collect();
    for expected in [
        (0, 2, BankSource::Keep),
        (8, 2, BankSource::Map(3)),
        (7, 2, BankSource::Battle { kind: 4, alias: 77 }),
        (9, 2, BankSource::Event(4_321)),
    ] {
        assert!(banks.contains(&expected), "{expected:?} in {banks:?}");
    }
    assert!(
        observed
            .iter()
            .any(|demand| demand.key == AssetKey::Bgm(25))
    );
    let state = link
        .published_bgm_state()?
        .ok_or_else(|| io::Error::other("restarted music unobserved"))?;
    assert_eq!(
        (state.generation, state.bank, state.music),
        (2, 1, Some(25))
    );

    publication.tick = 502;
    sender.publish_with_map(&publication, Some(3))?;
    let batch = source
        .next_tick()
        .ok_or_else(|| io::Error::other("second batch absent"))?;
    assert!(batch.requests.is_empty(), "the restart happens once");
    assert!(
        demands.try_iter().all(|demand| demand.bank.is_none()),
        "residency is declared once per generation"
    );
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
