use crate::common;

use lycoris_core::{DiagnosticEvent, GameBuild};
use lycoris_engine::{
    command_14::{
        ANGLE_SLOT_OFFSET, CHARACTER_CODES, Command14, Command14State, FLOAT_SLOT_OFFSET, Gap,
        GapReason, ITEM_CODES, Operand, Operator, Role, SYSTEM_CODES, run,
    },
    commands::request::EngineRequest,
    event_values::{EventValues, ScriptValues},
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost},
    rng::EngineRandom,
};
use lycoris_formats::evd::Instruction;
use std::{io, sync::Arc};

fn instruction(words: [u32; 3]) -> Vec<u8> {
    words.into_iter().flat_map(u32::to_le_bytes).collect()
}

struct Fixture {
    flags: EventFlags,
    values: EventValues,
    locals: ScriptValues,
    float_slot: [u32; 4],
    angle_slot: [u32; 4],
    draws: u32,
}

impl Fixture {
    fn new() -> Self {
        Self {
            flags: EventFlags::from_words([0; 256]),
            values: EventValues { global: [0; 256] },
            locals: ScriptValues {
                local: [0; 10],
                mode: 0,
            },
            float_slot: [0; 4],
            angle_slot: [0; 4],
            draws: 0,
        }
    }

    /// Decode and run one command through the whole handler, with no
    /// abstraction resolver (kind 2/4 numbers stay as authored).
    fn eval(&mut self, words: [u32; 3]) -> io::Result<lycoris_engine::command_14::Outcome> {
        let bytes = instruction(words);
        let decoded = Command14::decode(&Instruction {
            offset: 0,
            header: 0x0314,
            operands: &bytes,
        })?;
        let draws = &mut self.draws;
        let mut state = Command14State {
            flags: &mut self.flags,
            values: &mut self.values,
            locals: &mut self.locals,
            float_slot: &mut self.float_slot,
            angle_slot: &mut self.angle_slot,
        };
        run(
            decoded.operator(),
            decoded.destination_read(),
            decoded.destination_store(),
            decoded.source(),
            &mut state,
            || {
                *draws += 1;
                Ok(0x1234_5678 + *draws)
            },
        )
    }
}

/// `control | destination_kind << 4 | source_kind << 8`.
const fn control(operator: u32, destination: u32, source: u32) -> u32 {
    operator | (destination << 4) | (source << 8)
}

fn only_gap(outcome: &lycoris_engine::command_14::Outcome) -> io::Result<Gap> {
    match outcome.gaps.as_slice() {
        [gap] => Ok(*gap),
        gaps => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("expected exactly one gap, got {}", gaps.len()),
        )),
    }
}

#[test]
fn control_word_splits_into_operator_and_two_four_bit_kinds() -> io::Result<()> {
    let bytes = instruction([0xdead_b5e7 & 0xfff, 0x1111_2222, 0x3333_4444]);
    let decoded = Command14::decode(&Instruction {
        offset: 0,
        header: 0x0314,
        operands: &bytes,
    })?;
    assert_eq!(decoded.control & 7, decoded.control & 7);
    let decoded = Command14::decode(&Instruction {
        offset: 0,
        header: 0x0314,
        operands: &instruction([control(5, 3, 15), 7, 9]),
    })?;
    assert_eq!(decoded.operator(), Operator::Remainder);
    assert_eq!(decoded.destination_kind(), 3);
    assert_eq!(decoded.source_kind(), 15);
    assert_eq!(decoded.destination_word, 7);
    assert_eq!(decoded.source_word, 9);
    // A non-0x14 opcode is a caller error, not a decode error.
    assert!(
        Command14::decode(&Instruction {
            offset: 0,
            header: 0x0315,
            operands: &instruction([0, 0, 0]),
        })
        .is_err()
    );
    Ok(())
}

