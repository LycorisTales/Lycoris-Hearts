use super::*;
fn block(mode: u8, raw: u32, payload: &[u8]) -> Vec<u8> {
    let mut b = b"SLZ".to_vec();
    b.push(mode);
    b.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    b.extend_from_slice(&raw.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(payload);
    b
}
#[test]
fn stored_copy_uses_exact_budget_and_clone_restores_partial_decode() -> io::Result<()> {
    let mut d = SplitDecoder::new(&block(0, 5, b"abcde"), 5)?;
    assert!(!d.step(2)?);
    assert_eq!(d.output(), b"ab");
    let saved = d.clone();
    assert!(d.step(65536)?);
    assert_eq!(d.output(), b"abcde");
    let mut restored = saved;
    assert!(!restored.step(2)?);
    assert!(restored.step(2)?);
    assert_eq!(d, restored);
    Ok(())
}
#[test]
fn lz_only_whole_token_overshoot_and_later_terminator_are_observable() -> io::Result<()> {
    let mut d = SplitDecoder::new(&block(1, 19, &[1, b'A', 1, 0xf0, 0, 0]), 19)?;
    assert!(!d.step(2)?);
    assert_eq!(d.output(), &[b'A'; 19]);
    assert!(d.step(1)?);
    assert!(d.step(0)?);
    Ok(())
}
#[test]
fn word_tokens_use_two_byte_literals_and_distances() -> io::Result<()> {
    let mut d = SplitDecoder::new(&block(3, 36, &[1, 0, b'A', b'B', 1, 0xf0, 0, 0]), 36)?;
    assert!(!d.step(3)?);
    assert_eq!(d.output(), b"ABABABABABABABABABABABABABABABABABAB");
    assert!(d.step(1)?);
    Ok(())
}
#[test]
fn run_mode_finishes_at_output_end_without_terminator() -> io::Result<()> {
    for (raw, payload) in [(4, vec![0, b'X', 0xf1]), (21, vec![0, 2, 0xf0, b'X'])] {
        let mut d = SplitDecoder::new(&block(2, raw, &payload), 32)?;
        assert!(d.step(1)?);
        assert_eq!(d.output(), vec![b'X'; raw as usize]);
    }
    Ok(())
}
#[test]
fn malformed_streams_latch_errors_and_encrypted_payload_uses_same_steps() -> io::Result<()> {
    let mut b = block(0, 3, b"abc");
    b[2] = b'E';
    slz::encrypt(&mut b[16..]);
    let mut d = SplitDecoder::new(&b, 3)?;
    assert!(d.step(3)?);
    assert_eq!(d.output(), b"abc");
    for b in [
        block(1, 3, &[0, 0, 0]),
        block(1, 3, &[0, 1, 0]),
        block(2, 2, &[0, b'X', 0xf1]),
    ] {
        let mut d = SplitDecoder::new(&b, 16)?;
        assert!(d.step(65536).is_err());
        assert!(d.step(1).is_err());
    }
    Ok(())
}
