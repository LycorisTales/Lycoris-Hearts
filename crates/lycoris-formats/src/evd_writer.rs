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

/// The whole script as text, in the `.evds` line form of [`assemble`] plus
/// the lines a whole script needs. [`assemble_program`] reads it back, and
/// the script it gives encodes to the same bytes as `program`.
///
/// - `flags 0x3` is the header flags word.
/// - One command per line: `message N` for a plain `talk_rmf_start`
///   (`op 0x89 arg=0x04`), `jump @label` and `if 0x05 0x123 0x0 jump @label`
///   for jumps in their usual form, `op` for every other command below
///   `0xF0`, and `word 0xHEADER ...` for opcodes `0xF0` and above and for
///   jumps of any other shape (`word 0x00000102 0x00000000 jump @label`: the
///   first word's low 24 bits are the distance, worked out from the label).
/// - `@m3:` names the command marker 3 names; `@c12:` names command 12 when a
///   jump goes there and no marker names it. A jump or marker that points
///   at a byte where no command starts is `@byte:0x28`, kept as that byte.
/// - Bytes after the last command that no command covers are
///   `region_tail` lines, then the marker table is `markers pad=0x0000`
///   and one `marker @label` line per entry, then the bytes after the table
///   are `tail` lines (hex, any number of lines).
pub fn disassemble(program: &Program) -> String {
    use std::fmt::Write as _;
    let count = program.commands.len();
    let mut names: Vec<Vec<String>> = vec![Vec::new(); count];
    if let Some(markers) = &program.markers {
        for (marker, entry) in markers.entries.iter().enumerate() {
            if let Place::Command(index) = *entry
                && let Some(list) = names.get_mut(index)
            {
                list.push(format!("m{marker}"));
            }
        }
    }
    for command in &program.commands {
        if let Some(Place::Command(index)) = command.target
            && let Some(list) = names.get_mut(index)
            && list.is_empty()
        {
            list.push(format!("c{index}"));
        }
    }
    let place = |place: Place| -> String {
        match place {
            Place::Command(index) => match names.get(index).and_then(|list| list.first()) {
                Some(name) => format!("@{name}"),
                None => format!("@command:{index}"),
            },
            Place::Offset(byte) => format!("@byte:{byte:#x}"),
        }
    };
    let mut out = String::new();
    let _ = writeln!(
        out,
        "; EVD script, {count} commands (lycoris-formats evd_writer::assemble_program reads this)"
    );
    let _ = writeln!(out, "flags {:#x}", program.flags);
    for (command, labels) in program.commands.iter().zip(&names) {
        for label in labels {
            let _ = writeln!(out, "@{label}:");
        }
        let _ = writeln!(out, "    {}", command_line(command, &place));
    }
    hex_lines(&mut out, "region_tail", &program.region_tail);
    if let Some(markers) = &program.markers {
        let _ = writeln!(
            out,
            "markers pad={:#06x} ; {} entries",
            markers.pad,
            markers.entries.len()
        );
        for &entry in &markers.entries {
            let _ = writeln!(out, "marker {}", place(entry));
        }
        hex_lines(&mut out, "tail", &program.tail);
    }
    out
}

/// One command as a line of [`disassemble`].
fn command_line(command: &Command, place: &dyn Fn(Place) -> String) -> String {
    let header = command.header;
    let opcode = command.opcode();
    let operands = &command.operands;
    // The header without its operand count, which layout rewrites.
    let shape = header & !0xff00;
    let word_line = || {
        let mut line = format!("word {header:#010x}");
        for value in operands {
            line.push_str(&format!(" {value:#010x}"));
        }
        line
    };
    if opcode == JUMP {
        let (Some(target), Some(&first)) = (command.target, operands.first()) else {
            return word_line();
        };
        let condition = first >> 24;
        if shape == (0x8000_0000 | u32::from(JUMP)) && operands.len() == 1 && condition == 0 {
            return format!("jump {}", place(target));
        }
        if shape == (0x8000_0000 | u32::from(JUMP)) && operands.len() == 3 && condition != 0 {
            return format!(
                "if {condition:#04x} {:#x} {:#x} jump {}",
                operands[1],
                operands[2],
                place(target)
            );
        }
        let mut line = format!("word {header:#010x} {:#010x}", first & 0xff00_0000);
        for value in &operands[1..] {
            line.push_str(&format!(" {value:#010x}"));
        }
        line.push_str(&format!(" jump {}", place(target)));
        return line;
    }
    if opcode >= 0xf0 {
        return word_line();
    }
    if shape == (0x8004_0000 | u32::from(MESSAGE))
        && let [packet] = operands[..]
        && packet <= 0xffff
    {
        return format!("message {packet}");
    }
    let argument = (header >> 16) as u8;
    let flags = (header >> 24) as u8;
    let mut line = format!("op {opcode:#04x}");
    if argument != 0 {
        line.push_str(&format!(" arg={argument:#04x}"));
    }
    match flags {
        0x80 => {}
        0x00 => line.push_str(" yield"),
        other => line.push_str(&format!(" flags={other:#04x}")),
    }
    for value in operands {
        line.push_str(&format!(" {value:#x}"));
    }
    if opcode == MESSAGE
        && let Some(word) = operands.get(usize::from(argument & 1))
    {
        line.push_str(&format!(" ; packet {}", word & 0xffff));
    }
    line
}