#[test]
fn the_eight_operators_match_their_control_bits_and_widths() -> io::Result<()> {
    for (control_bits, operator) in [
        (0u32, Operator::Assign),
        (1, Operator::Add),
        (2, Operator::Subtract),
        (3, Operator::Multiply),
        (4, Operator::Divide),
        (5, Operator::Remainder),
        (6, Operator::And),
        (7, Operator::Or),
    ] {
        assert_eq!(Operator::from_control(control_bits), operator);
        assert_eq!(operator.uses_left(), control_bits != 0);
    }

    assert_eq!(Operator::Add.apply(u32::MAX, 1), 0);
    assert_eq!(Operator::Subtract.apply(0, 1), u32::MAX);
    assert_eq!(Operator::Multiply.apply(0x8000_0000, 2), 0);
    assert_eq!(Operator::Multiply.apply(0xffff_ffff, 0xffff_ffff), 1);
    assert_eq!(Operator::Divide.apply(0x8000_0000, u32::MAX), 0x8000_0000);
    assert_eq!(Operator::Remainder.apply(0x8000_0000, u32::MAX), 0);
    assert_eq!(Operator::Divide.apply((-7i32) as u32, 2), (-3i32) as u32);
    assert_eq!(
        Operator::Remainder.apply((-7i32) as u32, 2),
        (-1i32) as u32,
        "the remainder keeps the sign of the dividend"
    );
    assert_eq!(
        Operator::Divide.apply(5, 0),
        0,
        "division by zero returns zero"
    );
    assert_eq!(
        Operator::Remainder.apply(5, 0),
        0,
        "remainder by zero returns zero"
    );
    Ok(())
}

#[test]
fn config_flag_runs_pack_and_unpack_with_a_five_bit_shift() -> io::Result<()> {
    let mut fixture = Fixture::new();
    assert_eq!(
        Operand::decode_source(0, 0x0007_0040),
        Operand::ConfigFlags {
            first: 0x40,
            count: 8
        }
    );
    // Store 0b1011 into flags 64..67 from an immediate, then read it back.
    fixture.eval([control(0, 0, 15), 0x0003_0040, 0b1011])?;
    assert!(fixture.flags.get(64) && fixture.flags.get(65));
    assert!(!fixture.flags.get(66) && fixture.flags.get(67));
    let outcome = fixture.eval([control(0, 1, 0), 5, 0x0003_0040])?;
    assert_eq!(outcome.right, 0b1011);
    assert_eq!(fixture.values.global[5], 0b1011);
    // A 33-flag run: flag 96 lands on bit 0, and so does flag 128.
    fixture.flags.set(96, true);
    fixture.flags.set(128, true);
    let outcome = fixture.eval([control(0, 1, 0), 6, 0x0020_0060])?;
    assert_eq!(outcome.right, 1, "bit 32 wrapped onto bit 0");
    Ok(())
}

#[test]
fn event_values_use_the_low_halfword_and_draw_before_the_source() -> io::Result<()> {
    let mut fixture = Fixture::new();
    assert_eq!(
        Operand::decode_source(1, 0xabcd_0037),
        Operand::EventValue { id: 0x37 }
    );
    // Destination = event value 0 (drawing), source = event value 0 as well:
    // the destination read must be the first draw.
    let outcome = fixture.eval([control(1, 1, 1), 0, 0])?;
    assert_eq!(fixture.draws, 2, "both operands read value 0");
    assert_eq!(outcome.left, 0, "the pre-draw word is returned");
    assert_eq!(
        outcome.right,
        (0x1234_5678u32 + 1) & 0x7fff_ffff,
        "the source sees the destination's draw"
    );
    // Locals: 1000-1009 are the slot's own words.
    fixture.locals.local[4] = 41;
    fixture.eval([control(1, 1, 1), 1004, 1004])?;
    assert_eq!(fixture.locals.local[4], 82);
    Ok(())
}

#[test]
fn immediates_read_the_whole_word_and_never_store() -> io::Result<()> {
    let mut fixture = Fixture::new();
    assert_eq!(
        Operand::decode_source(15, 0xdead_beef),
        Operand::Immediate { value: 0xdead_beef }
    );
    assert_eq!(
        Operand::decode_destination(15, 0xdead_beef),
        Operand::NoStore { kind: 15 }
    );
    let outcome = fixture.eval([control(0, 15, 15), 0x1111_2222, 0xdead_beef])?;
    assert_eq!(outcome.result, 0xdead_beef);
    assert!(!outcome.stored);
    assert!(outcome.gaps.is_empty(), "the engine writes nothing here");
    Ok(())
}

