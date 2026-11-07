use super::packet::SpeakerEntry;
use crate::commands::DecodedCommand;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AttachMode {
    None,

    CharacterActData,

    ScriptMessages,

    MapMessages,
}

impl AttachMode {
    #[must_use]
    pub const fn from_bits(mode: u8) -> Self {
        match mode & 3 {
            0 => Self::None,
            1 => Self::CharacterActData,
            2 => Self::ScriptMessages,
            _ => Self::MapMessages,
        }
    }

    #[must_use]
    pub const fn file_slot(self) -> i8 {
        match self {
            Self::None => 1,
            Self::CharacterActData => 0,
            Self::ScriptMessages => 2,
            Self::MapMessages => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TalkRmfRequest {
    pub attach_mode: AttachMode,

    /// AttachMessageData's character: word0 with argument bit0, otherwise
    /// the caller's default (USA2D990C..2D992C).
    pub character: SpeakerEntry,
    pub explicit_character: bool,
    /// RmfStart's t1/t2, always `SCR_DATA+0x10`/`+0x12` (USA2D997C/2D9984);
    /// it replaces every character-0 speaker (2EC330..2EC340).
    pub speaker_default: SpeakerEntry,

    pub packet: u16,

    pub raise_obi: bool,

    pub argument5: bool,
}

impl TalkRmfRequest {
    /// `SCR_DATA+0x10`/`+0x12` are the caller's, because the interpreter owns
    /// the slot and this module does not.
    pub fn decode(command: &DecodedCommand, slot_default: SpeakerEntry) -> io::Result<Self> {
        if command.opcode != 0x89 {
            return Err(unexpected(command.opcode, 0x89));
        }
        let argument = command.argument;
        let explicit_character = argument & 1 != 0;
        let (character, packet_word) = if explicit_character {
            let word = command.word(0)?;
            (
                SpeakerEntry {
                    character: (word & 0xFFFF) as u16,
                    variant: ((word >> 16) & 0xFF) as u16,
                },
                command.word(1)?,
            )
        } else {
            (slot_default, command.word(0)?)
        };
        Ok(Self {
            attach_mode: AttachMode::from_bits((argument >> 1) & 3),
            character,
            explicit_character,
            speaker_default: slot_default,
            packet: (packet_word & 0xFFFF) as u16,
            raise_obi: (argument >> 6) & 1 != 0,
            argument5: (argument >> 7) & 1 != 0,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowModeRequest {
    pub argument: u8,

    pub config_dependent: bool,

    pub raise: bool,

    pub set_height: bool,
}

impl WindowModeRequest {
    pub fn decode(command: &DecodedCommand) -> io::Result<Self> {
        if command.opcode != 0x8a {
            return Err(unexpected(command.opcode, 0x8a));
        }
        let argument = command.argument;
        Ok(Self {
            argument,
            config_dependent: argument == 2,
            raise: argument & 0x7F != 0,
            set_height: argument & 0x80 != 0,
        })
    }

    #[must_use]
    pub fn sends(&self) -> Vec<(u16, u16)> {
        let mut out = vec![(0x19, 5), (0x19, 1)];
        out.push((0x19, if self.raise { 0x0B } else { 0x0C }));
        if self.set_height {
            out.push((0x19, 0x3EC));
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BustupDisplay {
    pub explicit_character: bool,
    pub character: SpeakerEntry,

    pub mode: u8,

    pub flags: u8,

    pub slot: u8,

    pub fade: f32,
    pub fade_from_operand: bool,
}

impl BustupDisplay {
    #[must_use]
    pub const fn bustup_slot(&self) -> u8 {
        self.mode
    }

    #[must_use]
    pub const fn bustup_mode(&self) -> u8 {
        self.flags
    }

    #[must_use]
    pub const fn bustup_variant(&self) -> u8 {
        self.slot
    }

    pub fn decode(command: &DecodedCommand, slot_default: SpeakerEntry) -> io::Result<Self> {
        if command.opcode != 0x8b {
            return Err(unexpected(command.opcode, 0x8b));
        }
        let argument = command.argument;
        let explicit_character = argument & 1 != 0;
        let mut next = 0usize;
        let character = if explicit_character {
            let word = command.word(next)?;
            next += 1;
            SpeakerEntry {
                character: (word & 0xFFFF) as u16,
                variant: ((word >> 16) & 0xFF) as u16,
            }
        } else {
            slot_default
        };
        let fade_from_operand = argument & 4 != 0;
        let fade = if fade_from_operand {
            f32::from_bits(command.word(next)?)
        } else {
            5.0
        };
        Ok(Self {
            explicit_character,
            character,
            mode: (argument >> 1) & 1,
            flags: argument >> 6,
            slot: (argument >> 4) & 3,
            fade,
            fade_from_operand,
        })
    }
}

fn unexpected(found: u8, wanted: u8) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("opcode {found:#04x} is not {wanted:#04x}"),
    )
}
