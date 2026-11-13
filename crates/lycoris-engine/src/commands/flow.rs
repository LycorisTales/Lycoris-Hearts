//! Operand decoding for the control-flow, entry and chaining commands.
//!
//! Each function here is pure: it turns a [`DecodedCommand`] into the fields
//! its handler reads. Applying them to slots is [`crate::interpreter`]'s job.
use super::DecodedCommand;
use lycoris_formats::evd::Instruction;
use std::io;

/// Operand words the handler for `opcode` reads straight from the script
/// stream, whatever the header's count says: the furthest word any argument
/// form reads. Zero for the handlers that never read through that cursor
/// (0x00, 0x0A, 0x0E's callback takes the address only, 0x13, 0x41..0x44,
/// 0x58, 0x5A, 0x69, 0x71, 0x78, 0x7A, 0x7D, 0x82, 0x8A) and for 0x56, which
/// sizes its records from the count. The interpreter hands these handlers a
/// [`DecodedCommand::reading_stream`] view of that many words, so a modded
/// command whose count is shorter than its header bits ask for still reads
/// the words that follow. None of these handlers tests the count.
pub fn stream_words(opcode: u8) -> usize {
    match opcode {
        // Commands 0x01 and 0x04: word 0; the condition pair when its top byte is
        // set; the character word with argument bit 4.
        0x01 | 0x04 => 4,
        // Command 0x0B: word 0, the condition pair and the character word.
        0x0b => 4,
        // Command 0x03: words 0 and 1, and the inline object name from word 1 on,
        // passed to the node search; `inline_object_name` takes its first 16 bytes.
        0x03 => 5,
        // Command 0x05: the condition pair when the argument is set. The count is
        // only passed on to command 0x00.
        0x05 => 2,
        // Commands 0x06, 0x1D and 0x10 read word 0, and 0x0D reads word 0 by
        // selector. 0x0D's resume cursor does use the count, which `operand_count`
        // still carries.
        0x06 | 0x1d | 0x0d | 0x10 => 1,
        // Command 0x02: word 0, then the condition pair when its top byte is set.
        0x02 => 3,
        // Command 0x14: the control word, then the destination and source words
        // through the same cursor.
        0x14 => 3,
        // Command 0x15: the default word with argument bit 0, then the default
        // object name.
        0x15 => 5,
        // Command 0x19: the character word with argument bit 0, the item word and
        // the mark word with bit 5.
        0x19 => 3,
        // Command 0x1A: the character word with argument bit 0 and the item word.
        0x1a => 2,
        // Command 0x11 reads words 0..1; 0x12 and 0x18 read word 0, 0x1E a halfword
        // and 0x1F a float.
        0x11 => 2,
        0x12 | 0x18 | 0x1e | 0x1f => 1,
        // Command 0x16: every optional word its argument bits select.
        0x16 => 9,
        // Command 0x17: the character word, then up to word 3.
        0x17 => 4,
        // Command 0x1B: the message words, the last a halfword.
        0x1b => 9,
        // Command 0x1C: word 0 with argument bits 0..1, then the vectors bits 2 and
        // 3 select.
        0x1c => 7,
        // Background: 0x40 reads word 0 and 0x48 byte 0; 0x4D's inline name starts
        // at word 2. The 16-byte inline names count whole: 0x45 from word 1 (play
        // animation), 0x46/0x47 from word 0 (stop animation, visibility, light and
        // shadow), 0x4B from word 0 then the speed, 0x4E word 0 then the name.
        0x40 | 0x48 => 1,
        0x49 => 4,
        0x46 | 0x47 => 4,
        0x4b | 0x4c | 0x4e => 5,
        0x4f => 7,
        0x45 | 0x4a => 8,
        0x4d => 25,
        // Camera: 0x55's capture name starts at word 2 or 3.
        0x50 | 0x51 => 1,
        0x53 | 0x59 => 3,
        0x54 => 4,
        0x57 => 8,
        0x52 => 12,
        0x55 => 16,
        // Sprites and fades: 0x63 with argument bit 7 clear, 0x62 to its tail word.
        // 0x68: the AA pair with argument bit 0, then the control word, four flag
        // words, the four-word block and up to 15 rows of three, the count from the
        // control's top nibble.
        0x60 | 0x61 | 0x63 | 0x65 | 0x66 => 1,
        0x64 | 0x67 => 2,
        0x6a => 4,
        0x62 => 13,
        0x68 => 2 + 1 + 4 + 4 + 15 * 3,
        // Sound: 0x79's listener name starts at word 0 or 1, 0x75's SE name at word
        // 3 or 4.
        0x72..=0x74 => 1,
        0x70 | 0x76 => 2,
        0x7c => 3,
        0x75 => 8,
        0x79 => 10,
        // Vibration and messages: 0x8F counts sub-mode 1 here; sub-mode 0's text is
        // `command_stream_words`.
        0x80 | 0x81 | 0x83 | 0x88 | 0x8f => 1,
        0x89 | 0x8b => 2,
        0x8e => 3,
        // Persons: 0xC7 reads its character word first.
        0xc3 | 0xc5 => 1,
        0xc0 | 0xc1 | 0xc6 => 2,
        0xc4 | 0xc7 => 3,
        // Battle: 0xD6 reads a character word; 0xD1's node name starts at word 0 or
        // 1; 0xD0 reads two character words, a word, six list bytes, byte 7 and the
        // word at byte 8.
        0xd3 => 1,
        0xd2 => 2,
        0xd4 => 3,
        0xd5 => 4,
        0xd1 | 0xd6 => 5,
        0xd0 => 6,
        // The actor family (0x20..0x3B, 0xA0) and the character placement commands
        // (0xE0..0xE2) read every operand through the stream cursor and never test
        // the count; the longest read is 0x39's 31 character words. 0x28 sizes its
        // points from the count instead (`command_stream_words`).
        0x20..=0x27 | 0x29..=0x3b | 0xa0 | 0xe0..=0xe2 => ACTOR_STREAM_WORDS,
        _ => 0,
    }
}