#[test]
fn kinds_six_to_fourteen_have_no_arm_in_either_ladder() -> io::Result<()> {
    for kind in 6u8..=14 {
        assert_eq!(Operand::decode_source(kind, 7), Operand::Undefined { kind });
        assert_eq!(
            Operand::decode_destination(kind, 7),
            Operand::NoStore { kind }
        );
        let mut fixture = Fixture::new();
        // As a source: one gap, zero value, no store.
        let outcome = fixture.eval([control(0, 1, u32::from(kind)), 9, 0])?;
        let gap = only_gap(&outcome)?;
        assert_eq!(gap.reason, GapReason::UndefinedRead);
        assert_eq!(gap.role, Role::Source);
        assert_eq!(fixture.values.global[9], 0, "no invented value is stored");
        // As a destination: the engine writes nothing and says nothing.
        let outcome = fixture.eval([control(0, u32::from(kind), 15), 9, 42])?;
        assert!(outcome.gaps.is_empty());
        assert!(!outcome.stored);
        assert_eq!(outcome.result, 42);
    }
    Ok(())
}

#[test]
fn script_slot_words_convert_through_the_fpu() -> io::Result<()> {
    assert_eq!(FLOAT_SLOT_OFFSET, 0x60);
    assert_eq!(ANGLE_SLOT_OFFSET, 0x70);
    assert_eq!(
        Operand::decode_destination(5, 0x0200_03f3),
        Operand::ScriptSlotWord {
            selector: 1011,
            index: 2
        }
    );
    let mut fixture = Fixture::new();
    // 1011, index 2, value -5: `mtc1` + `cvt.s.w` is a *signed* conversion.
    let outcome = fixture.eval([control(0, 5, 15), 0x0200_03f3, (-5i32) as u32])?;
    assert!(outcome.stored);
    assert_eq!(f32::from_bits(fixture.float_slot[2]), -5.0);
    // 1013, index 0, value 180 -> pi radians.
    fixture.eval([control(0, 5, 15), 0x0000_03f5, 180])?;
    assert_eq!(f32::from_bits(fixture.angle_slot[0]), std::f32::consts::PI);
    fixture.eval([control(0, 5, 15), 0x0100_03f5, (-90i32) as u32])?;
    assert_eq!(
        f32::from_bits(fixture.angle_slot[1]),
        (-90.0f32 * std::f32::consts::PI) / 180.0
    );

    let outcome = fixture.eval([control(0, 5, 15), 0x0000_03f4, 7])?;
    assert!(!outcome.stored);
    assert!(outcome.gaps.is_empty());
    // Index 4 with selector 1011 lands at +0x70 — the angle quadword, because
    // the engine has no bound check and the two quadwords are adjacent.
    fixture.eval([control(0, 5, 15), 0x0400_03f3, 3])?;
    assert_eq!(f32::from_bits(fixture.angle_slot[0]), 3.0);
    // Index 8 leaves the two quadwords entirely; that is recorded, not written.
    let outcome = fixture.eval([control(0, 5, 15), 0x0800_03f3, 3])?;
    let gap = only_gap(&outcome)?;
    assert_eq!(gap.reason, GapReason::OutsideSlotWords);
    assert_eq!(gap.value, Some(3));
    Ok(())
}

