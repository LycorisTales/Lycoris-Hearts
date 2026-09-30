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
