use super::*;

// Test-only numerical libsd rows; the public constructor still requires the
// full USA IRX admission. Source integration separately exercises that path.
fn driver(secondary: bool) -> io::Result<NativeSoundDriver> {
    let effect = crate::reverb::tests::profile();
    let room = RoomParameters {
        mode: 5,
        depth: 0x3fff,
        delay: 0,
        feedback: 0,
        distance_curve: [1, 126, 100, 2500],
    };
    Ok(NativeSoundDriver {
        profile: NativeSoundProfile {
            libsd_sha256: effect.source_identity(),
            driver_sha256: [[0; 32]; 3],
            rooms: [room; 8],
            room_table_sha256: [0; 32],
        },
        primary: SoundLane::new(effect.clone())?,
        secondary: secondary.then(|| SoundLane::new(effect)).transpose()?,
        iop_frame: 0,
        handle_counter: 15,
        wake_credits: 0,
        frame_waiting: false,
        room_state: 0,
        room_flag: false,
        requested_room: None,
        active_room: room,
        dirty: [50; 2],
        dma: None,
        wet_mask: true,
        last_command_serial: 0,
        deferred_plays: Vec::new(),
        deferred_bank_load: None,
        pending_map_bank: None,
        reported_gap: None,
    })
}

fn bank(slot: i32, alias: u32, wave: [u8; 3]) -> NativeSoundBankAdmission {
    let bytes = Arc::new(crate::voice_schedule::tests::looping_container(wave));
    NativeSoundBankAdmission {
        slot,
        kind: if slot < 0 { 3 } else { 5 },
        alias,
        content_sha256: lycoris_formats::sac::work::hash(&bytes),
        bytes,
        vocal: None,
        alternate: None,
    }
}

fn finite_bank(alias: u32) -> NativeSoundBankAdmission {
    let mut admission = bank(-1, alias, [0x77, 0x25, 0xb3]);
    let bytes = Arc::make_mut(&mut admission.bytes);
    // Native gate-is-delta note60, gate1, velocity127, followed by actual EOS.
    // The ADPCM body itself loops until key-off; no stop request ends it.
    bytes[0x38..0x3f].copy_from_slice(&[60, 1, 127, 0xb0, 0, 0x7f, 0]);
    admission.content_sha256 = lycoris_formats::sac::work::hash(bytes);
    admission
}

fn play(bank: i32, alias: u32) -> NativeSePlay {
    NativeSePlay {
        bank,
        id: alias,
        packed: if bank < 0 {
            0x2000_0000
        } else {
            0x3000_0000 | alias
        },
        positional: false,
        spatial: None,
        params: lycoris_engine::world::audio::SeParams {
            p5: 0,
            p6: 112,
            p7: 64,
            p8: 0,
        },
        reverb: 0x80,
    }
}

fn credit(frame: u64) -> BgmClockCredit {
    BgmClockCredit {
        serial: frame,
        ee_tick: frame,
        iop_frame: frame,
        kind: lycoris_engine::bgm_service::BgmCreditKind::BeforeRun,
        dma_frames: 800,
    }
}

fn digest(work: &dyn NativeSoundWork) -> [u8; 32] {
    let mut hash = lycoris_core::sha256::Sha256::new();
    work.fold_digest(&mut |word| hash.update(&word.to_le_bytes()));
    hash.finish()
}

fn same_step(left: &NativeSoundStep, right: &NativeSoundStep) {
    assert_eq!(left.receipts, right.receipts);
    assert_eq!(left.output.sha256, right.output.sha256);
    assert!(left.output == right.output);
    assert_eq!(digest(left.next.as_ref()), digest(right.next.as_ref()));
}

#[test]
fn file_bank_wait_keeps_hardware_alive_and_returns_original_callback_identity() -> io::Result<()> {
    let initial = driver(false)?.bind_bank(&bank(0, 0, [0x77, 0x25, 0xb3]))?;
    let live = initial.advance(
        &credit(1),
        &[(
            1,
            NativeSoundCommand::Play {
                admin: 100,
                request: play(0, 0),
            },
        )],
    )?;
    assert_eq!(
        live.receipts,
        [(
            1,
            NativeSoundReceipt::Play {
                admin: 100,
                handle: Some(16)
            }
        )]
    );
    let missing = play(-1, 1001);
    let before = digest(live.next.as_ref());
    let waiting = live.next.advance(
        &credit(2),
        &[
            (
                2,
                NativeSoundCommand::Play {
                    admin: 200,
                    request: missing,
                },
            ),
            (
                3,
                NativeSoundCommand::Query {
                    request: 9,
                    rows: vec![(100, 16)],
                },
            ),
        ],
    )?;
    assert_eq!(digest(live.next.as_ref()), before);
    assert_eq!(
        waiting.receipts,
        [(
            3,
            NativeSoundReceipt::Query {
                request: 9,
                rows: vec![(100, true)]
            }
        )]
    );
    assert_eq!(waiting.next.pending_bank_demands(), [missing]);
    assert_eq!(waiting.output.sounding_se, 1);
    assert!(
        waiting
            .output
            .pcm
            .iter()
            .flatten()
            .any(|sample| *sample != 0)
    );
    let mut held = waiting.next;
    for frame in 3..=4 {
        let result = held.advance(&credit(frame), &[])?;
        assert!(result.receipts.is_empty());
        assert_eq!(result.next.iop_frame(), frame);
        assert!(
            result
                .output
                .pcm
                .iter()
                .flatten()
                .any(|sample| *sample != 0)
        );
        held = result.next;
    }
    let prepared = held.bind_bank(&bank(-1, 1001, [0x13, 0x57, 0x79]))?;
    assert_eq!(prepared.iop_frame(), held.iop_frame());
    assert!(prepared.pending_bank_demands().is_empty());
    assert_eq!(held.pending_bank_demands(), [missing]);
    let commands = [(
        4,
        NativeSoundCommand::Play {
            admin: 101,
            request: play(0, 0),
        },
    )];
    let resumed = prepared.advance(&credit(5), &commands)?;
    let replayed = prepared.advance(&credit(5), &commands)?;
    same_step(&resumed, &replayed);
    assert_eq!(
        resumed.receipts,
        [
            (
                2,
                NativeSoundReceipt::Play {
                    admin: 200,
                    handle: Some(17)
                }
            ),
            (
                4,
                NativeSoundReceipt::Play {
                    admin: 101,
                    handle: Some(18)
                }
            ),
        ]
    );
    assert_eq!(
        (resumed.output.sounding_se, resumed.output.sounding_voice),
        (2, 1)
    );
    let next = resumed.next.advance(
        &credit(6),
        &[(
            5,
            NativeSoundCommand::Query {
                request: 10,
                rows: vec![(200, 17)],
            },
        )],
    )?;
    assert_eq!(
        next.receipts,
        [(
            5,
            NativeSoundReceipt::Query {
                request: 10,
                rows: vec![(200, true)]
            }
        )]
    );
    Ok(())
}

