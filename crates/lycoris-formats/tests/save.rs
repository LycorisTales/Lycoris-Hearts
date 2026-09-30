use lycoris_core::GameBuild;
use lycoris_formats::save::{
    DecodedTitleSave, SaveEncoding, SaveLayout, TitleSave, encode_native, encode_native_for_build,
    seal_checksums,
};

// Independent extents and bit-at-a-time recurrence avoid relying on the
// codec's layout selection and table-driven checksum for expected values.
const LAYOUTS: [(GameBuild, usize, usize); 2] = [
    (GameBuild::Usa, 0x2b300, 0x2b274),
    (GameBuild::Japan, 0x29ff0, 0x29f64),
];

fn reference_crc(bytes: impl IntoIterator<Item = u8>) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04c1_1db7
            } else {
                crc << 1
            };
        }
    }
    !crc
}

fn seal_body(bytes: &mut [u8], crc_offset: usize) {
    let crc = reference_crc(
        bytes[..crc_offset]
            .iter()
            .chain(&bytes[crc_offset + 4..crc_offset + 36])
            .copied(),
    );
    bytes[crc_offset..crc_offset + 4].copy_from_slice(&crc.to_le_bytes());
}

fn seal(bytes: &mut [u8], crc_offset: usize) {
    let header = reference_crc(bytes[..0x74].iter().copied());
    bytes[0x74..0x78].copy_from_slice(&header.to_le_bytes());
    seal_body(bytes, crc_offset);
}

fn write_signature(bytes: &mut [u8]) {
    bytes[0x40..0x44].copy_from_slice(&0x5253_7364u32.to_le_bytes());
    bytes[0x44..0x48].copy_from_slice(&5u32.to_le_bytes());
}

fn reference_jamming(bytes: &mut [u8], personal_end: usize) {
    // Indexed keys exercise wraparound and range reset points independently.
    for (start, end) in [(0, 0x70), (0x80, 0x8f0), (0x8f4, personal_end)] {
        let seed = u32::from_le_bytes(bytes[end..end + 4].try_into().unwrap());
        for offset in (start..end).step_by(4) {
            let key = seed
                .wrapping_add(((offset - start) as u32 / 4).wrapping_mul(0x04c1_1db7))
                .to_le_bytes();
            for i in 0..4 {
                bytes[offset + i] ^= key[i];
            }
        }
    }
}

#[test]
fn decoded_title_checks_integrity_header_and_exact_extent() -> std::io::Result<()> {
    for (build, size, crc_offset) in LAYOUTS {
        let mut bytes = vec![0; size];
        write_signature(&mut bytes);
        seal_body(&mut bytes, crc_offset);
        if build == GameBuild::Usa {
            assert_eq!(
                &bytes[crc_offset..crc_offset + 4],
                &0x099d_e7e2u32.to_le_bytes()
            );
        }
        let decoded = DecodedTitleSave::parse(&bytes)?;
        assert_eq!(decoded.bytes(), bytes);
        assert_eq!(decoded.build(), build);
        assert_eq!(decoded.layout(), SaveLayout::for_build(build).unwrap());
        for offset in [
            0,
            0x74,
            0x8f4,
            crc_offset - 1,
            crc_offset,
            crc_offset + 4,
            crc_offset + 35,
        ] {
            bytes[offset] ^= 1;
            assert!(
                DecodedTitleSave::parse(&bytes).is_err(),
                "{build:?} offset {offset:x}"
            );
            bytes[offset] ^= 1;
        }
        // Full-payload validation checks the body CRC, not the summary CRC
        // separately. Uncovered filler and allocation padding are retained.
        bytes[0x74] ^= 1;
        seal_body(&mut bytes, crc_offset);
        for offset in [crc_offset + 36, size - 9, size - 1] {
            bytes[offset] = 123;
            assert_eq!(DecodedTitleSave::parse(&bytes)?.bytes()[offset], 123);
        }
        for offset in [0x40, 0x44] {
            bytes[offset] ^= 1;
            seal_body(&mut bytes, crc_offset);
            assert!(DecodedTitleSave::parse(&bytes).is_err());
            bytes[offset] ^= 1;
        }
        assert!(DecodedTitleSave::parse(&bytes[..size - 1]).is_err());
        bytes.push(0);
        assert!(DecodedTitleSave::parse(&bytes).is_err());
    }
    Ok(())
}

#[test]
fn extracted_payload_decodes_all_three_ranges_and_preserves_input() -> std::io::Result<()> {
    for (build, size, crc_offset) in LAYOUTS {
        let mut decoded: Vec<u8> = (0..size).map(|i| (i ^ (i >> 8)) as u8).collect();
        write_signature(&mut decoded);
        seal(&mut decoded, crc_offset);
        let mut encoded = decoded.clone();
        reference_jamming(&mut encoded, crc_offset - 4);
        assert!(DecodedTitleSave::parse(&encoded).is_err());
        let original = encoded.clone();
        let parsed = TitleSave::decode(&encoded)?;
        assert_eq!(parsed.bytes(), decoded);
        assert_eq!(parsed.build(), build);
        assert_eq!(parsed.layout(), SaveLayout::for_build(build).unwrap());
        assert_eq!(parsed.reencode(SaveEncoding::Native), encoded);
        assert_eq!(parsed.reencode(SaveEncoding::Plaintext), decoded);
        assert_eq!(encoded, original);
        for offset in [
            0,
            0x6c,
            0x70,
            0x80,
            0x8ec,
            0x8f0,
            0x8f4,
            crc_offset - 8,
            crc_offset - 4,
            crc_offset,
        ] {
            encoded[offset] ^= 1;
            assert!(
                TitleSave::decode(&encoded).is_err(),
                "{build:?} offset {offset:x}"
            );
            encoded[offset] ^= 1;
        }
        assert!(TitleSave::decode(&encoded[..size - 1]).is_err());
        encoded.push(0);
        assert!(TitleSave::decode(&encoded).is_err());
    }
    Ok(())
}

