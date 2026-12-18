use super::*;

fn origin(tick: u64, order: u32) -> BgmOrigin {
    BgmOrigin {
        session: 1,
        tick,
        order,
        serial: (tick << 32) | u64::from(order + 1),
    }
}
fn boundary(tick: u64) -> BgmBoundary {
    BgmBoundary {
        ee_tick: tick,
        iop_frame: tick,
        service_serial: tick,
        kind: BgmBoundaryKind::Sound,
    }
}
fn sound(controller: &mut BgmController, tick: u64) -> BgmControlStep {
    controller.run_sound(1.0, boundary(tick)).unwrap()
}
fn observe(
    controller: &mut BgmController,
    token: BgmToken,
    command: Option<u64>,
    kind: BgmReceiptKind,
) {
    let command = command.or_else(|| {
        if matches!(&kind, BgmReceiptKind::Prepared { .. }) {
            controller
                .state
                .preparation_callbacks
                .iter()
                .find(|request| request.token == token)
                .map(|request| request.command_serial)
        } else {
            None
        }
    });
    let receipt = BgmReceipt {
        serial: controller.state.last_receipt + 1,
        token,
        command_serial: command,
        boundary: controller.state.last_boundary,
        kind,
    };
    controller.observe(&[receipt]).unwrap();
}
fn controller() -> BgmController {
    BgmController::new(QualifiedBgmInit::usa_small_ring(false)).unwrap()
}

#[test]
fn native_sound_loading_reads_room_requests_and_music_phase_not_manager_activity() {
    use crate::native_sound::{NativeSoundProfile, RoomParameters};
    let mut live = controller();
    assert_eq!(live.sound_loading(), None);
    live.install_sound(NativeSoundProfile {
        rooms: [RoomParameters {
            mode: 5,
            depth: 0x1fff,
            delay: 0,
            feedback: 0,
            distance_curve: [1, 126, 5000, -31072],
        }; 8],
    })
    .unwrap();
    assert_eq!(live.sound_loading(), Some(false));
    // The loading check does not read the manager's separate word.
    for task in [0, 3, 4, 7, 9] {
        live.state.manager.task = task;
        assert_eq!(live.sound_loading(), Some(false), "manager task {task}");
    }
    live.state.manager.task = 0;
    for request in [0, 7, 0x100] {
        live.state.sound.as_mut().unwrap().pending_room = request;
        assert_eq!(live.sound_loading(), Some(true));
    }
    live.state.sound.as_mut().unwrap().pending_room = -1;
    for phase in [
        BgmPhase::FadeOld,
        BgmPhase::WaitRampAndStop,
        BgmPhase::ReleaseOld,
        BgmPhase::PreparePending,
        BgmPhase::AwaitFile,
        BgmPhase::AdmitPending,
        BgmPhase::AwaitPlayedPublication,
    ] {
        live.state.phase = phase;
        assert_eq!(
            live.sound_loading(),
            Some(true),
            "sound loading flag during {phase:?}"
        );
    }
    live.state.phase = BgmPhase::Idle;
    assert_eq!(live.sound_loading(), Some(false));
}

#[test]
fn readydata_completion_survives_same_sound_phase_room_admission_and_snapshot_restore() {
    use crate::native_sound::{
        NativeBankLoad, NativeSoundCommand, NativeSoundProfile, NativeSoundReceipt, RoomParameters,
    };
    let mut live = controller();
    live.install_sound(NativeSoundProfile {
        rooms: [RoomParameters {
            mode: 5,
            depth: 0x1fff,
            delay: 0,
            feedback: 0,
            distance_curve: [1, 126, 5000, -31072],
        }; 8],
    })
    .unwrap();
    let source = NativeBankLoad {
        request: 1,
        slot: 8,
        kind: 5,
        alias: 121,
        content_sha256: [17; 32],
    };
    live.stage_sound_bank_load(source).unwrap();
    live.request_room(0, origin(1, 0)).unwrap();
    let queued = sound(&mut live, 1);
    assert_eq!(queued.snapshot.manager.task, 4);
    let serial = queued
        .commands
        .iter()
        .find_map(|row| {
            matches!(
                row.command,
                BgmSourceCommand::Sound(NativeSoundCommand::LoadBank { .. })
            )
            .then_some(row.serial)
        })
        .unwrap();
    observe(
        &mut live,
        Default::default(),
        Some(serial),
        BgmReceiptKind::Sound(NativeSoundReceipt::LoadBank {
            request: source.request,
            slot: source.slot,
            kind: source.kind,
            alias: source.alias,
            content_sha256: source.content_sha256,
        }),
    );
    assert_eq!(
        live.take_completed_sound_bank_load(),
        None,
        "Sync has not run"
    );
    let ready = live.snapshot();
    let mut restored = controller();
    restored.restore(&ready).unwrap();
    for candidate in [&mut live, &mut restored] {
        let step = sound(candidate, 2);
        assert_eq!(step.snapshot.manager.task, 9, "room starts after bank Sync");
        assert_eq!(
            step.snapshot
                .sound
                .as_ref()
                .unwrap()
                .bank_transfer
                .unwrap()
                .stage,
            4
        );
        step.snapshot.validate().unwrap();
        let mut at_publication = controller();
        at_publication.restore(&step.snapshot).unwrap();
        assert_eq!(
            at_publication.take_completed_sound_bank_load(),
            Some(source)
        );
        assert_eq!(candidate.take_completed_sound_bank_load(), Some(source));
        assert_eq!(candidate.take_completed_sound_bank_load(), None);
        assert_eq!(candidate.snapshot(), at_publication.snapshot());
        let mut invalid = step.snapshot;
        invalid.manager.task = 4;
        assert!(
            invalid.validate().is_err(),
            "completed latch no longer owns task4"
        );
    }
    assert_eq!(live.snapshot(), restored.snapshot());
}

