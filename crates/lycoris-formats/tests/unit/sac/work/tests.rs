use super::*;

fn fixture() -> io::Result<PreparedSource> {
    fixture_with(|_| {})
}

fn fixture_with(header: impl FnOnce(&mut [u8])) -> io::Result<PreparedSource> {
    // A real bounded container shape with one all-zero entropy frame
    // (sequence 7, also the final one); synthetic tables, not disc audio.
    let mut bytes = vec![0; 32];
    bytes[0..4].copy_from_slice(&32u32.to_le_bytes());
    bytes[12..14].copy_from_slice(&7u16.to_le_bytes());
    bytes[14..16].copy_from_slice(&1023u16.to_le_bytes());
    let mut model = vec![0; 257];
    model[0] = 0xff;
    model[1] = 0x7f;
    bytes.extend_from_slice(&model);
    bytes.extend_from_slice(&[0xd9, 0x09, 4, 0, 7, 0, 0, 0, 0, 0, 0, 0]);
    header(&mut bytes);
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
    };
    PreparedSource::prepare(bytes.into(), &tables)
}

#[test]
fn every_lower_request_writes_the_returned_block_to_the_ring() -> io::Result<()> {
    let source = fixture()?;
    let mut state = source.checkpoint();
    let initial = state.clone();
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
        state = source.apply(&state, request)?.next;
    }
    assert!(!Arc::ptr_eq(&state.ring, &initial.ring));
    assert!(initial.ring.iter().all(|byte| *byte == 0));
    // One accepted block does not fill a half. Admit a valid DMA state to
    // verify the exact nonzero planar bytes written by the real return path.
    state.first_on = true;
    state.ring_read = 0;
    let read = source.apply(&state, WorkRequest::DmaRead { frames: 800 })?;
    assert_eq!(
        read.output.first().and_then(|span| span.pcm.get(17)),
        Some(&[123, -456])
    );
    let producer = read.next.producer_checkpoint()?;
    let mut restored = read.next.clone();
    restored.restore_producer(&producer)?;
    assert!(Arc::ptr_eq(&restored.ring, &read.next.ring));
    Ok(())
}

#[test]
fn the_producer_loops_to_the_recorded_or_scanned_loop_frame() -> io::Result<()> {
    // Loop sequence 7 is the fixture's only frame.
    let looped = |bytes: &mut [u8]| bytes[8..10].copy_from_slice(&7u16.to_le_bytes());
    let parameters = FrameParameters {
        gain: 1,
        pass1_entry_vf1: [[0; 4]; 2],
        pass3_entry_vf2: [[0; 4]; 2],
    };
    let prepare = |source: &PreparedSource, state: &Checkpoint| {
        source.apply(
            state,
            WorkRequest::Prepare {
                parameters: parameters.clone(),
            },
        )
    };
    let source = fixture_with(looped)?;
    let first = StreamCursor {
        offset: source.identity.first_frame,
        finished: false,
    };
    let mut state = source.checkpoint();
    state = source
        .apply(
            &state,
            WorkRequest::FillInput {
                bytes: source.identity.bytes,
            },
        )?
        .next;
    // Playback passes the loop frame, records it, and reaches the end.
    state = prepare(&source, &state)?.next;
    assert!(state.producer.cursor.finished && !state.producer.eof);
    let ended = state.clone();
    state = prepare(&source, &state)?.next;
    assert_eq!(state.producer.cursor, first);
    assert_eq!(
        (state.producer.loop_cycle, state.producer.loop_next),
        (1, true)
    );
    // A fresh source restored at the end has seen no loop frame and scans.
    let fresh = fixture_with(looped)?;
    let scanned = prepare(&fresh, &ended)?.next;
    assert_eq!(scanned.producer, state.producer);
    // Without a loop sequence the end is final.
    let once = fixture()?;
    let mut state = once.checkpoint();
    for request in [
        WorkRequest::FillInput {
            bytes: once.identity.bytes,
        },
        WorkRequest::Prepare {
            parameters: parameters.clone(),
        },
    ] {
        state = once.apply(&state, request)?.next;
    }
    assert!(state.producer.cursor.finished && state.producer.eof);
    Ok(())
}

