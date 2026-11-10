use crate::commands::DecodedCommand;
use std::io;

pub const TEXT_ID: u8 = 250;

pub const OUTPUT_WORD_04: u32 = 0x2000_0000;

pub const OUTPUT_GLYPH_DIMENSION: u16 = 4096;

pub const OUTPUT_GLYPH_SOURCE: u8 = 1;

pub const OUTPUT_FONT_PAGE: u8 = 1;

/// How many lines [`DebugTextState`] keeps. A debug menu redraws itself every
/// Run, so the log is a bounded ring of the most recent lines.
pub const LINE_LIMIT: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Layout {
    /// `lh a1, 0x0(t0)` — signed.
    pub x: i16,
    /// `lh a2, 0x2(t0)` — signed.
    pub y: i16,
    /// Operand word 1, into `_MES_DATA+0x00`.
    pub colour: u32,
    /// Operand word 2, into `_MES_DATA+0x08`.
    pub priority: u32,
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

pub fn command_8e(command: &DecodedCommand) -> io::Result<Layout> {
    expect(command, 0x8e)?;
    let word0 = command.word(0)?;
    Ok(Layout {
        x: word0 as u16 as i16,
        y: (word0 >> 16) as u16 as i16,
        colour: command.word(1)?,
        priority: command.word(2)?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Output {
    Literal {
        bytes: Vec<u8>,
    },

    Number {
        value_id: u32,
        digits: u8,
    },

    Clear,
    /// Sub-modes 2-6: the `beq` chain has no arm, so the handler returns 0
    /// having written only the fixed prologue.
    NoArm {
        submode: u8,
    },
}

pub fn command_8f(command: &DecodedCommand) -> io::Result<Output> {
    expect(command, 0x8f)?;
    let submode = command.argument >> 5;
    Ok(match submode {
        7 => Output::Clear,
        1 => {
            let word0 = command.word(0)?;
            Output::Number {
                value_id: word0 & 0xffff,
                digits: ((word0 >> 16) & 0xff) as u8,
            }
        }
        0 => {
            let mut bytes = Vec::new();
            'words: for word in &command.operands {
                for byte in word.to_le_bytes() {
                    if byte == 0 {
                        break 'words;
                    }
                    bytes.push(byte);
                }
            }
            Output::Literal { bytes }
        }
        other => Output::NoArm { submode: other },
    })
}

pub fn number_to_wide_text(value: u32, digits: u8) -> Vec<u8> {
    let text = format!("{value:>width$}", width = usize::from(digits));
    let mut out = Vec::with_capacity(text.len() * 2);
    for byte in text.bytes() {
        match byte {
            b' ' => out.extend_from_slice(&[0x81, 0x40]),
            b'-' => out.extend_from_slice(&[0x81, 0x7c]),
            other => out.extend_from_slice(&[0x82, other.wrapping_add(31)]),
        }
    }
    out
}

pub fn glyph_codes(bytes: &[u8]) -> Vec<u16> {
    let mut out = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let lead = bytes[index];
        if lead >= 0x81
            && let Some(&next) = bytes.get(index + 1)
        {
            out.push(u16::from(lead) | (u16::from(next) << 8));
            index += 2;
        } else {
            out.push(u16::from(lead));
            index += 1;
        }
    }
    out
}

/// A printable rendering of the bytes for a report line: ASCII passes through,
/// every other byte becomes `.`. The packed halfwords in
/// [`DebugTextLine::codes`] are the lossless form; this is the readable one,
/// and it does **not** claim to be a transcoding.
pub fn ascii(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&byte| {
            if (0x20..0x7f).contains(&byte) {
                byte as char
            } else {
                '.'
            }
        })
        .collect()
}

/// One line the debug block printed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DebugTextLine {
    pub tick: u64,

    pub x: i16,
    pub y: i16,
    pub colour: u32,
    pub priority: u32,

    pub submode: u8,
    /// Sub-mode 0's bytes, packed by [`glyph_codes`].
    pub codes: Vec<u16>,
    /// Sub-mode 0's raw bytes.
    pub bytes: Vec<u8>,
    /// Sub-mode 1's resolved value and column count.
    pub number: Option<(u32, u32, u8)>,
    pub ascii: String,
    /// Draw indices of the glyphs `PutText` found no cell for (no sprite):
    /// the shared text pool's answer for this print (see
    /// `text_pool::TextPool::text_out_sjis`).
    #[serde(default)]
    pub dropped_glyphs: Vec<u16>,
}

/// Counters a report prints without holding every line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DebugTextStats {
    pub layouts: u64,
    pub literals: u64,
    pub numbers: u64,
    pub clears: u64,
    pub no_arm: u64,
}