#[test]
fn parameter_table_bounds_are_engine_facts_not_gaps() -> io::Result<()> {
    assert_eq!(CHARACTER_CODES, 75);
    assert_eq!(SYSTEM_CODES, 14);
    assert_eq!(ITEM_CODES, 7);
    assert_eq!(
        Operand::decode_source(2, 0x4a7b_1f40),
        Operand::CharacterParameter {
            character: 0x1f40,
            variant: 0x7b,
            code: 0x4a
        }
    );
    assert_eq!(
        Operand::decode_source(3, 0x1234_000d),
        Operand::SystemParameter { code: 0xd }
    );
    assert_eq!(
        Operand::decode_source(4, 0x0600_0064),
        Operand::ItemParameter { item: 100, code: 6 }
    );
    let mut fixture = Fixture::new();
    for (kind, word) in [
        (2u32, (CHARACTER_CODES << 24) | 1),
        (3, SYSTEM_CODES),
        (4, (ITEM_CODES << 24) | 1),
    ] {
        // Read: zero, no gap.
        let outcome = fixture.eval([control(0, 1, kind), 11, word])?;
        assert!(outcome.gaps.is_empty(), "kind {kind} out-of-range read");
        assert_eq!(outcome.right, 0);
        assert_eq!(fixture.values.global[11], 0);
        // Store: skipped, no gap.
        let outcome = fixture.eval([control(0, kind, 15), word, 77])?;
        assert!(outcome.gaps.is_empty(), "kind {kind} out-of-range store");
        assert!(!outcome.stored);
    }
    Ok(())
}

#[test]
fn the_pure_parameter_leaves_execute() -> io::Result<()> {
    let mut fixture = Fixture::new();
    for (kind, word, expected) in [
        (2u32, 0x1501_00c8_u32, 0u32),
        (2, 0x1a01_00c8, (1 << 16) | 200),
        (3, 2, 305),
        (4, 0x0600_0064, 100),
    ] {
        let outcome = fixture.eval([control(0, 1, kind), 20, word])?;
        assert!(
            outcome.gaps.is_empty(),
            "kind {kind} selector leaf must not report"
        );
        assert_eq!(outcome.right, expected);
        assert_eq!(fixture.values.global[20], expected);
        // The same selector as a destination writes nothing, silently.
        let outcome = fixture.eval([control(0, kind, 15), word, 9])?;
        assert!(outcome.gaps.is_empty(), "kind {kind} leaf store");
        assert!(!outcome.stored);
    }
    Ok(())
}

/// An in-range parameter-table selector is a real host request. The read side
/// suppresses the store; the store side records the exact value.
#[test]
fn in_range_parameter_selectors_are_recorded_with_their_state() -> io::Result<()> {
    let mut fixture = Fixture::new();
    fixture.values.global[3] = 0xaaaa;

    let outcome = fixture.eval([control(0, 1, 2), 3, 0x1101_00c8])?;
    let gap = only_gap(&outcome)?;
    assert_eq!(gap.role, Role::Source);
    assert_eq!(gap.reason, GapReason::Unowned);
    assert_eq!(gap.value, None);
    assert_eq!(
        fixture.values.global[3], 0xaaaa,
        "an unowned read must not overwrite the destination"
    );
    // Native item getters and system selector 6 have inert store arms.
    for input in [
        [control(0, 4, 15), 0x0200_0005, 123],
        [control(0, 3, 15), 6, 1],
    ] {
        let outcome = fixture.eval(input)?;
        assert!(outcome.gaps.is_empty());
        assert!(!outcome.stored);
    }
    Ok(())
}

#[test]
fn assign_does_not_report_the_destination_pre_read() -> io::Result<()> {
    let mut fixture = Fixture::new();
    // Assign into an unowned destination: one gap, for the store only.
    let outcome = fixture.eval([control(0, 2, 15), 0x1100_00c8, 5])?;
    let gap = only_gap(&outcome)?;
    assert_eq!(gap.role, Role::Destination);
    assert_eq!(gap.value, Some(5));
    // Add into the same destination: the pre-read is used, so it is reported
    // and the store is suppressed.
    let outcome = fixture.eval([control(1, 2, 15), 0x1100_00c8, 5])?;
    let gap = only_gap(&outcome)?;
    assert_eq!(gap.role, Role::Destination);
    assert_eq!(gap.value, None);
    assert!(!outcome.stored);
    Ok(())
}

#[test]
fn read_kind_five_is_a_stand_position() -> io::Result<()> {
    assert_eq!(
        Operand::decode_source(5, 0x0200_0141),
        Operand::StandPosition {
            position: 321,
            component: 2
        }
    );
    let mut fixture = Fixture::new();
    let outcome = fixture.eval([control(0, 1, 5), 1, 0x0200_0141])?;
    let gap = only_gap(&outcome)?;
    assert_eq!(gap.reason, GapReason::Unowned);
    Ok(())
}

