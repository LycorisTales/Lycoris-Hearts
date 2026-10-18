use super::*;

#[test]
fn retained_host_work_survives_temporary_scope_release_without_releasing_other_owners()
-> io::Result<()> {
    let (send, _receive) = mpsc::channel();
    let control = ServiceControl {
        control: send,
        counters: Arc::new(Counters::default()),
        host: Arc::new(HostAudioState::default()),
        unsupported: Arc::new(Mutex::new(None)),
        bgm_budget: Arc::new(Mutex::new(BgmDeliveryBudget::default())),
        bgm_overrun: Arc::new(Mutex::new(None)),
    };
    let first = control.retain_realtime_host_work()?;
    let second = control.clone().retain_realtime_host_work()?;
    assert_eq!(control.host.effective_mode(), HostAudioState::REALTIME);
    // Returned Worker Run/presentation and New Game preparation scopes keep
    // their original temporary setter/clearer; neither owns the retained lease.
    control.set_realtime_host_hold();
    control.set_host_hold(false);
    assert_eq!(control.host.effective_mode(), HostAudioState::REALTIME);
    control.set_host_hold(true);
    assert_eq!(control.host.effective_mode(), HostAudioState::PREPARATION);
    drop(first);
    control.set_host_hold(false);
    assert_eq!(control.host.effective_mode(), HostAudioState::REALTIME);
    // Releasing the last retained owner does not clear a temporary owner.
    control.set_host_hold(true);
    drop(second);
    assert_eq!(control.host.effective_mode(), HostAudioState::PREPARATION);
    control.set_host_hold(false);
    assert_eq!(control.host.effective_mode(), 0);
    assert_eq!(control.host.retained_realtime.load(Ordering::Acquire), 0);
    assert_eq!(control.host_audio_progress(), HostAudioProgress::default());
    Ok(())
}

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
fn native_ordinary_admission_budget_counts_controls_both_stop_queues_and_held_fanout()
-> io::Result<()> {
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    timeline.submit_tick_state(1, 1.0, InGameAudioPause::default());
    timeline.submit_se(ScheduledRequest {
        tick: 1,
        order: 0,
        request: AudioRequest::StopSe {
            key: 0x2123_4567,
            mask: 0x7fff_ffff,
            fade: 6,
        },
    });
    assert_eq!(
        timeline.pending_ordinary_items(),
        3,
        "the keyed stop owns both its SE and voice queue positions"
    );
    let mut batch = TickAudioRequests::empty(2, 1);
    batch.requests.push(TickAudioRequest {
        tick: 2,
        order: 0,
        kind: AudioRequestKind::Voice(VoiceRequest::new(1, 1).unwrap()),
    });
    let before = timeline.voice_future_digest();
    assert!(native_ordinary_admission_fits(&timeline, 0, &batch, 6));
    assert!(!native_ordinary_admission_fits(&timeline, 0, &batch, 5));
    assert!(!native_ordinary_admission_fits(&timeline, 1, &batch, 7));
    assert!(native_ordinary_admission_fits(&timeline, 1, &batch, 8));
    assert!(!native_ordinary_admission_fits(
        &timeline,
        usize::MAX,
        &batch,
        usize::MAX
    ));
    assert_eq!(timeline.pending_ordinary_items(), 3);
    assert_eq!(
        timeline.voice_future_digest(),
        before,
        "a refusal changes no queued future operation"
    );
    Ok(())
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
fn fixed_bgm_lane_bounds_empty_batches_and_releases_exact_reservations() -> io::Result<()> {
    let (sender, mut source, link) = session_publication_channel(77);
    let mut completions = Vec::new();
    for serial in 1..=8 {
        completions.push(sender.publish_bgm_service(&crate::bgm_output::tests::batch(
            9,
            serial,
            3,
            Vec::new(),
        ))?);
    }
    let stats = link.stats();
    assert!(
        sender
            .publish_bgm_service(&crate::bgm_output::tests::batch(9, 9, 3, Vec::new()))
            .is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock)
    );
    assert_eq!(link.stats(), stats);
    assert_eq!(sender.bgm_budget.lock().unwrap().batches, 8);
    assert_eq!(sender.bgm_budget.lock().unwrap().bytes, 0);
    drop(source.next_bgm_service().unwrap());
    assert_eq!(sender.bgm_budget.lock().unwrap().batches, 7);
    completions.push(sender.publish_bgm_service(&crate::bgm_output::tests::batch(
        9,
        9,
        3,
        Vec::new(),
    ))?);
    while let Some(delivery) = source.next_bgm_service() {
        drop(delivery);
    }
    let budget = sender.bgm_budget.lock().unwrap();
    assert_eq!((budget.batches, budget.spans, budget.bytes), (0, 0, 0));
    assert!(
        completions
            .into_iter()
            .all(|complete| complete.recv().is_err())
    );
    Ok(())
}

#[test]
fn older_bgm_epoch_is_discarded_and_unreserved_new_epoch_detaches_only_music() -> io::Result<()> {
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    timeline.begin_bgm_reconstruction(9, 1)?;
    let shared = voice_test_shared();
    let mut attachment = Some(9);
    let mut notes = Vec::new();
    let first = crate::bgm_output::tests::batch(9, 1, 1, Vec::new());
    apply_committed_bgm(&mut timeline, &first, &mut attachment, &shared, &mut notes)?;
    let before = timeline.bgm_consumer_inspection().unwrap();
    let mut stale = first.clone();
    stale.session_generation = 8;
    assert_eq!(
        apply_committed_bgm(&mut timeline, &stale, &mut attachment, &shared, &mut notes)?
            .disposition,
        BgmDeliveryDisposition::Discarded
    );
    assert_eq!(timeline.bgm_consumer_inspection().unwrap(), before);
    timeline.finish_bgm_reconstruction(9, before.cut)?;
    let newer = crate::bgm_output::tests::batch(10, 2, 1, Vec::new());
    assert_eq!(
        apply_committed_bgm(&mut timeline, &newer, &mut attachment, &shared, &mut notes)?
            .disposition,
        BgmDeliveryDisposition::DeliveryOverrun
    );
    assert_eq!(attachment, Some(9));
    assert!(shared.unsupported.lock().unwrap().is_none());
    assert_eq!(
        shared.bgm_overrun.lock().unwrap().unwrap().reason,
        crate::bgm_output::BgmDeliveryOverrunReason::ProducerDetached
    );
    assert_eq!(notes.len(), 1);
    let before_clock = timeline.clock();
    let mut pcm = [0i16; 1600];
    timeline.render_tick(&SeBankSet::new(), &mut pcm)?;
    assert!(
        timeline.clock().tick() > before_clock.tick(),
        "BGM detach cannot stop ordinary EE playback"
    );
    Ok(())
}

