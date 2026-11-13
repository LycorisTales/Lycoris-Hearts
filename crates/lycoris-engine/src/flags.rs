use lycoris_formats::{
    evd::{self, Instruction},
    reader::Reader,
};
use std::collections::BTreeMap;
use std::io;

pub const COMMAND_10_DEBUG: u32 = 0x002e_aeb0;
/// The same command in the USA executable, identical but for its global base
/// and its call target.
pub const COMMAND_10_USA: u32 = 0x002c_cfe0;

pub const GET_FLAG_DEBUG: u32 = 0x0028_c860;

pub const GET_FLAG_USA: u32 = 0x0027_6fc0;

pub const SET_FLAG_DEBUG: u32 = 0x0028_c8a0;

pub const SET_FLAG_USA: u32 = 0x0027_7000;

pub const FLAG_LIMIT: u32 = 0x2000;

pub const COMMAND_0A_DEBUG: u32 = 0x002e_b390;

pub const GAME_MODE_CHANGED_FLAG: u32 = 99;

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EventFlags {
    #[serde_as(as = "[_; 256]")]
    words: [u32; 256],
}

impl EventFlags {
    /// Explicit initial data; the engine's save/config initialization is separate.
    pub fn from_words(words: [u32; 256]) -> Self {
        Self { words }
    }
    pub fn words(&self) -> &[u32; 256] {
        &self.words
    }

    pub fn get(&self, index: u32) -> bool {
        self.words
            .get((index / 32) as usize)
            .is_some_and(|word| word & (1u32 << (index & 31)) != 0)
    }

    pub fn set(&mut self, index: u32, value: bool) {
        if let Some(word) = self.words.get_mut((index / 32) as usize) {
            let mask = 1u32 << (index & 31);
            *word = (*word & !mask) | if value { mask } else { 0 };
        }
    }

    pub fn command_10(&mut self, command: &Instruction<'_>) -> io::Result<i32> {
        if command.opcode() != 0x10 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected Command10",
            ));
        }
        let operand = Reader::new(command.operands)
            .u32(0)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        self.command_10_words(operand, command.argument());
        Ok(0)
    }

    /// The body of [`EventFlags::command_10`], for callers that already hold
    /// the operand word and the argument byte.
    pub fn command_10_words(&mut self, operand: u32, argument: u8) {
        let first = operand & 0xffff;

        let value = operand >> 16;
        let count = command_10_count(argument);
        for bit in 0..count {
            self.set(first.wrapping_add(bit), value & (1 << bit) != 0);
        }
    }
}