#[test]
fn different_source_pop_restores_producer_and_keeps_live_synthesis_ring_and_receipts()
-> io::Result<()> {
    let field = fixture()?;
    // A different final-frame length gives a separate source identity.
    let battle = fixture_with(|bytes| bytes[14..16].copy_from_slice(&1022u16.to_le_bytes()))?;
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
    assert_eq!(live.ring_origins, before.ring_origins);
    assert_eq!(live.next_receipt, before.next_receipt);
    assert_eq!(live.source_frames_read, before.source_frames_read);
    assert_eq!(live.full_returns, before.full_returns);
    assert!(live.cells.is_empty() && live.partial.is_empty() && live.partial_origins.is_empty());
    assert!(live.pending_return.is_none());
    assert!(!live.transfer_pending && !live.return_submitted && !live.first_on);
    assert_eq!(live.half_ready, [false; 2]);
    assert_eq!((live.ring_write, live.ring_read), (0, 0x800));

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
    Ok(())
}

#[test]
fn fresh_dma_starts_at_frame_512_of_the_new_half_and_crosses_into_new_source() -> io::Result<()> {
    // First-on starts the DMA 0x800 bytes into the half the twelfth return
    // has just filled. What follows is that half's own blocks and then the
    // next half; no older ring tail plays first.
    let source = fixture_with(|bytes| bytes[8..10].copy_from_slice(&7u16.to_le_bytes()))?;
    let parameters = FrameParameters {
        gain: 1,
        pass1_entry_vf1: [[0; 4]; 2],
        pass3_entry_vf2: [[0; 4]; 2],
    };
    let mut state = source.checkpoint();
    for block in 0..24u16 {
        while state.pending_return.is_none() {
            while state.cells.is_empty() {
                for request in [
                    WorkRequest::FillInput {
                        bytes: source.identity.bytes,
                    },
                    WorkRequest::Prepare {
                        parameters: parameters.clone(),
                    },
                ] {
                    state = source.apply(&state, request)?.next;
                }
            }
            for request in [
                WorkRequest::BeginTransfer,
                WorkRequest::CompleteTransfer,
                WorkRequest::Reconstruct,
            ] {
                state = source.apply(&state, request)?.next;
            }
        }
        let returned = state
            .pending_return
            .as_mut()
            .ok_or_else(|| io::Error::other("fixture reconstruction produced no block"))?;
        for (frame, pair) in Arc::make_mut(&mut returned.pcm).iter_mut().enumerate() {
            *pair = [block as i16, frame as i16];
        }
        for request in [WorkRequest::SubmitReturn, WorkRequest::AcceptReturn] {
            state = source.apply(&state, request)?.next;
        }
        if block == 10 {
            assert!(!state.first_on);
            let read = source.apply(&state, WorkRequest::DmaRead { frames: 800 })?;
            assert!(read.output.is_empty());
        }
        if block == 11 {
            assert!(state.first_on);
            assert_eq!(state.ring_write as usize, HALF_BYTES);
        }
    }
    let mut spans = Vec::new();
    let mut pcm: Vec<[i16; 2]> = Vec::new();
    while pcm.len() <= 11776 {
        let read = source.apply(&state, WorkRequest::DmaRead { frames: 800 })?;
        state = read.next;
        for span in read.output {
            pcm.extend_from_slice(&span.pcm);
            spans.push(span);
        }
    }
    let first = &spans[0];
    assert_eq!((first.ring_before, first.source_frame_start), (0x800, 0));
    assert_eq!(pcm[0], [0, 512]);
    assert_eq!(pcm[11775], [11, 1023]);
    assert_eq!(pcm[11776], [12, 0]);
    Ok(())
}
