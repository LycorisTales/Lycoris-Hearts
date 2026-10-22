use super::*;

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
