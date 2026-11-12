//! Event scripts as text for editing, and back.
//!
//! An event script's inner Kods (what `186@<event>/<script>~0` reads) holds
//! the EVD script as member 0 and its RMF1 message container as member 1.
//! [`export_event`] turns it into two texts and [`import_event`] puts them
//! back:
//!
//! - `script.evds`: the whole script in the line form of
//!   [`evd_writer::disassemble`] (every command, jump and marker, the header
//!   flags and any bytes no command covers).
//! - `messages.txt`: every packet of the message container in packet order,
//!   each as a block in the tag form of [`crate::message_text`]:
//!
//!   ```text
//!   ; comments before the first block start with `;`
//!   ### 0
//!   {speakers:280.0}{page}Hello there.
//!   How are you?
//!   ### 1 absent
//!   ### 2 ; same packet as 0
//!   {speakers:280.0}{page}Hello there.
//!   How are you?
//!   ```
//!
//!   `### N` opens message N (the number `message N` shows) and its text runs
//!   over the lines up to the next `###` line. `### N absent` is a slot with
//!   no packet. A header line may end with a `;` comment. Blocks are numbered
//!   from 0 without gaps; blocks after the container's last packet add new
//!   packets, and an absent slot can be filled but a packet cannot be made
//!   absent. Blank lines at the start and end of a block are ignored, so the
//!   export writes a text's trailing line breaks and spaces as `{raw:0a00}`
//!   and `{raw:0100}`, and the first `#` of a text line that starts `###` as
//!   a `{glyph:XXXX}` tag. A `messages.txt` with no blocks keeps the
//!   container as it is.
//!
//! Only a member whose text changed is rebuilt (the script with
//! [`Program::encode`], the messages with [`rebuild_rmf`], packets whose
//! bytes are unchanged left alone), so an unedited export imports to the
//! same bytes. Every other member of the inner Kods is kept exactly
//! ([`kods::replace_members`]).
use crate::{
    evd_writer::{self, Program},
    kods::{self, Kods},
    message_text::{GlyphCodec, decode_packet, encode_packet},
    rmf,
    rmf_writer::{Layout, rebuild_rmf, table_base_for},
};
use lycoris_core::GameBuild;
use std::{collections::BTreeMap, io};

/// The inner Kods member holding the EVD script.
pub const SCRIPT_MEMBER: usize = 0;
/// The inner Kods member holding the RMF1 message container.
pub const MESSAGES_MEMBER: usize = 1;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// An event script as text: `script.evds` and `messages.txt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventText {
    /// The whole EVD script ([`evd_writer::disassemble`]).
    pub script: String,
    /// Every message, one block each (see the module documentation); empty
    /// when the script has no message container.
    pub messages: String,
}

/// Member `slot` of the Kods filling `bytes`, sized like
/// [`Kods::internal_slices`]; `None` for an absent slot.
fn member(bytes: &[u8], slot: usize) -> io::Result<Option<&[u8]>> {
    let kods = Kods::parse(bytes, 0)?;
    Ok(kods
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot == slot)
        .and_then(|slice| bytes.get(slice.offset..slice.offset + slice.bytes)))
}

/// The message container member, when member 1 is one.
fn messages_member(inner: &[u8]) -> io::Result<Option<&[u8]>> {
    Ok(member(inner, MESSAGES_MEMBER)?.filter(|bytes| bytes.starts_with(&rmf::MAGIC)))
}

/// An event script's inner Kods as text. `codec` gives glyph words their
/// characters and `build` picks the message container's table layout
/// ([`table_base_for`]). A message container that cannot be read as packets
/// exports as a comment and is kept as it is on import.
pub fn export_event(inner: &[u8], codec: &GlyphCodec, build: GameBuild) -> io::Result<EventText> {
    let script = member(inner, SCRIPT_MEMBER)?
        .ok_or_else(|| invalid("the inner Kods has no member 0 (the EVD script)"))?;
    let program = Program::decode(script).map_err(|error| invalid(format!("member 0: {error}")))?;
    let messages = match messages_member(inner)? {
        None => String::new(),
        Some(container) => match export_messages(container, codec, build) {
            Ok(text) => text,
            Err(error) => format!(
                "; The message container could not be read as packets ({error}); it is kept as \
                 it is.\n"
            ),
        },
    };
    Ok(EventText {
        script: evd_writer::disassemble(&program),
        messages,
    })
}

