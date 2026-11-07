use crate::{
    commands::table::{self, CommandRoute},
    condition::{Comparator, pack_control},
};
use lycoris_formats::evd;
use std::{collections::BTreeMap, io, ops::RangeInclusive};

pub const DEBUG_BLOCK_FLAG: u32 = 8000;

/// The run the two writers' loops are shaped for, before the one-iteration
/// loop test truncates them. Reported, never applied.
pub const DEBUG_BLOCK_FLAG_RUN: RangeInclusive<u32> = 8000..=8007;

pub const PARTY_SELECT_ALL_FLAG: u32 = 8064;

pub const DEBUG_BAND: RangeInclusive<u32> = 7900..=8191;

/// The last valid configuration event flag.
pub const LAST_EVENT_FLAG: u32 = 8191;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DebugBandSite {
    pub flag: u32,
    pub writes: bool,
}

/// Every place the build touches a flag at or above 7900.
pub const DEBUG_BAND_SITES: [DebugBandSite; 18] = [
    DebugBandSite {
        flag: 8000,
        writes: true,
    },
    DebugBandSite {
        flag: 8000,
        writes: true,
    },
    DebugBandSite {
        flag: 8001,
        writes: true,
    },
    DebugBandSite {
        flag: 8001,
        writes: true,
    },
    DebugBandSite {
        flag: 8064,
        writes: false,
    },
    DebugBandSite {
        flag: 8066,
        writes: false,
    },
    DebugBandSite {
        flag: 8069,
        writes: false,
    },
    DebugBandSite {
        flag: 8069,
        writes: false,
    },
    DebugBandSite {
        flag: 8069,
        writes: false,
    },
    DebugBandSite {
        flag: 8069,
        writes: false,
    },
    DebugBandSite {
        flag: 8069,
        writes: false,
    },
    DebugBandSite {
        flag: 8069,
        writes: false,
    },
    DebugBandSite {
        flag: 8069,
        writes: false,
    },
    DebugBandSite {
        flag: 8069,
        writes: false,
    },
    DebugBandSite {
        flag: 8070,
        writes: false,
    },
    DebugBandSite {
        flag: 8070,
        writes: false,
    },
    DebugBandSite {
        flag: 8071,
        writes: false,
    },
    DebugBandSite {
        flag: 8071,
        writes: true,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GateKind {
    Branch,

    EndScript,

    StartScript,

    ReplaceScript,

    StopScript,
}

impl GateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Branch => "branch",
            Self::EndScript => "end_script",
            Self::StartScript => "start_script",
            Self::ReplaceScript => "replace_script",
            Self::StopScript => "stop_script",
        }
    }
}

/// One command of a guarded block, as the linear decode found it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BlockCommand {
    pub offset: usize,
    pub opcode: u8,
    pub argument: u8,
    pub operands: Vec<u32>,
}

impl BlockCommand {
    pub fn name(&self) -> &'static str {
        table::info(self.opcode).name
    }
    pub fn route(&self) -> CommandRoute {
        table::info(self.opcode).route
    }
}

/// How the gate reaches flag 8000.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GateVia {
    FlagRun,

    EventValue {
        id: u32,

        copied_at: usize,

        cleared_at: Option<usize>,
    },
}

impl GateVia {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FlagRun => "check_condition_01",
            Self::EventValue { .. } => "command_14_into_event_value",
        }
    }
}

/// One flag-8000 gate and, for a forward branch, the block it guards.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DebugGate {
    pub kind: GateKind,
    pub via: GateVia,
    /// Offset of the gating command in the EVD payload.
    pub offset: usize,
    /// The full condition id, invert bit included.
    pub condition_id: u8,
    pub invert: bool,
    pub comparator: Comparator,
    /// The first flag of the run the gate ultimately reads.
    pub first_flag: u32,
    /// The run's length.
    pub flag_count: u32,
    /// The condition's right-hand word.
    pub right: u32,
    /// `control & 0x10`: the right side is an event value id, not an
    /// immediate, so the outcome cannot be decided statically.
    pub right_is_event_value: bool,
    /// The condition's answer with every flag of the run clear.
    pub result_flag_clear: bool,
    /// The condition's answer with 8000 set and the rest of the run clear.
    pub result_flag_set: bool,
    /// Where control goes when the condition holds (branch only).
    pub target: Option<usize>,
    /// The instruction after the gate.
    pub fall_through: usize,
    /// `[start, end)` of the guarded block: a forward branch's skipped range.
    pub block: Option<(usize, usize)>,
    /// The block's commands, in payload order.
    pub commands: Vec<BlockCommand>,
}

