//! Callback lineage and EE consumer phase are distinct joined-clock inputs.
use super::*;
use crate::native_sound::{
    NativeSePlay, NativeSoundCommand, NativeSoundProfile, NativeSoundReceipt, RoomParameters,
};
use crate::world::audio::SeParams;

fn controller() -> io::Result<BgmController> {
    let mut controller =
        BgmController::new(QualifiedBgmInit::usa_small_ring(false)).map_err(io::Error::other)?;
    // Control-only fixture; source driver/DSP qualification has separate tests.
    controller
        .install_sound(NativeSoundProfile {
            libsd_sha256: [0; 32],
            driver_sha256: [[0; 32]; 3],
            room_table_sha256: [0; 32],
            rooms: [RoomParameters {
                mode: 5,
                depth: 0x1fff,
                delay: 0,
                feedback: 0,
                distance_curve: [1, 126, 5000, -31072],
            }; 8],
        })
        .map_err(io::Error::other)?;
    Ok(controller)
}

fn origin(order: u32) -> BgmOrigin {
    BgmOrigin {
        session: 1,
        tick: 1,
        order,
        serial: (1 << 32) | u64::from(order + 1),
    }
}

fn pending_stop(controller: &mut BgmController, packed: u32, order: u32) -> io::Result<()> {
    assert_eq!(
        controller
            .request_se(
                NativeSePlay {
                    bank: 0,
                    id: 1,
                    packed,
                    positional: false,
                    spatial: None,
                    reverb: 0,
                    params: SeParams {
                        p5: 0,
                        p6: 127,
                        p7: 64,
                        p8: 0,
                    },
                },
                origin(order),
            )
            .map_err(io::Error::other)?,
        BgmCommandOutcome::Accepted,
    );
    controller
        .stop_se(packed, 0x7fff_ffff, 12, origin(order + 1))
        .map_err(io::Error::other)?;
    Ok(())
}

fn held_reply(serial: u64, admin: u64, command: u64, iop_frame: u64) -> BgmReceipt {
    BgmReceipt {
        serial,
        token: BgmToken::default(),
        command_serial: Some(command),
        boundary: BgmBoundary {
            ee_tick: 1,
            iop_frame,
            service_serial: iop_frame,
            kind: BgmBoundaryKind::Service,
        },
        kind: BgmReceiptKind::Sound(NativeSoundReceipt::Play {
            admin,
            handle: Some(15 + admin as i32),
        }),
    }
}

fn consumer(iop_frame: u64) -> BgmBoundary {
    BgmBoundary {
        ee_tick: 2,
        iop_frame,
        service_serial: iop_frame,
        kind: BgmBoundaryKind::Sound,
    }
}

#[test]
fn held_play_reply_emits_pending_stop_in_the_observing_run_and_preserves_receipt_lineage()
-> io::Result<()> {
    let mut live = controller()?;
    pending_stop(&mut live, 7, 0)?;
    let prefix = live.take_step();
    let [play] = prefix.commands.as_slice() else {
        return Err(io::Error::other(
            "fixture requires exactly one pending Play",
        ));
    };
    assert_eq!(play.serial, 1);
    assert_eq!(play.origin, origin(0));
    assert_eq!(play.boundary.ee_tick, 1);
    assert!(matches!(
        play.command,
        BgmSourceCommand::Sound(NativeSoundCommand::Play { admin: 1, .. })
    ));

    // The Play callback belongs to a held credit at EE1. Its pending Stop is
    // emitted only when the joined EE2 observation phase consumes that reply.
    let reply = held_reply(1, 1, play.serial, 2);
    let original_reply = reply.clone();
    let scope = consumer(3);
    let before = live.snapshot();
    let mut replay = live.clone();
    live.observe_in_run(std::slice::from_ref(&reply), scope)
        .map_err(io::Error::other)?;
    replay
        .observe_in_run(std::slice::from_ref(&reply), scope)
        .map_err(io::Error::other)?;
    assert_eq!(live.snapshot(), replay.snapshot());
    assert_eq!(reply, original_reply);
    assert_eq!(live.snapshot().last_receipt, 1);
    assert_eq!(live.snapshot().last_boundary, scope);
    let step = live.take_step();
    assert_eq!(
        step.commands,
        vec![StampedBgmSourceCommand {
            serial: 2,
            origin: BgmOrigin {
                session: 1,
                tick: 2,
                order: u32::MAX,
                serial: 0,
            },
            boundary: BgmBoundary {
                kind: BgmBoundaryKind::Command,
                ..scope
            },
            command: BgmSourceCommand::Sound(NativeSoundCommand::Stop {
                handle: 16,
                fade: 12,
            }),
        }],
    );
    assert!(step.effects.is_empty());
    assert!(
        step.snapshot
            .sound
            .as_ref()
            .ok_or_else(|| io::Error::other("fixture sound owner absent"))?
            .rows
            .iter()
            .all(Option::is_none)
    );
    live.restore(&before).map_err(io::Error::other)?;
    live.observe_in_run(std::slice::from_ref(&reply), scope)
        .map_err(io::Error::other)?;
    assert_eq!(live.take_step(), step);

    // Standalone pure-control observation retains its original source phase.
    let mut direct = controller()?;
    pending_stop(&mut direct, 7, 0)?;
    direct.take_step();
    direct
        .observe(std::slice::from_ref(&reply))
        .map_err(io::Error::other)?;
    let direct_step = direct.take_step();
    let [stop] = direct_step.commands.as_slice() else {
        return Err(io::Error::other(
            "fixture requires one direct-observation Stop",
        ));
    };
    assert_eq!(stop.origin.tick, original_reply.boundary.ee_tick);
    assert_eq!(stop.boundary, original_reply.boundary);
    Ok(())
}

