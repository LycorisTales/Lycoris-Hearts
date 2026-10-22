use super::*;

fn profile() -> NativeSoundProfile {
    NativeSoundProfile {
        libsd_sha256: RETAIL_MODULE_HASHES[0],
        driver_sha256: [
            RETAIL_MODULE_HASHES[1],
            RETAIL_MODULE_HASHES[2],
            RETAIL_MODULE_HASHES[3],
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
fn retail_profile_folds_the_constant_module_witnesses() {
    let rows: [[i16; 8]; 8] = [
        [5, 0x1fff, 0, 0, 1, 126, 5000, -31072],
        [1, 0x1fff, 0, 0, 1, 126, 1000, 20000],
        [2, 0x1fff, 0, 0, 1, 126, 1000, 20000],
        [3, 0x2fff, 0, 0, 1, 126, 1000, 15000],
        [4, 0x3fff, 0, 0, 1, 126, 500, 10000],
        [5, 0x2fff, 0, 0, 40, 126, 1, 20000],
        [5, 0x4fff, 0, 0, 60, 126, 1, 10000],
        [6, 0x3fff, 0, 0, 50, 126, 1, 10000],
    ];
    let table: Vec<u8> = rows
        .iter()
        .flatten()
        .flat_map(|field| field.to_le_bytes())
        .collect();
    let profile = NativeSoundProfile::retail(&table).unwrap();
    let hex = |value: [u8; 32]| -> String { value.iter().map(|b| format!("{b:02x}")).collect() };
    // The same witnesses the former disc-read qualification produced.
    assert_eq!(
        hex(profile.libsd_sha256),
        "d26a8dcd121ff4ded9c819b72864ea7f4e723932cc2eab1b4f0f1c93faad43ef"
    );
    assert_eq!(
        profile.driver_sha256,
        [
            RETAIL_MODULE_HASHES[1],
            RETAIL_MODULE_HASHES[2],
            RETAIL_MODULE_HASHES[3]
        ]
    );
    let mut sha = Sha256::new();
    sha.update(&table);
    assert_eq!(profile.room_table_sha256, sha.finish());
    assert_eq!(profile.rooms[7].distance_curve, [50, 126, 1, 10000]);
}
