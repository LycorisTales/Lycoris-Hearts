//! The flag-8000 debug-block scanner and the two commands a block prints with.
//!
//! Every expectation is the debug-overlay transcription in
//! `lycoris_engine::debug_block` / `debug_text` / `world::pad`, not a captured
//! run: the addresses are in the module docs and repeated here so a failing
//! test names the instruction it disagrees with.
use lycoris_engine::{
    commands::{DecodedCommand, table},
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

#[test]
fn a_direct_check_condition_01_run_is_also_a_gate() {
    let scan = ok(debug_block::scan(
        &payload(&[
            (0x02, 0, vec![0x0100_0002, 0x0000_1f40, 0x0000_0000]),
            (0x0f, 0, vec![]),
            (0x0f, 0, vec![]),
            (0x00, 0, vec![]),
        ]),
        1 << 20,
        4096,
    ));
    assert_eq!(scan.gates.len(), 1);
    assert!(matches!(scan.gates[0].via, GateVia::FlagRun));
    assert_eq!(scan.gates[0].flag_count, 1);
    assert!(scan.gates[0].enters_when_set());
    assert_eq!(scan.gates[0].block, Some((28, 36)));
}

#[test]
fn a_reused_event_value_stops_being_a_carrier() {
    let scan = ok(debug_block::scan(
        &payload(&[
            (0x14, 0, vec![0x0000_0010, 0x0000_03f1, 0x0000_1f40]),
            // source kind 15, an immediate: the value no longer holds the flag.
            (0x14, 0, vec![0x0000_0f10, 0x0000_03f1, 0x0000_0001]),
            (0x02, 0, vec![0x0200_0002, 0x0000_03f1, 0x0000_0000]),
            (0x00, 0, vec![]),
        ]),
        1 << 20,
        4096,
    ));
    assert!(scan.gates.is_empty());
}

/// The flag itself, and the two writers the whole build has.
#[test]
fn the_debug_block_flag_has_two_recorded_writers() {
    assert_eq!(debug_block::DEBUG_BLOCK_FLAG, 8000);
    assert!(debug_block::DEBUG_BAND.contains(&debug_block::DEBUG_BLOCK_FLAG));
    assert_eq!(debug_block::LAST_EVENT_FLAG, 8191);
    let writers: Vec<_> = debug_block::DEBUG_BAND_SITES
        .iter()
        .filter(|site| site.flag == debug_block::DEBUG_BLOCK_FLAG)
        .collect();
    assert_eq!(writers.len(), 2);
    assert!(writers.iter().all(|site| site.writes));
    assert!(
        debug_block::DEBUG_BAND_SITES
            .iter()
            .all(|site| debug_block::DEBUG_BAND.contains(&site.flag))
    );
}

#[test]
fn command_8e_decodes_the_template_write() {
    let layout = ok(debug_text::command_8e(&command(
        0x8e,
        0,
        &[0xffb0_ff60, 0x8000_8080, 0],
    )));
    assert_eq!(layout.x, -160);
    assert_eq!(layout.y, -80);
    assert_eq!(layout.colour, 0x8000_8080);
    assert_eq!(layout.priority, 0);
    assert!(debug_text::command_8e(&command(0x8f, 0, &[0, 0, 0])).is_err());
}

#[test]
fn command_8f_selects_its_three_arms() {
    // Sub-mode 0: the operand bytes are the string, to the first NUL.
    let literal = ok(debug_text::command_8f(&command(
        0x8f,
        0,
        &[0x4342_4142, 0x0000_0045],
    )));
    assert_eq!(
        literal,
        Output::Literal {
            bytes: b"BABCE".to_vec()
        }
    );
    // Sub-mode 1: `arg >> 5 == 1` is argument 0x20.
    assert_eq!(
        ok(debug_text::command_8f(&command(0x8f, 0x20, &[0x0003_0011]))),
        Output::Number {
            value_id: 0x11,
            digits: 3
        }
    );
    // Sub-mode 7: `arg >> 5 == 7` is argument 224, which is what 516/1 uses.
    assert_eq!(
        ok(debug_text::command_8f(&command(0x8f, 224, &[]))),
        Output::Clear
    );
    // Sub-modes 2-6 have no arm in the `beq` chain.
    for submode in 2u8..=6 {
        assert_eq!(
            ok(debug_text::command_8f(&command(0x8f, submode << 5, &[0]))),
            Output::NoArm { submode }
        );
    }
}

#[test]
fn the_engines_own_pairing_rule_is_reproduced() {
    // 516/1's third menu row, ロボスーツ.
    let bytes = [0x83, 0x8d, 0x83, 0x7b, 0x83, 0x58, 0x81, 0x5b, 0x83, 0x63];
    assert_eq!(
        debug_text::glyph_codes(&bytes),
        vec![0x8d83, 0x7b83, 0x5883, 0x5b81, 0x6383]
    );
    // ASCII stays single-byte; a lead byte with nothing after it stays single.
    assert_eq!(
        debug_text::glyph_codes(b"AB\x83"),
        vec![0x0041, 0x0042, 0x0083]
    );
    // 0xA1 is half-width katakana in Shift-JIS but a lead byte here.
    assert_eq!(debug_text::glyph_codes(&[0xa1, 0x41]), vec![0x41a1]);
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

/// Both rows are `Implemented` now, so the interpreter stops reporting "no
/// world effect applied" for them.
#[test]
fn the_two_text_rows_are_implemented() {
    for opcode in [0x8eu8, 0x8f] {
        assert_eq!(
            table::info(opcode).route,
            table::CommandRoute::ExplicitInterpreter,
            "opcode {opcode:#04x}"
        );
    }
}

#[test]
fn the_pad_base_reproduces_its_two_tests() {
    let held = pad::bit::DOWN;
    let none = pad::evaluate(0x0002_00f0, 0, held, 0, false, false, false);
    assert!(!none.result, "the edge word is empty, so no direction");
    assert!(none.edge_word);
    assert!(!none.require_all);
    let pressed = pad::evaluate(0x0002_00f0, 0, held, pad::bit::DOWN, false, false, false);
    assert!(pressed.result);
    assert_eq!(pressed.right, 0x00f0);

    let held_only = pad::evaluate(0x0000_00f0, 0, pad::bit::DOWN, 0, false, false, false);
    assert!(held_only.result);

    let all = pad::evaluate(0x0003_00f0, 0, 0, pad::bit::DOWN, false, false, false);
    assert!(!all.result);
    let all_set = pad::evaluate(0x0003_00f0, 0, 0, 0x00f0, false, false, false);
    assert!(all_set.result);
}

/// The logical-button table, the two config flags and the fade mask.
#[test]
fn the_logical_button_table_and_its_two_config_flags() {
    assert_eq!(pad::BUTTON_TABLE[0], pad::bit::CROSS);
    assert_eq!(pad::BUTTON_TABLE[1], pad::bit::CIRCLE);
    assert_eq!(pad::BUTTON_TABLE[2], pad::bit::CIRCLE);
    assert_eq!(pad::BUTTON_TABLE[3], pad::bit::CROSS);
    assert_eq!(pad::BUTTON_TABLE[4], pad::bit::SELECT);
    assert_eq!(pad::BUTTON_TABLE[8], 0x0003);
    for index in [6usize, 7, 14, 15] {
        assert_eq!(pad::BUTTON_TABLE[index], 0xFFFF);
    }

    let with = pad::evaluate(0, 0x0000_0004, pad::bit::CIRCLE, 0, false, false, false);
    assert!(with.result);
    let without = pad::evaluate(0, 0x0000_0004, pad::bit::CIRCLE, 0, true, false, false);
    assert!(!without.result);

    assert!(pad::evaluate(0, 0x0000_0008, pad::bit::CROSS, 0, false, false, false).result);
    assert!(!pad::evaluate(0, 0x0000_0008, pad::bit::CROSS, 0, false, true, false).result);

    assert!(pad::evaluate(0x0000_2000, 0, pad::bit::CIRCLE, 0, false, false, false).result);
    assert!(!pad::evaluate(0x0000_2000, 0, pad::bit::CIRCLE, 0, false, false, true).result);
    assert!(pad::evaluate(0x0000_0040, 0, pad::bit::DOWN, 0, false, false, true).result);
    assert_eq!(pad::FADE_MASK, 0xFFFF_0FFF);
}

/// The headless stand-in walks the cursor and commits exactly once.
#[test]
fn the_pad_policy_walks_then_commits() {
    let mut state = pad::PadState::default();
    // `None` is the console: it never presses.
    for _ in 0..100 {
        state.begin_run();
        state.apply_policy(None, 3);
        assert_eq!(state.held, 0);
    }
    assert_eq!(state.policy_presses, 0);
    let mut state = pad::PadState::default();
    let mut presses = Vec::new();
    for _ in 0..40 {
        state.begin_run();
        state.apply_policy(Some(2), 3);
        if state.held != 0 {
            presses.push(state.held);
        }
    }

    assert_eq!(
        presses,
        vec![
            pad::bit::DOWN,
            pad::bit::DOWN,
            pad::bit::DOWN,
            pad::bit::CROSS
        ]
    );
    assert_eq!(state.policy_rows_walked, 3);
    assert!(state.policy_committed);
    assert_eq!(state.policy_presses, 4);
    assert_eq!(state.inputs, 0);
}

#[test]
fn the_policy_commits_with_the_button_the_script_polls_for() {
    let mut state = pad::PadState::default();
    let mut presses = Vec::new();
    for _ in 0..40 {
        state.begin_run();
        state.apply_policy(Some(2), 1);

        state.observe(&pad::evaluate(
            0x0002_00F0,
            0,
            state.held,
            state.edge,
            false,
            false,
            false,
        ));
        state.observe(&pad::evaluate(
            0x0002_2000,
            0,
            state.held,
            state.edge,
            false,
            false,
            false,
        ));
        if state.held != 0 {
            presses.push(state.held);
        }
    }
    assert_eq!(presses, vec![pad::bit::DOWN, pad::bit::CIRCLE]);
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

/// The chooser's two operands, answered by the handler itself: only circle
/// commits it, and the cross the window family confirms with does nothing —
/// which is the whole of the "Enter does nothing" report.
#[test]
fn only_circle_answers_the_chooser_and_cross_does_not() {
    let commit = |edge: u16| pad::evaluate(0x0002_2000, 0, edge, edge, false, false, false).result;
    assert!(commit(pad::bit::CIRCLE));
    assert!(!commit(pad::bit::CROSS));
    let step = |edge: u16| pad::evaluate(0x0002_00F0, 0, edge, edge, false, false, false).result;
    assert!(step(pad::bit::DOWN));
    assert!(step(pad::bit::UP));
    assert!(!step(pad::bit::CIRCLE));
}

#[test]
fn command_19_walks_its_operands_the_way_the_handler_does() {
    use lycoris_engine::inventory::{Command19Mode, decode_command_19};

    let add = decode_command_19(0, &[0x0002_0152], 7);
    assert_eq!(add.character_word, 7);
    assert_eq!(add.mode, Command19Mode::Add);
    assert_eq!(add.item_word, 0x152);
    assert_eq!(add.count_word, 2);
    assert!(!add.item_from_value && !add.count_from_value);
    assert_eq!(add.mark, 0);

    let explicit = decode_command_19(1, &[0x0000_0009, 0x0001_0143], 7);
    assert_eq!(explicit.character_word, 9);
    assert_eq!(explicit.item_word, 0x143);
    assert_eq!(explicit.count_word, 1);

    assert_eq!(
        decode_command_19(2, &[0], 0).mode,
        Command19Mode::Remove,
        "argument bit 1 is mode 1"
    );
    assert_eq!(decode_command_19(4, &[0], 0).mode, Command19Mode::Query);
    assert_eq!(decode_command_19(6, &[0], 0).mode, Command19Mode::Clear);

    let clear = decode_command_19(6, &[0xDEAD_BEEF], 3);
    assert_eq!(clear.item_word, 0);
    assert_eq!(clear.count_word, 0);

    let marked = decode_command_19(0x20, &[0x0001_0152, 0x0000_0001], 1);
    assert_eq!(marked.mark, 1);

    assert!(decode_command_19(0x40, &[0], 0).item_from_value);
    assert!(!decode_command_19(0x44, &[0], 0).item_from_value);
    assert!(decode_command_19(0x80, &[0], 0).count_from_value);
}

/// The four arms against a bank built by hand, and the result word each one
/// publishes to global event value 17.
#[test]
fn command_19_applies_its_four_arms() {
    use lycoris_engine::inventory::{
        COMMAND_19_RESULT_VALUE, Command19Mode, ItemInfo, PersonalInventory, apply_command_19,
        decode_command_19,
    };

    assert_eq!(COMMAND_19_RESULT_VALUE, 17, "0x454 = 0x410 + 4*17");

    let Some(table_bytes) = item_parameter_bytes() else {
        println!("skipped: no game source; set LYCORIS_GAME_PATH");
        return;
    };
    let table = ok(lycoris_formats::item_parameters::ItemParameters::parse(
        &table_bytes,
        1024,
    ));

    let empty = PersonalInventory {
        first: [ItemInfo([0; 4]); 10],
        second: [ItemInfo([0; 4]); 100],
    };

    let mut banks = empty.clone();
    let fields = decode_command_19(0, &[0x0001_0149], 1);
    let outcome = ok(apply_command_19(&mut banks, &table, fields, 0x149, 1));
    assert_eq!(outcome.result, 1);
    assert!(banks.entries().any(|entry| entry.item() == 0x149));
    assert_eq!(outcome.publish, None);

    let mut banks = empty.clone();
    let fields = decode_command_19(0x20, &[0x0001_0149, 0x0000_0001], 1);
    ok(apply_command_19(&mut banks, &table, fields, 0x149, 1));
    let marked = banks
        .entries()
        .find(|entry| entry.item() == 0x149)
        .map(|entry| entry.flags());
    assert_eq!(marked, Some(2));

    let fields = decode_command_19(2, &[0x0001_0149], 1);
    let outcome = ok(apply_command_19(&mut banks, &table, fields, 0x149, 1));
    assert_eq!(outcome.result, 1);
    assert!(!banks.entries().any(|entry| entry.item() == 0x149));

    let mut banks = empty.clone();
    let fields = decode_command_19(0, &[0x0001_0149], 1);
    ok(apply_command_19(&mut banks, &table, fields, 0x149, 1));
    let query = decode_command_19(4, &[0x0000_0021], 1);
    assert_eq!(query.mode, Command19Mode::Query);
    let outcome = ok(apply_command_19(&mut banks, &table, query, 33, 0));
    assert_eq!(outcome.result, 0);
    assert_eq!(outcome.publish, Some((33, 0x149)));
    let outcome = ok(apply_command_19(&mut banks, &table, query, 33, 9));
    assert_eq!(outcome.result, -2);
    assert_eq!(outcome.publish, Some((33, 0)));

    let clear = decode_command_19(6, &[], 1);
    let outcome = ok(apply_command_19(&mut banks, &table, clear, 0, 0));
    assert_eq!(outcome.result, 0);
    assert_eq!(banks.entries().count(), 0);
}

#[test]
fn sub_mode_one_prints_wide_text() {
    let bytes = debug_text::number_to_wide_text(2000, 6);
    assert_eq!(
        bytes,
        vec![
            0x81, 0x40, 0x81, 0x40, 0x82, 0x51, 0x82, 0x4f, 0x82, 0x4f, 0x82, 0x4f
        ],
        "'0' is 82 4F (byte + 31) and the pad ' ' is 81 40"
    );
    let codes = debug_text::glyph_codes(&bytes);
    assert_eq!(codes.len(), 6, "six wide characters, one code each");
    assert_eq!(codes[0], lycoris_formats::font::SJIS_IDEOGRAPHIC_SPACE);
    assert_eq!(
        debug_text::number_to_wide_text(u32::MAX, 1).len() % 2,
        0,
        "every widened byte is a pair"
    );
}

// ---------------------------------------------------------------------------
// The console savestate
// ---------------------------------------------------------------------------

const GP_TEXT_MESSAGE: usize = 0x003B_2CD0;

const GP_CHARA_MANAGER: usize = 0x003B_2CF8;

const PERSON_STRIDE: usize = 880;

fn fixture_memory() -> std::io::Result<Vec<u8>> {
    crate::common::references::read("command-ui/eeMemory.bin")
}

fn game_source() -> Option<Box<dyn lycoris_formats::source::AssetSource>> {
    let path = std::path::PathBuf::from(std::env::var_os("LYCORIS_GAME_PATH")?);
    if !path.exists() {
        return None;
    }
    lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT).ok()
}

/// Disc file 23, the item parameter table, decoded the way
/// `SessionInitializer::load` decodes it: one SLZ block of
/// `ITEM_PARAMETER_BYTES`.
fn item_parameter_bytes() -> Option<Vec<u8>> {
    let source = game_source()?;
    let disk = lycoris_core::DiskIndex(23);
    let size = source.size(disk).ok()?;
    let bytes = source.read_range(disk, 0, size).ok()?;
    let mut blocks = lycoris_formats::slz::decode_chain(
        &bytes,
        lycoris_engine::game_state::ITEM_PARAMETER_BYTES,
        1,
    )
    .ok()?;
    (blocks.len() == 1).then(|| blocks.remove(0))
}

fn word_at(memory: &[u8], address: usize) -> Option<u32> {
    let address = address & 0x1FF_FFFF;
    let bytes = memory.get(address..address + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}
fn half_at(memory: &[u8], address: usize) -> Option<i16> {
    let address = address & 0x1FF_FFFF;
    let bytes = memory.get(address..address + 2)?;
    Some(i16::from_le_bytes([bytes[0], bytes[1]]))
}
fn byte_at(memory: &[u8], address: usize) -> Option<u8> {
    memory.get(address & 0x1FF_FFFF).copied()
}

/// The console's own `_MES_DATA` slots for 516/1's armour chooser: the
/// template the pair wrote, and the seven printed rows.
///
/// Every field is one this port's [`debug_text`] transcription names, so a
/// disagreement points at an instruction and not at a picture.
#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_console_holds_seven_id_250_rows_at_the_transcribed_slots() {
    let memory = ok(fixture_memory());
    let Some(text_message) = word_at(&memory, GP_TEXT_MESSAGE) else {
        println!("skipped: [{GP_TEXT_MESSAGE:#x}] is outside the dump");
        return;
    };
    let slot = |index: usize| word_at(&memory, text_message as usize + 4 * index).unwrap_or(0);

    let template = slot(0) as usize;
    assert_eq!(
        word_at(&memory, template),
        Some(0x8080_8080),
        "+0x00 colour"
    );
    assert_eq!(
        word_at(&memory, template + 0x04),
        Some(debug_text::OUTPUT_WORD_04),
        "+0x04, Command_8f's prologue constant (0x002F852C)"
    );
    assert_eq!(word_at(&memory, template + 0x08), Some(0), "+0x08 priority");
    assert_eq!(
        byte_at(&memory, template + 0x0C),
        Some(debug_text::OUTPUT_FONT_PAGE),
        "+0x0C, the font page (0x002F8514)"
    );
    assert_eq!(
        byte_at(&memory, template + 0x0D),
        Some(debug_text::TEXT_ID),
        "+0x0D = 250 (0x002F851C)"
    );
    assert_eq!(
        byte_at(&memory, template + 0x0E),
        Some(1),
        "+0x0E = 1, Command_8e's own byte (0x002F866C)"
    );
    assert_eq!(byte_at(&memory, template + 0x0F), Some(0), "+0x0F = 0");
    for offset in [0x10usize, 0x12] {
        assert_eq!(
            half_at(&memory, template + offset),
            Some(debug_text::OUTPUT_GLYPH_DIMENSION as i16),
            "+{offset:#04x} = 4096, a 32x32 glyph box"
        );
    }
    assert_eq!(
        (
            half_at(&memory, template + 0x14),
            half_at(&memory, template + 0x16)
        ),
        (Some(-160), Some(160)),
        "+0x14/+0x16, the pen the last Command_8e wrote"
    );
    assert_eq!(
        (
            half_at(&memory, template + 0x18),
            half_at(&memory, template + 0x1A)
        ),
        (Some(-160), Some(160)),
        "+0x18/+0x1A, the origin opcode 0x8E writes with the pen"
    );
    assert_eq!(
        word_at(&memory, template + 0x30),
        Some(0),
        "+0x30, no dialogue state"
    );

    let expected: [(i16, u32, i16); 7] = [
        (-80, 0x8000_8080, 120),
        (-40, 0x8080_8080, 111),
        (0, 0x8080_8080, 145),
        (40, 0x8080_8080, 120),
        (80, 0x8080_8080, 201),
        (120, 0x8080_8080, 175),
        (160, 0x8080_8080, 257),
    ];
    for (index, (y, colour, width)) in expected.into_iter().enumerate() {
        let row = slot(index + 1) as usize;
        assert_ne!(row, 0, "slot {} is allocated", index + 1);
        assert_eq!(
            half_at(&memory, row + 0x18),
            Some(-160),
            "row {index} origin x"
        );
        assert_eq!(
            half_at(&memory, row + 0x1A),
            Some(y),
            "row {index} origin y"
        );
        assert_eq!(word_at(&memory, row), Some(colour), "row {index} colour");
        assert_eq!(
            byte_at(&memory, row + 0x0D),
            Some(debug_text::TEXT_ID),
            "row {index} carries id 250"
        );
        assert_eq!(
            half_at(&memory, row + 0x1C),
            Some(width),
            "row {index} width, +0x1C"
        );
        assert_eq!(
            half_at(&memory, row + 0x1E),
            Some(32),
            "row {index} height is the 32-unit glyph box"
        );
    }

    assert_eq!(
        expected
            .iter()
            .filter(|(_, colour, _)| *colour == 0x8000_8080)
            .count(),
        1
    );
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_font_files_own_tables_reproduce_the_consoles_line_widths() {
    use lycoris_formats::font::{self, Font, Limits};

    let memory = ok(fixture_memory());
    let Some(source) = game_source() else {
        println!("skipped: LYCORIS_GAME_PATH is not set or does not exist");
        return;
    };
    let font = ok(Font::load(
        source.as_ref(),
        lycoris_core::GameBuild::Usa,
        &Limits::default(),
    ));

    const ROWS: [&str; 7] = [
        "82bb82cc82dc82dc",
        "82c482c382ad82e8",
        "838d837b8358815b8363",
        "836e836e834c834d",
        "83418375835c838a8385815b8367",
        "83668382839383818343838b",
        "83948340838a83418393836783818343838b",
    ];
    let Some(text_message) = word_at(&memory, GP_TEXT_MESSAGE) else {
        return;
    };
    let dimension = debug_text::OUTPUT_GLYPH_DIMENSION;
    let box_width = font::glyph_box([dimension, dimension])[0];
    for (index, hex) in ROWS.into_iter().enumerate() {
        let bytes: Vec<u8> = (0..hex.len() / 2)
            .filter_map(|byte| u8::from_str_radix(&hex[byte * 2..byte * 2 + 2], 16).ok())
            .collect();
        assert_eq!(bytes.len(), hex.len() / 2, "row {index} is valid hex");
        let mut width = 0u32;
        for code in debug_text::glyph_codes(&bytes) {
            if code == font::SJIS_IDEOGRAPHIC_SPACE {
                width += box_width;
                continue;
            }
            let Some(word) = font.glyph_for_shift_jis(code) else {
                panic!("row {index}: {code:#06x} is in neither Shift-JIS table of disc file 26");
            };
            let Some(slot) = font::glyph_page_slot(word, debug_text::OUTPUT_FONT_PAGE) else {
                panic!("row {index}: glyph word {word:#06x} has no tile slot");
            };
            width += font.advance(dimension, slot.page, slot.half, slot.index);
        }
        let row = word_at(&memory, text_message as usize + 4 * (index + 1)).unwrap_or(0) as usize;
        assert_eq!(
            i16::try_from(width).ok(),
            half_at(&memory, row + 0x1C),
            "row {index}: the font file's advances must total the console's own _MES_DATA+0x1C"
        );
    }
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_consoles_jack_record_is_the_blocks_own_setup() {
    let memory = ok(fixture_memory());
    let Some(manager) = word_at(&memory, GP_CHARA_MANAGER) else {
        return;
    };
    let Some(people) = word_at(&memory, manager as usize + 0x54) else {
        return;
    };
    let Some(array) = word_at(&memory, people as usize + 0x20) else {
        return;
    };
    let record = array as usize + PERSON_STRIDE + 0x0C;

    let bank = |base: usize, capacity: usize| {
        let mut rows = Vec::new();
        for index in 0..capacity {
            let entry = record + base + 4 * index;
            let item = half_at(&memory, entry).unwrap_or(0) as u16;
            if item == 0 {
                break;
            }
            rows.push((
                item,
                byte_at(&memory, entry + 2).unwrap_or(0),
                byte_at(&memory, entry + 3).unwrap_or(0),
            ));
        }
        rows
    };
    assert_eq!(
        bank(0x84, lycoris_engine::inventory::SPECIAL_BANK_CAPACITY),
        vec![(2, 1, 0), (7, 1, 0)],
        "the ten-entry bank at CPersonalData+0x84"
    );
    assert_eq!(
        bank(0xAC, lycoris_engine::inventory::NORMAL_BANK_CAPACITY),
        vec![
            (823, 2, 0),
            (832, 1, 0),
            (866, 8, 0),
            (867, 8, 0),
            (81, 1, 0),
            (338, 1, 0),
            (584, 1, 0),
            (586, 1, 0),
            (320, 1, 1),
            (324, 1, 0),
            (323, 1, 0),
            (127, 1, 1),
            (90, 1, 0),
            (102, 1, 0),
            (160, 1, 0),
            (617, 1, 1),
            (824, 10, 0),
            (825, 5, 0),
            (827, 5, 0),
            (829, 5, 0),
            (856, 3, 0),
            (861, 3, 0),
            (864, 3, 0),
        ],
        "the hundred-entry bank at CPersonalData+0xAC, item / quantity / flags"
    );

    assert_eq!(byte_at(&memory, record + 0x77), Some(7), "+0x77");

    assert_eq!(word_at(&memory, record + 0x5C), Some(2000), "+0x5C Money");
}
