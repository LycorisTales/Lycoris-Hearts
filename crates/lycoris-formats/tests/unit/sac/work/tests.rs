use super::*;

#[test]
fn cached_ring_hash_preserves_clones_and_independently_imported_bytes() {
    let mut ring: Arc<[u8]> = (0..RING_BYTES).map(|i| (i % 251) as u8).collect();
    let original = hash(&ring);
    assert_eq!(ring_digest(&ring), original);
    let retained = Arc::clone(&ring);
    let imported: Arc<[u8]> = ring.to_vec().into();
    assert!(!Arc::ptr_eq(&ring, &imported));
    assert_eq!(ring_digest(&imported), original);

    Arc::make_mut(&mut ring)[RING_BYTES - 1] ^= 0xff;
    assert_ne!(ring_digest(&ring), original);
    assert_eq!(ring_digest(&ring), hash(&ring));
    assert_eq!(ring_digest(&retained), original);
    assert_eq!(ring_digest(&imported), original);
}

#[test]
fn cached_ring_hash_revalidates_exclusive_mutation_and_bounds_retention() {
    let mut ring: Arc<[u8]> = vec![0x35; RING_BYTES].into();
    let original = ring_digest(&ring);
    assert_eq!(Arc::strong_count(&ring), 1);
    Arc::make_mut(&mut ring)[0] = 0xab;
    assert_eq!(ring_digest(&ring), hash(&ring));
    assert_ne!(ring_digest(&ring), original);

    let rings: Vec<Arc<[u8]>> = (0..12).map(|byte| vec![byte; RING_BYTES].into()).collect();
    for ring in rings.iter().chain(rings.iter().rev()) {
        assert_eq!(ring_digest(ring), hash(ring));
        RING_DIGESTS.with_borrow(|entries| assert!(entries.len() <= 4));
    }
}

fn fixture() -> io::Result<PreparedSource> {
    // A real bounded container shape with an all-zero entropy frame; these
    // synthetic tables are a portable digest fixture, not console audio proof.
    let mut bytes = vec![0; 32];
    bytes[0..4].copy_from_slice(&32u32.to_le_bytes());
    bytes[12..14].copy_from_slice(&7u16.to_le_bytes());
    bytes[14..16].copy_from_slice(&1023u16.to_le_bytes());
    let mut model = vec![0; 257];
    model[0] = 0xff;
    model[1] = 0x7f;
    bytes.extend_from_slice(&model);
    bytes.extend_from_slice(&[0xd9, 0x09, 4, 0, 7, 0, 0, 0, 0, 0, 0, 0]);
    let tables = QualifiedTables {
        tables: Arc::new(decoder::Tables {
            pass1: super::super::pass1::Tables {
                transform: [[0; 4]; 16],
                lookup: [[0; 2]; 512],
            },
            idct: super::super::idct::Tables {
                vectors: [[0; 4]; 256],
            },
            pass3: super::super::pass3::Tables {
                window: [[0; 4]; 128],
                synthesis: [[0; 4]; 8],
            },
        }),
        hashes: [[0; 32]; 3],
    };
    PreparedSource::prepare(bytes.into(), &tables)
}

fn canonical_digest(checkpoint: &Checkpoint) -> [u8; 32] {
    let mut sha = Sha256::new();
    canonical_fold(checkpoint, &mut sha);
    sha.finish()
}

