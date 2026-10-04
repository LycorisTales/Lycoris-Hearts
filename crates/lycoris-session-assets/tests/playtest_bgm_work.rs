//! Actual USA SAC bodies through the sole staged source owner. These complement
//! the high-level authored-map/World and app production-codec tests.
use lycoris_core::GameBuild;
use lycoris_engine::{
    bgm_control::{
        BgmOrigin, BgmReceiptKind, BgmSourceCommand, QualifiedBgmInit, StampedBgmSourceCommand,
    },
    bgm_service::{BgmClockCredit, BgmCreditKind},
    bgm_source::{BgmBoundary, BgmPreparedAdmission, BgmToken, BgmWorkBudget, BgmWorkState},
    world::EventAssets,
};
use lycoris_formats::sac::{
    self,
    arithmetic::Portable,
    decoder::{FrameParameters, State},
    pcm_window,
    work::{self, WorkReceiptKind, WorkRequest},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf, sync::Arc};

fn source() -> io::Result<SourceAssets> {
    let path = std::env::var_os("LYCORIS_USA_ISO")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .map(PathBuf::from)
        .ok_or_else(|| {
            io::Error::other("BGM source tests require LYCORIS_USA_ISO or LYCORIS_GAME_PATH")
        })?;
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa, "actual USA source required");
    assert!(
        assets.bgm_service_port()?.is_some(),
        "actual boot/catalog/init/VU profile must qualify"
    );
    Ok(assets)
}
fn admission(assets: &mut SourceAssets, music: u32) -> io::Result<BgmPreparedAdmission> {
    assets
        .prepare_bgm_source(music)?
        .ok_or_else(|| io::Error::other(format!("actual music{music} source admission absent")))
}
fn parameters(gain: i16) -> FrameParameters {
    FrameParameters {
        gain,
        pass1_entry_vf1: [[0; 4]; 2],
        pass3_entry_vf2: [[0; 4]; 2],
    }
}
fn apply(
    source: &work::PreparedSource,
    state: &mut work::Checkpoint,
    request: WorkRequest,
) -> io::Result<work::WorkStep> {
    let before = state.digest();
    let step = source.apply(state, request)?;
    assert_eq!(step.receipt.before, before);
    assert_eq!(step.receipt.after, step.next.digest());
    *state = step.next.clone();
    Ok(step)
}
fn cold_same(
    source: &work::PreparedSource,
    fresh: &work::PreparedSource,
    state: &work::Checkpoint,
    request: WorkRequest,
) -> io::Result<()> {
    // Rebind identical numeric state to independently prepared byte/table/ring
    // allocations. A pointer-only checkpoint would fail this comparison.
    let mut imported = state.clone();
    imported.ring = state.ring.as_ref().to_vec().into();
    assert!(!Arc::ptr_eq(&imported.ring, &state.ring));
    fresh.validate_checkpoint(&imported)?;
    let expected = source.apply(state, request.clone())?;
    let actual = fresh.apply(&imported, request)?;
    assert_eq!(actual.receipt, expected.receipt);
    assert_eq!(actual.output, expected.output);
    assert_eq!(actual.next.digest(), expected.next.digest());
    Ok(())
}
fn token(reset: u64, source: u64) -> BgmToken {
    BgmToken {
        reset_id: reset,
        source_incarnation: source,
        slot_incarnation: source,
        request_serial: source,
    }
}
fn command(serial: u64, command: BgmSourceCommand) -> StampedBgmSourceCommand {
    StampedBgmSourceCommand {
        serial,
        origin: BgmOrigin {
            session: 1,
            tick: 0,
            order: serial as u32,
            serial,
        },
        boundary: BgmBoundary::default(),
        command,
    }
}
fn credit(serial: u64, held: bool) -> BgmClockCredit {
    BgmClockCredit {
        serial,
        ee_tick: if held { 0 } else { serial },
        iop_frame: serial,
        kind: if held {
            BgmCreditKind::Held
        } else {
            BgmCreditKind::BeforeRun
        },
        dma_frames: 800,
    }
}

fn prepare_next(
    prepared: &work::PreparedSource,
    state: &mut work::Checkpoint,
    gain: i16,
) -> io::Result<work::WorkReceipt> {
    for _ in 0..3 {
        let target = (state.producer.cursor.offset as usize + sac::INPUT_CHUNK_BYTES)
            .min(prepared.input().len());
        if target > state.producer.input_end as usize {
            apply(
                prepared,
                state,
                WorkRequest::FillInput {
                    bytes: (target - state.producer.input_end as usize) as u32,
                },
            )?;
        }
        let step = apply(
            prepared,
            state,
            WorkRequest::Prepare {
                parameters: parameters(gain),
            },
        )?;
        if step.receipt.kind == WorkReceiptKind::Prepared {
            return Ok(step.receipt);
        }
        assert!(
            !state.producer.eof,
            "a real nonloop EOF must not invent another frame"
        );
    }
    Err(io::Error::other(
        "verified source frame did not prepare within bounded loop/refill cuts",
    ))
}

fn return_full_block(
    prepared: &work::PreparedSource,
    state: &mut work::Checkpoint,
) -> io::Result<()> {
    if state.pending_return.is_none() {
        return Ok(());
    }
    if !state.return_submitted {
        apply(prepared, state, WorkRequest::SubmitReturn)?;
    }
    for _ in 0..32 {
        let returned = apply(prepared, state, WorkRequest::AcceptReturn)?;
        if returned.receipt.kind == WorkReceiptKind::Returned {
            return Ok(());
        }
        assert!(
            state.first_on,
            "startup returns cannot wait on an unstarted DMA half"
        );
        apply(prepared, state, WorkRequest::DmaRead { frames: 800 })?;
    }
    Err(io::Error::other(
        "actual full return did not acquire its half within bounded DMA credits",
    ))
}

fn newly_reconstructed(state: &work::Checkpoint, previous_partial: usize) -> Vec<[i16; 2]> {
    let mut all = Vec::new();
    if let Some(block) = &state.pending_return {
        all.extend_from_slice(&block.pcm);
    }
    all.extend_from_slice(&state.partial);
    all[previous_partial..].to_vec()
}

fn fold_pcm(sha: &mut lycoris_core::sha256::Sha256, pcm: &[[i16; 2]]) {
    for pair in pcm {
        for sample in pair {
            sha.update(&sample.to_le_bytes());
        }
    }
}

