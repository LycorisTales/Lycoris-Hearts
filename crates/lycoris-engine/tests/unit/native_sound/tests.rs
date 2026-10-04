use super::*;

fn profile() -> NativeSoundProfile {
    NativeSoundProfile {
        libsd_sha256: USA_MODULE_HASHES[0],
        driver_sha256: [
            USA_MODULE_HASHES[1],
            USA_MODULE_HASHES[2],
            USA_MODULE_HASHES[3],
        ],
        rooms: [RoomParameters {
            mode: 5,
            depth: 0x1fff,
            delay: 0,
            feedback: 0,
            distance_curve: [1, 126, 5000, -31072],
        }; 8],
        room_table_sha256: [0; 32],
    }
}
fn play(packed: u32) -> NativeSePlay {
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
    }
}
fn started(state: &mut NativeSoundControl, packed: u32, handle: i32) -> u64 {
    let (accepted, commands) = state.play(play(packed), 0, false).unwrap();
    assert!(accepted);
    let NativeSoundCommand::Play { admin, .. } = commands[0] else {
        panic!("expected Play");
    };
    state
        .observe(&NativeSoundReceipt::Play {
            admin,
            handle: Some(handle),
        })
        .unwrap();
    admin
}

#[test]
fn constructor_curve_is_distinct_from_signed_room_zero_curve() {
    let mut state = NativeSoundControl::new(profile());
    assert_eq!(state.distance_curve, [1, 126, 100, 2500]);
    state.request_room(0);
    let mut task = 0;
    state.run_room(&mut task, false, false).unwrap();
    assert_eq!(task, 9);
    assert_eq!(state.distance_curve, [1, 126, 5000, -31072]);
}

#[test]
fn readydata_bank_waits_for_idle_and_exact_source_completion_without_an_ee_timer() {
    let mut state = NativeSoundControl::new(profile());
    let source = NativeBankLoad {
        request: 1,
        slot: 8,
        kind: 5,
        alias: 121,
        content_sha256: [17; 32],
    };
    assert!(state.stage_bank_load(source).unwrap());
    assert!(
        state.stage_bank_load(source).unwrap(),
        "same pending source is idempotent"
    );
    assert!(
        !state
            .stage_bank_load(NativeBankLoad {
                alias: 754,
                ..source
            })
            .unwrap()
    );
    let mut task = 3;
    assert!(state.sync_bank_load(&mut task).is_empty());
    assert_eq!(state.bank_transfer.unwrap().stage, 1);
    task = 0;
    let command = NativeSoundCommand::LoadBank {
        request: source.request,
        slot: source.slot,
        kind: source.kind,
        alias: source.alias,
        content_sha256: source.content_sha256,
    };
    assert_eq!(state.sync_bank_load(&mut task), vec![command]);
    assert_eq!(task, 4);
    let pending = state.clone();
    for _ in 0..100 {
        assert!(state.sync_bank_load(&mut task).is_empty());
        assert_eq!(task, 4);
    }
    assert_eq!(state, pending, "elapsed EE checks never release ReadyData");
    let wrong = NativeSoundReceipt::LoadBank {
        request: 1,
        slot: 8,
        kind: 5,
        alias: 754,
        content_sha256: source.content_sha256,
    };
    assert!(state.observe(&wrong).is_err());
    assert_eq!(state, pending);
    let receipt = NativeSoundReceipt::LoadBank {
        request: source.request,
        slot: source.slot,
        kind: source.kind,
        alias: source.alias,
        content_sha256: source.content_sha256,
    };
    let mut restored = pending;
    for branch in [&mut state, &mut restored] {
        let mut task = 4;
        branch.observe(&receipt).unwrap();
        assert!(branch.sync_bank_load(&mut task).is_empty());
        assert_eq!(task, 0);
        assert_eq!(branch.take_completed_bank_load(), Some(source));
        branch.validate().unwrap();
    }
    assert_eq!(state, restored);
    assert!(
        state.observe(&receipt).is_err(),
        "duplicate completion has no owner"
    );
}

