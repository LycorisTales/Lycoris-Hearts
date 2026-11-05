use lycoris_formats::slz::{
    decode_chain, decode_loaded_prefix, decode_payload, decrypt, encrypt, stream_runs_past,
};
fn block(mode: u8, raw: u32, payload: &[u8], delta: u32) -> Vec<u8> {
    let mut b = b"SLZ".to_vec();
    b.push(mode);
    b.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    b.extend_from_slice(&raw.to_le_bytes());
    b.extend_from_slice(&delta.to_le_bytes());
    b.extend_from_slice(payload);
    b
}
#[test]
fn literals_overlap_zero_history_and_rle() -> std::io::Result<()> {
    assert_eq!(decode_payload(b"abc", 0, 3, 3)?, b"abc");
    assert_eq!(decode_payload(&[1, b'A', 1, 0x20], 1, 6, 6)?, b"AAAAAA");
    assert_eq!(decode_payload(&[0, 3, 0], 1, 3, 3)?, [0; 3]);
    assert_eq!(decode_payload(&[0, b'Z', 0xf1], 2, 4, 4)?, b"ZZZZ");
    assert_eq!(decode_payload(&[0, 0, 0xf0, b'B'], 2, 19, 19)?, [b'B'; 19]);
    assert_eq!(
        decode_payload(&[1, 0, b'A', b'B', 1, 0], 3, 6, 6)?,
        b"ABABAB"
    );
    Ok(())
}
#[test]
fn rejects_malformed_tokens_and_limits() {
    for mode in 0..4 {
        assert!(decode_payload(&[], mode, 1, 8).is_err());
    }
    assert!(decode_payload(&[0, 0, 0], 1, 3, 3).is_err());
    assert!(decode_payload(&[0, 1], 1, 3, 3).is_err());
    assert!(decode_payload(&[1, 0, 5], 3, 2, 2).is_err());
    assert!(decode_payload(b"abc", 0, 3, 2).is_err());
    assert!(decode_payload(&[], 4, 0, 2).is_err());
}
#[test]
fn relative_chain_links_and_aggregate_limit() -> std::io::Result<()> {
    let bytes = [
        block(0, 1, b"a", 17),
        block(0, 2, b"bc", 18),
        block(0, 3, b"def", 0),
    ]
    .concat();
    assert_eq!(
        decode_chain(&bytes, 6, 3)?,
        vec![b"a".to_vec(), b"bc".to_vec(), b"def".to_vec()]
    );
    assert!(decode_chain(&bytes, 5, 3).is_err());
    assert!(decode_chain(&bytes, 6, 2).is_err());
    assert!(decode_chain(&block(0, 1, b"a", 1), 6, 3).is_err());
    assert!(decode_chain(&block(0, 1, b"a", u32::MAX), 6, 3).is_err());
    Ok(())
}
/// The console decoders take no input length (`CDecompress::Decode`, USA
/// 0x12B480), so a block whose stream outruns its buffer decodes bytes that
/// were never loaded. ReMiX entity 12's model entry ends 24 bytes into its
/// last member's stream.
#[test]
fn streams_past_their_buffer_are_flagged_per_chain() {
    let bytes = [block(0, 1, b"a", 17), block(0, 3, b"def", 0)].concat();
    assert!(!stream_runs_past(&bytes, 2));
    assert!(stream_runs_past(&bytes[..bytes.len() - 1], 2));
    // Only the blocks asked about count.
    assert!(!stream_runs_past(&bytes[..bytes.len() - 1], 1));
    // A header cut short, or a link past the end, outruns the buffer too.
    assert!(stream_runs_past(&bytes[..20], 2));
    assert!(stream_runs_past(&block(0, 1, b"a", 64), 2));
    // Not a block at all is a different fault.
    assert!(!stream_runs_past(b"Kods and more than sixteen bytes", 2));
}
#[test]
fn encryption_wrap_and_encrypted_chain() -> std::io::Result<()> {
    let mut bytes: Vec<u8> = (0..1024).map(|i| i as u8).collect();
    let original = bytes.clone();
    encrypt(&mut bytes);
    assert_ne!(bytes, original);
    decrypt(&mut bytes);
    assert_eq!(bytes, original);
    let mut encrypted = block(0, 3, b"abc", 0);
    encrypted[2] = b'E';
    encrypt(&mut encrypted[16..]);
    assert_eq!(decode_chain(&encrypted, 3, 1)?, vec![b"abc".to_vec()]);
    Ok(())
}

