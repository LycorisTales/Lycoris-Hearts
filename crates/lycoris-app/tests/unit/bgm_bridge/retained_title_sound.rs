use super::*;
use lycoris_audio::{
    playback_service::{AudioRequestSource, session_publication_channel},
    timeline::AudioTimeline,
};
use lycoris_engine::{
    bgm_service::BgmDispatch,
    world::{
        EventAssets,
        audio::{AudioPublication, AudioRequestKind, AudioRequestRecord, SeParams},
    },
};

#[test]
#[ignore = "requires original USA source; consumes actual native KEEP0 sound PCM"]
fn retained_native_title_menu_and_return_consume_keepse_without_legacy_downgrade() -> io::Result<()>
{
    let path = std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .ok_or_else(|| io::Error::other("set LYCORIS_USA_ISO to the original USA source"))?;
    let (mut assets, build, _) =
        lycoris_session_assets::SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    let port = assets
        .bgm_service_port()?
        .ok_or_else(|| io::Error::other("actual USA has no native sound service"))?;
    let cold = port.freeze(BgmBarrierKind::Checkpoint)?;
    assert!(
        cold.control.sound.is_some(),
        "KEEP0 must be resident in the source owner"
    );
    port.restore(cold.clone(), 1)?;
    port.resume(cold.cut)?;
    drop(assets);

    let (sender, mut source, _) = session_publication_channel(1);
    let owner =
        RetainedTitleSound::new(NativeBgm::attach(Arc::clone(&port), Some(sender), None)?, 0)?;
    // This regression provides explicit ordinary 60 Hz credits without host
    // timing. Driver/held-credit admission has its separate existing tests.
    owner.set_driver_activity(false, false)?;
    let returning_title = owner.clone();
    assert!(Arc::ptr_eq(&owner.0, &returning_title.0));
    let mut consumer = AudioTimeline::engine_default().map_err(io::Error::other)?;
    let banks = lycoris_audio::bank::SeBankSet::default();
    let mut pcm = vec![0i16; 1600];
    let mut sounding = false;
    for ordinal in 1..=48u64 {
        // Menu tick0 and the returning visual title's tick1 are new local
        // clocks. The retained source and physical sequence must not restart.
        let local_tick = if ordinal < 24 {
            ordinal - 1
        } else {
            ordinal - 23
        };
        let mut kinds = Vec::new();
        if ordinal == 1 {
            kinds.push(AudioRequestKind::BgmPause { bank: 0, fade: 60 });
        }
        if matches!(ordinal, 1 | 18 | 32) {
            kinds.push(AudioRequestKind::SePlay {
                bank: 0,
                id: if ordinal == 18 { 2 } else { 1 },
                packed: 0,
                positional: false,
                spatial: None,
                params: SeParams {
                    p5: 0,
                    p6: 112,
                    p7: 64,
                    p8: 0,
                },
            });
        }
        if ordinal == 18 {
            kinds.push(AudioRequestKind::BgmPlay { bank: 0 });
        }
        let publication = AudioPublication {
            tick: local_tick,
            generation: 0,
            sync: 1.0,
            requests: kinds
                .into_iter()
                .enumerate()
                .map(|(order, kind)| AudioRequestRecord {
                    tick: local_tick,
                    generation: 0,
                    order,
                    kind,
                })
                .collect(),
            ..Default::default()
        };
        if ordinal == 16 {
            owner.set_paused(true)?;
            let cut = port.cut()?;
            assert!(port.held_credit(cut.ee_tick)?.is_none());
            assert!(owner.publish(&publication, None, Vec::new(), None).is_err());
            assert_eq!(port.cut()?, cut);
            owner.set_paused(false)?;
            let state = owner.0.lock().unwrap();
            let control = state
                .native
                .as_ref()
                .unwrap()
                .driver
                .control
                .0
                .lock()
                .unwrap();
            assert!(
                !control.running && !control.held,
                "Step thaw cannot start the continuous clock"
            );
        }
        let current = if ordinal < 24 {
            &owner
        } else {
            &returning_title
        };
        current.publish(&publication, None, Vec::new(), None)?;
        let batch = source
            .next_tick()
            .ok_or_else(|| io::Error::other("native publication absent"))?;
        assert_eq!(batch.tick, ordinal);
        let BgmDispatch::NativeCommitted(committed) = &batch.bgm_dispatch else {
            panic!("menu or returning title downgraded the owned native service");
        };
        assert_eq!(committed.session_generation, 1);
        assert_eq!(committed.service_serial, ordinal);
        let sound = committed.sound_output.as_ref().unwrap();
        assert_eq!(sound.iop_frame, ordinal);
        assert_eq!(sound.pcm.len(), 800);
        assert_eq!(port.cut()?.accepted_credit, ordinal);
        consumer.submit_bgm_dispatch(&batch.bgm_dispatch, 1)?;
        assert!(consumer.native_sound_delivery());
        consumer.submit_tick_state(batch.tick, batch.sync_count, batch.pause);
        consumer.render_tick(&banks, &mut pcm)?;
        sounding |= pcm.iter().any(|sample| *sample != 0);
    }
    assert!(
        sounding,
        "actual KEEP0 confirm/cancel requests must reach native PCM consumption"
    );
    assert!(
        consumer
            .submit_bgm_dispatch(&BgmDispatch::LegacyRequests, 1)
            .is_err()
    );
    owner.stop()?;
    let cut = port.cut()?;
    assert!(
        returning_title
            .publish(
                &AudioPublication {
                    sync: 1.0,
                    ..Default::default()
                },
                None,
                Vec::new(),
                None
            )
            .is_err()
    );
    assert_eq!(port.cut()?, cut);
    Ok(())
}

