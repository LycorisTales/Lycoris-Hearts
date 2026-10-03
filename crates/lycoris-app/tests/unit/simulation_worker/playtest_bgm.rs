//! Native Worker lifecycle coverage without a physical audio endpoint or GPU.
//! The preparation test uses a clearly synthetic host program plus an actual
//! qualified USA music6 admission. The portable test uses the ordinary source
//! map163 initializer and retains its executed FreshR1 seed provenance.
use super::*;
use crate::lycostate::LycoState;
use lycoris_core::{GameBuild, sha256::Sha256};
use lycoris_engine::{
    bgm_service::{BgmServiceCut, BgmServicePort},
    bgm_source::BgmPreparedAdmission,
    flags::EventFlags,
    game_state::SeedSource,
    rng::EngineRandom,
    session::{EventEntry, LAYOUT_VERSION, PreparedEvent, PreparedIdentity, SessionOptions},
    world::EventAssets,
};
use lycoris_session_assets::SourceAssets;
use std::{
    io,
    path::PathBuf,
    sync::{Condvar, Mutex},
    thread,
};

const MUSIC_HASH: &str = "17e1b2a9093e1a4e198e2c08ad254d1dc6a0110a53ec80a590b079f93c3b3cee";
const WAIT_LIMIT: Duration = Duration::from_secs(5);

fn game_path() -> io::Result<PathBuf> {
    std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other("set LYCORIS_USA_ISO or LYCORIS_GAME_PATH to the original USA source")
        })
}

fn wait_for_credit(port: &Arc<dyn BgmServicePort>, minimum: u64) -> io::Result<BgmServiceCut> {
    let deadline = Instant::now() + WAIT_LIMIT;
    loop {
        let status = port.status()?;
        if let Some(failure) = &status.failure {
            return Err(io::Error::other(failure.clone()));
        }
        if status.cut.accepted_credit >= minimum {
            return Ok(status.cut);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("native Worker never admitted credit {minimum}: {status:?}"),
            ));
        }
        thread::sleep(Duration::from_millis(1));
    }
}

#[derive(Default)]
struct GateState {
    entered: bool,
    released: bool,
}

#[derive(Default)]
struct PreparationGate {
    state: Mutex<GateState>,
    changed: Condvar,
}

impl PreparationGate {
    fn arm(&self) {
        *self.state.lock().unwrap() = GateState::default();
    }
    fn entered(&self) -> bool {
        self.state.lock().unwrap().entered
    }
    fn release(&self) {
        self.state.lock().unwrap().released = true;
        self.changed.notify_all();
    }
    fn wait_until_entered(&self) -> io::Result<()> {
        let deadline = Instant::now() + WAIT_LIMIT;
        let mut state = self.state.lock().unwrap();
        while !state.entered {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::other("native preparation was never requested"));
            }
            state = self.changed.wait_timeout(state, left).unwrap().0;
        }
        Ok(())
    }
    fn prepare(&self) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.released {
            return Ok(());
        }
        state.entered = true;
        self.changed.notify_all();
        let deadline = Instant::now() + WAIT_LIMIT;
        while !state.released {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::other(
                    "controlled source preparation was not released",
                ));
            }
            state = self.changed.wait_timeout(state, left).unwrap().0;
        }
        Ok(())
    }
}

struct PreparationAssets {
    port: Arc<dyn BgmServicePort>,
    admission: BgmPreparedAdmission,
    gate: Arc<PreparationGate>,
}

impl EventAssets for PreparationAssets {
    fn bgm_service_port(&mut self) -> io::Result<Option<Arc<dyn BgmServicePort>>> {
        Ok(Some(Arc::clone(&self.port)))
    }
    fn prepare_bgm_source(&mut self, music: u32) -> io::Result<Option<BgmPreparedAdmission>> {
        assert_eq!(music, 6);
        self.gate.prepare()?;
        Ok(Some(self.admission.clone()))
    }
}