#[test]
fn encoder_consumes_native_rng_and_seals_both_checksums() -> std::io::Result<()> {
    for (build, size, crc_offset) in LAYOUTS {
        let mut input = vec![0x5a; size];
        input[0x80..0x90].copy_from_slice(b"persistent-state");
        let mut state = 0x1234_5678;
        let native = encode_native_for_build(&input, build, &mut state, SaveEncoding::Native)?;
        assert_eq!(state, 0xc5b9_6fcb);
        let decoded = TitleSave::decode(&native)?;
        assert_eq!(&decoded.bytes()[0x80..0x90], b"persistent-state");
        assert_eq!(&decoded.bytes()[size - 8..], &[0x5a; 8]);
        for (offset, expected) in [
            (0x70, 0x1a21_6071u32),
            (0x8f0, 0x4796_df1c),
            (crc_offset - 4, 0xc5b9_6fcb),
        ] {
            assert_eq!(
                &decoded.bytes()[offset..offset + 4],
                &expected.to_le_bytes()
            );
        }
        let mut expected = input.clone();
        let mut expected_state = 0x1234_5678u64;
        for offset in (0..0x40)
            .step_by(4)
            .chain((0x78..0x80).step_by(4))
            .chain((crc_offset + 4..crc_offset + 132).step_by(4))
            .chain([0x70, 0x8f0, crc_offset - 4])
        {
            expected_state = (expected_state * 1_664_525 + 1_013_904_223) & 0xffff_ffff;
            expected[offset..offset + 4].copy_from_slice(&(expected_state as u32).to_le_bytes());
        }
        write_signature(&mut expected);
        seal(&mut expected, crc_offset);
        assert_eq!(decoded.bytes(), expected, "{build:?}");
        reference_jamming(&mut expected, crc_offset - 4);
        assert_eq!(native, expected, "{build:?}");
        let mut plain_state = 0x1234_5678;
        let plain = encode_native(&input, &mut plain_state, SaveEncoding::Plaintext)?;
        assert_eq!(plain, decoded.bytes());
        assert_eq!(plain_state, state);
        assert_eq!(
            TitleSave::decode_with_encoding(&plain, SaveEncoding::Plaintext)?
                .reencode(SaveEncoding::Native),
            native
        );
        assert!(TitleSave::decode(&plain).is_err());
        assert_eq!(input[0], 0x5a);
    }
    Ok(())
}

#[test]
fn invalid_encoding_requests_do_not_modify_input_or_rng() {
    for (build, size, _) in LAYOUTS {
        let input = vec![0x5a; size];
        let other = if build == GameBuild::Usa {
            GameBuild::Japan
        } else {
            GameBuild::Usa
        };
        let mut state = 0x1234_5678;
        for rejected in [other, GameBuild::Unknown, GameBuild::Debug] {
            assert!(
                encode_native_for_build(&input, rejected, &mut state, SaveEncoding::Native)
                    .is_err()
            );
            assert_eq!(state, 0x1234_5678);
        }
        for bad_size in [0, 100, size - 1] {
            assert!(encode_native(&input[..bad_size], &mut state, SaveEncoding::Native).is_err());
            assert_eq!(state, 0x1234_5678);
        }
        assert!(input.iter().all(|byte| *byte == 0x5a));
    }
}

#[test]
fn resealing_edited_fields_uses_selected_layout_and_preserves_other_bytes() -> std::io::Result<()> {
    for (_, size, crc_offset) in LAYOUTS {
        let mut input = vec![0x5a; size];
        write_signature(&mut input);
        let mut expected = input.clone();
        seal(&mut expected, crc_offset);
        seal_checksums(&mut input)?;
        assert_eq!(input, expected);
        DecodedTitleSave::parse(&input)?;
    }
    let mut invalid = vec![0x5a; 100];
    assert!(seal_checksums(&mut invalid).is_err());
    assert_eq!(invalid, vec![0x5a; 100]);
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_TEST_SAVE_FILE naming an extracted memory-card payload"]
fn supplied_save_roundtrips_byte_for_byte() -> std::io::Result<()> {
    let path = std::env::var_os("LYCORIS_TEST_SAVE_FILE")
        .ok_or_else(|| std::io::Error::other("set LYCORIS_TEST_SAVE_FILE"))?;
    let original = std::fs::read(path)?;
    let decoded = TitleSave::decode(&original)?;
    assert_eq!(decoded.reencode(SaveEncoding::Native), original);
    assert_eq!(
        TitleSave::decode_with_encoding(decoded.bytes(), SaveEncoding::Plaintext)?.bytes(),
        decoded.bytes()
    );
    Ok(())
}
