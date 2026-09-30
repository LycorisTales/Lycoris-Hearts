use super::*;

fn block(control: u8, flags: u8, payload: u8) -> [u8; BLOCK_BYTES] {
    let mut bytes = [payload; BLOCK_BYTES];
    bytes[0] = control;
    bytes[1] = flags;
    bytes
}

#[test]
fn header_fields_and_flag_bits() -> io::Result<()> {
    let header = BlockHeader::parse(0x4c, 0x07);
    assert_eq!((header.filter, header.shift), (4, 12));
    assert!(header.flags.loop_end() && header.flags.loop_repeat() && header.flags.loop_start());
    assert_eq!(header.flags.undefined_bits(), 0);
    assert!(!header.reserved_shift() && !header.undefined_filter());
    let reserved = BlockHeader::parse(0x5d, 0x80);
    assert!(reserved.reserved_shift() && reserved.undefined_filter());
    assert_eq!(reserved.flags.undefined_bits(), 0x80);
    Ok(())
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

#[test]
fn strict_requires_whole_blocks_and_bounded_resume() -> io::Result<()> {
    assert!(Stream::new(&[0u8; 17], Mode::Strict).is_err());
    assert!(Stream::new(&[0u8; 32], Mode::Strict).is_ok());
    let data = [0u8; 32];
    assert!(Stream::resumed(&data, State::new(Mode::Hardware), 2).is_ok());
    assert!(Stream::resumed(&data, State::new(Mode::Hardware), 3).is_err());
    Ok(())
}

#[test]
fn decode_into_refuses_a_short_buffer_without_writing() -> io::Result<()> {
    let data = [block(0x0c, 0, 0x11), block(0x0c, 0, 0x11)].concat();
    let mut stream = Stream::new(&data, Mode::Hardware)?;
    let mut output = [123i16; BLOCK_SAMPLES];
    assert!(stream.decode_into(&mut output, 2).is_err());
    assert_eq!(output, [123i16; BLOCK_SAMPLES]);
    assert_eq!(stream.position(), 0);
    assert_eq!(stream.decode_into(&mut output, 1)?, BLOCK_SAMPLES);
    assert_eq!(stream.position(), 1);
    Ok(())
}

#[test]
fn sample_capacity_ignores_a_partial_block() -> io::Result<()> {
    assert_eq!(sample_capacity(0), 0);
    assert_eq!(sample_capacity(15), 0);
    assert_eq!(sample_capacity(16), 28);
    assert_eq!(sample_capacity(16 * 3 + 5), 84);
    Ok(())
}