#[test]
fn cached_ring_keeps_canonical_receipts_across_every_lower_request() -> io::Result<()> {
    let source = fixture()?;
    let mut state = source.checkpoint();
    let initial = state.clone();
    let initial_digest = canonical_digest(&initial);
    let requests = [
        WorkRequest::FillInput {
            bytes: source.identity.bytes,
        },
        WorkRequest::Prepare {
            parameters: FrameParameters {
                gain: 1,
                pass1_entry_vf1: [[0; 4]; 2],
                pass3_entry_vf2: [[0; 4]; 2],
            },
        },
        WorkRequest::BeginTransfer,
        WorkRequest::CompleteTransfer,
        WorkRequest::Reconstruct,
        WorkRequest::SubmitReturn,
        WorkRequest::AcceptReturn,
        WorkRequest::DmaRead { frames: 800 },
    ];
    for request in requests {
        if matches!(request, WorkRequest::SubmitReturn) {
            let block = state
                .pending_return
                .as_mut()
                .ok_or_else(|| io::Error::other("fixture reconstruction produced no block"))?;
            Arc::make_mut(&mut block.pcm)[17] = [123, -456];
        }
        let before = canonical_digest(&state);
        let step = source.apply(&state, request)?;
        assert_eq!(step.receipt.before, before);
        assert_eq!(step.receipt.after, canonical_digest(&step.next));
        assert_eq!(step.next.digest(), canonical_digest(&step.next));
        assert!(Arc::ptr_eq(&step.next.ring, &step.next.ring_digest.bytes));
        state = step.next;
        assert_eq!(initial.digest(), initial_digest);
    }
    assert_ne!(state.digest(), initial_digest);
    assert!(!Arc::ptr_eq(&state.ring, &initial.ring));
    assert_eq!(state.ring_digest.sha256, hash(&state.ring));
    assert_eq!(initial.ring_digest.sha256, hash(&initial.ring));
    // One accepted block does not fill a half. Admit a valid DMA state to
    // verify the exact nonzero planar bytes written by the real return path.
    state.first_on = true;
    state.ring_read = 0;
    let read = source.apply(&state, WorkRequest::DmaRead { frames: 800 })?;
    assert_eq!(read.receipt.before, canonical_digest(&state));
    assert_eq!(read.receipt.after, canonical_digest(&read.next));
    assert_eq!(
        read.output.first().and_then(|span| span.pcm.get(17)),
        Some(&[123, -456])
    );
    let producer = read.next.producer_checkpoint()?;
    let mut restored = read.next.clone();
    restored.restore_producer(&producer)?;
    assert!(Arc::ptr_eq(&restored.ring, &restored.ring_digest.bytes));
    assert_eq!(restored.digest(), canonical_digest(&restored));
    Ok(())
}

#[test]
fn public_ring_replacement_and_copy_on_write_cannot_reuse_a_stale_digest() -> io::Result<()> {
    let source = fixture()?;
    let original = source.checkpoint();
    let before = original.digest();
    let shared = original.clone();
    assert!(Arc::ptr_eq(&shared.ring, &shared.ring_digest.bytes));
    assert_eq!(shared.digest(), before);
    let mut replaced = original.clone();
    replaced.ring = vec![0x42; RING_BYTES].into();
    assert!(!Arc::ptr_eq(&replaced.ring, &replaced.ring_digest.bytes));
    assert_ne!(replaced.digest(), before);
    assert_eq!(replaced.digest(), canonical_digest(&replaced));
    assert_eq!(
        replaced.retained_bytes(),
        original.retained_bytes() + RING_BYTES
    );
    assert!(replaced.retained_bytes() > CHECKPOINT_LIMIT);
    replaced.validate()?;
    let mut copied = original.clone();
    Arc::make_mut(&mut copied.ring)[3] = 0x7f;
    assert!(!Arc::ptr_eq(&copied.ring, &copied.ring_digest.bytes));
    assert_eq!(copied.digest(), canonical_digest(&copied));
    let first = copied.digest();
    Arc::make_mut(&mut copied.ring)[4] = 0x56;
    assert_ne!(copied.digest(), first);
    assert_eq!(copied.digest(), canonical_digest(&copied));
    assert_eq!(original.digest(), before);
    assert_eq!(shared.digest(), before);
    assert_eq!(original.ring[3], 0);
    assert_eq!(original.ring[4], 0);
    // Cold body import keeps identical canonical state without requiring the
    // cache's allocation to have survived external reconstruction.
    let mut imported = original.clone();
    imported.ring = original.ring.as_ref().to_vec().into();
    assert!(!Arc::ptr_eq(&imported.ring, &imported.ring_digest.bytes));
    source.validate_checkpoint(&imported)?;
    assert_eq!(imported.digest(), before);
    let step = source.apply(&imported, WorkRequest::FillInput { bytes: 0 })?;
    assert_eq!(step.receipt.before, before);
    assert_eq!(step.receipt.after, canonical_digest(&step.next));
    let mut invalid = original;
    invalid.ring = vec![0; RING_BYTES + 1].into();
    assert!(source.validate_checkpoint(&invalid).is_err());
    Ok(())
}