/// The stream view every actor-family handler reads from; longer than any of
/// their reads, so each word past a short count is the script's next word.
const ACTOR_STREAM_WORDS: usize = 64;

/// [`stream_words`] for one command. Command 0x28 keeps the header count and
/// reads `count / 3` points of three words after the character word (argument
/// bit 0), so its stream view depends on the header. Command 0x8F sub-mode 0
/// prints text straight from the cursor to the NUL, so that view runs through
/// the word holding the NUL (as does 0xD1's inline name).
pub fn command_stream_words(command: &DecodedCommand, payload: &[u8]) -> usize {
    match command.opcode {
        0x28 => usize::from(command.argument & 1) + usize::from(command.operand_count) / 3 * 3,
        0x8f if command.argument >> 5 == 0 => terminated_words(payload, command.offset + 4),
        // Command 0xD1 name mode 1 searches for the name at the cursor, past the
        // character word argument bit 0 reads, up to its NUL; `ScaleCommand::decode`
        // does too.
        0xd1 if (command.argument >> 1) & 3 == 1 => {
            let first = usize::from(command.argument & 1);
            let name = terminated_words(payload, command.offset + 4 + first * 4);
            stream_words(0xd1).max(first + name)
        }
        opcode => stream_words(opcode),
    }
}

/// Words from byte `start` of `payload` through the first one holding a NUL
/// byte; the rest of the payload when none does.
fn terminated_words(payload: &[u8], start: usize) -> usize {
    let text = payload.get(start..).unwrap_or_default();
    text.iter()
        .position(|&byte| byte == 0)
        .map_or(text.len(), |nul| nul + 1)
        .div_ceil(4)
}

/// An [`Instruction`] whose operands run on into the script stream, for the
/// handlers that decode from the raw instruction: at least `words` words when
/// the script has them, as [`DecodedCommand::reading_stream`] builds them.
/// The header keeps the declared count, and the advance follows it.
pub fn stream_instruction<'a>(
    instruction: &Instruction<'a>,
    payload: &'a [u8],
    words: usize,
) -> Instruction<'a> {
    let declared = instruction.operands;
    let start = instruction.offset.saturating_add(4);
    let wanted = words.saturating_mul(4);
    let available = payload.len().saturating_sub(start) / 4 * 4;
    let operands = if instruction.opcode() >= 0xf0 || declared.len() >= wanted {
        declared
    } else {
        payload
            .get(start..start + wanted.min(available))
            .filter(|stream| stream.len() > declared.len())
            .unwrap_or(declared)
    };
    Instruction {
        offset: instruction.offset,
        header: instruction.header,
        operands,
    }
}

fn expect(command: &DecodedCommand, opcode: u8) -> io::Result<()> {
    if command.opcode != opcode {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("expected opcode {opcode:#04x}, got {:#04x}", command.opcode),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
    // Zero and 0x8000 pass to the script loader unchanged.
    Ok(LoadScriptFile {
        id: id as i32,
        high_table,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
        // Declared words only: a stream view's borrowed words are not the
        // command's own.
        extra_words: usize::from(command.operand_count)
            .min(command.operands.len())
            .saturating_sub(index),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TriggerAction {
    /// `arg >> 6` of 0 or 1: install into the first free record.
    Install,

    CheckNow,

    ClearMatching,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TriggerObjectName {
    Inline([u8; 16]),

    SlotDefault,

    Root,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
