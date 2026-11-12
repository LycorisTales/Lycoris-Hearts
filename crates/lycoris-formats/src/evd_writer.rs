//! Rebuilding EVD event scripts: a script decoded into commands whose jumps
//! and marker-table entries name commands rather than offsets, so commands
//! can be inserted and the script laid out again with every offset worked
//! out (`docs/evd_format.md` §2, §3 and §8).
//!
//! - The container is `EVD\x01`, the header flags, the marker table's word
//!   offset (0 for none), then the command region from byte 12.
//! - A command is a header word and `(header >> 8) & 0xFF` operand words.
//!   Opcodes `0xF0` and above are the header word alone.
//! - Opcode `0x02` is every jump. Its first operand holds the condition id
//!   (bits 24-31) and a signed 24-bit word distance from a base: the jump's
//!   offset plus 8 when unconditional, plus 16 when conditional.
//! - The marker table is a `u16` count, two more bytes, and that many `u32`
//!   word offsets of commands.
//!
//! Nothing else in a script holds an offset into it. Bytes no command covers
//! (between the last command and the table, and after the table) are kept as
//! they are.
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// The first command's byte offset.
pub const ENTRY_OFFSET: usize = 12;
/// The jump opcode.
pub const JUMP: u8 = 0x02;
/// `talk_rmf_start`: shows a packet of a message container.
pub const MESSAGE: u8 = 0x89;
const MAGIC: &[u8; 4] = b"EVD\x01";

/// Where a jump or a marker points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// A command, by index.
    Command(usize),
    /// A byte offset that is not a command's (in the header, or in bytes no
    /// command covers). Kept as it is; refused when an insert would move it.
    Offset(u32),
}

/// One command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// The header word as stored (the operand count is rewritten from
    /// `operands` on layout, except for opcodes `0xF0` and above).
    pub header: u32,
    pub operands: Vec<u32>,
    /// For a jump: where it goes.
    pub target: Option<Place>,
}

impl Command {
    pub fn opcode(&self) -> u8 {
        self.header as u8
    }
    /// The bytes the command occupies.
    pub fn size(&self) -> usize {
        4 + 4 * self.operands.len()
    }
    fn is_conditional_jump(&self) -> bool {
        self.operands.first().is_some_and(|word| word >> 24 != 0)
    }
}

/// The marker table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Markers {
    /// The two bytes after the count.
    pub pad: u16,
    pub entries: Vec<Place>,
}

/// A decoded script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub flags: u32,
    pub commands: Vec<Command>,
    /// Bytes after the last command that no command covers, before the
    /// marker table (or the end).
    pub region_tail: Vec<u8>,
    pub markers: Option<Markers>,
    /// Bytes after the marker table.
    pub tail: Vec<u8>,
}

fn word(data: &[u8], at: usize) -> io::Result<u32> {
    data.get(at..at + 4)
        .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .ok_or_else(|| invalid(format!("EVD word at {at:#x} is past the end")))
}

/// Sign-extend a 24-bit field.
fn signed24(value: u32) -> i64 {
    i64::from(((value & 0x00ff_ffff) << 8) as i32 >> 8)
}

/// The base a jump's distance counts from.
fn jump_base(offset: usize, conditional: bool) -> i64 {
    offset as i64 + if conditional { 16 } else { 8 }
}