fn stage_start(controller: &mut BgmController, tick: u64, bank: i32, music: u32) -> BgmToken {
    controller
        .request(
            BgmRequest::Set(BgmInfo {
                bank,
                music,
                volume: 25000,
                ..BgmInfo::default()
            }),
            origin(tick, 0),
        )
        .unwrap();
    controller
        .request(BgmRequest::Play { bank }, origin(tick, 1))
        .unwrap();
    sound(controller, tick);
    let step = sound(controller, tick + 1);
    let token = controller.state.pending_token.unwrap();
    assert!(
        step.commands
            .iter()
            .any(|entry| entry.command == BgmSourceCommand::EnsurePrepared { token, music })
    );
    observe(controller, token, None, BgmReceiptKind::Prepared { music });
    sound(controller, tick + 2);
    token
}
fn admitted() -> BgmController {
    let mut controller = controller();
    let token = stage_start(&mut controller, 1, 0, 6);
    sound(&mut controller, 4);
    let command = controller.state.manager.slots[0].play_command.unwrap();
    observe(
        &mut controller,
        token,
        Some(command),
        BgmReceiptKind::RequestAdmission { accepted: true },
    );
    observe(
        &mut controller,
        token,
        Some(command),
        BgmReceiptKind::PlayReply { handle: 1 },
    );
    observe(
        &mut controller,
        token,
        None,
        BgmReceiptKind::Liveness { playing: true },
    );
    controller
}
fn complete_query(controller: &mut BgmController, value: u32) {
    let query = controller.state.manager.query.clone().unwrap();
    observe(
        controller,
        query.token,
        Some(query.command_serial),
        BgmReceiptKind::RequestAdmission { accepted: true },
    );
    observe(
        controller,
        query.token,
        Some(query.command_serial),
        BgmReceiptKind::QuerySample { value },
    );
    observe(
        controller,
        query.token,
        Some(query.command_serial),
        BgmReceiptKind::QueryComplete,
    );
}
fn settled() -> BgmController {
    let mut controller = admitted();
    sound(&mut controller, 5);
    complete_query(&mut controller, 1);
    sound(&mut controller, 6);
    assert_eq!(controller.phase(), BgmPhase::Idle);
    controller
}
fn words(snapshot: &BgmControlSnapshot) -> Vec<u32> {
    let mut words = Vec::new();
    snapshot.fold_digest(&mut |word| words.push(word));
    words
}

fn clock_sound(controller: &mut BgmController, tick: u64, minute: u32) -> BgmControlStep {
    controller
        .run_sound_with_clock(1.0, boundary(tick), minute * 3600)
        .unwrap()
}

fn pending_flag2(disabled: bool) -> BgmController {
    let mut controller = BgmController::new(QualifiedBgmInit::usa_small_ring(disabled)).unwrap();
    // From map 504/297 at offset 128: set BGM, music 7, volume 25000, fade 30.
    let request = BgmRequest::decode(0x70, 0x80, &[0x61a8_0007, 30]).unwrap();
    assert_eq!(
        request,
        BgmRequest::Set(BgmInfo {
            bank: 0,
            music: 7,
            volume: 25000,
            field_08: 30,
            field_0c: 0,
            flags: 2
        })
    );
    controller.request(request, origin(1, 0)).unwrap();
    controller
        .request(BgmRequest::Play { bank: 0 }, origin(1, 1))
        .unwrap();
    sound(&mut controller, 1);
    sound(&mut controller, 2);
    assert_eq!(controller.phase(), BgmPhase::AdmitPending);
    controller
}