impl DebugGate {
    /// Whether flag 8000 being **set** is what runs the guarded commands.
    ///
    /// True when the two static answers differ and the *set* answer is the one
    /// that does not take the forward jump. A gate whose right side is an event
    /// value, or whose two answers agree, answers `false` and is reported as
    /// undecidable rather than assumed.
    pub fn enters_when_set(&self) -> bool {
        self.block.is_some()
            && !self.right_is_event_value
            && self.result_flag_clear
            && !self.result_flag_set
    }
}

/// How one command touches a config event flag inside [`DEBUG_BAND`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BandAccessKind {
    Condition,

    SetFlags,

    ExpressionRead,

    ExpressionWrite,
}

impl BandAccessKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Condition => "condition",
            Self::SetFlags => "command_10",
            Self::ExpressionRead => "command_14_read",
            Self::ExpressionWrite => "command_14_write",
        }
    }
}

/// One command that reaches a flag inside [`DEBUG_BAND`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BandAccess {
    pub kind: BandAccessKind,
    pub offset: usize,
    pub opcode: u8,
    pub argument: u8,
    pub first_flag: u32,
    pub count: u32,
    /// The word the run was decoded from, so a suspicious row can be re-read.
    pub word: u32,
}

/// What one script's linear decode found.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ScriptScan {
    pub instructions: u64,
    pub gates: Vec<DebugGate>,

    pub band_reads: BTreeMap<u32, u64>,

    pub band_writes: BTreeMap<u32, u64>,
    /// Each individual command behind those counts.
    pub band_accesses: Vec<BandAccess>,
    /// Opcode histogram inside the guarded blocks.
    pub in_block: BTreeMap<u8, u64>,
    /// Opcode histogram outside every guarded block.
    pub out_of_block: BTreeMap<u8, u64>,
}

/// The condition-carrying commands and where their 64-bit payload starts,
/// in operand words.
fn condition_payload_index(
    opcode: u8,
    argument: u8,
    words: &[u32],
) -> Option<(GateKind, u8, usize)> {
    match opcode {
        0x02 => {
            let id = (words.first().copied()? >> 24) as u8;
            (id != 0).then_some((GateKind::Branch, id, 1))
        }

        0x05 => (argument != 0).then_some((GateKind::EndScript, argument, 0)),

        0x01 | 0x04 | 0x0b => {
            let id = (words.first().copied()? >> 24) as u8;
            let kind = match opcode {
                0x01 => GateKind::ReplaceScript,
                0x04 => GateKind::StartScript,
                _ => GateKind::StopScript,
            };
            (id != 0).then_some((kind, id, 1))
        }
        _ => None,
    }
}

fn packed_run(word0: u32, flag_8000: bool) -> i32 {
    let first = word0 & 0xffff;
    let count = ((word0 >> 16) & 0xf) + 1;
    let mut value = 0u32;
    for bit in 0..count {
        let index = first.wrapping_add(bit);
        if index == DEBUG_BLOCK_FLAG && flag_8000 {
            value |= 1u32 << (bit & 31);
        }
    }
    value as i32
}

fn words_of(operands: &[u8]) -> Vec<u32> {
    operands
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| u32::from_le_bytes(*chunk))
        .collect()
}