/// `bytes` as `keyword <hex>` lines of up to 32 bytes; nothing when empty.
fn hex_lines(out: &mut String, keyword: &str, bytes: &[u8]) {
    for chunk in bytes.chunks(32) {
        out.push_str(keyword);
        out.push(' ');
        for byte in chunk {
            out.push_str(&format!("{byte:02x}"));
        }
        out.push('\n');
    }
}

/// A number in a line: decimal or `0x` hex.
fn line_number(token: &str, line: usize) -> io::Result<u32> {
    let parsed = match token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
    {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => token.parse(),
    };
    parsed.map_err(|_| invalid(format!("line {line}: `{token}` is not a number")))
}

/// Hex bytes written as one or more tokens of two digits per byte.
fn line_bytes(tokens: &[&str], line: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    for token in tokens {
        if !token.len().is_multiple_of(2) {
            return Err(invalid(format!(
                "line {line}: `{token}` has an odd number of hex digits"
            )));
        }
        for pair in token.as_bytes().chunks(2) {
            let byte = std::str::from_utf8(pair)
                .ok()
                .and_then(|digits| u8::from_str_radix(digits, 16).ok())
                .ok_or_else(|| invalid(format!("line {line}: `{token}` is not hex bytes")))?;
            out.push(byte);
        }
    }
    Ok(out)
}

/// A place as a whole script writes it, before labels are resolved.
#[derive(Debug, Clone)]
enum Written {
    Label(String),
    Start,
    End,
    Command(usize),
    Marker(usize),
    Byte(u32),
}

fn written_place(token: &str, line: usize) -> io::Result<Written> {
    let name = token
        .strip_prefix('@')
        .ok_or_else(|| invalid(format!("line {line}: `{token}` is not a label (@name)")))?;
    Ok(match name {
        "start" => Written::Start,
        "end" => Written::End,
        _ => {
            if let Some(index) = name.strip_prefix("command:") {
                Written::Command(line_number(index, line)? as usize)
            } else if let Some(index) = name.strip_prefix("marker:") {
                Written::Marker(line_number(index, line)? as usize)
            } else if let Some(byte) = name.strip_prefix("byte:") {
                Written::Byte(line_number(byte, line)?)
            } else {
                Written::Label(name.to_owned())
            }
        }
    })
}

/// One command line of a whole script before its place is resolved.
struct WrittenCommand {
    header: u32,
    operands: Vec<u32>,
    target: Option<(Written, usize)>,
}

/// The parts of a whole script, in the order they are stored.
const STAGES: [&str; 4] = ["commands", "region_tail", "markers", "tail"];