fn preparation_worker() -> io::Result<(Worker, Arc<dyn BgmServicePort>, Arc<PreparationGate>)> {
    let (mut assets, build, _) = SourceAssets::open(&game_path()?)?;
    assert_eq!(build, GameBuild::Usa);
    let port = assets
        .bgm_service_port()?
        .ok_or_else(|| io::Error::other("actual USA has no qualified music service"))?;
    let admission = assets
        .prepare_bgm_source(6)?
        .ok_or_else(|| io::Error::other("actual music6 admission is missing"))?;
    admission.validate()?;
    assert_eq!(admission.descriptor.disk, 47);
    assert_eq!(Sha256::digest_hex(admission.work.input()), MUSIC_HASH);
    drop(assets);
    let gate = Arc::new(PreparationGate::default());
    // Actual map163 Set/Play operands in an explicitly synthetic host test
    // program. This program never supplies a portable story/state identity.
    let payload: Vec<u8> = [
        0x0144_5645u32,
        0,
        0,
        0x8000_0270,
        u32::from_le_bytes([6, 0, 168, 97]),
        30,
        0x8000_0071,
    ]
    .into_iter()
    .chain(std::iter::repeat_n(0x0f, 80))
    .flat_map(u32::to_le_bytes)
    .collect();
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "native-bgm-host-lifecycle-synthetic-program".into(),
            build,
            semantic_version: "test",
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload: payload.into(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: Vec::new(),
    };
    let options = SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(7));
    let session = PlaybackSession::start(
        prepared,
        Box::new(PreparationAssets {
            port: Arc::clone(&port),
            admission,
            gate: Arc::clone(&gate),
        }),
        options,
    )?;
    let mut worker = preparing_worker(701)?;
    worker.session = Some(session);
    worker.bgm = Some(NativeBgm::attach(Arc::clone(&port), None, None)?);
    worker.awaiting_preparation = None;
    worker.status.lock().unwrap().preparation_pending = false;
    Ok((worker, port, gate))
}

