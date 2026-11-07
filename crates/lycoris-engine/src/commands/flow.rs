//! Operand decoding for the control-flow, entry and chaining commands.
//!
//! Each function here is pure: it turns a [`DecodedCommand`] into the fields
//! its handler reads, with the debug address of the instruction that proves
//! each field. Applying them to slots is [`crate::interpreter`]'s job.
use super::DecodedCommand;
use lycoris_formats::evd::Instruction;
use std::io;

/// Operand words the engine's handler for `opcode` reads straight from the
/// script stream, whatever the header's count says: the furthest word any
/// argument form loads through SCR+0C. Zero for the handlers that never read
/// through that cursor (0x00, 0x0A, 0x0E's callback takes the address only,
/// 0x13, 0x41..0x44, 0x58, 0x5A, 0x69, 0x71, 0x78, 0x7A, 0x7D, 0x82, 0x8A)
/// and for 0x56, which sizes its records from the count (USA 0x2D63BC). The
/// interpreter hands these handlers a [`DecodedCommand::reading_stream`]
/// view of that many words, so a modded command whose count is shorter than
/// its header bits ask for decodes as it does on the console. None of these
/// handlers tests the count in `t0` for its reads.
pub fn stream_words(opcode: u8) -> usize {
    match opcode {
        // USA Command_01 0x2CDD98 / Command_04 0x2CD670: word 0; the
        // condition pair when its top byte is set (0x2CDDAC / 0x2CD684); the
        // character word with argument bit 4 (0x2CDDCC / 0x2CD6A4).
        0x01 | 0x04 => 4,
        // USA Command_0b: word 0 0x2CD374, condition pair 0x2CD388, character
        // word 0x2CD40C.
        0x0b => 4,
        // USA Command_03: word 0 0x2CD9B0, word 1 0x2CDA18, and the inline
        // object name whose address (word 1 on) 0x2CDABC passes to the node
        // search; `inline_object_name` takes its first 16 bytes.
        0x03 => 5,
        // USA Command_05 0x2CD5B8..0x2CD5BC: the condition pair when the
        // argument is set. The count is only passed on to Command_00.
        0x05 => 2,
        // USA Command_06 0x2CD550, Command_1d 0x2CA50C, Command_0d word 0 by
        // selector (0x2CD164, 0x2CD168, 0x2CD1C4). Command_0d's resume cursor
        // does use the count (kept in s7 from 0x2CD100), which
        // `operand_count` still carries. Command_10 word 0 0x2CD018.
        0x06 | 0x1d | 0x0d | 0x10 => 1,
        // USA Command_02: word 0 0x2CDCAC, the condition pair 0x2CDCC0/C4
        // when its top byte is set.
        0x02 => 3,
        // USA Command_14: control 0x2CC1D4, then the destination and source
        // words through the same cursor (0x2CC210 loop).
        0x14 => 3,
        // USA Command_15: the default word with argument bit 0 (0x2CC0F0),
        // then the object name SetDefaultObjectName copies (0x2CC134..).
        0x15 => 5,
        // USA Command_19: the character word with argument bit 0 (0x2CB758),
        // the item word (0x2CB804) and the mark word with bit 5 (0x2CB824).
        0x19 => 3,
        // USA Command_1a: the character word with argument bit 0 (0x2CB4F0)
        // and the item word (0x2CB52C).
        0x1a => 2,
        // USA Command_11 words 0..1 (0x2CCD10); Command_12 word 0 (0x2CC940),
        // Command_18 word 0 (0x2CBA68), Command_1e's halfword (0x2CA4BC),
        // Command_1f's float (0x2CA464).
        0x11 => 2,
        0x12 | 0x18 | 0x1e | 0x1f => 1,
        // USA Command_16: every optional word its argument bits select, the
        // last at 0x2CC060.
        0x16 => 9,
        // USA Command_17: the character word GetCharacterID loads (0x2CBBCC),
        // then up to 0x2CBC08.
        0x17 => 4,
        // USA Command_1b: the message words, the last halfword at 0x2CAB78.
        0x1b => 9,
        // USA Command_1c: word 0 with argument bits 0..1 (0x2CA558), then the
        // vectors bits 2 and 3 select (0x2CA624..0x2CA640, 0x2CA65C..0x2CA678).
        0x1c => 7,
        // Background: Command_40 word 0 (0x2D5B08), Command_48 byte 0
        // (0x2D54E4), Command_49 to 0x2D5464, Command_4a to 0x2D53DC,
        // Command_4c to 0x2D52D4, Command_4d to 0x2D5088 (the inline name from
        // word 2, 0x2D4D98), Command_4f to 0x2D4878. The 16-byte inline names
        // count whole: Command_45 from word 1 (PlayAnimation 0x2D58EC, its
        // last word 0x2D5880), Command_46/47 from word 0 (StopAnimation
        // 0x2D5758, SetBgVisibility 0x2D56B0, SetLightShadowEnable 0x2D56D4),
        // Command_4b from word 0 then the speed (0x2D5354, 0x2D534C),
        // Command_4e word 0 (0x2D4984) then the name (SearchName 0x2D4A20).
        0x40 | 0x48 => 1,
        0x49 => 4,
        0x46 | 0x47 => 4,
        0x4b | 0x4c | 0x4e => 5,
        0x4f => 7,
        0x45 | 0x4a => 8,
        0x4d => 25,
        // Camera: Command_50 (0x2D777C), Command_51 (0x2D7658), Command_53
        // (0x2D6EE4), Command_59 (0x2D5C64/0x2D5E94), Command_54 (0x2D6908),
        // Command_57 (0x2D6018), Command_52 (0x2D7404), Command_55 (0x2D6818;
        // the capture name from word 2 or 3, 0x2D6510).
        0x50 | 0x51 => 1,
        0x53 | 0x59 => 3,
        0x54 => 4,
        0x57 => 8,
        0x52 => 12,
        0x55 => 16,
        // Sprites and fades: Command_60 (0x2D8920), Command_61 (0x2D88D0),
        // Command_63 with argument bit 7 clear (0x2D8334), Command_65
        // (0x2D8068), Command_66 (0x2D8028), Command_64 (0x2D80F8), Command_67
        // (0x2D7E58), Command_6a (0x2D7844), Command_62 (its tail word
        // 0x2D8754). Command_68: the AA pair with argument bit 0 (0x2D7A00),
        // then the control word (0x2D7A64), four flag words (0x2D7A90..
        // 0x2D7AF4), the four-word block (0x2D7B14..0x2D7B28) and up to 15
        // rows of three, the count from the control's top nibble (0x2D7B48,
        // rows 0x2D7B98/0x2D7CC8).
        0x60 | 0x61 | 0x63 | 0x65 | 0x66 => 1,
        0x64 | 0x67 => 2,
        0x6a => 4,
        0x62 => 13,
        0x68 => 2 + 1 + 4 + 4 + 15 * 3,
        // Sound: Command_70 (0x2D94AC), Command_76 (0x2D8D40/0x2D8DC0),
        // Command_72 (0x2D9410), Command_73 (0x2D93D8), Command_74
        // (0x2D9344), Command_7c (0x2D89C8), Command_79 (0x2D8C38; the
        // listener name from word 0 or 1, 0x2D8BA8/0x2D8BC0), Command_75 (the
        // SE name from word 3 or 4, SearchName 0x2D90D8/0x2D9250).
        0x72..=0x74 => 1,
        0x70 | 0x76 => 2,
        0x7c => 3,
        0x75 => 8,
        0x79 => 10,
        // Vibration and messages: Command_80 (0x2D9C30), Command_81
        // (0x2D9A98), Command_83 (0x2D9A18), Command_88 (0x2D99E4), Command_89
        // (0x2D9968), Command_8b (0x2D97A8), Command_8e (0x2D96C8), Command_8f
        // sub-mode 1 (0x2D95DC; sub-mode 0's text is `command_stream_words`).
        0x80 | 0x81 | 0x83 | 0x88 | 0x8f => 1,
        0x89 | 0x8b => 2,
        0x8e => 3,
        // Persons: Command_c3 (0x2DAC90), Command_c5 (0x2DA8D8), Command_c0
        // (0x2DB068), Command_c1 (0x2DAE90), Command_c6 (0x2DA814),
        // Command_c4 (0x2DABB4), Command_c7 (GetCharacterID 0x2DA5EC/
        // 0x2DA684, then 0x2DA68C).
        0xc3 | 0xc5 => 1,
        0xc0 | 0xc1 | 0xc6 => 2,
        0xc4 | 0xc7 => 3,
        // Battle: Command_d3 (0x2DB768), Command_d2 (0x2DB8AC), Command_d4
        // (0x2DB664), Command_d5 (0x2DB4F4), Command_d6 (GetCharacterID
        // 0x2DB2AC), Command_d1 (the node name from word 0 or 1, SearchName
        // 0x2DC970), Command_d0 (two GetCharacterID words 0x2DCA2C/0x2DCA7C,
        // the word at 0x2DCAFC, then six list bytes 0x2DCCB8, byte 7
        // 0x2DCBC0 and the word at +8 0x2DCBF0).
        0xd3 => 1,
        0xd2 => 2,
        0xd4 => 3,
        0xd5 => 4,
        0xd1 | 0xd6 => 5,
        0xd0 => 6,
        // The actor family (0x20..0x3B, 0xA0) and the CharaPut commands
        // (0xE0..0xE2) load every operand through SCR+0C and never test the
        // count; the longest read is 0x39's 31 character words. 0x28 sizes
        // its points from the count instead (`command_stream_words`).
        0x20..=0x27 | 0x29..=0x3b | 0xa0 | 0xe0..=0xe2 => ACTOR_STREAM_WORDS,
        _ => 0,
    }
}