#[test]
fn bgm_control_idle_start_keeps_4_6_7_boundaries_and_needs_actual_completed_query() {
    let mut controller = controller();
    controller
        .request(
            BgmRequest::Set(BgmInfo {
                bank: 0,
                music: 6,
                volume: 25000,
                ..BgmInfo::default()
            }),
            origin(1, 0),
        )
        .unwrap();
    controller
        .request(BgmRequest::Play { bank: 0 }, origin(1, 1))
        .unwrap();
    assert_eq!(controller.phase(), BgmPhase::Idle); // Script precedes Sound.
    sound(&mut controller, 1);
    assert_eq!(controller.phase(), BgmPhase::PreparePending);
    sound(&mut controller, 2);
    assert_eq!(controller.phase(), BgmPhase::AdmitPending);
    let token = controller.state.pending_token.unwrap();
    observe(
        &mut controller,
        token,
        None,
        BgmReceiptKind::Prepared { music: 6 },
    );
    sound(&mut controller, 3);
    assert_eq!(controller.phase(), BgmPhase::AwaitPlayedPublication);
    assert_eq!(
        (
            controller.state.manager.pending_count,
            controller.state.manager.admitted_count
        ),
        (1, 0)
    );
    for tick in 4..80 {
        sound(&mut controller, tick);
    }
    assert_eq!(controller.phase(), BgmPhase::AwaitPlayedPublication);
    assert_eq!(controller.state.manager.published_played, 0);
    let command = controller.state.manager.slots[0].play_command.unwrap();
    observe(
        &mut controller,
        token,
        Some(command),
        BgmReceiptKind::RequestAdmission { accepted: true },
    );
    observe(
        &mut controller,
        token,
        Some(command),
        BgmReceiptKind::PlayReply { handle: 1 },
    );
    observe(
        &mut controller,
        token,
        None,
        BgmReceiptKind::Liveness { playing: true },
    );
    sound(&mut controller, 80);
    let query = controller.state.manager.query.clone().unwrap();
    observe(
        &mut controller,
        token,
        Some(query.command_serial),
        BgmReceiptKind::RequestAdmission { accepted: true },
    );
    observe(
        &mut controller,
        token,
        Some(query.command_serial),
        BgmReceiptKind::QuerySample { value: 1 },
    );
    sound(&mut controller, 81);
    assert_eq!(controller.phase(), BgmPhase::AwaitPlayedPublication);
    observe(
        &mut controller,
        token,
        Some(query.command_serial),
        BgmReceiptKind::QueryComplete,
    );
    assert_eq!(controller.state.manager.published_played, 0);
    sound(&mut controller, 82);
    assert_eq!(controller.phase(), BgmPhase::Idle);
    assert!(controller.trigger_holds(0).unwrap());
    assert!(!controller.trigger_holds(2).unwrap());
}

#[test]
fn bgm_control_pause_push_precedes_fade_and_pop_retains_shared_positive_readiness() {
    let mut controller = settled();
    controller
        .request(BgmRequest::Pause { bank: -1, fade: 0 }, origin(9, 0))
        .unwrap();
    assert_eq!(controller.state.manager.retained.unwrap().music, 6);
    let step = sound(&mut controller, 9);
    assert!(matches!(
        step.commands[0].command,
        BgmSourceCommand::Push { .. }
    ));
    assert!(controller.bank(0).unwrap().paused);
    sound(&mut controller, 10);
    sound(&mut controller, 11);
    sound(&mut controller, 12);
    assert_eq!(controller.playing(), -1);
    assert_eq!(controller.bank(0).unwrap().music, 6);
    controller
        .request(BgmRequest::Play { bank: 0 }, origin(13, 0))
        .unwrap();
    sound(&mut controller, 13);
    sound(&mut controller, 14);
    let token = controller.state.pending_token.unwrap();
    observe(
        &mut controller,
        token,
        None,
        BgmReceiptKind::Prepared { music: 6 },
    );
    sound(&mut controller, 15);
    assert_eq!(controller.state.manager.task, 7);
    assert_eq!(controller.state.manager.published_played, 1);
    assert!(controller.state.manager.retained.is_none());
    let step = sound(&mut controller, 16);
    assert_eq!(controller.phase(), BgmPhase::Idle);
    assert!(step.commands.iter().any(|entry| matches!(
        entry.command,
        BgmSourceCommand::Play {
            resume: true,
            ramp: 60,
            ..
        }
    )));
}

/// Bank 0 paused on music 6 and stopped, then given `music` and played.
fn replay_paused_bank(music: u32) -> (BgmController, Vec<BgmSourceCommand>) {
    let mut controller = settled();
    controller
        .request(BgmRequest::Pause { bank: -1, fade: 0 }, origin(9, 0))
        .unwrap();
    for tick in 9..13 {
        sound(&mut controller, tick);
    }
    assert_eq!(controller.playing(), -1);
    assert!(controller.bank(0).unwrap().paused);
    controller
        .request(
            BgmRequest::Set(BgmInfo {
                bank: 0,
                music,
                volume: 25000,
                ..BgmInfo::default()
            }),
            origin(13, 0),
        )
        .unwrap();
    controller
        .request(BgmRequest::Play { bank: 0 }, origin(13, 1))
        .unwrap();
    let mut commands = Vec::new();
    let mut prepared = false;
    for tick in 13..20 {
        let step = sound(&mut controller, tick);
        commands.extend(step.commands.into_iter().map(|entry| entry.command));
        if !prepared
            && let Some(token) = controller.state.pending_token
            && controller
                .state
                .preparation_callbacks
                .iter()
                .any(|request| request.token == token)
        {
            observe(
                &mut controller,
                token,
                None,
                BgmReceiptKind::Prepared { music },
            );
            prepared = true;
        }
    }
    (controller, commands)
}

#[test]
fn bgm_control_a_new_track_on_a_stopped_paused_bank_plays_fresh() {
    let (controller, commands) = replay_paused_bank(9);
    assert!(!controller.bank(0).unwrap().paused);
    assert_eq!(controller.bank(0).unwrap().music, 9);
    assert!(commands.iter().any(|command| matches!(
        command,
        BgmSourceCommand::Play {
            music: 9,
            resume: false,
            ..
        }
    )));
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, BgmSourceCommand::Play { resume: true, .. }))
    );
}

