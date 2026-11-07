use crate::{
    event_values::{EventValues, ScriptValues},
    flags::EventFlags,
};
use lycoris_formats::{evd::Instruction, reader::Reader};
use std::io;

pub const CHARACTER_CODES: u32 = 75;

pub const SYSTEM_CODES: u32 = 14;

pub const ITEM_CODES: u32 = 7;
/// `SCR_DATA+0x60`, the four words store kind 5 selector 1011 writes.
pub const FLOAT_SLOT_OFFSET: u32 = 0x60;
/// `SCR_DATA+0x70`, the four words store kind 5 selector 1013 writes.
pub const ANGLE_SLOT_OFFSET: u32 = 0x70;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Operator {
    Assign,

    Add,

    Subtract,

    Multiply,

    Divide,

    Remainder,

    And,

    Or,
}

impl Operator {
    pub const fn from_control(control: u32) -> Self {
        match control & 7 {
            0 => Self::Assign,
            1 => Self::Add,
            2 => Self::Subtract,
            3 => Self::Multiply,
            4 => Self::Divide,
            5 => Self::Remainder,
            6 => Self::And,
            _ => Self::Or,
        }
    }

    /// The arm address in the debug overlay.
    /// Whether the destination's pre-read value reaches the result.
    ///
    /// `Assign` overwrites `s0` with `a0`, so the destination read is a pure
    /// side effect there. That distinction is what keeps an unowned
    /// destination *read* from being reported when only the *store* matters.
    pub const fn uses_left(self) -> bool {
        !matches!(self, Self::Assign)
    }

    /// The arithmetic, at the engine's widths.
    pub fn apply(self, left: u32, right: u32) -> u32 {
        match self {
            Self::Assign => right,
            Self::Add => left.wrapping_add(right),
            Self::Subtract => left.wrapping_sub(right),
            Self::Multiply => left.wrapping_mul(right),
            Self::Divide => {
                if right == 0 {
                    0
                } else {
                    (left as i32).wrapping_div(right as i32) as u32
                }
            }
            Self::Remainder => {
                if right == 0 {
                    0
                } else {
                    (left as i32).wrapping_rem(right as i32) as u32
                }
            }
            Self::And => left & right,
            Self::Or => left | right,
        }
    }
}

/// Which of the two ladders decoded an operand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Role {
    /// The second operand word, read at `sp+0xF8` and stored back.
    Destination,
    /// The third operand word, read at `sp+0xFC`.
    Source,
}

impl Role {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Destination => "destination",
            Self::Source => "source",
        }
    }
}

/// One decoded operand, in the direction its ladder decoded it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Operand {
    ConfigFlags {
        first: u32,
        count: u32,
    },

    EventValue {
        id: u32,
    },

    CharacterParameter {
        character: u32,
        variant: u32,
        code: u32,
    },

    SystemParameter {
        code: u32,
    },

    ItemParameter {
        item: u32,
        code: u32,
    },

    StandPosition {
        position: u32,
        component: u32,
    },

    ScriptSlotWord {
        selector: u32,
        index: u32,
    },

    Immediate {
        value: u32,
    },
    /// Kinds 6-14 on the read ladder: no arm, so the engine reads the
    /// uninitialised stack word it would have written.
    Undefined {
        kind: u8,
    },
    /// Kinds 6-15 on the store switch: `sltiu at, v0, 6` skips the write.
    NoStore {
        kind: u8,
    },
}

impl Operand {
    pub const fn decode_source(kind: u8, word: u32) -> Self {
        match kind {
            0 => Self::ConfigFlags {
                first: word & 0xffff,
                count: ((word >> 16) & 0xff) + 1,
            },
            1 => Self::EventValue { id: word & 0xffff },
            2 => Self::CharacterParameter {
                character: word & 0xffff,
                variant: (word >> 16) & 0xff,
                code: word >> 24,
            },
            3 => Self::SystemParameter {
                code: word & 0xffff,
            },
            4 => Self::ItemParameter {
                item: word & 0xffff,
                code: word >> 24,
            },
            5 => Self::StandPosition {
                position: word & 0xffff,
                component: word >> 24,
            },
            15 => Self::Immediate { value: word },
            kind => Self::Undefined { kind },
        }
    }

