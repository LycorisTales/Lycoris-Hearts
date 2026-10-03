//! Host eligibility around actual ordinary Run outcomes. These fixtures have
//! no seeded native config or physical endpoint; a committed zero pair still
//! has to be attributed and revoked exactly like any other logical pair.
use super::*;

fn live_motor_worker(epoch: u64) -> io::Result<(Worker, MotorPublication)> {
    let mut worker = preparing_worker(epoch)?;
    worker.finish_preparation(epoch, Ok(()));
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    assert!(worker.execute_one());
    let publication = worker
        .status
        .lock()
        .unwrap()
        .motor_publication
        .expect("a paced successful ordinary Run must publish its eligible pair");
    let session = worker.session.as_ref().unwrap();
    assert_eq!(publication.generation, session.generation());
    assert_eq!(publication.epoch, epoch);
    assert_eq!(publication.completed_tick, session.tick());
    assert_eq!(publication.pair, session.world().committed_vibration_pair());
    assert!(publication.eligible);
    assert_eq!(worker.status.lock().unwrap().native_vibration, None);
    Ok((worker, publication))
}

#[test]
fn paced_commit_pause_and_same_tick_resume_keep_the_actual_boundary() -> io::Result<()> {
    let (mut worker, publication) = live_motor_worker(51)?;
    let before = worker.session.as_ref().unwrap().export_replay_transcript();
    assert!(worker.apply(TransportCommand::Pause));
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    assert_eq!(
        worker.session.as_ref().unwrap().tick(),
        publication.completed_tick
    );
    assert!(worker.apply(TransportCommand::Play));
    assert_eq!(
        worker.status.lock().unwrap().motor_publication,
        Some(publication)
    );
    assert_eq!(
        worker.session.as_ref().unwrap().export_replay_transcript(),
        before
    );
    Ok(())
}

#[test]
fn picture_and_preparation_gates_need_the_matching_ack_without_a_new_run() -> io::Result<()> {
    let (mut worker, publication) = live_motor_worker(52)?;
    let tick = publication.completed_tick;
    let before = worker.session.as_ref().unwrap().export_replay_transcript();

    worker.awaiting_first_picture = Some((52, tick));
    worker.update(|status| status.first_picture_pending = Some(tick));
    worker.refresh_motor_publication();
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    worker.finish_first_picture(51, tick, Ok(()));
    worker.finish_first_picture(52, Tick(tick.0 + 1), Ok(()));
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    worker.finish_first_picture(52, tick, Ok(()));
    assert_eq!(
        worker.status.lock().unwrap().motor_publication,
        Some(publication)
    );

    worker.awaiting_capture = Some((52, tick));
    worker.update(|status| status.capture_hold_pending = Some(tick));
    worker.refresh_motor_publication();
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    worker.release_capture_hold(51, tick, true);
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    worker.release_capture_hold(52, tick, true);
    assert_eq!(
        worker.status.lock().unwrap().motor_publication,
        Some(publication)
    );

    worker.awaiting_transition_picture = Some((52, tick, TransitionPicture::OpaqueFade));
    worker.update(|status| {
        status.transition_picture_pending = Some((tick, TransitionPicture::OpaqueFade));
    });
    worker.refresh_motor_publication();
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    worker.finish_transition_picture(51, tick, Ok(()));
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    worker.finish_transition_picture(52, tick, Ok(()));
    assert_eq!(
        worker.status.lock().unwrap().motor_publication,
        Some(publication)
    );

    worker.awaiting_preparation = Some(52);
    worker.update(|status| status.preparation_pending = true);
    worker.set_phase(PlaybackPhase::Preparing);
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    worker.finish_preparation(51, Ok(()));
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    worker.finish_preparation(52, Ok(()));
    assert_eq!(
        worker.status.lock().unwrap().motor_publication,
        Some(publication)
    );
    assert_eq!(
        worker.session.as_ref().unwrap().export_replay_transcript(),
        before
    );
    Ok(())
}

#[test]
fn state_capture_mutes_until_the_saved_picture_is_painted_and_play_resumes() -> io::Result<()> {
    let (mut worker, publication) = live_motor_worker(53)?;
    let (reply, receiver) = sync_channel(1);
    worker.capture_lycostate(reply);
    let saved = receiver
        .recv()
        .map_err(|error| io::Error::other(error.to_string()))?
        .map_err(io::Error::other)?;
    assert_eq!(saved.target_tick, publication.completed_tick.0);
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    assert!(worker.apply(TransportCommand::Play));
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    worker.finish_first_picture(52, publication.completed_tick, Ok(()));
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    worker.finish_first_picture(53, publication.completed_tick, Ok(()));
    assert_eq!(
        worker.status.lock().unwrap().motor_publication,
        Some(publication)
    );
    assert_eq!(
        worker.session.as_ref().unwrap().tick(),
        publication.completed_tick
    );
    Ok(())
}