fn digest_hex(digest: [u8; 32]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
#[ignore = "requires original USA source; opt in with --ignored and LYCORIS_USA_ISO"]
fn playtest_bgm_actual_catalog_generic_admissions_and_portable_revision() -> io::Result<()> {
    let mut assets = source()?;
    let six = admission(&mut assets, 6)?;
    let twenty_five = admission(&mut assets, 25)?;
    assert_eq!(six.descriptor.disk, 47);
    assert_eq!(twenty_five.descriptor.disk, 66);
    assert_eq!(six.descriptor.catalog.table_address, 0x146740);
    assert_eq!(six.descriptor.catalog.table_bytes, 134 * 4);
    assert_eq!(six.work.identity.first_frame, 72461);
    assert_eq!(six.work.identity.model_bytes, 263);
    assert_eq!(six.work.identity.bytes, 2555904);
    assert_eq!(six.work.identity.sha256, work::hash(six.work.input()));
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(six.work.input()),
        "17e1b2a9093e1a4e198e2c08ad254d1dc6a0110a53ec80a590b079f93c3b3cee"
    );
    let mut relocated = six.descriptor.as_ref().clone();
    relocated.source_revision = Some("different host path and timestamps".into());
    assert_eq!(&relocated, six.descriptor.as_ref());
    let mut forged = relocated.clone();
    forged.catalog.native_init_sha256[0] ^= 1;
    assert!(forged.validate().is_err());
    let mut forged = relocated;
    forged.catalog.ordinal = u32::MAX;
    assert!(forged.validate().is_err());
    eprintln!(
        "BGM_SOURCE_ADMISSION music6={:?} music25={:?}",
        six.descriptor, twenty_five.descriptor
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source; opt in with --ignored and LYCORIS_USA_ISO"]
fn playtest_bgm_thirteen_actual_returns_match_shared_reconstruction_and_cold_stages()
-> io::Result<()> {
    let mut assets = source()?;
    let six = admission(&mut assets, 6)?;
    let mut fresh_assets = source()?;
    let fresh = admission(&mut fresh_assets, 6)?;
    assert!(!Arc::ptr_eq(&six.work, &fresh.work));
    assert!(!std::ptr::eq(six.work.tables(), fresh.work.tables()));
    let mut state = six.work.checkpoint();
    apply(
        &six.work,
        &mut state,
        WorkRequest::FillInput {
            bytes: sac::INPUT_CHUNK_BYTES as u32,
        },
    )?;
    let mut stream = sac::EncodedStream::parse(six.work.input())?;
    let mut legacy = State::default();
    let mut arithmetic = Portable::default();
    let mut expected_pcm = Vec::new();
    let lengths = [
        514, 501, 627, 626, 541, 507, 504, 446, 523, 487, 501, 477, 429,
    ];
    for sequence in 1..=13 {
        let params = parameters(12402);
        let prepared = apply(
            &six.work,
            &mut state,
            WorkRequest::Prepare {
                parameters: params.clone(),
            },
        )?;
        assert_eq!(prepared.receipt.kind, WorkReceiptKind::Prepared);
        assert_eq!(prepared.receipt.sequence, Some(sequence));
        assert_eq!(
            prepared.receipt.physical_bytes,
            lengths[sequence as usize - 1]
        );
        assert!(prepared.receipt.entropy_bytes > 0);
        if sequence == 3 {
            cold_same(&six.work, &fresh.work, &state, WorkRequest::BeginTransfer)?;
        }
        apply(&six.work, &mut state, WorkRequest::BeginTransfer)?;
        if sequence == 3 {
            cold_same(
                &six.work,
                &fresh.work,
                &state,
                WorkRequest::CompleteTransfer,
            )?;
        }
        apply(&six.work, &mut state, WorkRequest::CompleteTransfer)?;
        if sequence == 3 {
            cold_same(&six.work, &fresh.work, &state, WorkRequest::Reconstruct)?;
        }
        let reconstructed = apply(&six.work, &mut state, WorkRequest::Reconstruct)?;
        let frame = stream.next_frame()?.expect("actual indexed source frame");
        let decoded = legacy.decode_frame(
            stream.model(),
            &frame,
            six.work.tables(),
            &params,
            &mut arithmetic,
        )?;
        let mut pcm = [[0; 2]; 1024];
        let count = pcm_window::render(
            &decoded,
            pcm_window::OutputMarker::Ordinary,
            768,
            767,
            false,
            &mut pcm,
        )?;
        assert_eq!(count, 1024);
        assert_eq!(reconstructed.receipt.pcm_hash, Some(work::pcm_hash(&pcm)));
        assert_eq!(state.producer.entropy, legacy.entropy.snapshot());
        assert_eq!(state.synthesis.channels, legacy.synthesis.channels);
        assert_eq!(state.arithmetic, arithmetic.snapshot());
        expected_pcm.extend_from_slice(&pcm);
        if sequence == 12 {
            cold_same(&six.work, &fresh.work, &state, WorkRequest::SubmitReturn)?;
        }
        apply(&six.work, &mut state, WorkRequest::SubmitReturn)?;
        if sequence == 12 {
            cold_same(&six.work, &fresh.work, &state, WorkRequest::AcceptReturn)?;
        }
        let returned = apply(&six.work, &mut state, WorkRequest::AcceptReturn)?;
        assert_eq!(returned.receipt.kind, WorkReceiptKind::Returned);
        assert_eq!(returned.receipt.frames, 1024);
        assert_eq!(state.full_returns, u64::from(sequence));
        assert_eq!(state.first_on, sequence >= 12);
        eprintln!(
            "BGM_ACTUAL_RETURN sequence{sequence} prepared={:?} reconstructed={:?} returned={:?}",
            prepared.receipt, reconstructed.receipt, returned.receipt
        );
    }
    assert_eq!(state.ring_read, 0x800, "fresh Csd2148/2198 passes BASE+800");
    cold_same(
        &six.work,
        &fresh.work,
        &state,
        WorkRequest::DmaRead { frames: 800 },
    )?;
    let read = apply(&six.work, &mut state, WorkRequest::DmaRead { frames: 800 })?;
    let actual: Vec<_> = read
        .output
        .iter()
        .flat_map(|span| span.pcm.iter().copied())
        .collect();
    assert_eq!(actual, &expected_pcm[512..1312]);
    assert_eq!(state.source_frames_read, 800);
    assert_eq!(read.output.first().unwrap().ring_before, 0x800);
    Ok(())
}

#[test]
#[ignore = "requires original USA source; opt in with --ignored and LYCORIS_USA_ISO"]
fn playtest_bgm_credit_equivalence_query_boundary_and_preparation_retry() -> io::Result<()> {
    let mut assets = source()?;
    let six = admission(&mut assets, 6)?;
    let admissions = [six.clone()];
    let mut ordinary = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false))?;
    let mut held = ordinary.clone();
    let owned = token(1, 1);
    let demand = [
        command(
            1,
            BgmSourceCommand::EnsurePrepared {
                token: owned,
                music: 6,
            },
        ),
        command(
            2,
            BgmSourceCommand::Play {
                token: owned,
                music: 6,
                start_offset: 0,
                resume: false,
                ramp: 0,
            },
        ),
    ];
    let waiting = held.execute(&[], &credit(1, true), &demand, BgmWorkBudget::default())?;
    assert_eq!(waiting.next.last_command_serial, 0);
    assert!(waiting.receipts.is_empty());
    assert!(waiting.next.current.is_none());
    assert_eq!(waiting.next.controls.played_counter, 0);
    let retry = waiting.next.execute(
        &admissions,
        &credit(2, true),
        &demand,
        BgmWorkBudget::default(),
    )?;
    assert_eq!(retry.next.last_command_serial, 2);
    assert_eq!(
        retry.next.current.as_ref().unwrap().checkpoint.full_returns,
        1
    );
    assert!(!retry.next.current.as_ref().unwrap().checkpoint.first_on);
    let mut heard_actual_pcm = false;
    for index in 1..=64 {
        let commands = match index {
            1 => vec![
                command(1, BgmSourceCommand::SetRegister { register: 12500 }),
                command(
                    2,
                    BgmSourceCommand::Play {
                        token: owned,
                        music: 6,
                        start_offset: 0,
                        resume: false,
                        ramp: 0,
                    },
                ),
            ],
            12 => vec![command(
                3,
                BgmSourceCommand::QueryPlayed {
                    token: owned,
                    handle: 0,
                },
            )],
            13 => vec![command(
                4,
                BgmSourceCommand::QueryPlayed {
                    token: owned,
                    handle: 0,
                },
            )],
            _ => Vec::new(),
        };
        let a = ordinary.execute(
            &admissions,
            &credit(index, false),
            &commands,
            BgmWorkBudget::default(),
        )?;
        let b = held.execute(
            &admissions,
            &credit(index, true),
            &commands,
            BgmWorkBudget::default(),
        )?;
        assert_eq!(
            a.work_receipts, b.work_receipts,
            "actual lower work credit{index}"
        );
        let mut b_head = b.next.clone();
        b_head.last_boundary.ee_tick = a.next.last_boundary.ee_tick;
        assert_eq!(
            a.next.digest(),
            b_head.digest(),
            "source numeric future credit{index}"
        );
        assert_eq!(a.output.len(), b.output.len());
        heard_actual_pcm |= a
            .output
            .iter()
            .any(|span| span.pcm.iter().any(|sample| *sample != [0; 2]));
        for (expected, actual) in a.output.iter().zip(&b.output) {
            let mut actual = actual.clone();
            actual.ee_tick = expected.ee_tick;
            assert_eq!(expected, &actual);
        }
        if index == 1 {
            let ramp = a.next.controls.ramp.snapshot();
            assert_eq!(
                (ramp.start, ramp.current, ramp.target, ramp.delta),
                (0, 127, 127, 127),
                "native fresh duration0 reaches127 on first admitted wake"
            );
            assert_eq!(
                (ramp.duration, ramp.elapsed, ramp.trigger, ramp.active),
                (0, 0, false, false)
            );
            let frame = &a
                .next
                .current
                .as_ref()
                .unwrap()
                .checkpoint
                .cells
                .front()
                .unwrap()
                .frame;
            assert_eq!(
                frame.parameters.gain, 12402,
                "actual first Prepare latches the full native header gain"
            );
        } else if index == 12 {
            assert!(a.next.current.as_ref().unwrap().checkpoint.first_on);
            assert_eq!(a.next.controls.played_counter, 0);
            assert!(
                a.receipts
                    .iter()
                    .any(|row| matches!(row.kind, BgmReceiptKind::QuerySample { value: 0 }))
            );
        } else if index == 13 {
            assert!(a.next.controls.played_counter > 0);
            assert!(
                a.receipts
                    .iter()
                    .any(|row| matches!(row.kind,BgmReceiptKind::QuerySample{value} if value>0))
            );
            assert!(
                a.receipts
                    .iter()
                    .any(|row| matches!(row.kind, BgmReceiptKind::QueryComplete))
            );
        }
        assert!(
            a.next.current.as_ref().unwrap().fault.is_none(),
            "honest ongoing half callback credit{index}"
        );
        ordinary = a.next;
        held = b.next;
    }
    assert!(
        heard_actual_pcm,
        "real fresh Play duration0 must produce audible source PCM"
    );
    assert!(ordinary.next_span_serial > 1);
    assert!(
        ordinary
            .current
            .as_ref()
            .unwrap()
            .checkpoint
            .source_frames_read
            > work::RING_BYTES as u64 / 4
    );
    let before = ordinary.digest();
    let invalid = BgmWorkBudget {
        max_operations: 0,
        ..BgmWorkBudget::default()
    };
    assert!(
        ordinary
            .execute(
                &admissions,
                &credit(65, false),
                &[command(5, BgmSourceCommand::SetRegister { register: 1 })],
                invalid
            )
            .is_err()
    );
    assert_eq!(ordinary.digest(), before);
    assert!(
        ordinary
            .execute(
                &admissions,
                &credit(64, false),
                &[],
                BgmWorkBudget::default()
            )
            .is_err()
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source; opt in with --ignored and LYCORIS_USA_ISO"]
fn playtest_bgm_owned_stop_replacement_and_same_source_producer_pop() -> io::Result<()> {
    let mut assets = source()?;
    let six = admission(&mut assets, 6)?;
    let twenty_five = admission(&mut assets, 25)?;
    let admissions = [six.clone(), twenty_five.clone()];
    let first = token(1, 1);
    let second = token(2, 2);
    let mut state = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false))?;
    for index in 1..=15 {
        let commands = if index == 1 {
            vec![
                command(1, BgmSourceCommand::SetRegister { register: 12500 }),
                command(
                    2,
                    BgmSourceCommand::Play {
                        token: first,
                        music: 6,
                        start_offset: 0,
                        resume: false,
                        ramp: 0,
                    },
                ),
            ]
        } else {
            Vec::new()
        };
        state = state
            .execute(
                &admissions,
                &credit(index, false),
                &commands,
                BgmWorkBudget::default(),
            )?
            .next;
    }
    assert!(state.current.as_ref().unwrap().checkpoint.first_on);
    let cleanup_played = state.controls.played_counter.wrapping_add(1);
    let pushed = state.execute(
        &admissions,
        &credit(16, false),
        &[
            command(
                3,
                BgmSourceCommand::Push {
                    token: first,
                    handle: 1,
                },
            ),
            command(
                4,
                BgmSourceCommand::Stop {
                    token: first,
                    handle: 1,
                    fade: 0,
                },
            ),
            command(
                5,
                BgmSourceCommand::QueryPlayed {
                    token: first,
                    handle: 0,
                },
            ),
        ],
        BgmWorkBudget::default(),
    )?;
    assert_eq!(pushed.next.current.as_ref().unwrap().retiring_stage, 3);
    assert!(pushed.output.is_empty());
    assert_eq!(pushed.next.controls.played_counter, cleanup_played);
    assert!(
        pushed.receipts.iter().any(
            |row| matches!(row.kind,BgmReceiptKind::QuerySample{value} if value==cleanup_played)
        ),
        "Stop cleanup still counts its entry first-on before clearing it"
    );
    let refused = pushed.next.execute(
        &admissions,
        &credit(17, false),
        &[command(
            6,
            BgmSourceCommand::Play {
                token: second,
                music: 25,
                start_offset: 0,
                resume: false,
                ramp: 0,
            },
        )],
        BgmWorkBudget::default(),
    )?;
    assert!(refused.receipts.iter().any(|row| matches!(
        row.kind,
        BgmReceiptKind::RequestAdmission { accepted: false }
    )));
    assert!(
        refused
            .receipts
            .iter()
            .any(|row| row.token == first && matches!(row.kind, BgmReceiptKind::SourceRetired))
    );
    let saved = refused.next.retained.as_ref().unwrap().producer.clone();
    let mut restored = refused.next.current.as_ref().unwrap().checkpoint.clone();
    let synthesis = restored.synthesis.channels;
    let arithmetic = restored.arithmetic;
    restored.restore_producer(&saved)?;
    assert_eq!(restored.synthesis.channels, synthesis);
    assert_eq!(restored.arithmetic, arithmetic);
    assert_eq!(restored.producer, saved.producer);
    assert!(restored.cells.is_empty());
    assert!(restored.partial.is_empty());
    assert!(restored.pending_return.is_none());
    assert_eq!(restored.half_ready, [false; 2]);
    assert!(!restored.first_on);
    // Same-source Pop restores producer into that exact live synthesis owner.
    let resumed = refused.next.execute(
        &admissions,
        &credit(18, false),
        &[command(
            7,
            BgmSourceCommand::Play {
                token: second,
                music: 6,
                start_offset: 0,
                resume: true,
                ramp: 60,
            },
        )],
        BgmWorkBudget::default(),
    )?;
    assert!(
        resumed
            .receipts
            .iter()
            .any(|row| matches!(row.kind, BgmReceiptKind::PlayReply { handle: 1 }))
    );
    let mut resume = resumed.next;
    assert_eq!(resume.controls.ramp.snapshot().elapsed, 1);
    assert_eq!(resume.controls.ramp.snapshot().duration, 60);
    for index in 19..=77 {
        resume = resume
            .execute(
                &admissions,
                &credit(index, false),
                &[],
                BgmWorkBudget::default(),
            )?
            .next;
    }
    assert_eq!(resume.controls.ramp.current(), 127);
    assert!(!resume.controls.ramp.running());
    let spans_before = resume.next_span_serial;
    let stopped = resume.execute(
        &admissions,
        &credit(78, false),
        &[command(
            8,
            BgmSourceCommand::Stop {
                token: second,
                handle: 1,
                fade: 0,
            },
        )],
        BgmWorkBudget::default(),
    )?;
    let retired = stopped.next.execute(
        &admissions,
        &credit(79, false),
        &[],
        BgmWorkBudget::default(),
    )?;
    let replacement = retired.next.execute(
        &admissions,
        &credit(80, false),
        &[command(
            9,
            BgmSourceCommand::Play {
                token: token(3, 3),
                music: 25,
                start_offset: 0,
                resume: false,
                ramp: 0,
            },
        )],
        BgmWorkBudget::default(),
    )?;
    assert_eq!(
        replacement.next.current.as_ref().unwrap().descriptor.music,
        25
    );
    assert_eq!(
        replacement.next.next_span_serial, spans_before,
        "native reset/source replacement cannot reset session-global delivery identity"
    );
    assert_eq!(replacement.next.controls.played_counter, 0);
    let unsupported = replacement.next.execute(
        &admissions,
        &credit(81, false),
        &[command(
            10,
            BgmSourceCommand::Stop {
                token: token(3, 3),
                handle: 1,
                fade: 1,
            },
        )],
        BgmWorkBudget::default(),
    )?;
    assert!(unsupported.receipts.iter().any(|row|matches!(&row.kind,BgmReceiptKind::Unsupported{reason} if reason.contains("nonzero IOP Stop fade"))));
    Ok(())
}