#[test]
fn bgm_control_the_same_track_on_a_paused_bank_resumes_the_pushed_music() {
    let (controller, commands) = replay_paused_bank(6);
    assert_eq!(controller.bank(0).unwrap().music, 6);
    assert!(commands.iter().any(|command| matches!(
        command,
        BgmSourceCommand::Play {
            music: 6,
            resume: true,
            ramp: 60,
            ..
        }
    )));
}

#[test]
fn bgm_control_pause_before_the_play_reply_still_pushes() {
    // Pushing the music has no handle test; the pushed word takes the current
    // one after it.
    let mut controller = controller();
    let token = stage_start(&mut controller, 1, 0, 6);
    assert_eq!(controller.state.manager.slots[0].handle, None);
    let outcome = controller
        .request(BgmRequest::Pause { bank: -1, fade: 0 }, origin(4, 0))
        .unwrap();
    assert_eq!(outcome, BgmCommandOutcome::Accepted);
    let saved = controller.state.manager.retained.unwrap();
    assert_eq!((saved.music, saved.source, saved.token), (6, 6, token));
    assert!(controller.bank(0).unwrap().paused);
    assert!(
        controller
            .state
            .commands
            .iter()
            .any(|entry| entry.command == BgmSourceCommand::Push { token, handle: 0 })
    );
}

#[test]
fn bgm_control_reset_during_admission_keeps_the_queued_slot_and_resets() {
    // Resetting the sound system ignores the stop; with the two music words
    // different, the stop runs with 0 and stops nothing.
    let mut controller = controller();
    let token = stage_start(&mut controller, 1, 0, 6);
    assert_ne!(
        controller.state.manager.pending_count,
        controller.state.manager.admitted_count
    );
    let reset = controller.reset(origin(4, 0)).unwrap();
    assert_eq!(reset.snapshot.phase, BgmPhase::Idle);
    assert_eq!(reset.snapshot.active_bank, -1);
    assert_eq!(reset.snapshot.manager.slots.len(), 1);
    assert_eq!(reset.snapshot.manager.slots[0].token, token);
}

#[test]
fn bgm_control_reset_retires_old_tokens_without_accepting_their_prepared_receipt_as_new() {
    let mut controller = settled();
    let token = controller.state.manager.slots[0].token;
    let reset = controller.reset(origin(9, 0)).unwrap();
    assert_eq!(reset.snapshot.phase, BgmPhase::Idle);
    assert_eq!(reset.snapshot.active_bank, -1);
    assert_eq!(reset.snapshot.reset_id, 2);
    assert!(reset.snapshot.retired.contains(&token));
    let old_qualification = controller.state.prepared.clone();
    let before = controller.snapshot();
    // Preparation has already completed for this physical source. A later
    // forged Prepared callback must not consume serials or replace its state.
    let duplicate = BgmReceipt {
        serial: controller.state.last_receipt + 1,
        token,
        command_serial: None,
        boundary: controller.state.last_boundary,
        kind: BgmReceiptKind::Prepared { music: 6 },
    };
    assert!(controller.observe(&[duplicate]).is_err());
    assert_eq!(controller.snapshot(), before);
    assert_eq!(controller.state.prepared, old_qualification);
    assert_eq!(controller.playing(), -1);
    controller
        .request(
            BgmRequest::Set(BgmInfo {
                bank: 0,
                music: 6,
                volume: 25000,
                ..BgmInfo::default()
            }),
            origin(10, 0),
        )
        .unwrap();
    controller
        .request(BgmRequest::Play { bank: 0 }, origin(10, 1))
        .unwrap();
    sound(&mut controller, 10);
    sound(&mut controller, 11);
    let replacement = controller.state.pending_token.unwrap();
    assert_ne!(replacement, token);
    sound(&mut controller, 12);
    assert_eq!(controller.phase(), BgmPhase::AdmitPending);
    let before_duplicate = controller.snapshot();
    let duplicate = BgmReceipt {
        serial: controller.state.last_receipt + 1,
        token,
        command_serial: None,
        boundary: controller.state.last_boundary,
        kind: BgmReceiptKind::Prepared { music: 6 },
    };
    assert!(controller.observe(&[duplicate]).is_err());
    assert_eq!(controller.snapshot(), before_duplicate);
    sound(&mut controller, 13);
    assert_eq!(controller.phase(), BgmPhase::AdmitPending);
    observe(
        &mut controller,
        replacement,
        None,
        BgmReceiptKind::Prepared { music: 6 },
    );
    sound(&mut controller, 14);
    assert_eq!(controller.phase(), BgmPhase::AwaitPlayedPublication);
    assert_eq!(controller.state.manager.slots[0].token, replacement);
}

