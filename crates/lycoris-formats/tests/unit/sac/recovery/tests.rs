use super::*;
fn frame(sequence: u16, dependent: bool) -> Vec<u8> {
    let mut bytes = vec![0; 12];
    let flags = 4_u16 | if dependent { 0x8000 } else { 0 };
    bytes[2..4].copy_from_slice(&flags.to_le_bytes());
    bytes[4..6].copy_from_slice(&sequence.to_le_bytes());
    let crc = frame_crc(&bytes[4..]);
    bytes[..2].copy_from_slice(&crc.to_le_bytes());
    bytes
}
fn unexpected(_: Frame<'_>) -> io::Result<()> {
    panic!("unusable input reached decoder")
}
#[test]
fn refill_skips_dependent_until_successful_independent_retry() -> io::Result<()> {
    let mut state = Recovery::default();
    let dependent = frame(7, true);
    assert_eq!(
        state.process(&dependent[..9], DamagedInput::Advance, unexpected)?,
        Outcome::NeedMore { required: 12 }
    );
    assert_eq!(
        state.process(&dependent, DamagedInput::Advance, unexpected)?,
        Outcome::Skipped {
            sequence: 7,
            consumed: 12
        }
    );
    let independent = frame(8, false);
    assert!(
        state
            .process(&independent, DamagedInput::Advance, |_| Err::<(), _>(
                io::Error::other("backend failed")
            ))
            .is_err()
    );
    assert!(state.awaiting_independent());
    assert_eq!(
        state.process(&independent, DamagedInput::Advance, |f| Ok(f.sequence))?,
        Outcome::Decoded {
            value: 8,
            consumed: 12
        }
    );
    assert!(!state.awaiting_independent());
    assert!(matches!(
        state.process(&dependent, DamagedInput::Advance, |_| Ok(()))?,
        Outcome::Decoded { .. }
    ));
    Ok(())
}
#[test]
fn damaged_sequence_zero_is_never_success() -> io::Result<()> {
    let mut bytes = frame(0, false);
    bytes[0] ^= 1;
    assert!(Frame::parse(&bytes).is_err());
    for (policy, consumed) in [(DamagedInput::Retain, 0), (DamagedInput::Advance, 12)] {
        let mut state = Recovery::default();
        assert_eq!(
            state.process(&bytes, policy, unexpected)?,
            Outcome::Damaged {
                sequence: 0,
                consumed
            }
        );
        assert!(state.awaiting_independent());
    }
    Ok(())
}
