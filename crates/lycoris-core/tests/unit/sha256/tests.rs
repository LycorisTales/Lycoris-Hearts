use super::Sha256;

#[test]
fn fips_vectors() {
    assert_eq!(
        Sha256::digest_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        Sha256::digest_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        Sha256::digest_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
}

#[test]
fn streaming_matches_one_shot_across_block_boundaries() {
    let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 % 251) as u8).collect();
    let expected = Sha256::digest_hex(&data);
    for split in [0usize, 1, 55, 56, 63, 64, 65, 127, 128, 500, 999, 1000] {
        let mut hasher = Sha256::new();
        hasher.update(&data[..split]);
        hasher.update(&data[split..]);
        assert_eq!(hasher.finish_hex(), expected, "split {split}");
    }
    let mut one_at_a_time = Sha256::new();
    for byte in &data {
        one_at_a_time.update(std::slice::from_ref(byte));
    }
    assert_eq!(one_at_a_time.finish_hex(), expected);
}

#[test]
fn million_a() {
    let mut hasher = Sha256::new();
    let chunk = [b'a'; 1000];
    for _ in 0..1000 {
        hasher.update(&chunk);
    }
    assert_eq!(
        hasher.finish_hex(),
        "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
    );
}

#[test]
fn folded_word_stream_preserves_prefix_tail_and_every_word() {
    // Non-aligned prefixes catch treating local 64-byte batches as aligned
    // compressor blocks. The largest case spans both full reverb memories.
    for prefix_len in [0usize, 1, 7, 60, 63, 64, 65] {
        for word_count in [0usize, 1, 15, 16, 17, 1023, 49_184 * 2] {
            let prefix: Vec<u8> = (0..prefix_len).map(|i| (i * 71) as u8).collect();
            let words: Vec<u32> = (0..word_count)
                .map(|i| (i as u32).wrapping_mul(0x9e37_79b9).rotate_left(13) ^ 0xfedc_ba98)
                .collect();
            let suffix = b"retained source state after the native cut\0";
            let mut canonical = prefix.clone();
            for word in &words {
                canonical.extend_from_slice(&word.to_le_bytes());
            }
            canonical.extend_from_slice(suffix);

            let mut actual = Sha256::new();
            actual.update(&prefix);
            let mut visited = 0;
            actual.update_words_le(|emit| {
                for &word in &words {
                    visited += 1;
                    emit(word);
                }
            });
            actual.update(suffix);
            assert_eq!(visited, word_count);
            assert_eq!(
                actual.finish_hex(),
                Sha256::digest_hex(&canonical),
                "prefix={prefix_len} words={word_count}"
            );
        }
    }
}