impl Program {
    /// Decode `data`, which must be a whole script (a multiple of 4 bytes).
    pub fn decode(data: &[u8]) -> io::Result<Self> {
        if data.get(..4) != Some(MAGIC) || !data.len().is_multiple_of(4) || data.len() < 12 {
            return Err(invalid("not an EVD script"));
        }
        let flags = word(data, 4)?;
        let table_word = word(data, 8)?;
        let table = if table_word == 0 {
            None
        } else {
            let offset = (table_word as usize)
                .checked_mul(4)
                .filter(|&offset| offset >= ENTRY_OFFSET && offset + 4 <= data.len())
                .ok_or_else(|| invalid("EVD marker table is outside the script"))?;
            Some(offset)
        };
        let region_end = table.unwrap_or(data.len());
        let mut commands = Vec::new();
        let mut offsets = Vec::new();
        let mut at = ENTRY_OFFSET;
        while at + 4 <= region_end {
            let header = word(data, at)?;
            let count = if header as u8 >= 0xf0 {
                0
            } else {
                ((header >> 8) & 0xff) as usize
            };
            let end = at + 4 + 4 * count;
            if end > region_end {
                break;
            }
            let operands = (0..count)
                .map(|index| word(data, at + 4 + 4 * index))
                .collect::<io::Result<Vec<u32>>>()?;
            offsets.push(at);
            commands.push(Command {
                header,
                operands,
                target: None,
            });
            at = end;
        }
        let region_tail = data[at..region_end].to_vec();
        let place = |byte: i64| -> Place {
            match usize::try_from(byte)
                .ok()
                .and_then(|byte| offsets.binary_search(&byte).ok())
            {
                Some(index) => Place::Command(index),
                None => Place::Offset(byte as u32),
            }
        };
        for (index, command) in commands.iter_mut().enumerate() {
            if command.opcode() != JUMP {
                continue;
            }
            let Some(&branch) = command.operands.first() else {
                continue;
            };
            let base = jump_base(offsets[index], command.is_conditional_jump());
            command.target = Some(place(base + signed24(branch) * 4));
        }
        let (markers, tail) = match table {
            None => (None, Vec::new()),
            Some(offset) => {
                let count = usize::from(u16::from_le_bytes([data[offset], data[offset + 1]]));
                let pad = u16::from_le_bytes([data[offset + 2], data[offset + 3]]);
                let entries = (0..count)
                    .map(|index| {
                        word(data, offset + 4 + 4 * index).map(|w| place(i64::from(w) * 4))
                    })
                    .collect::<io::Result<Vec<Place>>>()?;
                let end = offset + 4 + 4 * count;
                (Some(Markers { pad, entries }), data[end..].to_vec())
            }
        };
        Ok(Self {
            flags,
            commands,
            region_tail,
            markers,
            tail,
        })
    }

    /// Each command's byte offset as laid out now.
    pub fn offsets(&self) -> Vec<usize> {
        let mut offsets = Vec::with_capacity(self.commands.len());
        let mut at = ENTRY_OFFSET;
        for command in &self.commands {
            offsets.push(at);
            at += command.size();
        }
        offsets
    }

