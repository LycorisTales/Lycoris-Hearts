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
fn picture_fault_keeps_the_commit_and_failed_picture_revokes_it() -> io::Result<()> {
    let (mut worker, publication) = live_motor_worker(56)?;
    worker.apply_accuracy_fault(
        56,
        lycoris_engine::accuracy::UnsupportedBehavior::new(
            "RP01",
            "constructed current-epoch picture refusal",
            publication.completed_tick.0,
        ),
    );
    // An omitted picture output never stops play, so the eligible pair stays.
    assert!(!worker.halted);
    assert!(worker.committed_motor.is_some());
    assert_eq!(
        worker.status.lock().unwrap().motor_publication,
        Some(publication)
    );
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