#[test]
#[ignore = "bounded lower-request ring-cache diagnostic; no timing assertion"]
fn lower_request_ring_cache_probe() -> io::Result<()> {
    use std::{hint::black_box, time::Instant};
    const ITERATIONS: usize = 32;
    let source = fixture()?;
    let mut cached = source.checkpoint();
    let mut imported = cached.clone();
    // A cold imported body uses the bounded worker cache; ordinary checkpoints
    // use their owned proof. None of these requests writes or replaces a ring.
    imported.ring = cached.ring.as_ref().to_vec().into();
    let run = |state: &mut Checkpoint| -> io::Result<()> {
        for _ in 0..ITERATIONS {
            for request in [
                WorkRequest::FillInput { bytes: 0 },
                WorkRequest::BeginTransfer,
                WorkRequest::DmaRead { frames: 800 },
            ] {
                *state = black_box(source.apply(black_box(state), request)?).next;
            }
        }
        Ok(())
    };
    let started = Instant::now();
    run(&mut imported)?;
    let fallback = started.elapsed();
    let started = Instant::now();
    run(&mut cached)?;
    let hit = started.elapsed();
    assert_eq!(cached.digest(), imported.digest());
    assert_eq!(cached.digest(), canonical_digest(&cached));
    eprintln!(
        "SAC_RING_CACHE_PROBE bytes={RING_BYTES} requests={} imported_request_us={} owned_request_us={}",
        ITERATIONS * 3,
        fallback.as_micros(),
        hit.as_micros()
    );
    Ok(())
}

fn canonical_fold(checkpoint: &Checkpoint, sha: &mut Sha256) {
    sha.update(b"sac-work-checkpoint-v1\0");
    checkpoint.identity.fold_digest(sha);
    fold_producer(&checkpoint.producer, sha);
    sha.update(&(checkpoint.cells.len() as u32).to_le_bytes());
    for cell in &checkpoint.cells {
        fold_cell(cell, sha);
    }
    for channel in &checkpoint.synthesis.channels {
        for vector in channel {
            for word in vector {
                sha.update(&word.to_le_bytes());
            }
        }
    }
    sha.update(&[
        checkpoint.arithmetic.signs,
        checkpoint.arithmetic.lanes,
        checkpoint.transfer_pending as u8,
        checkpoint.return_submitted as u8,
        checkpoint.first_on as u8,
    ]);
    sha.update(&pcm_hash(&checkpoint.partial));
    fold_origins(&checkpoint.partial_origins, sha);
    sha.update(&[checkpoint.pending_return.is_some() as u8]);
    if let Some(block) = &checkpoint.pending_return {
        sha.update(&pcm_hash(&block.pcm));
        fold_origins(&block.origins, sha);
    }
    sha.update(&hash(&checkpoint.ring));
    for value in [checkpoint.ring_write, checkpoint.ring_read] {
        sha.update(&value.to_le_bytes());
    }
    sha.update(&[
        checkpoint.half_ready[0] as u8,
        checkpoint.half_ready[1] as u8,
    ]);
    for value in [
        checkpoint.full_returns,
        checkpoint.source_frames_read,
        checkpoint.next_frame,
        checkpoint.next_receipt,
    ] {
        sha.update(&value.to_le_bytes());
    }
    sha.update(&(checkpoint.ring_origins.len() as u32).to_le_bytes());
    for write in &checkpoint.ring_origins {
        sha.update(&write.offset.to_le_bytes());
        fold_origins(&write.origins, sha);
    }
}