pub fn scan(payload: &[u8], decode_limit: usize, marker_limit: usize) -> io::Result<ScriptScan> {
    let script = match evd::Script::parse(payload, decode_limit, marker_limit) {
        Ok(script) => script,
        Err(_) => return Ok(ScriptScan::default()),
    };
    let end = script.payload().len();
    let mut scan = ScriptScan::default();
    let mut offset = evd::ENTRY_OFFSET;

    let mut carriers: BTreeMap<u32, (usize, Option<usize>)> = BTreeMap::new();
    // First pass: the gates and their block ranges.
    while offset + 4 <= end {
        let Ok(instruction) = script.instruction(offset) else {
            break;
        };
        scan.instructions += 1;
        let words = words_of(instruction.operands);
        let opcode = instruction.opcode();
        if opcode == 0x10
            && let Some(word0) = words.first()
        {
            let first = word0 & 0xffff;
            let count = u32::from(instruction.argument() & 15) + 1;
            note_band(
                &mut scan,
                BandAccessKind::SetFlags,
                offset,
                opcode,
                instruction.argument(),
                first,
                count,
                *word0,
                false,
            );
        }

        if opcode == 0x14
            && let (Some(&control), Some(&destination), Some(&source)) =
                (words.first(), words.get(1), words.get(2))
        {
            if (control >> 4) & 0xf == 0 {
                note_band(
                    &mut scan,
                    BandAccessKind::ExpressionWrite,
                    offset,
                    opcode,
                    instruction.argument(),
                    destination & 0xffff,
                    ((destination >> 16) & 0xff) + 1,
                    destination,
                    false,
                );
            }
            if (control >> 8) & 0xf == 0 {
                note_band(
                    &mut scan,
                    BandAccessKind::ExpressionRead,
                    offset,
                    opcode,
                    instruction.argument(),
                    source & 0xffff,
                    ((source >> 16) & 0xff) + 1,
                    source,
                    true,
                );
            }
        }
        if opcode == 0x14
            && let (Some(&control), Some(&destination), Some(&source)) =
                (words.first(), words.get(1), words.get(2))
        {
            let destination_kind = (control >> 4) & 0xf;
            let source_kind = (control >> 8) & 0xf;
            let id = destination & 0xffff;
            if destination_kind == 1 {
                let copies_flag = source_kind == 0
                    && control & 7 == 0
                    && flag_run_covers(source & 0xffff, ((source >> 16) & 0xff) + 1);
                if copies_flag {
                    carriers.insert(id, (offset, None));
                } else {
                    carriers.remove(&id);
                }
            }
        }
        // The clear that makes the block one-shot. It is recorded on whichever
        // carrier is live, so the gate can name it.
        if opcode == 0x10
            && let Some(word0) = words.first()
            && flag_run_covers(word0 & 0xffff, u32::from(instruction.argument() & 15) + 1)
        {
            for entry in carriers.values_mut() {
                if entry.1.is_none() {
                    entry.1 = Some(offset);
                }
            }
        }

        if let Some((kind, id, index)) =
            condition_payload_index(opcode, instruction.argument(), &words)
            && id & 0x7f == 0x02
            && let (Some(&word0), Some(&word1)) = (words.get(index), words.get(index + 1))
            && let Some(&(copied_at, cleared_at)) = carriers.get(&(word0 & 0xfff))
        {
            let invert = id >> 7 != 0;
            let control = pack_control(u8::from(invert) << 2, (word0 >> 24) as u8);
            let comparator = Comparator::from_selector(control & 7);
            let right_is_event_value = control & 0x10 != 0;
            let fall_through = instruction.next_offset();
            let (target, block) = branch_block(kind, &words, fall_through, end);
            scan.gates.push(DebugGate {
                kind,
                via: GateVia::EventValue {
                    id: word0 & 0xfff,
                    copied_at,
                    cleared_at,
                },
                offset,
                condition_id: id,
                invert,
                comparator,
                first_flag: DEBUG_BLOCK_FLAG,
                flag_count: 1,
                right: word1,
                right_is_event_value,
                result_flag_clear: comparator.apply(0, word1 as i32),
                result_flag_set: comparator.apply(1, word1 as i32),
                target,
                fall_through,
                block,
                commands: Vec::new(),
            });
        }
        if let Some((kind, id, index)) =
            condition_payload_index(opcode, instruction.argument(), &words)
            && id & 0x7f == 0x01
            && let (Some(&word0), Some(&word1)) = (words.get(index), words.get(index + 1))
        {
            let first = word0 & 0xffff;
            let count = ((word0 >> 16) & 0xf) + 1;
            note_band(
                &mut scan,
                BandAccessKind::Condition,
                offset,
                opcode,
                instruction.argument(),
                first,
                count,
                word0,
                true,
            );
            let covers = (0..count).any(|bit| first.wrapping_add(bit) == DEBUG_BLOCK_FLAG);
            if covers {
                let invert = id >> 7 != 0;
                let control = pack_control(u8::from(invert) << 2, (word0 >> 24) as u8);
                let comparator = Comparator::from_selector(control & 7);
                let right_is_event_value = control & 0x10 != 0;
                let fall_through = instruction.next_offset();
                let (target, block) = branch_block(kind, &words, fall_through, end);
                scan.gates.push(DebugGate {
                    kind,
                    via: GateVia::FlagRun,
                    offset,
                    condition_id: id,
                    invert,
                    comparator,
                    first_flag: first,
                    flag_count: count,
                    right: word1,
                    right_is_event_value,
                    result_flag_clear: comparator.apply(packed_run(word0, false), word1 as i32),
                    result_flag_set: comparator.apply(packed_run(word0, true), word1 as i32),
                    target,
                    fall_through,
                    block,
                    commands: Vec::new(),
                });
            }
        }
        let next = instruction.next_offset();
        if next <= offset {
            break;
        }
        offset = next;
    }
    if scan.gates.is_empty() {
        // Still count the opcodes, so "appears only in a debug block" can be
        // decided corpus-wide.
        collect_opcodes(&script, end, &[], &mut scan);
        return Ok(scan);
    }
    let ranges: Vec<(usize, usize)> = scan
        .gates
        .iter()
        .filter(|gate| gate.enters_when_set())
        .filter_map(|gate| gate.block)
        .collect();
    collect_opcodes(&script, end, &ranges, &mut scan);
    // Second pass: the command list of each block.
    for gate in &mut scan.gates {
        let Some((start, stop)) = gate.block else {
            continue;
        };
        let mut offset = start;
        while offset + 4 <= stop {
            let Ok(instruction) = script.instruction(offset) else {
                break;
            };
            gate.commands.push(BlockCommand {
                offset,
                opcode: instruction.opcode(),
                argument: instruction.argument(),
                operands: words_of(instruction.operands),
            });
            let next = instruction.next_offset();
            if next <= offset {
                break;
            }
            offset = next;
        }
    }
    Ok(scan)
}