#[test]
#[ignore = "requires original USA source; production host lifecycle with qualified music6"]
fn native_worker_preparation_pause_capture_and_failed_seek_own_the_service_cut() -> io::Result<()> {
    let (mut worker, port, gate) = preparation_worker()?;
    let observed_port = Arc::clone(&port);
    let observed_gate = Arc::clone(&gate);
    let observer = thread::spawn(move || {
        let result = (|| -> io::Result<_> {
            observed_gate.wait_until_entered()?;
            let before = observed_port.status()?;
            assert!(
                !before.frozen && !before.staged_run,
                "source preparation must precede the Run barrier: {before:?}"
            );
            let after = wait_for_credit(&observed_port, before.cut.accepted_credit + 2)?;
            assert_eq!(
                after.ee_tick, before.cut.ee_tick,
                "no EE Run may occur inside preparation"
            );
            assert!(before.cut.ee_tick > 0);
            Ok((before.cut, after))
        })();
        observed_gate.release();
        result
    });
    for _ in 0..32 {
        assert!(
            worker.execute_one(),
            "host program stopped: {:?}",
            worker.status.lock().unwrap().phase
        );
        if gate.entered() {
            break;
        }
    }
    let (before, after) = observer
        .join()
        .map_err(|_| io::Error::other("preparation observer panicked"))??;
    assert!(after.accepted_credit >= before.accepted_credit + 2);
    assert_eq!(
        port.cut()?.ee_tick,
        before.ee_tick + 1,
        "one normal Run commits after the held preparation"
    );
    let epoch = worker.epoch.load(Ordering::Acquire);
    assert!(worker.apply(TransportCommand::Pause));
    let paused = port.cut()?;
    assert!(port.status()?.frozen);
    thread::sleep(Duration::from_millis(40));
    assert_eq!(
        port.cut()?,
        paused,
        "debug Pause must freeze the independent IOP owner"
    );
    let (reply, result) = sync_channel(1);
    worker.capture_lycostate(reply);
    let saved = result
        .recv()
        .map_err(io::Error::other)?
        .map_err(io::Error::other)?;
    assert_eq!(saved.target_tick, paused.ee_tick);
    assert_eq!(
        worker.status.lock().unwrap().last_digest,
        saved.target_digest
    );
    thread::sleep(Duration::from_millis(40));
    assert_eq!(port.cut()?, paused, "checked F8 capture must remain frozen");
    worker.finish_first_picture(epoch, Tick(saved.target_tick), Ok(()));
    assert!(worker.apply(TransportCommand::Play));
    assert!(!worker.bgm_frozen_for_host);
    assert_eq!(
        port.cut()?,
        paused,
        "resuming a cut must grant no instantaneous IOP credit"
    );
    while worker.session.as_ref().unwrap().tick().0 < saved.target_tick + 2 {
        assert!(worker.execute_one());
    }
    let prior_tick = worker.session.as_ref().unwrap().tick();
    let prior_attachment = worker.session.as_ref().unwrap().bgm_attachment();
    gate.arm();
    let cancel = Arc::clone(&worker.cancel_seek);
    let cancel_gate = Arc::clone(&gate);
    let canceller = thread::spawn(move || {
        let result = cancel_gate.wait_until_entered();
        if result.is_ok() {
            cancel.store(true, Ordering::Release);
        }
        cancel_gate.release();
        result
    });
    worker.seek(Tick(prior_tick.0 - 1));
    canceller
        .join()
        .map_err(|_| io::Error::other("seek canceller panicked"))??;
    assert_eq!(worker.session.as_ref().unwrap().tick(), prior_tick);
    assert!(worker.session.as_ref().unwrap().bgm_attachment() > prior_attachment + 1);
    assert!(worker.bgm.as_ref().unwrap().bridge.is_reconstructing());
    assert!(!worker.playing);
    assert_eq!(worker.step_budget, 0);
    assert!(matches!(
        worker.status.lock().unwrap().phase,
        PlaybackPhase::Paused
    ));
    let failed = port.cut()?;
    assert!(worker.apply(TransportCommand::Play));
    assert!(worker.apply(TransportCommand::Step(2)));
    assert!(!worker.playing && worker.step_budget == 0);
    assert_eq!(
        port.cut()?,
        failed,
        "failed canonical reconstruction cannot admit transport work"
    );
    assert!(
        worker
            .settings_music(worker.epoch.load(Ordering::Acquire))
            .is_err()
    );
    worker.seek(Tick(prior_tick.0 - 1));
    assert!(
        !worker.bgm.as_ref().unwrap().bridge.is_reconstructing(),
        "a complete later canonical seek must clear the failed prefix guard"
    );
    assert!(worker.apply(TransportCommand::Play));
    worker.release();
    Ok(())
}

fn field_request() -> io::Result<PlayRequest> {
    let path = game_path()?;
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    let seed = crate::game::verification_field_seed(&mut assets, SeedSource::FreshR1, 163, 1)?;
    let mut request = play_request(false);
    request.game_path = path;
    request.file = 163;
    request.script = 0;
    request.mode = 3;
    request.seed = 17;
    request.fast_seed = Some(17);
    request.current_character = 1;
    request.witness = None;
    request.player_attached = true;
    request.preload_trigger_map = false;
    request.starting_map = Some(163);
    request.field_entry = Some(SeedSource::FreshR1);
    request.session_seed = Some(seed);
    Ok(request)
}

fn unstarted_field_worker(
    request: PlayRequest,
    transcript: Option<ReplayTranscript>,
) -> io::Result<Worker> {
    let mut worker = preparing_worker(703)?;
    worker.session = None;
    worker.request = request;
    worker.playing = false;
    worker.awaiting_preparation = None;
    worker.restore_transcript = transcript;
    Ok(worker)
}

