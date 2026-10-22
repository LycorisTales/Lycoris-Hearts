//! The flag-8000 debug-block scanner and the two commands a block prints with.
//!
//! Every expectation is the debug-overlay transcription in
//! `lycoris_engine::debug_block` / `debug_text` / `world::pad`, not a captured
//! run: the addresses are in the module docs and repeated here so a failing
//! test names the instruction it disagrees with.
use lycoris_engine::{
    commands::DecodedCommand,
    condition::Comparator,
    debug_block::{self, GateKind, GateVia},
    debug_text::{self, Output},
    world::pad,
};

fn payload(commands: &[(u8, u8, Vec<u32>)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (opcode, argument, operands) in commands {
        let header = 0x8000_0000
            | (u32::from(*argument) << 16)
            | ((operands.len() as u32 & 0xff) << 8)
            | u32::from(*opcode);
        body.extend_from_slice(&header.to_le_bytes());
        for word in operands {
            body.extend_from_slice(&word.to_le_bytes());
        }
    }
    // `EVD\x01`, then the two header words `Script::parse` reads: the entry
    // walk starts at `ENTRY_OFFSET` = 12 and word `+0x08` is the marker table,
    // zero here.
    let mut out = b"EVD\x01".to_vec();
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// `expect` is denied workspace-wide, tests included; this is the same
/// assertion with a panic the lint allows.
fn ok<T>(value: std::io::Result<T>) -> T {
    match value {
        Ok(value) => value,
        Err(error) => panic!("{error}"),
    }
}

fn command(opcode: u8, argument: u8, operands: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: (u32::from(argument) << 16)
            | ((operands.len() as u32 & 0xff) << 8)
            | u32::from(opcode),
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: false,
        operands: operands.to_vec(),
    }
}

#[test]
fn the_shipped_gate_idiom_is_recognised() {
    let scan = ok(debug_block::scan(
        &payload(&[
            (0x14, 0, vec![0x0000_0010, 0x0000_03f1, 0x0000_1f40]),
            (0x10, 0, vec![0x0000_1f40]),
            (0x02, 0, vec![0x0200_0003, 0x0000_03f1, 0x0000_0000]),
            (0x8f, 0, vec![0x4241_4443]),
            (0x00, 0, vec![]),
        ]),
        1 << 20,
        4096,
    ));
    assert_eq!(scan.gates.len(), 1, "one gate");
    let gate = &scan.gates[0];
    assert_eq!(gate.kind, GateKind::Branch);
    assert!(matches!(
        gate.via,
        GateVia::EventValue {
            id: 1009,
            copied_at: 12,
            cleared_at: Some(28),
        }
    ));
    assert_eq!(gate.first_flag, debug_block::DEBUG_BLOCK_FLAG);

    assert_eq!(gate.comparator, Comparator::Equal);
    // A cleared flag makes the value 0, which compares equal and takes the
    // forward jump; a set flag makes it 1, which does not.
    assert!(gate.result_flag_clear);
    assert!(!gate.result_flag_set);
    assert!(gate.enters_when_set());
    assert_eq!(gate.fall_through, 52);
    assert_eq!(gate.target, Some(64));
    assert_eq!(gate.block, Some((52, 64)));
    assert_eq!(gate.commands.len(), 2);
    assert_eq!(gate.commands[0].opcode, 0x8f);
    assert_eq!(gate.commands[1].opcode, 0x00);
}

/// The state a block builds: a menu redraws itself every Run, so a line at the
/// same place replaces the one already there and sub-mode 7 empties the list.
#[test]
fn the_text_state_is_a_screen_not_a_log() {
    let mut state = debug_text::DebugTextState::default();
    state.layout(ok(debug_text::command_8e(&command(
        0x8e,
        0,
        &[0xffb0_ff60, 0x8080_8080, 0],
    ))));
    state.output(
        1,
        &ok(debug_text::command_8f(&command(0x8f, 0, &[0x0000_4241]))),
        None,
    );
    state.output(
        2,
        &ok(debug_text::command_8f(&command(0x8f, 0, &[0x0000_4443]))),
        None,
    );
    assert_eq!(state.lines().len(), 1, "same position, replaced");
    assert_eq!(state.lines()[0].ascii, "CD");
    assert_eq!(state.lines()[0].tick, 2);
    assert_eq!(state.stats.literals, 2);
    assert_eq!(state.id, Some(debug_text::TEXT_ID));
    state.output(3, &Output::Clear, None);
    assert!(state.lines().is_empty());
    assert_eq!(state.stats.clears, 1);
    // Sub-mode 1's value is the interpreter's already-resolved read.
    state.output(
        4,
        &Output::Number {
            value_id: 17,
            digits: 4,
        },
        Some(42),
    );
    assert_eq!(state.lines()[0].ascii, "  42");
    assert_eq!(state.lines()[0].number, Some((17, 42, 4)));
}

#[test]
fn a_confirm_presses_the_button_the_running_script_decides_with() {
    use lycoris_engine::message::WindowInput;

    let mut state = pad::PadState::default();
    state.begin_run();
    assert_eq!(state.decide_bits(), pad::bit::CROSS);
    assert_eq!(state.cancel_bits(), pad::bit::CIRCLE);
    state.press_input(WindowInput::Confirm, false);
    assert_eq!(state.edge, pad::bit::CROSS);

    // The chooser's own poll, then the press that answers it.
    let mut state = pad::PadState::default();
    state.observe(&pad::evaluate(0x0002_2000, 0, 0, 0, false, false, false));
    state.begin_run();
    assert_eq!(state.last_decisions, pad::bit::CIRCLE);
    assert_eq!(state.decide_bits(), pad::bit::CIRCLE);
    assert_eq!(state.cancel_bits(), pad::bit::CROSS);
    state.press_input(WindowInput::Confirm, false);
    assert_eq!(state.held, pad::bit::CIRCLE);
    assert_eq!(state.edge, pad::bit::CIRCLE);

    // A held-word test (byte 2 bit 1 clear) is not a decision.
    let mut state = pad::PadState::default();
    state.observe(&pad::evaluate(0x0000_2000, 0, 0, 0, false, false, false));
    state.begin_run();
    assert_eq!(state.last_decisions, 0);
    assert_eq!(state.decide_bits(), pad::bit::CROSS);

    // A direction-only poll names no decision button either.
    let mut state = pad::PadState::default();
    state.observe(&pad::evaluate(0x0002_00F0, 0, 0, 0, false, false, false));
    state.begin_run();
    assert_eq!(state.last_decisions, 0);
    assert_eq!(state.decide_bits(), pad::bit::CROSS);

    let mut state = pad::PadState::default();
    state.press_input(WindowInput::Up, false);
    state.press_input(WindowInput::Down, false);
    assert_eq!(state.edge, pad::bit::UP | pad::bit::DOWN);
}
