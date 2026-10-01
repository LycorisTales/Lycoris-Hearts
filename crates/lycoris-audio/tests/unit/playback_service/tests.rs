use super::*;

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
    };
    let mut timeline = AudioTimeline::try_new(48_000, 60, 1, 800).map_err(clock_error)?;
    let mut banks = SeBankSet::new();
    let shared = Shared {
        host: Arc::new(HostAudioState::default()),
        cell: Arc::new(ClockCell::default()),
        counters: Arc::new(Counters::default()),
        unsupported: Arc::new(Mutex::new(None)),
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
    off.record(&probe_block(7), 10, 5, 1, 0, 800, 0, 0, 0, true);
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
    probe.record(&probe_block(9), 6_500, 40, 3, 1_600, 2_400, 128, 2, 1, true);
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
    probe.record(&probe_block(0), 900_100, 50, 4, 0, 800, 0, 0, 0, true);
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
    probe.record(&probe_block(1), 1, 2, 3, 4, 5, 6, 7, 8, true);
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