#[test]
fn cold_precommitted_marker_carries_no_pcm_and_requires_an_actual_applied_prefix() -> io::Result<()>
{
    let (sender, mut source, link) = session_publication_channel(77);
    let first = crate::bgm_output::tests::batch(
        9,
        1,
        1,
        vec![crate::bgm_output::tests::span(9, 1, 1, 1, 800)],
    );
    let second = crate::bgm_output::tests::batch(9, 2, 1, Vec::new());
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    assert!(timeline.verify_precommitted_bgm(&first).is_err());
    timeline.begin_bgm_reconstruction(9, 1)?;
    timeline.commit_bgm(&first, 9)?;
    timeline.commit_bgm(&second, 9)?;
    let cut = timeline.bgm_consumer_inspection().unwrap().cut;
    timeline.finish_bgm_reconstruction(9, cut)?;
    for original in [&first, &second] {
        let complete = sender.publish_bgm_service(original)?;
        let delivery = source.next_bgm_service().unwrap();
        delivery
            .complete
            .send(Ok(BgmDeliveryReceipt {
                session_generation: 9,
                service_serial: original.service_serial,
                disposition: BgmDeliveryDisposition::Accepted,
                span_serial: cut.span_serial,
                retained_spans: 0,
                retained_pcm_bytes: 0,
            }))
            .unwrap();
        drop(delivery);
        assert!(complete.recv().unwrap().is_ok());
    }
    sender.publish_reconstruction_after_bgm(
        &EngineAudioPublication {
            tick: 1,
            generation: 77,
            sync: 1.0,
            bgm_dispatch: BgmDispatch::NativeCommitted(first),
            ..Default::default()
        },
        None,
    )?;
    let ordinary = source.next_tick().unwrap();
    assert!(ordinary.bgm_precommitted);
    let BgmDispatch::NativeCommitted(marker) = ordinary.bgm_dispatch else {
        panic!("native marker retained");
    };
    assert!(marker.output.is_empty());
    assert!(marker.effects.is_empty());
    let before = timeline.bgm_consumer_inspection().unwrap();
    timeline.verify_precommitted_bgm(&marker)?;
    assert_eq!(
        timeline.bgm_consumer_inspection().unwrap(),
        before,
        "old marker arriving after prefix2 cannot reapply source output or controller effects"
    );
    let absent = crate::bgm_output::tests::batch(9, 3, 1, Vec::new());
    assert!(timeline.verify_precommitted_bgm(&absent).is_err());
    let mut zero = absent.clone();
    zero.service_serial = 0;
    assert!(timeline.verify_precommitted_bgm(&zero).is_err());
    let mut future_ee = marker.clone();
    future_ee.ee_tick = 2;
    assert!(timeline.verify_precommitted_bgm(&future_ee).is_err());
    assert_eq!(link.stats().published, 1);
    assert_eq!(link.stats().consumed, 1);
    assert_eq!(link.last_submitted_tick(), Some(1));
    Ok(())
}

