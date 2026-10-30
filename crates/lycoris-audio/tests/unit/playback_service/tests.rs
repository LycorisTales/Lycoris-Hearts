use super::*;

fn voice_test_shared() -> Shared {
    Shared {
        host: Arc::new(HostAudioState::default()),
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
    assert!(!converted.bgm_precommitted);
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
    assert_eq!(delivery.batch.output[0].sha256, original.output[0].sha256);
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
/// service. A full history now admits it on either lane, and folding at the
/// floor keeps only the receipt the floor selects.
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
            banks: BankHistory::new(SeBankSet::new()),
            voices: history,
        };
        let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
        if !secondary {
            timeline.voice_library_mut().insert(1001, vec![1, 2, 3]);
        }
        let container = crate::voice_schedule::tests::looping_container([0x77, 0x25, 0xb3]);
        let expected = VoiceLibrary::prepare(container.clone()).1;
        delivery.send(if secondary {
            AssetEvent::VoiceSecondary {
                alias: 1001,
                container,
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
                timeline.arm_secondary_voice_lane().identity(1001)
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
fn partial_dual_completion_after_forward_then_backward_seek_reserves_the_true_boundary()
-> io::Result<()> {
    let shared = voice_test_shared();
    let config = ServiceConfig::default();
    let mut banks = SeBankSet::new();
    let mut bank_history = BankHistory::new(banks.clone());
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    timeline.arm_secondary_voice_lane();
    let retained = vec![Retained {
        tick: 0,
        log_serial: 0,
        checkpoint: timeline.checkpoint(),
    }];
    let voice = VoiceRequest::new(1, 1).unwrap();
    let mut held = vec![
        HeldRequest {
            request: TickAudioRequest {
                tick: 100,
                order: 5,
                kind: AudioRequestKind::Voice(voice),
            },
            key: Some(AssetKey::Voice(voice.alias)),
            secondary_key: Some(AssetKey::VoiceSecondary(voice.alias)),
            domain: HoldDomain::Voice,
            admission_floor: 100,
            producer: VoiceProducerStamp {
                tick: 100,
                order: 5,
                generation: 1,
                serial: 0,
            },
        },
        HeldRequest {
            request: TickAudioRequest {
                tick: 101,
                order: 0,
                kind: AudioRequestKind::Se(AudioRequest::StopSe {
                    key: 0x2000_0000,
                    mask: 0x7000_0000,
                    fade: 6,
                }),
            },
            key: None,
            secondary_key: None,
            domain: HoldDomain::SeAndVoice,
            admission_floor: 101,
            producer: VoiceProducerStamp {
                tick: 101,
                order: 0,
                generation: 1,
                serial: 1,
            },
        },
    ];
    let mut history = VoiceCompletionHistory::default();
    let mut pending = HashSet::new();
    history.record(100, AssetKey::Voice(voice.alias), VoiceCompletion::Pending);
    history.record(
        100,
        AssetKey::VoiceSecondary(voice.alias),
        VoiceCompletion::Pending,
    );
    let mut scratch = vec![0; 1600];
    let mut sink = SimulatedSink::try_new(48_000, 48_000, 8192)?;
    let mut ticks = Vec::new();
    perform_seek(
        SeekContext {
            config: &config,
            banks: &mut banks,
            bank_history: &mut bank_history,
            voice_history: &mut history,
            voice_pending: &mut pending,
            shared: &shared,
            tick: 102,
            generation: 2,
            previous_generation: 1,
        },
        &mut timeline,
        &mut sink,
        &retained,
        &[],
        &mut scratch,
        &mut ticks,
    )?;
    let secondary = VoiceLibrary::prepare(crate::voice_schedule::tests::looping_container([
        0x31, 0x43, 0x65,
    ]));
    history.record(
        102,
        AssetKey::VoiceSecondary(voice.alias),
        VoiceCompletion::Ready(secondary.clone()),
    );
    history.apply_at(102, &mut timeline, &mut pending);
    assert_eq!(pending, HashSet::from([AssetKey::Voice(voice.alias)]));
    perform_seek(
        SeekContext {
            config: &config,
            banks: &mut banks,
            bank_history: &mut bank_history,
            voice_history: &mut history,
            voice_pending: &mut pending,
            shared: &shared,
            tick: 101,
            generation: 3,
            previous_generation: 2,
        },
        &mut timeline,
        &mut sink,
        &retained,
        &[],
        &mut scratch,
        &mut ticks,
    )?;
    assert!(
        timeline
            .arm_secondary_voice_lane()
            .container(voice.alias)
            .is_none()
    );
    assert!(pending.contains(&AssetKey::VoiceSecondary(voice.alias)));
    let primary = VoiceLibrary::prepare(crate::voice_schedule::tests::looping_container([
        0x77, 0x25, 0xb3,
    ]));
    history.record(
        101,
        AssetKey::Voice(voice.alias),
        VoiceCompletion::Ready(primary.clone()),
    );
    history.apply_at(101, &mut timeline, &mut pending);
    refresh_voice_hold_floors(&mut held, &history, 101);
    assert_eq!(
        held.iter()
            .map(|entry| entry.admission_floor)
            .collect::<Vec<_>>(),
        [102, 102]
    );
    assert_eq!(
        history.completion_floor(AssetKey::Voice(voice.alias), 101),
        0
    );
    assert_eq!(
        history.completion_floor(AssetKey::VoiceSecondary(voice.alias), 101),
        102
    );
    assert!(
        held.iter()
            .all(|entry| entry.request.tick.max(entry.admission_floor) > 101),
        "the worker can render101 instead of waiting forever for the actual secondary completion102"
    );
    let mut second = vec![0; 1600];
    timeline.render_tick_dual(&banks, &mut scratch, Some(&mut second))?;
    assert!(scratch.iter().chain(&second).all(|sample| *sample == 0));
    history.apply_at(102, &mut timeline, &mut pending);
    assert!(pending.is_empty());
    for mut entry in held {
        entry.request.tick = entry
            .request
            .tick
            .max(entry.admission_floor)
            .max(timeline.clock().tick());
        submit_request(&mut timeline, &shared, &entry.request, entry.producer);
    }
    timeline.render_tick_dual(&banks, &mut scratch, Some(&mut second))?;
    let inspection = timeline.voice_future_inspection();
    for (lane, identity) in [
        (&inspection.primary, primary.1),
        (inspection.secondary.as_ref().unwrap(), secondary.1),
    ] {
        assert_eq!(lane.sequences[0].1.volume, 106);
        assert_eq!(lane.sources[0].identity, identity);
    }
    assert!(scratch.iter().any(|sample| *sample != 0) && second.iter().any(|sample| *sample != 0));
    Ok(())
}

#[test]
fn late_batch_controls_cannot_rewind_pause_or_its_seek_journal() -> io::Result<()> {
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let shared = Shared {
        host: Arc::new(HostAudioState::default()),
        cell: Arc::new(ClockCell::default()),
        counters: Arc::new(Counters::default()),
        unsupported: Arc::new(Mutex::new(None)),
        bgm_overrun: Arc::new(Mutex::new(None)),
        failure: Arc::new(Mutex::new(None)),
    };
    let mut log = Vec::new();
    let mut serial = 0;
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
        submit_tick_state_and_log(
            &mut timeline,
            &shared,
            &mut log,
            &mut serial,
            100,
            &mut last,
            &batch,
        );
    }
    assert_eq!(
        log.iter()
            .map(|entry| entry.event.tick())
            .collect::<Vec<_>>(),
        [0, 4, 8]
    );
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
fn bank_activation_follows_ticks_and_seek_history_across_repeated_map_visits() -> io::Result<()> {
    let mut banks = SeBankSet::new();
    banks.insert(residency_bank(9, "event")?);
    let mut history = BankHistory::new(banks.clone());
    for (revision, tick, label) in [(0, 1, "map:A"), (1, 5, "map:B"), (2, 10, "map:A")] {
        history.changes.push(BankChange {
            stamp: BankStamp {
                generation: 1,
                slot: 8,
                revision,
                tick,
            },
            ready: Some(Some(residency_bank(8, label)?)),
        });
    }
    for (tick, label) in [
        (0, None),
        (1, Some("map:A")),
        (4, Some("map:A")),
        (5, Some("map:B")),
        (9, Some("map:B")),
        (10, Some("map:A")),
    ] {
        history.apply(1, tick, &mut banks, None)?;
        assert_eq!(banks.slot(8).map(SeBank::label), label);
    }
    history.restore_before(1, 5, &mut banks)?;
    assert_eq!(banks.slot(8).map(SeBank::label), Some("map:A"));
    history.apply(1, 5, &mut banks, None)?;
    assert_eq!(banks.slot(8).map(SeBank::label), Some("map:B"));
    history.fork(1, 2, 7);
    history.apply(2, 12, &mut banks, None)?;
    assert_eq!(
        banks.slot(8).map(SeBank::label),
        Some("map:B"),
        "discarded old future must not reactivate A"
    );
    assert_eq!(banks.index_of_slot(9), Some(0));
    Ok(())
}

// --- the replay floor -------------------------------------------------------

const FLOOR_KEYS: [AssetKey; 6] = [
    AssetKey::Voice(1),
    AssetKey::VoiceSecondary(1),
    AssetKey::Voice(2),
    AssetKey::Voice(3),
    AssetKey::Voice(4),
    AssetKey::Voice(5),
];

/// Receipts in arrival order. The second group arrives after a backward seek
/// to tick 20, so it carries smaller ticks than the old future before it.
fn forked_voice_history() -> VoiceCompletionHistory {
    let body = |wave| {
        VoiceCompletion::Ready(VoiceLibrary::prepare(
            crate::voice_schedule::tests::looping_container(wave),
        ))
    };
    let mut history = VoiceCompletionHistory::default();
    for (tick, key, completion) in [
        (10, AssetKey::Voice(1), VoiceCompletion::Pending),
        (10, AssetKey::VoiceSecondary(1), VoiceCompletion::Pending),
        (12, AssetKey::Voice(1), body([1, 2, 3])),
        (15, AssetKey::VoiceSecondary(1), body([4, 5, 6])),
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
                    timeline.arm_secondary_voice_lane().identity(alias)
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
/// every fourth Run and one logged request per Run. The former bounds (4,096
/// receipts, 512 bank changes) stopped the service near Run 2,048. Now the
/// replay histories fold at the floor, a seek on either side of it completes,
/// and the service renders to the end.
#[test]
fn a_long_lazy_session_folds_its_replay_history_and_seeks_on_both_sides_of_the_floor()
-> io::Result<()> {
    struct LongSession {
        delivery: AssetDelivery,
        phases: Receiver<(u64, u64, u64, bool)>,
        next: u64,
        end: u64,
        generation: u64,
        last: bool,
        revision: u64,
        alias: u32,
    }
    impl AudioRequestSource for LongSession {
        fn next_tick(&mut self) -> Option<TickAudioRequests> {
            if self.next >= self.end
                && let Ok((from, end, generation, last)) = self.phases.try_recv()
            {
                (self.next, self.end, self.generation, self.last) = (from, end, generation, last);
            }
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
                    generation: self.generation,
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
            let mut batch = TickAudioRequests::empty(tick, self.generation);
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
            self.last && self.next >= self.end
        }
    }
    fn wait(what: &str, mut done: impl FnMut() -> bool) -> io::Result<()> {
        let started = Instant::now();
        while !done() {
            if started.elapsed() > Duration::from_secs(60) {
                return Err(io::Error::new(io::ErrorKind::TimedOut, what.to_owned()));
            }
            thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    let (delivery, inbox) = asset_channel();
    let (phases, phase_source) = mpsc::channel();
    let source = LongSession {
        delivery,
        phases: phase_source,
        next: 0,
        end: 3_000,
        generation: 1,
        last: false,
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
    let reached = |service: &AudioPlaybackService, generation: u64, tick: u64| {
        let reading = service.clock().reading();
        reading.generation == generation && reading.tick + 12 >= tick
    };
    wait("the first 3,000 Runs", || {
        service.failure().is_some() || reached(&service, 1, 3_000)
    })?;
    assert_eq!(service.failure(), None);
    // 6,000 receipts and 750 bank changes were observed.
    let first = service.diagnostics();
    assert!(first.history_trims >= 1, "{first:?}");
    assert!(first.history_floor_tick >= 1_000, "{first:?}");
    assert!(
        first.bank_changes_retained < BANK_HISTORY_ENTRIES as u64,
        "{first:?}"
    );
    assert!(first.voice_receipts_retained < 6_000, "{first:?}");
    assert!(first.request_log_retained < 3_000, "{first:?}");

    // At or after the floor: the floor's pinned checkpoint serves it exactly.
    let exact = first.history_floor_tick + 10;
    service.seek(exact, 2)?;
    wait("the exact seek", || {
        service.clock().reading().generation == 2
    })?;
    phases
        .send((exact, exact + 400, 2, false))
        .map_err(io::Error::other)?;
    wait("the Runs after the exact seek", || {
        service.failure().is_some() || reached(&service, 2, exact + 400)
    })?;
    assert_eq!(service.diagnostics().seeks_before_history_floor, 0);

    // Before the floor: approximate from the initial state, never refused.
    service.seek(100, 3)?;
    wait("the approximate seek", || {
        service.clock().reading().generation == 3
    })?;
    phases.send((100, 500, 3, true)).map_err(io::Error::other)?;
    let report = service.join()?;
    let diagnostics = report.diagnostics;
    assert_eq!(report.final_positions.tick, 500);
    assert_eq!(diagnostics.seeks, 2);
    assert_eq!(diagnostics.seeks_refused, 0);
    assert_eq!(diagnostics.seeks_before_history_floor, 1);
    assert_eq!(diagnostics.request_log_dropped, 0);
    assert_eq!(diagnostics.assets_refused, 0);
    assert!(diagnostics.history_floor_tick <= 500);
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.code == "audio.service.seek_before_history_floor")
    );
    Ok(())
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