#[test]
fn prepared_bank_waits_for_actual_dma_resume_and_replays_the_pending_cut() -> io::Result<()> {
    let initial = driver(false)?;
    let missing = play(-1, 1001);
    let waiting = initial.advance(
        &credit(1),
        &[
            (
                1,
                NativeSoundCommand::Play {
                    admin: 8,
                    request: missing,
                },
            ),
            (
                2,
                NativeSoundCommand::SetReverb {
                    request: 9,
                    parameters: initial.profile.rooms[0],
                },
            ),
        ],
    )?;
    let mut work = waiting
        .next
        .bind_bank(&bank(-1, 1001, [0x13, 0x57, 0x79]))?;
    for frame in 2..=3 {
        let before = digest(work.as_ref());
        let result = work.advance(&credit(frame), &[])?;
        let replayed = work.advance(&credit(frame), &[])?;
        same_step(&result, &replayed);
        assert_eq!(digest(work.as_ref()), before);
        assert!(result.receipts.is_empty());
        assert_eq!(result.output.sounding_voice, 0);
        work = result.next;
    }
    let resumed = work.advance(&credit(4), &[])?;
    assert_eq!(
        resumed.receipts,
        [(
            1,
            NativeSoundReceipt::Play {
                admin: 8,
                handle: Some(16)
            }
        )]
    );
    assert_eq!(resumed.output.sounding_voice, 1);
    assert!(
        resumed
            .output
            .writes
            .iter()
            .any(|write| write.sample_offset == 674
                && matches!(
                    write.write,
                    NativeReverbWrite::SetEffectAttr {
                        depth: [16383, 16383],
                        ..
                    }
                ))
    );
    let next = resumed.next.advance(
        &credit(5),
        &[(
            3,
            NativeSoundCommand::Query {
                request: 10,
                rows: vec![(8, 16)],
            },
        )],
    )?;
    assert_eq!(
        next.receipts,
        [(
            3,
            NativeSoundReceipt::Query {
                request: 10,
                rows: vec![(8, true)]
            }
        )]
    );
    Ok(())
}

#[test]
fn missing_bank_rows_are_bounded_and_rejected_credit_preserves_checkpoint() -> io::Result<()> {
    let initial = driver(false)?;
    let commands: Vec<_> = (1..=60u64)
        .map(|serial| {
            (
                serial,
                NativeSoundCommand::Play {
                    admin: serial,
                    request: play(-1, 1000 + serial as u32),
                },
            )
        })
        .collect();
    let waiting = initial.advance(&credit(1), &commands)?;
    assert_eq!(waiting.next.pending_bank_demands().len(), 60);
    assert!(waiting.receipts.is_empty());
    let before = digest(waiting.next.as_ref());
    let fault = waiting
        .next
        .advance(
            &credit(2),
            &[(
                61,
                NativeSoundCommand::Play {
                    admin: 61,
                    request: play(-1, 2001),
                },
            )],
        )
        .err()
        .unwrap();
    assert_eq!(fault.kind(), io::ErrorKind::InvalidData);
    assert_eq!(digest(waiting.next.as_ref()), before);
    Ok(())
}

#[test]
fn deferred_requests_keep_fifo_order_when_later_bank_is_prepared_first() -> io::Result<()> {
    let initial = driver(false)?;
    let first = play(-1, 1001);
    let second = play(-1, 1002);
    let waiting = initial.advance(
        &credit(1),
        &[
            (
                1,
                NativeSoundCommand::Play {
                    admin: 1,
                    request: first,
                },
            ),
            (
                2,
                NativeSoundCommand::Play {
                    admin: 2,
                    request: second,
                },
            ),
        ],
    )?;
    let later = waiting
        .next
        .bind_bank(&bank(-1, 1002, [0x77, 0x25, 0xb3]))?;
    assert_eq!(later.pending_bank_demands(), [first]);
    let held = later.advance(&credit(2), &[])?;
    assert!(held.receipts.is_empty());
    let ready = held.next.bind_bank(&bank(-1, 1001, [0x13, 0x57, 0x79]))?;
    let resumed = ready.advance(&credit(3), &[])?;
    assert_eq!(
        resumed.receipts,
        [
            (
                1,
                NativeSoundReceipt::Play {
                    admin: 1,
                    handle: Some(16)
                }
            ),
            (
                2,
                NativeSoundReceipt::Play {
                    admin: 2,
                    handle: Some(17)
                }
            ),
        ]
    );
    assert_eq!(resumed.output.sounding_voice, 2);
    Ok(())
}

#[test]
fn resident_reattachment_checks_current_selection_and_retains_old_voice_body() -> io::Result<()> {
    let mut lane = SoundLane::new(crate::reverb::tests::profile())?;
    let first = bank(1, 100, [0x77, 0x25, 0xb3]);
    let other = bank(1, 100, [0x13, 0x57, 0x79]);
    lane.bind(&first, false, &[])?;
    let old_index = lane.banks.index_of_slot(1).unwrap();
    assert!(lane.play(play(1, 0), 16)?);
    lane.begin_frame();
    lane.publish_frame();
    lane.bind(&other, false, &[])?;
    let middle_index = lane.banks.index_of_slot(1).unwrap();
    assert_ne!(middle_index, old_index);
    lane.bind(&first, false, &[])?;
    let current_index = lane.banks.index_of_slot(1).unwrap();
    assert_ne!(
        current_index, old_index,
        "a retained historic hash cannot suppress a new current admission"
    );
    assert_ne!(current_index, middle_index);
    assert!(lane.mixer.references_bank(old_index));
    assert_eq!(
        lane.banks.bank(current_index).unwrap().bytes(),
        first.bytes.as_slice()
    );
    let count = lane.bindings.len();
    let capacity = lane.banks.index_capacity();
    lane.bind(&first, false, &[])?;
    assert_eq!(lane.banks.index_of_slot(1), Some(current_index));
    assert_eq!(lane.banks.index_capacity(), capacity);
    assert!(lane.bindings.len() <= count);
    assert_eq!(
        lane.bindings
            .iter()
            .filter(|bank| bank.index == current_index)
            .count(),
        1
    );
    assert!(lane.mixer.references_bank(old_index));
    Ok(())
}