    pub const fn decode_destination(kind: u8, word: u32) -> Self {
        match kind {
            0..=4 => Self::decode_source(kind, word),
            5 => Self::ScriptSlotWord {
                selector: word & 0xffff,
                index: word >> 24,
            },
            kind => Self::NoStore { kind },
        }
    }

    /// The handler address for this operand's arm, by role.
    /// The four-bit kind field this operand came from.
    pub const fn kind(&self) -> u8 {
        match self {
            Self::ConfigFlags { .. } => 0,
            Self::EventValue { .. } => 1,
            Self::CharacterParameter { .. } => 2,
            Self::SystemParameter { .. } => 3,
            Self::ItemParameter { .. } => 4,
            Self::StandPosition { .. } | Self::ScriptSlotWord { .. } => 5,
            Self::Immediate { .. } => 15,
            Self::Undefined { kind } | Self::NoStore { kind } => *kind,
        }
    }

    pub const fn with_character(self, resolved: u32, resolved_variant: u32) -> Self {
        match self {
            Self::CharacterParameter { code, .. } => Self::CharacterParameter {
                character: resolved,
                variant: resolved_variant,
                code,
            },
            other => other,
        }
    }

    pub const fn with_item(self, resolved: u32) -> Self {
        match self {
            Self::ItemParameter { code, .. } => Self::ItemParameter {
                item: resolved,
                code,
            },
            other => other,
        }
    }
}

/// Why an operand did not reach real state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GapReason {
    /// A parameter table the interpreter does not own.
    Unowned,
    /// Kinds 6-14 on the read ladder: the engine reads uninitialised stack.
    UndefinedRead,
    /// Store kind 5 with an index past `SCR_DATA+0x7C`. The engine has no
    /// bound check, so the write lands in the wait records at `+0x80` or
    /// beyond; this port refuses rather than corrupting a modelled field.
    OutsideSlotWords,
}

impl GapReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unowned => "unowned",
            Self::UndefinedRead => "undefined_read",
            Self::OutsideSlotWords => "outside_slot_words",
        }
    }
}

/// One operand this port decoded but could not execute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Gap {
    pub role: Role,
    pub operand: Operand,
    pub reason: GapReason,
    /// The value the engine would have handed the target, for a store gap.
    pub value: Option<u32>,
}

pub struct Command14State<'a> {
    pub flags: &'a mut EventFlags,
    pub values: &'a mut EventValues,
    /// `SCR_DATA+0x34` locals and the `+0x01` status byte.
    pub locals: &'a mut ScriptValues,
    /// `SCR_DATA+0x60`, four words.
    pub float_slot: &'a mut [u32; 4],
    /// `SCR_DATA+0x70`, four words.
    pub angle_slot: &'a mut [u32; 4],
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Outcome {
    /// The destination's pre-read value.
    pub left: u32,
    /// The source value.
    pub right: u32,
    /// `s0` after the operator arm.
    pub result: u32,
    /// Whether the store reached state this port owns.
    pub stored: bool,
    /// Everything decoded but not executed, in engine order.
    pub gaps: Vec<Gap>,
}

/// The whole command, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Command14 {
    pub control: u32,
    pub destination_word: u32,
    pub source_word: u32,
}

