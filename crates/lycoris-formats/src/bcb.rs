//! Immutable retail ComThink (`1bcb`) node tree and bounded instruction access.
//! USA CheckHeader/InitEngine 0x3D7030/0x3D7CD0 keep code offsets relative to the
//! file base; zero is a missing handler. No control-flow execution occurs here.
use crate::reader::Reader;
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BcbCounts {
    pub globals: usize,
    pub states: usize,
    pub steps: usize,
}

impl BcbCounts {
    pub fn checked_add(self, other: Self) -> io::Result<Self> {
        Ok(Self {
            globals: self
                .globals
                .checked_add(other.globals)
                .ok_or_else(|| invalid("BCB global count overflow"))?,
            states: self
                .states
                .checked_add(other.states)
                .ok_or_else(|| invalid("BCB state count overflow"))?,
            steps: self
                .steps
                .checked_add(other.steps)
                .ok_or_else(|| invalid("BCB step count overflow"))?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BcbLimits {
    pub bytes: usize,
    pub globals: usize,
    pub states: usize,
    pub steps: usize,
}

impl Default for BcbLimits {
    fn default() -> Self {
        Self {
            bytes: 8 * 1024 * 1024,
            globals: 4096,
            states: 16_384,
            steps: 65_536,
        }
    }
}

impl BcbLimits {
    pub fn remaining(self, used: BcbCounts) -> io::Result<Self> {
        Ok(Self {
            bytes: self.bytes,
            globals: self
                .globals
                .checked_sub(used.globals)
                .ok_or_else(|| invalid("BCB global budget exceeded"))?,
            states: self
                .states
                .checked_sub(used.states)
                .ok_or_else(|| invalid("BCB state budget exceeded"))?,
            steps: self
                .steps
                .checked_sub(used.steps)
                .ok_or_else(|| invalid("BCB step budget exceeded"))?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BcbRoot {
    pub every_frame: Option<u32>,
    pub on_global_change: Option<u32>,
    pub init: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BcbState {
    /// Native state number, distinct from its array index.
    pub number: u16,
    pub on_enter: Option<u32>,
    pub every_frame: Option<u32>,
    /// CloseProcess uses this; ChangeState alone does not execute it.
    pub on_exit: Option<u32>,
    steps: Vec<Option<u32>>,
}

impl BcbState {
    pub fn steps(&self) -> &[Option<u32>] {
        &self.steps
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BcbGlobal {
    pub number: u16,
    pub on_enter: Option<u32>,
    pub every_frame: Option<u32>,
    states: Vec<BcbState>,
}

impl BcbGlobal {
    pub fn states(&self) -> &[BcbState] {
        &self.states
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BcbFile {
    pub version: u32,
    pub build_flags: u8,
    pub instruction_flags: u8,
    pub root: BcbRoot,
    pub events: [Option<u32>; 8],
    globals: Vec<BcbGlobal>,
    counts: BcbCounts,
    bytes: Vec<u8>,
}

pub type Bcb = BcbFile;

/// Raw operand words preserve integer, float and register encodings. Flags are
/// interpreted by the VM according to each command's operand positions.
#[derive(Debug, Clone, Copy)]
pub struct BcbInstruction<'a> {
    pub opcode: u16,
    pub flags: u32,
    pub operand_count: u8,
    pub next: u32,
    operands: &'a [u8],
}

impl BcbInstruction<'_> {
    pub fn operand(&self, index: usize) -> io::Result<u32> {
        if index >= usize::from(self.operand_count) {
            return Err(invalid("BCB operand index outside instruction"));
        }
        let at = index
            .checked_mul(4)
            .ok_or_else(|| invalid("BCB operand offset overflow"))?;
        Reader::new(self.operands)
            .u32(at)
            .map_err(|error| invalid(error.to_string()))
    }
}

impl BcbFile {
    pub fn parse(bytes: &[u8], limits: BcbLimits) -> io::Result<Self> {
        if bytes.len() > limits.bytes {
            return Err(invalid("BCB byte budget exceeded"));
        }
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(bytes.len())
            .map_err(io::Error::other)?;
        owned.extend_from_slice(bytes);
        Self::from_owned(owned, limits)
    }

    /// Preparation can transfer a decoded buffer without copying it again.
    pub fn from_owned(bytes: Vec<u8>, limits: BcbLimits) -> io::Result<Self> {
        if bytes.len() > limits.bytes {
            return Err(invalid("BCB byte budget exceeded"));
        }
        let reader = Reader::new(&bytes);
        let header = reader
            .bytes(0, 0x40)
            .map_err(|_| invalid("truncated BCB header"))?;
        if &header[..4] != b"1bcb" {
            return Err(invalid("missing BCB 1bcb magic"));
        }
        let version = reader.u32(4).map_err(|error| invalid(error.to_string()))?;
        if version >> 8 != 0x116 {
            return Err(invalid("unsupported BCB version"));
        }
        let build_flags = header[8];
        if build_flags & 1 != 0 {
            return Err(invalid("debug BCB cannot run in retail build"));
        }
        let instruction_flags = header[9];
        let mut handlers = Vec::new();
        let mut handler = |at| -> io::Result<Option<u32>> {
            let offset = reader.u32(at).map_err(|error| invalid(error.to_string()))?;
            if offset == 0 {
                return Ok(None);
            }
            checked_offset(offset, 4, bytes.len(), "handler")?;
            handlers.try_reserve(1).map_err(io::Error::other)?;
            handlers.push(offset);
            Ok(Some(offset))
        };
        let root = BcbRoot {
            every_frame: handler(0x10)?,
            on_global_change: handler(0x14)?,
            init: handler(0x18)?,
        };
        let mut events = [None; 8];
        for (index, event) in events.iter_mut().enumerate() {
            *event = handler(0x1C + index * 4)?;
        }
        let count = usize::from(reader.u16(10).map_err(|error| invalid(error.to_string()))?);
        let mut counts = BcbCounts {
            globals: count,
            ..BcbCounts::default()
        };
        limits.remaining(counts)?;
        reader
            .bytes(
                0x40,
                count
                    .checked_mul(16)
                    .ok_or_else(|| invalid("BCB global extent overflow"))?,
            )
            .map_err(|_| invalid("BCB global records exceed source"))?;
        let mut globals = Vec::new();
        globals.try_reserve_exact(count).map_err(io::Error::other)?;
        for global in 0..count {
            let at = 0x40 + global * 16;
            let number = reader.u16(at).map_err(|error| invalid(error.to_string()))?;
            let state_count = usize::from(
                reader
                    .u16(at + 2)
                    .map_err(|error| invalid(error.to_string()))?,
            );
            counts = counts.checked_add(BcbCounts {
                globals: 0,
                states: state_count,
                steps: 0,
            })?;
            limits.remaining(counts)?;
            let state_offset = reader
                .u32(at + 4)
                .map_err(|error| invalid(error.to_string()))?;
            let mut states = Vec::new();
            if state_count != 0 {
                let state_bytes = state_count
                    .checked_mul(20)
                    .ok_or_else(|| invalid("BCB state extent overflow"))?;
                let states_at = checked_offset(state_offset, state_bytes, bytes.len(), "state")?;
                states
                    .try_reserve_exact(state_count)
                    .map_err(io::Error::other)?;
                for state in 0..state_count {
                    let at = states_at + state * 20;
                    let number = reader.u16(at).map_err(|error| invalid(error.to_string()))?;
                    let step_count = usize::from(
                        reader
                            .u16(at + 2)
                            .map_err(|error| invalid(error.to_string()))?,
                    );
                    counts = counts.checked_add(BcbCounts {
                        globals: 0,
                        states: 0,
                        steps: step_count,
                    })?;
                    limits.remaining(counts)?;
                    let step_offset = reader
                        .u32(at + 4)
                        .map_err(|error| invalid(error.to_string()))?;
                    let mut steps = Vec::new();
                    if step_count != 0 {
                        let step_bytes = step_count
                            .checked_mul(4)
                            .ok_or_else(|| invalid("BCB step extent overflow"))?;
                        let steps_at =
                            checked_offset(step_offset, step_bytes, bytes.len(), "step")?;
                        steps
                            .try_reserve_exact(step_count)
                            .map_err(io::Error::other)?;
                        for step in 0..step_count {
                            steps.push(handler(steps_at + step * 4)?);
                        }
                    }
                    states.push(BcbState {
                        number,
                        on_enter: handler(at + 8)?,
                        every_frame: handler(at + 12)?,
                        on_exit: handler(at + 16)?,
                        steps,
                    });
                }
            }
            globals.push(BcbGlobal {
                number,
                on_enter: handler(at + 8)?,
                every_frame: handler(at + 12)?,
                states,
            });
        }
        let file = Self {
            version,
            build_flags,
            instruction_flags,
            root,
            events,
            globals,
            counts,
            bytes,
        };
        // Entry points must at least contain one complete instruction. Further
        // flow, including computed GoTo targets, uses the same bounded decoder.
        for offset in handlers {
            file.decode_instruction(offset)?;
        }
        Ok(file)
    }

    pub fn globals(&self) -> &[BcbGlobal] {
        &self.globals
    }
    pub fn counts(&self) -> BcbCounts {
        self.counts
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Owned structure and Vec capacities, excluding allocator bookkeeping.
    pub fn retained_bytes(&self) -> usize {
        let globals = self
            .globals
            .capacity()
            .saturating_mul(std::mem::size_of::<BcbGlobal>());
        self.globals.iter().fold(
            std::mem::size_of::<Self>()
                .saturating_add(self.bytes.capacity())
                .saturating_add(globals),
            |total, global| {
                let states = global
                    .states
                    .capacity()
                    .saturating_mul(std::mem::size_of::<BcbState>());
                let steps = global.states.iter().fold(0usize, |total, state| {
                    total.saturating_add(
                        state
                            .steps
                            .capacity()
                            .saturating_mul(std::mem::size_of::<Option<u32>>()),
                    )
                });
                total.saturating_add(states).saturating_add(steps)
            },
        )
    }

    pub fn instruction(&self, pc: u32) -> io::Result<BcbInstruction<'_>> {
        self.decode_instruction(pc)
    }

    /// USA DoCommand 0x3D8E60 skips eight debug bytes, then a four-byte extended
    /// flags field when len bit7 is set (only its low u16 contributes to flags).
    pub fn decode_instruction(&self, pc: u32) -> io::Result<BcbInstruction<'_>> {
        let start = checked_offset(pc, 4, self.bytes.len(), "instruction")?;
        let mut at = start
            .checked_add(if self.instruction_flags & 2 != 0 {
                8
            } else {
                0
            })
            .ok_or_else(|| invalid("BCB debug prefix extent overflow"))?;
        let reader = Reader::new(&self.bytes);
        let header = reader
            .bytes(at, 4)
            .map_err(|_| invalid("truncated BCB instruction header"))?;
        let opcode = u16::from_le_bytes([header[0], header[1]]);
        let operand_count = header[2] & 0x7F;
        let mut flags = u32::from(header[3]);
        at = at
            .checked_add(4)
            .ok_or_else(|| invalid("BCB instruction offset overflow"))?;
        if header[2] & 0x80 != 0 {
            let extension = reader
                .bytes(at, 4)
                .map_err(|_| invalid("truncated BCB extended flags"))?;
            flags |= u32::from(u16::from_le_bytes([extension[0], extension[1]])) << 8;
            at = at
                .checked_add(4)
                .ok_or_else(|| invalid("BCB flags extent overflow"))?;
        }
        let length = usize::from(operand_count) * 4;
        let operands = reader
            .bytes(at, length)
            .map_err(|_| invalid("truncated BCB instruction operands"))?;
        let next = u32::try_from(
            at.checked_add(length)
                .ok_or_else(|| invalid("BCB next offset overflow"))?,
        )
        .map_err(|_| invalid("BCB next offset exceeds u32"))?;
        Ok(BcbInstruction {
            opcode,
            flags,
            operand_count,
            next,
            operands,
        })
    }
}

fn checked_offset(offset: u32, length: usize, bytes: usize, kind: &str) -> io::Result<usize> {
    let at = usize::try_from(offset).map_err(|_| invalid(format!("BCB {kind} offset overflow")))?;
    // Native handlers and tree records contain aligned lw operands. The complete
    // USA corpus uses four-byte aligned file offsets for both.
    if at < 0x40 || at & 3 != 0 {
        return Err(invalid(format!("invalid BCB {kind} offset {offset}")));
    }
    crate::reader::checked_range(at, length, bytes)
        .map_err(|_| invalid(format!("BCB {kind} extent exceeds source")))?;
    Ok(at)
}

#[cfg(test)]
#[path = "../tests/unit/bcb/tests.rs"]
mod tests;
