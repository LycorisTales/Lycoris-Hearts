use lycoris_engine::{
    flags::EventFlags,
    script::{Cursor, StepEnd, step},
};
use lycoris_formats::evd::Script;

#[test]
fn flag_ranges_cross_words_and_ignore_out_of_range_ids() -> std::io::Result<()> {
    let mut flags = EventFlags::from_words([u32::MAX; 256]);
    // Argument high bits ignored, low nibble selects16 bits, alternating value.
    let words = [0x01445645u32, 0, 0, 0x00ff0110, 0xaaaa001f];
    let data: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    let script = Script::parse(&data, 100, 0)?;
    let report = step(
        &script,
        &mut Cursor(Some(12)),
        1,
        || false,
        |command, _| flags.command_10(command),
    )?;
    assert_eq!(report.end, StepEnd::Yielded);
    assert!(flags.get(30));
    for bit in 0..16 {
        assert_eq!(flags.get(31 + bit), bit % 2 != 0);
    }
    assert!(flags.get(47));
    flags.set(8191, false);
    assert!(!flags.get(8191));
    flags.set(8192, true);
    flags.set(u32::MAX, true);
    assert!(!flags.get(8192));
    assert!(!flags.get(u32::MAX));
    let mut edge = data.clone();
    edge[16..20].copy_from_slice(&0xffff1fffu32.to_le_bytes());
    flags.command_10(&Script::parse(&edge, 100, 0)?.instruction(12)?)?;
    assert!(flags.get(8191));
    assert!(!flags.get(8192));
    edge[12..16].copy_from_slice(&0x10u32.to_le_bytes());
    assert!(
        flags
            .command_10(&Script::parse(&edge, 100, 0)?.instruction(12)?)
            .is_err()
    );
    assert!(flags.get(8191));
    Ok(())
}

fn command_10_payload(argument: u8, operand: u32) -> Vec<u8> {
    let header = 0x10u32 | (1 << 8) | (u32::from(argument) << 16);
    // `EVD`, the magic `Script::parse` requires, then flags and an empty
    // marker table; `evd::ENTRY_OFFSET` is 12.
    [0x0144_5645u32, 0, 0, header, operand]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect()
}

fn run_command_10(flags: &mut EventFlags, argument: u8, operand: u32) -> std::io::Result<i32> {
    let data = command_10_payload(argument, operand);
    let script = Script::parse(&data, 100, 0)?;
    flags.command_10(&script.instruction(12)?)
}

#[test]
fn command_10_sets_and_clears_within_one_run() -> std::io::Result<()> {
    let mut flags = EventFlags::from_words([0; 256]);
    // count 4 from flag 100, bits 1010: 100 clear, 101 set, 102 clear, 103 set.
    assert_eq!(run_command_10(&mut flags, 3, 0x000a_0064)?, 0);
    assert_eq!(
        [
            flags.get(100),
            flags.get(101),
            flags.get(102),
            flags.get(103)
        ],
        [false, true, false, true]
    );

    assert_eq!(run_command_10(&mut flags, 3, 0x0005_0064)?, 0);
    assert_eq!(
        [
            flags.get(100),
            flags.get(101),
            flags.get(102),
            flags.get(103)
        ],
        [true, false, true, false]
    );
    // A zero value halfword is a pure clear-run; nothing outside it moves.
    flags.set(99, true);
    flags.set(104, true);
    assert_eq!(run_command_10(&mut flags, 3, 0x0000_0064)?, 0);
    assert!(!flags.get(100) && !flags.get(101) && !flags.get(102) && !flags.get(103));
    assert!(flags.get(99) && flags.get(104));
    Ok(())
}

#[test]
fn command_10_masks_value_bits_at_or_above_the_count() -> std::io::Result<()> {
    let mut flags = EventFlags::from_words([0; 256]);
    // count 2, value 0xFFFF: only flags 200 and 201 move.
    assert_eq!(run_command_10(&mut flags, 1, 0xffff_00c8)?, 0);
    assert!(flags.get(200) && flags.get(201));
    for index in 202..216 {
        assert!(!flags.get(index), "flag {index} is outside the run");
    }
    Ok(())
}