impl Command14 {
    pub fn decode(command: &Instruction<'_>) -> io::Result<Self> {
        if command.opcode() != 0x14 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected Command14",
            ));
        }
        let reader = Reader::new(command.operands);
        let word = |offset| {
            reader
                .u32(offset)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        };
        Ok(Self {
            control: word(0)?,
            destination_word: word(4)?,
            source_word: word(8)?,
        })
    }

    pub const fn operator(&self) -> Operator {
        Operator::from_control(self.control)
    }
    /// `(control >> 4) & 15`.
    pub const fn destination_kind(&self) -> u8 {
        ((self.control >> 4) & 15) as u8
    }
    /// `(control >> 8) & 15`.
    pub const fn source_kind(&self) -> u8 {
        ((self.control >> 8) & 15) as u8
    }
    /// The destination as the *read* ladder sees it (the pre-read).
    pub const fn destination_read(&self) -> Operand {
        Operand::decode_source(self.destination_kind(), self.destination_word)
    }
    /// The destination as the store switch sees it.
    pub const fn destination_store(&self) -> Operand {
        Operand::decode_destination(self.destination_kind(), self.destination_word)
    }
    pub const fn source(&self) -> Operand {
        Operand::decode_source(self.source_kind(), self.source_word)
    }
}

fn read(
    operand: &Operand,
    state: &mut Command14State<'_>,
    random: &mut impl FnMut() -> io::Result<u32>,
) -> io::Result<Option<u32>> {
    Ok(match *operand {
        Operand::ConfigFlags { first, count } => {
            let mut result = 0u32;
            for bit in 0..count {
                result |= u32::from(state.flags.get(first.wrapping_add(bit))) << (bit & 31);
            }
            Some(result)
        }
        Operand::EventValue { id } => {
            Some(state.values.get(id as i32, Some(state.locals), random)?)
        }
        Operand::Immediate { value } => Some(value),

        Operand::CharacterParameter {
            character,
            variant,
            code,
        } => match code {
            21 => Some(0),

            26 => Some((variant << 16) | character),
            code if code >= CHARACTER_CODES => Some(0),
            _ => None,
        },
        Operand::SystemParameter { code } => match code {
            2 => Some(305),
            code if code >= SYSTEM_CODES => Some(0),
            _ => None,
        },
        Operand::ItemParameter { item, code } => match code {
            6 => Some(item),
            code if code >= ITEM_CODES => Some(0),
            _ => None,
        },
        _ => None,
    })
}

/// What the store switch did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Store {
    /// Reached state this port owns.
    Done,
    /// The engine itself writes nothing here.
    Skipped,
    /// Decoded but not executed.
    Gap(GapReason),
}

fn write(operand: &Operand, state: &mut Command14State<'_>, value: u32) -> Store {
    match *operand {
        Operand::ConfigFlags { first, count } => {
            let mut bits = value;
            for bit in 0..count {
                state.flags.set(first.wrapping_add(bit), bits & 1 != 0);
                bits >>= 1;
            }
            Store::Done
        }
        Operand::EventValue { id } => {
            state.values.set(id as i32, value, Some(state.locals));
            Store::Done
        }

        Operand::NoStore { .. } => Store::Skipped,
        Operand::CharacterParameter { code, .. } if code >= CHARACTER_CODES => Store::Skipped,
        Operand::SystemParameter { code } if code >= SYSTEM_CODES => Store::Skipped,
        Operand::ItemParameter { .. } => Store::Skipped,

        Operand::CharacterParameter { code: 21 | 26, .. }
        | Operand::SystemParameter {
            code: 2..=10 | 12..=13,
        } => Store::Skipped,
        Operand::ScriptSlotWord { selector, index } => {
            let base = match selector {
                1011 => FLOAT_SLOT_OFFSET,
                1013 => ANGLE_SLOT_OFFSET,

                _ => return Store::Skipped,
            };

            let converted = value as i32 as f32;
            let stored = if selector == 1011 {
                converted
            } else {
                (converted * std::f32::consts::PI) / 180.0
            };
            // The engine has no bound on `index`, so it can write past the two
            // quadwords. This port models exactly those eight words.
            let offset = base.wrapping_add(index.wrapping_mul(4));
            let bits = stored.to_bits();
            match offset {
                FLOAT_SLOT_OFFSET..ANGLE_SLOT_OFFSET => {
                    state.float_slot[((offset - FLOAT_SLOT_OFFSET) / 4) as usize] = bits;
                    Store::Done
                }
                ANGLE_SLOT_OFFSET..0x80 => {
                    state.angle_slot[((offset - ANGLE_SLOT_OFFSET) / 4) as usize] = bits;
                    Store::Done
                }
                _ => Store::Gap(GapReason::OutsideSlotWords),
            }
        }
        _ => Store::Gap(GapReason::Unowned),
    }
}

