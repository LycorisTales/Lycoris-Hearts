use super::*;

fn block(control: u8, flags: u8, payload: u8) -> [u8; BLOCK_BYTES] {
    let mut bytes = [payload; BLOCK_BYTES];
    bytes[0] = control;
    bytes[1] = flags;
    bytes
}

#[test]
fn strict_rejects_reserved_headers_without_touching_state_or_output() -> io::Result<()> {
    let mut state = State::resumed(Mode::Strict, 100, -200);
    let mut output = [7i16; BLOCK_SAMPLES];
    for control in [0x0d, 0x0f, 0x50, 0xf0] {
        assert!(decode_block(&block(control, 0, 0x11), &mut state, &mut output).is_err());
    }
    assert_eq!(state.history(), (100, -200));
    assert_eq!(output, [7i16; BLOCK_SAMPLES]);
    // A defined header is still accepted by the same state.
    decode_block(&block(0x0c, 0, 0x00), &mut state, &mut output)?;
    Ok(())
}
