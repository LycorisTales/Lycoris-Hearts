use super::*;

fn word(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn half(data: &mut [u8], at: usize, value: u16) {
    data[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn fixture(debug_prefix: bool) -> Vec<u8> {
    let mut data = vec![0u8; 108];
    data[..4].copy_from_slice(b"1bcb");
    word(&mut data, 4, 0x0001_1632);
    data[9] = if debug_prefix { 2 } else { 0 };
    half(&mut data, 10, 1);
    let first = 108u32;
    let second = first + 16 + if debug_prefix { 8 } else { 0 };
    word(&mut data, 0x10, first);
    word(&mut data, 0x14, second);
    word(&mut data, 0x1C, second);
    half(&mut data, 64, 7);
    half(&mut data, 66, 1);
    word(&mut data, 68, 80);
    word(&mut data, 72, first);
    half(&mut data, 80, 9);
    half(&mut data, 82, 2);
    word(&mut data, 84, 100);
    word(&mut data, 88, first);
    word(&mut data, 92, second);
    word(&mut data, 96, first);
    word(&mut data, 100, first);
    if debug_prefix {
        data.extend_from_slice(&[0xA5; 8]);
    }
    data.extend_from_slice(&[0x00, 0x10, 0x82, 0x5A, 0x34, 0x12, 0xCA, 0xFE]);
    data.extend_from_slice(&0x1234_5678u32.to_le_bytes());
    data.extend_from_slice(&1.5f32.to_bits().to_le_bytes());
    if debug_prefix {
        data.extend_from_slice(&[0xB7; 8]);
    }
    data.extend_from_slice(&[0, 0, 0, 0]);
    data
}

#[test]
fn preserves_tree_numbers_handlers_zero_steps_and_extended_operand_words() -> io::Result<()> {
    let bytes = fixture(false);
    let file = BcbFile::parse(&bytes, BcbLimits::default())?;
    assert_eq!(file.bytes(), bytes);
    assert_eq!(file.version, 0x0001_1632);
    assert_eq!(
        file.counts(),
        BcbCounts {
            globals: 1,
            states: 1,
            steps: 2
        }
    );
    assert_eq!(
        file.root,
        BcbRoot {
            every_frame: Some(108),
            on_global_change: Some(124),
            init: None
        }
    );
    assert_eq!(
        file.events,
        [Some(124), None, None, None, None, None, None, None]
    );
    let global = &file.globals()[0];
    assert_eq!(
        (global.number, global.on_enter, global.every_frame),
        (7, Some(108), None)
    );
    let state = &global.states()[0];
    assert_eq!(
        (
            state.number,
            state.on_enter,
            state.every_frame,
            state.on_exit
        ),
        (9, Some(108), Some(124), Some(108))
    );
    assert_eq!(state.steps(), &[Some(108), None]);
    let instruction = file.decode_instruction(108)?;
    assert_eq!(
        (
            instruction.opcode,
            instruction.flags,
            instruction.operand_count,
            instruction.next
        ),
        (0x1000, 0x0012_345A, 2, 124)
    );
    assert_eq!(instruction.operand(0)?, 0x1234_5678);
    assert_eq!(instruction.operand(1)?, 1.5f32.to_bits());
    assert!(instruction.operand(2).is_err());
    assert_eq!(file.decode_instruction(124)?.next, bytes.len() as u32);
    Ok(())
}

#[test]
fn skips_native_debug_prefix_without_interpreting_its_bytes() -> io::Result<()> {
    let file = BcbFile::parse(&fixture(true), BcbLimits::default())?;
    let instruction = file.decode_instruction(108)?;
    assert_eq!((instruction.opcode, instruction.next), (0x1000, 132));
    assert_eq!(instruction.flags, 0x0012_345A);
    assert_eq!(file.decode_instruction(132)?.opcode, 0);
    Ok(())
}

#[test]
fn zero_count_tables_ignore_unused_offsets_and_unknown_operands_stay_raw() -> io::Result<()> {
    let mut bytes = fixture(false);
    half(&mut bytes, 66, 0);
    word(&mut bytes, 68, u32::MAX);
    let file = BcbFile::parse(&bytes, BcbLimits::default())?;
    assert!(file.globals()[0].states().is_empty());
    bytes = fixture(false);
    half(&mut bytes, 82, 0);
    word(&mut bytes, 84, u32::MAX);
    bytes[108..110].copy_from_slice(&0xFFFFu16.to_le_bytes());
    word(&mut bytes, 120, f32::NAN.to_bits());
    let file = BcbFile::parse(&bytes, BcbLimits::default())?;
    assert!(file.globals()[0].states()[0].steps().is_empty());
    assert_eq!(file.decode_instruction(108)?.opcode, 0xFFFF);
    assert_eq!(
        file.decode_instruction(108)?.operand(1)?,
        f32::NAN.to_bits()
    );
    Ok(())
}

#[test]
fn every_counted_tree_and_entry_instruction_extent_is_bounded() {
    for debug in [false, true] {
        let bytes = fixture(debug);
        for length in 0..bytes.len() {
            assert!(
                BcbFile::parse(&bytes[..length], BcbLimits::default()).is_err(),
                "truncated BCB accepted at {length}, debug={debug}"
            );
        }
    }
}

#[test]
fn rejects_wrong_magic_version_build_and_malformed_tree_offsets() {
    let bytes = fixture(false);
    let mut malformed = bytes.clone();
    malformed[..4].copy_from_slice(b"0CPA");
    assert!(BcbFile::parse(&malformed, BcbLimits::default()).is_err());
    malformed = bytes.clone();
    word(&mut malformed, 4, 0x0001_1500);
    assert!(BcbFile::parse(&malformed, BcbLimits::default()).is_err());
    malformed = bytes.clone();
    malformed[8] = 1;
    assert!(BcbFile::parse(&malformed, BcbLimits::default()).is_err());
    for at in [0x10usize, 68, 84, 100] {
        for offset in [4u32, 65, u32::MAX] {
            malformed = bytes.clone();
            word(&mut malformed, at, offset);
            assert!(
                BcbFile::parse(&malformed, BcbLimits::default()).is_err(),
                "offset {at}/{offset}"
            );
        }
    }
    for at in [10usize, 66, 82] {
        malformed = bytes.clone();
        half(&mut malformed, at, u16::MAX);
        assert!(BcbFile::parse(&malformed, BcbLimits::default()).is_err());
    }
}

#[test]
fn bounds_dynamic_instruction_reads_and_each_node_budget() -> io::Result<()> {
    let bytes = fixture(false);
    let file = BcbFile::parse(&bytes, BcbLimits::default())?;
    for offset in [0u32, 4, 65, bytes.len() as u32, u32::MAX] {
        assert!(file.decode_instruction(offset).is_err());
    }
    let mut extra = bytes.clone();
    let offset = extra.len() as u32;
    extra.extend_from_slice(&[0, 0, 0x80, 0]);
    let file = BcbFile::parse(&extra, BcbLimits::default())?;
    assert!(
        file.decode_instruction(offset).is_err(),
        "missing extended flags"
    );
    extra.extend_from_slice(&[0, 0, 0, 0]);
    extra[offset as usize + 2] = 0x81;
    let file = BcbFile::parse(&extra, BcbLimits::default())?;
    assert!(
        file.decode_instruction(offset).is_err(),
        "missing operand word"
    );
    let exact = BcbLimits {
        bytes: bytes.len(),
        globals: 1,
        states: 1,
        steps: 2,
    };
    assert!(BcbFile::parse(&bytes, exact).is_ok());
    for limits in [
        BcbLimits {
            bytes: bytes.len() - 1,
            ..exact
        },
        BcbLimits {
            globals: 0,
            ..exact
        },
        BcbLimits { states: 0, ..exact },
        BcbLimits { steps: 1, ..exact },
    ] {
        assert!(BcbFile::parse(&bytes, limits).is_err());
    }
    Ok(())
}