pub fn run(
    operator: Operator,
    destination_read: Operand,
    destination_store: Operand,
    source: Operand,
    state: &mut Command14State<'_>,
    mut random: impl FnMut() -> io::Result<u32>,
) -> io::Result<Outcome> {
    let mut gaps = Vec::new();
    let left = read(&destination_read, state, &mut random)?;
    if left.is_none() && operator.uses_left() {
        gaps.push(Gap {
            role: Role::Destination,
            operand: destination_read,
            reason: match destination_read {
                Operand::Undefined { .. } => GapReason::UndefinedRead,
                _ => GapReason::Unowned,
            },
            value: None,
        });
    }
    let right = read(&source, state, &mut random)?;
    if right.is_none() {
        gaps.push(Gap {
            role: Role::Source,
            operand: source,
            reason: match source {
                Operand::Undefined { .. } => GapReason::UndefinedRead,
                _ => GapReason::Unowned,
            },
            value: None,
        });
    }
    let left = left.unwrap_or(0);
    let right = right.unwrap_or(0);
    let result = operator.apply(left, right);
    let stored = if gaps.is_empty() {
        match write(&destination_store, state, result) {
            Store::Done => true,
            Store::Skipped => false,
            Store::Gap(reason) => {
                gaps.push(Gap {
                    role: Role::Destination,
                    operand: destination_store,
                    reason,
                    value: Some(result),
                });
                false
            }
        }
    } else {
        false
    };
    Ok(Outcome {
        left,
        right,
        result,
        stored,
        gaps,
    })
}

/// Decode and run in one step, for callers that own no abstraction resolver.
///
/// Kind-2 and kind-4 operands keep their authored numbers, which is only
/// correct for numbers below 9900 (no abstraction); they are unowned either
/// way, so the only effect is on the recorded gap's text.
pub fn command_14(
    command: &Instruction<'_>,
    flags: &mut EventFlags,
    values: &mut EventValues,
    slot: &mut ScriptValues,
    random: impl FnMut() -> io::Result<u32>,
) -> io::Result<i32> {
    let decoded = Command14::decode(command)?;
    let mut float_slot = [0u32; 4];
    let mut angle_slot = [0u32; 4];
    let mut state = Command14State {
        flags,
        values,
        locals: slot,
        float_slot: &mut float_slot,
        angle_slot: &mut angle_slot,
    };
    let outcome = run(
        decoded.operator(),
        decoded.destination_read(),
        decoded.destination_store(),
        decoded.source(),
        &mut state,
        random,
    )?;
    // This entry point owns no `SCR_DATA` block, so a kind-5 store to 1011 or
    // 1013 would land in a scratch array and be lost. Refusing keeps that
    // honest; any other selector is an engine no-op and needs no owner.
    let lost = matches!(
        decoded.destination_store(),
        Operand::ScriptSlotWord {
            selector: 1011 | 1013,
            ..
        }
    );
    if !outcome.gaps.is_empty() || lost {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "Command14 operand kind {} ({}) needs state this entry point does not own",
                outcome
                    .gaps
                    .first()
                    .map_or(decoded.destination_kind(), |gap| gap.operand.kind()),
                outcome
                    .gaps
                    .first()
                    .map_or(Role::Destination, |gap| gap.role)
                    .as_str()
            ),
        ));
    }
    Ok(0)
}
