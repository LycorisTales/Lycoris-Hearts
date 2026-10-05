//! Original USA title and native BGM23 through the retained production APIs.
//! The initial title is run headlessly and its real sound ledger seeds the
//! native owner. This supplies the ownership shape after Reset without running
//! a battle or fabricating a saved Game Over transcript. The actual transfer,
//! menu, returned Worker, live IOP driver and audio consumer are exercised.
use super::*;
use crate::{audio_lane::AudioLane, title_load_menu::TitleLoadMenu};
use lycoris_audio::playback_service::{
    AudioAssets, AudioPlaybackService, PublicationLink, ServiceConfig, ServiceState,
    SessionPublicationSender, SimulatedSink, session_publication_channel,
};
use lycoris_engine::{
    bgm_service::{BgmBarrierKind, BgmFrozenCut, BgmServicePort},
    boot::TitleScriptFlags,
    normal_save::SaveStore,
    pad::{CROSS, Ps2PadState},
    world::{EventAssets, audio::AudioRequestKind},
};
use std::path::{Path, PathBuf};

const CADENCE: Duration = Duration::from_nanos(16_666_667);

fn title_request(path: &Path, flags: Option<TitleScriptFlags>) -> PlayRequest {
    let mut request = play_request(false);
    request.game_path = path.to_owned();
    request.file = 990;
    request.script = 256;
    request.mode = 3;
    request.seed = 0;
    request.fast_seed = Some(0);
    request.current_character = 1;
    request.world_clock_start_ticks = 0;
    request.witness = None;
    request.preload_trigger_map = false;
    request.starting_map = Some(990);
    request.title_save_available = Some(true);
    request.title_resume_flags = flags;
    request.player_attached = true;
    request
}

fn lane() -> io::Result<(AudioLane, PublicationLink)> {
    let (sender, source, link) = session_publication_channel(1);
    let service = AudioPlaybackService::start(
        ServiceConfig {
            block_frames: 800,
            poll_interval: Duration::from_micros(200),
            ..Default::default()
        },
        // KEEP0 and SAC are owned by the native source. Supplying legacy assets
        // here could conceal an accidental dispatch downgrade.
        AudioAssets::default(),
        source,
        SimulatedSink::try_new(48_000, 48_000, 8192)?,
    )?;
    Ok((
        AudioLane::from_test_service(service, sender, link.clone()),
        link,
    ))
}

fn cut(port: &dyn BgmServicePort) -> io::Result<BgmFrozenCut> {
    let was_frozen = port.status()?.frozen;
    let frozen = port.freeze(BgmBarrierKind::Checkpoint)?;
    if !was_frozen {
        port.resume(frozen.cut)?;
    }
    assert!(
        frozen.failure.is_none(),
        "native source failed: {:?}",
        frozen.failure
    );
    Ok(frozen)
}

fn title_input(session: &mut PlaybackSession, pad: &mut Ps2PadState, confirmed: &mut bool) {
    let at = |offset| {
        session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.script_number == 256 && slot.cursor.0 == Some(offset))
    };
    let skip = session.tick().0 > 6
        && session
            .world()
            .fade
            .get(0)
            .is_none_or(|fade| fade.working() == 0)
        && (at(236) || at(420));
    let confirm = !*confirmed && at(796);
    if confirm {
        let flags = TitleScriptFlags::from_event_flags(&session.interpreter().flags);
        assert_eq!(flags.selection, 1, "actual title must select Continue");
        *confirmed = true;
    }
    pad.sample(
        true,
        if skip || confirm { CROSS } else { 0 },
        [128; 4],
        [0; 12],
    );
    session.set_pad_state(*pad);
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        // Explicit headless renderer acknowledgement of an observed request.
        session.set_dissolve_capture_ready(frame.id);
    }
}

