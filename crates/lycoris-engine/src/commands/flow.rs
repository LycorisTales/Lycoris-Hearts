//! Operand decoding for the control-flow, entry and chaining commands.
//!
//! Each function here is pure: it turns a [`DecodedCommand`] into the fields
//! its handler reads, with the debug address of the instruction that proves
//! each field. Applying them to slots is [`crate::interpreter`]'s job.
use super::DecodedCommand;
use std::io;

fn expect(command: &DecodedCommand, opcode: u8) -> io::Result<()> {
    if command.opcode != opcode {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("expected opcode {opcode:#04x}, got {:#04x}", command.opcode),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadScriptFile {
    pub id: i32,
    pub high_table: bool,
}

pub fn command_06(command: &DecodedCommand) -> io::Result<LoadScriptFile> {
    expect(command, 0x06)?;
    let high_table = command.argument & 1 != 0;
    let mut id = command.word(0)? & 0x7fff;
    if high_table {
        id |= 0x8000;
    }
    Ok(LoadScriptFile {
        id: if id & 0x7fff == 0 { -1 } else { id as i32 },
        high_table,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndIf {
    pub condition_id: u8,
    pub condition: Option<u64>,
}

pub fn command_05(command: &DecodedCommand) -> io::Result<EndIf> {
    expect(command, 0x05)?;
    let condition_id = command.argument;
    Ok(EndIf {
        condition_id,
        condition: if condition_id == 0 {
            None
        } else {
            Some(command.condition_payload(0)?)
        },
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartScript {
    pub mode: u8,
    pub condition_id: u8,

    pub inherit: u8,
    pub script: u16,
    pub condition: Option<u64>,
    pub character_word: Option<u32>,
    /// `arg & 0x80`.
    pub wait_for_started: bool,

    pub extra_words: usize,
}

pub fn start_script(command: &DecodedCommand) -> io::Result<StartScript> {
    if !matches!(command.opcode, 0x01 | 0x04) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "expected opcode 0x01 or opcode 0x04, got {:#04x}",
                command.opcode
            ),
        ));
    }
    let word0 = command.word(0)?;
    let condition_id = (word0 >> 24) as u8;
    let mut index = 1usize;
    let condition = if condition_id == 0 {
        None
    } else {
        let payload = command.condition_payload(1)?;
        index = 3;
        Some(payload)
    };
    let character_word = if command.argument & 0x10 != 0 {
        let word = command.word(index)?;
        index += 1;
        Some(word)
    } else {
        None
    };
    Ok(StartScript {
        mode: command.argument & 0x0f,
        condition_id,
        inherit: (word0 >> 16) as u8,
        script: word0 as u16,
        condition,
        character_word,
        wait_for_started: command.argument & 0x80 != 0,
        extra_words: command.operands.len().saturating_sub(index),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopScript {
    pub mode: u8,
    pub condition_id: u8,
    pub script: u16,
    pub condition: Option<u64>,
    /// Present only for modes 2 and 4 with `arg & 0x10`.
    pub character_word: Option<u32>,
}

pub fn command_0b(command: &DecodedCommand) -> io::Result<StopScript> {
    expect(command, 0x0b)?;
    let word0 = command.word(0)?;
    let condition_id = (word0 >> 24) as u8;
    let condition = if condition_id == 0 {
        None
    } else {
        Some(command.condition_payload(1)?)
    };
    let mode = command.argument & 0x0f;
    let index = if condition_id == 0 { 1 } else { 3 };
    let character_word = if matches!(mode, 2 | 4) && command.argument & 0x10 != 0 {
        Some(command.word(index)?)
    } else {
        None
    };
    Ok(StopScript {
        mode,
        condition_id,
        script: word0 as u16,
        condition,
        character_word,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerAction {
    /// `arg >> 6` of 0 or 1: install into the first free record.
    Install,

    CheckNow,

    ClearMatching,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerObjectName {
    Inline([u8; 16]),

    SlotDefault,

    Root,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TriggerBuild {
    pub action: TriggerAction,
    pub record: crate::wait::TriggerRecord,

    pub unresolved_payload: Option<u32>,

    pub object_name: Option<TriggerObjectName>,
}

pub fn command_03(command: &DecodedCommand) -> io::Result<TriggerBuild> {
    expect(command, 0x03)?;
    let word0 = command.word(0)?;
    let kind = word0 as u8;
    let flags = (word0 >> 16) as u16;
    let mut record = crate::wait::TriggerRecord {
        loading: Default::default(),
        kind,
        argument: command.argument,
        flags,
        payload: 0,
    };
    let mut unresolved = None;
    let mut object_name = None;
    match kind {
        0x01 | 0x07 | 0x0c => record.payload = command.word(1)?,

        0x0b => {
            if flags == 2 {
                record.payload = command.word(1)?;
            }
        }

        0x06 => unresolved = Some(command.word(1)?),

        0x0a => {
            object_name = Some(match command.argument & 3 {
                1 => TriggerObjectName::Inline(inline_object_name(command, 1)),
                2 => TriggerObjectName::SlotDefault,
                _ => TriggerObjectName::Root,
            });
        }
        _ => {}
    }
    Ok(TriggerBuild {
        action: match command.argument >> 6 {
            2 => TriggerAction::CheckNow,
            3 => TriggerAction::ClearMatching,
            _ => TriggerAction::Install,
        },
        record,
        unresolved_payload: unresolved,
        object_name,
    })
}

fn inline_object_name(command: &DecodedCommand, first: usize) -> [u8; 16] {
    let mut name = [0u8; 16];
    for (index, chunk) in name.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let Some(word) = command.operands.get(first + index) else {
            break;
        };
        *chunk = word.to_le_bytes();
    }
    name
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarkerSeek {
    pub selector: u8,

    pub advance_if_lower: bool,

    pub marker_kind: u8,
}

pub const DAY_CLOCK_TICKS: i32 = 0x004F_1A00;

pub fn command_0d(command: &DecodedCommand) -> io::Result<MarkerSeek> {
    expect(command, 0x0d)?;
    Ok(MarkerSeek {
        selector: command.argument & 7,
        advance_if_lower: (command.argument >> 3) & 1 != 0,
        marker_kind: command.argument >> 5,
    })
}

pub fn clock_index(clock: i32) -> i32 {
    clock.wrapping_rem(DAY_CLOCK_TICKS) / 60
}

pub fn flag_run_index(word0: u32, mut flag: impl FnMut(u32) -> bool) -> u32 {
    let first = word0 & 0xffff;
    let count = (word0 >> 16) + 1;
    let mut result = 0u32;
    for bit in 0..count {
        result |= u32::from(flag(first.wrapping_add(bit))) << (bit & 31);
    }
    result
}

pub fn command_1d(command: &DecodedCommand) -> io::Result<f32> {
    expect(command, 0x1d)?;
    Ok(f32::from_bits(command.word(0)?))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marker {
    /// Header bits 28-30.
    pub mode: u32,
    /// Header bits 8-27.
    pub value: u32,
}

pub fn command_f0(command: &DecodedCommand) -> io::Result<Marker> {
    expect(command, 0xf0)?;
    Ok(Marker {
        mode: (command.header >> 28) & 7,
        value: (command.header >> 8) & 0xf_ffff,
    })
}