#[test]
fn radi_sound_reset_reopens_play_and_requests_room_zero_without_recreating_manager() {
    let mut state = NativeSoundControl::new(profile());
    let admin = started(&mut state, 0x1000_0001, 16);
    state.room = 3;
    state.room_stage = 2;
    state.reverb_request = Some(20);
    state.reverb_admitted = true;
    state.reverb_reply = Some(false);
    state.bound_reverb = 0xa7;
    state.speaker_mode = 3;
    state.play_gate = 1;
    state.request_room(6);
    assert!(!state.play(play(2), 0, false).unwrap().0);
    let mut expected = state.clone();
    expected.pending_room = 0;
    expected.play_gate = 0;
    state.reset_radi_sound();
    assert_eq!(state, expected);
    assert!(state.rows.iter().flatten().any(|row| row.admin == admin));
    assert!(state.play(play(2), 0, false).unwrap().0);

    // The reset is a RadiSound request, not immediate hardware reinitialization.
    // A busy manager defers it, and the actual idle admission uses room0.
    let mut task = 3;
    assert!(state.run_room(&mut task, false, false).unwrap().is_empty());
    assert_eq!(state.pending_room, 0);
    assert_eq!(state.room, 3);
    task = 0;
    let commands = state.run_room(&mut task, false, false).unwrap();
    assert_eq!(task, 9);
    assert_eq!(state.room, 0);
    assert_eq!(state.pending_room, 0x100);
    assert!(commands.contains(&NativeSoundCommand::Stop {
        handle: 16,
        fade: 0
    }));
}

#[test]
fn radi_sound_reset_discards_only_unadmitted_map_bytes_and_replays_admitted_completion() {
    let source = NativeBankLoad {
        request: 1,
        slot: 8,
        kind: 5,
        alias: 121,
        content_sha256: [17; 32],
    };
    let receipt = NativeSoundReceipt::LoadBank {
        request: source.request,
        slot: source.slot,
        kind: source.kind,
        alias: source.alias,
        content_sha256: source.content_sha256,
    };
    for stage in 1..=4 {
        let mut live = NativeSoundControl::new(profile());
        live.stage_bank_load(source).unwrap();
        let mut task = 0;
        if stage >= 2 {
            assert_eq!(live.sync_bank_load(&mut task).len(), 1);
        }
        if stage >= 3 {
            live.observe(&receipt).unwrap();
            assert_eq!(live.take_completed_bank_load(), None);
        }
        if stage == 4 {
            assert!(live.sync_bank_load(&mut task).is_empty());
        }
        assert_eq!(live.bank_transfer.unwrap().stage, stage);
        let mut restored = live.clone();
        for branch in [&mut live, &mut restored] {
            branch.reset_radi_sound();
            if stage == 1 {
                assert!(branch.bank_transfer.is_none());
                let mut idle = 0;
                assert!(branch.sync_bank_load(&mut idle).is_empty());
                assert_eq!(idle, 0, "retired DC must never enqueue ReadyData");
                assert!(
                    branch
                        .stage_bank_load(NativeBankLoad {
                            request: 2,
                            alias: 754,
                            ..source
                        })
                        .unwrap()
                );
            } else {
                assert_eq!(branch.bank_transfer.unwrap().stage, stage);
                if stage == 2 {
                    branch.observe(&receipt).unwrap();
                }
                let mut manager = task;
                assert!(branch.sync_bank_load(&mut manager).is_empty());
                assert_eq!(manager, 0);
                assert_eq!(branch.take_completed_bank_load(), Some(source));
                assert_eq!(branch.take_completed_bank_load(), None);
            }
            branch.validate().unwrap();
        }
        assert_eq!(live, restored, "Reset cut at stage {stage}");
    }
}

#[test]
fn music_busy_defers_room_and_native_task_nine_rejects_new_se() {
    let mut state = NativeSoundControl::new(profile());
    state.request_room(0);
    let mut task = 3;
    assert!(state.run_room(&mut task, false, false).unwrap().is_empty());
    assert_eq!(state.pending_room, 0);
    task = 0;
    assert!(state.run_room(&mut task, true, false).unwrap().is_empty());
    let commands = state.run_room(&mut task, false, false).unwrap();
    let NativeSoundCommand::SetReverb { request, .. } = commands[0] else {
        panic!("expected reverb admission");
    };
    assert_eq!(task, 9);
    assert_eq!(state.pending_room, 0x100);
    assert!(!state.play(play(0), task, false).unwrap().0);
    state
        .observe(&NativeSoundReceipt::SetReverb {
            request,
            accepted: true,
        })
        .unwrap();
    assert_eq!(
        state.run_room(&mut task, false, false).unwrap(),
        vec![NativeSoundCommand::QueryReverb { request }]
    );
    state
        .observe(&NativeSoundReceipt::QueryReverb {
            request,
            ready: true,
        })
        .unwrap();
    assert!(state.run_room(&mut task, false, false).unwrap().is_empty());
    assert_eq!(task, 0);
    assert_eq!(state.pending_room, -1);
}

