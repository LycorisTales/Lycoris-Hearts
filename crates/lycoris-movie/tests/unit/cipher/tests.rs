use super::*;

const SYNTHETIC_KEY: MovieCipherKey = MovieCipherKey::from_post_vu0_bytes([
    0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
]);
// Start at phase seven, cross the counter increment at 0x7c0 and its wrap at 0x800.
const SYNTHETIC_OFFSET: u64 = 0x7b8;
// Generated independently by adding 57 + counter to each plaintext qword one byte
// at a time with carry, then XORing the corresponding key and mask bytes.
const SYNTHETIC_CIPHERTEXT: &str = concat!(
    "8bab5df6cd20d7887f2555ac07c34934856f93ef0d20c8888aa37625b027b143",
    "b8588012981800654a526401cd3254a399b8e989012730b3ee5d453e679f1a61",
    "de00f75c678a7d225a2555ac07c34934af6f93ef0d20c88832922253289d6dbd",
    "2e952b9bff5d23642a526401cc325423f7b8e989fed8cfccfa78703b72fa6f24",
);

fn synthetic_plaintext() -> Vec<u8> {
    [
        0_u64,
        u64::MAX,
        1,
        0x0123_4567_89ab_cdef,
        0xfedc_ba98_7654_3210,
        0x8000_0000_0000_0000,
        0x7fff_ffff_ffff_ffff,
        0x5555_5555_5555_5555,
        0xaaaa_aaaa_aaaa_aaaa,
        57,
        58,
        u64::MAX - 57,
        u64::MAX - 58,
        0x0000_0000_ffff_ffff,
        0xffff_ffff_0000_0000,
        0x1020_3040_5060_7080,
    ]
    .into_iter()
    .flat_map(u64::to_le_bytes)
    .collect()
}

fn hex(value: &str) -> Vec<u8> {
    fn nibble(value: u8) -> u8 {
        match value {
            b'0'..=b'9' => value - b'0',
            b'a'..=b'f' => value - b'a' + 10,
            b'A'..=b'F' => value - b'A' + 10,
            _ => panic!("non-hex test vector"),
        }
    }
    assert!(value.len().is_multiple_of(2));
    let (pairs, remainder) = value.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty());
    pairs
        .iter()
        .map(|pair| (nibble(pair[0]) << 4) | nibble(pair[1]))
        .collect()
}

#[test]
fn synthetic_known_answer_crosses_phase_and_counter_boundaries() -> Result<(), CipherError> {
    let mut bytes = hex(SYNTHETIC_CIPHERTEXT);
    MovieCipher::new(SYNTHETIC_KEY).decrypt_aligned_in_place(SYNTHETIC_OFFSET, &mut bytes)?;
    assert_eq!(bytes, synthetic_plaintext());
    Ok(())
}

#[test]
fn arbitrary_input_splits_preserve_absolute_cipher_phase() -> Result<(), CipherError> {
    let encrypted = hex(SYNTHETIC_CIPHERTEXT);
    let expected = synthetic_plaintext();

    for split in 0..=encrypted.len() {
        let mut stream = MovieDecryptor::new(SYNTHETIC_KEY, SYNTHETIC_OFFSET)?;
        let mut output = Vec::new();
        stream.push(&encrypted[..split], &mut output)?;
        stream.push(&encrypted[split..], &mut output)?;
        stream.finish()?;
        assert_eq!(output, expected, "split {split}");
    }

    let mut stream = MovieDecryptor::new(SYNTHETIC_KEY, SYNTHETIC_OFFSET)?;
    let mut output = Vec::new();
    for byte in &encrypted {
        stream.push(std::slice::from_ref(byte), &mut output)?;
    }
    stream.finish()?;
    assert_eq!(output, expected, "one-byte storage deliveries");
    Ok(())
}

