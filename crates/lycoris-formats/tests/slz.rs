use lycoris_formats::slz::{decode_chain, decode_payload, decrypt, encrypt, stream_runs_past};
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