/// `original_inner` with the script and messages of `text`: members whose
/// text changed are rebuilt and the inner Kods laid out again; the rest stay
/// byte for byte. Errors name the file (`script.evds` or `messages.txt`) and
/// the line or message at fault.
pub fn import_event(
    original_inner: &[u8],
    text: &EventText,
    codec: &GlyphCodec,
    build: GameBuild,
) -> io::Result<Vec<u8>> {
    let script = member(original_inner, SCRIPT_MEMBER)?
        .ok_or_else(|| invalid("the inner Kods has no member 0 (the EVD script)"))?;
    let program = evd_writer::assemble_program(&text.script)
        .map_err(|error| invalid(format!("script.evds: {error}")))?;
    let mut replacements = Vec::new();
    let unchanged = Program::decode(script).is_ok_and(|original| same_script(&original, &program));
    if !unchanged {
        let bytes = program
            .encode()
            .map_err(|error| invalid(format!("script.evds: {error}")))?;
        if bytes != script {
            replacements.push((SCRIPT_MEMBER, bytes));
        }
    }
    match messages_member(original_inner)? {
        Some(container) => {
            let rebuilt = import_messages(container, &text.messages, codec, build)
                .map_err(|error| invalid(format!("messages.txt: {error}")))?;
            if rebuilt != container {
                replacements.push((MESSAGES_MEMBER, rebuilt));
            }
        }
        None => {
            let blocks = parse_blocks(&text.messages)
                .map_err(|error| invalid(format!("messages.txt: {error}")))?;
            if !blocks.is_empty() {
                return Err(invalid(
                    "messages.txt holds messages, but this event script has no message \
                     container (member 1)",
                ));
            }
        }
    }
    if replacements.is_empty() {
        return Ok(original_inner.to_vec());
    }
    kods::replace_members(original_inner, &replacements)
}

/// Whether `assembled` is `original` as text gives it back: the same
/// commands, places, operands (a jump's distance aside, which layout works
/// out) and uncovered bytes. Such a script keeps its stored bytes.
fn same_script(original: &Program, assembled: &Program) -> bool {
    original.flags == assembled.flags
        && original.region_tail == assembled.region_tail
        && original.markers == assembled.markers
        && original.tail == assembled.tail
        && original.commands.len() == assembled.commands.len()
        && original
            .commands
            .iter()
            .zip(&assembled.commands)
            .all(|(old, new)| {
                old.header == new.header
                    && old.target == new.target
                    && match old.target {
                        None => old.operands == new.operands,
                        Some(_) => {
                            old.operands.len() == new.operands.len()
                                && old.operands.first().map(|word| word >> 24)
                                    == new.operands.first().map(|word| word >> 24)
                                && old.operands.get(1..) == new.operands.get(1..)
                        }
                    }
            })
}

/// A message container's packets as `messages.txt` (see the module
/// documentation).
pub fn export_messages(
    container: &[u8],
    codec: &GlyphCodec,
    build: GameBuild,
) -> io::Result<String> {
    let base = table_base_for(container, build)?;
    let layout = Layout::parse(container, base)?;
    let mut out = String::from(
        "; Messages, one block per packet: a header line (three number signs and the\n\
         ; packet number), then the text in the message tag form. Edit a block to\n\
         ; change its message; blocks after the last add messages.\n",
    );
    let mut first_at: BTreeMap<usize, usize> = BTreeMap::new();
    for (slot, offset) in layout.offsets.iter().enumerate() {
        let Some(offset) = *offset else {
            out.push_str(&format!("### {slot} absent\n"));
            continue;
        };
        match first_at.get(&offset) {
            Some(first) => out.push_str(&format!("### {slot} ; same packet as {first}\n")),
            None => {
                first_at.insert(offset, slot);
                out.push_str(&format!("### {slot}\n"));
            }
        }
        let bytes = layout.packet(container, slot).unwrap_or_default();
        out.push_str(&protect(&decode_packet(bytes, codec)?, codec));
        out.push('\n');
    }
    Ok(out)
}

/// `text` written so that reading it back as a block gives the same bytes:
/// a trailing run of line breaks and other white space as tags (blank lines
/// at a block's end are dropped), and a line that starts `###` with its
/// first `#` as a glyph tag (it would open a block).
fn protect(text: &str, codec: &GlyphCodec) -> String {
    let body = text.trim_end();
    let mut out = String::with_capacity(text.len() + 16);
    for (index, line) in body.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        match (line.strip_prefix('#'), codec.canonical_word('#')) {
            (Some(rest), Some(word)) if line.starts_with("###") => {
                out.push_str(&format!("{{glyph:{word:04x}}}"));
                out.push_str(rest);
            }
            _ => out.push_str(line),
        }
    }
    for character in text[body.len()..].chars() {
        match character {
            '\n' => out.push_str("{raw:0a00}"),
            ' ' => out.push_str("{raw:0100}"),
            other => match codec.canonical_word(other) {
                Some(word) => out.push_str(&format!("{{glyph:{word:04x}}}")),
                None => out.push(other),
            },
        }
    }
    out
}

