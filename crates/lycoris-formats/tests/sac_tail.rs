use lycoris_formats::sac::EncodedStream;

fn stream_with_index(index: u16) -> Vec<u8> {
    let mut bytes = vec![0u8; 25 + 257];
    bytes[0..4].copy_from_slice(&25u32.to_le_bytes());
    bytes[14..16].copy_from_slice(&index.to_le_bytes());
    bytes[25 + 255] = 0xff;
    bytes[25 + 256] = 0x7f;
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