#[test]
fn selected_vocal_or_secondary_content_changes_force_effective_reattachment() -> io::Result<()> {
    let mut lane = SoundLane::new(crate::reverb::tests::profile())?;
    let mut admission = bank(1, 100, [0x77, 0x25, 0xb3]);
    let vocal = bank(-1, 1001, [0x13, 0x57, 0x79]);
    admission.vocal = Some(lycoris_engine::native_sound::NativeVocalBank {
        content_sha256: vocal.content_sha256,
        bytes: vocal.bytes.clone(),
        programs: vec![0].into(),
    });
    lane.bind(&admission, false, &[])?;
    let first = lane.banks.index_of_slot(1).unwrap();
    let changed = bank(-1, 1001, [0x39, 0x51, 0x97]);
    admission.vocal.as_mut().unwrap().content_sha256 = changed.content_sha256;
    admission.vocal.as_mut().unwrap().bytes = changed.bytes.clone();
    lane.bind(&admission, false, &[])?;
    let second = lane.banks.index_of_slot(1).unwrap();
    assert_ne!(first, second);
    assert_ne!(lane.bindings[0].hash, lane.bindings[1].hash);

    let mut dual = driver(true)?;
    let mut admission = bank(-1, 1001, [0x77, 0x25, 0xb3]);
    admission.alternate = Some(lycoris_engine::native_sound::NativeVocalBank {
        content_sha256: vocal.content_sha256,
        bytes: vocal.bytes,
        programs: Vec::new().into(),
    });
    dual.primary.bind(&admission, false, &[])?;
    dual.secondary
        .as_mut()
        .unwrap()
        .bind(&admission, true, &[])?;
    let primary = dual.primary.banks.file_index(-1, 1001).unwrap();
    let alternate = dual
        .secondary
        .as_ref()
        .unwrap()
        .banks
        .file_index(-1, 1001)
        .unwrap();
    assert!(dual.primary.play(play(-1, 1001), 16)?);
    dual.primary.begin_frame();
    dual.primary.publish_frame();
    let lane = dual.secondary.as_mut().unwrap();
    assert!(lane.play(play(-1, 1001), 16)?);
    lane.begin_frame();
    lane.publish_frame();
    admission.alternate.as_mut().unwrap().content_sha256 = changed.content_sha256;
    admission.alternate.as_mut().unwrap().bytes = changed.bytes;
    dual.primary.bind(&admission, false, &[])?;
    dual.secondary
        .as_mut()
        .unwrap()
        .bind(&admission, true, &[])?;
    assert_eq!(dual.primary.banks.file_index(-1, 1001), Some(primary));
    assert_ne!(
        dual.secondary.as_ref().unwrap().banks.file_index(-1, 1001),
        Some(alternate)
    );
    assert!(
        dual.secondary
            .as_ref()
            .unwrap()
            .mixer
            .references_bank(alternate)
    );
    Ok(())
}

#[test]
fn usa_tap_file_aliases_retire_after_natural_eos_without_exhausting64_slots() -> io::Result<()> {
    let mut lane = SoundLane::new(crate::reverb::tests::profile())?;
    lane.bind(&bank(0, 0, [0x13, 0x57, 0x79]), false, &[])?;
    let resident = lane.banks.index_of_slot(0).unwrap();
    let fixture = finite_bank(1000);
    let parsed = lycoris_formats::seqw::Seqw::parse(&fixture.bytes)?;
    let record = parsed.sequence_record(0)?;
    let track = parsed.track(&record, 0)?;
    assert!(track.ended && !track.truncated);
    assert!(matches!(
        track.commands[0].kind,
        lycoris_formats::seqw::CommandKind::GatedNote { gate: 1, .. }
    ));

    // Exceed the physical source-domain bound through naturally finished
    // files. Current resident selection stays retained throughout.
    for ordinal in 0..96u32 {
        let alias = 1000 + ordinal;
        lane.bind(&finite_bank(alias), false, &[])?;
        assert!(lane.play(play(-1, alias), 16 + ordinal as i32)?);
        let index = lane.banks.file_index(-1, alias).unwrap();
        let mut ended = false;
        for _ in 0..4 {
            lane.begin_frame();
            lane.publish_frame();
            for _ in 0..800 {
                lane.render_sample(true)?;
            }
            if lane.live_slot(16 + ordinal as i32).is_none() && !lane.mixer.references_bank(index) {
                ended = true;
                break;
            }
        }
        assert!(
            ended,
            "finite authored file {alias} never naturally retired"
        );
        assert_eq!(lane.banks.index_of_slot(0), Some(resident));
        assert_eq!(lane.bindings.len(), 2);
        assert_eq!(lane.banks.index_capacity(), 2);
        lane.validate_bindings()?;
    }
    Ok(())
}

#[test]
fn fresh_file_reservations_survive_same_wake_preparation_and_bound_replay() -> io::Result<()> {
    let mut held: Arc<dyn NativeSoundWork> = Arc::new(driver(false)?);
    for ordinal in 0..BANKS as u32 {
        held = held.bind_bank(&bank(-1, 1000 + ordinal, [0x77, 0x25, 0xb3]))?;
    }
    let before = digest(held.as_ref());
    let fault = held
        .bind_bank(&bank(-1, 2000, [0x13, 0x57, 0x79]))
        .err()
        .expect("unattempted source reservations must retain the64-slot bound");
    assert_eq!(fault.kind(), io::ErrorKind::Other);
    assert_eq!(digest(held.as_ref()), before);
    // A changed immutable body replaces the same not-yet-attempted selection;
    // sibling preparations remain reserved until their own real requests.
    held = held.bind_bank(&bank(-1, 1000, [0x13, 0x57, 0x79]))?;
    for ordinal in 0..BANKS as u32 {
        assert!(held.bank_prepared(play(-1, 1000 + ordinal)));
    }
    let commands: Vec<_> = (0..6u64)
        .map(|ordinal| {
            (
                ordinal + 1,
                NativeSoundCommand::Play {
                    admin: ordinal,
                    request: play(-1, 1000 + ordinal as u32),
                },
            )
        })
        .collect();
    let expected = held.advance(&credit(1), &commands)?;
    let restored = held.advance(&credit(1), &commands)?;
    same_step(&expected, &restored);
    for ordinal in 0..6u64 {
        assert_eq!(
            expected.receipts[ordinal as usize],
            (
                ordinal + 1,
                NativeSoundReceipt::Play {
                    admin: ordinal,
                    handle: Some(16 + ordinal as i32),
                }
            )
        );
    }
    assert_eq!(expected.output.sounding_voice, 6);
    Ok(())
}