    /// Lay the script out: every jump distance and marker offset worked out
    /// from the commands they name.
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        let offsets = self.offsets();
        let region_end = offsets
            .last()
            .zip(self.commands.last())
            .map_or(ENTRY_OFFSET, |(at, command)| at + command.size())
            + self.region_tail.len();
        let resolve = |place: Place| -> io::Result<i64> {
            match place {
                Place::Command(index) => offsets.get(index).map(|&at| at as i64).ok_or_else(|| {
                    invalid(format!(
                        "a jump or marker names command {index}, past the end"
                    ))
                }),
                Place::Offset(byte) => Ok(i64::from(byte)),
            }
        };
        let mut out = Vec::with_capacity(region_end + 64);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.flags.to_le_bytes());
        let table_word = match &self.markers {
            Some(_) => u32::try_from(region_end / 4).map_err(|_| invalid("script too large"))?,
            None => 0,
        };
        out.extend_from_slice(&table_word.to_le_bytes());
        for (index, command) in self.commands.iter().enumerate() {
            let mut header = command.header;
            if command.opcode() < 0xf0 {
                let count = u32::try_from(command.operands.len())
                    .ok()
                    .filter(|&count| count <= 0xff)
                    .ok_or_else(|| invalid("a command has more than 255 operand words"))?;
                header = (header & !0xff00) | (count << 8);
            } else if !command.operands.is_empty() {
                return Err(invalid("a command 0xF0 or above takes no operand words"));
            }
            out.extend_from_slice(&header.to_le_bytes());
            for (operand, &value) in command.operands.iter().enumerate() {
                let value = match (operand, command.target) {
                    (0, Some(place)) if command.opcode() == JUMP => {
                        let base = jump_base(offsets[index], command.is_conditional_jump());
                        let distance = (resolve(place)? - base) / 4;
                        if !(-(1 << 23)..(1 << 23)).contains(&distance) {
                            return Err(invalid("a jump is too far for its 24-bit distance"));
                        }
                        (value & 0xff00_0000) | (distance as u32 & 0x00ff_ffff)
                    }
                    _ => value,
                };
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        out.extend_from_slice(&self.region_tail);
        if let Some(markers) = &self.markers {
            let count = u16::try_from(markers.entries.len())
                .map_err(|_| invalid("more than 65535 markers"))?;
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&markers.pad.to_le_bytes());
            for &entry in &markers.entries {
                let byte = resolve(entry)?;
                let word = u32::try_from(byte / 4)
                    .map_err(|_| invalid("a marker is before the script"))?;
                out.extend_from_slice(&word.to_le_bytes());
            }
            out.extend_from_slice(&self.tail);
        }
        Ok(out)
    }

    /// Insert `new` before command `at` (`at == commands.len()` appends).
    /// Jumps and markers keep naming the commands they named; places in
    /// `new` are [`AsmPlace`]s, resolved here. Refused when a jump or marker
    /// holds a byte offset at or after the insert point, which would move.
    pub fn insert(&mut self, at: usize, new: Vec<AsmCommand>) -> io::Result<()> {
        if at > self.commands.len() {
            return Err(invalid(format!(
                "insert point {at} is past the script's {} commands",
                self.commands.len()
            )));
        }
        let offsets = self.offsets();
        let insert_byte = offsets.get(at).copied().unwrap_or_else(|| {
            offsets
                .last()
                .zip(self.commands.last())
                .map_or(ENTRY_OFFSET, |(at, command)| at + command.size())
        });
        let added = new.len();
        let moved = |place: &mut Place| -> io::Result<()> {
            match place {
                Place::Command(index) if *index >= at => *index += added,
                Place::Offset(byte) if *byte as usize >= insert_byte => {
                    return Err(invalid(format!(
                        "a jump or marker points at byte {byte:#x}, which is not a command and \
                         would move"
                    )));
                }
                _ => {}
            }
            Ok(())
        };
        for command in &mut self.commands {
            if let Some(place) = &mut command.target {
                moved(place)?;
            }
        }
        if let Some(markers) = &mut self.markers {
            for entry in &mut markers.entries {
                moved(entry)?;
            }
        }
        let original = self.commands.len();
        let resolved = new
            .into_iter()
            .map(|command| {
                let target = match command.target {
                    None => Ok(None),
                    // A label after the block's last command names the command
                    // that follows the block.
                    Some(AsmPlace::New(index))
                        if index < added || (index == added && at < original) =>
                    {
                        Ok(Some(Place::Command(at + index)))
                    }
                    Some(AsmPlace::New(index)) => {
                        Err(invalid(format!("label {index} is outside the insert")))
                    }
                    Some(AsmPlace::Original(index)) if index < original => {
                        Ok(Some(Place::Command(if index >= at {
                            index + added
                        } else {
                            index
                        })))
                    }
                    Some(AsmPlace::Original(index)) => {
                        Err(invalid(format!("the script has no command {index}")))
                    }
                    Some(AsmPlace::End) => Ok(Some(Place::Command(original + added - 1))),
                }?;
                Ok(Command {
                    header: command.header,
                    operands: command.operands,
                    target,
                })
            })
            .collect::<io::Result<Vec<Command>>>()?;
        self.commands.splice(at..at, resolved);
        Ok(())
    }

    /// The command a marker names.
    pub fn marker_command(&self, marker: usize) -> Option<usize> {
        match self.markers.as_ref()?.entries.get(marker)? {
            Place::Command(index) => Some(*index),
            Place::Offset(_) => None,
        }
    }

    /// The first command that shows packet `packet` of the script's own
    /// message container.
    pub fn message_command(&self, packet: u32) -> Option<usize> {
        self.commands.iter().position(|command| {
            command.opcode() == MESSAGE && {
                let argument = (command.header >> 16) as u8;
                // Bit 0: a character word comes first; the packet follows.
                let at = usize::from(argument & 1);
                command
                    .operands
                    .get(at)
                    .is_some_and(|word| word & 0xffff == packet)
            }
        })
    }
}

