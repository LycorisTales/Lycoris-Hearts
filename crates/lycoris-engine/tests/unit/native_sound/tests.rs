use super::*;

fn profile() -> NativeSoundProfile {
    NativeSoundProfile {
        rooms: [RoomParameters {
            mode: 5,
            depth: 0x1fff,
            delay: 0,
            feedback: 0,
            distance_curve: [1, 126, 5000, -31072],
        }; 8],
    }
}
fn play(packed: u32) -> NativeSePlay {
    NativeSePlay {
        bank: 0,
        id: 1,
        packed,
        positional: false,
        in_world: true,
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
    let (accepted, commands) = state.play(play(packed), 0, false, 0, 0).unwrap();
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
    assert!(!state.play(play(2), 0, false, 0, 0).unwrap().0);
    let mut expected = state.clone();
    expected.pending_room = 0;
    expected.play_gate = 0;
    state.reset_radi_sound();
    assert_eq!(state, expected);
    assert!(state.rows.iter().flatten().any(|row| row.admin == admin));
    assert!(state.play(play(2), 0, false, 0, 0).unwrap().0);

    // The reset is a RadiSound request, not immediate hardware reinitialization.
    // A busy manager defers it, and the reset it runs once idle uses room0.
    let mut task = 3;
    assert!(
        state
            .run_room(&mut task, false, false, 0)
            .unwrap()
            .is_empty()
    );
    assert_eq!(state.pending_room, 0);
    assert_eq!(state.room, 3);
    task = 0;
    let commands = state.run_room(&mut task, false, false, 0).unwrap();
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
    let (accepted, commands) = state.play(play(7), 0, false, 0, 0).unwrap();
    assert!(accepted);
    let NativeSoundCommand::Play { admin, .. } = commands[0] else {
        panic!("expected Play");
    };
    assert!(state.stop(7, 0x7fff_ffff, 0).is_empty());
    state.request_room(0);
    let mut task = 0;
    assert!(
        state
            .run_room(&mut task, false, false, 0)
            .unwrap()
            .is_empty()
    );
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
        state.run_room(&mut task, false, false, 0).unwrap()[0],
        NativeSoundCommand::SetReverb { .. }
    ));
}

#[test]
fn disc_profile_folds_the_constant_module_witnesses() {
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
    assert_eq!(profile.rooms[7].distance_curve, [50, 126, 1, 10000]);
}

fn file(bank: i32, id: u32, packed: u32) -> NativeSePlay {
    NativeSePlay {
        bank,
        id,
        ..play(packed)
    }
}
fn held(state: &NativeSoundControl) -> usize {
    state.rows.iter().flatten().count()
}
fn played_ids(commands: &[NativeSoundCommand]) -> Vec<u32> {
    commands
        .iter()
        .map(|command| match command {
            NativeSoundCommand::Play { request, .. } => request.id,
            other => panic!("expected only Play, got {other:?}"),
        })
        .collect()
}
fn digest_words(state: &NativeSoundControl) -> Vec<u32> {
    let mut words = Vec::new();
    state.fold_digest(&mut |word| words.push(word));
    words
}