#[test]
fn unpaced_boundary_and_paused_step_keep_motors_ineligible() -> io::Result<()> {
    let mut worker = preparing_worker(54)?;
    worker.fast_forward = Some(2);
    worker.finish_preparation(54, Ok(()));
    assert!(worker.execute_one());
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    assert!(worker.execute_one());
    assert_eq!(worker.fast_forward_remaining(), 0);
    worker.refresh_motor_publication();
    assert!(
        worker.status.lock().unwrap().motor_publication.is_none(),
        "finishing the unpaced span does not relabel its final result as paced"
    );
    assert!(worker.execute_one());
    assert_eq!(
        worker
            .status
            .lock()
            .unwrap()
            .motor_publication
            .unwrap()
            .completed_tick,
        Tick(3)
    );

    assert!(worker.apply(TransportCommand::Step(1)));
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    assert!(worker.execute_one());
    assert_eq!(worker.session.as_ref().unwrap().tick(), Tick(4));
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    assert!(worker.apply(TransportCommand::Play));
    let resumed = worker.status.lock().unwrap().motor_publication.unwrap();
    assert_eq!(resumed.completed_tick, Tick(4));
    assert_eq!(
        resumed.pair,
        worker
            .session
            .as_ref()
            .unwrap()
            .world()
            .committed_vibration_pair()
    );
    Ok(())
}

#[test]
fn silent_seek_and_runtime_retirement_cannot_republish_an_old_pair() -> io::Result<()> {
    let (mut worker, old) = live_motor_worker(55)?;
    assert!(worker.execute_one());
    assert!(worker.execute_one());
    worker.seek(Tick(1));
    let new_epoch = worker.epoch.load(Ordering::Acquire);
    assert!(new_epoch > old.epoch);
    assert_eq!(worker.session.as_ref().unwrap().tick(), Tick(1));
    assert!(worker.committed_motor.is_none());
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    assert!(worker.apply(TransportCommand::Play));
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    assert!(worker.execute_one());
    let fresh = worker.status.lock().unwrap().motor_publication.unwrap();
    assert_eq!(fresh.epoch, new_epoch);
    assert_eq!(fresh.completed_tick, Tick(2));

    worker.epoch.store(new_epoch + 1, Ordering::Release);
    worker.refresh_motor_publication();
    assert!(
        worker.status.lock().unwrap().motor_publication.is_none(),
        "a retained commit cannot cross the host runtime epoch"
    );
    worker.release();
    assert!(worker.committed_motor.is_none());
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    assert_eq!(worker.status.lock().unwrap().native_vibration, None);
    Ok(())
}

#[test]
fn strict_fault_and_failed_picture_revoke_the_last_eligible_commit() -> io::Result<()> {
    let (mut worker, publication) = live_motor_worker(56)?;
    worker.apply_accuracy_fault(
        56,
        lycoris_engine::accuracy::UnsupportedBehavior::new(
            "RP01",
            "constructed current-epoch picture refusal",
            publication.completed_tick.0,
        ),
    );
    assert!(worker.strict_paused);
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    assert!(worker.apply(TransportCommand::Play));
    assert!(worker.status.lock().unwrap().motor_publication.is_none());
    assert!(worker.apply(TransportCommand::Stop));
    assert!(worker.committed_motor.is_none());

    let (mut failed, publication) = live_motor_worker(57)?;
    failed.awaiting_first_picture = Some((57, publication.completed_tick));
    failed.refresh_motor_publication();
    failed.finish_first_picture(
        57,
        publication.completed_tick,
        Err("constructed GPU refusal".into()),
    );
    assert!(failed.session.is_none());
    assert!(failed.committed_motor.is_none());
    assert!(failed.status.lock().unwrap().motor_publication.is_none());
    assert!(matches!(
        failed.status.lock().unwrap().phase,
        PlaybackPhase::Failed { .. }
    ));
    Ok(())
}

#[test]
fn completed_and_tick_limited_runs_cannot_leave_an_eligible_motor_result() -> io::Result<()> {
    let (mut limited, _) = live_motor_worker(58)?;
    limited.request.ticks = Some(2);
    assert!(!limited.execute_one());
    assert_eq!(limited.session.as_ref().unwrap().tick(), Tick(2));
    assert!(limited.status.lock().unwrap().motor_publication.is_none());
    assert!(matches!(
        limited.status.lock().unwrap().phase,
        PlaybackPhase::Paused
    ));

    let mut completed = preparing_worker_with_end(59, true)?;
    completed.finish_preparation(59, Ok(()));
    for _ in 0..64 {
        if !completed.execute_one() {
            break;
        }
    }
    assert!(matches!(
        completed.status.lock().unwrap().phase,
        PlaybackPhase::Completed
    ));
    assert!(completed.status.lock().unwrap().motor_publication.is_none());
    Ok(())
}