/// Where a command being inserted jumps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsmPlace {
    /// A command of the inserted block, by its index in the block.
    New(usize),
    /// A command of the script as it was before the insert.
    Original(usize),
    /// The script's last command after the insert.
    End,
}

/// A command to insert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsmCommand {
    pub header: u32,
    pub operands: Vec<u32>,
    pub target: Option<AsmPlace>,
}

/// Assemble the low-level line form of commands to insert (`.evds`).
///
/// One command per line; `;` starts a comment; numbers are decimal or `0x`
/// hex.
///
/// - `op 0x14 arg=0x00 0x00010203 1` is any command: opcode, optional
///   argument byte (`arg=`) and flags byte (`flags=`, default `0x80`, the
///   keep-going bit), then operand words. `yield` clears the keep-going bit.
/// - `word 0x800000F0` writes a whole header word (with its operand words
///   after it, for opcodes below `0xF0`).
/// - `jump @label` and `if 0x05 0x123 0 jump @label` are jumps; a label is
///   `@name:` on a line of its own (naming the next command), or one of
///   `@start`, `@end`, `@command:N`, `@marker:N` for the script itself.
/// - `message 12` and `message @name` show a packet of the script's own
///   message container (`op 0x89 arg=0x04`); `@name` is resolved by
///   `message_named`.
///
/// `markers` gives the command a marker index names in the script.
pub fn assemble(
    text: &str,
    markers: &dyn Fn(usize) -> Option<usize>,
    message_named: &dyn Fn(&str) -> Option<u32>,
) -> io::Result<Vec<AsmCommand>> {
    #[derive(Debug)]
    enum Pending {
        Label(String),
        Fixed(AsmPlace),
    }
    let number = |token: &str, line: usize| -> io::Result<u32> {
        let parsed = match token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"))
        {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => token.parse(),
        };
        parsed.map_err(|_| invalid(format!("line {line}: `{token}` is not a number")))
    };
    let place = |token: &str, line: usize| -> io::Result<Pending> {
        let name = token
            .strip_prefix('@')
            .ok_or_else(|| invalid(format!("line {line}: `{token}` is not a label (@name)")))?;
        Ok(match name {
            "start" => Pending::Fixed(AsmPlace::Original(0)),
            "end" => Pending::Fixed(AsmPlace::End),
            _ => {
                if let Some(index) = name.strip_prefix("command:") {
                    Pending::Fixed(AsmPlace::Original(number(index, line)? as usize))
                } else if let Some(index) = name.strip_prefix("marker:") {
                    let marker = number(index, line)? as usize;
                    Pending::Fixed(AsmPlace::Original(markers(marker).ok_or_else(|| {
                        invalid(format!(
                            "line {line}: the script has no marker {marker} on a command"
                        ))
                    })?))
                } else {
                    Pending::Label(name.to_owned())
                }
            }
        })
    };
    let mut commands: Vec<(u32, Vec<u32>, Option<Pending>)> = Vec::new();
    let mut labels: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (index, raw_line) in text.lines().enumerate() {
        let line = index + 1;
        let content = raw_line.split(';').next().unwrap_or("").trim();
        if content.is_empty() {
            continue;
        }
        if let Some(label) = content
            .strip_prefix('@')
            .and_then(|rest| rest.strip_suffix(':'))
        {
            if labels.insert(label.to_owned(), commands.len()).is_some() {
                return Err(invalid(format!(
                    "line {line}: label @{label} is defined twice"
                )));
            }
            continue;
        }
        let tokens: Vec<&str> = content.split_whitespace().collect();
        match tokens[0] {
            "op" => {
                let opcode = number(tokens.get(1).copied().unwrap_or(""), line)?;
                if opcode > 0xff {
                    return Err(invalid(format!(
                        "line {line}: opcode {opcode:#x} is not a byte"
                    )));
                }
                let (mut argument, mut flags) = (0u32, 0x80u32);
                let mut words = Vec::new();
                for token in &tokens[2..] {
                    if let Some(value) = token.strip_prefix("arg=") {
                        argument = number(value, line)?;
                    } else if let Some(value) = token.strip_prefix("flags=") {
                        flags = number(value, line)?;
                    } else if *token == "yield" {
                        flags &= 0x7f;
                    } else {
                        words.push(number(token, line)?);
                    }
                }
                if argument > 0xff || flags > 0xff {
                    return Err(invalid(format!("line {line}: arg and flags are bytes")));
                }
                if opcode == u32::from(JUMP) {
                    return Err(invalid(format!(
                        "line {line}: write jumps as `jump` or `if`"
                    )));
                }
                commands.push((opcode | (argument << 16) | (flags << 24), words, None));
            }
            "word" => {
                let header = number(tokens.get(1).copied().unwrap_or(""), line)?;
                let words = tokens[2..]
                    .iter()
                    .map(|token| number(token, line))
                    .collect::<io::Result<Vec<u32>>>()?;
                if header as u8 == JUMP {
                    return Err(invalid(format!(
                        "line {line}: write jumps as `jump` or `if`"
                    )));
                }
                commands.push((header, words, None));
            }
            "jump" => {
                let [_, target] = tokens[..] else {
                    return Err(invalid(format!("line {line}: write `jump @label`")));
                };
                commands.push((
                    0x8000_0000 | u32::from(JUMP),
                    vec![0],
                    Some(place(target, line)?),
                ));
            }
            "if" => {
                let [_, condition, first, second, "jump", target] = tokens[..] else {
                    return Err(invalid(format!(
                        "line {line}: write `if <condition> <word> <word> jump @label`"
                    )));
                };
                let condition = number(condition, line)?;
                if condition == 0 || condition > 0xff {
                    return Err(invalid(format!("line {line}: a condition id is 1 to 255")));
                }
                commands.push((
                    0x8000_0000 | u32::from(JUMP),
                    vec![condition << 24, number(first, line)?, number(second, line)?],
                    Some(place(target, line)?),
                ));
            }
            "message" => {
                let [_, packet] = tokens[..] else {
                    return Err(invalid(format!(
                        "line {line}: write `message <number>` or `message @name`"
                    )));
                };
                let packet = match packet.strip_prefix('@') {
                    Some(name) => message_named(name).ok_or_else(|| {
                        invalid(format!("line {line}: no added message is named @{name}"))
                    })?,
                    None => number(packet, line)?,
                };
                commands.push((0x8004_0000 | u32::from(MESSAGE), vec![packet], None));
            }
            other => {
                return Err(invalid(format!(
                    "line {line}: `{other}` is not op, word, jump, if, message or a @label:"
                )));
            }
        }
    }
    commands
        .into_iter()
        .map(|(header, operands, pending)| {
            let target = match pending {
                None => None,
                Some(Pending::Fixed(place)) => Some(place),
                Some(Pending::Label(name)) => {
                    Some(AsmPlace::New(*labels.get(&name).ok_or_else(|| {
                        invalid(format!("label @{name} is never defined"))
                    })?))
                }
            };
            Ok(AsmCommand {
                header,
                operands,
                target,
            })
        })
        .collect()
}