#[test]
fn room_dma_preserves_native_partial_copy_and_descriptor_credit() {
    let (mut state, initial) = DmaClear::launch(0);
    assert_eq!(
        initial,
        NativeReverbWrite::ClearWorkRange {
            offset: 0,
            halfwords: 277
        }
    );
    let mut copied = 277;
    let mut cycles = state.remaining_cycles;
    let mut writes = 1;
    loop {
        let (write, finished) = state.complete_phase();
        if let Some(NativeReverbWrite::ClearWorkRange { offset, halfwords }) = write {
            assert_eq!(offset, copied);
            copied += halfwords;
            cycles += state.remaining_cycles;
            writes += 1;
        } else {
            assert!(write.is_none());
        }
        if finished {
            break;
        }
    }
    assert_eq!(copied, MAX_WORK_HALFWORDS);
    assert_eq!(cycles, MAX_WORK_HALFWORDS * DMA_CYCLES_PER_HALFWORD);
    assert_eq!(writes, 193);
    assert_eq!(cycles.div_ceil(IOP_CYCLES_PER_SAMPLE), 1537);
}

#[test]
fn second_core_launch_preserves_descriptor_order_and_clock() {
    let (first, _) = DmaClear::launch(0);
    let (second, clear) = DmaClear::launch(1);
    assert_eq!(second.remaining_cycles, first.remaining_cycles);
    assert_eq!(second.core, 1);
    assert_eq!(second.descriptor, 0);
    assert_eq!(
        clear,
        NativeReverbWrite::ClearWorkRange {
            offset: 0,
            halfwords: 277
        }
    );
}

#[test]
fn usa_csm_speaker_change_refreshes_keyed_se_and_dialogue_in_both_lanes() -> io::Result<()> {
    let mut voice = bank(-1, 1001, [0x13, 0x57, 0x79]);
    voice.alternate = Some(lycoris_engine::native_sound::NativeVocalBank {
        content_sha256: voice.content_sha256,
        bytes: voice.bytes.clone(),
        programs: Arc::from([]),
    });
    let initial = driver(true)?
        .bind_bank(&bank(0, 0, [0x77, 0x25, 0xb3]))?
        .bind_bank(&voice)?;
    let mut se = play(0, 0);
    let mut spoken = play(-1, 1001);
    se.params.p7 = 0;
    spoken.params.p7 = 0;
    let start = initial.advance(
        &credit(1),
        &[
            (
                1,
                NativeSoundCommand::Play {
                    admin: 10,
                    request: se,
                },
            ),
            (
                2,
                NativeSoundCommand::Play {
                    admin: 11,
                    request: spoken,
                },
            ),
        ],
    )?;
    // Source Stereo pan0 has right0; Mono uses fixed90 on both factors.
    // Both fixture zones have equal64 volume factors and dry routing.
    assert!(start.output.pcm.iter().all(|pair| pair[1] == 0));
    assert!(start.output.pcm.iter().any(|pair| pair[0] != 0));
    assert_eq!(
        (start.output.sounding_se, start.output.sounding_voice),
        (1, 1)
    );
    let checkpoint = start.next;
    let before = digest(checkpoint.as_ref());
    let commands = [
        (3, NativeSoundCommand::Speaker { mode: 1 }),
        (
            4,
            NativeSoundCommand::Query {
                request: 12,
                rows: vec![(10, 16), (11, 17)],
            },
        ),
    ];
    let mono = checkpoint.advance(&credit(2), &commands)?;
    let restored = checkpoint.advance(&credit(2), &commands)?;
    same_step(&mono, &restored);
    assert_eq!(digest(checkpoint.as_ref()), before);
    assert_eq!(mono.next.iop_frame(), 2);
    assert_eq!(
        mono.receipts,
        [(
            4,
            NativeSoundReceipt::Query {
                request: 12,
                rows: vec![(10, true), (11, true)],
            }
        )]
    );
    assert_eq!(
        (mono.output.sounding_se, mono.output.sounding_voice),
        (1, 1)
    );
    assert!(mono.output.pcm.iter().all(|pair| pair[0] == pair[1]));
    assert!(mono.output.pcm.iter().any(|pair| pair[0] != 0));
    assert_eq!(mono.output.alternate_sha256, Some(mono.output.sha256));
    assert!(mono.output.alternate_pcm.as_deref() == Some(mono.output.pcm.as_ref()));
    let unchanged_stereo = checkpoint.advance(&credit(2), &[])?;
    assert!(unchanged_stereo.output.pcm.iter().all(|pair| pair[1] == 0));
    assert_ne!(mono.output.sha256, unchanged_stereo.output.sha256);
    Ok(())
}

