use super::*;

// Test-only numerical libsd rows; the public constructor parses the embedded
// tables. Source integration separately exercises that path.
fn driver(secondary: bool) -> io::Result<NativeSoundDriver> {
    let effect = crate::reverb::tests::profile();
    let room = RoomParameters {
        mode: 5,
        depth: 0x3fff,
        delay: 0,
        feedback: 0,
        distance_curve: [1, 126, 100, 2500],
    };
    let mut lanes: [Option<SoundLane>; RECORDING_LANES] = Default::default();
    if secondary {
        lanes[0] = Some(SoundLane::new(effect.clone())?);
    }
    Ok(NativeSoundDriver {
        profile: NativeSoundProfile { rooms: [room; 8] },
        primary: SoundLane::new(effect)?,
        secondary: lanes,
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
        alternates: Default::default(),
    }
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
        in_world: true,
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
    let mut hash = lycoris_core::digest::Digest::new();
    work.fold_digest(&mut |word| hash.update(&word.to_le_bytes()));
    hash.finish()
}

fn same_step(left: &NativeSoundStep, right: &NativeSoundStep) {
    assert_eq!(left.receipts, right.receipts);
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
fn room_dma_preserves_partial_copy_and_descriptor_credit() {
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
fn csm_speaker_change_refreshes_keyed_se_and_dialogue_in_both_lanes() -> io::Result<()> {
    let mut voice = bank(-1, 1001, [0x13, 0x57, 0x79]);
    voice.alternates[0] = Some(lycoris_engine::native_sound::NativeVocalBank {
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
    assert!(mono.output.alternate_pcm[0].as_deref() == Some(mono.output.pcm.as_ref()));
    let unchanged_stereo = checkpoint.advance(&credit(2), &[])?;
    assert!(unchanged_stereo.output.pcm.iter().all(|pair| pair[1] == 0));
    assert!(mono.output.pcm != unchanged_stereo.output.pcm);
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
fn absent_file_source_retires_its_play_silently_without_a_native_handle() -> io::Result<()> {
    // Kind-3 alias 0 is a zero-sized slot in a modded voice table; the sound-data
    // lookup fails it, and the play request returns before any driver call.
    let missing = play(-1, 0);
    let ask = |admin: u64, serial: u64| {
        (
            serial,
            NativeSoundCommand::Play {
                admin,
                request: missing,
            },
        )
    };
    let waiting = driver(true)?.advance(&credit(1), &[ask(300, 1)])?;
    assert!(waiting.receipts.is_empty());
    assert_eq!(waiting.next.pending_bank_demands(), [missing]);
    let absent = NativeSoundBankAdmission::absent(-1, 3, 0);
    let answered = waiting.next.bind_bank(&absent)?;
    assert!(answered.bank_prepared(missing));
    assert!(answered.pending_bank_demands().is_empty());
    let retired = answered.advance(&credit(2), &[ask(301, 2)])?;
    assert_eq!(
        retired.receipts,
        [
            (
                1,
                NativeSoundReceipt::Play {
                    admin: 300,
                    handle: None
                }
            ),
            (
                2,
                NativeSoundReceipt::Play {
                    admin: 301,
                    handle: None
                }
            ),
        ]
    );
    // Nothing reached either lane: both outputs equal an idle driver's.
    let idle = driver(true)?
        .advance(&credit(1), &[])?
        .next
        .advance(&credit(2), &[])?;
    assert!(retired.output.pcm == idle.output.pcm);
    assert!(retired.output.alternate_pcm == idle.output.alternate_pcm);
    assert_eq!(
        (retired.output.sounding_se, retired.output.sounding_voice),
        (0, 0)
    );
    // No driver handle was consumed, and the mark left with its plays: a later
    // request asks its preparation again.
    let keep = bank(0, 0, [0x77, 0x25, 0xb3]);
    let next = retired.next.bind_bank(&keep)?.advance(
        &credit(3),
        &[(
            3,
            NativeSoundCommand::Play {
                admin: 302,
                request: play(0, 0),
            },
        )],
    )?;
    assert_eq!(
        next.receipts,
        [(
            3,
            NativeSoundReceipt::Play {
                admin: 302,
                handle: Some(16)
            }
        )]
    );
    let again = next.next.advance(&credit(4), &[ask(303, 4)])?;
    assert!(again.receipts.is_empty());
    assert_eq!(again.next.pending_bank_demands(), [missing]);
    // Only a file source has an absent form.
    let resident = NativeSoundBankAdmission { slot: 1, ..absent };
    assert!(driver(false)?.bind_bank(&resident).is_err());
    Ok(())
}

/// A resident bank whose sample ends without a repeat at body block `last`.
fn one_shot(slot: i32, last: usize, wave: [u8; 3]) -> NativeSoundBankAdmission {
    let mut bytes = crate::voice_schedule::tests::looping_container(wave);
    // The body's three blocks start at 0x80; a block's second byte holds its
    // loop flags.
    for block in 1..3 {
        bytes[0x80 + block * 16 + 1] = u8::from(block == last);
    }
    let bytes = Arc::new(bytes);
    NativeSoundBankAdmission {
        slot,
        kind: 5,
        alias: 0,
        content_sha256: lycoris_formats::sac::work::hash(&bytes),
        bytes,
        vocal: None,
        alternates: Default::default(),
    }
}

/// The primary lane's free-voice ring, read from its synth's future words:
/// four master words, the external-reverb tag and two random words come
/// first.
fn free_ring(work: &NativeSoundDriver) -> Vec<usize> {
    let mut words = Vec::new();
    work.primary.synth.fold_future(&mut |word| words.push(word));
    assert_eq!(words[4], 0x5256_4231, "qualified reverb tag");
    let count = words[7] as usize;
    (0..count)
        .map(|entry| words[9 + entry * 2] as usize)
        .collect()
}

/// A room clear's first descriptor launched after the credit's own wake.
fn relaunches(write: &StampedNativeReverbWrite) -> bool {
    let first = NativeReverbWrite::ClearWorkRange {
        offset: 0,
        halfwords: 277,
    };
    write.core == 0 && write.sample_offset != 0 && write.write == first
}

/// One credit both ways: whole-span mixing once no effect DMA is in flight,
/// and one sample at a time throughout. Command replies, every output bit and the
/// whole driver state must agree.
fn both_ways(
    work: &NativeSoundDriver,
    frame: u64,
    commands: &[(u64, NativeSoundCommand)],
) -> io::Result<Credited> {
    let (next, receipts, output) = work.advance_with(&credit(frame), commands, true)?;
    let (single, single_receipts, single_output) =
        work.advance_with(&credit(frame), commands, false)?;
    assert_eq!(receipts, single_receipts, "credit {frame}");
    assert!(output == single_output, "credit {frame} output differs");
    assert_eq!(digest(&next), digest(&single), "credit {frame} state");
    Ok((next, receipts, output))
}

/// The commands of one credit in the block comparison. `handle` names an
/// accepted Play's handle by its admin row.
fn scheduled(frame: u64, handle: impl Fn(u64) -> i32) -> Vec<NativeSoundCommand> {
    let ask = |admin: u64, bank: i32, alias: u32| NativeSoundCommand::Play {
        admin,
        request: play(bank, alias),
    };
    let echo = RoomParameters {
        mode: 7,
        depth: 0x2400,
        delay: 0x7f,
        feedback: 0x50,
        distance_curve: [1, 126, 100, 2500],
    };
    match frame {
        // The shorter one-shot takes the higher voices and finishes first.
        1 => vec![ask(1, 1, 0), ask(2, 2, 0)],
        3 => vec![ask(3, 0, 0), ask(4, -1, 1001)],
        4 => vec![NativeSoundCommand::Stack {
            handle: handle(3),
            pushed: true,
            fade: 30,
        }],
        5 => vec![NativeSoundCommand::SetReverb {
            request: 1,
            parameters: echo,
        }],
        // A second room during the first clear starts the moment it ends.
        6 => vec![
            NativeSoundCommand::SetReverb {
                request: 2,
                parameters: RoomParameters {
                    mode: 2,
                    depth: -0x1800,
                    ..echo
                },
            },
            ask(5, 1, 0),
        ],
        7 => vec![NativeSoundCommand::Stop {
            handle: handle(4),
            fade: 0,
        }],
        14 => vec![ask(6, 2, 0), ask(7, 0, 0), ask(8, 1, 0)],
        15 => vec![
            NativeSoundCommand::Stack {
                handle: handle(3),
                pushed: false,
                fade: 0,
            },
            NativeSoundCommand::Speaker { mode: 1 },
        ],
        16 => vec![
            NativeSoundCommand::Stop {
                handle: handle(7),
                fade: 20,
            },
            ask(9, -1, 1001),
        ],
        18 => vec![ask(10, 1, 0), ask(11, 2, 0)],
        20 => vec![NativeSoundCommand::SetReverb {
            request: 3,
            parameters: RoomParameters { mode: 5, ..echo },
        }],
        27 => vec![
            NativeSoundCommand::Stop {
                handle: handle(3),
                fade: 0,
            },
            ask(12, 0, 0),
            ask(13, 2, 0),
        ],
        _ => Vec::new(),
    }
}

#[test]
fn whole_span_mixing_matches_one_sample_rendering_through_room_dma() -> io::Result<()> {
    let mut voice = bank(-1, 1001, [0x13, 0x57, 0x79]);
    voice.alternates[0] = Some(lycoris_engine::native_sound::NativeVocalBank {
        content_sha256: voice.content_sha256,
        bytes: voice.bytes.clone(),
        programs: Arc::from([]),
    });
    let bound = driver(true)?
        .bind_bank(&bank(0, 0, [0x77, 0x25, 0xb3]))?
        .bind_bank(&voice)?
        .bind_bank(&one_shot(1, 2, [0x31, 0x42, 0x53]))?
        .bind_bank(&one_shot(2, 1, [0x64, 0x15, 0x27]))?;
    let mut work: NativeSoundDriver = lycoris_core::snapshot::decode(&bound.snapshot()?, None)?;
    let mut handles = BTreeMap::new();
    let mut serial = 0u64;
    let (mut whole, mut resumed, mut chained) = (0, 0, 0);
    for frame in 1..=32 {
        let commands = scheduled(frame, |admin| handles.get(&admin).copied().unwrap_or(0))
            .into_iter()
            .map(|command| {
                serial += 1;
                (serial, command)
            })
            .collect::<Vec<_>>();
        let in_flight = work.dma.is_some();
        let (next, receipts, output) = both_ways(&work, frame, &commands)?;
        for (_, receipt) in &receipts {
            if let NativeSoundReceipt::Play {
                admin,
                handle: Some(handle),
            } = receipt
            {
                handles.insert(*admin, *handle);
            }
        }
        if !in_flight && output.writes.is_empty() {
            whole += 1;
        }
        if in_flight && next.dma.is_none() {
            resumed += 1;
        }
        if output.writes.iter().any(relaunches) {
            chained += 1;
        }
        if frame == 3 {
            // The one-shots went back to the free ring behind its never-used
            // voices, the shorter one's higher voices first.
            let ring = free_ring(&next);
            let after = ring
                .iter()
                .position(|voice| *voice == 47)
                .map_or(0, |at| at + 1);
            assert!(!ring[after..].is_sorted(), "{ring:?}");
        }
        work = next;
    }
    assert!(whole > 0 && resumed >= 2 && chained >= 1);
    Ok(())
}

#[path = "bank_identity_tests.rs"]
mod bank_identity_tests;

#[path = "rebind_tests.rs"]
mod rebind_tests;

#[path = "snapshot_tests.rs"]
mod snapshot_tests;

#[test]
fn world_plays_carry_a_haptic_share_and_interface_plays_none() -> io::Result<()> {
    let run = |in_world: bool| -> io::Result<(Vec<[i16; 2]>, bool)> {
        let mut work = driver(false)?.bind_bank(&bank(0, 0, [0x77, 0x25, 0xb3]))?;
        let mut pcm = Vec::new();
        let mut felt = false;
        for frame in 1..=6 {
            let commands = if frame == 1 {
                vec![(
                    1,
                    NativeSoundCommand::Play {
                        admin: 100,
                        request: NativeSePlay {
                            in_world,
                            ..play(0, 0)
                        },
                    },
                )]
            } else {
                Vec::new()
            };
            let step = work.advance(&credit(frame), &commands)?;
            pcm.extend_from_slice(&step.output.pcm);
            felt |= step.output.felt_pcm.is_some();
            work = step.next;
        }
        Ok((pcm, felt))
    };
    let (world, world_felt) = run(true)?;
    let (interface, interface_felt) = run(false)?;
    assert!(world.iter().any(|frame| *frame != [0, 0]));
    assert!(world_felt);
    assert!(!interface_felt);
    assert_eq!(world, interface, "the share never changes the mix");
    Ok(())
}