#[test]
#[ignore = "requires original USA source; tests native paused predecessor admission"]
fn retained_title_step_preserves_paused_predecessor_and_disables_continuous_credits()
-> io::Result<()> {
    let path = std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .ok_or_else(|| io::Error::other("set LYCORIS_USA_ISO to the original USA source"))?;
    let (mut assets, build, _) =
        lycoris_session_assets::SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    let port = assets.bgm_service_port()?.unwrap();
    let cold = port.freeze(BgmBarrierKind::Checkpoint)?;
    port.restore(cold.clone(), 1)?;
    port.resume(cold.cut)?;
    drop(assets);

    let (sender, mut source, _) = session_publication_channel(1);
    let bridge = Arc::new(BgmBridge {
        port: Arc::clone(&port),
        sender: Some(sender),
        audio: None,
        delivery: Mutex::new(DeliveryState::default()),
    });
    // Exercise the driver's actual admission predicate without wall timing.
    // The source and physical native consumer remain the real implementations.
    let control = Arc::new((Mutex::new(DriverControl::default()), Condvar::new()));
    let owner = RetainedTitleSound::new(
        NativeBgm {
            bridge: Arc::clone(&bridge),
            driver: BgmHostDriver {
                control: Arc::clone(&control),
                thread: None,
            },
        },
        0,
    )?;
    owner.set_driver_activity(false, false)?;
    let held_cut = port.held_credit(cold.cut.ee_tick)?.unwrap();
    let predecessor = port.peek_batch()?.unwrap();
    let (receipt, complete) = std::sync::mpsc::channel();
    bridge.delivery.lock().unwrap().pending = Some(PendingDelivery {
        batch: predecessor.clone(),
        completion: complete,
        wait: DeliveryWait::new(Instant::now(), true),
    });

    owner.set_paused(true)?;
    owner.set_paused(false)?;
    let revision = {
        let state = control.0.lock().unwrap();
        assert!(
            !state.running && !state.held,
            "Step thaw must preserve paused driver eligibility"
        );
        state.revision
    };
    assert_eq!(
        admit_held_credit(bridge.as_ref(), &control, revision, held_cut.ee_tick)?,
        None
    );
    let publication = AudioPublication {
        tick: 1,
        sync: 1.0,
        ..Default::default()
    };
    // The held predecessor has no consumer receipt yet. The committed source
    // is frozen during this fence, so flush_prior returns WouldBlock after its
    // bounded wait. The normal batch must still be published exactly once.
    owner.publish(&publication, None, Vec::new(), None)?;
    let normal = source.next_tick().unwrap();
    let BgmDispatch::NativeCommitted(committed) = &normal.bgm_dispatch else {
        panic!("paused Step lost its native ordinary publication");
    };
    assert_eq!(committed.service_serial, predecessor.service_serial + 1);
    assert_eq!(port.cut()?.accepted_credit, held_cut.accepted_credit + 1);
    {
        let delivery = bridge.delivery.lock().unwrap();
        assert_eq!(
            delivery.pending.as_ref().unwrap().batch.service_serial,
            predecessor.service_serial
        );
        assert!(delivery.detached.is_none());
        assert!(owner.0.lock().unwrap().failure.is_none());
    }
    let after = port.cut()?;
    assert_eq!(
        admit_held_credit(bridge.as_ref(), &control, revision, after.ee_tick)?,
        None
    );
    assert_eq!(port.cut()?, after);

    let mut consumer = AudioTimeline::engine_default().map_err(io::Error::other)?;
    let admitted = consumer.commit_bgm(&predecessor, 1)?;
    assert_eq!(admitted.disposition, BgmDeliveryDisposition::Accepted);
    receipt.send(Ok(admitted)).map_err(io::Error::other)?;
    bridge.pump_delivery()?;
    assert!(bridge.delivery.lock().unwrap().pending.is_none());
    assert!(port.peek_batch()?.is_none());
    consumer.submit_bgm_dispatch(&normal.bgm_dispatch, 1)?;
    assert!(consumer.native_sound_delivery());
    let banks = lycoris_audio::bank::SeBankSet::default();
    let mut pcm = vec![0i16; 1600];
    consumer.submit_tick_state(normal.tick, normal.sync_count, normal.pause);
    consumer.render_tick(&banks, &mut pcm)?;
    // A later ordinary Run proves the paused receipt never became sticky fatal.
    owner.publish(&publication, None, Vec::new(), None)?;
    let next = source.next_tick().unwrap();
    let BgmDispatch::NativeCommitted(next_batch) = &next.bgm_dispatch else {
        unreachable!()
    };
    assert_eq!(next_batch.service_serial, committed.service_serial + 1);
    consumer.submit_bgm_dispatch(&next.bgm_dispatch, 1)?;
    owner.stop()?;
    Ok(())
}

#[test]
fn disabling_retained_sound_after_a_terminal_fault_or_stop_is_idempotent() -> io::Result<()> {
    for failure in [None, Some("source stopped at its accepted cut".to_owned())] {
        let owner = RetainedTitleSound(Arc::new(Mutex::new(RetainedTitleSoundState {
            native: None,
            host_work: None,
            selected_clock_word: 0,
            paused: true,
            driver_running: false,
            driver_held: false,
            failure: failure.clone(),
        })));
        for _ in 0..3 {
            owner.set_driver_activity(false, false)?;
        }
        assert_eq!(owner.0.lock().unwrap().failure, failure);
        assert!(owner.set_driver_activity(true, false).is_err());
        assert!(owner.set_driver_activity(false, true).is_err());
        owner.set_driver_activity(false, false)?;
        assert_eq!(owner.0.lock().unwrap().failure, failure);
    }
    Ok(())
}