#[test]
fn usa_csm_speaker_during_clear_applies_only_at_actual_frame_resume() -> io::Result<()> {
    let initial = driver(true)?.bind_bank(&bank(0, 0, [0x77, 0x25, 0xb3]))?;
    let mut request = play(0, 0);
    request.params.p7 = 0;
    let live = initial.advance(
        &credit(1),
        &[(1, NativeSoundCommand::Play { admin: 10, request })],
    )?;
    let room = initial.profile().rooms[0];
    let clearing = live.next.advance(
        &credit(2),
        &[(
            2,
            NativeSoundCommand::SetReverb {
                request: 20,
                parameters: room,
            },
        )],
    )?;
    assert!(clearing.output.pcm.iter().all(|pair| pair[1] == 0));
    let pending = clearing
        .next
        .advance(&credit(3), &[(3, NativeSoundCommand::Speaker { mode: 1 })])?;
    // A source command changes retained factors; it does not bypass the
    // semaphore wait and publish new hardware voice volumes during clearing.
    assert!(pending.output.pcm.iter().all(|pair| pair[1] == 0));
    assert!(pending.output.pcm.iter().any(|pair| pair[0] != 0));
    let held = pending.next.advance(&credit(4), &[])?;
    assert!(held.output.pcm.iter().all(|pair| pair[1] == 0));
    let before = digest(held.next.as_ref());
    let resume = held.next.advance(&credit(5), &[])?;
    let replay = held.next.advance(&credit(5), &[])?;
    same_step(&resume, &replay);
    assert_eq!(digest(held.next.as_ref()), before);
    // Two end-aligned49184-halfword DMA chains take3074samples, starting
    // at credit2. Their completion is credit5 cut674, independently of EE.
    let full: Vec<_> = resume
        .output
        .writes
        .iter()
        .filter_map(|write| {
            matches!(write.write, NativeReverbWrite::SetEffectAttr { depth, .. }
            if depth == [room.depth; 2])
            .then_some((write.core, write.sample_offset))
        })
        .collect();
    assert_eq!(full, [(0, 674), (1, 674)]);
    assert!(resume.output.pcm[..674].iter().all(|pair| pair[1] == 0));
    assert!(
        resume.output.pcm[674..]
            .iter()
            .all(|pair| pair[0] == pair[1])
    );
    assert!(resume.output.pcm[674..].iter().any(|pair| pair[0] != 0));
    assert_eq!(resume.output.sounding_se, 1);
    assert_eq!(resume.output.alternate_sha256, Some(resume.output.sha256));
    assert!(resume.output.alternate_pcm.as_deref() == Some(resume.output.pcm.as_ref()));
    Ok(())
}
#[test]
fn usa_file_body_outlives_sequence_eos_until_the_physical_release_tail_ends() -> io::Result<()> {
    let mut lane = SoundLane::new(crate::reverb::tests::profile())?;
    lane.bind(&finite_bank(1001), false, &[])?;
    assert!(lane.play(play(-1, 1001), 16)?);
    let old_body = lane.banks.file_index(-1, 1001).unwrap();
    lane.begin_frame();
    lane.publish_frame();
    let mut audible = false;
    for _ in 0..800 {
        audible |= lane.render_sample(true)?.iter().any(|sample| *sample != 0);
    }
    assert!(audible);

    // Csd has consumed the gate and EOS, while the physical SPU envelope has
    // received key-off but has not rendered a release sample at this cut.
    lane.begin_frame();
    lane.publish_frame();
    assert!(lane.live_slot(16).is_none());
    assert!(!lane.synth.references_bank(old_body));
    assert!(lane.mixer.references_bank(old_body));
    let mut reference = lane.clone();
    lane.bind(&bank(-1, 1002, [0x13, 0x57, 0x79]), false, &[])?;
    assert_eq!(lane.banks.file_index(-1, 1001), Some(old_body));
    assert_eq!(
        lane.banks.bank(old_body).unwrap().bytes(),
        finite_bank(1001).bytes.as_slice()
    );
    for _ in 0..800 {
        assert_eq!(lane.render_sample(true)?, reference.render_sample(true)?);
    }
    assert!(!lane.mixer.references_bank(old_body));
    // Collection is driven by genuine source admission, not an age timer.
    lane.bind(&bank(-1, 1003, [0x39, 0x51, 0x97]), false, &[])?;
    assert_eq!(lane.banks.file_index(-1, 1001), None);
    assert!(lane.banks.file_index(-1, 1002).is_some());
    assert!(lane.banks.file_index(-1, 1003).is_some());
    lane.validate_bindings()?;
    Ok(())
}

fn limited_voice_bank(alias: u32, priority: u8) -> NativeSoundBankAdmission {
    let mut admission = bank(-1, alias, [0x77, 0x25, 0xb3]);
    let bytes = Arc::make_mut(&mut admission.bytes);
    // Csd type0x10 permits one sequence; signed priority determines admission.
    bytes[0x2e..0x30].copy_from_slice(&0x10u16.to_le_bytes());
    bytes[0x30] = priority;
    admission.content_sha256 = lycoris_formats::sac::work::hash(bytes);
    admission.alternate = Some(lycoris_engine::native_sound::NativeVocalBank {
        content_sha256: admission.content_sha256,
        bytes: admission.bytes.clone(),
        programs: Arc::from([]),
    });
    admission
}

#[test]
fn usa_native_allocation_refusal_consumes_preparation_in_both_lanes() -> io::Result<()> {
    let mut work = driver(true)?;
    let first = limited_voice_bank(1001, 64);
    work.primary.bind(&first, false, &[])?;
    work.secondary.as_mut().unwrap().bind(&first, true, &[])?;
    assert_eq!(
        work.accept_play(10, play(-1, 1001))?,
        NativeSoundReceipt::Play {
            admin: 10,
            handle: Some(16),
        }
    );
    work.primary.begin_frame();
    work.primary.publish_frame();
    work.secondary.as_mut().unwrap().begin_frame();
    work.secondary.as_mut().unwrap().publish_frame();

    let refused = limited_voice_bank(1002, 65);
    work.primary.bind(&refused, false, &[])?;
    work.secondary.as_mut().unwrap().bind(&refused, true, &[])?;
    assert_eq!(
        work.accept_play(11, play(-1, 1002))?,
        NativeSoundReceipt::Play {
            admin: 11,
            handle: Some(0),
        }
    );
    assert_eq!(work.handle_counter, 16);
    let next = limited_voice_bank(1003, 64);
    work.primary.bind(&next, false, &[])?;
    work.secondary.as_mut().unwrap().bind(&next, true, &[])?;
    for lane in [&work.primary, work.secondary.as_ref().unwrap()] {
        assert_eq!(lane.banks.file_index(-1, 1002), None);
        assert!(lane.live_slot(16).is_some());
        assert!(lane.banks.file_index(-1, 1001).is_some());
        assert!(lane.banks.file_index(-1, 1003).is_some());
    }
    work.validate()?;
    Ok(())
}

