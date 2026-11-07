pub mod actor_requests;
pub mod actor_semantics;
pub mod flow;
pub mod request;
pub mod table;

use lycoris_formats::{evd::Instruction, reader::Reader};
use std::io;

/// One command as the engine presents it to a handler.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DecodedCommand {
    /// Byte offset of the header word inside the EVD payload.
    pub offset: usize,
    pub header: u32,
    pub opcode: u8,

    pub argument: u8,

    pub operand_count: u8,

    pub keep_going: bool,
    /// The operand words, little-endian, in stream order.
    pub operands: Vec<u32>,
}

impl DecodedCommand {
    pub fn from_instruction(instruction: &Instruction<'_>) -> io::Result<Self> {
        let reader = Reader::new(instruction.operands);
        let count = instruction.operands.len() / 4;
        let mut operands = Vec::new();
        operands
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        for index in 0..count {
            operands.push(
                reader
                    .u32(index * 4)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
            );
        }
        Ok(Self {
            offset: instruction.offset,
            header: instruction.header,
            opcode: instruction.opcode(),
            argument: instruction.argument(),
            operand_count: (instruction.header >> 8) as u8,
            keep_going: instruction.keep_going(),
            operands,
        })
    }

    /// Operand word `index`, or an error naming the command. A handler that
    /// reads its words straight from the script stream, whatever the count,
    /// is handed a [`Self::reading_stream`] view, so the words past a short
    /// count are the stream's, as on the console; an index past that view
    /// (past the script itself) is refused.
    pub fn word(&self, index: usize) -> io::Result<u32> {
        self.operands.get(index).copied().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "opcode {:#04x} at byte {:#x} has {} operand words; word {index} was read",
                    self.opcode,
                    self.offset,
                    self.operands.len()
                ),
            )
        })
    }

    /// This command as a handler that ignores the count reads it.
    ///
    /// `StepProcess` (USA `0x2C59D0`..`0x2C5A54`) steps the cursor past the
    /// header, calls the handler with the count in `t0` and the cursor on the
    /// first operand, and adds `count * 4` only after the handler returns.
    /// Handlers such as `Command_01` (`0x2CDD94`..`0x2CDDCC`) load their words
    /// through that cursor and never test `t0`, so a command whose count is
    /// shorter than what its header bits ask for reads the words that follow
    /// it in the script. The view holds at least `words` operand words when
    /// the script has them: the declared ones, then the stream words after
    /// them, never a byte past `payload`. `operand_count` and the header keep
    /// the declared count, and the interpreter still advances by it.
    pub fn reading_stream(&self, payload: &[u8], words: usize) -> Self {
        let mut view = self.clone();
        if self.opcode >= 0xf0 {
            return view;
        }
        let reader = Reader::new(payload);
        while view.operands.len() < words {
            let Some(at) = view
                .operands
                .len()
                .checked_mul(4)
                .and_then(|bytes| bytes.checked_add(4))
                .and_then(|bytes| self.offset.checked_add(bytes))
            else {
                break;
            };
            let Ok(word) = reader.u32(at) else {
                break;
            };
            view.operands.push(word);
        }
        view
    }

    /// The 64-bit condition payload the callers load with one `ld`: word `n`
    /// in the low half, word `n + 1` in the high half.
    pub fn condition_payload(&self, index: usize) -> io::Result<u64> {
        Ok(u64::from(self.word(index)?) | (u64::from(self.word(index + 1)?) << 32))
    }

    /// The static row for this opcode.
    pub fn info(&self) -> table::CommandInfo {
        table::info(self.opcode)
    }

    pub fn ordinary_next(&self) -> usize {
        if self.opcode >= 0xf0 {
            self.offset + 4
        } else {
            // `operands` holds words; the advance is `count * 4` bytes.
            self.offset + 4 + self.operands.len() * 4
        }
    }
}