// ---------------------------------------------------------------------------
// Through the interpreter.

use common::evd;

use common::header;

#[derive(Default)]
struct Host {
    payloads: Vec<Arc<[u8]>>,
    diagnostics: Vec<DiagnosticEvent>,
}

impl ScriptHost for Host {
    fn accuracy_policy(&self) -> lycoris_engine::accuracy::AccuracyPolicy {
        lycoris_engine::accuracy::AccuracyPolicy::Preview
    }
    fn script_address(
        &mut self,
        _mode: u8,
        _script: u32,
        _character: u16,
        _variant: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(if self.payloads.is_empty() {
            None
        } else {
            Some(self.payloads.remove(0))
        })
    }
    fn load_script_file(&mut self, _id: i32) -> io::Result<()> {
        Ok(())
    }
    fn request(&mut self, _request: EngineRequest) -> io::Result<()> {
        Ok(())
    }
    fn diagnostic(&mut self, event: DiagnosticEvent) {
        self.diagnostics.push(event);
    }
}

fn run_script(words: &[u32]) -> io::Result<(Interpreter, Host)> {
    let mut host = Host::default();
    let payload = evd(words);
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    interpreter.context.build = GameBuild::Debug;

    host.payloads.push(Arc::from(payload.as_slice()));
    interpreter.set_script_number(&mut host, 1, 42, 0, 0, 0.0)?;
    interpreter.run(&mut host)?;
    Ok((interpreter, host))
}

/// The interpreter owns `SCR_DATA+0x60`/`+0x70`, so store kind 5 executes for
/// real and reports nothing.
#[test]
fn the_interpreter_executes_the_script_slot_store() -> io::Result<()> {
    let (interpreter, host) = run_script(&[
        0,
        0,
        // 1013 index 0 <- 90, i.e. pi/2 radians into SCR_DATA+0x70.
        header(0x14, 3, 0, true),
        control(0, 5, 15),
        0x0000_03f5,
        90,
        header(0xff, 0, 0, false),
    ])?;
    let slot = interpreter
        .slot(0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "slot 0"))?;
    assert_eq!(
        f32::from_bits(slot.angle_slot[0]),
        std::f32::consts::PI / 2.0
    );
    assert!(
        host.diagnostics.is_empty(),
        "an executed kind reports nothing: {:?}",
        host.diagnostics
            .iter()
            .map(|event| event.code.as_str())
            .collect::<Vec<_>>()
    );
    let counts = interpreter.command_14_counts();
    assert_eq!(counts.destination[5], 1);
    assert_eq!(counts.source[15], 1);
    assert_eq!(counts.stored, 1);
    assert_eq!(counts.gapped, 0);
    Ok(())
}

/// An unowned kind advances the command inertly and reports exactly once,
/// with the table, the selector and the resolved operands in the text.
#[test]
fn an_unowned_kind_reports_the_table_and_the_selector() -> io::Result<()> {
    let (interpreter, host) = run_script(&[
        0,
        0,
        header(0x14, 3, 0, true),
        control(0, 1, 2),
        3,
        0x1101_00c8,
        header(0xff, 0, 0, false),
    ])?;
    let [event] = host.diagnostics.as_slice() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("expected one diagnostic, got {}", host.diagnostics.len()),
        ));
    };
    assert_eq!(event.code, "script.command.submode_unimplemented");
    assert_eq!(event.opcode, Some(0x14));
    for needle in [
        "code017",
        "entry 17",
        "character 200",
        "variant 1",
        "the read yielded zero and the store was skipped",
    ] {
        assert!(
            event.message.contains(needle),
            "diagnostic must name {needle}: {}",
            event.message
        );
    }
    let counts = interpreter.command_14_counts();
    assert_eq!(counts.source[2], 1);
    assert_eq!(counts.gapped, 1);
    assert_eq!(counts.stored, 0);
    Ok(())
}