#[test]
fn fresh_file_siblings_remain_reserved_through_the_actual_dma_wake() -> io::Result<()> {
    let initial = driver(false)?;
    let room = initial.profile().rooms[0];
    let mut commands: Vec<_> = (0..6u64)
        .map(|ordinal| {
            (
                ordinal + 1,
                NativeSoundCommand::Play {
                    admin: ordinal,
                    request: play(-1, 1000 + ordinal as u32),
                },
            )
        })
        .collect();
    commands.push((
        7,
        NativeSoundCommand::SetReverb {
            request: 20,
            parameters: room,
        },
    ));
    let waiting = initial.advance(&credit(1), &commands)?;
    assert_eq!(
        waiting.receipts,
        [(
            7,
            NativeSoundReceipt::SetReverb {
                request: 20,
                accepted: true,
            }
        )]
    );
    let mut prepared = waiting.next;
    for ordinal in 0..36u32 {
        prepared = prepared.bind_bank(&bank(-1, 1000 + ordinal, [0x77, 0x25, 0xb3]))?;
    }
    for frame in 2..=3 {
        let next = prepared.advance(&credit(frame), &[])?;
        assert!(next.receipts.is_empty());
        assert_eq!(next.output.sounding_voice, 0);
        prepared = next.next;
    }
    let before = digest(prepared.as_ref());
    let ready = prepared.advance(&credit(4), &[])?;
    let restored = prepared.advance(&credit(4), &[])?;
    same_step(&ready, &restored);
    assert_eq!(digest(prepared.as_ref()), before);
    assert_eq!(ready.receipts.len(), 6);
    for ordinal in 0..6u64 {
        assert_eq!(
            ready.receipts[ordinal as usize],
            (
                ordinal + 1,
                NativeSoundReceipt::Play {
                    admin: ordinal,
                    handle: Some(16 + ordinal as i32),
                }
            )
        );
    }
    assert_eq!(ready.output.sounding_voice, 6);
    assert!(
        ready
            .output
            .writes
            .iter()
            .any(|write| write.sample_offset == 674)
    );
    Ok(())
}

fn load_bank(request: u64, bank: &NativeSoundBankAdmission) -> NativeSoundCommand {
    NativeSoundCommand::LoadBank {
        request,
        slot: bank.slot,
        kind: bank.kind,
        alias: bank.alias,
        content_sha256: bank.content_sha256,
    }
}

#[test]
fn map_preparation_recovery_preserves_an_actual_pending_rpc() -> io::Result<()> {
    let wanted = bank(8, 248, [0x77, 0x25, 0xb3]);
    let stale = bank(8, 241, [0x13, 0x57, 0x79]);
    let waiting = driver(false)?.advance(&credit(1), &[(1, load_bank(17, &wanted))])?;
    let before = digest(waiting.next.as_ref());
    assert!(waiting.next.bind_bank(&stale).is_err());
    let recovered = waiting.next.recover_bank_preparation(&stale)?.unwrap();
    assert_eq!(digest(recovered.next.as_ref()), before);
    assert_eq!(
        recovered.next.pending_bank_load_demands(),
        waiting.next.pending_bank_load_demands()
    );
    let done = recovered
        .next
        .bind_bank(&wanted)?
        .advance(&credit(2), &[])?;
    assert_eq!(
        done.receipts,
        [(
            1,
            NativeSoundReceipt::LoadBank {
                request: 17,
                slot: 8,
                kind: wanted.kind,
                alias: wanted.alias,
                content_sha256: wanted.content_sha256,
            }
        )]
    );
    assert!(done.next.bank_prepared(play(8, 0)));
    same_step(
        &done,
        &waiting.next.bind_bank(&wanted)?.advance(&credit(2), &[])?,
    );
    let mut invalid = stale;
    invalid.content_sha256[0] ^= 1;
    assert!(waiting.next.recover_bank_preparation(&invalid).is_err());
    Ok(())
}

#[test]
fn stale_unselected_map_preparation_recovers_with_diagnostic_and_exact_load() -> io::Result<()> {
    use lycoris_engine::{
        bgm_control::{
            BgmOrigin, BgmReceiptKind, BgmSourceCommand, QualifiedBgmInit, StampedBgmSourceCommand,
        },
        bgm_source::{BgmBoundary, BgmWorkBudget, BgmWorkState},
    };
    let stale = bank(8, 241, [0x77, 0x25, 0xb3]);
    let wanted = bank(8, 248, [0x13, 0x57, 0x79]);
    let mut work = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false))?;
    work.sound = Some(driver(true)?.bind_bank(&stale)?);
    let before = work.digest();
    let commands = [StampedBgmSourceCommand {
        serial: 1,
        origin: BgmOrigin::default(),
        boundary: BgmBoundary::default(),
        command: BgmSourceCommand::Sound(load_bank(23, &wanted)),
    }];
    let step = work.execute_with_sound(
        &[],
        &[wanted.clone()],
        &credit(1),
        &commands,
        BgmWorkBudget::default(),
    )?;
    assert_eq!(work.digest(), before);
    assert_eq!(step.receipts.len(), 2);
    assert_eq!(
        step.receipts[0].kind,
        BgmReceiptKind::Sound(NativeSoundReceipt::LoadBank {
            request: 23,
            slot: 8,
            kind: wanted.kind,
            alias: wanted.alias,
            content_sha256: wanted.content_sha256,
        })
    );
    assert!(
        matches!(&step.receipts[1].kind, BgmReceiptKind::Sound(NativeSoundReceipt::Unsupported { finding, detail })
        if finding == "SC17" && detail.contains("map bank preparation replaced an unfinished") && detail.contains("replace stale unselected"))
    );
    assert!(step.next.sound.as_ref().unwrap().bank_prepared(play(8, 0)));
    let replay = work.execute_with_sound(
        &[],
        &[wanted],
        &credit(1),
        &commands,
        BgmWorkBudget::default(),
    )?;
    assert_eq!(step.next.digest(), replay.next.digest());
    assert_eq!(step.receipts, replay.receipts);
    let next = step
        .next
        .execute(&[], &credit(2), &[], BgmWorkBudget::default())?;
    assert!(
        next.receipts.is_empty(),
        "recovery is reported once, without a retry loop"
    );
    assert_eq!(next.next.last_credit_serial, 2);
    Ok(())
}

#[test]
fn completed_map_readydata_readmission_does_not_create_a_phantom_load() -> io::Result<()> {
    let first = bank(8, 241, [0x77, 0x25, 0xb3]);
    let other = bank(8, 248, [0x13, 0x57, 0x79]);
    let loaded = driver(true)?.bind_bank(&first)?.advance(
        &credit(1),
        &[
            (1, load_bank(1, &first)),
            (
                2,
                NativeSoundCommand::Play {
                    admin: 1,
                    request: play(8, 0),
                },
            ),
        ],
    )?;
    // Preparation took its demand snapshot before a held credit completed
    // ReadyData. Its late admission must not recreate a task without an RPC.
    let repeated = loaded.next.bind_bank(&first)?;
    assert!(repeated.bank_prepared(play(8, 0)));
    assert_eq!(digest(repeated.as_ref()), digest(loaded.next.as_ref()));
    same_step(
        &repeated.advance(&credit(2), &[])?,
        &loaded.next.advance(&credit(2), &[])?,
    );
    let replacement = repeated.bind_bank(&other)?;
    assert!(!replacement.bank_prepared(play(8, 0)));
    let next = replacement.advance(&credit(2), &[(3, load_bank(2, &other))])?;
    assert!(next.next.bank_prepared(play(8, 0)));
    assert_eq!(
        next.receipts,
        [(
            3,
            NativeSoundReceipt::LoadBank {
                request: 2,
                slot: 8,
                kind: other.kind,
                alias: other.alias,
                content_sha256: other.content_sha256,
            }
        )]
    );
    assert_eq!(next.output.sounding_se, 1);
    Ok(())
}

