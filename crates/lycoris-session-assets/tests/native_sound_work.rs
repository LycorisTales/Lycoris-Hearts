//! Actual USA banks and IOP modules through the immutable source sound work.
//! Provider I/O finishes before advance; every step consumes one existing
//! 800-sample credit. These exercise physical arbitration and retained cuts,
//! independently of the EE manager's receipt tests.
use lycoris_core::{GameBuild, sha256::Sha256};
use lycoris_engine::{
    bgm_service::{BgmBarrierKind, BgmClockCredit, BgmCreditKind},
    native_sound::{
        NativeReverbWrite, NativeSePlay, NativeSoundBankAdmission, NativeSoundCommand,
        NativeSoundReceipt, NativeSoundStep, NativeSoundWork, StampedNativeReverbWrite,
    },
    world::{EventAssets, audio::SeParams},
};
use lycoris_formats::seqw::{CommandKind, Seqw};
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf, sync::Arc};

const VOICE_ALIAS: u32 = 10_101_001;

fn required_path(name: &str) -> io::Result<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other(format!("actual native sound acceptance requires {name}")))
}

fn source(dual: bool) -> io::Result<(SourceAssets, Arc<dyn NativeSoundWork>)> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other("actual USA sound requires LYCORIS_GAME_PATH or LYCORIS_USA_ISO")
        })?;
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);
    if dual {
        assets.attach_second_voice_source(&required_path("LYCORIS_JAPAN_ISO")?)?;
    }
    let port = assets
        .bgm_service_port()?
        .ok_or_else(|| io::Error::other("actual source service absent"))?;
    let frozen = port.freeze(BgmBarrierKind::Checkpoint)?;
    let work = frozen
        .work
        .sound
        .ok_or_else(|| io::Error::other("actual source sound was not cold-installed"))?;
    work.validate()?;
    assert_eq!(work.iop_frame(), 0);
    Ok((assets, work))
}

fn admission(
    assets: &mut SourceAssets,
    slot: i32,
    kind: u8,
    alias: u32,
) -> io::Result<NativeSoundBankAdmission> {
    assets
        .prepare_native_sound_bank(slot, kind, alias)?
        .ok_or_else(|| io::Error::other(format!("actual sound bank {slot}/{kind}/{alias} absent")))
}

fn credit(frame: u64) -> BgmClockCredit {
    BgmClockCredit {
        serial: frame,
        ee_tick: frame,
        iop_frame: frame,
        kind: BgmCreditKind::BeforeRun,
        dma_frames: 800,
    }
}

fn digest(work: &dyn NativeSoundWork) -> [u8; 32] {
    let mut hash = Sha256::new();
    work.fold_digest(&mut |word| hash.update(&word.to_le_bytes()));
    hash.finish()
}

fn step(
    work: &mut Arc<dyn NativeSoundWork>,
    commands: &[(u64, NativeSoundCommand)],
) -> io::Result<NativeSoundStep> {
    let frame = work.iop_frame() + 1;
    let before = digest(work.as_ref());
    let result = work.advance(&credit(frame), commands)?;
    assert_eq!(
        digest(work.as_ref()),
        before,
        "advance cannot mutate its retained predecessor"
    );
    assert_eq!(result.next.iop_frame(), frame);
    assert_eq!(
        (result.output.iop_frame, result.output.service_serial),
        (frame, frame)
    );
    assert_eq!(result.output.pcm.len(), 800);
    result.output.validate()?;
    assert!(
        !result
            .receipts
            .iter()
            .any(|(_, receipt)| matches!(receipt, NativeSoundReceipt::Unsupported { .. })),
        "selected authored source records must execute without an accuracy fallback"
    );
    *work = result.next.clone();
    Ok(result)
}

fn same_step(left: &NativeSoundStep, right: &NativeSoundStep) {
    assert_eq!(left.receipts, right.receipts);
    assert_eq!(left.output.sha256, right.output.sha256);
    assert_eq!(left.output.alternate_sha256, right.output.alternate_sha256);
    assert!(
        left.output == right.output,
        "replayed credit changed its PCM metadata or source write cuts"
    );
    assert_eq!(digest(left.next.as_ref()), digest(right.next.as_ref()));
    assert!(!Arc::ptr_eq(&left.next, &right.next));
}

fn play(bank: i32, id: u32, reverb: u8) -> NativeSePlay {
    NativeSePlay {
        bank,
        id,
        packed: if bank == -1 {
            0x2000_0000
        } else {
            0x3000_0000 | id
        },
        positional: false,
        spatial: None,
        params: SeParams {
            p5: 0,
            p6: 0x70,
            p7: 0x40,
            p8: 0,
        },
        reverb,
    }
}

fn play_handle(step: &NativeSoundStep, admin: u64) -> i32 {
    step.receipts
        .iter()
        .find_map(|(_, receipt)| match receipt {
            NativeSoundReceipt::Play {
                admin: found,
                handle: Some(handle),
            } if *found == admin => Some(*handle),
            _ => None,
        })
        .expect("actual Play RPC receipt must retain the administration identity")
}

fn query_rows(step: &NativeSoundStep, request: u64) -> &[(u64, bool)] {
    step.receipts
        .iter()
        .find_map(|(_, receipt)| match receipt {
            NativeSoundReceipt::Query {
                request: found,
                rows,
            } if *found == request => Some(rows.as_slice()),
            _ => None,
        })
        .expect("actual Query RPC must return its selected rows")
}

