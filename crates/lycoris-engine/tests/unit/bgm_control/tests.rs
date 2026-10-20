use super::*;
use crate::native_audio_ramp::{LevelRamp, RampState};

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
fn native_sound_loading_reads_radi_requests_and_music_phase_not_manager_activity() {
    use crate::native_sound::{NativeSoundProfile, RoomParameters};
    let mut live = controller();
    assert_eq!(live.sound_loading(), None);
    live.install_sound(NativeSoundProfile {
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
    .unwrap();
    assert_eq!(live.sound_loading(), Some(false));
    // CheckLoading2F34E0..3578 does not read the separate manager+110.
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
        assert_eq!(live.sound_loading(), Some(true), "RadiSound+68 {phase:?}");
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

fn registers(step: &BgmControlStep) -> Vec<i32> {
    step.commands
        .iter()
        .filter_map(|entry| match entry.command {
            BgmSourceCommand::SetRegister { register } => Some(register),
            _ => None,
        })
        .collect()
}

fn pending_flag2(disabled: bool) -> BgmController {
    let mut controller = BgmController::new(QualifiedBgmInit::usa_small_ring(disabled)).unwrap();
    // Original USA map504/297@128: SetBgm80 music7, volume25000, fade30.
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
fn bgm_control_flag2_exact_world_clock_windows_unsigned_bits_and_ee_arithmetic() {
    // Independent exact-rational witnesses: multiply literal 0x3D088889 by
    // integer delta, truncate each EE operation, then truncate 25000*factor.
    let witnesses = [
        (1, 0x3f77_7777, 24166, 12083),
        (2, 0x3f6e_eeee, 23333, 11666),
        (14, 0x3f08_8888, 13333, 6666),
        (15, 0x3f00_0000, 12500, 6250),
        (16, 0x3eee_eeee, 11666, 5833),
        (28, 0x3d88_8888, 1666, 833),
        (29, 0x3d08_8880, 833, 416),
    ];
    for start in [390, 1080] {
        for (delta, bits, volume, register) in witnesses {
            let ticks = (start + delta) * 3600;
            let factor = music_world_clock_factor(ticks);
            assert_eq!(factor.to_bits(), bits, "minute {}", start + delta);
            assert_eq!(music_world_clock_factor(ticks + 3599).to_bits(), bits);
            assert_eq!(factor_volume(25000, factor), volume);
            assert_eq!(music_volume_register(volume, MUSIC_MASTER_VOLUME), register);
        }
    }
    for minute in 0..1440 {
        let factor = music_world_clock_factor(minute * 3600);
        if (391..420).contains(&minute) || (1081..1110).contains(&minute) {
            assert!(factor > 0.0 && factor < 1.0);
        } else {
            assert_eq!(factor.to_bits(), (-1.0f32).to_bits(), "minute {minute}");
        }
    }
    for raw in [
        0,
        u32::MAX,
        0x8000_0000,
        0x8000_0001,
        5_184_000 * 300 + 405 * 3600,
    ] {
        assert_eq!(
            music_world_clock_factor(raw).to_bits(),
            music_world_clock_factor(raw % 5_184_000).to_bits()
        );
    }
    assert_eq!(
        music_world_clock_factor(5_184_000 * 300 + 405 * 3600).to_bits(),
        0.5f32.to_bits()
    );
    // The native consumers load lhu, including direct API values above32767.
    assert_eq!(factor_volume(65535, 0.5), 32767);
}

#[test]
fn bgm_control_flag2_phase6_scales_only_accepted_play_and_keeps_native_full_bank_volume() {
    for (minute, expected) in [
        (0, 12500),
        (390, 12500),
        (405, 6250),
        (419, 416),
        (420, 12500),
        (1080, 12500),
        (1095, 6250),
        (1110, 12500),
    ] {
        // Explicit native manager-disabled profile isolates the phase6 math;
        // this fixture makes no claim to source played/query readiness.
        let mut controller = pending_flag2(true);
        let step = clock_sound(&mut controller, 3, minute);
        assert_eq!(registers(&step), vec![expected]);
        assert_eq!(controller.bank(0).unwrap().volume, 25000);
        assert_eq!(controller.bank(0).unwrap().flags, 2);
        assert_eq!(controller.phase(), BgmPhase::AwaitPlayedPublication);
        assert!(
            step.effects
                .iter()
                .any(|row| matches!(row.effect, BgmEffect::PlayAccepted { music: 7, .. }))
        );
    }
    let mut controller = pending_flag2(false);
    let before = controller.snapshot();
    let step = sound(&mut controller, 3);
    assert!(
        registers(&step).is_empty(),
        "preparation refusal does not read the factor"
    );
    assert_eq!(controller.phase(), before.phase);
    let token = controller.state.pending_token.unwrap();
    observe(
        &mut controller,
        token,
        None,
        BgmReceiptKind::Prepared { music: 7 },
    );
    let before = controller.snapshot();
    assert!(controller.run_sound(1.0, boundary(4)).is_err());
    assert_eq!(
        controller.snapshot(),
        before,
        "missing input must not commit Play side effects"
    );
    let step = clock_sound(&mut controller, 4, 405);
    assert_eq!(registers(&step), vec![6250]);
    assert_eq!(controller.bank(0).unwrap().volume, 25000);
}

#[test]
fn bgm_control_flag2_idle_sentinel_skips_writes_and_clock_selection_stays_central() {
    let mut controller = settled();
    controller.state.banks[0].flags = 2;
    let mut clock = crate::world::clock::WorldClock {
        counters: [405 * 3600, 12 * 60 * 3600],
        ..crate::world::clock::WorldClock::default()
    };
    let step = controller
        .run_sound_with_clock(1.0, boundary(7), clock.current() as u32)
        .unwrap();
    assert_eq!(registers(&step), vec![6250]);
    clock.selected = 1; // Bit29 names counter+C; no alternate clock inside BGM.
    let step = controller
        .run_sound_with_clock(1.0, boundary(8), clock.current() as u32)
        .unwrap();
    assert!(registers(&step).is_empty());
    assert_eq!(controller.register(), 6250);
    clock.selected = 0;
    clock.set_counter(0, 419 * 3600);
    assert_eq!(
        registers(
            &controller
                .run_sound_with_clock(1.0, boundary(9), clock.current() as u32)
                .unwrap()
        ),
        vec![416]
    );
    clock.set_counter(0, 420 * 3600);
    let step = controller
        .run_sound_with_clock(1.0, boundary(10), clock.current() as u32)
        .unwrap();
    assert!(registers(&step).is_empty());
    assert_eq!(controller.register(), 416);
    // Script297 chooses a replacement at07:00; idle alone never restores full.
    assert_eq!(controller.bank(0).unwrap().volume, 25000);
}

#[test]
fn bgm_control_flag2_idle_factor_follows_ramp_write_and_preserves_retirement() {
    let mut controller = settled();
    controller.state.banks[0].flags = 2;
    controller
        .request(
            BgmRequest::Volume {
                bank: 0,
                volume: 20000,
                time: 2,
            },
            origin(7, 0),
        )
        .unwrap();
    for (tick, ramp_register) in [(7, 12500), (8, 11250), (9, 10000)] {
        let step = clock_sound(&mut controller, tick, 405);
        assert_eq!(registers(&step), vec![ramp_register, 5000]);
        let effects: Vec<_> = step
            .effects
            .iter()
            .filter_map(|row| match row.effect {
                BgmEffect::Register { register } => Some(register),
                _ => None,
            })
            .collect();
        assert_eq!(effects, vec![ramp_register, 5000]);
        assert_eq!(controller.register(), 5000);
    }
    assert_eq!(controller.ramp().elapsed, -1.0);
    controller
        .request(
            BgmRequest::Volume {
                bank: 0,
                volume: 25000,
                time: 2,
            },
            origin(10, 0),
        )
        .unwrap();
    assert_eq!(
        registers(&clock_sound(&mut controller, 10, 420)),
        vec![10000]
    );
    assert_eq!(controller.ramp().elapsed, 1.0);
}

#[test]
fn bgm_control_flag2_ephemeral_input_no_stale_reuse_and_checkpoint_restore_future() {
    let mut controller = settled();
    controller.state.banks[0].flags = 2;
    clock_sound(&mut controller, 7, 405);
    let before = controller.snapshot();
    let error = controller.run_sound(1.0, boundary(8)).unwrap_err();
    assert!(error.reason.contains("qualified WorldClock owner"));
    assert_eq!(controller.snapshot(), before);
    controller
        .request(
            BgmRequest::Volume {
                bank: 0,
                volume: 20000,
                time: 2,
            },
            origin(8, 0),
        )
        .unwrap();
    let saved = controller.snapshot();
    let mut cold = BgmController::new(saved.profile).unwrap();
    cold.restore(&saved).unwrap();
    assert_eq!(words(&saved), words(&cold.snapshot()));
    for (tick, minute) in [(8, 406), (9, 419), (10, 420), (11, 1095)] {
        assert_eq!(
            clock_sound(&mut controller, tick, minute),
            clock_sound(&mut cold, tick, minute)
        );
        assert_eq!(words(&controller.snapshot()), words(&cold.snapshot()));
    }
    let reset = controller.reset(origin(12, 0)).unwrap();
    assert_eq!(reset.snapshot.active_bank, -1);
    assert!(
        controller.run_sound(1.0, boundary(13)).is_ok(),
        "reset leaves no bank requiring a clock read"
    );
}

#[test]
fn bgm_control_native_wait13_uses_every_flags_halfword_and_ignores_payload() {
    let mut controller = controller();
    for phase in [
        BgmPhase::Idle,
        BgmPhase::FadeOld,
        BgmPhase::WaitRampAndStop,
        BgmPhase::ReleaseOld,
        BgmPhase::PreparePending,
        BgmPhase::AwaitFile,
        BgmPhase::AdmitPending,
        BgmPhase::AwaitPlayedPublication,
    ] {
        controller.state.phase = phase;
        for active in -1..3 {
            controller.state.active_bank = active;
            for flags in [0, 1, 2, 0x8000, 0xffff] {
                assert_eq!(
                    controller.trigger_holds(flags).unwrap(),
                    phase != BgmPhase::Idle || flags == 0 && active >= 0
                );
            }
        }
    }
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
fn bgm_control_zero_query_requires_a_second_completed_positive_query() {
    let mut controller = admitted();
    sound(&mut controller, 5);
    complete_query(&mut controller, 0);
    sound(&mut controller, 6);
    assert_eq!(controller.phase(), BgmPhase::AwaitPlayedPublication);
    assert_eq!(controller.state.manager.published_played, 0);
    assert!(controller.state.manager.query.is_none());
    sound(&mut controller, 7);
    complete_query(&mut controller, 2);
    assert_eq!(controller.state.manager.published_played, 0);
    sound(&mut controller, 8);
    assert_eq!(controller.phase(), BgmPhase::Idle);
}

#[test]
fn bgm_control_main_can_query_before_play_reply_and_task_dispatch_does_not_query() {
    let mut controller = controller();
    let token = stage_start(&mut controller, 1, 0, 6);
    let step = sound(&mut controller, 4);
    assert!(
        step.commands
            .iter()
            .any(|entry| matches!(entry.command, BgmSourceCommand::Play { .. }))
    );
    assert!(controller.state.manager.query.is_none());
    let serial = controller.state.manager.slots[0].play_command.unwrap();
    observe(
        &mut controller,
        token,
        Some(serial),
        BgmReceiptKind::RequestAdmission { accepted: true },
    );
    let step = sound(&mut controller, 5);
    assert_eq!(controller.state.manager.admitted_count, 0);
    assert!(step.commands.iter().any(|entry| matches!(
        entry.command,
        BgmSourceCommand::QueryPlayed { handle: 0, .. }
    )));
}

#[test]
fn bgm_control_query_stage_and_duplicate_errors_preserve_complete_future() {
    let mut controller = admitted();
    sound(&mut controller, 5);
    let query = controller.state.manager.query.clone().unwrap();
    let before = controller.snapshot();
    let bad = BgmReceipt {
        serial: controller.state.last_receipt + 1,
        token: query.token,
        command_serial: Some(query.command_serial),
        boundary: boundary(5),
        kind: BgmReceiptKind::QueryComplete,
    };
    assert!(controller.observe(&[bad]).is_err());
    assert_eq!(controller.snapshot(), before);
    let accepted = BgmReceipt {
        serial: controller.state.last_receipt + 1,
        token: query.token,
        command_serial: Some(query.command_serial),
        boundary: boundary(5),
        kind: BgmReceiptKind::RequestAdmission { accepted: true },
    };
    controller.observe(&[accepted.clone()]).unwrap();
    let before = controller.snapshot();
    assert!(controller.observe(&[accepted]).is_err());
    assert_eq!(controller.snapshot(), before);
}

#[test]
fn bgm_control_stop_keeps_old_bank_through_2_3_4_and_ignores_sif_refusal_for_ee_clear() {
    let mut controller = settled();
    controller
        .request(BgmRequest::Stop { bank: -1, fade: 2 }, origin(9, 0))
        .unwrap();
    sound(&mut controller, 9);
    assert_eq!(controller.phase(), BgmPhase::WaitRampAndStop);
    sound(&mut controller, 10);
    sound(&mut controller, 11);
    assert_eq!(controller.playing(), 0);
    let step = sound(&mut controller, 12);
    assert_eq!(controller.phase(), BgmPhase::ReleaseOld);
    assert_eq!(controller.state.manager.pending_count, 0);
    assert_eq!(controller.playing(), 0);
    let stop = step
        .commands
        .iter()
        .find(|entry| matches!(entry.command, BgmSourceCommand::Stop { .. }))
        .unwrap();
    let token = stop.command.token().unwrap();
    observe(
        &mut controller,
        token,
        Some(stop.serial),
        BgmReceiptKind::RequestAdmission { accepted: false },
    );
    assert_eq!(controller.state.manager.pending_count, 0);
    assert!(controller.state.retired.contains(&token));
    sound(&mut controller, 13);
    assert_eq!(controller.phase(), BgmPhase::PreparePending);
    assert_eq!(controller.playing(), 0);
    sound(&mut controller, 14);
    assert_eq!(controller.phase(), BgmPhase::Idle);
    assert_eq!(controller.playing(), -1);
    assert_eq!(controller.bank(0).unwrap().music, 0);
    assert!(!controller.trigger_holds(0).unwrap());
}

#[test]
fn bgm_control_is_playing_samples_initial_count_even_when_main_clears_slot() {
    let mut controller = settled();
    let token = controller.state.manager.slots[0].token;
    observe(&mut controller, token, None, BgmReceiptKind::SourceRetired);
    assert!(controller.is_playing().unwrap());
    assert_eq!(controller.state.manager.pending_count, 0);
    assert!(!controller.is_playing().unwrap());
    assert!(!controller.state.retired.contains(&token));
}

#[test]
fn bgm_control_count_mismatch_stop_runs_main_but_does_not_accept_stop() {
    let mut controller = controller();
    stage_start(&mut controller, 1, 0, 6);
    assert!(!controller.manager_stop(-1, 0, origin(4, 0)).unwrap());
    assert_eq!(controller.state.manager.pending_count, 1);
    assert!(controller.state.manager.slots[0].play_command.is_some());
    assert!(
        !controller
            .state
            .commands
            .iter()
            .any(|entry| matches!(entry.command, BgmSourceCommand::Stop { .. }))
    );
}

#[test]
fn bgm_control_native_replace_can_clear_slots_then_refuse_busy_task() {
    let mut controller = admitted();
    controller.state.manager.task = 3;
    controller.state.pending_origin = origin(5, 0);
    let pending = BgmPending {
        bank: 1,
        music: 25,
        volume: 25000,
        field_08: 0,
        field_0c: 0,
        flags: 0,
    };
    let token = BgmToken {
        reset_id: 1,
        source_incarnation: 2,
        slot_incarnation: 2,
        request_serial: origin(5, 0).serial,
    };
    assert!(
        !controller
            .manager_play(pending, token, false, false)
            .unwrap()
    );
    assert_eq!(
        (
            controller.state.manager.pending_count,
            controller.state.manager.admitted_count
        ),
        (0, 0)
    );
    assert!(
        controller
            .state
            .commands
            .iter()
            .any(|entry| matches!(entry.command, BgmSourceCommand::Stop { .. }))
    );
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
fn bgm_control_reset_retains_sound_manager_and_replays_the_radi_room_request() {
    use crate::native_sound::{NativeSoundProfile, RoomParameters};
    let mut live = controller();
    // This fixture qualifies the retained control law, not an IOP source body.
    live.install_sound(NativeSoundProfile {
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
    .unwrap();
    let sound = live.state.sound.as_mut().unwrap();
    sound.room = 3;
    sound.play_gate = 1;
    sound.speaker_mode = 3;
    sound.bound_reverb = 0xbd;
    sound.request_room(6);
    let mut expected = sound.clone();
    expected.pending_room = 0;
    expected.play_gate = 0;
    let reset = live.reset(origin(9, 0)).unwrap();
    assert_eq!(reset.snapshot.sound.as_ref(), Some(&expected));

    let mut restored = controller();
    restored.restore(&reset.snapshot).unwrap();
    for candidate in [&mut live, &mut restored] {
        let next = candidate.run_sound(1.0, boundary(10)).unwrap();
        assert_eq!(next.snapshot.sound.as_ref().unwrap().room, 0);
        assert_eq!(next.snapshot.manager.task, 9);
        assert!(next.commands.iter().any(|command| matches!(
            &command.command,
            BgmSourceCommand::Sound(crate::native_sound::NativeSoundCommand::SetReverb {
                parameters: RoomParameters {
                    mode: 5,
                    depth: 0x1fff,
                    ..
                },
                ..
            })
        )));
    }
    assert_eq!(live.snapshot(), restored.snapshot());
}

#[test]
fn bgm_control_unsupported_reset_does_not_partially_commit_and_flag1_plays_on_memory() {
    let mut controller = controller();
    stage_start(&mut controller, 1, 0, 6);
    let before = controller.snapshot();
    assert!(controller.reset(origin(4, 0)).is_err());
    assert_eq!(controller.snapshot(), before);

    // Flag1 (event 515 before its FMV): phase4 LoadFiles the music
    // (2DD8F8), phase5 waits for that load (2DDA28), phase6 queues the
    // PlayMusic(u8*) task8 under music word 30000 (2DDA60, 130E90).
    let mut controller = settled();
    let played = controller.state.manager.published_played;
    assert!(played > 0);
    controller
        .request(
            BgmRequest::Set(BgmInfo {
                bank: 1,
                music: 7,
                volume: 25000,
                flags: 1,
                ..BgmInfo::default()
            }),
            origin(7, 0),
        )
        .unwrap();
    controller
        .request(BgmRequest::Play { bank: 1 }, origin(7, 1))
        .unwrap();
    let mut tick = 7;
    while controller.phase() != BgmPhase::AwaitFile {
        assert!(tick < 40, "phase {:?}", controller.phase());
        sound(&mut controller, tick);
        tick += 1;
    }
    let token = controller.state.pending_token.unwrap();
    sound(&mut controller, tick);
    assert_eq!(
        controller.phase(),
        BgmPhase::AwaitFile,
        "the load gates phase6"
    );
    observe(
        &mut controller,
        token,
        None,
        BgmReceiptKind::Prepared { music: 7 },
    );
    sound(&mut controller, tick + 1);
    assert_eq!(controller.phase(), BgmPhase::AdmitPending);
    sound(&mut controller, tick + 2);
    assert_eq!(controller.state.manager.task, 8);
    assert_eq!(controller.state.manager.music, ON_MEMORY_MUSIC_WORD);
    assert_eq!(controller.state.manager.published_played, played);
    let step = sound(&mut controller, tick + 3);
    assert!(step.commands.iter().any(|entry| matches!(
        entry.command,
        BgmSourceCommand::Play {
            music: 7,
            resume: false,
            ..
        }
    )));
    let mut restored = self::controller();
    restored.restore(&controller.snapshot()).unwrap();
    assert_eq!(restored.snapshot(), controller.snapshot());
}

#[test]
fn bgm_control_command_effect_capacity_refusal_is_atomic_and_serials_keep_order() {
    let mut controller = settled();
    for order in 0..32 {
        controller
            .request(
                BgmRequest::Volume {
                    bank: -1,
                    volume: 20000 + order as i32,
                    time: 0,
                },
                origin(9, order),
            )
            .unwrap();
    }
    let before = controller.snapshot();
    assert!(
        controller
            .request(
                BgmRequest::Volume {
                    bank: -1,
                    volume: 1,
                    time: 0
                },
                origin(9, 32)
            )
            .is_err()
    );
    assert_eq!(controller.snapshot(), before);
    let step = controller.take_step();
    assert_eq!((step.commands.len(), step.effects.len()), (32, 32));
    for (command, effect) in step.commands.iter().zip(&step.effects) {
        assert!(command.serial < effect.effect_serial);
        assert_eq!(command.origin, effect.origin);
    }
    step.snapshot.validate().unwrap();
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
fn bgm_control_disabled_native_bypass_is_distinct_from_missing_source_or_audio_off() {
    let mut controller = BgmController::new(QualifiedBgmInit::usa_small_ring(true)).unwrap();
    controller
        .request(
            BgmRequest::Set(BgmInfo {
                bank: 0,
                music: 6,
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
    sound(&mut controller, 3);
    assert_eq!(controller.phase(), BgmPhase::AwaitPlayedPublication);
    assert!(controller.is_playing().unwrap());
    sound(&mut controller, 4);
    assert_eq!(controller.phase(), BgmPhase::Idle);
    assert!(controller.state.manager.slots.is_empty());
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

#[test]
fn bgm_control_shared_gain_and_iop_ramp_keep_existing_integer_fields_and_pcm_latch_math() {
    assert_eq!(music_volume_register(25000, MUSIC_MASTER_VOLUME), 12500);
    assert_eq!(stream_header_gain(12500, 127), 12402);
    let mut ramp = LevelRamp::settled(0);
    ramp.to(127, 60);
    assert_eq!(ramp.step(), RampState::Running);
    assert_eq!(ramp.current(), 2);
    for _ in 2..=59 {
        ramp.step();
    }
    assert_eq!(ramp.current(), 124);
    let checkpoint = ramp.snapshot();
    let mut cold = LevelRamp::from_snapshot(checkpoint);
    let mut a = Vec::new();
    let mut b = Vec::new();
    ramp.fold_future(&mut |word| a.push(word));
    cold.fold_future(&mut |word| b.push(word));
    assert_eq!(a, b);
    assert_eq!(ramp.step(), RampState::Finished);
    assert_eq!(cold.step(), RampState::Finished);
    assert_eq!(ramp.current(), 127);
    assert_eq!(ramp, cold);
    assert_eq!(ramp.step(), RampState::Idle);
}

#[test]
fn bgm_control_se_stack_does_not_duplicate_pause_music_push() {
    let mut controller = settled();
    let before = controller.snapshot();
    assert_eq!(
        controller.stack(true, 12, origin(9, 0)).unwrap(),
        BgmCommandOutcome::Ignored
    );
    assert_eq!(
        controller.stack(false, 12, origin(9, 1)).unwrap(),
        BgmCommandOutcome::Ignored
    );
    assert_eq!(controller.snapshot(), before);
}

fn map504_repeating_requests(controller: &mut BgmController, tick: u64) -> u32 {
    // Actual USA 710/2~0/297, 180B, SHA256
    // 8d9146e8e16efee1cb252030d9e1ba1302ebe81512f5fdb81ed7fc090f8daa20.
    // @84/@128 Set headers80800270, @112/@156 Play headers80000071.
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
    // its completion cannot create either a live source or new qualification.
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
fn bgm_control_preparation_and_real_retirement_share_the_unchanged_transactional_cap() {
    let mut live = settled();
    let physical = live.state.bank_tokens[0].unwrap();
    live.reset(origin(7, 0)).unwrap();
    assert_eq!(live.state.retired, [physical]);
    // Only preparation receipts can release these changed, unadmitted selectors.
    for index in 0..MAX_BGM_RETIRED - 1 {
        let tick = 10 + index as u64;
        live.request(
            BgmRequest::Set(BgmInfo {
                music: 7 + index as u32,
                volume: 25000,
                ..BgmInfo::default()
            }),
            origin(tick, 0),
        )
        .unwrap();
        live.request(BgmRequest::Play { bank: 0 }, origin(tick, 1))
            .unwrap();
        sound(&mut live, tick);
        if index == 0 {
            sound(&mut live, tick + 1);
        }
    }
    assert_eq!(live.state.preparation_callbacks.len(), MAX_BGM_RETIRED - 1);
    assert_eq!(live.state.retired, [physical]);
    live.request(
        BgmRequest::Set(BgmInfo {
            music: 80,
            volume: 25000,
            ..BgmInfo::default()
        }),
        origin(50, 0),
    )
    .unwrap();
    live.request(BgmRequest::Play { bank: 0 }, origin(50, 1))
        .unwrap();
    let full = live.snapshot();
    let mut cold = controller();
    cold.restore(&full).unwrap();
    for candidate in [&mut live, &mut cold] {
        assert!(candidate.run_sound(1.0, boundary(50)).is_err());
        assert_eq!(
            candidate.snapshot(),
            full,
            "refusal preserves token/operation cursors"
        );
        let receipt = preparation_receipt(candidate, &full.preparation_callbacks[0]);
        candidate.observe(&[receipt]).unwrap();
        assert_eq!(
            candidate.state.retired,
            [physical],
            "preparation does not retire a physical source"
        );
    }
    assert_eq!(sound(&mut live, 50), sound(&mut cold, 50));
    assert_eq!(live.state.preparation_callbacks.len(), MAX_BGM_RETIRED - 1);
    observe(&mut live, physical, None, BgmReceiptKind::SourceRetired);
    observe(&mut cold, physical, None, BgmReceiptKind::SourceRetired);
    assert_eq!(live.snapshot(), cold.snapshot());
    assert!(live.state.retired.is_empty());
    assert_eq!(live.state.preparation_callbacks.len(), MAX_BGM_RETIRED - 1);
}

#[test]
fn playtest3_bgm_nonzero_start_is_native_fade_duration() {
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