#[test]
fn map_readydata_preparation_does_not_select_before_credited_load() -> io::Result<()> {
    let initial = driver(true)?;
    let admission = bank(8, 241, [0x77, 0x25, 0xb3]);
    let prepared = initial.bind_bank(&admission)?;
    assert!(!prepared.bank_prepared(play(8, 0)));
    assert_eq!(prepared.iop_frame(), 0);
    assert_ne!(digest(prepared.as_ref()), digest(&initial));
    assert!(prepared.retained_bytes() >= initial.retained_bytes() + admission.bytes.len());
    // Preparing the actual body advances neither Csd nor the EE task4 owner.
    let waiting = prepared.advance(&credit(1), &[])?;
    assert!(waiting.receipts.is_empty());
    assert_eq!(waiting.output.sounding_se, 0);
    assert!(waiting.output.pcm.iter().all(|sample| *sample == [0; 2]));
    assert!(!waiting.next.bank_prepared(play(8, 0)));
    let checkpoint = waiting.next.clone();
    let commands = [
        (1, load_bank(9, &admission)),
        (
            2,
            NativeSoundCommand::Play {
                admin: 3,
                request: play(8, 0),
            },
        ),
    ];
    let loaded = checkpoint.advance(&credit(2), &commands)?;
    assert_eq!(
        loaded.receipts,
        [
            (
                1,
                NativeSoundReceipt::LoadBank {
                    request: 9,
                    slot: 8,
                    kind: admission.kind,
                    alias: 241,
                    content_sha256: admission.content_sha256,
                }
            ),
            (
                2,
                NativeSoundReceipt::Play {
                    admin: 3,
                    handle: Some(16)
                }
            ),
        ]
    );
    assert!(loaded.next.bank_prepared(play(8, 0)));
    assert_eq!(loaded.output.sounding_se, 1);
    assert!(loaded.output.pcm.iter().any(|sample| *sample != [0; 2]));
    same_step(&loaded, &checkpoint.advance(&credit(2), &commands)?);
    Ok(())
}

#[test]
fn map_readydata_replacement_preserves_keyed_tail_until_exact_selection() -> io::Result<()> {
    let first = bank(8, 241, [0x77, 0x25, 0xb3]);
    let other = bank(8, 242, [0x13, 0x57, 0x79]);
    let work = driver(false)?.bind_bank(&first)?;
    let first_step = work.advance(
        &credit(1),
        &[
            (1, load_bank(1, &first)),
            (
                2,
                NativeSoundCommand::Play {
                    admin: 1,
                    request: play(8, 0),
                },
            ),
        ],
    )?;
    let prepared = first_step.next.bind_bank(&other)?;
    assert!(!prepared.bank_prepared(play(8, 0)));
    let hold = prepared.advance(&credit(2), &[])?;
    let original = first_step.next.advance(&credit(2), &[])?;
    assert_eq!(hold.output.pcm, original.output.pcm);
    assert_eq!(hold.output.sounding_se, 1);
    let loaded = hold.next.advance(
        &credit(3),
        &[
            (3, load_bank(2, &other)),
            (
                4,
                NativeSoundCommand::Play {
                    admin: 2,
                    request: play(8, 0),
                },
            ),
        ],
    )?;
    assert_eq!(loaded.output.sounding_se, 2);
    let query = loaded.next.advance(
        &credit(4),
        &[(
            5,
            NativeSoundCommand::Query {
                request: 1,
                rows: vec![(1, 16), (2, 17)],
            },
        )],
    )?;
    assert_eq!(
        query.receipts,
        [(
            5,
            NativeSoundReceipt::Query {
                request: 1,
                rows: vec![(1, true), (2, true)],
            }
        )]
    );
    // Keep the immutable old checkpoint, then repeat the replacement at the
    // same credited boundary. Both stream bodies and all future DSP bits agree.
    let replay = first_step
        .next
        .bind_bank(&other)?
        .advance(&credit(2), &[])?;
    same_step(&hold, &replay);
    Ok(())
}