fn source_record(
    keep: &NativeSoundBankAdmission,
    id: usize,
    kind: u16,
    program: u16,
    gate: u32,
) -> io::Result<()> {
    let bank = Seqw::parse(&keep.bytes)?;
    let record = bank.sequence_record(id)?;
    assert_eq!(
        (
            record.field_06,
            record.field_08,
            record.track_count,
            record.tempo
        ),
        (kind, 32, 1, 75)
    );
    let track = bank.track(&record, 0)?;
    assert!(!track.truncated);
    assert!(track.commands.iter().any(|command| matches!(command.kind, CommandKind::ProgramChange { program: value, .. } if value == program)));
    assert!(track.commands.iter().any(|command| matches!(command.kind, CommandKind::GatedNote { gate: value, velocity, .. } if value == gate && velocity != 0)));
    Ok(())
}

#[test]
#[ignore = "requires the actual USA game source; exercises native source sound work"]
fn actual_usa_room0_preserves_dma_cuts_pending_clones_and_csm_levels() -> io::Result<()> {
    let (_, initial) = source(false)?;
    let room = initial.profile().rooms[0];
    assert_eq!(
        (room.mode, room.depth, room.delay, room.feedback),
        (5, 0x1fff, 0, 0)
    );
    assert_eq!(room.distance_curve, [1, 126, 5000, -31072]);

    let mut startup = initial.clone();
    for frame in 1..=50 {
        let result = step(&mut startup, &[])?;
        let levels: Vec<_> = result
            .output
            .writes
            .iter()
            .filter_map(|write| match write.write {
                NativeReverbWrite::OutputLevel(levels) => {
                    Some((write.core, write.sample_offset, levels))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            levels,
            if frame == 50 {
                vec![(0, 0, [16127, 16383]), (1, 0, [16127, 16383])]
            } else {
                vec![]
            }
        );
    }

    let mut work = initial;
    let commands = [
        (
            1,
            NativeSoundCommand::SetReverb {
                request: 0,
                parameters: room,
            },
        ),
        (2, NativeSoundCommand::QueryReverb { request: 1 }),
    ];
    let first = step(&mut work, &commands)?;
    assert!(first.receipts.iter().any(|(_, receipt)| matches!(
        receipt,
        NativeSoundReceipt::SetReverb {
            request: 0,
            accepted: true
        }
    )));
    assert!(
        first.receipts.iter().any(|(_, receipt)| matches!(
            receipt,
            NativeSoundReceipt::QueryReverb {
                request: 1,
                ready: true
            }
        )),
        "Csd54AC acknowledges accepted/pending, independently of the semaphore's DMA completion"
    );
    let mut writes = first.output.writes.to_vec();
    for _ in 0..3 {
        let predecessor = work.clone();
        let expected = predecessor.advance(&credit(predecessor.iop_frame() + 1), &[])?;
        let actual = step(&mut work, &[])?;
        same_step(&expected, &actual);
        writes.extend_from_slice(&actual.output.writes);
    }
    let absolute = |write: &StampedNativeReverbWrite| {
        (write.iop_frame - 1) * 800 + u64::from(write.sample_offset)
    };
    let copied: Vec<_> = writes
        .iter()
        .filter_map(|write| match write.write {
            NativeReverbWrite::ClearWorkRange { offset, halfwords } => {
                Some((write.core, absolute(write), offset, halfwords))
            }
            _ => None,
        })
        .collect();
    // Independent functional hardware prefix law: each 512-halfword descriptor
    // copies 277 at launch, 235 after 6648 cycles; 768 cycles/sample means cut+9.
    // Its duration is 16 samples. Final 32 takes one; core1 starts at 1537.
    let mut expected = Vec::new();
    for (core, start) in [(0, 0), (1, 1537)] {
        for descriptor in 0..96u32 {
            expected.push((
                core,
                start + u64::from(descriptor) * 16,
                descriptor * 512,
                277,
            ));
            expected.push((
                core,
                start + u64::from(descriptor) * 16 + 9,
                descriptor * 512 + 277,
                235,
            ));
        }
        expected.push((core, start + 1536, 49_152, 32));
    }
    assert_eq!(copied.len(), expected.len());
    for (index, (actual, expected)) in copied.iter().zip(&expected).enumerate() {
        assert_eq!(
            actual, expected,
            "independent partial-copy oracle at write {index}"
        );
    }
    let full_depth: Vec<_> = writes
        .iter()
        .filter_map(|write| match write.write {
            NativeReverbWrite::SetEffectAttr {
                mode: 5,
                depth: [8191, 8191],
                delay: 0,
                feedback: 0,
            } => Some((write.core, absolute(write))),
            _ => None,
        })
        .collect();
    assert_eq!(full_depth, [(0, 3074), (1, 3074)]);
    for frame in 5..=50 {
        let result = step(&mut work, &[])?;
        let levels: Vec<_> = result
            .output
            .writes
            .iter()
            .filter_map(|write| match write.write {
                NativeReverbWrite::OutputLevel(levels) => Some((write.core, levels)),
                _ => None,
            })
            .collect();
        assert_eq!(
            levels,
            if frame == 50 {
                vec![(0, [8063, 8191]), (1, [8063, 8191])]
            } else {
                vec![]
            },
            "pending wake credits drain after DMA without a replacement EVOL countdown"
        );
    }
    let done = step(
        &mut work,
        &[(3, NativeSoundCommand::QueryReverb { request: 2 })],
    )?;
    assert!(done.receipts.iter().any(|(_, receipt)| matches!(
        receipt,
        NativeSoundReceipt::QueryReverb {
            request: 2,
            ready: false
        }
    )));
    Ok(())
}

#[test]
#[ignore = "requires the actual USA game source; exercises native source sound work"]
fn actual_usa_push_pop_and_handle_queries_preserve_frame_driven_lifetime() -> io::Result<()> {
    let (mut assets, mut work) = source(false)?;
    let keep = admission(&mut assets, 0, 5, 0)?;
    source_record(&keep, 39, 129, 424, 193)?;
    let result = step(
        &mut work,
        &[(
            1,
            NativeSoundCommand::Play {
                admin: 0,
                request: play(0, 39, 0x80),
            },
        )],
    )?;
    let handle = play_handle(&result, 0);
    assert_eq!(
        handle, 16,
        "EE administration0 is distinct from the first native Csd incarnation16"
    );
    assert_eq!(result.output.sounding_se, 1);
    assert!(
        result
            .output
            .pcm
            .iter()
            .flatten()
            .any(|sample| *sample != 0)
    );
    let pushed = step(
        &mut work,
        &[(
            2,
            NativeSoundCommand::Stack {
                handle,
                pushed: true,
                fade: 0,
            },
        )],
    )?;
    assert!(
        pushed
            .output
            .pcm
            .iter()
            .flatten()
            .all(|sample| *sample == 0)
    );
    assert_eq!(
        pushed.output.sounding_se, 1,
        "zero gain does not retire the native physical voice"
    );
    let popped = step(
        &mut work,
        &[(
            3,
            NativeSoundCommand::Stack {
                handle,
                pushed: false,
                fade: 0,
            },
        )],
    )?;
    assert!(
        popped
            .output
            .pcm
            .iter()
            .flatten()
            .any(|sample| *sample != 0)
    );
    let retired = step(
        &mut work,
        &[
            (
                4,
                NativeSoundCommand::Query {
                    request: 10,
                    rows: vec![(0, handle), (1, 0)],
                },
            ),
            (5, NativeSoundCommand::Stop { handle, fade: 0 }),
            (
                6,
                NativeSoundCommand::Query {
                    request: 11,
                    rows: vec![(0, handle)],
                },
            ),
        ],
    )?;
    assert_eq!(query_rows(&retired, 10), [(0, true), (1, false)]);
    assert_eq!(query_rows(&retired, 11), [(0, false)]);
    let predecessor = work.clone();
    let expected = predecessor.advance(&credit(predecessor.iop_frame() + 1), &[])?;
    let actual = step(&mut work, &[])?;
    same_step(&expected, &actual);
    Ok(())
}

#[test]
#[ignore = "requires the actual USA game source; exercises native source sound work"]
fn actual_usa_dialogue_end_retires_only_its_native_handle_incarnation() -> io::Result<()> {
    let (mut assets, mut work) = source(false)?;
    let voice = admission(&mut assets, -1, 3, VOICE_ALIAS)?;
    let bank = Seqw::parse(&voice.bytes)?;
    let record = bank.sequence_record(0)?;
    let track = bank.track(&record, 0)?;
    assert_eq!(
        (
            record.field_06,
            record.field_08,
            record.track_count,
            record.tempo
        ),
        (0x305, 25, 1, 75)
    );
    assert!(track.ended && !track.truncated);
    // The authored C0 operand is0x2000; preceding controller20=1 supplies
    // native program bits14..18, yielding Csm's resolved program0x6000.
    assert!(track.commands.windows(2).any(|commands| {
        matches!(
            commands[0].kind,
            CommandKind::Control {
                controller: 0x20,
                value: 1,
                ..
            }
        ) && matches!(
            commands[1].kind,
            CommandKind::ProgramChange {
                data1: 0,
                data2: 0x40,
                program: 0x2000
            }
        )
    }));
    assert!(track.commands.iter().any(|command| matches!(
        command.kind,
        CommandKind::GatedNote {
            gate: 233,
            velocity: 127,
            ..
        }
    )));
    work = work.bind_bank(&voice)?;
    let first = step(
        &mut work,
        &[(
            1,
            NativeSoundCommand::Play {
                admin: 0,
                request: play(-1, VOICE_ALIAS, 0),
            },
        )],
    )?;
    let handle = play_handle(&first, 0);
    assert_eq!(handle, 16);
    assert_eq!(first.output.sounding_voice, 1);
    let mut serial = 2;
    let mut retired = false;
    for frame in 2..=300 {
        let result = step(
            &mut work,
            &[(
                serial,
                NativeSoundCommand::Query {
                    request: frame,
                    rows: vec![(0, handle)],
                },
            )],
        )?;
        serial += 1;
        if frame == 100 {
            let checkpoint = work.clone();
            let left = checkpoint.advance(&credit(checkpoint.iop_frame() + 1), &[])?;
            let right = checkpoint.advance(&credit(checkpoint.iop_frame() + 1), &[])?;
            same_step(&left, &right);
        }
        if query_rows(&result, frame) == [(0, false)] {
            assert_eq!(result.output.sounding_voice, 0);
            retired = true;
            break;
        }
    }
    assert!(
        retired,
        "the actual non-looping dialogue must finish from its track, note gate, and envelope within 300 credits"
    );
    let replacement = step(
        &mut work,
        &[
            (
                serial,
                NativeSoundCommand::Play {
                    admin: 1,
                    request: play(-1, VOICE_ALIAS, 0),
                },
            ),
            (
                serial + 1,
                NativeSoundCommand::Query {
                    request: 1000,
                    rows: vec![(0, handle), (1, 17)],
                },
            ),
        ],
    )?;
    assert_eq!(play_handle(&replacement, 1), 17);
    assert_eq!(
        query_rows(&replacement, 1000),
        [(0, false), (1, true)],
        "a repeated dialogue alias cannot revive its retired Csd handle"
    );
    Ok(())
}

#[test]
#[ignore = "requires the actual USA game source; exercises native source sound work"]
fn actual_usa_se_and_dialogue_compete_in_one48_voice_pool() -> io::Result<()> {
    let (mut assets, mut work) = source(false)?;
    let keep = admission(&mut assets, 0, 5, 0)?;
    for (id, kind, program, gate) in [
        (32, 128, 2563, 12),
        (39, 129, 424, 193),
        (125, 140, 2224, 2),
    ] {
        source_record(&keep, id, kind, program, gate)?;
    }
    let voice = admission(&mut assets, -1, 3, VOICE_ALIAS)?;
    let voice_bank = Seqw::parse(&voice.bytes)?;
    let record = voice_bank.sequence_record(0)?;
    assert_eq!(
        (
            record.field_06,
            record.field_08,
            record.track_count,
            record.tempo
        ),
        (0x305, 25, 1, 75)
    );
    work = work.bind_bank(&voice)?;
    let mut serial = 1;
    let mut commands = Vec::new();
    for id in [32, 39, 125] {
        for _ in 0..8 {
            commands.push((
                serial,
                NativeSoundCommand::Play {
                    admin: serial - 1,
                    request: play(0, id, 0xa0),
                },
            ));
            serial += 1;
        }
    }
    let crowded = step(&mut work, &commands)?;
    assert_eq!(
        (crowded.output.sounding_se, crowded.output.sounding_voice),
        (48, 0),
        "three source type limits8 admit24notes, each locked partial send allocates two physical voices"
    );
    assert!(crowded.receipts.iter().all(|(_, receipt)| matches!(receipt, NativeSoundReceipt::Play { handle: Some(value), .. } if *value >= 16)));
    let incoming = step(
        &mut work,
        &[(
            serial,
            NativeSoundCommand::Play {
                admin: 24,
                request: play(-1, VOICE_ALIAS, 0),
            },
        )],
    )?;
    let voice_handle = play_handle(&incoming, 24);
    assert_eq!(voice_handle, 40);
    assert_eq!(
        (incoming.output.sounding_se, incoming.output.sounding_voice),
        (47, 1),
        "source dialogue priority25 replaces one priority32 SE voice rather than entering a separate pool"
    );
    let queried = step(
        &mut work,
        &[(
            serial + 1,
            NativeSoundCommand::Query {
                request: 0,
                rows: vec![(0, 16), (24, voice_handle)],
            },
        )],
    )?;
    assert_eq!(query_rows(&queried, 0), [(0, true), (24, true)]);
    assert!(queried.output.sounding_se + queried.output.sounding_voice <= 48);
    Ok(())
}

#[test]
#[ignore = "requires actual USA and Japanese sources; exercises recording dual source sound work"]
fn actual_dual_dialogue_preserves_primary_pcm_receipts_and_shared_clock() -> io::Result<()> {
    let (mut primary_assets, mut primary) = source(false)?;
    let (mut dual_assets, mut dual) = source(true)?;
    let plain_voice = admission(&mut primary_assets, -1, 3, VOICE_ALIAS)?;
    let dual_voice = admission(&mut dual_assets, -1, 3, VOICE_ALIAS)?;
    assert!(
        dual_voice.alternate.is_some(),
        "the actual other release must carry this shared alias"
    );
    assert_ne!(
        dual_voice.content_sha256,
        dual_voice.alternate.as_ref().unwrap().content_sha256
    );
    primary = primary.bind_bank(&plain_voice)?;
    dual = dual.bind_bank(&dual_voice)?;
    let commands = [(
        1,
        NativeSoundCommand::Play {
            admin: 0,
            request: play(0, 39, 0x80),
        },
    )];
    let first = step(&mut primary, &commands)?;
    let other = step(&mut dual, &commands)?;
    assert_eq!(first.receipts, other.receipts);
    assert_eq!(first.output.sha256, other.output.sha256);
    assert_eq!(
        other.output.alternate_sha256,
        Some(other.output.sha256),
        "a voice-free dual credit preserves the exact shared SE output"
    );
    let commands = [(
        2,
        NativeSoundCommand::Play {
            admin: 1,
            request: play(-1, VOICE_ALIAS, 0),
        },
    )];
    let mut different = false;
    for frame in 2..=40 {
        let now = if frame == 2 { commands.as_slice() } else { &[] };
        let first = step(&mut primary, now)?;
        let other = step(&mut dual, now)?;
        assert_eq!(first.receipts, other.receipts);
        assert_eq!(
            first.output.sha256, other.output.sha256,
            "secondary speech cannot change the primary physical mix"
        );
        assert_eq!(first.output.writes, other.output.writes);
        assert_eq!(first.output.iop_frame, other.output.iop_frame);
        different |= other.output.sha256 != other.output.alternate_sha256.unwrap();
        if frame == 3 {
            let predecessor = dual.clone();
            let expected = predecessor.advance(&credit(frame + 1), &[])?;
            let restored = dual.advance(&credit(frame + 1), &[])?;
            same_step(&expected, &restored);
        }
    }
    assert!(
        different,
        "the admitted second dialogue body must reach its own output, not repeat primary speech"
    );
    Ok(())
}

#[test]
#[ignore = "requires actual USA and Japanese sources; exercises shared SE under dual dialogue contention"]
fn actual_dual_dialogue_lifetimes_cannot_change_shared_se_after48_voice_contention()
-> io::Result<()> {
    let (mut primary_assets, mut primary) = source(false)?;
    let (mut dual_assets, mut dual) = source(true)?;
    let keep = admission(&mut primary_assets, 0, 5, 0)?;
    for (id, kind, program, gate) in [
        (32, 128, 2563, 12),
        (39, 129, 424, 193),
        (125, 140, 2224, 2),
        (23, 78, 2291, 57),
    ] {
        source_record(&keep, id, kind, program, gate)?;
    }
    let voice = admission(&mut primary_assets, -1, 3, VOICE_ALIAS)?;
    let alternate = admission(&mut dual_assets, -1, 3, VOICE_ALIAS)?;
    for (bytes, gate) in [
        (&voice.bytes, 233),
        (
            &alternate
                .alternate
                .as_ref()
                .ok_or_else(|| io::Error::other("actual alternate dialogue absent"))?
                .bytes,
            257,
        ),
    ] {
        let bank = Seqw::parse(bytes)?;
        let record = bank.sequence_record(0)?;
        let track = bank.track(&record, 0)?;
        assert!(track.ended && !track.truncated);
        assert!(track.commands.iter().any(|command| matches!(command.kind, CommandKind::GatedNote { gate: value, .. } if value == gate)));
        assert!(
            !track.commands.iter().any(|command| matches!(
                command.kind,
                CommandKind::Control {
                    controller: 0x5b | 0x5c,
                    ..
                }
            )),
            "these actual dialogue notes remain dry, so their own reverb tail cannot contaminate the later common-SE comparison"
        );
    }
    primary = primary.bind_bank(&voice)?;
    dual = dual.bind_bank(&alternate)?;
    let quiet = |id| {
        let mut request = play(0, id, 0xa0);
        // A genuine RPC volume keeps the many common notes below clipping.
        // Priority, gate, zones and physical allocation remain authored.
        request.params.p6 = 1;
        request
    };
    let mut serial = 1;
    let mut initial = Vec::new();
    for id in [32, 39, 125] {
        for _ in 0..8 {
            initial.push((
                serial,
                NativeSoundCommand::Play {
                    admin: serial - 1,
                    request: quiet(id),
                },
            ));
            serial += 1;
        }
    }
    let dialogue = [(
        serial,
        NativeSoundCommand::Play {
            admin: 24,
            request: play(-1, VOICE_ALIAS, 0),
        },
    )];
    serial += 1;
    let mut late = Vec::new();
    for id in std::iter::repeat_n(125, 8).chain([23]) {
        late.push((
            serial,
            NativeSoundCommand::Play {
                admin: serial - 1,
                request: quiet(id),
            },
        ));
        serial += 1;
    }
    let stop = [(
        serial,
        NativeSoundCommand::Stop {
            handle: 40,
            fade: 0,
        },
    )];
    for frame in 1..=320 {
        let commands = match frame {
            1 => initial.as_slice(),
            2 => dialogue.as_slice(),
            240 => late.as_slice(),
            260 => stop.as_slice(),
            _ => &[],
        };
        let first = step(&mut primary, commands)?;
        let other = step(&mut dual, commands)?;
        assert_eq!(
            first.receipts, other.receipts,
            "the primary source owns all native receipts"
        );
        assert_eq!(
            first.output.sha256, other.output.sha256,
            "secondary dialogue changed the primary mix at credit {frame}"
        );
        assert_eq!(first.output.writes, other.output.writes);
        if frame == 1 {
            assert_eq!(
                (first.output.sounding_se, first.output.sounding_voice),
                (48, 0)
            );
            assert_eq!(other.output.alternate_sha256, Some(first.output.sha256));
        } else if frame == 2 {
            assert_eq!(
                (first.output.sounding_se, first.output.sounding_voice),
                (47, 1)
            );
        }
        if frame >= 280 {
            assert_eq!(first.output.sounding_voice, 0);
            assert!(first.output.sounding_se != 0);
            // USA/Japan EOS235/259 have passed and both dry dialogue handles
            // were stopped. Only common SE and its physical wet history remain.
            assert_eq!(
                other.output.alternate_sha256,
                Some(first.output.sha256),
                "secondary dialogue lifetime changed shared SE allocation or wet history at credit {frame}"
            );
        }
    }
    Ok(())
}
#[test]
#[ignore = "requires the actual USA game source; exercises joined native sound preparation"]
fn actual_usa_joined_hot_file_play_reserves_its_first_wake_before_other_admissions()
-> io::Result<()> {
    use lycoris_engine::{
        bgm_control::{BgmController, BgmOrigin},
        bgm_service::{
            BgmBatchAck, BgmBatchDisposition, BgmRunCommit, BgmRunCommitted, BgmServicePort,
        },
        bgm_source::BgmWorkBudget,
    };

    // Use the real frozen service and manager. Every source byte is prepared
    // before a joined credit, and each Run takes the next existing800 samples.
    fn run(
        assets: &mut SourceAssets,
        port: &Arc<dyn BgmServicePort>,
        controller: &mut BgmController,
        requests: &[NativeSePlay],
        extra: &[NativeSoundBankAdmission],
    ) -> io::Result<BgmRunCommitted> {
        let mut banks = Vec::new();
        for request in port.sound_demands()? {
            assert_eq!(request.bank, -1);
            banks.push(admission(assets, -1, 3, request.id)?);
        }
        let base = port.freeze(BgmBarrierKind::Run)?;
        for bank in banks.iter().chain(extra) {
            port.bind_sound_bank(bank.clone())?;
        }
        let tick = base.clock().ee_tick + 1;
        let staged = port.stage_before_run(base.clock().next(BgmCreditKind::BeforeRun, tick)?)?;
        controller
            .observe(&staged.candidate.callbacks)
            .map_err(io::Error::other)?;
        for (order, request) in requests.iter().enumerate() {
            controller
                .request_se(
                    *request,
                    BgmOrigin {
                        session: 1,
                        tick,
                        order: order as u32,
                        serial: (tick << 32) + order as u64 + 1,
                    },
                )
                .map_err(io::Error::other)?;
        }
        let step = controller
            .run_sound(1.0, staged.candidate.source_boundary(tick))
            .map_err(io::Error::other)?;
        let committed = port.commit_run(BgmRunCommit {
            from: staged.from,
            ee_tick: tick,
            controller: step.snapshot,
            consumed_receipt: staged
                .candidate
                .callbacks
                .last()
                .map_or(staged.candidate.consumed_receipt, |receipt| receipt.serial),
            commands: step.commands.into(),
            effects: step.effects.into(),
        })?;
        while let Some(batch) = port.peek_batch()? {
            port.ack_batch(BgmBatchAck {
                session_generation: batch.session_generation,
                service_serial: batch.service_serial,
                disposition: BgmBatchDisposition::Accepted,
            })?;
        }
        port.resume(committed.frozen.cut)?;
        Ok(committed)
    }

    let (mut assets, cold) = source(false)?;
    let port = assets
        .bgm_service_port()?
        .expect("actual qualified source service");
    let mut controller = BgmController::new(port.profile()).map_err(io::Error::other)?;
    controller
        .install_sound(cold.profile().clone())
        .map_err(io::Error::other)?;
    let request = play(-1, VOICE_ALIAS, 0);
    run(&mut assets, &port, &mut controller, &[request], &[])?;
    let mut completed = false;
    for _ in 0..300 {
        let result = run(&mut assets, &port, &mut controller, &[], &[])?;
        let sound = result
            .frozen
            .control
            .sound
            .as_ref()
            .expect("source sound manager");
        if sound.rows.iter().all(Option::is_none)
            && result
                .batch
                .sound_output
                .as_ref()
                .expect("source sound PCM")
                .sounding_voice
                == 0
        {
            assert!(
                result
                    .frozen
                    .work
                    .sound
                    .as_ref()
                    .unwrap()
                    .bank_prepared(request)
            );
            assert_eq!(sound.next_native_index, 1);
            completed = true;
            break;
        }
    }
    assert!(
        completed,
        "the authored dialogue and actual Query callback never naturally completed"
    );

    // The previous body is a completed hot cache entry, with no Synth/Mixer
    // owner. This queued Play must still become a preparation demand, so an
    // unrelated KEEP0 admission cannot reclaim it before the real wake.
    let queued = run(&mut assets, &port, &mut controller, &[request], &[])?;
    assert!(
        queued
            .frozen
            .work
            .sound
            .as_ref()
            .unwrap()
            .bank_prepared(request)
    );
    assert!(port.sound_demands()?.contains(&request));
    let voice = admission(&mut assets, -1, 3, VOICE_ALIAS)?;
    let keep = admission(&mut assets, 0, 5, 0)?;
    let predecessor = port.freeze(BgmBarrierKind::Checkpoint)?;
    let credit = predecessor
        .clock()
        .next(BgmCreditKind::BeforeRun, predecessor.clock().ee_tick + 1)?;
    let before = predecessor.work.digest();
    let expected = predecessor.work.execute_with_sound(
        &[],
        &[voice.clone(), keep.clone()],
        &credit,
        &predecessor.pending_commands,
        BgmWorkBudget::default(),
    )?;
    let replayed = predecessor.work.execute_with_sound(
        &[],
        &[voice, keep.clone()],
        &credit,
        &predecessor.pending_commands,
        BgmWorkBudget::default(),
    )?;
    assert_eq!(expected.receipts, replayed.receipts);
    assert_eq!(expected.next.digest(), replayed.next.digest());
    assert_eq!(predecessor.work.digest(), before);
    let result = run(&mut assets, &port, &mut controller, &[], &[keep])?;
    assert_eq!(result.frozen.work.digest(), expected.next.digest());
    assert!(result.batch.sound_output == expected.sound_output);
    let sound = result.frozen.control.sound.as_ref().unwrap();
    let row = sound
        .rows
        .iter()
        .flatten()
        .find(|row| row.native_index == 1)
        .expect("the second dialogue must receive its callback on this first joined wake");
    assert_eq!(row.handle, Some(17));
    assert!(
        result
            .frozen
            .work
            .sound
            .as_ref()
            .unwrap()
            .pending_bank_demands()
            .is_empty()
    );
    assert_eq!(
        result.batch.sound_output.as_ref().unwrap().sounding_voice,
        1
    );
    Ok(())
}

#[test]
#[ignore = "requires the actual USA source; exercises map ReadyData without a Play request"]
fn actual_usa_map_member_nine_loads_bank_eight_at_the_joined_source_credit() -> io::Result<()> {
    use lycoris_engine::{
        bgm_control::{BgmController, BgmReceipt},
        bgm_service::{
            BgmBatchAck, BgmBatchDisposition, BgmRunCommit, BgmRunCommitted, BgmServicePort,
        },
        bgm_source::BgmWorkBudget,
        native_sound::NativeBankLoad,
        world::audio::MapSoundBank,
    };

    fn joined(
        assets: &mut SourceAssets,
        port: &Arc<dyn BgmServicePort>,
        controller: &mut BgmController,
    ) -> io::Result<(BgmRunCommitted, Vec<BgmReceipt>)> {
        let mut admissions = Vec::new();
        for request in port.sound_bank_load_demands()? {
            admissions.push(admission(
                assets,
                request.slot,
                request.kind,
                request.alias,
            )?);
        }
        assert!(
            port.sound_demands()?.is_empty(),
            "map load needs no invented Play"
        );
        let base = port.freeze(BgmBarrierKind::Run)?;
        for bank in admissions {
            port.bind_sound_bank(bank)?;
        }
        let tick = base.clock().ee_tick + 1;
        let staged = port.stage_before_run(base.clock().next(BgmCreditKind::BeforeRun, tick)?)?;
        let observed_callbacks = staged.candidate.callbacks.clone();
        controller
            .observe(&staged.candidate.callbacks)
            .map_err(io::Error::other)?;
        let step = controller
            .run_sound(1.0, staged.candidate.source_boundary(tick))
            .map_err(io::Error::other)?;
        let committed = port.commit_run(BgmRunCommit {
            from: staged.from,
            ee_tick: tick,
            controller: step.snapshot,
            consumed_receipt: staged
                .candidate
                .callbacks
                .last()
                .map_or(staged.candidate.consumed_receipt, |row| row.serial),
            commands: step.commands.into(),
            effects: step.effects.into(),
        })?;
        while let Some(batch) = port.peek_batch()? {
            port.ack_batch(BgmBatchAck {
                session_generation: batch.session_generation,
                service_serial: batch.service_serial,
                disposition: BgmBatchDisposition::Accepted,
            })?;
        }
        port.resume(committed.frozen.cut)?;
        Ok((committed, observed_callbacks))
    }

    let (mut assets, _) = source(false)?;
    let port = assets.bgm_service_port()?.unwrap();
    let cold = port.freeze(BgmBarrierKind::Checkpoint)?;
    let cold_digest = cold.work.digest();
    assert_eq!(assets.prepared_map_sound_bank(121)?, None);
    assets.prepare_map_load(121)?;
    assets.prepare_map_load(990)?;
    assert_eq!(
        assets.prepared_map_sound_bank(990)?,
        Some(MapSoundBank::Absent)
    );
    let Some(MapSoundBank::Bank {
        content_digest,
        bytes,
        sequence_count,
    }) = assets.prepared_map_sound_bank(121)?
    else {
        return Err(io::Error::other("actual map121 member9 was not prepared"));
    };
    assert_eq!((bytes, sequence_count), (376064, 297));
    let expected_hash = "b58067226346468f477308df0fe575e293054ee7ab3277b2a3f6aacb37f5342a";
    assert_eq!(
        content_digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
        expected_hash
    );
    assert_eq!(
        port.freeze(BgmBarrierKind::Checkpoint)?.work.digest(),
        cold_digest,
        "map metadata preparation is not sound readiness or a clock credit"
    );

    let mut controller = BgmController::new(cold.control.profile).map_err(io::Error::other)?;
    controller
        .restore(&cold.control)
        .map_err(io::Error::other)?;
    let load = NativeBankLoad {
        request: 1,
        slot: 8,
        kind: 5,
        alias: 121,
        content_sha256: content_digest,
    };
    assert!(
        controller
            .stage_sound_bank_load(load)
            .map_err(io::Error::other)?
    );
    let (queued, queued_callbacks) = joined(&mut assets, &port, &mut controller)?;
    assert!(queued_callbacks.is_empty());
    assert_eq!(queued.frozen.control.manager.task, 4);
    assert_eq!(port.sound_bank_load_demands()?, vec![load]);
    assert_eq!(controller.take_completed_sound_bank_load(), None);
    let request = play(8, 0, 0);
    assert!(
        !queued
            .frozen
            .work
            .sound
            .as_ref()
            .unwrap()
            .bank_prepared(request)
    );

    // A genuine held source credit can consume this command before joined
    // provider preparation. It retains ReadyData, keeps hardware advancing,
    // and reports the exact missing demand rather than inventing completion.
    assert!(port.held_credit(queued.frozen.clock().ee_tick)?.is_some());
    let held = port.freeze(BgmBarrierKind::Checkpoint)?;
    assert_eq!(held.work.sound.as_ref().unwrap().iop_frame(), 2);
    assert_eq!(held.control.manager.task, 4);
    assert_eq!(
        held.work
            .sound
            .as_ref()
            .unwrap()
            .pending_bank_load_demands(),
        vec![load]
    );
    assert_eq!(port.sound_bank_load_demands()?, vec![load]);
    assert!(held.pending_commands.is_empty());
    assert!(held.callbacks.iter().all(|row| !matches!(
        row.kind,
        lycoris_engine::bgm_control::BgmReceiptKind::Sound(NativeSoundReceipt::LoadBank { .. })
    )));

    let map = admission(&mut assets, 8, 5, 121)?;
    assert_eq!(map.content_sha256, content_digest);
    assert_eq!(Seqw::parse(&map.bytes)?.sequence_bank()?.id_count, 297);
    let predecessor = port.freeze(BgmBarrierKind::Checkpoint)?;
    let credit = predecessor.clock().next(BgmCreditKind::BeforeRun, 2)?;
    let expected = predecessor.work.execute_with_sound(
        &[],
        &[map.clone()],
        &credit,
        &predecessor.pending_commands,
        BgmWorkBudget::default(),
    )?;
    let replay = predecessor.work.execute_with_sound(
        &[],
        &[map],
        &credit,
        &predecessor.pending_commands,
        BgmWorkBudget::default(),
    )?;
    assert_eq!(expected.receipts, replay.receipts);
    assert_eq!(expected.sound_output, replay.sound_output);
    assert_eq!(expected.next.digest(), replay.next.digest());
    assert_eq!(predecessor.work.digest(), held.work.digest());

    let (selected, selected_callbacks) = joined(&mut assets, &port, &mut controller)?;
    assert_eq!(selected.frozen.work.digest(), expected.next.digest());
    assert!(selected.batch.sound_output == expected.sound_output);
    assert_eq!(selected.frozen.control.manager.task, 0);
    assert_eq!(selected_callbacks, expected.receipts);
    let load_receipt = selected_callbacks
        .iter()
        .find(|row| {
            row.command_serial == Some(1)
                && row.kind
                    == lycoris_engine::bgm_control::BgmReceiptKind::Sound(
                        NativeSoundReceipt::LoadBank {
                            request: load.request,
                            slot: load.slot,
                            kind: load.kind,
                            alias: load.alias,
                            content_sha256: load.content_sha256,
                        },
                    )
        })
        .ok_or_else(|| io::Error::other("joined map load lost its exact original callback"))?;
    assert_eq!(selected.frozen.consumed_receipt, load_receipt.serial);
    assert_eq!(selected.frozen.control.last_receipt, load_receipt.serial);
    assert!(selected.frozen.callbacks.is_empty());
    assert_eq!(controller.take_completed_sound_bank_load(), Some(load));
    assert!(port.sound_bank_load_demands()?.is_empty());
    assert!(
        selected
            .frozen
            .work
            .sound
            .as_ref()
            .unwrap()
            .bank_prepared(request)
    );
    assert!(
        selected
            .batch
            .sound_output
            .as_ref()
            .unwrap()
            .pcm
            .iter()
            .all(|pair| *pair == [0, 0])
    );
    // Host preparation can finish after an independent credit selected the
    // same actual USA body. Joining it again must leave bank8 usable and must
    // not manufacture a second ReadyData callback or block the next map.
    let base = port.freeze(BgmBarrierKind::Run)?;
    port.bind_sound_bank(admission(&mut assets, 8, 5, 121)?)?;
    let (repeated, callbacks) = joined(&mut assets, &port, &mut controller)?;
    assert!(callbacks.is_empty());
    assert!(
        repeated
            .frozen
            .work
            .sound
            .as_ref()
            .unwrap()
            .bank_prepared(request)
    );
    assert!(port.failure().is_none());
    assert_eq!(
        repeated.frozen.cut.accepted_credit,
        base.cut.accepted_credit + 1
    );
    repeated.frozen.validate()?;

    assets.prepare_map_load(248)?;
    let next_bank = admission(&mut assets, 8, 5, 248)?;
    let next_load = NativeBankLoad {
        request: 2,
        slot: 8,
        kind: 5,
        alias: 248,
        content_sha256: next_bank.content_sha256,
    };
    assert!(
        controller
            .stage_sound_bank_load(next_load)
            .map_err(io::Error::other)?
    );
    joined(&mut assets, &port, &mut controller)?;
    // Inject the old map's late host preparation alongside the real pending
    // request. Recovery must complete 248, report the discarded admission,
    // and keep accepting subsequent credits without an orphaned task4 wait.
    port.freeze(BgmBarrierKind::Run)?;
    port.bind_sound_bank(admission(&mut assets, 8, 5, 121)?)?;
    let (recovered, callbacks) = joined(&mut assets, &port, &mut controller)?;
    assert!(callbacks.iter().any(|row| row.command_serial.is_none() && matches!(
        &row.kind,
        lycoris_engine::bgm_control::BgmReceiptKind::Sound(NativeSoundReceipt::Unsupported { finding, detail })
            if finding == "SC17" && detail.contains("discard stale preparation")
    )));
    assert_eq!(controller.take_completed_sound_bank_load(), Some(next_load));
    assert_eq!(recovered.frozen.control.manager.task, 0);
    assert!(port.failure().is_none());
    recovered.frozen.validate()?;
    let (continued, callbacks) = joined(&mut assets, &port, &mut controller)?;
    assert!(callbacks.is_empty());
    assert_eq!(
        continued.frozen.cut.accepted_credit,
        recovered.frozen.cut.accepted_credit + 1
    );
    continued.frozen.validate()?;
    Ok(())
}