/// The template `_MES_DATA` the two commands write, and the lines they printed.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DebugTextState {
    pub origin: (i16, i16),
    /// `_MES_DATA+0x00`.
    pub colour: u32,
    /// `_MES_DATA+0x08`.
    pub priority: u32,

    pub laid_out: bool,
    /// The id every print carries once one has run.
    pub id: Option<u8>,
    lines: Vec<DebugTextLine>,
    pub dropped: u64,
    pub stats: DebugTextStats,
    /// Prints `TextOut` refused for want of a text slot (USA2B9A08..2B9A14):
    /// the console made no message for them.
    pub refused: u64,
}

impl DebugTextState {
    #[must_use]
    pub fn lines(&self) -> &[DebugTextLine] {
        &self.lines
    }

    /// Whether the block has printed anything at all this session.
    #[must_use]
    pub fn active(&self) -> bool {
        self.stats.literals != 0 || self.stats.numbers != 0 || self.stats.layouts != 0
    }

    pub fn layout(&mut self, layout: Layout) {
        self.origin = (layout.x, layout.y);
        self.colour = layout.colour;
        self.priority = layout.priority;
        self.laid_out = true;
        self.stats.layouts = self.stats.layouts.saturating_add(1);
    }

    /// A print whose `TextOut` found no slot: the template id is still
    /// written (Command_8f USA2D955C), and no line is made.
    pub fn refuse(&mut self) {
        self.id = Some(TEXT_ID);
        self.refused = self.refused.saturating_add(1);
    }

    pub fn output(&mut self, tick: u64, output: &Output, value: Option<u32>) {
        self.output_pooled(tick, output, value, Vec::new());
    }

    /// The bytes sub-modes 0 and 1 hand `TextOutforSJIS` (Command_8f
    /// USA2D95C8 / 2D960C): the literal, or `NumberToWideText`'s digits.
    #[must_use]
    pub fn print_bytes(output: &Output, value: Option<u32>) -> Option<Vec<u8>> {
        match output {
            Output::Literal { bytes } => Some(bytes.clone()),
            Output::Number { digits, .. } => Some(number_to_wide_text(value.unwrap_or(0), *digits)),
            _ => None,
        }
    }

    /// [`Self::output`] with the glyphs the text pool dropped.
    pub fn output_pooled(
        &mut self,
        tick: u64,
        output: &Output,
        value: Option<u32>,
        dropped_glyphs: Vec<u16>,
    ) {
        self.id = Some(TEXT_ID);
        match output {
            Output::Clear => {
                self.stats.clears = self.stats.clears.saturating_add(1);
                self.lines.clear();
                return;
            }
            Output::NoArm { .. } => {
                self.stats.no_arm = self.stats.no_arm.saturating_add(1);
                return;
            }
            Output::Literal { .. } => self.stats.literals = self.stats.literals.saturating_add(1),
            Output::Number { .. } => self.stats.numbers = self.stats.numbers.saturating_add(1),
        }
        let (codes, bytes, number, ascii_text) = match output {
            Output::Literal { bytes } => (glyph_codes(bytes), bytes.clone(), None, ascii(bytes)),
            Output::Number { value_id, digits } => {
                let resolved = value.unwrap_or(0);
                // The bytes are `NumberToWideText`'s own, so this line's glyph
                // codes are the Shift-JIS pairs the console prints and not the
                // ASCII the value was formatted as; the readable rendering
                // stays the decimal string.
                let bytes = number_to_wide_text(resolved, *digits);
                (
                    glyph_codes(&bytes),
                    bytes,
                    Some((*value_id, resolved, *digits)),
                    format!("{resolved:>width$}", width = usize::from(*digits)),
                )
            }
            _ => unreachable!("handled above"),
        };
        let line = DebugTextLine {
            tick,
            x: self.origin.0,
            y: self.origin.1,
            colour: self.colour,
            priority: self.priority,
            submode: match output {
                Output::Literal { .. } => 0,
                Output::Number { .. } => 1,
                _ => 0,
            },
            codes,
            bytes,
            number,
            ascii: ascii_text,
            dropped_glyphs,
        };
        // A menu redraws itself every Run, so an identical line at the same
        // place replaces the one already there rather than growing the log.
        if let Some(existing) = self
            .lines
            .iter_mut()
            .find(|held| held.x == line.x && held.y == line.y)
        {
            *existing = line;
            return;
        }
        if self.lines.len() >= LINE_LIMIT {
            self.dropped = self.dropped.saturating_add(1);
            self.lines.remove(0);
        }
        self.lines.push(line);
    }

    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.lines
            .iter()
            .map(|line| {
                std::mem::size_of::<DebugTextLine>()
                    + line.codes.capacity() * 2
                    + line.bytes.capacity()
                    + line.ascii.capacity()
            })
            .sum()
    }
}

#[cfg(test)]
#[path = "../tests/unit/debug_text_tests.rs"]
mod tests;