#[test]
fn bgm_control_snapshot_preserves_signed_zero_callbacks_and_queued_future() {
    let controller = admitted();
    let saved = controller.snapshot();
    let mut restored = BgmController::new(saved.profile).unwrap();
    restored.restore(&saved).unwrap();
    assert_eq!(words(&saved), words(&restored.snapshot()));
    let mut signed = saved.clone();
    signed.ramp.from = (-0.0f32).to_bits();
    assert_ne!(words(&saved), words(&signed));
    restored.restore(&signed).unwrap();
    assert_eq!(restored.ramp().from.to_bits(), (-0.0f32).to_bits());
    let mut future = saved.clone();
    future.manager.slots[0].liveness = None;
    assert_ne!(words(&saved), words(&future));
    future = saved.clone();
    future.manager.returned_played = 17;
    assert_ne!(words(&saved), words(&future));
    assert!(saved.retained_bytes() > mem::size_of::<BgmControlSnapshot>());
    future = saved.clone();
    future.manager.admitted_count += 1;
    let before = restored.snapshot();
    assert!(restored.restore(&future).is_err());
    assert_eq!(restored.snapshot(), before);
}

#[test]
fn bgm_control_repeated_retirement_more_than_64_cycles_stays_bounded() {
    let mut controller = controller();
    for cycle in 0..80 {
        let tick = 1 + cycle * 6;
        let token = stage_start(&mut controller, tick, 0, 6);
        sound(&mut controller, tick + 3);
        let serial = controller.state.manager.slots[0].play_command.unwrap();
        observe(
            &mut controller,
            token,
            Some(serial),
            BgmReceiptKind::RequestAdmission { accepted: true },
        );
        observe(
            &mut controller,
            token,
            Some(serial),
            BgmReceiptKind::PlayReply { handle: 1 },
        );
        controller.reset(origin(tick + 4, 0)).unwrap();
        observe(&mut controller, token, None, BgmReceiptKind::SourceRetired);
        assert!(controller.state.retired.is_empty());
        assert!(controller.state.prepared.is_empty());
        assert!(controller.state.commands.is_empty());
        controller.snapshot().validate().unwrap();
    }
}

fn map504_repeating_requests(controller: &mut BgmController, tick: u64) -> u32 {
    // Map 710/2~0/297, 180 bytes, SHA256
    // 8d9146e8e16efee1cb252030d9e1ba1302ebe81512f5fdb81ed7fc090f8daa20.
    // @84/@128 Set headers 80800270, @112/@156 Play headers 80000071.
    // Select each authored pair explicitly; this unit does not replace the
    // source interpreter's clock branches or claim SAC callback timing.
    let (music, packed, minute) = if (90..180).contains(&tick) {
        (67, 0x61a8_0043, 400)
    } else {
        (7, 0x61a8_0007, 600)
    };
    let set = BgmRequest::decode(0x70, 0x80, &[packed, 30]).unwrap();
    assert!(matches!(&set, BgmRequest::Set(info) if info.music == music && info.flags == 2));
    controller.request(set, origin(tick, 0)).unwrap();
    controller
        .request(BgmRequest::decode(0x71, 0, &[]).unwrap(), origin(tick, 1))
        .unwrap();
    minute
}

fn supplied_source_callbacks(
    step: &BgmControlStep,
    next_tick: u64,
    serial: &mut u64,
) -> Vec<BgmReceipt> {
    // These are explicit successful dependency inputs, not readiness inferred
    // from a fixed number of Runs. Actual SAC progress is the app source gate.
    let mut receipts = Vec::new();
    for command in &step.commands {
        let (token, kinds) = match command.command {
            BgmSourceCommand::EnsurePrepared { token, music } => {
                (token, vec![BgmReceiptKind::Prepared { music }])
            }
            BgmSourceCommand::Play { token, .. } => (
                token,
                vec![
                    BgmReceiptKind::RequestAdmission { accepted: true },
                    BgmReceiptKind::PlayReply { handle: 1 },
                    BgmReceiptKind::Liveness { playing: true },
                ],
            ),
            BgmSourceCommand::QueryPlayed { token, .. } => (
                token,
                vec![
                    BgmReceiptKind::RequestAdmission { accepted: true },
                    BgmReceiptKind::QuerySample { value: 1 },
                    BgmReceiptKind::QueryComplete,
                ],
            ),
            BgmSourceCommand::RequestLiveness { token, .. } => {
                (token, vec![BgmReceiptKind::Liveness { playing: true }])
            }
            BgmSourceCommand::Stop { token, .. } => (token, vec![BgmReceiptKind::SourceRetired]),
            BgmSourceCommand::SetRegister { .. } => continue,
            BgmSourceCommand::Push { .. } => panic!("authored Set/Play fixture never pushes"),
            BgmSourceCommand::Sound(_) => panic!("music-only fixture has no sound driver"),
        };
        for kind in kinds {
            *serial += 1;
            let command_serial =
                if matches!(
                    &kind,
                    BgmReceiptKind::SourceRetired | BgmReceiptKind::Liveness { .. }
                ) && !matches!(command.command, BgmSourceCommand::RequestLiveness { .. })
                {
                    None
                } else {
                    Some(command.serial)
                };
            receipts.push(BgmReceipt {
                serial: *serial,
                token,
                command_serial,
                boundary: boundary(next_tick),
                kind,
            });
        }
    }
    receipts
}