#[test]
#[ignore = "requires original USA source and LYCORIS_APP_TEST_OUTPUT; portable Worker Held0 acceptance"]
fn native_worker_cold_tick_zero_preserves_the_prearmed_held_source_head() -> io::Result<()> {
    let request = field_request()?;
    let mut warm = unstarted_field_worker(request.clone(), None)?;
    warm.start();
    assert!(
        warm.session.is_some(),
        "{:?}",
        warm.status.lock().unwrap().phase
    );
    let epoch = warm.epoch.load(Ordering::Acquire);
    warm.finish_preparation(epoch, Ok(()));
    let port = warm.session.as_ref().unwrap().bgm_service_port().unwrap();
    assert_eq!(port.cut()?.accepted_credit, 0);
    warm.bgm.as_ref().unwrap().set_held(true);
    wait_for_credit(&port, 2)?;
    assert!(warm.apply(TransportCommand::Pause));
    let held_cut = port.cut()?;
    assert_eq!(held_cut.ee_tick, 0);
    let (reply, result) = sync_channel(1);
    warm.capture_lycostate(reply);
    let transcript = result
        .recv()
        .map_err(io::Error::other)?
        .map_err(io::Error::other)?;
    assert_eq!(transcript.target_tick, 0);
    assert!(!transcript.bgm_credits.is_empty());
    let state = LycoState::capture(
        &request,
        transcript.clone(),
        serde_json::json!({
            "fixture": "actual map163 FreshR1 authored stand1; explicit headless initial held scope",
            "physical_audio_endpoint": false, "gpu_picture_acceptance": false,
            "saved_held_credits": held_cut.accepted_credit,
            "historical_wait13_caller_qualified": false,
        }),
    )?;
    let directory = std::env::var_os("LYCORIS_APP_TEST_OUTPUT")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_APP_TEST_OUTPUT is required"))?
        .join(format!("playtest-bgm-worker-{}", std::process::id()));
    std::fs::create_dir_all(&directory)?;
    let path = directory.join("initial-held0.lycostate");
    LycoState::write(&path, &state)?;
    warm.release();
    drop(port);
    let state = LycoState::read(&path)?;
    let (request, build) = state.restore_request(Some(&request.game_path))?;
    assert_eq!(build, GameBuild::Usa);
    assert_eq!(request.field_entry, Some(SeedSource::FreshR1));
    let mut cold = unstarted_field_worker(request, Some(state.transcript()?))?;
    cold.start();
    assert!(
        cold.session.is_some(),
        "{:?}",
        cold.status.lock().unwrap().phase
    );
    let port = cold.session.as_ref().unwrap().bgm_service_port().unwrap();
    assert_eq!(cold.session.as_ref().unwrap().bgm_attachment(), 1);
    assert_eq!(
        port.cut()?,
        held_cut,
        "install_target0 must retain the saved credits before visual admission"
    );
    assert!(cold.bgm.as_ref().unwrap().bridge.is_reconstructing());
    let epoch = cold.epoch.load(Ordering::Acquire);
    cold.finish_preparation(epoch, Ok(()));
    assert!(
        cold.session.is_some(),
        "{:?}",
        cold.status.lock().unwrap().phase
    );
    assert!(!cold.bgm.as_ref().unwrap().bridge.is_reconstructing());
    assert_eq!(
        port.cut()?,
        held_cut,
        "restoring the picture must not rewind Held0"
    );
    assert_eq!(
        cold.status.lock().unwrap().last_digest,
        state.saved_digest()
    );
    let checked = cold
        .session
        .as_mut()
        .unwrap()
        .export_replay_transcript_checked()?;
    assert_eq!(checked.target_digest, state.saved_digest());
    assert_eq!(checked.bgm_credits, transcript.bgm_credits);
    assert!(
        port.peek_batch()?.is_none(),
        "canonical prefix output must be consumed once"
    );
    std::fs::write(
        directory.join("held0-worker-receipt.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "portable_state": path, "saved_tick": state.saved_tick(), "saved_digest": state.saved_digest(),
            "saved_held_credits": held_cut.accepted_credit, "restored_attachment": 1,
            "production_codec": true, "prearmed_install_cut_equal": true,
            "post_picture_cut_equal": true, "canonical_digest_equal": true,
            "physical_audio_endpoint": false, "gpu_picture_acceptance": false,
        }))?,
    )?;
    cold.release();
    Ok(())
}