/// The former byte-at-a-time decoder. Decode `payload` into `out`. `Ok(false)` is input that ran out before the
/// stream ended; `out` then holds everything decoded before that point.
fn reference(
    payload: &[u8],
    mode: u8,
    raw_size: usize,
    out: &mut Vec<u8>,
) -> std::io::Result<bool> {
    if mode == 0 {
        let available = payload.len().min(raw_size);
        out.extend_from_slice(&payload[..available]);
        return Ok(available == raw_size);
    }
    let mut input = payload.iter().copied();
    while out.len() < raw_size {
        let Some(low) = input.next() else {
            return Ok(false);
        };
        let mut flags = u16::from(low);
        if mode == 3 {
            let Some(high) = input.next() else {
                return Ok(false);
            };
            flags |= u16::from(high) << 8;
        }
        for _ in 0..if mode == 3 { 16 } else { 8 } {
            if out.len() == raw_size {
                return Ok(true);
            }
            if flags & 1 != 0 {
                let Some(byte) = input.next() else {
                    return Ok(false);
                };
                out.push(byte);
                if mode == 3 && out.len() < raw_size {
                    let Some(byte) = input.next() else {
                        return Ok(false);
                    };
                    out.push(byte);
                }
            } else {
                let (Some(lo), Some(hi)) = (input.next(), input.next()) else {
                    return Ok(false);
                };
                if mode == 2 && hi >= 0xf0 {
                    let (length, value) = if hi == 0xf0 {
                        let Some(value) = input.next() else {
                            return Ok(false);
                        };
                        (usize::from(lo) + 19, value)
                    } else {
                        (usize::from(hi & 15) + 3, lo)
                    };
                    out.resize(out.len() + length.min(raw_size - out.len()), value);
                } else {
                    let distance = ((usize::from(hi & 15) << 8) | usize::from(lo))
                        * if mode == 3 { 2 } else { 1 };
                    let length = if mode == 3 {
                        (usize::from(hi >> 4) + 2) * 2
                    } else {
                        usize::from(hi >> 4) + 3
                    };
                    if distance == 0 {
                        return Err(std::io::Error::other("terminates"));
                    }
                    for _ in 0..length.min(raw_size - out.len()) {
                        // References before the beginning read initialized zero history.
                        let value = match out.len().checked_sub(distance) {
                            None => 0,
                            Some(index) => *out.get(index).ok_or_else(|| {
                                std::io::Error::other("invalid SLZ back-reference")
                            })?,
                        };
                        out.push(value);
                    }
                }
            }
            flags >>= 1;
        }
    }
    Ok(true)
}

#[test]
fn the_slice_decoder_matches_the_byte_decoder() {
    let mut state = 0x9e37_79b9u32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    let mut decoded = 0usize;
    for case in 0..4000 {
        let mode = 1 + (case % 3) as u8;
        let length = (next() % 600) as usize;
        // Bias the token bytes towards short distances so copies overlap.
        let payload: Vec<u8> = (0..length)
            .map(|i| {
                let value = next();
                if i % 3 == 2 {
                    (value % 0x30) as u8
                } else {
                    value as u8
                }
            })
            .collect();
        let raw_size = (next() % 2000) as usize;
        let mut expected = Vec::new();
        let complete = reference(&payload, mode, raw_size, &mut expected);
        let full = decode_payload(&payload, mode, raw_size, raw_size);
        match &complete {
            Ok(true) => assert_eq!(full.as_ref().ok(), Some(&expected), "case {case}"),
            _ => assert!(full.is_err(), "case {case}"),
        }
        let prefix = decode_loaded_prefix(&payload, mode, raw_size, raw_size);
        match complete {
            Ok(_) => assert_eq!(prefix.ok(), Some(expected), "case {case}"),
            Err(_) => assert!(prefix.is_err(), "case {case}"),
        }
        decoded += usize::from(full.is_ok());
    }
    assert!(decoded > 100, "{decoded} complete streams");
}