fn seed_completed_title(
    request: &PlayRequest,
    port: &dyn BgmServicePort,
    sender: &SessionPublicationSender,
) -> io::Result<(PlaybackSession, TitleScriptFlags)> {
    let (mut session, facts) = crate::playback::start_session(request, || false)?;
    assert_eq!(facts.build, lycoris_core::GameBuild::Usa);
    assert!(session.bgm_service_port().is_none());
    let mut pad = Ps2PadState::default();
    let mut confirmed = false;
    let mut selected_23 = false;
    let mut actual_sac_pcm = false;
    for _ in 0..2_000 {
        // The global native source owns script readiness before Run;
        // post-Run ledger consumption alone cannot answer CheckLoading.
        session.observe_retained_title_sound(port)?;
        title_input(&mut session, &mut pad, &mut confirmed);
        let outcome = session.run()?;
        assert!(session.world().audio.native_bgm.is_none());
        assert!(session.world().audio.title_sound_observation.is_some());
        let mut audio = outcome.audio;
        selected_23 |= audio
            .requests
            .iter()
            .any(|request| matches!(request.kind, AudioRequestKind::BgmSet { music: 23, .. }));
        let prepared = session.prepare_retained_title_music(port)?;
        let committed = PlaybackSession::commit_retained_title_sound(
            port,
            &mut audio,
            prepared,
            session.world().map.world_clock.current() as u32,
        )?;
        actual_sac_pcm |= committed
            .batch
            .output
            .iter()
            .any(|span| span.pcm.iter().any(|frame| *frame != [0, 0]));
        sender.publish_with_map(&audio, Some(990))?;
        port.resume(committed.frozen.cut)?;
        if outcome.finished {
            assert!(
                confirmed && selected_23 && actual_sac_pcm,
                "must reach actual Continue with authored BGM23 producing SAC PCM"
            );
            assert_eq!(session.state(), SessionState::Completed);
            let flags = TitleScriptFlags::from_event_flags(&session.interpreter().flags);
            assert_eq!(
                flags,
                TitleScriptFlags {
                    progress: 3,
                    selection: 1
                }
            );
            return Ok((session, flags.after_opening_title_end()));
        }
        std::thread::sleep(CADENCE);
    }
    Err(io::Error::other(
        "actual USA title did not complete Continue in bounded Runs",
    ))
}