#[test]
fn a_file_sound_keeps_its_row_through_the_read_and_plays_when_it_ends() {
    let mut state = NativeSoundControl::new(profile());
    let request = file(-3, 120_402, 0x1000_0000);
    assert_eq!(
        state.play(request, 0, false, 100, 12).unwrap(),
        (true, Vec::new())
    );
    let row = state.rows.iter().flatten().next().copied().unwrap();
    assert_eq!(row.read.unwrap().ready_tick, 112);
    assert_eq!(row.packed, 0x9000_0000);
    assert!(row.handle.is_none());
    state.validate().unwrap();
    let mut task = 0;
    for tick in 100..112 {
        assert!(
            state
                .run_room(&mut task, false, false, tick)
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(
        state.run_room(&mut task, false, false, 112).unwrap(),
        vec![NativeSoundCommand::Play {
            admin: row.admin,
            request
        }]
    );
    assert!(state.rows.iter().flatten().all(|row| row.read.is_none()));
    assert!(
        state
            .run_room(&mut task, false, false, 113)
            .unwrap()
            .is_empty()
    );
    state
        .observe(&NativeSoundReceipt::Play {
            admin: row.admin,
            handle: Some(9),
        })
        .unwrap();
    state.validate().unwrap();
}

#[test]
fn a_bank_sound_plays_at_once_beside_a_file_sound_being_read() {
    let mut state = NativeSoundControl::new(profile());
    assert_eq!(
        state
            .play(file(-2, 270_011, 0x8000_0000), 0, false, 40, 12)
            .unwrap(),
        (true, Vec::new())
    );
    let (accepted, commands) = state.play(play(0x1000_0000), 0, false, 40, 12).unwrap();
    assert!(accepted);
    assert!(matches!(
        commands.as_slice(),
        [NativeSoundCommand::Play { request, .. }] if request.bank == 0
    ));
    assert_eq!(held(&state), 2);
}

#[test]
fn reads_that_end_together_play_in_row_order() {
    let mut state = NativeSoundControl::new(profile());
    state.allocation_cursor = 59;
    state
        .play(file(-3, 1, 0x1000_0000), 0, false, 10, 12)
        .unwrap();
    state
        .play(file(-1, 2, 0x2000_0000), 0, false, 10, 12)
        .unwrap();
    assert_eq!(state.rows[59].unwrap().read.unwrap().request.id, 1);
    assert_eq!(state.rows[0].unwrap().read.unwrap().request.id, 2);
    let mut task = 0;
    let commands = state.run_room(&mut task, false, false, 22).unwrap();
    assert_eq!(played_ids(&commands), [2, 1]);
}

#[test]
fn a_file_sound_stopped_during_its_read_is_freed_when_the_read_ends_and_never_plays() {
    let mut state = NativeSoundControl::new(profile());
    state
        .play(file(-3, 12, 0x3000_0000), 0, false, 0, 12)
        .unwrap();
    assert!(state.stop(0x3000_0000, 0x7000_0000, 6).is_empty());
    let row = state.rows.iter().flatten().next().copied().unwrap();
    assert!(row.stop_pending);
    assert_eq!(row.stop_fade, 6);
    let mut task = 0;
    for tick in 1..12 {
        assert!(
            state
                .run_room(&mut task, false, false, tick)
                .unwrap()
                .is_empty()
        );
        assert_eq!(held(&state), 1);
    }
    assert!(
        state
            .run_room(&mut task, false, false, 12)
            .unwrap()
            .is_empty()
    );
    assert!(state.rows.iter().all(Option::is_none));
}

#[test]
fn reading_rows_count_against_the_sixty_row_table() {
    let mut state = NativeSoundControl::new(profile());
    for id in 0..SE_ADMIN_ROWS as u32 {
        assert_eq!(
            state
                .play(file(-3, id, 0x1000_0000), 0, false, 0, 12)
                .unwrap(),
            (true, Vec::new())
        );
    }
    assert_eq!(
        state.play(play(0x1000_0000), 0, false, 0, 12).unwrap(),
        (false, Vec::new())
    );
    state.validate().unwrap();
}

#[test]
fn a_busy_manager_holds_a_finished_read_until_it_is_idle() {
    let mut state = NativeSoundControl::new(profile());
    state
        .play(file(-2, 5, 0x1000_0000), 0, false, 8, 12)
        .unwrap();
    let mut task = 4;
    assert!(
        state
            .run_room(&mut task, false, false, 20)
            .unwrap()
            .is_empty()
    );
    assert!(state.rows.iter().flatten().all(|row| row.read.is_some()));
    task = 0;
    let commands = state.run_room(&mut task, false, false, 21).unwrap();
    assert_eq!(played_ids(&commands), [5]);
}

#[test]
fn a_room_change_during_a_read_waits_for_it_and_drops_the_sound() {
    let mut state = NativeSoundControl::new(profile());
    state
        .play(file(-3, 7, 0x1000_0000), 0, false, 0, 12)
        .unwrap();
    state.request_room(2);
    let mut task = 0;
    assert!(
        state
            .run_room(&mut task, false, false, 1)
            .unwrap()
            .is_empty()
    );
    assert_eq!(task, 9);
    for tick in 2..=12 {
        let commands = state.run_room(&mut task, false, false, tick).unwrap();
        assert!(commands.is_empty(), "tick {tick}: {commands:?}");
    }
    assert!(state.rows.iter().all(Option::is_none));
    assert!(matches!(
        state
            .run_room(&mut task, false, false, 13)
            .unwrap()
            .as_slice(),
        [NativeSoundCommand::SetReverb { .. }]
    ));
}

#[test]
fn a_room_requested_during_a_room_set_waits_for_it_and_then_applies() {
    let mut state = NativeSoundControl::new(profile());
    state.request_room(2);
    let mut task = 0;
    assert!(matches!(
        state
            .run_room(&mut task, false, false, 1)
            .unwrap()
            .as_slice(),
        [NativeSoundCommand::SetReverb { .. }]
    ));
    assert_eq!(task, 9);
    state.request_room(3);
    assert!(
        state
            .run_room(&mut task, false, false, 2)
            .unwrap()
            .is_empty()
    );
    state.reverb_admitted = true;
    assert!(matches!(
        state
            .run_room(&mut task, false, false, 3)
            .unwrap()
            .as_slice(),
        [NativeSoundCommand::QueryReverb { .. }]
    ));
    state.reverb_reply = Some(true);
    assert!(
        state
            .run_room(&mut task, false, false, 4)
            .unwrap()
            .is_empty()
    );
    assert_eq!(task, 0);
    assert_eq!(state.pending_room, 3);
    assert!(matches!(
        state
            .run_room(&mut task, false, false, 5)
            .unwrap()
            .as_slice(),
        [NativeSoundCommand::SetReverb { .. }]
    ));
    assert_eq!((task, state.room), (9, 3));
}

#[test]
fn a_read_ends_while_a_room_request_waits_for_the_manager() {
    // An idle but busy manager, and a room set already running, still end
    // reads while the new room waits.
    for (mut task, busy) in [(0u8, true), (9, false)] {
        let mut state = NativeSoundControl::new(profile());
        state
            .play(file(-3, 4, 0x1000_0000), 0, false, 0, 12)
            .unwrap();
        state.request_room(3);
        assert!(
            state
                .run_room(&mut task, busy, false, 11)
                .unwrap()
                .is_empty()
        );
        let commands = state.run_room(&mut task, busy, false, 12).unwrap();
        assert_eq!(played_ids(&commands), [4]);
        assert_eq!(state.pending_room, 3);
    }
    // A manager busy with other work holds it.
    let mut state = NativeSoundControl::new(profile());
    state
        .play(file(-3, 4, 0x1000_0000), 0, false, 0, 12)
        .unwrap();
    state.request_room(3);
    let mut task = 4;
    assert!(
        state
            .run_room(&mut task, false, false, 12)
            .unwrap()
            .is_empty()
    );
    assert!(state.rows.iter().flatten().all(|row| row.read.is_some()));
}

#[test]
fn a_reading_row_is_part_of_the_digest() {
    let mut reading = NativeSoundControl::new(profile());
    let mut immediate = NativeSoundControl::new(profile());
    reading
        .play(file(-3, 9, 0x1000_0000), 0, false, 5, 12)
        .unwrap();
    immediate
        .play(file(-3, 9, 0x1000_0000), 0, false, 5, 0)
        .unwrap();
    reading.validate().unwrap();
    immediate.validate().unwrap();
    assert_ne!(digest_words(&reading), digest_words(&immediate));
    let mut later = NativeSoundControl::new(profile());
    later
        .play(file(-3, 9, 0x1000_0000), 0, false, 6, 12)
        .unwrap();
    assert_ne!(digest_words(&reading), digest_words(&later));
}

#[test]
fn validate_rejects_a_reading_row_that_is_not_a_file_sound() {
    let mut state = NativeSoundControl::new(profile());
    state
        .play(file(-3, 9, 0x1000_0000), 0, false, 5, 12)
        .unwrap();
    let index = state.rows.iter().position(Option::is_some).unwrap();
    let row = state.rows[index].unwrap();
    let read = row.read.unwrap();
    let broken = [
        SeAdminRow {
            handle: Some(3),
            ..row
        },
        SeAdminRow {
            pushed: true,
            ..row
        },
        SeAdminRow { bank: -2, ..row },
        SeAdminRow {
            bank: 0,
            read: Some(FileSoundRead {
                request: NativeSePlay {
                    bank: 0,
                    ..read.request
                },
                ..read
            }),
            ..row
        },
    ];
    for bad in broken {
        let mut copy = state.clone();
        copy.rows[index] = Some(bad);
        assert!(copy.validate().is_err(), "{bad:?}");
    }
    state.validate().unwrap();
}