#[test]
#[ignore = "requires original USA source; full first passes, prefer --release --ignored"]
fn playtest_bgm_actual_music6_and25_first_loops_preserve_pcm_and_histories() -> io::Result<()> {
    let mut assets = source()?;
    let mut fresh_assets = source()?;
    for (music, body_hash, ordinary_hash, loop_hash) in [
        (
            6,
            "17e1b2a9093e1a4e198e2c08ad254d1dc6a0110a53ec80a590b079f93c3b3cee",
            "e4aef62192b4990ca0827b17f7dc6a5ecfaee94a3a2a4d5afdb007ceea458c52",
            "e2d5b4080e443dd88ab3c43e5e4755f93d0b285f9bac1968cec6978656a67a1a",
        ),
        (
            25,
            "d2540dcb879c6c68daf9ffababce9c524744cc804601277c58ea2ab3655d3e44",
            "e540fa4597d099af9fa9c25b619e8ce9a9645ac45c60df2df4e01b0bb094a2ee",
            "601c0ecf33ea8fda011812665122f93fd0d46d7d02e8e138e371d7a94ed24a6f",
        ),
    ] {
        let admitted = admission(&mut assets, music)?;
        let fresh = admission(&mut fresh_assets, music)?;
        assert_eq!(digest_hex(admitted.work.identity.sha256), body_hash);
        assert_eq!(
            (
                admitted.work.identity.loop_sequence,
                admitted.work.identity.loop_samples
            ),
            (469, 767)
        );
        let prepared = &admitted.work;
        let mut state = prepared.checkpoint();
        let mut physical = sac::EncodedStream::parse(prepared.input())?;
        let mut oracle = State::default();
        let mut arithmetic = Portable::default();
        let mut first_pass = lycoris_core::sha256::Sha256::new();
        let mut first_loop = lycoris_core::sha256::Sha256::new();
        let mut ordinary_frames = 0u64;
        for block in 0..=prepared.identity.frame_count {
            if state.first_on {
                apply(prepared, &mut state, WorkRequest::DmaRead { frames: 800 })?;
            }
            let is_loop = block == prepared.identity.frame_count;
            if is_loop {
                let entry = physical
                    .rewind_to_loop()?
                    .expect("actual source has a verified loop entry");
                assert_eq!((entry.sequence, entry.sample_offset), (469, 767));
            }
            let receipt = prepare_next(prepared, &mut state, 32511)?;
            let frame = physical
                .next_frame()?
                .expect("actual physical frame exists");
            assert_eq!(receipt.sequence, Some(frame.sequence));
            if is_loop {
                cold_same(prepared, &fresh.work, &state, WorkRequest::BeginTransfer)?;
            }
            apply(prepared, &mut state, WorkRequest::BeginTransfer)?;
            apply(prepared, &mut state, WorkRequest::CompleteTransfer)?;
            if frame.sequence == prepared.identity.final_sequence || is_loop {
                cold_same(prepared, &fresh.work, &state, WorkRequest::Reconstruct)?;
            }
            let before_partial = state.partial.len();
            let reconstructed = apply(prepared, &mut state, WorkRequest::Reconstruct)?;
            let actual = newly_reconstructed(&state, before_partial);
            let decoded = oracle.decode_frame(
                physical.model(),
                &frame,
                prepared.tables(),
                &parameters(32511),
                &mut arithmetic,
            )?;
            let marker = if frame.sequence == prepared.identity.final_sequence {
                pcm_window::OutputMarker::Final
            } else if is_loop {
                pcm_window::OutputMarker::LoopEntry
            } else {
                pcm_window::OutputMarker::Ordinary
            };
            let mut expected = [[0; 2]; 1024];
            let frames = pcm_window::render(
                &decoded,
                marker,
                prepared.identity.final_samples as usize,
                prepared.identity.loop_samples as usize,
                prepared.identity.joint_stereo,
                &mut expected,
            )?;
            assert_eq!(
                actual,
                &expected[..frames],
                "actual staged music{music} sequence{} / loop{is_loop}",
                frame.sequence
            );
            assert_eq!(
                reconstructed.receipt.pcm_hash,
                Some(work::pcm_hash(&expected[..frames]))
            );
            assert_eq!(state.producer.entropy, oracle.entropy.snapshot());
            assert_eq!(state.synthesis.channels, oracle.synthesis.channels);
            assert_eq!(state.arithmetic, arithmetic.snapshot());
            if is_loop {
                assert_eq!(frames, 257);
                fold_pcm(&mut first_loop, &actual);
            } else {
                ordinary_frames += frames as u64;
                fold_pcm(&mut first_pass, &actual);
            }
            return_full_block(prepared, &mut state)?;
            assert!(
                !state.producer.eof,
                "looping source cannot become nonloop EOF"
            );
        }
        assert_eq!(
            digest_hex(first_pass.finish()),
            ordinary_hash,
            "preserved independent Portable corpus first-pass PCM"
        );
        assert_eq!(
            digest_hex(first_loop.finish()),
            loop_hash,
            "preserved independent Portable corpus first-loop PCM"
        );
        assert_eq!(
            ordinary_frames,
            u64::from(prepared.identity.frame_count - 1) * 1024
                + u64::from(prepared.identity.final_samples)
        );
        assert_eq!(state.producer.loop_cycle, 1);
        assert!(state.first_on);
        assert!(
            state.source_frames_read > work::RING_BYTES as u64 / 4,
            "actual multiple DMA half cycles"
        );
        assert_eq!(
            state.partial.len(),
            ((ordinary_frames + 257) % 1024) as usize
        );
        cold_same(
            prepared,
            &fresh.work,
            &state,
            WorkRequest::DmaRead { frames: 800 },
        )?;
        eprintln!(
            "BGM_ACTUAL_FIRST_LOOP music{music} frames{ordinary_frames} returned{} read{} partial{} digest{}",
            state.full_returns,
            state.source_frames_read,
            state.partial.len(),
            digest_hex(state.digest())
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA source; opt in with --ignored and LYCORIS_USA_ISO"]
fn playtest_bgm_actual_nonloop_final_tail_and_management_retirement_are_separate() -> io::Result<()>
{
    let mut assets = source()?;
    let short = admission(&mut assets, 113)?;
    let mut fresh_assets = source()?;
    let fresh = admission(&mut fresh_assets, 113)?;
    assert_eq!(short.descriptor.disk, 154);
    assert_eq!(
        digest_hex(short.work.identity.sha256),
        "7ed8b7b548f2af68764f31fbe19cf3ed0401edff6189e849447ecfa10103e23c"
    );
    assert_eq!(
        (
            short.work.identity.frame_count,
            short.work.identity.final_samples
        ),
        (80, 704)
    );
    assert!(short.work.identity.loop_cursor.is_none());
    // The lower stage owns the exact final704 and its short partial. It never
    // throws at verified producer EOF or pads a fictitious full return.
    let mut lower = short.work.checkpoint();
    let mut pcm = lycoris_core::sha256::Sha256::new();
    for frame in 1..=80 {
        if lower.first_on {
            apply(
                &short.work,
                &mut lower,
                WorkRequest::DmaRead { frames: 800 },
            )?;
        }
        assert_eq!(
            prepare_next(&short.work, &mut lower, 32511)?.sequence,
            Some(frame)
        );
        if frame == 80 {
            assert!(lower.producer.eof);
            assert_eq!(lower.cells.len(), 1);
            let stopped = apply(
                &short.work,
                &mut lower,
                WorkRequest::Prepare {
                    parameters: parameters(32511),
                },
            )?;
            assert_eq!(stopped.receipt.kind, WorkReceiptKind::Blocked);
            assert_eq!(lower.cells.len(), 1);
            cold_same(&short.work, &fresh.work, &lower, WorkRequest::BeginTransfer)?;
        }
        apply(&short.work, &mut lower, WorkRequest::BeginTransfer)?;
        apply(&short.work, &mut lower, WorkRequest::CompleteTransfer)?;
        if frame == 80 {
            cold_same(&short.work, &fresh.work, &lower, WorkRequest::Reconstruct)?;
        }
        let previous_partial = lower.partial.len();
        apply(&short.work, &mut lower, WorkRequest::Reconstruct)?;
        fold_pcm(&mut pcm, &newly_reconstructed(&lower, previous_partial));
        return_full_block(&short.work, &mut lower)?;
    }
    assert_eq!(
        digest_hex(pcm.finish()),
        "bc104f0b677925bf1307a1629ec0a42609fa4ab28f5c32c00f3db5c4bcc9f5cf"
    );
    assert_eq!(lower.full_returns, 79);
    assert_eq!(lower.partial.len(), 704);
    assert!(lower.pending_return.is_none());
    let tail = lower.partial.clone();
    let ended = apply(
        &short.work,
        &mut lower,
        WorkRequest::Prepare {
            parameters: parameters(32511),
        },
    )?;
    assert_eq!(ended.receipt.kind, WorkReceiptKind::Blocked);
    assert_eq!(lower.partial, tail);
    cold_same(
        &short.work,
        &fresh.work,
        &lower,
        WorkRequest::DmaRead { frames: 800 },
    )?;

    // Production FIFO receives B1 with a two-cell final packet. Native Main
    // stops after its already-selected decode; it must not wait an invented
    // extra credit to drain every final cell or all ring samples.
    let owned = token(1, 1);
    let prepared = [short.clone()];
    let rebound = [fresh];
    let mut head = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false))?;
    let mut eof_checkpoint = None;
    let mut future = Vec::new();
    let mut retired = false;
    for serial in 1..=180 {
        let cleanup_wake = head.current.as_ref().is_some_and(|owner| {
            owner.stop_pending && owner.retiring_stage == 1 && owner.checkpoint.first_on
        });
        let before_played = head.controls.played_counter;
        let commands = if serial == 1 {
            vec![
                command(1, BgmSourceCommand::SetRegister { register: 32767 }),
                command(
                    2,
                    BgmSourceCommand::Play {
                        token: owned,
                        music: 113,
                        start_offset: 0,
                        resume: false,
                        ramp: 0,
                    },
                ),
            ]
        } else if cleanup_wake {
            vec![command(
                3,
                BgmSourceCommand::QueryPlayed {
                    token: owned,
                    handle: 0,
                },
            )]
        } else {
            Vec::new()
        };
        let step = head.execute(
            &prepared,
            &credit(serial, false),
            &commands,
            BgmWorkBudget::default(),
        )?;
        let owner = step.next.current.as_ref().unwrap();
        assert!(owner.fault.is_none());
        assert!(
            !step
                .receipts
                .iter()
                .any(|receipt| matches!(receipt.kind, BgmReceiptKind::Unsupported { .. }))
        );
        if cleanup_wake {
            assert_eq!(
                step.next.controls.played_counter,
                before_played.wrapping_add(1)
            );
            assert!(step.receipts.iter().any(|receipt|matches!(receipt.kind,BgmReceiptKind::QuerySample{value} if value==before_played.wrapping_add(1))),"natural EOF cleanup counts entry first-on before clear");
        }
        if eof_checkpoint.is_some() {
            future.push((
                serial,
                commands,
                step.next.digest(),
                step.work_receipts.clone(),
                step.receipts.clone(),
                step.output.clone(),
            ));
        }
        if owner.checkpoint.producer.eof && owner.stop_pending && owner.retiring_stage == 1 {
            assert!(
                owner
                    .checkpoint
                    .cells
                    .iter()
                    .any(|cell| cell.frame.sequence == 80),
                "EOF metadata cannot wait for the queued final cell to drain"
            );
            assert!(
                owner.checkpoint.partial.is_empty(),
                "the already-selected predecessor was an ordinary full frame"
            );
            assert_eq!(
                owner.handle, 1,
                "EOF/accepted Stop still owns native SAC AC2 liveness"
            );
            assert!(
                step.work_receipts
                    .iter()
                    .any(|receipt| receipt.kind == WorkReceiptKind::TransferCompleted)
            );
            eof_checkpoint = Some(step.next.clone());
        }
        retired |= step.receipts.iter().any(|receipt| {
            receipt.token == owned && matches!(receipt.kind, BgmReceiptKind::SourceRetired)
        });
        head = step.next;
        if retired {
            break;
        }
    }
    assert!(
        retired,
        "actual short nonloop track must naturally retire within a bounded source future"
    );
    let mut cold =
        eof_checkpoint.expect("actual received EOF cut was observed with its final queued cell");
    let imported_ring = cold
        .current
        .as_ref()
        .unwrap()
        .checkpoint
        .ring
        .as_ref()
        .to_vec()
        .into();
    cold.current.as_mut().unwrap().checkpoint.ring = imported_ring;
    assert!(!future.is_empty());
    for (serial, commands, digest, work_receipts, receipts, output) in future {
        let actual = cold.execute(
            &rebound,
            &credit(serial, false),
            &commands,
            BgmWorkBudget::default(),
        )?;
        assert_eq!(
            actual.next.digest(),
            digest,
            "EOF cold numeric future credit{serial}"
        );
        assert_eq!(actual.work_receipts, work_receipts);
        assert_eq!(actual.receipts, receipts);
        assert_eq!(actual.output, output);
        cold = actual.next;
    }
    assert_eq!(cold.current.as_ref().unwrap().handle, 0);
    assert!(!cold.current.as_ref().unwrap().checkpoint.first_on);
    let liveness = cold.execute(
        &rebound,
        &credit(cold.last_credit_serial + 1, false),
        &[command(
            4,
            BgmSourceCommand::RequestLiveness {
                token: owned,
                handle: 1,
            },
        )],
        BgmWorkBudget::default(),
    )?;
    assert!(
        liveness
            .receipts
            .iter()
            .any(|receipt| matches!(receipt.kind, BgmReceiptKind::Liveness { playing: false }))
    );
    assert!(liveness.output.is_empty());
    eprintln!(
        "BGM_ACTUAL_NONLOOP music113 lower704={}, native_retired_credit{} digest{}",
        tail.len(),
        head.last_credit_serial,
        digest_hex(head.digest())
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source; opt in with --ignored and LYCORIS_USA_ISO"]
fn playtest3_bgm_fresh_fade_duration_retains_pcm_and_replay() -> io::Result<()> {
    let mut assets = source()?;
    let six = admission(&mut assets, 6)?;
    let fresh = admission(&mut source()?, 6)?;
    let first = token(1, 1);
    for duration in [0, 6, 60, 0x1_003c] {
        let initial = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false))?;
        let commands = [
            command(1, BgmSourceCommand::SetRegister { register: 12500 }),
            command(
                2,
                BgmSourceCommand::Play {
                    token: first,
                    music: 6,
                    start_offset: duration,
                    resume: false,
                    ramp: 0,
                },
            ),
        ];
        let mut state = initial
            .execute(
                std::slice::from_ref(&six),
                &credit(1, false),
                &commands,
                BgmWorkBudget::default(),
            )?
            .next;
        assert!(
            state.current.is_some(),
            "fresh nonzero duration must admit the source"
        );
        let ramp = state.controls.ramp.snapshot();
        assert_eq!(ramp.duration, duration as u16);
        assert_eq!(ramp.elapsed, if duration as u16 == 0 { 0 } else { 1 });
        assert_eq!(
            state.current.as_ref().unwrap().checkpoint.producer.cursor,
            {
                let mut reference = six.work.checkpoint();
                prepare_next(&six.work, &mut reference, 0)?;
                prepare_next(&six.work, &mut reference, 0)?;
                reference.producer.cursor
            }
        );
        let mut audible = false;
        for serial in 2..=90 {
            let saved = state.clone();
            let expected = state.execute(
                std::slice::from_ref(&six),
                &credit(serial, false),
                &[],
                BgmWorkBudget::default(),
            )?;
            let replay = saved.execute(
                std::slice::from_ref(&fresh),
                &credit(serial, false),
                &[],
                BgmWorkBudget::default(),
            )?;
            assert_eq!(expected.next.digest(), replay.next.digest());
            assert_eq!(expected.receipts, replay.receipts);
            assert_eq!(expected.work_receipts, replay.work_receipts);
            assert_eq!(expected.output, replay.output);
            audible |= expected
                .output
                .iter()
                .flat_map(|span| span.pcm.iter())
                .flatten()
                .any(|sample| *sample != 0);
            state = expected.next;
        }
        assert!(audible, "nonzero native fade must produce real source PCM");
        assert_eq!(state.controls.ramp.current(), 127);
        assert!(state.current.as_ref().unwrap().checkpoint.first_on);
        assert!(
            state
                .current
                .as_ref()
                .unwrap()
                .checkpoint
                .source_frames_read
                > 0
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA source; opt in with --ignored and LYCORIS_USA_ISO"]
fn playtest3_bgm_push_preserves_inflight_producer_without_rewinding_synthesis() -> io::Result<()> {
    let mut assets = source()?;
    let six = admission(&mut assets, 6)?;
    let fresh = admission(&mut source()?, 6)?;
    let mut state = six.work.checkpoint();
    prepare_next(&six.work, &mut state, 12500)?;
    apply(&six.work, &mut state, WorkRequest::BeginTransfer)?;
    assert!(state.transfer_pending);
    let saved_transfer = state.producer_checkpoint()?;
    assert_eq!(saved_transfer.producer, state.producer);
    assert!(saved_transfer.cells.is_empty());
    let before = state.clone();
    apply(&six.work, &mut state, WorkRequest::CompleteTransfer)?;
    apply(&six.work, &mut state, WorkRequest::Reconstruct)?;
    apply(&six.work, &mut state, WorkRequest::SubmitReturn)?;
    assert!(state.return_submitted);
    let saved_return = state.producer_checkpoint()?;
    assert_eq!(saved_return, saved_transfer);
    let synthesis = state.synthesis.clone();
    let arithmetic = state.arithmetic;
    let ring = state.ring.clone();
    state.restore_producer(&saved_return)?;
    fresh.work.validate_checkpoint(&state)?;
    assert_eq!(state.synthesis.channels, synthesis.channels);
    assert_eq!(state.arithmetic, arithmetic);
    assert_eq!(state.ring, ring);
    assert!(!state.transfer_pending);
    assert!(!state.return_submitted);
    assert!(state.pending_return.is_none());
    assert_eq!(state.producer, before.producer);
    cold_same(
        &six.work,
        &fresh.work,
        &state,
        WorkRequest::Prepare {
            parameters: parameters(12500),
        },
    )?;
    Ok(())
}

#[test]
#[ignore = "requires original USA source; opt in with --ignored and LYCORIS_USA_ISO"]
fn playtest3_bgm_push_at_native_return_backpressure_replays_same_source_pop() -> io::Result<()> {
    let six = admission(&mut source()?, 6)?;
    let fresh = admission(&mut source()?, 6)?;
    let owned = token(1, 1);
    let mut state = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false))?
        .execute(
            std::slice::from_ref(&six),
            &credit(1, false),
            &[
                command(1, BgmSourceCommand::SetRegister { register: 12500 }),
                command(
                    2,
                    BgmSourceCommand::Play {
                        token: owned,
                        music: 6,
                        start_offset: 0,
                        resume: false,
                        ramp: 0,
                    },
                ),
            ],
            BgmWorkBudget::default(),
        )?
        .next;
    for serial in 2..=200 {
        if state.current.as_ref().unwrap().checkpoint.return_submitted {
            break;
        }
        state = state
            .execute(
                std::slice::from_ref(&six),
                &credit(serial, false),
                &[],
                BgmWorkBudget::default(),
            )?
            .next;
    }
    assert!(
        state.current.as_ref().unwrap().checkpoint.return_submitted,
        "ordinary small-ring source work must retain a blocked PCM return"
    );
    let producer = state
        .current
        .as_ref()
        .unwrap()
        .checkpoint
        .producer_checkpoint()?;
    let history = state.current.as_ref().unwrap().checkpoint.synthesis.clone();
    let old_returns = state.current.as_ref().unwrap().checkpoint.full_returns;
    let serial = state.last_credit_serial + 1;
    let pause = [
        command(
            3,
            BgmSourceCommand::Push {
                token: owned,
                handle: 1,
            },
        ),
        command(
            4,
            BgmSourceCommand::Stop {
                token: owned,
                handle: 1,
                fade: 0,
            },
        ),
    ];
    let expected = state.execute(
        std::slice::from_ref(&six),
        &credit(serial, false),
        &pause,
        BgmWorkBudget::default(),
    )?;
    let cold = state.execute(
        std::slice::from_ref(&fresh),
        &credit(serial, false),
        &pause,
        BgmWorkBudget::default(),
    )?;
    assert_eq!(expected.next.digest(), cold.next.digest());
    assert_eq!(expected.work_receipts, cold.work_receipts);
    assert_eq!(expected.receipts, cold.receipts);
    assert_eq!(expected.output, cold.output);
    state = expected.next;
    assert_eq!(state.retained.as_ref().unwrap().producer, producer);
    assert_eq!(
        state
            .current
            .as_ref()
            .unwrap()
            .checkpoint
            .synthesis
            .channels,
        history.channels
    );
    assert!(!state.current.as_ref().unwrap().checkpoint.return_submitted);
    let serial = state.last_credit_serial + 1;
    state = state
        .execute(
            std::slice::from_ref(&six),
            &credit(serial, false),
            &[],
            BgmWorkBudget::default(),
        )?
        .next;
    assert_eq!(state.current.as_ref().unwrap().handle, 0);
    let serial = state.last_credit_serial + 1;
    let pop = [command(
        5,
        BgmSourceCommand::Play {
            token: owned,
            music: 6,
            start_offset: 0,
            resume: true,
            ramp: 60,
        },
    )];
    let expected = state.execute(
        std::slice::from_ref(&six),
        &credit(serial, false),
        &pop,
        BgmWorkBudget::default(),
    )?;
    let actual = state.execute(
        std::slice::from_ref(&fresh),
        &credit(serial, false),
        &pop,
        BgmWorkBudget::default(),
    )?;
    assert_eq!(expected.next.digest(), actual.next.digest());
    assert_eq!(expected.output, actual.output);
    assert_eq!(expected.work_receipts, actual.work_receipts);
    assert_eq!(expected.receipts, actual.receipts);
    state = expected.next;
    assert_eq!(state.controls.ramp.snapshot().duration, 60);
    assert_eq!(state.controls.ramp.current(), 2);
    assert!(
        state
            .current
            .as_ref()
            .unwrap()
            .checkpoint
            .producer
            .cursor
            .offset
            >= producer.producer.cursor.offset
    );
    assert!(state.current.as_ref().unwrap().checkpoint.full_returns >= old_returns);
    let mut audible = false;
    for _ in 0..90 {
        let serial = state.last_credit_serial + 1;
        let expected = state.execute(
            std::slice::from_ref(&six),
            &credit(serial, false),
            &[],
            BgmWorkBudget::default(),
        )?;
        let replay = state.execute(
            std::slice::from_ref(&fresh),
            &credit(serial, false),
            &[],
            BgmWorkBudget::default(),
        )?;
        assert_eq!(expected.next.digest(), replay.next.digest());
        assert_eq!(expected.work_receipts, replay.work_receipts);
        assert_eq!(expected.receipts, replay.receipts);
        assert_eq!(expected.output, replay.output);
        audible |= expected
            .output
            .iter()
            .flat_map(|span| span.pcm.iter())
            .flatten()
            .any(|sample| *sample != 0);
        state = expected.next;
    }
    assert!(audible, "retained producer Pop must resume actual PCM");
    Ok(())
}

#[test]
#[ignore = "requires original USA source; opt in with --ignored and LYCORIS_USA_ISO"]
fn playtest17_bgm_different_source_push_pop_preserves_continuation_pcm_and_cold_replay()
-> io::Result<()> {
    use lycoris_engine::bgm_control::stream_header_gain;

    fn advance(
        state: &mut BgmWorkState,
        admissions: &[BgmPreparedAdmission],
        commands: &[StampedBgmSourceCommand],
    ) -> io::Result<lycoris_engine::bgm_source::BgmSourceStep> {
        let step = state.execute(
            admissions,
            &credit(state.last_credit_serial + 1, false),
            commands,
            BgmWorkBudget::default(),
        )?;
        assert!(
            !step
                .receipts
                .iter()
                .any(|row| matches!(&row.kind, BgmReceiptKind::Unsupported { .. }))
        );
        *state = step.next.clone();
        Ok(step)
    }

    // Decode directly from the requested compressed cursor, independently of
    // producer rebind, the staged lower-work driver, and its prepared cells.
    fn continuation(
        source: &work::PreparedSource,
        producer: &work::ProducerCheckpoint,
        live: &work::Checkpoint,
        gain: i16,
    ) -> io::Result<(u16, [u8; 32], State, Portable)> {
        assert!(!producer.producer.loop_next && !producer.producer.cursor.finished);
        let mut stream = sac::EncodedStream::parse(source.input())?;
        stream.restore_cursor(producer.producer.cursor)?;
        let frame = stream
            .next_frame()?
            .ok_or_else(|| io::Error::other("continuation frame absent"))?;
        let mut decoder = State {
            entropy: sac::EntropyHistory::from_snapshot(producer.producer.entropy),
            synthesis: live.synthesis.clone(),
        };
        let mut arithmetic = Portable::from_snapshot(live.arithmetic)?;
        let decoded = decoder.decode_frame(
            stream.model(),
            &frame,
            source.tables(),
            &parameters(gain),
            &mut arithmetic,
        )?;
        let mut pcm = [[0; 2]; 1024];
        let count = pcm_window::render(
            &decoded,
            pcm_window::OutputMarker::Ordinary,
            source.identity.final_samples as usize,
            source.identity.loop_samples as usize,
            source.identity.joint_stereo,
            &mut pcm,
        )?;
        assert_eq!(count, 1024);
        Ok((decoded.sequence, work::pcm_hash(&pcm), decoder, arithmetic))
    }

    let mut assets = source()?;
    let field = admission(&mut assets, 6)?;
    let battle = admission(&mut assets, 25)?;
    let admissions = [field.clone(), battle.clone()];
    let mut fresh_assets = source()?;
    let cold_admissions = [
        admission(&mut fresh_assets, 6)?,
        admission(&mut fresh_assets, 25)?,
    ];
    let field_token = token(1, 1);
    let battle_token = token(1, 2);
    let resumed_token = token(1, 3);
    let mut state = BgmWorkState::new(QualifiedBgmInit::usa_small_ring(false))?;
    advance(
        &mut state,
        &admissions,
        &[
            command(1, BgmSourceCommand::SetRegister { register: 12500 }),
            command(
                2,
                BgmSourceCommand::Play {
                    token: field_token,
                    music: 6,
                    start_offset: 0,
                    resume: false,
                    ramp: 0,
                },
            ),
        ],
    )?;
    for _ in 0..39 {
        advance(&mut state, &admissions, &[])?;
    }
    advance(
        &mut state,
        &admissions,
        &[
            command(
                3,
                BgmSourceCommand::Push {
                    token: field_token,
                    handle: 1,
                },
            ),
            command(
                4,
                BgmSourceCommand::Stop {
                    token: field_token,
                    handle: 1,
                    fade: 0,
                },
            ),
        ],
    )?;
    advance(&mut state, &admissions, &[])?;
    assert_eq!(state.current.as_ref().unwrap().handle, 0);
    let saved = state.retained.as_ref().unwrap().producer.clone();
    assert!(saved.producer.cursor.offset > field.work.identity.first_frame);

    // Fresh battle Play must already use the field owner's latest history;
    // zeroing it here would make a subsequent Pop's lineage incorrect.
    let before_battle = state.current.as_ref().unwrap().checkpoint.clone();
    let initial_battle = battle.work.checkpoint().producer_checkpoint()?;
    let expected_battle = continuation(
        &battle.work,
        &initial_battle,
        &before_battle,
        stream_header_gain(12500, 127),
    )?;
    let started = advance(
        &mut state,
        &admissions,
        &[command(
            5,
            BgmSourceCommand::Play {
                token: battle_token,
                music: 25,
                start_offset: 0,
                resume: false,
                ramp: 0,
            },
        )],
    )?;
    let reconstructed = started
        .work_receipts
        .iter()
        .find(|row| row.kind == WorkReceiptKind::Reconstructed)
        .unwrap();
    assert_eq!(reconstructed.pcm_hash, Some(expected_battle.1));
    assert_eq!(
        state
            .current
            .as_ref()
            .unwrap()
            .checkpoint
            .synthesis
            .channels,
        expected_battle.2.synthesis.channels
    );
    assert_eq!(state.retained.as_ref().unwrap().producer, saved);
    for _ in 0..39 {
        advance(&mut state, &admissions, &[])?;
    }
    advance(
        &mut state,
        &admissions,
        &[command(
            6,
            BgmSourceCommand::Stop {
                token: battle_token,
                handle: 1,
                fade: 0,
            },
        )],
    )?;
    advance(&mut state, &admissions, &[])?;
    assert_eq!(state.current.as_ref().unwrap().handle, 0);
    let live = state.current.as_ref().unwrap().checkpoint.clone();
    assert_ne!(live.identity, saved.identity);
    assert_ne!(live.synthesis.channels, before_battle.synthesis.channels);

    // A foreign requested track must not consume the qualified saved source.
    let rejected = state.execute(
        &admissions,
        &credit(state.last_credit_serial + 1, false),
        &[command(
            7,
            BgmSourceCommand::Play {
                token: resumed_token,
                music: 25,
                start_offset: 0,
                resume: true,
                ramp: 60,
            },
        )],
        BgmWorkBudget::default(),
    )?;
    assert!(rejected.receipts.iter().any(
        |row| matches!(&row.kind, BgmReceiptKind::Unsupported { reason }
        if reason.contains("retained producer does not match"))
    ));
    assert_eq!(rejected.next.retained.as_ref().unwrap().producer, saved);
    assert_eq!(
        rejected.next.current.as_ref().unwrap().checkpoint.digest(),
        live.digest()
    );

    let expected = continuation(&field.work, &saved, &live, stream_header_gain(12500, 2))?;
    let wrong_restart = continuation(
        &field.work,
        &field.work.checkpoint().producer_checkpoint()?,
        &live,
        stream_header_gain(12500, 2),
    )?;
    assert_ne!(
        expected.0, wrong_restart.0,
        "Pop must not restart the field track"
    );
    let commands = [command(
        7,
        BgmSourceCommand::Play {
            token: resumed_token,
            music: 6,
            start_offset: 0,
            resume: true,
            ramp: 60,
        },
    )];
    let mut cold = state.clone();
    cold.current.as_mut().unwrap().checkpoint.ring = live.ring.as_ref().to_vec().into();
    let pop = advance(&mut state, &admissions, &commands)?;
    let replay = advance(&mut cold, &cold_admissions, &commands)?;
    assert_eq!(pop.next.digest(), replay.next.digest());
    assert_eq!(pop.work_receipts, replay.work_receipts);
    assert_eq!(pop.receipts, replay.receipts);
    assert_eq!(pop.output, replay.output);
    assert!(
        pop.receipts
            .iter()
            .any(|row| matches!(row.kind, BgmReceiptKind::PlayReply { handle: 1 }))
    );
    let reconstructed = pop
        .work_receipts
        .iter()
        .find(|row| row.kind == WorkReceiptKind::Reconstructed)
        .unwrap();
    assert_eq!(reconstructed.sequence, Some(expected.0));
    assert_eq!(reconstructed.pcm_hash, Some(expected.1));
    let owner = state.current.as_ref().unwrap();
    assert_eq!(owner.descriptor.as_ref(), field.descriptor.as_ref());
    assert_eq!(owner.token, resumed_token);
    assert_eq!(
        owner.checkpoint.synthesis.channels,
        expected.2.synthesis.channels
    );
    assert_eq!(owner.checkpoint.arithmetic, expected.3.snapshot());
    assert!(owner.checkpoint.source_frames_read >= live.source_frames_read);
    assert!(owner.checkpoint.next_receipt > live.next_receipt);
    assert!(
        state.retained.is_none(),
        "native successful Pop consumes one Push"
    );
    assert_eq!(state.controls.played_counter, 0);
    assert_eq!(state.controls.ramp.current(), 2);
    assert_eq!(state.controls.ramp.snapshot().duration, 60);

    let mut audible = false;
    for _ in 0..64 {
        let step = advance(&mut state, &admissions, &[])?;
        let replay = advance(&mut cold, &cold_admissions, &[])?;
        assert_eq!(step.next.digest(), replay.next.digest());
        assert_eq!(step.work_receipts, replay.work_receipts);
        assert_eq!(step.receipts, replay.receipts);
        assert_eq!(step.output, replay.output);
        audible |= step
            .output
            .iter()
            .flat_map(|span| span.pcm.iter())
            .flatten()
            .any(|sample| *sample != 0);
        for span in step.output {
            assert_eq!(span.source_identity, field.descriptor.identity);
            assert_eq!(span.token, resumed_token);
        }
    }
    assert!(
        audible,
        "different-source Pop must deliver resumed actual source PCM"
    );
    assert_eq!(state.controls.ramp.current(), 127);
    assert!(!state.controls.ramp.running());
    Ok(())
}
