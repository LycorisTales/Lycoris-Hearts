use lycoris_formats::sac::EncodedStream;

fn stream_with_index(index: u16) -> Vec<u8> {
    let mut bytes = vec![0u8; 25 + 257];
    bytes[0..4].copy_from_slice(&25u32.to_le_bytes());
    bytes[14..16].copy_from_slice(&index.to_le_bytes());
    bytes[25 + 255] = 0xff;
    bytes[25 + 256] = 0x7f;
    bytes
}

fn stream_with_loop(sequence: u16, offset: u16) -> Vec<u8> {
    let mut bytes = stream_with_index(0);
    bytes[8..10].copy_from_slice(&sequence.to_le_bytes());
    bytes[10..12].copy_from_slice(&offset.to_le_bytes());
    bytes
}

#[test]
fn final_frame_sample_count_is_inclusive() {
    for (index, count) in [(0, 1), (767, 768), (1023, 1024)] {
        let bytes = stream_with_index(index);
        let stream = EncodedStream::parse(&bytes).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            stream
                .final_frame_samples()
                .unwrap_or_else(|e| panic!("{e}")),
            count
        );
    }
}

#[test]
fn final_frame_sample_index_out_of_range_is_rejected() {
    let bytes = stream_with_index(1024);
    let stream = EncodedStream::parse(&bytes).unwrap_or_else(|e| panic!("{e}"));
    assert!(stream.final_frame_samples().is_err());
}

#[test]
fn loop_and_joint_metadata_are_explicit() {
    let mut disabled = stream_with_loop(0, 1024);
    let parsed = EncodedStream::parse(&disabled).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(parsed.loop_entry().unwrap_or_else(|e| panic!("{e}")), None);
    for offset in [0, 1023] {
        let bytes = stream_with_loop(7, offset);
        let stream = EncodedStream::parse(&bytes).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            stream
                .loop_entry()
                .unwrap_or_else(|e| panic!("{e}"))
                .unwrap_or_else(|| panic!("missing loop"))
                .sample_offset,
            offset as usize
        );
        assert_eq!(stream.final_sequence(), 0);
    }
    let bytes = stream_with_loop(7, 1024);
    assert!(
        EncodedStream::parse(&bytes)
            .unwrap_or_else(|e| panic!("{e}"))
            .loop_entry()
            .is_err()
    );
    for value in [0, 1, 255] {
        disabled[24] = value;
        assert_eq!(
            EncodedStream::parse(&disabled)
                .unwrap_or_else(|e| panic!("{e}"))
                .joint_stereo(),
            value != 0
        );
    }
}
