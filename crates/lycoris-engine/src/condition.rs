use crate::{
    event_values::{EventValues, ScriptValues},
    flags::EventFlags,
};
use lycoris_core::{DiagnosticEvent, GameBuild, Severity};
use std::io;

pub const BASE_COUNT: u8 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConditionBase {
    pub base: u8,

    pub summary: &'static str,
    /// The transcription: operand fields, world state read, and how the base
    /// answers — `Compared` (it packs control/left/right) or `Predicate` (it
    /// returns `v0` with control bit 7 clear).
    /// Ported **in this module**, from state [`ConditionContext`] carries.
    /// Bases `0x03`and above read world state and are answered — wholly or in
    /// part — by the session's hook instead; see
    /// [`check_condition_with`].
    pub implemented: bool,
    /// `true` when the handler packs control/left/right and the comparator
    /// ladder decides; `false` when it is a predicate that returns its own
    /// `v0` and leaves control bit 7 clear.
    pub compares: bool,
}

const BASES: [ConditionBase; BASE_COUNT as usize] = [
    ConditionBase {
        base: 0x00,
        summary: "no comparison; returns 1 ^ invert",
        implemented: true,
        compares: false,
    },
    ConditionBase {
        base: 0x01,
        summary: "config event flag run packed as an integer, compared with word1",
        implemented: true,
        compares: true,
    },
    ConditionBase {
        base: 0x02,
        summary: "event value [word0 & 0xFFF] compared with word1",
        implemented: true,
        compares: true,
    },
    ConditionBase {
        base: 0x03,
        summary: "controller button word against a logical-button mask",
        implemented: false,
        compares: false,
    },
    ConditionBase {
        base: 0x04,
        summary: "world clock, reduced to the selected day/hour/minute/second parts",
        implemented: false,
        compares: true,
    },
    ConditionBase {
        base: 0x05,
        summary: "selection-window cursor or timer",
        implemented: false,
        compares: true,
    },
    ConditionBase {
        base: 0x06,
        summary: "distance from a character to a character or a stand position",
        implemented: false,
        compares: false,
    },
    ConditionBase {
        base: 0x07,
        summary: "one of 75 character parameters",
        implemented: false,
        compares: true,
    },
    ConditionBase {
        base: 0x08,
        summary: "character identity: the leader, the party, or an entity-id band",
        implemented: false,
        compares: false,
    },
    ConditionBase {
        base: 0x09,
        summary: "facing: is a target inside a character's yaw cone",
        implemented: false,
        compares: false,
    },
    ConditionBase {
        base: 0x0a,
        summary: "is a script resolvable, or already running, for a character",
        implemented: false,
        compares: false,
    },
    ConditionBase {
        base: 0x0b,
        summary: "map collision attribute of the polygon under a character",
        implemented: false,
        compares: false,
    },
    ConditionBase {
        base: 0x0c,
        summary: "map number of a background slot, or of a character",
        implemented: false,
        compares: false,
    },
    ConditionBase {
        base: 0x0d,
        summary: "person schedule-list entry of a character",
        implemented: false,
        compares: false,
    },
    ConditionBase {
        base: 0x0e,
        summary: "character loaded and present on the map",
        implemented: false,
        compares: false,
    },
    ConditionBase {
        base: 0x0f,
        summary: "masked compare against the configured mode word",
        implemented: false,
        compares: false,
    },
    ConditionBase {
        base: 0x10,
        summary: "inventory count of one item, or of everything, for a character",
        implemented: false,
        compares: true,
    },
    ConditionBase {
        base: 0x11,
        summary: "line of sight through the landscape",
        implemented: false,
        compares: false,
    },
    ConditionBase {
        base: 0x12,
        summary: "ground height under a character or stand position, minus its own y",
        implemented: false,
        compares: true,
    },
    ConditionBase {
        base: 0x13,
        summary: "a battle character's attack hit count (plus guarded contacts unless byte3 bit4), gated on config event flag 220",
        implemented: false,
        compares: true,
    },
];

/// The row for a base, or `None` when the base is outside the engine's table.
pub fn base_info(base: u8) -> Option<ConditionBase> {
    BASES.get(base as usize).copied()
}

/// Every base row, in base order.
pub fn bases() -> &'static [ConditionBase] {
    &BASES
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Comparator {
    Equal,
    AlwaysFalse,
    GreaterOrEqual,
    Greater,
    NotEqual,
    Less,
    LessOrEqual,
}