/// Record a flag run that reaches [`DEBUG_BAND`], once per flag for the
/// histogram and once per command for the site list.
#[allow(clippy::too_many_arguments)]
fn note_band(
    scan: &mut ScriptScan,
    kind: BandAccessKind,
    offset: usize,
    opcode: u8,
    argument: u8,
    first: u32,
    count: u32,
    word: u32,
    reads: bool,
) {
    let mut touched = false;
    for bit in 0..count.min(64) {
        let flag = first.wrapping_add(bit);
        if !DEBUG_BAND.contains(&flag) {
            continue;
        }
        touched = true;
        let bucket = if reads {
            &mut scan.band_reads
        } else {
            &mut scan.band_writes
        };
        *bucket.entry(flag).or_default() += 1;
    }
    if touched && scan.band_accesses.len() < 4096 {
        scan.band_accesses.push(BandAccess {
            kind,
            offset,
            opcode,
            argument,
            first_flag: first,
            count,
            word,
        });
    }
}

/// Whether a flag run covers [`DEBUG_BLOCK_FLAG`].
fn flag_run_covers(first: u32, count: u32) -> bool {
    (0..count.min(256)).any(|bit| first.wrapping_add(bit) == DEBUG_BLOCK_FLAG)
}

fn branch_block(
    kind: GateKind,
    words: &[u32],
    fall_through: usize,
    end: usize,
) -> (Option<usize>, Option<(usize, usize)>) {
    if kind != GateKind::Branch {
        return (None, None);
    }
    let displacement = i64::from(word0_displacement(words)) * 4;
    let target = i64::try_from(fall_through)
        .ok()
        .and_then(|base| base.checked_add(displacement))
        .and_then(|target| usize::try_from(target).ok());
    let block = target.and_then(|target| {
        (target > fall_through && target <= end).then_some((fall_through, target))
    });
    (target, block)
}

fn word0_displacement(words: &[u32]) -> i32 {
    let control = words.first().copied().unwrap_or(0);
    ((control << 8) as i32) >> 8
}

fn collect_opcodes(
    script: &evd::Script<'_>,
    end: usize,
    ranges: &[(usize, usize)],
    scan: &mut ScriptScan,
) {
    let mut offset = evd::ENTRY_OFFSET;
    while offset + 4 <= end {
        let Ok(instruction) = script.instruction(offset) else {
            break;
        };
        let inside = ranges
            .iter()
            .any(|(start, stop)| offset >= *start && offset < *stop);
        let bucket = if inside {
            &mut scan.in_block
        } else {
            &mut scan.out_of_block
        };
        *bucket.entry(instruction.opcode()).or_default() += 1;
        let next = instruction.next_offset();
        if next <= offset {
            break;
        }
        offset = next;
    }
}
