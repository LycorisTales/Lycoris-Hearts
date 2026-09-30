use super::*;

#[test]
fn pass1_group_order_and_signed_vif_reference_boundary() -> io::Result<()> {
    let mut left = vec![0; 28];
    left[0] = 5;
    left[1] = 3;
    left[27] = 7;
    left.extend(-32..32);
    let expanded = ExpandedChannels {
        channels: [left, vec![0; 28]],
        entropy_bytes_consumed: 0,
    };
    let pass = expanded.pass1_channel(0)?;
    assert_eq!(pass.initial_table_index, 5);
    assert_eq!(pass.groups[0].coefficients, &expanded.channels[0][28..60]);
    assert!(pass.groups[1].coefficients.is_empty());
    assert_eq!(pass.groups[26].coefficients, &expanded.channels[0][60..92]);
    assert!(expanded.pass1_channel(2).is_err());

    let mut stream = vec![0_u8; 0x74 * 16];
    stream[..4].copy_from_slice(&0x6de8_0100_u32.to_le_bytes());
    stream[4..6].copy_from_slice(&(-64_i16).to_le_bytes());
    for (i, value) in expanded.channels[0].iter().enumerate() {
        stream[12 + i * 2..14 + i * 2].copy_from_slice(&value.to_le_bytes());
    }
    assert!(crate::vif::unpack(&stream, 0).is_err());
    stream.extend_from_slice(&0x0100_0404_u32.to_le_bytes());
    let packet = crate::vif::unpack(&stream, 0)?.ok_or_else(|| invalid("missing UNPACK"))?;
    assert_eq!((packet.count, packet.components, packet.bits), (232, 4, 16));
    assert!(!packet.unsigned);
    assert_eq!(packet.immediate, 0x100);
    assert_eq!(packet.integer(0, 0)?, -64);
    assert_eq!(packet.integer(1, 0)?, 5);
    assert_eq!(packet.integer(8, 0)?, -32);
    assert_eq!(packet.integer(231, 2)?, 0x404);
    assert_eq!(packet.integer(231, 3)?, 0x100);
    let mut invalid_expansion = expanded;
    invalid_expansion.channels[0].pop();
    assert!(invalid_expansion.pass1_channel(0).is_err());
    Ok(())
}

#[test]
fn stream_chunk_marker_final_frame_and_failed_retry() -> io::Result<()> {
    fn frame(sequence: u16) -> Vec<u8> {
        let mut bytes = vec![0; 12];
        bytes[2] = 4;
        bytes[4..6].copy_from_slice(&sequence.to_le_bytes());
        let crc = frame_crc(&bytes[4..]);
        bytes[..2].copy_from_slice(&crc.to_le_bytes());
        bytes
    }
    let mut bytes = vec![0; INPUT_CHUNK_BYTES + 12];
    bytes[0] = 32;
    bytes[12] = 2;
    bytes[32] = 0xff;
    bytes[33] = 0x7f;
    let first = 32 + 257;
    bytes[first..first + 12].copy_from_slice(&frame(1));
    bytes[first + 12..first + 16].fill(0xff);
    bytes[INPUT_CHUNK_BYTES..].copy_from_slice(&frame(2));
    let mut stream = EncodedStream::parse(&bytes)?;
    assert_eq!(stream.next_frame()?.map(|f| f.sequence), Some(1));
    assert_eq!(stream.next_frame()?.map(|f| f.sequence), Some(2));
    assert!(stream.next_frame()?.is_none());
    assert!(stream.next_frame()?.is_none());
    let mut truncated = EncodedStream::parse(&bytes[..INPUT_CHUNK_BYTES + 11])?;
    assert!(truncated.next_frame()?.is_some());
    let saved = truncated.position;
    assert!(truncated.next_frame().is_err());
    assert_eq!(truncated.position, saved);
    assert!(truncated.next_frame().is_err());
    // A valid standalone frame still cannot cross an IOP chunk boundary.
    let mut crossing = EncodedStream::parse(&bytes)?;
    crossing.position = INPUT_CHUNK_BYTES - 4;
    assert!(crossing.next_frame().is_err());
    Ok(())
}