impl Comparator {
    /// `selector = control & 7` after `control |= invert << 2`.
    pub fn from_selector(selector: u8) -> Self {
        match selector & 7 {
            0 => Self::Equal,
            2 => Self::GreaterOrEqual,
            3 => Self::Greater,
            4 => Self::NotEqual,
            6 => Self::Less,
            7 => Self::LessOrEqual,
            _ => Self::AlwaysFalse,
        }
    }

    pub fn apply(self, left: i32, right: i32) -> bool {
        match self {
            Self::Equal => left == right,
            Self::AlwaysFalse => false,
            Self::GreaterOrEqual => left >= right,
            Self::Greater => left > right,
            Self::NotEqual => left != right,
            Self::Less => left < right,
            Self::LessOrEqual => left <= right,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Equal => "==",
            Self::AlwaysFalse => "false",
            Self::GreaterOrEqual => ">=",
            Self::Greater => ">",
            Self::NotEqual => "!=",
            Self::Less => "<",
            Self::LessOrEqual => "<=",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BaseResult {
    pub control: u8,
    pub left: i32,
    pub right: i32,

    pub ret: i32,
}

impl BaseResult {
    pub fn compared(control: u8, left: i32, right: i32) -> Self {
        Self {
            control,
            left,
            right,
            ret: 0,
        }
    }

    pub fn returned(answer: bool) -> Self {
        Self {
            control: 0,
            left: 0,
            right: 0,
            ret: i32::from(answer),
        }
    }
}

pub fn pack_control(seed: u8, byte3: u8) -> u8 {
    seed | 0x80 | ((byte3 >> 7) << 4) | ((byte3 >> 5) & 3)
}

/// What a condition evaluation decided, and on what evidence.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConditionOutcome {
    pub result: bool,
    pub base: u8,
    pub invert: bool,
    /// `None` when the base produced no comparison (`control & 0x80` clear) or
    /// the base was out of range.
    pub comparator: Option<Comparator>,
    pub left: i32,
    pub right: i32,

    pub substituted_event_value: bool,
    pub diagnostic: Option<DiagnosticEvent>,
}

fn diagnostic(code: &str, message: String) -> DiagnosticEvent {
    DiagnosticEvent {
        severity: Severity::Warning,
        code: code.to_owned(),
        message,
        build: GameBuild::Debug,
        source: None,
        event: None,
        script: None,
        opcode: None,
        tick: None,
    }
}

/// The state a base handler may read. Bases `0x03` and above need world
/// ownership the interpreter does not have; they are reported, never guessed.
pub struct ConditionContext<'a> {
    pub flags: &'a EventFlags,
    pub values: &'a mut EventValues,
    pub slot: Option<&'a ScriptValues>,
    pub random: &'a mut dyn FnMut() -> u32,
}

/// Default for [`crate::world::PlaybackPolicy::unowned_condition_handler_result`].
/// This is the port's reported continuation policy, never an engine state read.
pub const DEFAULT_UNOWNED_HANDLER_RESULT: bool = false;

pub fn check_condition(
    id: u8,
    operand: u64,
    context: &mut ConditionContext<'_>,
) -> ConditionOutcome {
    check_condition_with(id, operand, context, &mut |_, _, _| None)
}

pub fn check_condition_with(
    id: u8,
    operand: u64,
    context: &mut ConditionContext<'_>,
    world: &mut dyn FnMut(u8, u32, u32) -> Option<BaseResult>,
) -> ConditionOutcome {
    check_condition_with_policy(id, operand, context, world, DEFAULT_UNOWNED_HANDLER_RESULT)
}

/// [`check_condition_with`] with the session's explicit continuation policy.
///
/// `unowned_handler_result` supplies a zero/nonzero predicate result only when
/// the world cannot answer a base. The engine's final invert fold is applied
/// once to that stated assumption; owned predicate and comparison arms ignore
/// it. No unknown comparison operands or RNG draws are manufactured.
pub fn check_condition_with_policy(
    id: u8,
    operand: u64,
    context: &mut ConditionContext<'_>,
    world: &mut dyn FnMut(u8, u32, u32) -> Option<BaseResult>,
    unowned_handler_result: bool,
) -> ConditionOutcome {
    check_condition_with_context_policy(
        id,
        operand,
        context,
        &mut |base, word0, word1, _| world(base, word0, word1),
        unowned_handler_result,
    )
}

/// Context-aware world dispatch for handlers such as condition0B whose native
/// actor loop reads event values (and may draw RNG) once per visited actor.
pub fn check_condition_with_context_policy(
    id: u8,
    operand: u64,
    context: &mut ConditionContext<'_>,
    world: &mut dyn FnMut(u8, u32, u32, &mut ConditionContext<'_>) -> Option<BaseResult>,
    unowned_handler_result: bool,
) -> ConditionOutcome {
    let base = id & 0x7f;
    let invert = id >> 7 != 0;
    let word0 = operand as u32;
    let word1 = (operand >> 32) as u32;
    if base >= BASE_COUNT {
        return ConditionOutcome {
            result: false,
            base,
            invert,
            comparator: None,
            left: 0,
            right: 0,
            substituted_event_value: false,
            diagnostic: Some(diagnostic(
                "script.condition.base_out_of_range",
                format!(
                    "condition base {base:#04x} is outside the engine's 20-entry table (slti at,t2,0x14 at debug); the engine returns false"
                ),
            )),
        };
    }
    let seed = u8::from(invert) << 2;
    let byte3 = (word0 >> 24) as u8;
    let owned = if base >= 0x03 {
        world(base, word0, word1, context).map(|mut result| {
            result.control |= seed;
            result
        })
    } else {
        None
    };
    let (produced, mut diag) = match base {
        0x00 => (Some(BaseResult::returned(true)), None),
        0x01 => (
            Some(BaseResult::compared(
                pack_control(seed, byte3),
                flag_run(context.flags, word0) as i32,
                word1 as i32,
            )),
            None,
        ),
        0x02 => {
            let value = context
                .values
                .get((word0 & 0xfff) as i32, context.slot, || {
                    Ok((context.random)())
                })
                .unwrap_or(0);
            (
                Some(BaseResult::compared(
                    pack_control(seed, byte3),
                    value as i32,
                    word1 as i32,
                )),
                None,
            )
        }
        // The session owns this base and wrote the out-parameters itself.
        // Asked exactly once, before the match, so a base that reads consumable
        // state cannot be charged twice.
        _ if owned.is_some() => (owned, None),
        _ => {
            let info = base_info(base);
            (
                None,
                Some(diagnostic(
                    "script.condition.base_unimplemented",
                    format!(
                        "condition base {base:#04x} ({}) with word0 {word0:#010x} word1 \
                         {word1:#010x} is not answered by this session; PlaybackPolicy::unowned_condition_handler_result \
                         is {unowned_handler_result}, supplying predicate v0={} because the required \
                         engine state is unavailable, before the invert fold. \
                         This is a playback assumption, not a recovered handler result",
                        info.map_or("unknown", |info| info.summary),
                        u8::from(unowned_handler_result),
                    ),
                )),
            )
        }
    };
    let Some(result) = produced else {
        return ConditionOutcome {
            result: unowned_handler_result != invert,
            base,
            invert,
            comparator: None,
            left: 0,
            right: 0,
            substituted_event_value: false,
            diagnostic: diag.take(),
        };
    };
    if result.control & 0x80 == 0 {
        return ConditionOutcome {
            result: (result.ret != 0) != invert,
            base,
            invert,
            comparator: None,
            left: result.left,
            right: result.right,
            substituted_event_value: false,
            diagnostic: diag.take(),
        };
    }
    let substituted = result.control & 0x10 != 0;
    let right = if substituted {
        context
            .values
            .get(result.right, context.slot, || Ok((context.random)()))
            .unwrap_or(0) as i32
    } else {
        result.right
    };
    let comparator = Comparator::from_selector(result.control & 7);
    ConditionOutcome {
        result: comparator.apply(result.left, right),
        base,
        invert,
        comparator: Some(comparator),
        left: result.left,
        right,
        substituted_event_value: substituted,
        diagnostic: diag,
    }
}

pub fn flag_run(flags: &EventFlags, word0: u32) -> u32 {
    let first = word0 & 0xffff;
    let count = ((word0 >> 16) & 0xf) + 1;
    let mut result = 0u32;
    for bit in 0..count {
        result |= u32::from(flags.get(first + bit)) << (bit & 31);
    }
    result
}

pub fn evaluate(id: u8, operand: u64, context: &mut ConditionContext<'_>) -> io::Result<bool> {
    Ok(check_condition(id, operand, context).result)
}