/// Assemble a whole script from the line form [`disassemble`] writes.
///
/// Everything [`assemble`] reads means the same here (`op`, `word`, `jump`,
/// `if`, `message <number>`, `@name:`, `;` comments), with places in this
/// script: `@start` and `@end` are its first and last command,
/// `@command:N` its command N and `@marker:N` where its marker N points.
/// On top of that:
///
/// - `flags <number>` (required, once) is the header flags word.
/// - `@byte:0x28` is a place that stays that byte offset, whatever moves.
/// - `word <header> <words> jump @label` is a jump of any shape; the first
///   word's low 24 bits are worked out from the label. A jump `word` with
///   no words takes no label.
/// - After the commands, in this order: `region_tail <hex>` lines (bytes
///   after the last command, whole words); the marker table as a
///   `markers pad=<number>` line (the pad is optional, and places may
///   follow it) and one `marker @label` line per further entry, where no
///   `markers` line means no table; and `tail <hex>` lines (bytes after the
///   table, whole words).
///
/// Every label must be followed by a command. Jump distances are worked out
/// here too, so a disassembled program assembles to the program it came
/// from.
pub fn assemble_program(text: &str) -> io::Result<Program> {
    let mut stage = 0usize;
    let mut enter = |wanted: usize, line: usize| -> io::Result<()> {
        if wanted < stage {
            return Err(invalid(format!(
                "line {line}: {} cannot follow {}; the order is commands, region_tail, markers, \
                 tail",
                STAGES[wanted], STAGES[stage]
            )));
        }
        stage = wanted;
        Ok(())
    };
    let mut flags: Option<u32> = None;
    let mut commands: Vec<WrittenCommand> = Vec::new();
    let mut labels: std::collections::BTreeMap<String, (usize, usize)> =
        std::collections::BTreeMap::new();
    let mut region_tail = Vec::new();
    let mut markers: Option<(u16, Vec<(Written, usize)>)> = None;
    let mut tail = Vec::new();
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
            enter(0, line)?;
            if label.is_empty()
                || label.contains(':')
                || label.contains(char::is_whitespace)
                || matches!(label, "start" | "end")
            {
                return Err(invalid(format!(
                    "line {line}: `@{label}:` is not a label name (no spaces or `:`; start and \
                     end are taken)"
                )));
            }
            if labels
                .insert(label.to_owned(), (commands.len(), line))
                .is_some()
            {
                return Err(invalid(format!(
                    "line {line}: label @{label} is defined twice"
                )));
            }
            continue;
        }
        let tokens: Vec<&str> = content.split_whitespace().collect();
        let keyword = tokens[0];
        if matches!(keyword, "op" | "word" | "jump" | "if" | "message") {
            enter(0, line)?;
        }
        match keyword {
            "flags" => {
                let [_, value] = tokens[..] else {
                    return Err(invalid(format!("line {line}: write `flags <number>`")));
                };
                if flags.replace(line_number(value, line)?).is_some() {
                    return Err(invalid(format!("line {line}: a second `flags` line")));
                }
            }
            "op" => {
                let opcode = line_number(tokens.get(1).copied().unwrap_or(""), line)?;
                if opcode > 0xff {
                    return Err(invalid(format!(
                        "line {line}: opcode {opcode:#x} is not a byte"
                    )));
                }
                let (mut argument, mut header_flags) = (0u32, 0x80u32);
                let mut words = Vec::new();
                for token in tokens.iter().skip(2) {
                    if let Some(value) = token.strip_prefix("arg=") {
                        argument = line_number(value, line)?;
                    } else if let Some(value) = token.strip_prefix("flags=") {
                        header_flags = line_number(value, line)?;
                    } else if *token == "yield" {
                        header_flags &= 0x7f;
                    } else {
                        words.push(line_number(token, line)?);
                    }
                }
                if argument > 0xff || header_flags > 0xff {
                    return Err(invalid(format!("line {line}: arg and flags are bytes")));
                }
                if opcode == u32::from(JUMP) {
                    return Err(invalid(format!(
                        "line {line}: write jumps as `jump`, `if` or `word ... jump @label`"
                    )));
                }
                if opcode >= 0xf0 && !words.is_empty() {
                    return Err(invalid(format!(
                        "line {line}: a command 0xF0 or above takes no operand words"
                    )));
                }
                commands.push(WrittenCommand {
                    header: opcode | (argument << 16) | (header_flags << 24),
                    operands: words,
                    target: None,
                });
            }
            "word" => {
                let header = line_number(tokens.get(1).copied().unwrap_or(""), line)?;
                let jumps = tokens.len() >= 4 && tokens[tokens.len() - 2] == "jump";
                let (word_tokens, target) = if jumps {
                    (
                        &tokens[2..tokens.len() - 2],
                        Some((written_place(tokens[tokens.len() - 1], line)?, line)),
                    )
                } else {
                    (tokens.get(2..).unwrap_or_default(), None)
                };
                let words = word_tokens
                    .iter()
                    .map(|token| line_number(token, line))
                    .collect::<io::Result<Vec<u32>>>()?;
                let is_jump = header as u8 == JUMP;
                if !is_jump && target.is_some() {
                    return Err(invalid(format!(
                        "line {line}: only a jump (opcode 0x02) takes `jump @label`"
                    )));
                }
                if is_jump && target.is_none() && !words.is_empty() {
                    return Err(invalid(format!(
                        "line {line}: a jump's words need `jump @label` at the end"
                    )));
                }
                if is_jump && target.is_some() && words.is_empty() {
                    return Err(invalid(format!(
                        "line {line}: a jump needs a first word to hold its distance"
                    )));
                }
                if header as u8 >= 0xf0 && !words.is_empty() {
                    return Err(invalid(format!(
                        "line {line}: a command 0xF0 or above takes no operand words"
                    )));
                }
                commands.push(WrittenCommand {
                    header,
                    operands: words,
                    target,
                });
            }
            "jump" => {
                let [_, target] = tokens[..] else {
                    return Err(invalid(format!("line {line}: write `jump @label`")));
                };
                commands.push(WrittenCommand {
                    header: 0x8000_0000 | u32::from(JUMP),
                    operands: vec![0],
                    target: Some((written_place(target, line)?, line)),
                });
            }
            "if" => {
                let [_, condition, first, second, "jump", target] = tokens[..] else {
                    return Err(invalid(format!(
                        "line {line}: write `if <condition> <word> <word> jump @label`"
                    )));
                };
                let condition = line_number(condition, line)?;
                if condition == 0 || condition > 0xff {
                    return Err(invalid(format!("line {line}: a condition id is 1 to 255")));
                }
                commands.push(WrittenCommand {
                    header: 0x8000_0000 | u32::from(JUMP),
                    operands: vec![
                        condition << 24,
                        line_number(first, line)?,
                        line_number(second, line)?,
                    ],
                    target: Some((written_place(target, line)?, line)),
                });
            }
            "message" => {
                let [_, packet] = tokens[..] else {
                    return Err(invalid(format!("line {line}: write `message <number>`")));
                };
                if packet.starts_with('@') {
                    return Err(invalid(format!(
                        "line {line}: a whole script names messages by number"
                    )));
                }
                commands.push(WrittenCommand {
                    header: 0x8004_0000 | u32::from(MESSAGE),
                    operands: vec![line_number(packet, line)?],
                    target: None,
                });
            }
            "region_tail" => {
                enter(1, line)?;
                region_tail.extend(line_bytes(&tokens[1..], line)?);
            }
            "markers" => {
                enter(2, line)?;
                if markers.is_some() {
                    return Err(invalid(format!("line {line}: a second `markers` line")));
                }
                let mut pad = 0u32;
                let mut entries = Vec::new();
                for token in tokens.iter().skip(1) {
                    if let Some(value) = token.strip_prefix("pad=") {
                        pad = line_number(value, line)?;
                    } else {
                        entries.push((written_place(token, line)?, line));
                    }
                }
                let pad = u16::try_from(pad)
                    .map_err(|_| invalid(format!("line {line}: the pad is two bytes")))?;
                markers = Some((pad, entries));
            }
            "marker" => {
                enter(2, line)?;
                let [_, place] = tokens[..] else {
                    return Err(invalid(format!("line {line}: write `marker @label`")));
                };
                let (_, entries) = markers.as_mut().ok_or_else(|| {
                    invalid(format!(
                        "line {line}: a `marker` line needs a `markers` line before it"
                    ))
                })?;
                entries.push((written_place(place, line)?, line));
            }
            "tail" => {
                enter(3, line)?;
                if markers.is_none() {
                    return Err(invalid(format!(
                        "line {line}: tail bytes follow the marker table; a script without \
                         `markers` has none"
                    )));
                }
                tail.extend(line_bytes(&tokens[1..], line)?);
            }
            other => {
                return Err(invalid(format!(
                    "line {line}: `{other}` is not flags, op, word, jump, if, message, \
                     region_tail, markers, marker, tail or a @label:"
                )));
            }
        }
    }
    let flags = flags.ok_or_else(|| invalid("the script has no `flags` line"))?;
    for (part, bytes) in [("region_tail", &region_tail), ("tail", &tail)] {
        if !bytes.len().is_multiple_of(4) {
            return Err(invalid(format!(
                "{part} holds {} bytes; it must be whole words (a multiple of 4)",
                bytes.len()
            )));
        }
    }
    let count = commands.len();
    if let Some((name, (_, line))) = labels.iter().find(|(_, (index, _))| *index >= count) {
        return Err(invalid(format!(
            "line {line}: label @{name} is not followed by a command"
        )));
    }
    let markers = match markers {
        None => None,
        Some((pad, entries)) => Some(Markers {
            pad,
            entries: entries
                .iter()
                .map(|(written, line)| resolve_written(written, *line, &labels, count, None))
                .collect::<io::Result<Vec<Place>>>()?,
        }),
    };
    let marker_places: &[Place] = markers
        .as_ref()
        .map_or(&[][..], |markers| markers.entries.as_slice());
    let commands = commands
        .into_iter()
        .map(|command| {
            let target = match &command.target {
                None => None,
                Some((written, line)) => Some(resolve_written(
                    written,
                    *line,
                    &labels,
                    count,
                    Some(marker_places),
                )?),
            };
            let mut header = command.header;
            if (header as u8) < 0xf0
                && let Ok(words) = u32::try_from(command.operands.len())
                && words <= 0xff
            {
                header = (header & !0xff00) | (words << 8);
            }
            Ok(Command {
                header,
                operands: command.operands,
                target,
            })
        })
        .collect::<io::Result<Vec<Command>>>()?;
    let mut program = Program {
        flags,
        commands,
        region_tail,
        markers,
        tail,
    };
    fill_jump_distances(&mut program);
    Ok(program)
}