#[test]
fn different_source_pop_restores_producer_and_keeps_live_synthesis_ring_and_receipts()
-> io::Result<()> {
    let field = fixture()?;
    let mut bytes = field.input().to_vec();
    bytes[31] ^= 0x5a; // Unused header padding gives a separate prepared identity.
    let battle = PreparedSource::prepare(
        bytes.into(),
        &QualifiedTables {
            tables: field.tables.clone(),
            hashes: field.identity.table_hashes,
        },
    )?;
    assert_ne!(field.identity, battle.identity);
    let params = FrameParameters {
        gain: 127,
        pass1_entry_vf1: [[0; 4]; 2],
        pass3_entry_vf2: [[0; 4]; 2],
    };
    let mut field_state = field.checkpoint();
    for request in [
        WorkRequest::FillInput {
            bytes: field.identity.bytes,
        },
        WorkRequest::Prepare {
            parameters: params.clone(),
        },
    ] {
        field_state = field.apply(&field_state, request)?.next;
    }
    let saved = field_state.producer_checkpoint()?;
    assert_ne!(saved.producer.cursor.offset, field.identity.first_frame);
    let mut live = battle.checkpoint();
    for request in [
        WorkRequest::FillInput {
            bytes: battle.identity.bytes,
        },
        WorkRequest::Prepare { parameters: params },
        WorkRequest::BeginTransfer,
    ] {
        live = battle.apply(&live, request)?.next;
    }
    live.synthesis.channels[0][19][2] = 0.5f32.to_bits();
    live.synthesis.channels[1][73][1] = (-0.25f32).to_bits();
    live.arithmetic = PortableCheckpoint {
        signs: 0x80,
        lanes: 4,
    };
    live.ring = vec![0x5a; RING_BYTES].into();
    live.ring_digest = RingDigest::new(live.ring.clone());
    live.ring_origins.push(RingWrite {
        offset: 0,
        origins: vec![PcmOrigin {
            origin: None,
            start: 0,
            frames: BLOCK_FRAMES as u16,
        }],
    });
    live.partial = vec![[13, -19]];
    live.partial_origins = vec![PcmOrigin {
        origin: None,
        start: 0,
        frames: 1,
    }];
    live.pending_return = Some(ReturnBlock {
        pcm: vec![[37, -41]; BLOCK_FRAMES].into(),
        origins: vec![PcmOrigin {
            origin: None,
            start: 0,
            frames: BLOCK_FRAMES as u16,
        }],
    });
    live.return_submitted = true;
    live.first_on = true;
    live.half_ready = [true; 2];
    live.ring_read = 0x2400;
    live.ring_write = 0x4000;
    live.source_frames_read = 8000;
    live.full_returns = 36;
    live.validate()?;
    let before = live.clone();
    live.restore_producer(&saved)?;
    field.validate_checkpoint(&live)?;
    assert!(battle.validate_checkpoint(&live).is_err());
    assert_eq!(live.producer, saved.producer);
    assert_eq!(live.next_frame, saved.next_frame);
    assert_eq!(live.synthesis.channels, before.synthesis.channels);
    assert_eq!(live.arithmetic, before.arithmetic);
    assert!(Arc::ptr_eq(&live.ring, &before.ring));
    assert!(Arc::ptr_eq(&live.ring, &live.ring_digest.bytes));
    assert_eq!(live.ring_origins, before.ring_origins);
    assert_eq!(live.next_receipt, before.next_receipt);
    assert_eq!(live.source_frames_read, before.source_frames_read);
    assert_eq!(live.full_returns, before.full_returns);
    assert!(live.cells.is_empty() && live.partial.is_empty() && live.partial_origins.is_empty());
    assert!(live.pending_return.is_none());
    assert!(!live.transfer_pending && !live.return_submitted && !live.first_on);
    assert_eq!(live.half_ready, [false; 2]);
    assert_eq!((live.ring_write, live.ring_read), (0, 0x800));
    assert_eq!(live.digest(), canonical_digest(&live));
    assert_eq!(before.digest(), canonical_digest(&before));

    // An ordinary replacement shares those same live histories/ring, but
    // creates the requested producer at its initial compressed frame.
    live.restart_producer(&battle.identity)?;
    battle.validate_checkpoint(&live)?;
    assert_eq!(live.producer, battle.checkpoint().producer);
    assert_eq!(live.next_frame, 1);
    assert_eq!(live.synthesis.channels, before.synthesis.channels);
    assert_eq!(live.arithmetic, before.arithmetic);
    assert!(Arc::ptr_eq(&live.ring, &before.ring));
    assert_eq!(live.ring_origins, before.ring_origins);
    assert_eq!(live.digest(), canonical_digest(&live));
    Ok(())
}

#[test]
fn producer_rebind_refuses_incompatible_profiles_and_invalid_saved_state_atomically()
-> io::Result<()> {
    let source = fixture()?;
    let mut live = source.checkpoint();
    let saved = live.producer_checkpoint()?;
    let before = live.digest();
    for field in 0..3 {
        let mut incompatible = saved.clone();
        match field {
            0 => incompatible.identity.version += 1,
            1 => incompatible.identity.table_hashes[0][0] ^= 1,
            _ => incompatible.identity.profile_hash[0] ^= 1,
        }
        assert_eq!(
            live.restore_producer(&incompatible).unwrap_err().kind(),
            io::ErrorKind::Unsupported,
        );
        assert_eq!(live.digest(), before);
    }
    let mut invalid = saved;
    invalid.producer.cursor.offset = source.identity.bytes + 1;
    assert!(live.restore_producer(&invalid).is_err());
    assert_eq!(live.digest(), before);
    Ok(())
}