#[test]
fn readydata_receipt_waits_for_current_selection_and_rejects_mismatched_admission() -> io::Result<()>
{
    let first = bank(1, 100, [0x77, 0x25, 0xb3]);
    let other = bank(1, 101, [0x13, 0x57, 0x79]);
    let initial = driver(false)?;
    let waiting = initial.advance(&credit(1), &[(1, load_bank(1, &first))])?;
    assert!(waiting.receipts.is_empty());
    assert_eq!(waiting.next.pending_bank_load_demands().len(), 1);
    assert!(!waiting.next.bank_prepared(play(1, 0)));
    let selected = initial.bind_bank(&first)?.bind_bank(&other)?;
    let before = digest(selected.as_ref());
    let historical = selected.advance(&credit(1), &[(1, load_bank(1, &first))])?;
    assert!(historical.receipts.is_empty());
    assert_eq!(historical.next.pending_bank_load_demands().len(), 1);
    assert!(!historical.next.bank_prepared(play(1, 0)));
    assert_eq!(digest(selected.as_ref()), before);
    let accepted = selected.advance(&credit(1), &[(1, load_bank(1, &other))])?;
    assert_eq!(
        accepted.receipts,
        [(
            1,
            NativeSoundReceipt::LoadBank {
                request: 1,
                slot: 1,
                kind: other.kind,
                alias: 101,
                content_sha256: other.content_sha256,
            }
        )]
    );
    let map = bank(8, 241, [0x77, 0x25, 0xb3]);
    let prepared = initial.bind_bank(&map)?;
    let mut wrong = map.clone();
    wrong.content_sha256[0] ^= 1;
    let before = digest(prepared.as_ref());
    assert_eq!(
        prepared
            .advance(&credit(1), &[(1, load_bank(2, &wrong))])
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(digest(prepared.as_ref()), before);
    assert!(
        prepared
            .advance(&credit(1), &[(1, load_bank(2, &map))])?
            .next
            .bank_prepared(play(8, 0))
    );
    Ok(())
}

#[test]
fn held_readydata_wait_preserves_hardware_dma_and_original_callback_identity() -> io::Result<()> {
    let keep = bank(0, 0, [0x77, 0x25, 0xb3]);
    let map = bank(8, 241, [0x13, 0x57, 0x79]);
    let requested = NativeBankLoad {
        request: 9,
        slot: 8,
        kind: map.kind,
        alias: 241,
        content_sha256: map.content_sha256,
    };
    let initial = driver(true)?.bind_bank(&keep)?;
    let live = initial.advance(
        &credit(1),
        &[(
            1,
            NativeSoundCommand::Play {
                admin: 100,
                request: play(0, 0),
            },
        )],
    )?;
    let commands = [
        (2, load_bank(9, &map)),
        (
            3,
            NativeSoundCommand::Play {
                admin: 200,
                request: play(8, 0),
            },
        ),
        (
            4,
            NativeSoundCommand::SetReverb {
                request: 10,
                parameters: live.next.profile().rooms[0],
            },
        ),
        (
            5,
            NativeSoundCommand::Query {
                request: 11,
                rows: vec![(100, 16)],
            },
        ),
    ];
    let waiting = live.next.advance(&credit(2), &commands)?;
    assert_eq!(
        waiting.receipts,
        [
            (
                4,
                NativeSoundReceipt::SetReverb {
                    request: 10,
                    accepted: true
                }
            ),
            (
                5,
                NativeSoundReceipt::Query {
                    request: 11,
                    rows: vec![(100, true)]
                }
            ),
        ]
    );
    assert_eq!(waiting.next.pending_bank_load_demands(), [requested]);
    assert_eq!(waiting.next.pending_bank_demands(), [play(8, 0)]);
    assert_eq!(waiting.output.sounding_se, 1);
    assert!(!waiting.output.writes.is_empty());
    assert!(waiting.output.pcm.iter().any(|sample| *sample != [0; 2]));
    same_step(&waiting, &live.next.advance(&credit(2), &commands)?);
    let still_waiting = waiting.next.advance(&credit(3), &[])?;
    assert!(still_waiting.receipts.is_empty());
    assert_eq!(still_waiting.next.pending_bank_load_demands(), [requested]);
    assert_eq!(still_waiting.next.iop_frame(), 3);
    assert!(!still_waiting.output.writes.is_empty());
    assert!(
        still_waiting
            .output
            .pcm
            .iter()
            .any(|sample| *sample != [0; 2])
    );
    let checkpoint = still_waiting.next;
    let prepared = checkpoint.bind_bank(&map)?;
    assert_eq!(
        prepared.iop_frame(),
        3,
        "immutable preparation advances no source clock"
    );
    assert!(!prepared.bank_prepared(play(8, 0)));
    let resumed = prepared.advance(&credit(4), &[])?;
    assert_eq!(
        resumed.receipts,
        [(
            2,
            NativeSoundReceipt::LoadBank {
                request: 9,
                slot: 8,
                kind: map.kind,
                alias: 241,
                content_sha256: map.content_sha256,
            }
        )]
    );
    assert!(resumed.next.pending_bank_load_demands().is_empty());
    assert!(resumed.next.bank_prepared(play(8, 0)));
    assert!(
        resumed.next.pending_bank_demands().is_empty(),
        "the selected bank needs no second preparation while Csm still waits"
    );
    assert_eq!(resumed.output.sounding_se, 1);
    let replay = checkpoint.bind_bank(&map)?.advance(&credit(4), &[])?;
    same_step(&resumed, &replay);
    // The two-core clear is3074 native samples. Its actual completion cut
    // inside credit5 resumes the waiting Play; no fixed EE-frame timer does.
    let released = resumed.next.advance(&credit(5), &[])?;
    assert_eq!(
        released.receipts,
        [(
            3,
            NativeSoundReceipt::Play {
                admin: 200,
                handle: Some(17)
            }
        )]
    );
    assert_eq!(released.output.sounding_se, 2);
    assert!(released.next.pending_bank_demands().is_empty());
    same_step(&released, &replay.next.advance(&credit(5), &[])?);
    Ok(())
}

#[test]
fn deferred_readydata_exact_source_single_owner_and_clone_bounds() -> io::Result<()> {
    let map = bank(8, 241, [0x77, 0x25, 0xb3]);
    let other = bank(8, 242, [0x13, 0x57, 0x79]);
    let waiting = driver(false)?.advance(&credit(1), &[(7, load_bank(9, &map))])?;
    assert!(waiting.receipts.is_empty());
    let before = digest(waiting.next.as_ref());
    assert_eq!(
        waiting.next.bind_bank(&other).err().unwrap().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(digest(waiting.next.as_ref()), before);
    assert_eq!(
        waiting
            .next
            .advance(&credit(2), &[(8, load_bank(10, &other))])
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(digest(waiting.next.as_ref()), before);
    let pending = waiting.next.bind_bank(&map)?;
    let loaded = pending.advance(&credit(2), &[])?;
    assert_eq!(
        loaded.receipts,
        [(
            7,
            NativeSoundReceipt::LoadBank {
                request: 9,
                slot: 8,
                kind: map.kind,
                alias: 241,
                content_sha256: map.content_sha256,
            }
        )]
    );
    assert!(loaded.next.pending_bank_load_demands().is_empty());
    assert!(loaded.next.bank_prepared(play(8, 0)));
    same_step(&loaded, &pending.advance(&credit(2), &[])?);
    let mut invalid = driver(false)?;
    invalid.deferred_bank_load = Some(DeferredBankLoad {
        serial: 7,
        request: NativeBankLoad {
            request: 9,
            slot: 8,
            kind: map.kind,
            alias: 241,
            content_sha256: map.content_sha256,
        },
    });
    assert_eq!(
        invalid.validate().err().unwrap().kind(),
        io::ErrorKind::InvalidData
    );
    invalid.last_command_serial = 7;
    invalid.validate()?;
    invalid.deferred_bank_load.as_mut().unwrap().request.slot = 9;
    assert_eq!(
        invalid.validate().err().unwrap().kind(),
        io::ErrorKind::InvalidData
    );
    Ok(())
}

#[path = "bank_identity_tests.rs"]
mod bank_identity_tests;