#[test]
fn bgm_control_actual_map504_repeating_set_play_progresses_and_restores_exact_future() {
    let mut live = controller();
    let mut incoming = Vec::new();
    let mut receipt_serial = 0;
    let mut trace = Vec::new();
    let mut preparations = Vec::new();
    for tick in 1..=256 {
        live.observe(&incoming).unwrap();
        let minute = map504_repeating_requests(&mut live, tick);
        let step = clock_sound(&mut live, tick, minute);
        step.snapshot.validate().unwrap();
        assert!(step.snapshot.retired.len() + step.snapshot.preparation_callbacks.len() <= 2);
        for command in &step.commands {
            if let BgmSourceCommand::EnsurePrepared { token, music } = command.command {
                preparations.push((token, music));
            }
        }
        if [80, 170, 250].contains(&tick) {
            assert_eq!(step.snapshot.phase, BgmPhase::Idle, "tick{tick}");
            assert_eq!(step.snapshot.active_bank, 0);
            assert_eq!(
                step.snapshot.banks[0].music,
                if tick == 170 { 67 } else { 7 }
            );
            assert_eq!(step.snapshot.manager.admitted_count, 1);
            assert!(step.snapshot.manager.published_played > 0);
        }
        let next = supplied_source_callbacks(&step, tick + 1, &mut receipt_serial);
        trace.push((incoming, step));
        incoming = next;
    }
    assert_eq!(
        preparations
            .iter()
            .map(|(_, music)| *music)
            .collect::<Vec<_>>(),
        [7, 67, 7]
    );
    assert_ne!(preparations[0].0, preparations[1].0);
    assert_ne!(preparations[1].0, preparations[2].0);
    assert!(live.snapshot().preparation_callbacks.is_empty());
    assert!(live.snapshot().retired.is_empty());
    for cut in [2, 3, 30, 122, 123, 180, 220] {
        let saved = &trace[cut - 1].1.snapshot;
        let mut cold = controller();
        cold.restore(saved).unwrap();
        for (index, (receipts, expected)) in trace.iter().enumerate().skip(cut) {
            let tick = index as u64 + 1;
            cold.observe(receipts).unwrap();
            let minute = map504_repeating_requests(&mut cold, tick);
            let actual = clock_sound(&mut cold, tick, minute);
            assert_eq!(&actual, expected, "cut{cut}, tick{tick}");
            assert_eq!(words(&actual.snapshot), words(&expected.snapshot));
        }
    }
}

fn preparation_receipt(controller: &BgmController, request: &BgmPreparationCallback) -> BgmReceipt {
    BgmReceipt {
        serial: controller.state.last_receipt + 1,
        token: request.token,
        command_serial: Some(request.command_serial),
        boundary: controller.state.last_boundary,
        kind: BgmReceiptKind::Prepared {
            music: request.music,
        },
    }
}

#[test]
fn bgm_control_displaced_preparation_completes_exactly_once_and_restores_atomically() {
    let mut live = pending_flag2(false);
    let old = live.state.preparation_callbacks[0].clone();
    assert_ne!(old.token.request_serial, old.command_serial);
    live.request(
        BgmRequest::Set(BgmInfo {
            music: 67,
            volume: 25000,
            field_08: 30,
            flags: 2,
            ..BgmInfo::default()
        }),
        origin(3, 0),
    )
    .unwrap();
    live.request(BgmRequest::Play { bank: 0 }, origin(3, 1))
        .unwrap();
    clock_sound(&mut live, 3, 400);
    let current = live.state.preparation_callbacks[1].clone();
    assert_ne!(old.token, current.token);
    assert!(live.state.retired.is_empty());
    let saved = live.snapshot();
    for kind in [
        BgmReceiptKind::Prepared { music: 6 },
        BgmReceiptKind::RequestAdmission { accepted: true },
        BgmReceiptKind::PlayReply { handle: 1 },
        BgmReceiptKind::Liveness { playing: true },
        BgmReceiptKind::QuerySample { value: 1 },
        BgmReceiptKind::QueryComplete,
        BgmReceiptKind::SourceRetired,
    ] {
        let mut bad = preparation_receipt(&live, &old);
        bad.kind = kind;
        assert!(live.observe(&[bad]).is_err());
        assert_eq!(live.snapshot(), saved);
    }
    let mut bad = preparation_receipt(&live, &old);
    bad.command_serial = Some(old.token.request_serial);
    assert!(live.observe(&[bad]).is_err());
    assert_eq!(live.snapshot(), saved);
    let exact_old = preparation_receipt(&live, &old);
    let mut bad_current = preparation_receipt(&live, &current);
    bad_current.serial += 1;
    bad_current.command_serial = Some(current.command_serial + 1);
    assert!(live.observe(&[exact_old.clone(), bad_current]).is_err());
    assert_eq!(live.snapshot(), saved, "receipt batches are all-or-nothing");
    let mut cold = controller();
    cold.restore(&saved).unwrap();
    for candidate in [&mut live, &mut cold] {
        candidate.observe(&[exact_old.clone()]).unwrap();
        assert_eq!(candidate.state.preparation_callbacks, [current.clone()]);
        assert!(
            candidate.state.prepared.is_empty(),
            "old preparation never qualifies replacement"
        );
        let mut duplicate = exact_old.clone();
        duplicate.serial += 1;
        let before = candidate.snapshot();
        assert!(candidate.observe(&[duplicate]).is_err());
        assert_eq!(candidate.snapshot(), before);
        candidate
            .observe(&[preparation_receipt(candidate, &current)])
            .unwrap();
        assert_eq!(candidate.state.prepared, [(current.token, 67)]);
    }
    assert_eq!(
        clock_sound(&mut live, 4, 400),
        clock_sound(&mut cold, 4, 400)
    );
    assert_eq!(live.phase(), BgmPhase::AwaitPlayedPublication);

    // Reset preserves a delayed preparation callback's old reset/origin;
    // its completion cannot create a live source or a prepared entry.
    let mut reset = pending_flag2(false);
    let outstanding = reset.state.preparation_callbacks[0].clone();
    reset.reset(origin(3, 0)).unwrap();
    let mut reset_cold = controller();
    reset_cold.restore(&reset.snapshot()).unwrap();
    let delayed = preparation_receipt(&reset, &outstanding);
    for candidate in [&mut reset, &mut reset_cold] {
        candidate.observe(&[delayed.clone()]).unwrap();
        assert!(candidate.state.prepared.is_empty());
        assert!(candidate.state.preparation_callbacks.is_empty());
        assert!(candidate.state.retired.is_empty());
    }
    assert_eq!(reset.snapshot(), reset_cold.snapshot());

    // Restore validates both producer and operation identity, not just counts.
    for mutation in 0..5 {
        let mut corrupt = saved.clone();
        match mutation {
            0 => corrupt.preparation_callbacks[0].token.request_serial += 1,
            1 => corrupt.preparation_callbacks[0].command_serial = corrupt.next_serial,
            2 => corrupt.preparation_callbacks.push(old.clone()),
            3 => corrupt.preparation_callbacks[1].music = 7,
            _ => corrupt.retired.push(old.token),
        }
        let before = cold.snapshot();
        assert!(cold.restore(&corrupt).is_err());
        assert_eq!(cold.snapshot(), before);
    }
}

