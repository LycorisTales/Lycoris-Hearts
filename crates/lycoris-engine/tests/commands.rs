//! Per-command decode fixtures and the opcode table itself.
//!
//! Every expectation cites the instruction that establishes it. The opcode
//! *names* are `evd_tool` regression labels and are never asserted as engine
//! facts; the handler addresses are.
use lycoris_engine::commands::{DecodedCommand, flow};

fn command(opcode: u8, argument: u8, operands: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 0x40,
        header: u32::from(opcode)
            | ((operands.len() as u32 & 0xff) << 8)
            | (u32::from(argument) << 16),
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands: operands.to_vec(),
    }
}

#[test]
fn start_script_operand_groups() -> std::io::Result<()> {
    let plain = flow::start_script(&command(0x04, 0x01, &[0x0007_0123]))?;
    assert_eq!(plain.mode, 1);
    assert_eq!(plain.script, 0x0123);
    assert_eq!(plain.inherit, 0x07);
    assert_eq!(plain.condition_id, 0);
    assert_eq!(plain.condition, None);
    assert_eq!(plain.character_word, None);
    assert!(!plain.wait_for_started);
    assert_eq!(plain.extra_words, 0);

    let guarded = flow::start_script(&command(
        0x04,
        0x93,
        &[0x0200_0123, 0xaaaa_aaaa, 0xbbbb_bbbb, 0x0002_0009],
    ))?;
    assert_eq!(guarded.mode, 3);
    assert_eq!(guarded.condition_id, 0x02);
    assert_eq!(guarded.condition, Some(0xbbbb_bbbb_aaaa_aaaa));
    assert_eq!(guarded.character_word, Some(0x0002_0009));
    assert!(guarded.wait_for_started);
    assert_eq!(guarded.extra_words, 0);

    let stacked = flow::start_script(&command(0x01, 0x01, &[0x0000_0005, 1, 2, 3]))?;
    assert_eq!(stacked.extra_words, 3);
    Ok(())
}

#[test]
fn trigger_record_fields_and_payload_ladder() -> std::io::Result<()> {
    let timer = flow::command_03(&command(0x03, 0x40, &[0x0002_0001, 0x4048_0000]))?;
    assert_eq!(timer.record.kind, 1);
    assert_eq!(timer.record.argument, 0x40);
    assert_eq!(timer.record.flags, 2);
    assert_eq!(timer.record.payload, 0x4048_0000);
    assert!(timer.record.non_blocking());
    assert!(matches!(timer.action, flow::TriggerAction::Install));

    // Type 11 takes the payload only when the flags halfword is exactly 2.
    let eleven_no = flow::command_03(&command(0x03, 0, &[0x0001_000b, 0xdead]))?;
    assert_eq!(eleven_no.record.payload, 0);
    let eleven_yes = flow::command_03(&command(0x03, 0, &[0x0002_000b, 0xdead]))?;
    assert_eq!(eleven_yes.record.payload, 0xdead);

    // Type 6 leaves the character word for the abstraction resolver.
    let character = flow::command_03(&command(0x03, 0, &[0x0001_0006, 0x0002_26ac]))?;
    assert_eq!(character.record.payload, 0);
    assert_eq!(character.unresolved_payload, Some(0x0002_26ac));

    // A type with no arm keeps a zero payload rather than borrowing word 1.
    let unknown = flow::command_03(&command(0x03, 0, &[0x0000_0005, 0xffff]))?;
    assert_eq!(unknown.record.payload, 0);

    // `arg >> 6` selects the action.
    assert!(matches!(
        flow::command_03(&command(0x03, 0x80, &[1, 0]))?.action,
        flow::TriggerAction::CheckNow
    ));
    assert!(matches!(
        flow::command_03(&command(0x03, 0xc0, &[1, 0]))?.action,
        flow::TriggerAction::ClearMatching
    ));
    Ok(())
}

/// A short command is refused rather than read past. The engine reads whatever
/// follows; here that would be a different command, so the bytes cannot stand
/// in for the engine's live allocation.
#[test]
fn a_short_command_is_refused() -> std::io::Result<()> {
    assert!(flow::command_06(&command(0x06, 0, &[])).is_err());
    assert!(flow::start_script(&command(0x04, 0x11, &[0x0000_0001])).is_err());
    assert!(flow::command_03(&command(0x03, 0, &[0x0000_0001])).is_err());
    Ok(())
}