#[test]
fn published_native_manager_mirrors_source_control_without_legacy_advancement() {
    let mut manager = PublishedBgmManager::new(77);
    let mut native = crate::bgm_output::tests::batch(9, 1, 3, Vec::new());
    native.control.active_bank = 0;
    native.control.banks[0].music = 25;
    let mut normal = TickAudioRequests::empty(3, 77);
    normal.bgm_dispatch = BgmDispatch::NativeCommitted(native.clone());
    assert!(manager.apply(&normal));
    assert_eq!(
        manager.state.playing(),
        -1,
        "native mirror never invokes legacy Set/Play/run"
    );
    assert_eq!(manager.native.as_ref().unwrap().1, native.control);
    assert_eq!(
        manager.snapshot(),
        Some(PublishedBgmState {
            generation: 77,
            tick: 3,
            bank: 0,
            music: Some(25)
        })
    );
    let mut held = native.clone();
    held.service_serial = 2;
    held.control.register = 1234;
    assert!(manager.apply_native(&held));
    assert_eq!(manager.native_attachment, Some(9));
    assert_eq!(manager.generation, 77);
    assert_eq!(manager.native.as_ref().unwrap().1.register, 1234);
    let mut stale = held.clone();
    stale.session_generation = 8;
    assert!(!manager.apply_native(&stale));
    assert_eq!(manager.native.as_ref().unwrap().1, held.control);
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

#[test]
fn voice_completion_restore_keeps_known_missing_distinct_from_later_readiness() -> io::Result<()> {
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut history = VoiceCompletionHistory::default();
    let mut pending = HashSet::new();
    let ready = VoiceLibrary::prepare(crate::voice_schedule::tests::looping_container([
        0x77, 0x25, 0xb3,
    ]));
    history.record(100, AssetKey::Voice(1001), VoiceCompletion::Unavailable);
    history.record(
        100,
        AssetKey::VoiceSecondary(1001),
        VoiceCompletion::Pending,
    );
    history.record(
        102,
        AssetKey::Voice(1001),
        VoiceCompletion::Ready(ready.clone()),
    );
    history.record(
        102,
        AssetKey::VoiceSecondary(1001),
        VoiceCompletion::Ready(ready.clone()),
    );
    history.apply_at(102, &mut timeline, &mut pending);
    assert_eq!(timeline.voice_library_mut().identity(1001), Some(ready.1));
    history.restore_at(101, &mut timeline, &mut pending);
    assert!(timeline.voice_library_mut().container(1001).is_none());
    assert!(
        !pending.contains(&AssetKey::Voice(1001)),
        "historically unavailable is not a pending loader"
    );
    assert!(pending.contains(&AssetKey::VoiceSecondary(1001)));
    assert!(
        timeline
            .arm_secondary_voice_lane()
            .container(1001)
            .is_none()
    );
    history.apply_at(102, &mut timeline, &mut pending);
    assert_eq!(timeline.voice_library_mut().identity(1001), Some(ready.1));
    assert_eq!(
        timeline.arm_secondary_voice_lane().identity(1001),
        Some(ready.1)
    );
    assert!(pending.is_empty());
    Ok(())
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
fn worker_voice_future_covers_saved_dependencies_late_lane_sources_not_capacity() -> io::Result<()>
{
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    timeline.arm_secondary_voice_lane();
    let voice = VoiceRequest::new(1, 1).unwrap();
    let mut held = vec![HeldRequest {
        request: TickAudioRequest {
            tick: 100,
            order: 5,
            kind: AudioRequestKind::Voice(voice),
        },
        key: Some(AssetKey::Voice(voice.alias)),
        domain: HoldDomain::Voice,
        producer: VoiceProducerStamp {
            tick: 100,
            order: 5,
            generation: 1,
            serial: 7,
        },
        // The primary hold began before the second lane was armed.
        secondary_key: None,
        admission_floor: 100,
    }];
    let pending = HashSet::from([
        AssetKey::Voice(voice.alias),
        AssetKey::VoiceSecondary(voice.alias),
    ]);
    let make_history = |wave| -> io::Result<VoiceCompletionHistory> {
        let mut history = VoiceCompletionHistory::default();
        history.record(0, AssetKey::Voice(voice.alias), VoiceCompletion::Pending);
        history.record(
            0,
            AssetKey::VoiceSecondary(voice.alias),
            VoiceCompletion::Pending,
        );
        history.record(
            102,
            AssetKey::VoiceSecondary(voice.alias),
            VoiceCompletion::Ready(VoiceLibrary::prepare(
                crate::voice_schedule::tests::looping_container(wave),
            )),
        );
        Ok(history)
    };
    let first = make_history([0x77, 0x25, 0xb3])?;
    let second = make_history([0x31, 0x43, 0x65])?;
    assert_eq!(first.bytes, second.bytes);
    assert_ne!(
        voice_service_future(&timeline, &held, &first, &pending),
        voice_service_future(&timeline, &held, &second, &pending),
        "late lane fanout must qualify its future body even without a saved secondary dependency"
    );
    let without_secondary_wait = voice_service_future(&timeline, &held, &first, &pending);
    held[0].secondary_key = Some(AssetKey::VoiceSecondary(voice.alias));
    assert_ne!(
        without_secondary_wait,
        voice_service_future(&timeline, &held, &first, &pending)
    );
    let mut changed_pending = pending.clone();
    changed_pending.remove(&AssetKey::Voice(voice.alias));
    assert_ne!(
        voice_service_future(&timeline, &held, &first, &pending),
        voice_service_future(&timeline, &held, &first, &changed_pending)
    );
    let mut occupied = make_history([0x77, 0x25, 0xb3])?;
    occupied.record(0, AssetKey::Voice(9_999), VoiceCompletion::Pending);
    assert_eq!(
        voice_service_future(&timeline, &held, &first, &pending),
        voice_service_future(&timeline, &held, &occupied, &pending),
        "an unrelated receipt consumes no completion capacity: none is ever refused"
    );
    let mut bytes_occupied = make_history([0x77, 0x25, 0xb3])?;
    bytes_occupied.record(
        0,
        AssetKey::Voice(9_999),
        VoiceCompletion::Ready(VoiceLibrary::prepare(
            crate::voice_schedule::tests::looping_container([0x77; 3]),
        )),
    );
    assert_eq!(occupied.receipts.len(), bytes_occupied.receipts.len());
    assert_eq!(
        voice_service_future(&timeline, &held, &occupied, &pending),
        voice_service_future(&timeline, &held, &bytes_occupied, &pending),
        "nor does an unrelated body's size"
    );
    Ok(())
}

#[test]
fn worker_voice_future_covers_an_earlier_file_se_hold_that_delays_a_fanout_stop() -> io::Result<()>
{
    let timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let file = AssetKey::FileSe {
        bank: -2,
        alias: 17,
    };
    let play = crate::sequencer::PlaySe {
        bank: -2,
        id: 17,
        packed: 0x1000_0000,
        positional: false,
        spatial: None,
        params: crate::sequencer::SeParams::default(),
    };
    let held = vec![
        HeldRequest {
            request: TickAudioRequest {
                tick: 100,
                order: 4,
                kind: AudioRequestKind::Se(AudioRequest::PlaySe(play)),
            },
            key: Some(file),
            domain: HoldDomain::Se,
            secondary_key: None,
            admission_floor: 100,
            producer: VoiceProducerStamp {
                tick: 100,
                order: 4,
                generation: 1,
                serial: 0,
            },
        },
        HeldRequest {
            request: TickAudioRequest {
                tick: 100,
                order: 5,
                kind: AudioRequestKind::Se(AudioRequest::StopSe {
                    key: 0x2000_0000,
                    mask: 0x7000_0000,
                    fade: 6,
                }),
            },
            key: None,
            domain: HoldDomain::SeAndVoice,
            secondary_key: None,
            admission_floor: 100,
            producer: VoiceProducerStamp {
                tick: 100,
                order: 5,
                generation: 1,
                serial: 1,
            },
        },
    ];
    let history = VoiceCompletionHistory::default();
    assert_ne!(
        voice_service_future(&timeline, &held, &history, &HashSet::from([file])),
        voice_service_future(&timeline, &held, &history, &HashSet::new()),
        "the same held Stop can begin only after the earlier overlapping FileSe dependency releases"
    );
    // A non-overlapping BGM dependency is outside this voice admission closure.
    assert_eq!(
        voice_service_future(&timeline, &held, &history, &HashSet::new()),
        voice_service_future(
            &timeline,
            &held,
            &history,
            &HashSet::from([AssetKey::Bgm(25)])
        )
    );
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
fn seek_between_producer_and_admission_preserves_play_and_fences_the_reemitted_stop()
-> io::Result<()> {
    let config = ServiceConfig::default();
    let mut banks = SeBankSet::new();
    let mut bank_history = BankHistory::new(banks.clone());
    let shared = voice_test_shared();
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    timeline.arm_secondary_voice_lane();
    let retained = vec![Retained {
        tick: 0,
        log_serial: 0,
        checkpoint: timeline.checkpoint(),
    }];
    let mut history = VoiceCompletionHistory::default();
    let mut pending = HashSet::new();
    for (key, wave) in [
        (AssetKey::Voice(1001), [0x77, 0x25, 0xb3]),
        (AssetKey::VoiceSecondary(1001), [0x31, 0x43, 0x65]),
    ] {
        history.record(100, key, VoiceCompletion::Pending);
        history.record(
            102,
            key,
            VoiceCompletion::Ready(VoiceLibrary::prepare(
                crate::voice_schedule::tests::looping_container(wave),
            )),
        );
    }
    let mut voice = VoiceRequest::new(1, 1).unwrap();
    voice.key = 0x2123_4567;
    let original = VoiceProducerStamp {
        tick: 100,
        order: 5,
        generation: 1,
        serial: 10,
    };
    let play = TickAudioRequest {
        tick: 102,
        order: 5,
        kind: AudioRequestKind::Voice(voice),
    };
    let old_stop = TickAudioRequest {
        tick: 102,
        order: 0,
        kind: AudioRequestKind::Se(AudioRequest::StopSe {
            key: 0x2123_4567,
            mask: 0x7fff_ffff,
            fade: 6,
        }),
    };
    let mut log = vec![
        LoggedRequest {
            serial: 0,
            event: LoggedAudioEvent::Request(play.clone(), original),
        },
        LoggedRequest {
            serial: 1,
            event: LoggedAudioEvent::Request(
                old_stop,
                VoiceProducerStamp {
                    tick: 101,
                    order: 0,
                    generation: 1,
                    serial: 11,
                },
            ),
        },
    ];
    // The physical worker is past admission; the seek goes between the
    // producer100 and its actual source admission102.
    let mut sink = SimulatedSink::try_new(48_000, 48_000, 8192)?;
    let mut first = vec![0; 1600];
    let mut second = vec![0; 1600];
    let mut original_admission = None;
    for tick in 0..104 {
        history.apply_at(tick, &mut timeline, &mut pending);
        if tick == 102 {
            for entry in &log {
                if let LoggedAudioEvent::Request(request, producer) = &entry.event {
                    submit_request(&mut timeline, &shared, request, *producer);
                }
            }
        }
        timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
        if tick == 102 {
            original_admission = Some((
                first.clone(),
                second.clone(),
                timeline.voice_future_digest(),
            ));
        }
    }
    let mut ticks = Vec::new();
    let record = perform_seek(
        SeekContext {
            config: &config,
            banks: &mut banks,
            bank_history: &mut bank_history,
            voice_history: &mut history,
            voice_pending: &mut pending,
            shared: &shared,
            tick: 101,
            generation: 2,
            previous_generation: 1,
        },
        &mut timeline,
        &mut sink,
        &retained,
        &log,
        &mut first,
        &mut ticks,
    )?;
    assert_eq!(record.replayed_requests, 1);
    let queued = timeline.voice_future_inspection().pending;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].tick, 102);
    assert_eq!(queued[0].producer, original);
    assert!(
        timeline.voice_library_mut().container(1001).is_none(),
        "warm readiness cannot leak backward"
    );
    let new_stop = TickAudioRequest {
        tick: 101,
        order: 0,
        kind: AudioRequestKind::Se(AudioRequest::StopSe {
            key: 0x2123_4567,
            mask: 0x7fff_ffff,
            fade: 6,
        }),
    };
    let stamp = VoiceProducerStamp {
        tick: 101,
        order: 0,
        generation: 2,
        serial: 20,
    };
    let mut serial = 2;
    let mut probe = se_output_probe::SeOutputProbe::from_env(2);
    submit_and_log(
        &mut timeline,
        &shared,
        &mut log,
        &mut serial,
        100,
        new_stop,
        stamp,
        &mut probe,
    );
    let queued = timeline.voice_future_inspection().pending;
    assert_eq!(
        queued
            .iter()
            .map(|operation| operation.tick)
            .collect::<Vec<_>>(),
        [102, 102]
    );
    assert!(matches!(
        queued[0].operation,
        crate::voice_schedule::VoiceOperation::Play(_)
    ));
    timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
    assert!(first.iter().all(|sample| *sample == 0));
    history.apply_at(102, &mut timeline, &mut pending);
    timeline.render_tick_dual(&banks, &mut first, Some(&mut second))?;
    let state = timeline.voice_future_inspection();
    for lane in [&state.primary, state.secondary.as_ref().unwrap()] {
        assert_eq!(lane.sequences[0].1.volume, 106);
        assert_eq!(lane.sequences[0].1.key, 0xa123_4567);
    }
    assert!(first.iter().any(|sample| *sample != 0));
    assert!(second.iter().any(|sample| *sample != 0));
    let (expected_first, expected_second, expected_future) = original_admission.unwrap();
    assert_eq!(first, expected_first);
    assert_eq!(second, expected_second);
    assert_eq!(timeline.voice_future_digest(), expected_future);
    Ok(())
}

#[test]
fn published_pause_metadata_holds_the_bgm_manager_fade() {
    let mut publication = EngineAudioPublication {
        tick: 2,
        generation: 1,
        sync: 3.0,
        pause: InGameAudioPause {
            scene_held: true,
            master_volume: 0x17ff,
        },
        ..Default::default()
    };
    let batch = session_batch(&publication);
    assert_eq!(batch.pause, publication.pause);
    let mut manager = PublishedBgmManager::new(1);
    manager.state.set_bgm(crate::bgm_schedule::BgmInfo {
        bank: 2,
        music: 25,
        volume: 25_000,
        ..Default::default()
    });
    manager.state.play_bgm(2);
    manager.state.run(1.0);
    manager.state.set_bgm_volume(2, 8_000, 20);
    let ramp = manager.state.ramp();
    assert!(manager.apply(&batch));
    assert_eq!(manager.state.ramp(), ramp);
    assert_eq!(manager.state.playing(), 2);
    publication.tick += 1;
    publication.pause = InGameAudioPause::default();
    assert!(manager.apply(&session_batch(&publication)));
    assert_eq!(manager.state.ramp().elapsed, 3.0);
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
fn negative_file_se_declares_exact_alias_and_holds_without_changing_play_parameters() {
    let (delivery, inbox) = asset_channel();
    let (sender, receiver) = mpsc::channel();
    let demand = AssetDemandSender::new(sender, delivery);
    let mut publication = EngineAudioPublication::default();
    publication.tick = 25;
    publication.generation = 3;
    for (order, bank) in [-2, -3, -2].into_iter().enumerate() {
        publication
            .requests
            .push(lycoris_engine::world::audio::AudioRequestRecord {
                tick: 25,
                generation: 3,
                order,
                kind: EngineAudioRequestKind::SePlay {
                    bank,
                    id: 12345,
                    packed: 0xb0012301,
                    positional: false,
                    spatial: None,
                    params: lycoris_engine::world::audio::SeParams {
                        p5: 4,
                        p6: 112,
                        p7: 64,
                        p8: -2,
                    },
                },
            });
    }
    demand.declare(&publication);
    let asks: Vec<_> = receiver.try_iter().collect();
    assert_eq!(asks.len(), 3);
    assert_eq!(
        asks.iter().map(|a| a.fresh).collect::<Vec<_>>(),
        vec![true, true, false]
    );
    assert_eq!(inbox.receiver.try_iter().count(), 2);
    let batch = session_batch(&publication);
    for (request, bank) in batch.requests.iter().zip([-2, -3, -2]) {
        assert_eq!(
            request_asset(request),
            Some(AssetKey::FileSe { bank, alias: 12345 })
        );
        let AudioRequestKind::Se(AudioRequest::PlaySe(play)) = &request.kind else {
            panic!("SE lane required");
        };
        assert_eq!(play.packed, 0xb0012301);
        assert_eq!(play.params.p8, -2);
    }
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

#[test]
fn a_future_bank_waits_only_at_its_tick_and_retirement_preserves_other_slots() -> io::Result<()> {
    let mut banks = SeBankSet::new();
    banks.insert(residency_bank(8, "map:A")?);
    banks.insert(residency_bank(9, "event")?);
    let mut history = BankHistory::new(banks.clone());
    history.changes.push(BankChange {
        stamp: BankStamp {
            tick: 5,
            generation: 1,
            revision: 0,
            slot: 8,
        },
        ready: None,
    });
    assert_eq!(history.waiting(1, 4), None);
    assert_eq!(history.waiting(1, 5), Some(8));
    assert_eq!(history.waiting(2, 5), None);
    assert!(history.apply(1, 5, &mut banks, None).is_err());
    assert_eq!(banks.slot(8).map(SeBank::label), Some("map:A"));
    history.changes[0].ready = Some(None);
    history.apply(1, 5, &mut banks, None)?;
    assert!(banks.slot(8).is_none());
    assert!(banks.bank(0).is_none());
    assert_eq!(banks.index_of_slot(9), Some(1));
    assert_eq!(banks.bank(1).map(SeBank::label), Some("event"));
    banks.insert(residency_bank(8, "map:B")?);
    assert_eq!(banks.index_of_slot(8), Some(0));
    assert_eq!(banks.index_of_slot(9), Some(1));
    Ok(())
}

#[test]
fn scene_demands_rearm_a_b_a_and_carry_physical_sources_and_generations() {
    let (delivery, _inbox) = asset_channel();
    let (sender, receiver) = mpsc::channel();
    let demand = AssetDemandSender::new(sender, delivery);
    for (tick, map) in [(1, 303), (2, 303), (5, 312), (10, 303)] {
        demand.declare_scene(tick, 1, Some(map));
    }
    let demands: Vec<_> = receiver.try_iter().collect();
    assert_eq!(demands.len(), 4);
    assert_eq!(
        demands
            .iter()
            .filter_map(|demand| demand.bank.map(|bank| bank.source))
            .collect::<Vec<_>>(),
        vec![
            BankSource::Keep,
            BankSource::Map(303),
            BankSource::Map(312),
            BankSource::Map(303)
        ]
    );
    assert_eq!(
        demands.iter().map(|demand| demand.tick).collect::<Vec<_>>(),
        vec![0, 1, 5, 10]
    );
    demand.declare_scene(7, 2, Some(312));
    let resumed: Vec<_> = receiver.try_iter().collect();
    assert_eq!(resumed.len(), 2);
    assert!(
        resumed
            .iter()
            .all(|demand| demand.bank.is_some_and(|bank| bank.stamp.generation == 2))
    );
}

#[test]
fn bank_deliveries_from_before_a_seek_cannot_rearm_residency() -> io::Result<()> {
    let (delivery, inbox) = asset_channel();
    let mut lazy = LazyAssets {
        inbox: Some(inbox),
        slots: &[],
        pending: HashSet::new(),
        banks: BankHistory::new(SeBankSet::new()),
        voices: VoiceCompletionHistory::default(),
    };
    let mut timeline = AudioTimeline::try_new(48_000, 60, 1, 800).map_err(clock_error)?;
    let mut banks = SeBankSet::new();
    let shared = Shared {
        host: Arc::new(HostAudioState::default()),
        cell: Arc::new(ClockCell::default()),
        counters: Arc::new(Counters::default()),
        unsupported: Arc::new(Mutex::new(None)),
        bgm_overrun: Arc::new(Mutex::new(None)),
        failure: Arc::new(Mutex::new(None)),
    };
    for (generation, label) in [(1, "old"), (2, "current")] {
        let stamp = BankStamp {
            tick: 2,
            slot: 8,
            generation,
            revision: generation,
        };
        delivery.send(AssetEvent::BankPending(stamp))?;
        delivery.send(AssetEvent::BankReady {
            stamp,
            bank: Some(residency_bank(8, label)?),
            reason: None,
        })?;
    }
    drain_assets(
        &mut lazy,
        &mut timeline,
        &mut banks,
        &shared,
        &mut Vec::new(),
        2,
    )?;
    assert!(
        banks.slot(8).is_none(),
        "delivery must not activate a future bank"
    );
    lazy.banks.apply(2, 2, &mut banks, Some(&mut timeline))?;
    assert_eq!(banks.slot(8).map(SeBank::label), Some("current"));
    assert_eq!(lazy.banks.changes.len(), 1);
    Ok(())
}

// --- the replay floor -------------------------------------------------------

fn selection_at(
    history: &VoiceCompletionHistory,
    key: AssetKey,
    tick: u64,
) -> Option<VoicePreparationState> {
    let index = history
        .by_key
        .get(&key)?
        .iter()
        .rev()
        .copied()
        .find(|index| history.receipts[*index].tick <= tick)?;
    Some(match &history.receipts[index].completion {
        VoiceCompletion::Pending => VoicePreparationState::Pending,
        VoiceCompletion::Ready(prepared) => VoicePreparationState::Ready {
            identity: prepared.1,
        },
        VoiceCompletion::Unavailable => VoicePreparationState::Unavailable,
    })
}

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
fn voice_receipts_fold_at_the_floor_without_changing_any_later_selection() -> io::Result<()> {
    const FLOOR: u64 = 45;
    let reference = forked_voice_history();
    let mut folded = forked_voice_history();
    assert_eq!(folded.trim_before(FLOOR), 5);
    assert_eq!(folded.receipts.len(), reference.receipts.len() - 5);
    for tick in FLOOR..=120 {
        for key in FLOOR_KEYS {
            assert_eq!(
                selection_at(&reference, key, tick),
                selection_at(&folded, key, tick),
                "{key:?} at tick {tick}"
            );
            assert_eq!(
                reference.completion_floor(key, tick),
                folded.completion_floor(key, tick),
                "{key:?} admission floor at tick {tick}"
            );
        }
    }
    // A restore from any checkpoint at or after the floor installs the same
    // libraries and pending set, tick by tick, as the unfolded history.
    let mut reference = reference;
    for checkpoint in [FLOOR, 60, 75, 88, 100] {
        let mut expected = AudioTimeline::engine_default().map_err(clock_error)?;
        let mut actual = AudioTimeline::engine_default().map_err(clock_error)?;
        let (mut expected_pending, mut actual_pending) = (HashSet::new(), HashSet::new());
        reference.restore_at(checkpoint, &mut expected, &mut expected_pending);
        folded.restore_at(checkpoint, &mut actual, &mut actual_pending);
        for tick in checkpoint..=120 {
            reference.apply_at(tick, &mut expected, &mut expected_pending);
            folded.apply_at(tick, &mut actual, &mut actual_pending);
            assert_eq!(
                voice_residency(&mut expected, &expected_pending),
                voice_residency(&mut actual, &actual_pending),
                "restored at {checkpoint}, tick {tick}"
            );
        }
    }
    // Before the floor only the floor's own answer is left: the alias loaded
    // by then is resident from the start instead of loading again.
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut pending = HashSet::new();
    folded.restore_at(0, &mut timeline, &mut pending);
    assert!(timeline.voice_library_mut().identity(1).is_some());
    assert!(timeline.voice_library_mut().identity(2).is_some());
    Ok(())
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

fn bank_words(banks: &SeBankSet) -> Vec<u32> {
    let mut words = Vec::new();
    banks.fold_future(&mut |word| words.push(word));
    words
}

fn bank_history_for_folding() -> io::Result<BankHistory> {
    let mut base = SeBankSet::new();
    base.insert(residency_bank(9, "event")?);
    let mut history = BankHistory::new(base);
    for (revision, tick, generation, slot, label) in [
        (0, 1, 1, 8, Some("map:A")),
        (1, 5, 1, 8, Some("map:B")),
        (2, 7, 1, 3, Some("battle:x")),
        (3, 9, 1, 8, Some("map:B")),
        (4, 10, 1, 8, Some("map:A")),
        (5, 12, 1, 3, None),
        // The next generation's declaration, already delivered before the
        // seek to tick 16 that it belongs to is taken.
        (6, 16, 2, 8, Some("map:Z")),
        (7, 20, 1, 8, Some("map:C")),
    ] {
        history.changes.push(BankChange {
            stamp: BankStamp {
                tick,
                generation,
                revision,
                slot,
            },
            ready: Some(label.map(|label| residency_bank(slot, label)).transpose()?),
        });
    }
    Ok(history)
}

#[test]
fn bank_history_folds_applied_changes_without_changing_any_later_restore() -> io::Result<()> {
    let mut reference = bank_history_for_folding()?;
    let mut folded = bank_history_for_folding()?;
    for history in [&mut reference, &mut folded] {
        let mut live = history.base.clone();
        history.apply(1, 15, &mut live, None)?;
    }
    // Revisions 0, 1, 2, 3 and 4 precede the floor; 6 is another generation.
    assert_eq!(folded.fold_before(1, 11), 5);
    assert_eq!(
        folded
            .changes
            .iter()
            .map(|change| change.stamp.revision)
            .collect::<Vec<_>>(),
        [5, 6, 7]
    );
    let compare = |reference: &mut BankHistory,
                   folded: &mut BankHistory,
                   generation: u64,
                   ticks: &[u64]|
     -> io::Result<()> {
        for &tick in ticks {
            let (mut expected, mut actual) = (SeBankSet::new(), SeBankSet::new());
            reference.restore_before(generation, tick, &mut expected)?;
            folded.restore_before(generation, tick, &mut actual)?;
            assert_eq!(
                bank_words(&expected),
                bank_words(&actual),
                "restore at {tick}"
            );
            for slot in [3, 8, 9] {
                assert_eq!(
                    expected.slot(slot).map(SeBank::label),
                    actual.slot(slot).map(SeBank::label)
                );
                assert_eq!(expected.index_of_slot(slot), actual.index_of_slot(slot));
            }
        }
        Ok(())
    };
    compare(
        &mut reference,
        &mut folded,
        1,
        &[11, 12, 13, 16, 20, 21, 30],
    )?;
    // A seek at or after the floor forks both the same way.
    reference.fork(1, 2, 16);
    folded.fork(1, 2, 16);
    compare(&mut reference, &mut folded, 2, &[11, 16, 17, 30])?;
    Ok(())
}

#[test]
fn bank_folding_stops_at_a_change_not_yet_applied() -> io::Result<()> {
    let mut history = BankHistory::new(SeBankSet::new());
    for (revision, tick, ready) in [
        (0, 1, Some(Some(residency_bank(8, "map:A")?))),
        (1, 2, None),
        (2, 3, Some(Some(residency_bank(8, "map:B")?))),
    ] {
        history.changes.push(BankChange {
            stamp: BankStamp {
                tick,
                generation: 1,
                revision,
                slot: 8,
            },
            ready,
        });
    }
    let mut live = SeBankSet::new();
    history.apply(1, 1, &mut live, None)?;
    assert_eq!(history.fold_before(1, 10), 1, "the pending change blocks");
    assert_eq!(history.base.slot(8).map(SeBank::label), Some("map:A"));
    history.changes[0].ready = Some(None);
    // Delivered but not yet activated (a held tick): kept for the live apply.
    assert_eq!(history.fold_before(1, 10), 0);
    history.apply(1, 3, &mut live, None)?;
    assert_eq!(live.slot(8).map(SeBank::label), Some("map:B"));
    assert_eq!(history.fold_before(1, 10), 2);
    assert!(history.changes.is_empty());
    assert_eq!(history.base.slot(8).map(SeBank::label), Some("map:B"));
    Ok(())
}

#[test]
fn the_history_floor_folds_all_three_histories_and_pins_its_checkpoint() -> io::Result<()> {
    let config = ServiceConfig {
        checkpoint_every: 10,
        max_checkpoints: 3,
        request_log_limit: 25,
        ..ServiceConfig::default()
    };
    let shared = voice_test_shared();
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut banks = SeBankSet::new();
    let mut scratch = vec![0i16; 1600];
    let mut retained = vec![Retained {
        tick: 0,
        log_serial: 0,
        checkpoint: timeline.checkpoint(),
    }];
    let mut lazy = LazyAssets {
        inbox: None,
        slots: &[],
        pending: HashSet::new(),
        banks: BankHistory::new(SeBankSet::new()),
        voices: VoiceCompletionHistory::default(),
    };
    let body = VoiceLibrary::prepare(crate::voice_schedule::tests::looping_container([1, 2, 3]));
    let (mut log, mut notes, mut floor, mut serial) = (Vec::new(), Vec::new(), 0, 0);
    let mut floors = Vec::new();
    for tick in 0..200u64 {
        log.push(LoggedRequest {
            serial,
            event: LoggedAudioEvent::TickState {
                tick,
                sync_count: 1.0,
                pause: InGameAudioPause::default(),
            },
        });
        serial += 1;
        let alias = tick as u32 + 1;
        lazy.voices
            .record(tick, AssetKey::Voice(alias), VoiceCompletion::Pending);
        lazy.voices.record(
            tick,
            AssetKey::Voice(alias),
            VoiceCompletion::Ready(body.clone()),
        );
        lazy.voices.apply_at(tick, &mut timeline, &mut lazy.pending);
        if tick % 5 == 0 {
            lazy.banks.changes.push(BankChange {
                stamp: BankStamp {
                    tick,
                    generation: 1,
                    revision: tick,
                    slot: 8,
                },
                ready: Some(Some(residency_bank(
                    8,
                    if tick % 10 == 0 { "map:A" } else { "map:B" },
                )?)),
            });
        }
        lazy.banks.apply(1, tick, &mut banks, Some(&mut timeline))?;
        timeline.render_tick(&banks, &mut scratch)?;
        capture_checkpoint(&config, &timeline, &mut retained, serial, floor);
        advance_history_floor(
            &config,
            &mut floor,
            &mut retained,
            &mut log,
            &mut lazy,
            1,
            &shared,
            &mut notes,
        );
        if floors.last() != Some(&floor) {
            floors.push(floor);
        }
        assert_eq!(retained[0].tick, 0, "the initial state is never evicted");
        assert!(log.len() < 2 * config.request_log_limit);
        if floor > 0 {
            assert_eq!(retained[1].tick, floor, "the floor's checkpoint is pinned");
            assert!(retained[1..].iter().all(|entry| entry.tick >= floor));
            assert!(
                log.iter()
                    .all(|entry| entry.serial >= retained[1].log_serial)
            );
            assert!(
                lazy.banks
                    .changes
                    .iter()
                    .all(|change| change.stamp.tick >= floor)
            );
            assert!(
                lazy.voices
                    .receipts
                    .iter()
                    .all(|receipt| receipt.tick == 0 || receipt.tick >= floor)
            );
        }
    }
    assert!(floors.len() > 3, "the floor kept moving: {floors:?}");
    assert!(floors.iter().all(|floor| floor % 10 == 0));
    let diagnostics = shared.counters.snapshot();
    assert_eq!(diagnostics.history_floor_tick, floor);
    assert_eq!(diagnostics.history_trims, floors.len() as u64 - 1);
    assert_eq!(diagnostics.request_log_retained, log.len() as u64);
    assert_eq!(
        diagnostics.voice_receipts_retained,
        lazy.voices.receipts.len() as u64
    );
    assert!(
        notes
            .iter()
            .all(|note| note.code == "audio.service.history_floor")
    );
    Ok(())
}

#[test]
fn a_seek_before_the_history_floor_is_approximate_not_refused() -> io::Result<()> {
    let config = ServiceConfig::default();
    let shared = voice_test_shared();
    let mut timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let mut banks = SeBankSet::new();
    let mut bank_history = BankHistory::new(banks.clone());
    let mut history = VoiceCompletionHistory::default();
    let mut pending = HashSet::new();
    let retained = vec![Retained {
        tick: 0,
        log_serial: 0,
        checkpoint: timeline.checkpoint(),
    }];
    let mut scratch = vec![0; 1600];
    let body = VoiceLibrary::prepare(crate::voice_schedule::tests::looping_container([
        0x77, 0x25, 0xb3,
    ]));
    for tick in 0..200u64 {
        if tick == 40 {
            history.record(40, AssetKey::Voice(7), VoiceCompletion::Pending);
        }
        if tick == 42 {
            history.record(42, AssetKey::Voice(7), VoiceCompletion::Ready(body.clone()));
        }
        if tick == 50 {
            bank_history.changes.push(BankChange {
                stamp: BankStamp {
                    tick: 50,
                    generation: 1,
                    revision: 0,
                    slot: 8,
                },
                ready: Some(Some(residency_bank(8, "map:A")?)),
            });
        }
        history.apply_at(tick, &mut timeline, &mut pending);
        bank_history.apply(1, tick, &mut banks, Some(&mut timeline))?;
        timeline.render_tick(&banks, &mut scratch)?;
    }
    // As the worker folds once a budget is exceeded, at a floor of 120.
    assert_eq!(history.trim_before(120), 1);
    assert_eq!(bank_history.fold_before(1, 120), 1);
    let mut sink = SimulatedSink::try_new(48_000, 48_000, 8192)?;
    let mut ticks = Vec::new();
    let record = perform_seek(
        SeekContext {
            config: &config,
            banks: &mut banks,
            bank_history: &mut bank_history,
            voice_history: &mut history,
            voice_pending: &mut pending,
            shared: &shared,
            tick: 30,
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
    assert!(record.backwards);
    assert_eq!(record.from_tick, 0);
    assert_eq!(timeline.clock().tick(), 30);
    // The destination starts from what the floor knew.
    assert_eq!(timeline.voice_library_mut().identity(7), Some(body.1));
    assert!(pending.is_empty());
    assert_eq!(banks.slot(8).map(SeBank::label), Some("map:A"));
    bank_history.fork(1, 2, 30);
    for tick in 30..60 {
        history.apply_at(tick, &mut timeline, &mut pending);
        bank_history.apply(2, tick, &mut banks, Some(&mut timeline))?;
        timeline.render_tick(&banks, &mut scratch)?;
    }
    assert_eq!(timeline.clock().tick(), 60);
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
fn completion_preserves_earlier_underruns_and_reprime_waits_for_start() -> io::Result<()> {
    let mut sink = SimulatedSink::try_new(48_000, 48_000, 8_192)?;
    sink.start()?;
    sink.started = Some(Instant::now() - Duration::from_millis(30));
    sink.advance();
    let missing = sink.totals().missing_frames;
    assert!(missing > 0);
    assert!(sink.finish()?);
    let missing_at_eof = sink.totals().missing_frames;
    assert!(missing_at_eof >= missing);
    sink.started = Some(Instant::now() - Duration::from_millis(60));
    sink.advance();
    assert_eq!(sink.totals().missing_frames, missing_at_eof);
    assert!(sink.totals().completion_silence_frames > 0);
    assert!(sink.submit(1, &[[1, 2]]).is_err());
    sink.reprime_at(8_000)?;
    assert!(sink.started.is_none());
    assert!(!sink.finished);
    assert_eq!(sink.consumed_timeline_sample(), 8_000);
    assert!(sink.submit(1, &[[1, 2]]).is_err());
    assert!(sink.submit(2, &[[1, 2]])?.accepted());
    Ok(())
}

#[test]
fn a_reading_survives_publication_and_reads_back_whole() {
    let cell = ClockCell::default();
    let reading = AudioClockReading {
        generation: 3,
        consumed_sample: 12_345,
        playback_sample: 11_000,
        tick: 13,
        tick_fraction: 0.5,
        uncertainty_frames: 1_280,
        lead_frames: 3_200,
        playback_delay_micros: 31_958,
        sample_rate: 48_000,
        playing: true,
    };
    cell.publish(reading);
    assert_eq!(cell.read(), reading);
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

fn probe_block(tick: u64) -> BlockReport {
    BlockReport {
        tick,
        start_sample: tick * 800,
        frames: 800,
        se: crate::timeline::SourceLevels {
            sounding: 3,
            ..Default::default()
        },
        voice: crate::timeline::SourceLevels {
            sounding: 1,
            ..Default::default()
        },
        bgm: crate::timeline::SourceLevels {
            sounding: 1,
            ..Default::default()
        },
        mix: crate::timeline::SourceLevels::default(),
        bgm_starved_frames: 0,
    }
}

#[test]
fn tick_record_capacity_defers_the_fingerprint_without_changing_retained_hashes() -> io::Result<()>
{
    let timeline = AudioTimeline::engine_default().map_err(clock_error)?;
    let expected = timeline.voice_future_digest();
    let calls = std::cell::Cell::new(0);
    let config = ServiceConfig {
        tick_record_limit: 1,
        ..ServiceConfig::default()
    };
    let mut ticks = Vec::new();
    record_tick(
        &config,
        &mut ticks,
        &probe_block(7),
        2,
        false,
        AudioClockReading::default(),
        || {
            calls.set(calls.get() + 1);
            timeline.voice_future_digest()
        },
    );
    assert_eq!(calls.get(), 1);
    assert_eq!(ticks[0].voice_future, expected);
    assert_eq!((ticks[0].tick, ticks[0].generation), (7, 2));
    record_tick(
        &config,
        &mut ticks,
        &probe_block(8),
        2,
        true,
        AudioClockReading::default(),
        || panic!("a full diagnostic record budget must not evaluate the expensive native future"),
    );
    assert_eq!(ticks.len(), 1);
    assert_eq!(ticks[0].voice_future, expected);
    let disabled = ServiceConfig {
        tick_record_limit: 0,
        ..config
    };
    let mut no_records = Vec::new();
    record_tick(
        &disabled,
        &mut no_records,
        &probe_block(0),
        1,
        false,
        AudioClockReading::default(),
        || panic!("disabled per-tick diagnostics must not evaluate a native future"),
    );
    assert!(no_records.is_empty());
    Ok(())
}

#[test]
fn the_worker_probe_is_off_and_records_nothing_unless_a_file_is_named() {
    let origin = Instant::now();
    let mut off = WorkerProbe {
        path: None,
        origin,
        rows: Vec::new(),
        dropped: 0,
        arrivals: HashMap::new(),
        wanted: HashMap::new(),
        forgotten: 0,
        pass: ProbePass::default(),
    };
    assert!(!off.on());
    off.note_arrival(7);
    off.note_wanted(7);
    off.record(&probe_block(7), 10, 5, 1, 0, 800, 0, 0, 0, true, || {
        panic!("a disabled probe must not query native consumer state")
    });
    assert!(off.rows.is_empty(), "a probe with no file retains nothing");
    assert!(off.arrivals.is_empty() && off.wanted.is_empty());
    let mut notes = Vec::new();
    off.finish(&mut notes);
    assert!(
        notes.is_empty(),
        "an off probe writes nothing and says nothing"
    );
}

#[test]
fn a_traced_block_separates_the_producer_wait_from_the_bounded_lead_wait() {
    let origin = Instant::now();
    let mut probe = WorkerProbe {
        path: Some(std::path::PathBuf::from("probe.csv")),
        origin,
        rows: Vec::new(),
        dropped: 0,
        arrivals: HashMap::new(),
        wanted: HashMap::new(),
        forgotten: 0,
        pass: ProbePass::default(),
    };
    // The worker stood at tick 9 first, and the producer's batch for it
    // arrived later: that difference is the simulation's, not the lane's.
    probe.wanted.insert(9, 1_000);
    probe.arrivals.insert(9, 6_000);
    probe.add_source_poll(11);
    probe.add_assets(22);
    probe.add_bank_apply(33);
    probe.record(
        &probe_block(9),
        6_500,
        40,
        3,
        1_600,
        2_400,
        128,
        2,
        1,
        true,
        || None,
    );
    let Some(row) = probe.rows.first().copied() else {
        panic!("one traced block");
    };
    assert_eq!(row.tick, 9);
    assert_eq!(row.producer_wait_micros, 5_000);
    assert_eq!(row.lead_wait_micros, 500, "render started 500us after due");
    assert_eq!(
        row.due_to_submit_micros,
        row.submitted_micros
            .saturating_sub(row.wanted_micros.max(row.batch_micros)),
        "due to submitted is measured from the later of the two, never from the origin"
    );
    assert_eq!((row.source_poll_micros, row.assets_micros), (11, 22));
    assert_eq!(row.bank_apply_micros, 33);
    assert_eq!(
        (row.se_sounding, row.voice_sounding, row.bgm_sounding),
        (3, 1, 1)
    );
    assert_eq!((row.held_requests, row.pending_assets), (2, 1));
    assert_eq!((row.lead_before, row.lead_after), (1_600, 2_400));
    assert_eq!(row.missing_frames, 128);
    assert!(probe.arrivals.is_empty() && probe.wanted.is_empty());
}

#[test]
fn a_tick_with_no_batch_of_its_own_takes_the_arrival_that_released_it() {
    let origin = Instant::now();
    let mut probe = WorkerProbe {
        path: Some(std::path::PathBuf::from("probe.csv")),
        origin,
        rows: Vec::new(),
        dropped: 0,
        arrivals: HashMap::new(),
        wanted: HashMap::new(),
        forgotten: 0,
        pass: ProbePass::default(),
    };
    // Tick 0 is rendered because the batch for tick 1 carried the watermark
    // past it; charging it from the worker's origin would report the whole
    // startup as this lane's own latency, which it is not.
    probe.wanted.insert(0, 40);
    probe.arrivals.insert(1, 900_000);
    probe.arrivals.insert(2, 916_000);
    probe.record(
        &probe_block(0),
        900_100,
        50,
        4,
        0,
        800,
        0,
        0,
        0,
        true,
        || None,
    );
    let Some(row) = probe.rows.first().copied() else {
        panic!("one traced block");
    };
    assert_eq!(row.batch_micros, 900_000);
    assert_eq!(row.producer_wait_micros, 899_960);
    assert_eq!(
        probe.arrivals.len(),
        2,
        "the borrowed stamp still belongs to its own tick"
    );
}

#[test]
fn the_probe_summary_states_both_distributions_and_the_worst_block() {
    let rows: Vec<ProbeRow> = (0..101)
        .map(|index| {
            let mut row = ProbeRow {
                tick: index,
                wanted_micros: 0,
                batch_micros: 0,
                due_to_submit_micros: index * 100,
                producer_wait_micros: index,
                lead_wait_micros: 0,
                render_start_micros: 0,
                submitted_micros: 0,
                render_micros: index * 2,
                submit_micros: 0,
                source_poll_micros: 0,
                assets_micros: 0,
                bank_apply_micros: 0,
                lead_before: 0,
                lead_after: 0,
                missing_frames: 0,
                se_sounding: 2,
                voice_sounding: 1,
                bgm_sounding: 1,
                bgm_starved: 0,
                held_requests: 0,
                pending_assets: 0,
                accepted: true,
                native_bgm: None,
            };
            row.tick = index;
            row
        })
        .collect();
    let notes = probe_summary(&rows, 3, 5);
    let find = |code: &str| {
        notes
            .iter()
            .find(|note| note.code == code)
            .map(|note| note.detail.clone())
            .unwrap_or_default()
    };
    assert!(find("audio.worker.probe-blocks").contains("101 block(s) traced, 3 dropped"));
    assert!(find("audio.worker.probe-blocks").contains("5 tick stamp(s) forgotten"));
    assert!(
        find("audio.worker.probe-blocks").contains("at most 4 sounding source(s)"),
        "the summary states the widest mix it saw"
    );
    assert_eq!(
        find("audio.worker.probe-due-to-submit"),
        "micros p50 5000 p95 9500 p99 9900 max 10000"
    );
    assert_eq!(
        find("audio.worker.probe-producer-wait"),
        "micros p50 50 p95 95 p99 99 max 100"
    );
    assert_eq!(
        find("audio.worker.probe-render"),
        "mixer micros p50 100 p95 190 max 200"
    );
    assert!(find("audio.worker.probe-worst-block").starts_with("tick=100 "));
    assert_eq!(
        probe_summary(&[], 0, 0).len(),
        1,
        "an empty population reports itself instead of inventing percentiles"
    );
}

#[test]
fn the_probe_csv_header_names_every_column_a_row_writes() {
    let columns = WorkerProbe::HEADER.split(',').count();
    let origin = Instant::now();
    let mut probe = WorkerProbe {
        path: Some(std::path::PathBuf::from("probe.csv")),
        origin,
        rows: Vec::new(),
        dropped: 0,
        arrivals: HashMap::new(),
        wanted: HashMap::new(),
        forgotten: 0,
        pass: ProbePass::default(),
    };
    probe.record(&probe_block(1), 1, 2, 3, 4, 5, 6, 7, 8, true, || None);
    let directory = std::env::temp_dir().join("lycoris-audio-worker-probe-test");
    let path = directory.join("blocks.csv");
    let _ = std::fs::remove_file(&path);
    if let Err(error) = probe.write(&path) {
        panic!("the probe must write its own file: {error}");
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        panic!("the probe file must read back");
    };
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(WorkerProbe::HEADER));
    let row = lines.next().unwrap_or_default();
    assert_eq!(row.split(',').count(), columns);
    assert!(lines.next().is_none(), "one traced block is one row");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn the_opt_in_probe_appends_native_delivery_evidence_without_replacing_old_columns()
-> io::Result<()> {
    use crate::bgm_output::{BgmConsumerProbe, BgmDeliveryOverrunReason};
    let mut probe = WorkerProbe {
        path: Some(std::path::PathBuf::from("probe.csv")),
        origin: Instant::now(),
        rows: Vec::new(),
        dropped: 0,
        arrivals: HashMap::new(),
        wanted: HashMap::new(),
        forgotten: 0,
        pass: ProbePass::default(),
    };
    let evidence = BgmConsumerProbe {
        attachment: 9,
        cut: BgmConsumerCut {
            ee_tick: 3,
            service_serial: 11,
            span_serial: 7,
        },
        consumed_source_frames: 1200,
        queued_frames: 800,
        staged_batches: 2,
        overrun: Some(BgmDeliveryOverrun {
            reason: BgmDeliveryOverrunReason::ProducerDetached,
            service_serial: 12,
            span_serial: 8,
            attempted_spans: 1,
            attempted_pcm_bytes: 3200,
        }),
    };
    let queried = std::cell::Cell::new(0);
    probe.record(&probe_block(3), 1, 2, 3, 4, 5, 6, 7, 8, true, || {
        queried.set(queried.get() + 1);
        Some(evidence)
    });
    assert_eq!(queried.get(), 1);
    assert_eq!(probe.rows[0].native_bgm, Some(evidence));
    let path = std::env::temp_dir()
        .join("lycoris-audio-native-bgm-worker-probe-test")
        .join("blocks.csv");
    probe.write(&path)?;
    let csv = std::fs::read_to_string(&path)?;
    let mut lines = csv.lines();
    let headers: Vec<_> = lines.next().unwrap().split(',').collect();
    let values: Vec<_> = lines.next().unwrap().split(',').collect();
    assert_eq!(headers.len(), values.len());
    assert_eq!(
        headers[22], "accepted",
        "the original 23 columns preserve their positions"
    );
    assert_eq!(
        &headers[23..],
        &[
            "native_bgm_present",
            "native_bgm_attachment",
            "native_bgm_service_serial",
            "native_bgm_span_serial",
            "native_bgm_source_frames",
            "native_bgm_queued_frames",
            "native_bgm_staged_batches",
            "native_bgm_overrun"
        ]
    );
    assert_eq!(
        &values[23..],
        &["1", "9", "11", "7", "1200", "800", "2", "3"]
    );
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn a_state_code_round_trips() {
    for state in [
        ServiceState::Priming,
        ServiceState::Running,
        ServiceState::Paused,
        ServiceState::Seeking,
        ServiceState::Recovering,
        ServiceState::Stopped,
        ServiceState::Failed,
    ] {
        assert_eq!(ServiceState::from_code(state.code()), state);
    }
}

#[test]
fn terminal_clock_retirement_keeps_the_last_accepted_generation_and_position() {
    let cell = ClockCell::default();
    let reading = AudioClockReading {
        generation: 77,
        consumed_sample: 3456,
        playback_sample: 2039,
        tick: 2,
        tick_fraction: 0.54875,
        uncertainty_frames: 1280,
        lead_frames: 2944,
        playback_delay_micros: 29521,
        sample_rate: 48000,
        playing: true,
    };
    cell.publish(reading);
    cell.stop();
    let retired = cell.read();
    assert!(!retired.playing);
    assert_eq!(retired.generation, reading.generation);
    assert_eq!(retired.consumed_sample, reading.consumed_sample);
    assert_eq!(retired.playback_sample, reading.playback_sample);
    assert_eq!(retired.tick, reading.tick);
    assert_eq!(
        retired.tick_fraction.to_bits(),
        reading.tick_fraction.to_bits()
    );
    assert_eq!(retired.uncertainty_frames, reading.uncertainty_frames);
    assert_eq!(retired.lead_frames, reading.lead_frames);
    assert_eq!(retired.playback_delay_micros, reading.playback_delay_micros);
    assert_eq!(retired.sample_rate, reading.sample_rate);
}