#[test]
fn bgm_nonzero_start_is_a_fade_duration() {
    let mut controller = controller();
    controller
        .request(
            BgmRequest::Set(BgmInfo {
                bank: 0,
                music: 6,
                volume: 25000,
                field_0c: 60,
                ..BgmInfo::default()
            }),
            origin(1, 0),
        )
        .unwrap();
    controller
        .request(BgmRequest::Play { bank: 0 }, origin(1, 1))
        .unwrap();
    sound(&mut controller, 1);
    sound(&mut controller, 2);
    let token = controller.state.pending_token.unwrap();
    observe(
        &mut controller,
        token,
        None,
        BgmReceiptKind::Prepared { music: 6 },
    );
    sound(&mut controller, 3);
    assert_eq!(controller.phase(), BgmPhase::AwaitPlayedPublication);
    let mut cold = super::BgmController::new(QualifiedBgmInit::usa_small_ring(false)).unwrap();
    cold.restore(&controller.snapshot()).unwrap();
    let next = sound(&mut controller, 4);
    let replay = sound(&mut cold, 4);
    assert_eq!(next, replay);
    assert!(next.commands.iter().any(|row| matches!(
        row.command,
        BgmSourceCommand::Play {
            start_offset: 60,
            resume: false,
            ramp: 0,
            ..
        }
    )));
}

#[test]
fn bgm_control_stop_music_selector_stops_only_the_matching_slot() {
    // Stopping the music: the argument matches the slot's music word.
    let mut controller = settled();
    let slot = controller.state.manager.slots[0].clone();
    assert_eq!(slot.word, 6);
    assert!(!controller.manager_stop(7, 0, origin(9, 0)).unwrap());
    assert_eq!(controller.state.manager.slots.len(), 1);
    assert!(controller.state.commands.is_empty());
    assert!(controller.manager_stop(6, 30, origin(9, 1)).unwrap());
    assert!(controller.state.manager.slots.is_empty());
    assert_eq!(controller.state.manager.pending_count, 0);
    assert_eq!(controller.state.manager.selected_slot, -1);
    let stop = BgmSourceCommand::Stop {
        token: slot.token,
        handle: 1,
        fade: 30,
    };
    assert_eq!(controller.state.commands.last().unwrap().command, stop);
    let accepted = BgmEffect::StopAccepted {
        selector: 6,
        fade: 30,
    };
    assert_eq!(controller.state.effects.last().unwrap().effect, accepted);
}

#[test]
fn bgm_control_pause_without_a_stream_still_pauses_and_stops_the_bank() {
    // Pushing the music, then pausing the BGM.
    let mut controller = settled();
    controller.clear_slot(0).unwrap();
    assert_eq!(controller.playing(), 0);
    let outcome = controller
        .request(BgmRequest::Pause { bank: 0, fade: 30 }, origin(9, 0))
        .unwrap();
    assert_eq!(outcome, BgmCommandOutcome::Accepted);
    assert!(controller.bank(0).unwrap().paused);
    assert!(controller.state.manager.retained.is_none());
    assert_eq!(controller.pending().map(|pending| pending.music), Some(0));
    let pushed = controller
        .state
        .commands
        .iter()
        .any(|entry| matches!(entry.command, BgmSourceCommand::Push { .. }));
    assert!(!pushed);
}