/// Where `written` points in a whole script of `count` commands. `markers`
/// holds the marker table's places, or is `None` while the table itself is
/// resolved (a marker entry cannot name another marker).
fn resolve_written(
    written: &Written,
    line: usize,
    labels: &std::collections::BTreeMap<String, (usize, usize)>,
    count: usize,
    markers: Option<&[Place]>,
) -> io::Result<Place> {
    let no_commands = || invalid(format!("line {line}: the script has no commands"));
    match written {
        Written::Label(name) => labels
            .get(name)
            .map(|&(index, _)| Place::Command(index))
            .ok_or_else(|| invalid(format!("line {line}: label @{name} is never defined"))),
        Written::Start => (count > 0)
            .then_some(Place::Command(0))
            .ok_or_else(no_commands),
        Written::End => count
            .checked_sub(1)
            .map(Place::Command)
            .ok_or_else(no_commands),
        Written::Command(index) => (*index < count)
            .then_some(Place::Command(*index))
            .ok_or_else(|| invalid(format!("line {line}: the script has no command {index}"))),
        Written::Marker(marker) => match markers {
            None => Err(invalid(format!(
                "line {line}: a marker entry cannot be @marker:N"
            ))),
            Some(entries) => entries
                .get(*marker)
                .copied()
                .ok_or_else(|| invalid(format!("line {line}: the script has no marker {marker}"))),
        },
        Written::Byte(byte) => Ok(Place::Offset(*byte)),
    }
}

/// Write each jump's distance into its first operand as layout would, so
/// an assembled program matches a decoded one. A distance that does not fit
/// is left for [`Program::encode`] to refuse.
fn fill_jump_distances(program: &mut Program) {
    let offsets = program.offsets();
    for (index, command) in program.commands.iter_mut().enumerate() {
        if command.opcode() != JUMP {
            continue;
        }
        let Some(place) = command.target else {
            continue;
        };
        let target = match place {
            Place::Command(at) => offsets.get(at).map(|&byte| byte as i64),
            Place::Offset(byte) => Some(i64::from(byte)),
        };
        let conditional = command.is_conditional_jump();
        let (Some(target), Some(first)) = (target, command.operands.first_mut()) else {
            continue;
        };
        let distance = (target - jump_base(offsets[index], conditional)) / 4;
        if (-(1 << 23)..(1 << 23)).contains(&distance) {
            *first = (*first & 0xff00_0000) | (distance as u32 & 0x00ff_ffff);
        }
    }
}