#[test]
fn recovery_navigates_damage_padding_and_retry() -> io::Result<()> {
    use recovery::{DamagedInput, Outcome, Recovery};
    let make_frame = |sequence: u16, dependent: bool| {
        let mut bytes = [0; 12];
        let flags = 4_u16 | if dependent { 0x8000 } else { 0 };
        bytes[2..4].copy_from_slice(&flags.to_le_bytes());
        bytes[4..6].copy_from_slice(&sequence.to_le_bytes());
        let crc = frame_crc(&bytes[4..]);
        bytes[..2].copy_from_slice(&crc.to_le_bytes());
        bytes
    };
    let mut bytes = vec![0; INPUT_CHUNK_BYTES + 24];
    bytes[0] = 32;
    bytes[12] = 2;
    bytes[32] = 0xff;
    bytes[33] = 0x7f;
    let first = 32 + 257;
    bytes[first..first + 12].copy_from_slice(&make_frame(0, false));
    bytes[first] ^= 1;
    bytes[first + 12..first + 16].fill(0xff);
    bytes[INPUT_CHUNK_BYTES..INPUT_CHUNK_BYTES + 12].copy_from_slice(&make_frame(1, true));
    bytes[INPUT_CHUNK_BYTES + 12..].copy_from_slice(&make_frame(2, false));
    let mut stream = EncodedStream::parse(&bytes)?;
    let mut recovery = Recovery::default();
    let reject =
        |_: &ProbabilityModel, _: Frame<'_>| -> io::Result<u16> { panic!("unexpected decode") };
    assert_eq!(
        stream.process_next(&mut recovery, DamagedInput::Retain, reject)?,
        Some(Outcome::Damaged {
            sequence: 0,
            consumed: 0
        })
    );
    assert_eq!(stream.position, first);
    assert_eq!(
        stream.process_next(&mut recovery, DamagedInput::Advance, reject)?,
        Some(Outcome::Damaged {
            sequence: 0,
            consumed: 12
        })
    );
    assert_eq!(
        stream.process_next(&mut recovery, DamagedInput::Advance, reject)?,
        Some(Outcome::Skipped {
            sequence: 1,
            consumed: 12
        })
    );
    let saved = stream.position;
    assert!(
        stream
            .process_next(&mut recovery, DamagedInput::Advance, |_, _| Err::<(), _>(
                invalid("injected failure")
            ))
            .is_err()
    );
    assert_eq!(stream.position, saved);
    assert!(recovery.awaiting_independent());
    assert_eq!(
        stream.process_next(&mut recovery, DamagedInput::Advance, |_, f| Ok(f.sequence))?,
        Some(Outcome::Decoded {
            value: 2,
            consumed: 12
        })
    );
    assert!(
        stream
            .process_next(&mut recovery, DamagedInput::Advance, reject)?
            .is_none()
    );
    Ok(())
}

#[test]
fn recovery_final_frame_requires_verified_checksum() -> io::Result<()> {
    use recovery::{DamagedInput, Outcome, Recovery};
    for damage_final in [false, true] {
        let mut bytes = vec![0; 32 + 257];
        bytes[0] = 32;
        bytes[12] = 2;
        bytes[32] = 0xff;
        bytes[33] = 0x7f;
        for sequence in [1_u16, 2] {
            let mut frame = [0; 12];
            frame[2..4].copy_from_slice(&0x8004_u16.to_le_bytes());
            frame[4..6].copy_from_slice(&sequence.to_le_bytes());
            let crc = frame_crc(&frame[4..]);
            frame[..2].copy_from_slice(&crc.to_le_bytes());
            if sequence == 1 || damage_final {
                frame[0] ^= 1;
            }
            bytes.extend_from_slice(&frame);
        }
        let mut stream = EncodedStream::parse(&bytes)?;
        let mut recovery = Recovery::default();
        let reject = |_: &ProbabilityModel, _: Frame<'_>| -> io::Result<()> {
            panic!("recovery reached decoder")
        };
        assert!(matches!(
            stream.process_next(&mut recovery, DamagedInput::Advance, reject)?,
            Some(Outcome::Damaged { sequence: 1, .. })
        ));
        let final_outcome = stream.process_next(&mut recovery, DamagedInput::Advance, reject)?;
        if damage_final {
            assert!(matches!(
                final_outcome,
                Some(Outcome::Damaged { sequence: 2, .. })
            ));
            assert_eq!(
                stream.process_next(&mut recovery, DamagedInput::Advance, reject)?,
                Some(Outcome::NeedMore { required: 8 })
            );
            assert!(!stream.finished);
        } else {
            assert!(matches!(
                final_outcome,
                Some(Outcome::Skipped { sequence: 2, .. })
            ));
            assert!(
                stream
                    .process_next(&mut recovery, DamagedInput::Advance, reject)?
                    .is_none()
            );
        }
    }
    Ok(())
}

fn single_symbol(symbol: u8) -> io::Result<ProbabilityModel> {
    let mut bytes = vec![0; 257];
    bytes[usize::from(symbol)] = 0xff;
    bytes[usize::from(symbol) + 1] = 0x7f;
    Ok(ProbabilityModel::parse(&bytes)?.0)
}

#[test]
fn entropy_history_prediction_reset_and_error_atomicity() -> io::Result<()> {
    let model = single_symbol(0)?;
    let input = [0; 1024];
    let frame = Frame {
        dependent: true,
        sequence: 1,
        unknown: [0; 2],
        entropy: &input,
    };
    let mut history = EntropyHistory::default();
    history.values[0][0] = 32767;
    history.values[0][2] = 1;
    let expanded = history.decode(&model, frame)?;
    assert_eq!(expanded.channels[0].len(), 60);
    assert_eq!(expanded.channels[1].len(), 28);
    assert_eq!(expanded.channels[0][0], 32767);
    assert_eq!(expanded.channels[0][2], 1);
    let saved = history.clone();
    assert!(
        history
            .decode(
                &single_symbol(255)?,
                Frame {
                    entropy: &[0; 4],
                    ..frame
                }
            )
            .is_err()
    );
    assert_eq!(history, saved);
    let expanded = history.decode(
        &model,
        Frame {
            dependent: false,
            ..frame
        },
    )?;
    assert_eq!(expanded.channels, [vec![0; 28], vec![0; 28]]);
    assert_eq!(history, EntropyHistory::default());
    Ok(())
}