fn spawn_completed_title(
    request: PlayRequest,
    port: Arc<dyn BgmServicePort>,
    sender: SessionPublicationSender,
    seek: Option<crate::audio_lane::AudioSeek>,
) -> io::Result<(SimulationWorker, TitleScriptFlags)> {
    let (commands, receiver) = sync_channel(COMMAND_CAPACITY);
    let (ready, started) = sync_channel(1);
    let status = Arc::new(Mutex::new(SimulationStatus::default()));
    let cancel_seek = Arc::new(AtomicBool::new(false));
    let freeze_for_capture = Arc::new(AtomicBool::new(false));
    let epoch = Arc::new(AtomicU64::new(718));
    let thread = {
        let status = Arc::clone(&status);
        let cancel_seek = Arc::clone(&cancel_seek);
        let freeze_for_capture = Arc::clone(&freeze_for_capture);
        let epoch = Arc::clone(&epoch);
        std::thread::Builder::new()
            .name("retained-title-handoff-fixture".into())
            .stack_size(SIMULATION_STACK_BYTES)
            .spawn(move || {
                // Construct and release the non-Send World/provider entirely
                // on this worker thread, just like production startup.
                let setup = (|| -> io::Result<(Worker, TitleScriptFlags)> {
                    let (session, flags) = seed_completed_title(&request, port.as_ref(), &sender)?;
                    let mut worker = preparing_worker(718)?;
                    worker.release();
                    worker.request = request;
                    worker.session = Some(session);
                    worker.bgm = Some(NativeBgm::attach(port, Some(sender), seek)?);
                    worker.status = status;
                    worker.cancel_seek = cancel_seek;
                    worker.freeze_for_capture = freeze_for_capture;
                    worker.epoch = epoch;
                    worker.playing = false;
                    Ok((worker, flags))
                })();
                match setup {
                    Ok((mut worker, flags)) => {
                        let _ = ready.send(Ok(flags));
                        // Exercise RetainTitleSound command/reply, release and
                        // the public caller's join, not just a cloned handle.
                        worker.run(&receiver);
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
            })?
    };
    let worker = SimulationWorker {
        commands,
        status,
        cancel_seek,
        freeze_for_capture,
        epoch,
        thread: Some(thread),
    };
    let flags = started
        .recv_timeout(Duration::from_secs(60))
        .map_err(io::Error::other)??;
    Ok((worker, flags))
}

fn retained_title_host_gap(
    lane: &AudioLane,
    link: &PublicationLink,
    port: &dyn BgmServicePort,
) -> io::Result<()> {
    let audio = lane.seeker().expect("actual physical native consumer");
    let before = port.cut()?;
    let before_publication = link.last_submitted_tick();
    let before_progress = lane.test_host_audio_progress().unwrap();
    // The returned Worker and New Game preparation use these shorter scopes.
    // Their release must not revoke the retained owner's consumption lease.
    drop(audio.host_work());
    audio.finish_host_work();
    let deadline = Instant::now() + Duration::from_secs(3);
    // This covers preparation before the first menu Run and the same handoff
    // after a returned Worker's short Run/presentation scopes have completed.
    // Sixteen real Held credits exceed the unchanged eight-batch source bound.
    // The credited prefix must be consumed, rather than parked for a next Run.
    loop {
        let now = port.cut()?;
        assert_eq!(
            now.ee_tick, before.ee_tick,
            "a host gap cannot invent an EE Run"
        );
        assert_eq!(link.last_submitted_tick(), before_publication);
        assert!(port.status()?.delivery_overrun.is_none());
        assert!(audio.bgm_delivery_overrun().is_none());
        let progress = lane.test_host_audio_progress().unwrap();
        if now.accepted_credit >= before.accepted_credit + 16
            && progress.frames > before_progress.frames
            && progress.music_energy > before_progress.music_energy
        {
            // The physical worker must still answer its real control channel.
            assert!(!audio.host_holds()?.is_empty());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "retained source did not drain during its host gap"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn menu_settle(menu: &mut TitleLoadMenu) -> io::Result<()> {
    for _ in 0..240 {
        assert!(menu.tick()?.is_none());
        if menu.test_select_settled() {
            return Ok(());
        }
        std::thread::sleep(CADENCE);
    }
    Err(io::Error::other("actual Continue menu did not settle"))
}

fn menu_cancel(menu: &mut TitleLoadMenu) -> io::Result<()> {
    menu.queue_pad(Ps2PadState {
        connected: true,
        held: 0x2000,
        pressed: 0x2000,
        ..Default::default()
    });
    assert!(menu.tick()?.is_none());
    menu.queue_pad(Ps2PadState {
        connected: true,
        ..Default::default()
    });
    for _ in 0..240 {
        if let Some(action) = menu.tick()? {
            assert!(matches!(action, crate::title_load_menu::Action::Cancel));
            return Ok(());
        }
        if menu.awaiting_close_paint() {
            menu.test_acknowledge_rendered_close();
        }
        std::thread::sleep(CADENCE);
    }
    Err(io::Error::other(
        "actual Cancel frame-out/fade did not finish",
    ))
}

fn assert_live_returned_title_wait(
    status: &SimulationStatus,
    mailbox: &SnapshotMailbox,
    port: &dyn BgmServicePort,
    deadline: Instant,
    stage: &str,
) {
    assert!(
        status.unsupported_pause.is_none()
            && !matches!(status.phase, PlaybackPhase::Failed { .. })
            && Instant::now() < deadline,
        "live returned title {stage} did not settle: phase={:?} epoch={} tick={:?} \
         runs={} step_pending={} step_target={:?} preparation={} first_picture={:?} \
         capture={:?} transition={:?} unsupported={:?} refusal={:?} mailbox={:?} source={:?}",
        status.phase,
        status.epoch,
        status.tick,
        status.runs_executed,
        status.step_runs_pending,
        status.step_target_runs,
        status.preparation_pending,
        status.first_picture_pending,
        status.capture_hold_pending,
        status.transition_picture_pending,
        status.unsupported_pause,
        status.last_refusal,
        mailbox.stats(),
        port.status(),
    );
}

fn live_returned_title_step_stops_its_clock(
    request: PlayRequest,
    lane: &AudioLane,
    port: &Arc<dyn BgmServicePort>,
) -> io::Result<()> {
    let mailbox = Arc::new(SnapshotMailbox::new(3));
    let mut worker = SimulationWorker::spawn_with_audio(
        request,
        Arc::clone(&mailbox),
        AudioAttachment {
            sender: lane.sender(),
            seek: lane.seeker(),
            retained_title_sound: lane.retained_title_sound(),
        },
        None,
        FirstPicturePolicy::Unobserved,
        MovieBridge::default(),
    );
    worker
        .send(TransportCommand::PrepareInitialPicture)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut prepared_epoch = None;
    let mut admitted_picture = None;
    loop {
        let status = worker.status();
        assert_live_returned_title_wait(
            &status,
            &mailbox,
            port.as_ref(),
            deadline,
            "initial preparation/picture",
        );
        if status.preparation_pending && status.epoch != 0 && prepared_epoch != Some(status.epoch) {
            worker
                .finish_preparation(status.epoch, Ok(()))
                .map_err(|error| io::Error::other(error.to_string()))?;
            prepared_epoch = Some(status.epoch);
        }
        if let Some(tick) = status.first_picture_pending
            && admitted_picture != Some((status.epoch, tick))
        {
            assert_eq!(tick, Tick(0));
            if let Some(first) = mailbox.take_exact_in_epoch(tick, status.epoch) {
                assert_eq!(first.tick(), tick);
                assert_eq!(first.generation(), status.generation);
                assert_eq!(first.snapshot().map.displayed, Some(990));
                drop(first);
                // Explicit PrepareInitialPicture always requires this exact
                // host acknowledgement, including under Unobserved policy.
                // This headless sound fixture admits the observed tick-zero
                // lease; it does not claim GPU painting or execute a Run.
                worker
                    .finish_first_picture(status.epoch, tick, Ok(()))
                    .map_err(|error| io::Error::other(error.to_string()))?;
                admitted_picture = Some((status.epoch, tick));
            }
        }
        if !status.preparation_pending
            && status.first_picture_pending.is_none()
            && admitted_picture == Some((status.epoch, Tick(0)))
        {
            assert_eq!(status.runs_executed, 0);
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    worker
        .send(TransportCommand::Pause)
        .map_err(|error| io::Error::other(error.to_string()))?;
    loop {
        let status = worker.status();
        assert_live_returned_title_wait(&status, &mailbox, port.as_ref(), deadline, "Pause");
        if !status.preparation_pending && port.status()?.frozen {
            assert_eq!(status.runs_executed, 0);
            assert!(status.first_picture_pending.is_none());
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let paused = port.cut()?;
    worker
        .send(TransportCommand::Step(1))
        .map_err(|error| io::Error::other(error.to_string()))?;
    loop {
        let status = worker.status();
        assert_live_returned_title_wait(&status, &mailbox, port.as_ref(), deadline, "Step");
        assert!(status.runs_executed <= 1, "Step executed extra Runs");
        if status.runs_executed == 1 && status.step_runs_pending == 0 {
            let stepped_picture = mailbox
                .take_exact_in_epoch(Tick(1), status.epoch)
                .expect("completed Step must publish its actual tick-one lease");
            assert_eq!(stepped_picture.tick(), Tick(1));
            assert_eq!(stepped_picture.generation(), status.generation);
            drop(stepped_picture);
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let stepped = port.cut()?;
    assert_eq!(stepped.ee_tick, paused.ee_tick + 1);
    // No synthetic driver stop follows Step. The real next Worker-loop pass
    // must preserve paused clock ownership across several 60Hz deadlines.
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        port.cut()?,
        stepped,
        "retained IOP clock kept running after a bounded Step"
    );
    assert_eq!(worker.status().runs_executed, 1);
    assert!(worker.status().unsupported_pause.is_none());
    worker.shutdown();
    drop(mailbox);
    // Retire this one-Run transport probe; the main fixture then launches the
    // ordinary returned title from its real initial flags on the same source.
    let owner = lane.retained_title_sound().unwrap();
    owner.set_driver_activity(true, false)?;
    lane.set_title_sound_paused(false)?;
    Ok(())
}

fn continued_title(
    request: PlayRequest,
    lane: &AudioLane,
    port: &Arc<dyn BgmServicePort>,
    retained_frame: u64,
) -> io::Result<Worker> {
    let mut worker = preparing_worker(719)?;
    worker.release();
    worker.request = request;
    worker.playing = false;
    worker.audio = AudioAttachment {
        sender: lane.sender(),
        seek: lane.seeker(),
        retained_title_sound: lane.retained_title_sound(),
    };
    worker.start();
    let epoch = worker.epoch.load(Ordering::Acquire);
    assert!(
        worker.session.is_some(),
        "{:?}",
        worker.status.lock().unwrap().phase
    );
    worker.finish_preparation(epoch, Ok(()));
    assert!(
        worker.bgm.is_none(),
        "returned visual title must use the shared source"
    );
    assert!(worker.apply(TransportCommand::Play));
    let mut pad = Ps2PadState::default();
    let mut confirmed = false;
    let mut resumed = false;
    for _ in 0..600 {
        let session = worker.session.as_mut().unwrap();
        title_input(session, &mut pad, &mut confirmed);
        worker.execute_one();
        let snapshot = cut(port.as_ref())?;
        if let Some(current) = snapshot.work.current.as_ref() {
            assert_eq!(current.descriptor.music, 23);
            // Pause saves the producer before its outgoing fade. Resume may
            // recreate the ring, but it must restore the saved SAC position.
            assert!(
                current.checkpoint.next_frame >= retained_frame,
                "Cancel restarted SAC: {} before retained {retained_frame}",
                current.checkpoint.next_frame
            );
            resumed = true;
        }
        let tick = worker.session.as_ref().unwrap().tick();
        drop(worker.mailbox.take_exact_in_epoch(tick, epoch));
        assert!(
            !worker.strict_paused,
            "{:?}",
            worker.status.lock().unwrap().phase
        );
        if worker.session.as_ref().unwrap().state() == SessionState::Completed {
            assert!(confirmed && resumed);
            return Ok(worker);
        }
        std::thread::sleep(CADENCE);
    }
    Err(io::Error::other(
        "returned title did not reach a second Continue",
    ))
}

#[test]
#[ignore = "requires original USA source; active SAC, real title/menu and simulated audio endpoint"]
fn native_active_title_sound_survives_continue_cancel_continue_handoffs() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("set LYCORIS_USA_ISO to original USA source"))?;
    let (mut assets, build, _) = lycoris_session_assets::SourceAssets::open(&path)?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    let port = assets
        .bgm_service_port()?
        .ok_or_else(|| io::Error::other("no native source"))?;
    let cold = port.freeze(BgmBarrierKind::Checkpoint)?;
    assert!(
        cold.control.sound.is_some(),
        "source KEEP0 must be resident"
    );
    port.restore(cold.clone(), 1)?;
    port.resume(cold.cut)?;
    drop(assets);
    let (mut audio, link) = lane()?;
    let original_sender = audio.sender().unwrap();
    let request = title_request(&path, None);
    let (mut completed, flags) =
        spawn_completed_title(request, Arc::clone(&port), original_sender, audio.seeker())?;
    let before = cut(port.as_ref())?;
    assert_eq!(before.control.current_music(), Some(23));
    let original_source = before.work.current.as_ref().expect("active title SAC");
    let identity = original_source.descriptor.identity.clone();
    assert!(original_source.checkpoint.next_frame > 0);
    let generation = port.status()?.session_generation;

    let owner = completed.take_title_sound()?.expect("native title owner");
    assert!(
        completed.thread.is_none(),
        "public handoff must join the old worker"
    );
    assert!(Arc::ptr_eq(&owner.port()?, &port));
    drop(completed);
    audio.retain_title_sound(Some(owner.clone()));
    audio.continue_from_next_tick()?;
    retained_title_host_gap(&audio, &link, port.as_ref())?;
    let bank = audio.published_bgm_bank()?;
    assert_eq!(bank, Some(0));

    let directory = std::env::temp_dir().join(format!(
        "lycoris-retained-title-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos()
    ));
    std::fs::create_dir(&directory)?;
    let mut menu = TitleLoadMenu::open(&path, SaveStore::new(&directory))?;
    menu.attach_retained_audio(audio, bank);
    menu_settle(&mut menu)?;
    // Keep the native driver's wall clock active. It must make progress when
    // no menu Run is due and keep its original EE tick at that hold.
    let hold = port.cut()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while port.cut()?.accepted_credit <= hold.accepted_credit {
        assert!(
            Instant::now() < deadline,
            "retained host driver stopped at handoff"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(port.cut()?.ee_tick, hold.ee_tick);

    menu.set_paused(true)?;
    let paused = port.cut()?;
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(
        port.cut()?,
        paused,
        "transport Pause must stop native credits"
    );
    menu.set_paused(false)?;
    for _ in 0..100 {
        assert!(menu.tick()?.is_none());
        std::thread::sleep(CADENCE);
    }
    let menu_cut = cut(port.as_ref())?;
    assert_eq!(
        menu_cut.control.current_music(),
        None,
        "native menu pause did not finish"
    );
    let retained = menu_cut
        .work
        .retained
        .as_ref()
        .expect("Pause must retain SAC producer");
    assert_eq!(retained.descriptor.identity, identity);
    let retained_frame = retained.producer.next_frame;
    assert!(retained_frame > 0);
    menu_cancel(&mut menu)?;
    assert!(
        !link.stats().closed,
        "Cancel closed the shared publication stream"
    );
    let mut audio = menu
        .take_return_audio()?
        .expect("Cancel retained the original lane");
    drop(menu);
    assert!(Arc::ptr_eq(
        &audio.retained_title_sound().unwrap().port()?,
        &port
    ));
    live_returned_title_step_stops_its_clock(title_request(&path, Some(flags)), &audio, &port)?;
    let mut returning = continued_title(
        title_request(&path, Some(flags)),
        &audio,
        &port,
        retained_frame,
    )?;
    let owner_again = returning
        .retain_title_sound()?
        .expect("second Continue retained its owner");
    assert!(Arc::ptr_eq(&owner_again.port()?, &port));
    returning.release();
    drop(returning);
    audio.retain_title_sound(Some(owner_again.clone()));
    audio.continue_from_next_tick()?;
    retained_title_host_gap(&audio, &link, port.as_ref())?;
    let bank = audio.published_bgm_bank()?;
    assert_eq!(bank, Some(0));
    let mut second = TitleLoadMenu::open(&path, SaveStore::new(&directory))?;
    second.attach_retained_audio(audio, bank);
    menu_settle(&mut second)?;
    assert_eq!(port.status()?.session_generation, generation);
    assert!(port.cut()?.ee_tick > before.cut.ee_tick);
    assert!(port.cut()?.accepted_credit > menu_cut.cut.accepted_credit);
    assert!(!link.stats().closed);

    // Exercise the same lane completion boundary as a successful Load. The
    // fixture does not need to fabricate a valid persistent field save.
    let mut audio = second.take_return_audio()?.unwrap();
    drop(second);
    audio.complete();
    assert!(link.stats().closed);
    assert!(owner.port().is_err() && owner_again.port().is_err());
    let stopped = port.cut()?;
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(
        port.cut()?,
        stopped,
        "completion must join the native producer"
    );
    audio.finish();
    let report = audio.test_service_report().expect("real consumer report");
    assert_ne!(report.state, ServiceState::Failed, "{:?}", report.notes);
    assert!(report.ticks.iter().any(|tick| tick.mix_peak > 0));
    let consumer = report
        .final_bgm_consumer
        .as_ref()
        .expect("native dispatch retained");
    assert_eq!(consumer.attachment, generation);
    assert!(consumer.consumed_source_frames > 0);
    assert!(consumer.overrun.is_none(), "{:?}", consumer.overrun);
    assert_eq!(report.diagnostics.stale_batches_refused, 0);
    assert_eq!(report.diagnostics.stale_requests_refused, 0);
    drop(audio);
    std::fs::remove_dir(directory)?;
    Ok(())
}