pub const fn command_10_count(argument: u8) -> u32 {
    (argument as u32 & 0xf) + 1
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FlagWriteCensus {
    /// Scripts whose payload decoded far enough to be scanned.
    pub scripts: u64,
    /// Scripts `evd::Script::parse` refused.
    pub undecodable: u64,
    /// Instructions walked.
    pub instructions: u64,

    pub command_10: u64,

    pub command_10_argument: BTreeMap<u8, u64>,
    /// `(argument & 0xF) + 1`, 1..=16.
    pub command_10_count: BTreeMap<u32, u64>,
    /// The operand's high halfword, whole.
    pub command_10_value: BTreeMap<u32, u64>,

    pub command_10_value_above_count: u64,

    pub command_10_out_of_range: u64,

    pub command_10_max_index: u32,

    pub command_14_flag_store: u64,

    pub command_14_flag_read: u64,
    /// `((word >> 16) & 0xFF) + 1` for those, 1..=256.
    pub command_14_flag_count: BTreeMap<u32, u64>,
    /// Kind-0 operands whose run is longer than one word, where the engine's
    /// `sllv`/`srl` fold back onto bit 0.
    pub command_14_flag_folded: u64,

    pub command_14_flag_out_of_range: u64,

    pub command_14_triples: BTreeMap<(u8, u8, u8), u64>,
    /// Kind-2 `character parameter` selectors, `word >> 24`, by role.
    pub command_14_character_code: BTreeMap<(u32, bool), u64>,
    /// Kind-3 `system parameter` selectors, `word & 0xFFFF`, by role.
    pub command_14_system_code: BTreeMap<(u32, bool), u64>,
    /// Kind-4 `item parameter` selectors, `word >> 24`, by role.
    pub command_14_item_code: BTreeMap<(u32, bool), u64>,
    /// Kind-5 store selectors (`word & 0xFFFF`) and read components
    /// (`word >> 24`), by role.
    pub command_14_kind_5: BTreeMap<(u32, bool), u64>,

    pub command_0a: u64,
}

impl FlagWriteCensus {
    pub fn scan(&mut self, payload: &[u8], decode_limit: usize, marker_limit: usize) {
        let Ok(script) = evd::Script::parse(payload, decode_limit, marker_limit) else {
            self.undecodable += 1;
            return;
        };
        self.scripts += 1;
        let end = script.payload().len();
        let mut offset = evd::ENTRY_OFFSET;
        while offset + 4 <= end {
            let Ok(instruction) = script.instruction(offset) else {
                break;
            };
            self.instructions += 1;
            self.note(&instruction);
            let next = instruction.next_offset();
            if next <= offset {
                break;
            }
            offset = next;
        }
    }

    /// Count one already-decoded instruction.
    pub fn note(&mut self, instruction: &Instruction<'_>) {
        let words: Vec<u32> = instruction
            .operands
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| u32::from_le_bytes(*chunk))
            .collect();
        match instruction.opcode() {
            0x0a => self.command_0a += 1,
            0x10 => {
                let Some(&word) = words.first() else { return };
                let argument = instruction.argument();
                let count = command_10_count(argument);
                let first = word & 0xffff;
                let value = word >> 16;
                self.command_10 += 1;
                *self.command_10_argument.entry(argument).or_default() += 1;
                *self.command_10_count.entry(count).or_default() += 1;
                *self.command_10_value.entry(value).or_default() += 1;
                if count < 16 && value >> count != 0 {
                    self.command_10_value_above_count += 1;
                }
                let last = first + count - 1;
                if last >= FLAG_LIMIT {
                    self.command_10_out_of_range += 1;
                }
                self.command_10_max_index = self.command_10_max_index.max(last);
            }
            0x14 => {
                let (Some(&control), Some(&destination), Some(&source)) =
                    (words.first(), words.get(1), words.get(2))
                else {
                    return;
                };
                let operator = (control & 7) as u8;
                let destination_kind = ((control >> 4) & 0xf) as u8;
                let source_kind = ((control >> 8) & 0xf) as u8;
                *self
                    .command_14_triples
                    .entry((operator, destination_kind, source_kind))
                    .or_default() += 1;
                for (kind, word, store) in [
                    (destination_kind, destination, true),
                    (source_kind, source, false),
                ] {
                    match kind {
                        2 => {
                            *self
                                .command_14_character_code
                                .entry((word >> 24, store))
                                .or_default() += 1;
                        }
                        3 => {
                            *self
                                .command_14_system_code
                                .entry((word & 0xffff, store))
                                .or_default() += 1;
                        }
                        4 => {
                            *self
                                .command_14_item_code
                                .entry((word >> 24, store))
                                .or_default() += 1;
                        }
                        5 => {
                            let selector = if store { word & 0xffff } else { word >> 24 };
                            *self.command_14_kind_5.entry((selector, store)).or_default() += 1;
                        }
                        _ => {}
                    }
                    if kind != 0 {
                        continue;
                    }
                    if store {
                        self.command_14_flag_store += 1;
                    } else {
                        self.command_14_flag_read += 1;
                    }
                    let count = ((word >> 16) & 0xff) + 1;
                    *self.command_14_flag_count.entry(count).or_default() += 1;
                    if count > 32 {
                        self.command_14_flag_folded += 1;
                    }
                    if (word & 0xffff) + count > FLAG_LIMIT {
                        self.command_14_flag_out_of_range += 1;
                    }
                }
            }
            _ => {}
        }
    }

    /// Fold another payload's census into this one.
    pub fn merge(&mut self, other: &Self) {
        self.scripts += other.scripts;
        self.undecodable += other.undecodable;
        self.instructions += other.instructions;
        self.command_10 += other.command_10;
        self.command_10_value_above_count += other.command_10_value_above_count;
        self.command_10_out_of_range += other.command_10_out_of_range;
        self.command_10_max_index = self.command_10_max_index.max(other.command_10_max_index);
        self.command_14_flag_store += other.command_14_flag_store;
        self.command_14_flag_read += other.command_14_flag_read;
        self.command_14_flag_folded += other.command_14_flag_folded;
        self.command_14_flag_out_of_range += other.command_14_flag_out_of_range;
        self.command_0a += other.command_0a;
        for (key, count) in &other.command_10_argument {
            *self.command_10_argument.entry(*key).or_default() += count;
        }
        for (key, count) in &other.command_10_count {
            *self.command_10_count.entry(*key).or_default() += count;
        }
        for (key, count) in &other.command_10_value {
            *self.command_10_value.entry(*key).or_default() += count;
        }
        for (key, count) in &other.command_14_flag_count {
            *self.command_14_flag_count.entry(*key).or_default() += count;
        }
        for (key, count) in &other.command_14_triples {
            *self.command_14_triples.entry(*key).or_default() += count;
        }
        for (key, count) in &other.command_14_character_code {
            *self.command_14_character_code.entry(*key).or_default() += count;
        }
        for (key, count) in &other.command_14_system_code {
            *self.command_14_system_code.entry(*key).or_default() += count;
        }
        for (key, count) in &other.command_14_item_code {
            *self.command_14_item_code.entry(*key).or_default() += count;
        }
        for (key, count) in &other.command_14_kind_5 {
            *self.command_14_kind_5.entry(*key).or_default() += count;
        }
    }
}