#[test]
fn thirteen_bit_escape_sign_and_truncated_renormalization() -> io::Result<()> {
    // Initial interval after symbol 255 is 0x3ffff * 0x3fff.
    // Its 13-bit unit is 0x7ffde: code 3*unit represents odd value 3 -> -2.
    let mut input = [0; 32];
    input[..4].copy_from_slice(&0x0017_ff9a_u32.to_be_bytes());
    let model = single_symbol(255)?;
    assert_eq!(RangeDecoder::new(&input)?.value(&model)?, -2);
    assert!(RangeDecoder::new(&input[..4])?.value(&model).is_err());
    Ok(())
}

#[test]
fn crc_known_vector() {
    assert_eq!(frame_crc(b"123456789"), 0xd64e);
}

#[test]
fn loop_rewind_commits_only_verified_target_after_eof() -> io::Result<()> {
    let mut bytes = vec![0u8; 25];
    bytes[0..4].copy_from_slice(&25u32.to_le_bytes());
    bytes[8..10].copy_from_slice(&2u16.to_le_bytes());
    bytes[10..12].copy_from_slice(&7u16.to_le_bytes());
    bytes[12..14].copy_from_slice(&3u16.to_le_bytes());
    bytes.extend_from_slice(&[0xff, 0x7f]);
    bytes.extend_from_slice(&[0; 255]);
    for sequence in 1..=3u16 {
        let mut frame = [0u8; 12];
        frame[2..4].copy_from_slice(&4u16.to_le_bytes());
        frame[4..6].copy_from_slice(&sequence.to_le_bytes());
        let crc = frame_crc(&frame[4..]);
        frame[..2].copy_from_slice(&crc.to_le_bytes());
        bytes.extend_from_slice(&frame);
    }
    let mut stream = EncodedStream::parse(&bytes)?;
    assert!(stream.rewind_to_loop().is_err());
    for sequence in 1..=3 {
        assert_eq!(
            stream.next_frame()?.map(|frame| frame.sequence),
            Some(sequence)
        );
    }
    assert!(stream.next_frame()?.is_none());
    assert_eq!(
        stream.rewind_to_loop()?,
        Some(LoopEntry {
            sequence: 2,
            sample_offset: 7
        })
    );
    assert_eq!(stream.next_frame()?.map(|frame| frame.sequence), Some(2));
    assert_eq!(stream.next_frame()?.map(|frame| frame.sequence), Some(3));
    assert!(stream.next_frame()?.is_none());
    bytes[8..10].copy_from_slice(&4u16.to_le_bytes());
    let mut missing = EncodedStream::parse(&bytes)?;
    while missing.next_frame()?.is_some() {}
    assert!(missing.rewind_to_loop().is_err());
    assert!(missing.next_frame()?.is_none());
    Ok(())
}

#[test]
fn sparse_model_boundaries_and_truncation() -> io::Result<()> {
    // Symbol 0 is absent; symbol 1 has 128 counts, symbol 255 has 16,255.
    let mut bytes = vec![0; 258];
    bytes[1] = 0x80;
    bytes[2] = 1;
    bytes[256] = 0xff;
    bytes[257] = 126;
    let (model, consumed) = ProbabilityModel::parse(&bytes)?;
    assert_eq!(consumed, 258);
    assert_eq!(model.symbol(0)?, 1);
    assert_eq!(model.symbol(127)?, 1);
    assert_eq!(model.symbol(128)?, 255);
    assert_eq!(model.symbol(16382)?, 255);
    assert!(model.symbol(16383).is_err());
    assert_eq!(model.frequency(255), 16255);
    assert_eq!(model.cumulative(255), 128);
    for end in 0..bytes.len() {
        assert!(ProbabilityModel::parse(&bytes[..end]).is_err());
    }
    assert!(ProbabilityModel::parse(&[0; 256]).is_err());
    bytes[257] = 255;
    assert!(ProbabilityModel::parse(&bytes).is_err());
    Ok(())
}

#[test]
fn frame_crc_payload_bounds_and_uncovered_flags() -> io::Result<()> {
    let mut bytes = vec![0x4e, 0xd6, 5, 0x80];
    bytes.extend_from_slice(b"123456789");
    let (frame, consumed) = Frame::parse(&bytes)?;
    assert_eq!(consumed, 13);
    assert!(frame.dependent);
    assert_eq!(frame.sequence, 0x3231);
    assert_eq!(frame.unknown, *b"34");
    assert_eq!(frame.entropy, b"56789");
    for end in 0..bytes.len() {
        assert!(Frame::parse(&bytes[..end]).is_err());
    }
    bytes[3] = 0;
    assert!(!Frame::parse(&bytes)?.0.dependent);
    bytes[12] ^= 1;
    assert!(Frame::parse(&bytes).is_err());
    Ok(())
}