fn stage_on_memory(controller: &mut BgmController, music: u32) {
    let info = BgmInfo {
        bank: 0,
        music,
        volume: 25000,
        flags: 1,
        ..BgmInfo::default()
    };
    controller
        .request(BgmRequest::Set(info), origin(1, 0))
        .unwrap();
    controller
        .request(BgmRequest::Play { bank: 0 }, origin(1, 1))
        .unwrap();
    sound(controller, 1);
    assert_eq!(controller.phase(), BgmPhase::PreparePending);
}

#[test]
fn on_memory_music_past_the_table_reads_the_cited_bytes() {
    // The on-memory music table is read as halfwords at music * 4. Music 135
    // reads a zero word, 137 the next table's 0x1FFF, 139 0x007E, 204 0x0094.
    assert_eq!(on_memory_music_file(134), Some(175));
    assert_eq!(on_memory_music_file(135), Some(0));
    assert_eq!(on_memory_music_file(137), Some(0x1fff));
    assert_eq!(on_memory_music_file(139), Some(126));
    assert_eq!(on_memory_music_file(204), Some(148));
    assert_eq!(on_memory_music_file(209), None);
    assert_eq!(
        on_memory_file(139),
        OnMemoryFile::Stream {
            file: 126,
            music: 85
        }
    );
    assert_eq!(on_memory_file(135), OnMemoryFile::NotMusic { file: 0 });
    assert_eq!(
        on_memory_file(137),
        OnMemoryFile::LoadFails { file: 0x1fff }
    );
}

#[test]
fn on_memory_music_past_the_table_runs_without_refusal() {
    // 139 loads file 126, music 85's stream, and plays it from memory.
    let mut stream = controller();
    stage_on_memory(&mut stream, 139);
    let step = sound(&mut stream, 2);
    assert_eq!(stream.phase(), BgmPhase::AwaitFile);
    let token = stream.state.pending_token.unwrap();
    assert!(
        step.commands
            .iter()
            .any(|entry| entry.command == BgmSourceCommand::EnsurePrepared { token, music: 85 })
    );
    observe(
        &mut stream,
        token,
        None,
        BgmReceiptKind::Prepared { music: 85 },
    );
    sound(&mut stream, 3);
    sound(&mut stream, 4);
    assert_eq!(stream.phase(), BgmPhase::AwaitPlayedPublication);
    assert_eq!(stream.state.manager.slots[0].music, 85);
    assert_eq!(stream.state.manager.task, 8);
    assert_eq!(stream.bank(0).unwrap().music, 139);

    // 135 loads the TOC (file 0): no producer, the music does not sound and
    // the phases run back to idle.
    let mut toc = controller();
    stage_on_memory(&mut toc, 135);
    for tick in 2..=5 {
        sound(&mut toc, tick);
    }
    assert_eq!(toc.phase(), BgmPhase::Idle);
    assert!(toc.state.manager.slots.is_empty());
    assert!(toc.state.preparation_callbacks.is_empty());

    // 137's file 0x1FFF cannot be allocated: the load fails, music-0 path.
    let mut fails = controller();
    stage_on_memory(&mut fails, 137);
    sound(&mut fails, 2);
    assert_eq!(fails.phase(), BgmPhase::Idle);
    assert!(fails.pending().is_none());
    assert_eq!(fails.bank(0).unwrap().music, 0);
}

#[test]
fn an_on_memory_play_marks_its_play_command() {
    // The in-memory play (task 8) has its input resident; a stream play and
    // a pop read the disc first.
    let mut buffer = controller();
    stage_on_memory(&mut buffer, 6);
    let mut plays = Vec::new();
    let mut prepared = false;
    for tick in 2..=6 {
        for entry in sound(&mut buffer, tick).commands {
            if matches!(entry.command, BgmSourceCommand::Play { .. }) {
                plays.push(entry.command);
            }
        }
        if !prepared
            && let Some(token) = buffer.state.pending_token
            && buffer
                .state
                .preparation_callbacks
                .iter()
                .any(|request| request.token == token)
        {
            observe(
                &mut buffer,
                token,
                None,
                BgmReceiptKind::Prepared { music: 6 },
            );
            prepared = true;
        }
    }
    assert_eq!(buffer.state.manager.task, 8);
    assert_eq!(plays.len(), 1);
    assert!(matches!(
        plays[0],
        BgmSourceCommand::Play {
            resume: false,
            on_memory: true,
            ..
        }
    ));

    let mut stream = controller();
    stage_start(&mut stream, 1, 0, 6);
    let step = sound(&mut stream, 4);
    assert_eq!(stream.state.manager.task, 3);
    assert!(step.commands.iter().any(|entry| matches!(
        entry.command,
        BgmSourceCommand::Play {
            resume: false,
            on_memory: false,
            ..
        }
    )));

    let (_, commands) = replay_paused_bank(6);
    assert!(commands.iter().any(|command| matches!(
        command,
        BgmSourceCommand::Play {
            resume: true,
            on_memory: false,
            ..
        }
    )));
    assert!(!commands.iter().any(|command| matches!(
        command,
        BgmSourceCommand::Play {
            on_memory: true,
            ..
        }
    )));
}