#[test]
fn aligned_random_access_is_explicit() -> Result<(), CipherError> {
    let cipher = MovieCipher::new(SYNTHETIC_KEY);
    let encrypted = hex(SYNTHETIC_CIPHERTEXT);
    let expected = synthetic_plaintext();
    for (index, chunk) in encrypted.chunks_exact(8).enumerate() {
        let relative_offset = index * 8;
        let offset = SYNTHETIC_OFFSET + u64::try_from(relative_offset).unwrap();
        let mut bytes = chunk.to_vec();
        cipher.decrypt_aligned_in_place(offset, &mut bytes)?;
        assert_eq!(
            bytes,
            expected[relative_offset..relative_offset + 8],
            "random access at {offset:#x}"
        );
    }
    assert_eq!(
        cipher.decrypt_aligned_in_place(1, &mut [0; 8]),
        Err(CipherError::UnalignedOffset { offset: 1 })
    );
    assert_eq!(
        cipher.decrypt_aligned_in_place(0, &mut [0; 7]),
        Err(CipherError::UnalignedLength { length: 7 })
    );
    Ok(())
}

/// `plain` encrypted from absolute offset 0 with `key`, the inverse of
/// [`MovieCipher::decrypt_aligned_in_place`].
fn encrypt_from_start(key: MovieCipherKey, plain: &[u8]) -> Vec<u8> {
    let masks = MovieCipher::new(key).masks;
    let (qwords, remainder) = plain.as_chunks::<8>();
    assert!(remainder.is_empty());
    qwords
        .iter()
        .enumerate()
        .flat_map(|(index, qword)| {
            let index = index as u64;
            let counter = (index / 8) & GROUP_COUNTER_MASK;
            let encrypted = u64::from_le_bytes(*qword)
                .wrapping_add(57)
                .wrapping_add(counter)
                ^ masks[(index & 7) as usize];
            encrypted.to_le_bytes()
        })
        .collect()
}

#[test]
fn a_plain_program_stream_passes_through_and_an_encrypted_one_decrypts() -> Result<(), CipherError>
{
    // A pack header, a padding packet, and a length that is not a whole qword.
    let plain: Vec<u8> = vec![
        0x00, 0x00, 0x01, 0xBA, 0x44, 0x00, 0x04, 0x00, 0x04, 0x01, 0x01, 0x27, 0x03, 0xF8, 0x00,
        0x00, 0x01, 0xBE, 0x00, 0x03, 0xFF, 0xFF, 0xFF,
    ];
    assert!(is_plain_program_stream(&plain));
    for split in 0..=plain.len() {
        let mut stream = MovieStream::from_head(SYNTHETIC_KEY, &plain);
        assert!(stream.is_plain());
        let mut output = Vec::new();
        stream.push(&plain[..split], &mut output)?;
        stream.push(&plain[split..], &mut output)?;
        stream.finish()?;
        assert_eq!(output, plain, "plain split {split}");
    }

    let mut aligned = plain.clone();
    aligned.resize(64 * 8 + 8, 0xFF);
    for key in [SYNTHETIC_KEY, MOVIE_CIPHER_KEY] {
        let encrypted = encrypt_from_start(key, &aligned);
        assert!(!is_plain_program_stream(&encrypted));
        let mut stream = MovieStream::from_head(key, &encrypted);
        assert!(!stream.is_plain());
        let mut output = Vec::new();
        let (first, rest) = encrypted.split_at(13);
        stream.push(first, &mut output)?;
        stream.push(rest, &mut output)?;
        stream.finish()?;
        assert_eq!(output, aligned);
    }

    // An encrypted file still has to end on a whole qword.
    let encrypted = encrypt_from_start(SYNTHETIC_KEY, &aligned);
    let mut stream = MovieStream::from_head(SYNTHETIC_KEY, &encrypted);
    stream.push(&encrypted[..encrypted.len() - 3], &mut Vec::new())?;
    assert_eq!(
        stream.finish(),
        Err(CipherError::TrailingBytes { count: 5 })
    );
    assert!(!is_plain_program_stream(&[0x00, 0x00, 0x01]));
    assert!(!is_plain_program_stream(&[]));
    Ok(())
}