/// The stream view every actor-family handler reads from; longer than any of
/// their reads, so each word past a short count is the script's next word.
const ACTOR_STREAM_WORDS: usize = 64;

/// [`stream_words`] for one command. USA Command_28 keeps the header count
/// (0x2D3144) and reads `count / 3` points of three words (0x2D31A8..
/// 0x2D31B8) after the character word GetCharacterID loads with argument
/// bit 0 (0x2D3148), so its stream view depends on the header. USA
/// Command_8f sub-mode 0 hands the cursor itself to
/// CTextMessage::TextOutforSJIS (0x2D95C8/0x2D95CC), which reads its text
/// to the NUL, so that view runs through the word holding the NUL (as does
/// Command_d1's inline name).
pub fn command_stream_words(command: &DecodedCommand, payload: &[u8]) -> usize {
    match command.opcode {
        0x28 => usize::from(command.argument & 1) + usize::from(command.operand_count) / 3 * 3,
        0x8f if command.argument >> 5 == 0 => terminated_words(payload, command.offset + 4),
        // USA Command_d1 name mode 1 hands the cursor, past the character
        // word argument bit 0 reads, to CSsfHandler::SearchName (0x2DC970),
        // which reads the name to its NUL; `ScaleCommand::decode` does too.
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
    // USA Command_06 2CD540..2CD560 passes 0 and 0x8000 to LoadScriptFile
    // unchanged; only the DEBUG build (2EB480) turns a zero id into -1.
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
