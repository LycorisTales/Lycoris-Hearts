//! Per-command decode fixtures and the opcode table itself.
//!
//! Every expectation cites the instruction that establishes it. The opcode
//! *names* are `evd_tool` regression labels and are never asserted as engine
//! facts; the handler addresses are.
use lycoris_engine::commands::{
    DecodedCommand, flow,
    table::{self, CommandFamily, CommandRoute},
};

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
fn the_table_is_the_hundred_and_thirty_eight_named_handlers() -> std::io::Result<()> {
    let rows = table::rows();
    assert_eq!(rows.len(), 138);
    let mut previous = None;
    for row in rows {
        assert!(!row.name.is_empty(), "opcode {:#04x}", row.opcode);
        assert_ne!(row.route, CommandRoute::NativeDefaultNoOp);
        if let Some(previous) = previous {
            assert!(row.opcode > previous, "rows must stay in opcode order");
        }
        previous = Some(row.opcode);
    }
    let unnamed = table::info(0x9d);
    assert_eq!(unnamed.route, CommandRoute::NativeDefaultNoOp);
    assert_eq!(unnamed.opcode, 0x9d);
    Ok(())
}

/// The route census describes dispatch ownership, not native completion.
/// 0x79 has a live listener owner; 0x24 still has missing setter forms despite
/// a declared owner; 0x4c has an unowned path with a native no-store form.
#[test]
fn routes_keep_partial_forms_and_native_noops_distinct() {
    use CommandRoute::*;
    let mut counts = [0usize; 5];
    for row in table::rows() {
        let index = match row.route {
            ExplicitInterpreter => 0,
            GenericWorldOwner => 1,
            GenericUnowned => 2,
            NativeNoOp => 3,
            NativeDefaultNoOp => 4,
        };
        counts[index] += 1;
    }
    assert_eq!(counts, [25, 93, 15, 5, 0]);
    assert_eq!(table::info(0x4a).route, GenericWorldOwner);
    assert_eq!(table::info(0x79).route, GenericWorldOwner);
    assert_eq!(table::info(0x24).route, GenericWorldOwner);
    assert_eq!(table::info(0x4c).route, GenericUnowned);
    assert_eq!(table::info(0x0f).route, NativeNoOp);
    assert_eq!(table::info(0x2e).route, NativeNoOp);
    assert_eq!(table::info(0xa1).route, NativeNoOp);
    assert_eq!(table::info(0xc2).route, NativeNoOp);
    assert_eq!(table::info(0xff).route, NativeNoOp);
    assert_eq!(table::info(0x9d).route, NativeDefaultNoOp);
}

/// The families this port routes by. `0x67` is the fade, which sits inside the
/// sprite/primitive range but has its own decoded request.
#[test]
fn families_follow_the_opcode_ranges() -> std::io::Result<()> {
    assert_eq!(table::info(0x00).family, CommandFamily::Script);
    assert_eq!(table::info(0x1a).family, CommandFamily::Equipment);
    assert_eq!(table::info(0x23).family, CommandFamily::Actor);
    assert_eq!(table::info(0x40).family, CommandFamily::Background);
    assert_eq!(table::info(0x50).family, CommandFamily::Camera);
    assert_eq!(table::info(0x67).family, CommandFamily::Fade);
    assert_eq!(table::info(0x70).family, CommandFamily::Audio);
    assert_eq!(table::info(0x7c).family, CommandFamily::Movie);
    assert_eq!(table::info(0x80).family, CommandFamily::Vibration);
    assert_eq!(table::info(0x89).family, CommandFamily::Message);
    assert_eq!(table::info(0xc0).family, CommandFamily::Person);
    assert_eq!(table::info(0xd0).family, CommandFamily::Battle);
    assert_eq!(table::info(0xe0).family, CommandFamily::CharaPut);
    assert_eq!(table::info(0xf0).family, CommandFamily::Script);
    Ok(())
}

#[test]
fn high_opcodes_are_four_bytes() -> std::io::Result<()> {
    let low = command(0x10, 0, &[1, 2]);
    assert_eq!(low.ordinary_next(), 0x40 + 4 + 8);
    let high = command(0xf0, 0, &[1, 2]);
    assert_eq!(high.ordinary_next(), 0x44);
    Ok(())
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
fn stop_script_operand_groups() -> std::io::Result<()> {
    let plain = flow::command_0b(&command(0x0b, 0x01, &[0x0000_0063]))?;
    assert_eq!(plain.mode, 1);
    assert_eq!(plain.script, 0x63);
    assert_eq!(plain.character_word, None);

    let acted = flow::command_0b(&command(
        0x0b,
        0x12,
        &[0x0300_0063, 0x1111_1111, 0x2222_2222, 0x0001_0004],
    ))?;
    assert_eq!(acted.mode, 2);
    assert_eq!(acted.condition_id, 0x03);
    assert_eq!(acted.condition, Some(0x2222_2222_1111_1111));
    assert_eq!(acted.character_word, Some(0x0001_0004));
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

#[test]
fn marker_seek_argument_fields_and_flag_run() -> std::io::Result<()> {
    let seek = flow::command_0d(&command(0x0d, 0b1010_1011, &[0]))?;
    assert_eq!(seek.selector, 3);
    assert!(seek.advance_if_lower);
    assert_eq!(seek.marker_kind, 5);

    let mut asked = Vec::new();
    let value = flow::flag_run_index(0x0011_0064, |id| {
        asked.push(id);
        id == 0x64 || id == 0x74
    });
    assert_eq!(asked.len(), 0x12);
    assert_eq!(asked.first(), Some(&0x64));
    assert_eq!(value, 1 | (1 << 16));
    Ok(())
}

#[test]
fn game_speed_is_the_operand_as_a_float() -> std::io::Result<()> {
    assert_eq!(flow::command_1d(&command(0x1d, 0, &[0x3f80_0000]))?, 1.0);
    assert_eq!(flow::command_1d(&command(0x1d, 0, &[0x4000_0000]))?, 2.0);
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

/// A decoder must refuse a command it was not written for.
#[test]
fn decoders_check_their_opcode() -> std::io::Result<()> {
    assert!(flow::command_05(&command(0x06, 0, &[0, 0])).is_err());
    assert!(flow::command_0d(&command(0x0e, 0, &[0])).is_err());
    assert!(flow::command_f0(&command(0xff, 0, &[])).is_err());
    assert!(flow::start_script(&command(0x02, 0, &[0])).is_err());
    Ok(())
}