#[test]
fn completion_checks_first_fifteen_live_rows_without_advancing_saved_cursor() {
    let mut state = NativeSoundControl::new(profile());
    let expected: Vec<_> = (0..20)
        .map(|i| started(&mut state, i, i as i32 + 16))
        .collect();
    let mut task = 0;
    let NativeSoundCommand::Query { request, rows } = state.sync_room(&mut task).unwrap().remove(0)
    else {
        panic!("expected completion query");
    };
    assert_eq!(rows.len(), 15);
    assert_eq!(
        rows.iter().map(|row| row.0).collect::<Vec<_>>(),
        expected[..15]
    );
    assert_eq!(state.query_cursor, 0);
    state
        .observe(&NativeSoundReceipt::Query {
            request,
            rows: rows.iter().map(|row| (row.0, true)).collect(),
        })
        .unwrap();
    let NativeSoundCommand::Query { rows: again, .. } =
        state.sync_room(&mut task).unwrap().remove(0)
    else {
        panic!("expected repeated query");
    };
    assert_eq!(again, rows);
    assert_eq!(state.query_cursor, 0);
}

#[test]
fn room_waits_for_real_completion_rows_and_stop_before_play_owns_one_handle() {
    let mut state = NativeSoundControl::new(profile());
    let (accepted, commands) = state.play(play(7), 0, false).unwrap();
    assert!(accepted);
    let NativeSoundCommand::Play { admin, .. } = commands[0] else {
        panic!("expected Play");
    };
    assert!(state.stop(7, 0x7fff_ffff, 0).is_empty());
    state.request_room(0);
    let mut task = 0;
    assert!(state.run_room(&mut task, false, false).unwrap().is_empty());
    assert_eq!(task, 9);
    assert_eq!(state.room_stage, 0);
    assert_eq!(
        state
            .observe(&NativeSoundReceipt::Play {
                admin,
                handle: Some(16)
            })
            .unwrap(),
        vec![NativeSoundCommand::Stop {
            handle: 16,
            fade: 0
        }]
    );
    assert!(state.rows.iter().all(Option::is_none));
    assert!(matches!(
        state.run_room(&mut task, false, false).unwrap()[0],
        NativeSoundCommand::SetReverb { .. }
    ));
}

#[test]
fn push_filters_packed_class_five_and_pending_callbacks_pop_has_no_class_filter() {
    let mut state = NativeSoundControl::new(profile());
    started(&mut state, 0x5000_0001, 16);
    started(&mut state, 0x1000_0002, 17);
    state.play(play(0x1000_0003), 0, false).unwrap();
    assert_eq!(
        state.stack(true, 12),
        vec![NativeSoundCommand::Stack {
            handle: 17,
            pushed: true,
            fade: 12
        }]
    );
    assert!(state.stack(true, 12).is_empty());
    assert_eq!(
        state.stack(false, 12),
        vec![NativeSoundCommand::Stack {
            handle: 17,
            pushed: false,
            fade: 12
        }]
    );
}

#[test]
fn unqualified_modules_and_forged_completion_rows_are_rejected() {
    assert!(NativeSoundProfile::from_usa(&[0; 128], [&[]; 4]).is_err());
    let mut state = NativeSoundControl::new(profile());
    let admin = started(&mut state, 1, 16);
    let mut task = 0;
    let NativeSoundCommand::Query { request, .. } = state.sync_room(&mut task).unwrap().remove(0)
    else {
        panic!("expected query");
    };
    assert!(
        state
            .observe(&NativeSoundReceipt::Query {
                request,
                rows: vec![(admin + 1, false)]
            })
            .is_err()
    );
    assert!(state.rows[0].is_some());
}

#[test]
fn usa_csm_speaker_byte_is_retained_without_restarting_sound_administration() {
    let mut state = NativeSoundControl::new(profile());
    assert_eq!(state.speaker_mode, 0); // Init409C's clear includes6A8C.
    assert!(state.set_speaker_mode(0).is_empty());
    started(&mut state, 0x3000_0012, 16);
    let rows = state.rows;
    let identity = state.next_identity;
    let before = state.clone();
    let digest = |value: &NativeSoundControl| {
        let mut hash = Sha256::new();
        value.fold_digest(&mut |word| hash.update(&word.to_le_bytes()));
        hash.finish()
    };
    assert_eq!(
        state.set_speaker_mode(1),
        [NativeSoundCommand::Speaker { mode: 1 }]
    );
    assert_ne!(digest(&before), digest(&state));
    assert_eq!(state.rows, rows);
    assert_eq!(state.next_identity, identity);
    assert!(state.set_speaker_mode(1).is_empty());
    let saved = state.clone();
    assert_eq!(digest(&saved), digest(&state));
    // Csm2B04 uses SB, without ANDI3. Unknown high bits remain source bytes.
    assert_eq!(
        state.set_speaker_mode(0x81),
        [NativeSoundCommand::Speaker { mode: 0x81 }]
    );
    assert_eq!(state.speaker_mode, 0x81);
    assert_ne!(digest(&saved), digest(&state));
    assert_eq!(state.rows, rows);
    state.validate().unwrap();
}