#[test]
fn all_held_callbacks_are_observed_before_advancing_the_consumer_cursor() -> io::Result<()> {
    let mut live = controller()?;
    pending_stop(&mut live, 7, 0)?;
    pending_stop(&mut live, 8, 2)?;
    let prefix = live.take_step();
    assert_eq!(prefix.commands.len(), 2);
    let replies = [held_reply(1, 1, 1, 2), held_reply(2, 2, 2, 3)];
    let original_replies = replies.clone();
    let scope = consumer(4);
    live.observe_in_run(&replies, scope)
        .map_err(io::Error::other)?;
    let step = live.take_step();
    assert_eq!(replies, original_replies);
    assert_eq!(step.snapshot.last_receipt, 2);
    assert_eq!(step.snapshot.last_boundary, scope);
    assert_eq!(step.commands.len(), 2);
    for (stop, handle) in step.commands.iter().zip([16, 17]) {
        assert_eq!(stop.origin.tick, 2);
        assert_eq!(
            stop.boundary,
            BgmBoundary {
                kind: BgmBoundaryKind::Command,
                ..scope
            }
        );
        assert_eq!(
            stop.command,
            BgmSourceCommand::Sound(NativeSoundCommand::Stop { handle, fade: 12 })
        );
    }
    Ok(())
}

#[test]
fn observation_scope_refuses_future_or_unordered_source_evidence_atomically() -> io::Result<()> {
    let mut live = controller()?;
    pending_stop(&mut live, 7, 0)?;
    pending_stop(&mut live, 8, 2)?;
    live.take_step();
    let before = live.snapshot();
    let reply = held_reply(1, 1, 1, 2);
    let scope = consumer(3);
    for invalid in [
        BgmBoundary {
            kind: BgmBoundaryKind::Command,
            ..scope
        },
        BgmBoundary {
            kind: BgmBoundaryKind::Service,
            ..scope
        },
        BgmBoundary {
            ee_tick: 0,
            ..scope
        },
        BgmBoundary {
            iop_frame: 1,
            ..scope
        },
        BgmBoundary {
            service_serial: 1,
            ..scope
        },
    ] {
        assert!(
            live.observe_in_run(std::slice::from_ref(&reply), invalid)
                .is_err()
        );
        assert_eq!(live.snapshot(), before);
    }
    for invalid in [
        BgmBoundary {
            ee_tick: 3,
            ..reply.boundary
        },
        BgmBoundary {
            iop_frame: 4,
            ..reply.boundary
        },
        BgmBoundary {
            service_serial: 4,
            ..reply.boundary
        },
    ] {
        let mut future = held_reply(2, 2, 2, 2);
        future.boundary = invalid;
        // The first callback can emit a Stop, but a later refused callback
        // must roll back that entire candidate observation transaction.
        assert!(
            live.observe_in_run(&[reply.clone(), future], scope)
                .is_err()
        );
        assert_eq!(live.snapshot(), before);
    }
    let mut missing_producer = reply.clone();
    missing_producer.command_serial = None;
    assert!(live.observe_in_run(&[missing_producer], scope).is_err());
    assert_eq!(live.snapshot(), before);
    assert!(
        live.observe_in_run(&[reply.clone(), reply.clone()], scope)
            .is_err()
    );
    assert_eq!(live.snapshot(), before);
    live.observe_in_run(std::slice::from_ref(&reply), scope)
        .map_err(io::Error::other)?;
    let accepted = live.snapshot();
    assert!(
        live.observe_in_run(
            &[],
            BgmBoundary {
                iop_frame: 2,
                ..scope
            }
        )
        .is_err()
    );
    assert_eq!(live.snapshot(), accepted);
    Ok(())
}