/// One block of `messages.txt`.
struct Block {
    /// The line of its `###` header.
    line: usize,
    /// `None` for `### N absent`.
    text: Option<String>,
}

/// The blocks of `messages.txt`, numbered from 0 in order.
fn parse_blocks(text: &str) -> io::Result<Vec<Block>> {
    struct Open<'a> {
        line: usize,
        absent: bool,
        lines: Vec<&'a str>,
    }
    let mut open: Vec<Open<'_>> = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        if let Some(rest) = line.strip_prefix("###") {
            let words: Vec<&str> = rest
                .split(';')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .collect();
            let (slot, absent) = match words[..] {
                [slot] => (slot, false),
                [slot, "absent"] => (slot, true),
                _ => {
                    return Err(invalid(format!(
                        "line {number}: a block opens with `### <message number>` or \
                         `### <message number> absent`"
                    )));
                }
            };
            let slot: usize = slot
                .parse()
                .map_err(|_| invalid(format!("line {number}: `{slot}` is not a message number")))?;
            if slot != open.len() {
                return Err(invalid(format!(
                    "line {number}: message {slot} is out of order; the next block is message {}",
                    open.len()
                )));
            }
            open.push(Open {
                line: number,
                absent,
                lines: Vec::new(),
            });
            continue;
        }
        match open.last_mut() {
            Some(block) => block.lines.push(line),
            None if line.trim().is_empty() || line.trim_start().starts_with(';') => {}
            None => {
                return Err(invalid(format!(
                    "line {number}: text before the first `### <message number>` line \
                     (comments there start with `;`)"
                )));
            }
        }
    }
    open.into_iter()
        .enumerate()
        .map(|(slot, block)| {
            let blank = |line: &&str| line.trim().is_empty();
            let start = block
                .lines
                .iter()
                .position(|line| !blank(line))
                .unwrap_or(block.lines.len());
            let end = block
                .lines
                .iter()
                .rposition(|line| !blank(line))
                .map_or(start, |last| last + 1);
            let lines = &block.lines[start..end.max(start)];
            let text = match (block.absent, lines.is_empty()) {
                (true, true) => None,
                (true, false) => {
                    return Err(invalid(format!(
                        "line {}: message {slot} is marked absent but has text",
                        block.line
                    )));
                }
                (false, true) => {
                    return Err(invalid(format!(
                        "line {}: message {slot} has no text (an empty message is \
                         `{{speakers}}`)",
                        block.line
                    )));
                }
                (false, false) => Some(lines.join("\n")),
            };
            Ok(Block {
                line: block.line,
                text,
            })
        })
        .collect()
}

/// `original` (a message container) with the messages of `text`, in the
/// `messages.txt` form [`export_messages`] writes. Packets whose text gives
/// their stored bytes are kept; the rest are replaced or appended with
/// [`rebuild_rmf`]. With nothing changed (or no blocks at all) the
/// container comes back as it is.
pub fn import_messages(
    original: &[u8],
    text: &str,
    codec: &GlyphCodec,
    build: GameBuild,
) -> io::Result<Vec<u8>> {
    let blocks = parse_blocks(text)?;
    if blocks.is_empty() {
        return Ok(original.to_vec());
    }
    let base = table_base_for(original, build)?;
    let layout = Layout::parse(original, base)?;
    if blocks.len() < layout.count {
        return Err(invalid(format!(
            "the blocks stop at message {}, but the container has {} messages (0 to {}); keep \
             every block",
            blocks.len().saturating_sub(1),
            layout.count,
            layout.count - 1
        )));
    }
    let mut replace = Vec::new();
    let mut append = Vec::new();
    for (slot, block) in blocks.iter().enumerate() {
        let stored = layout.packet(original, slot);
        let Some(message) = &block.text else {
            if slot >= layout.count {
                return Err(invalid(format!(
                    "line {}: message {slot} is past the container's last packet; an added \
                     message cannot be absent",
                    block.line
                )));
            }
            if stored.is_some() {
                return Err(invalid(format!(
                    "line {}: message {slot} has a packet; it cannot be made absent",
                    block.line
                )));
            }
            continue;
        };
        let bytes = encode_packet(message, codec)
            .map_err(|error| invalid(format!("message {slot} (line {}): {error}", block.line)))?;
        if slot >= layout.count {
            append.push(bytes);
            continue;
        }
        let same = stored.is_some_and(|stored| {
            bytes == stored || {
                let mut padded = stored.to_vec();
                padded.resize(padded.len().next_multiple_of(4), 0);
                bytes == padded
            }
        });
        if !same {
            replace.push((slot, bytes));
        }
    }
    if replace.is_empty() && append.is_empty() {
        return Ok(original.to_vec());
    }
    rebuild_rmf(original, base, &replace, &append).map(|(rebuilt, _)| rebuilt)
}
