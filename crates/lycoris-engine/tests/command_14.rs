use crate::common;

use lycoris_core::{DiagnosticEvent, GameBuild};
use lycoris_engine::{
    command_14::{Command14, Command14State, Gap, GapReason, Operand, Operator, Role, run},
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

/// USA Command_14 2CC468..2CC4A8: a kind-5 read is cvt.w.s of one word of the
/// vector GetAbstractionStandPosNumber writes; 1011 is the caller's +0x60.
#[test]
fn a_stand_read_takes_one_word_of_the_written_vector() -> io::Result<()> {
    let (interpreter, _) = run_script(&[
        0,
        0,
        // 1011 index 1 <- 7, i.e. SCR_DATA+0x64 = 7.0.
        header(0x14, 3, 0, true),
        control(0, 5, 15),
        0x0100_03f3,
        7,
        // Event value 3 <- kind 5 (1011, component 1).
        header(0x14, 3, 0, true),
        control(0, 1, 5),
        3,
        0x0100_03f3,
        header(0xff, 0, 0, false),
    ])?;
    assert_eq!(interpreter.values.global[3], 7);
    assert_eq!(interpreter.command_14_counts().gapped, 0);
    Ok(())
}
