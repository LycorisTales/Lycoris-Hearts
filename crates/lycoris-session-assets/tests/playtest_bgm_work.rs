//! Actual USA SAC bodies through the sole staged source owner. These complement
//! the high-level authored-map/World and app production-codec tests.
use lycoris_core::GameBuild;
use lycoris_engine::{bgm_source::BgmPreparedAdmission, world::EventAssets};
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

#[test]
#[ignore = "requires original USA source; opt in with --ignored and LYCORIS_USA_ISO"]
fn playtest_bgm_thirteen_actual_returns_match_shared_reconstruction_and_cold_stages()
-> io::Result<()> {
    let mut assets = source()?;
    let six = admission(&mut assets, 6)?;
    let mut fresh_assets = source()?;
    let fresh = admission(&mut fresh_assets, 6)?;
    assert!(!Arc::ptr_eq(&six.work, &fresh.work));
    // The decoder tables are built in and shared by every source.
    assert!(std::ptr::eq(six.work.tables(), fresh.work.tables()));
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
