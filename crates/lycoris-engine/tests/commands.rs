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

/// A bare short command has nothing past its declared words, so the decoders
/// refuse it. The interpreter never hands them one: it passes the
/// `reading_stream` view below, whose extra words are the script's own.
#[test]
fn a_short_command_is_refused() -> std::io::Result<()> {
    assert!(flow::command_06(&command(0x06, 0, &[])).is_err());
    assert!(flow::start_script(&command(0x04, 0x11, &[0x0000_0001])).is_err());
    assert!(flow::command_03(&command(0x03, 0, &[0x0000_0001])).is_err());
    Ok(())
}

/// USA Command_01 loads word 0 through the cursor (0x2CDD98) and never tests
/// the count `StepProcess` passes in `t0`, which is only added to the cursor
/// after the handler returns (0x2C5A40..0x2C5A54). A modded 0x01 with count 0
/// therefore takes the word after its header as word 0, and the script still
/// advances by the declared count.
#[test]
fn short_count_reads_the_following_stream_words() -> std::io::Result<()> {
    let words: [u32; 5] = [
        0x0144_5645,
        0,
        0,
        0x0001_0001, // opcode 0x01, count 0, argument 1
        0x0003_0042, // script 0x42, inherit 3
    ];
    let payload: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let script = lycoris_formats::evd::Script::parse(&payload, payload.len(), 16)?;
    let instruction = script.instruction(12)?;
    let bare = DecodedCommand::from_instruction(&instruction)?;
    assert!(bare.operands.is_empty());
    assert!(flow::start_script(&bare).is_err());

    let view = bare.reading_stream(script.payload(), flow::stream_words(0x01));
    assert_eq!(view.operands, [0x0003_0042], "stops at the script's end");
    assert_eq!(view.operand_count, 0);
    assert_eq!(view.header, bare.header);
    let decoded = flow::start_script(&view)?;
    assert_eq!(decoded.mode, 1);
    assert_eq!(decoded.script, 0x42);
    assert_eq!(decoded.inherit, 3);
    assert_eq!(decoded.condition, None);
    assert_eq!(
        decoded.extra_words, 0,
        "borrowed words are not the command's"
    );
    assert_eq!(instruction.next_offset(), 16, "the advance is the header's");

    // A count that covers the reads leaves the command untouched, and a
    // marker never borrows: its header bits are not a count.
    let full = command(0x04, 0x01, &[0x0007_0123]);
    assert_eq!(full.reading_stream(&payload, 4), full);
    let marker = command(0xf0, 0, &[]);
    assert_eq!(marker.reading_stream(&payload, 4), marker);
    assert_eq!(flow::stream_words(0x0e), 0);
    // USA Command_10 loads word 0 through the cursor (0x2CD018).
    assert_eq!(flow::stream_words(0x10), 1);
    // USA Command_28 reads count / 3 points after the bit-0 character word.
    assert_eq!(
        flow::command_stream_words(&command(0x28, 0x01, &[0; 3]), &payload),
        4
    );
    // USA Command_62's tail word is its thirteenth (0x2D8754); Command_69
    // reads only its argument (0x2D79D0).
    assert_eq!(flow::stream_words(0x62), 13);
    assert_eq!(flow::stream_words(0x69), 0);
    // USA Command_8f sub-mode 0 hands the cursor to TextOutforSJIS
    // (0x2D95C8), which reads to the NUL: five bytes and the NUL span two
    // words.
    let mut text = vec![0u8; 0x44];
    text.extend_from_slice(b"ABCDE\0\0\0XYZ\0");
    assert_eq!(flow::command_stream_words(&command(0x8f, 0, &[]), &text), 2);
    Ok(())
}

/// StepProcess (USA 0x2C59D0) never decodes bytes past a Command_00 that no
/// jump or marker targets, so the census walk ends there without a failure
/// (ReMiX map 149/0, 754/102); the same overrun where the slot still runs is
/// one. An unconditional Command_02 whose target leaves the script (ReMiX
/// event 807/18) carries no condition and is no read failure.
#[test]
fn census_walk_ends_quietly_in_unreached_bytes() -> std::io::Result<()> {
    use lycoris_engine::condition_census::script_conditions;
    let script = |body: &[u32]| -> Vec<u8> {
        let mut bytes = b"EVD\x01".to_vec();
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend(body.iter().flat_map(|word| word.to_le_bytes()));
        bytes
    };
    // A Command_45 header whose two words run past the script.
    let dead = script_conditions(&script(&[0x0000_0000, 0x0000_0245]))?;
    assert_eq!((dead.commands, dead.stopped), (1, None));
    let live = script_conditions(&script(&[0x0000_0110, 0, 0x0000_0245]))?;
    assert!(live.stopped.is_some());
    let wild = script_conditions(&script(&[0x0000_0102, 0x00FF_FF06, 0]))?;
    assert_eq!((wild.commands, wild.stopped), (2, None));
    assert!(wild.sites.is_empty());
    Ok(())
}
