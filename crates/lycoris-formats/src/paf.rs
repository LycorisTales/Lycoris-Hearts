use crate::reader::Reader;
use serde::Serialize;
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// `PAF1` as the little-endian word the engine compares (`lui 0x3146` /
/// `ori 0x4150`).
pub const MAGIC: [u8; 4] = *b"PAF1";
/// The header, and the offset of the first frame block (`paf + 16`).
pub const HEADER_BYTES: usize = 16;
/// A frame block's own header (`addiu s3, v0, 12`).
pub const BLOCK_HEADER_BYTES: usize = 12;
/// A record's header before its operands (`addiu s3, s3, 8`).
pub const RECORD_HEADER_BYTES: usize = 8;
/// Command slots the mask carries, two bits each.
pub const MASK_SLOTS: usize = 16;
/// Slots with a handler; 13-15 consume nothing.
pub const HANDLED_SLOTS: usize = 13;

pub const PAF_DISC_FILE: u32 = 203;
/// The `Kods` table entry of disc file 5 that holds the PAF external table.
pub const PAF_INDEX_SLOT: usize = 10;

pub const TALK_PAF_SLOT: u32 = 3;

pub const TALK_PAF_ID: u32 = 2;

/// Operand bytes per command slot, indexed by slot. Slots 13-15 have no
/// handler and consume nothing.
pub const OPERAND_BYTES: [usize; HANDLED_SLOTS] = [8, 4, 4, 4, 4, 4, 8, 4, 4, 4, 16, 4, 4];

/// A command slot's presence: the slot's two mask bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CommandKind {
    /// The operand replaces the field (mask value 1).
    Absolute,
    /// The operand is added to it — mask value 2 or 3, which no handler
    /// distinguishes, so the raw value is kept.
    Relative(u8),
}
impl CommandKind {
    /// `None` for an absent slot.
    pub fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            0 => None,
            1 => Some(Self::Absolute),
            other => Some(Self::Relative(other)),
        }
    }
    pub fn is_absolute(self) -> bool {
        self == Self::Absolute
    }
}

/// The destination of one command slot, named from the field the handler
/// writes. `Unhandled` is a slot the mask can set that has no handler; it
/// can never appear, because the walk skips 13-15 before dispatch, and
/// exists so `Command::field` is total.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Field {
    /// The sprite's attribute word, a value/mask merge.
    MaskedWord,
    /// The sprite's Z.
    Depth,

    Position,
    /// The source UV, u16 pair.
    SourceUv,
    /// The origin, u16 pair.
    Origin,
    /// The size, u16 pair.
    Size,
    /// The scale, f32 pair.
    Scale,
    /// One colour written to all four corners.
    Colour,
    /// The texture page word.
    TexturePage,
    /// The sprite's rotation angle, an f32.
    Angle,
    /// Four colours, one per corner.
    CornerColours,
    /// A byte pair the sprite takes.
    BytePair,
    /// A bit pair the sprite takes.
    BitPair,
    /// A slot with no handler.
    Unhandled,
}
impl Field {
    pub fn of_slot(slot: usize) -> Self {
        match slot {
            0 => Self::MaskedWord,
            1 => Self::Depth,
            2 => Self::Position,
            3 => Self::SourceUv,
            4 => Self::Origin,
            5 => Self::Size,
            6 => Self::Scale,
            7 => Self::Colour,
            8 => Self::TexturePage,
            9 => Self::Angle,
            10 => Self::CornerColours,
            11 => Self::BytePair,
            12 => Self::BitPair,
            _ => Self::Unhandled,
        }
    }
}

/// One present command slot with its operand bytes kept verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Command {
    pub slot: usize,
    pub field: Field,
    pub kind: CommandKind,
    /// The operand exactly as stored; nothing is reinterpreted at read time.
    pub operand: Vec<u8>,
}
impl Command {
    /// The operand's first and second halfword, the shape slots 2-5 take.
    pub fn pair_u16(&self) -> Option<[u16; 2]> {
        let reader = Reader::new(&self.operand);
        Some([reader.u16(0).ok()?, reader.u16(2).ok()?])
    }
    /// The same pair read signed, the shape slot 2 takes (`lh`).
    pub fn pair_i16(&self) -> Option<[i16; 2]> {
        self.pair_u16().map(|[x, y]| [x as i16, y as i16])
    }
    /// The operand's first word.
    pub fn word(&self) -> Option<u32> {
        Reader::new(&self.operand).u32(0).ok()
    }
    /// The operand's `index`-th word.
    pub fn word_at(&self, index: usize) -> Option<u32> {
        Reader::new(&self.operand).u32(index * 4).ok()
    }
    /// The operand's two floats, the shape slot 6 takes.
    pub fn pair_f32(&self) -> Option<[f32; 2]> {
        Some([
            f32::from_bits(self.word_at(0)?),
            f32::from_bits(self.word_at(1)?),
        ])
    }
}

/// One record: a primitive index and the command slots present on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Record {
    /// File offset of the record header, for reporting.
    pub offset: usize,
    /// `+0x00`, bounds-checked against the primitive count when played.
    pub primitive: u16,
    /// `+0x02`, never read and preserved.
    pub unknown: u16,
    /// `+0x04`, the raw mask.
    pub mask: u32,
    pub commands: Vec<Command>,
    /// Bytes the record occupies, header plus operands.
    pub bytes: usize,
}

/// One frame block of the doubly linked list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct FrameBlock {
    /// File offset of the block header — the base its deltas are relative to.
    pub offset: usize,
    /// `+0x00`, in frames.
    pub timestamp: u16,
    /// `+0x02`.
    pub record_count: u16,
    /// `+0x04`, words back to the previous block; 0 = none.
    pub back_words: u32,
    /// `+0x08`, words forward to the next block; 0 = end.
    pub forward_words: u32,
    pub records: Vec<Record>,
    /// Bytes the header and records consume — not necessarily
    /// `4 * forward_words`, which the reader reports separately.
    pub consumed: usize,
}
impl FrameBlock {
    /// The block `+0x08` names, as a file offset.
    pub fn next_offset(&self) -> Option<usize> {
        (self.forward_words != 0).then(|| self.offset + 4 * self.forward_words as usize)
    }
    /// The block `+0x04` names, as a file offset. `None` when the delta is zero
    /// or would step before the file.
    pub fn previous_offset(&self) -> Option<usize> {
        if self.back_words == 0 {
            return None;
        }
        self.offset.checked_sub(4 * self.back_words as usize)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoopMode {
    Stop,

    Restart,

    PingPong,

    Hold,
}
impl LoopMode {
    pub fn from_flags(flags: u8) -> Self {
        match (flags >> 6) & 3 {
            0 => Self::Stop,
            1 => Self::Restart,
            2 => Self::PingPong,
            _ => Self::Hold,
        }
    }
}

/// Reading budget. A PAF names its own extent only through its deltas, so both
/// a block count and a record count are refusal points, never targets.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    pub max_blocks: usize,
    pub max_records: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_blocks: 4096,
            max_records: 65536,
        }
    }
}

/// A parsed `PAF1` block: the header and its frame list in forward order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Paf {
    /// Offset of the `PAF1` word inside the archive member.
    pub offset: usize,

    pub attribute: u16,
    /// `+0x06`, never read and preserved.
    pub unknown: u16,
    /// `+0x08`, in frames.
    pub duration: u16,
    /// `+0x0A`.
    pub primitive_count: u16,
    /// `+0x0C`, words from `+0x10` to the last block.
    pub last_block_words: u32,
    pub blocks: Vec<FrameBlock>,
    /// The highest file offset any block or record reached.
    pub end: usize,
}

impl Paf {
    /// Parse the block at `offset`. Every read is bounded and every structural
    /// disagreement is `InvalidData`.
    pub fn parse(bytes: &[u8], offset: usize, limits: &Limits) -> io::Result<Self> {
        let reader = Reader::new(bytes);
        let magic = reader
            .array::<4>(offset)
            .map_err(|e| invalid(e.to_string()))?;
        if magic != MAGIC {
            return Err(invalid("missing PAF1 magic"));
        }
        let attribute = reader.u16(offset + 4).map_err(|e| invalid(e.to_string()))?;
        let unknown = reader.u16(offset + 6).map_err(|e| invalid(e.to_string()))?;
        let duration = reader.u16(offset + 8).map_err(|e| invalid(e.to_string()))?;
        let primitive_count = reader
            .u16(offset + 10)
            .map_err(|e| invalid(e.to_string()))?;
        let last_block_words = reader
            .u32(offset + 12)
            .map_err(|e| invalid(e.to_string()))?;
        let first = offset
            .checked_add(HEADER_BYTES)
            .ok_or_else(|| invalid("PAF header overflows the buffer"))?;

        let mut blocks: Vec<FrameBlock> = Vec::new();
        let mut records_seen = 0usize;
        let mut end = first;
        let mut cursor = Some(first);
        while let Some(block_offset) = cursor {
            if blocks.len() >= limits.max_blocks {
                return Err(invalid("PAF frame blocks exceed the block budget"));
            }
            if blocks.iter().any(|b| b.offset == block_offset) {
                return Err(invalid("PAF frame list revisits a block"));
            }
            let block = Self::block(bytes, block_offset, records_seen, limits)?;
            records_seen = records_seen.saturating_add(block.records.len());
            end = end.max(block.offset + block.consumed);
            cursor = match block.next_offset() {
                None => None,
                Some(next) if next <= block.offset => {
                    return Err(invalid("PAF forward delta does not advance"));
                }
                Some(next) => Some(next),
            };
            blocks.push(block);
        }
        if blocks.is_empty() {
            return Err(invalid("PAF has no frame block"));
        }
        Ok(Self {
            offset,
            attribute,
            unknown,
            duration,
            primitive_count,
            last_block_words,
            blocks,
            end,
        })
    }

    fn block(
        bytes: &[u8],
        offset: usize,
        records_seen: usize,
        limits: &Limits,
    ) -> io::Result<FrameBlock> {
        let reader = Reader::new(bytes);
        let timestamp = reader.u16(offset).map_err(|e| invalid(e.to_string()))?;
        let record_count = reader.u16(offset + 2).map_err(|e| invalid(e.to_string()))?;
        let back_words = reader.u32(offset + 4).map_err(|e| invalid(e.to_string()))?;
        let forward_words = reader.u32(offset + 8).map_err(|e| invalid(e.to_string()))?;
        if records_seen.saturating_add(usize::from(record_count)) > limits.max_records {
            return Err(invalid("PAF records exceed the record budget"));
        }
        let mut records = Vec::new();
        records
            .try_reserve(usize::from(record_count))
            .map_err(io::Error::other)?;
        let mut cursor = offset
            .checked_add(BLOCK_HEADER_BYTES)
            .ok_or_else(|| invalid("PAF block header overflows the buffer"))?;
        for _ in 0..record_count {
            let record = Self::record(bytes, cursor)?;
            cursor = cursor
                .checked_add(record.bytes)
                .ok_or_else(|| invalid("PAF record overflows the buffer"))?;
            records.push(record);
        }
        Ok(FrameBlock {
            offset,
            timestamp,
            record_count,
            back_words,
            forward_words,
            records,
            consumed: cursor - offset,
        })
    }

    fn record(bytes: &[u8], offset: usize) -> io::Result<Record> {
        let reader = Reader::new(bytes);
        let primitive = reader.u16(offset).map_err(|e| invalid(e.to_string()))?;
        let unknown = reader.u16(offset + 2).map_err(|e| invalid(e.to_string()))?;
        let mask = reader.u32(offset + 4).map_err(|e| invalid(e.to_string()))?;
        let mut commands = Vec::new();
        let mut cursor = offset
            .checked_add(RECORD_HEADER_BYTES)
            .ok_or_else(|| invalid("PAF record header overflows the buffer"))?;
        for slot in 0..MASK_SLOTS {
            let bits = ((mask >> (2 * slot)) & 3) as u8;
            let Some(kind) = CommandKind::from_bits(bits) else {
                continue;
            };
            // Slots 13-15 dispatch nowhere and consume no operand, so a mask
            // that sets them is legal and inert.
            let Some(&length) = OPERAND_BYTES.get(slot) else {
                continue;
            };
            let operand = reader
                .bytes(cursor, length)
                .map_err(|e| invalid(e.to_string()))?;
            let mut kept = Vec::new();
            kept.try_reserve_exact(length).map_err(io::Error::other)?;
            kept.extend_from_slice(operand);
            commands.push(Command {
                slot,
                field: Field::of_slot(slot),
                kind,
                operand: kept,
            });
            cursor += length;
        }
        Ok(Record {
            offset,
            primitive,
            unknown,
            mask,
            commands,
            bytes: cursor - offset,
        })
    }

    pub fn last_block(&self) -> Option<&FrameBlock> {
        let target = self.offset + HEADER_BYTES + 4 * self.last_block_words as usize;
        self.blocks.iter().find(|b| b.offset == target)
    }

    /// Whether `+0x0C` names the final block of the forward walk. Every shipped
    /// block read so far satisfies it; a file that does not is reported, not
    /// refused, because playback never reads `+0x0C` forwards.
    pub fn last_block_agrees(&self) -> bool {
        match (self.last_block(), self.blocks.last()) {
            (Some(named), Some(final_block)) => named.offset == final_block.offset,
            _ => false,
        }
    }

    /// Whether every `+0x04` names the block before it, which is what a walk in
    /// reverse depends on.
    pub fn back_links_agree(&self) -> bool {
        self.blocks.windows(2).all(|pair| match pair {
            [previous, current] => current.previous_offset() == Some(previous.offset),
            _ => true,
        }) && self.blocks.first().is_some_and(|b| b.back_words == 0)
    }

    /// Whether timestamps never decrease, which is what the forward clock test
    /// depends on.
    pub fn timestamps_ascend(&self) -> bool {
        self.blocks
            .windows(2)
            .all(|pair| matches!(pair, [a, b] if a.timestamp <= b.timestamp))
    }

    /// Whether every record names a primitive the pool has. Playback tolerates
    /// the rest by writing a scratch primitive, so this is a report, not a
    /// refusal.
    pub fn primitive_indices_in_range(&self) -> bool {
        self.blocks
            .iter()
            .flat_map(|b| b.records.iter())
            .all(|r| r.primitive < self.primitive_count)
    }

    /// Blocks whose timestamp `clock` has reached, in forward order: exactly
    /// the ones playback has applied when it stops on the first block it has
    /// not.
    pub fn blocks_through(&self, clock: f32) -> impl Iterator<Item = &FrameBlock> {
        self.blocks
            .iter()
            .take_while(move |b| clock >= f32::from(b.timestamp))
    }

    pub fn pending_block(&self, clock: f32) -> Option<&FrameBlock> {
        self.blocks.iter().find(|b| clock < f32::from(b.timestamp))
    }

    pub fn evaluate(&self, clock: f32, offset: [i16; 2]) -> Sequence {
        let mut sequence = Sequence::new(self.primitive_count, offset);
        for block in self.blocks_through(clock) {
            for record in &block.records {
                sequence.apply(record);
            }
        }
        sequence.clock = clock;
        sequence
    }

    /// Compose reached animation commands over a setup pool for evaluation at
    /// clock zero. Sequences edit the existing primitive pool; pending setup
    /// keys are not a second running sequence. Remove those future keys before
    /// appending, or the ordered evaluator stops before the appended commands
    /// (for example the Camp count entry 370, which is also its setup).
    /// Previously composed commands have timestamp zero and keep their order.
    pub fn compose_animation(&mut self, animation: &Self, clock: f32) {
        self.blocks.retain(|block| block.timestamp == 0);
        self.blocks
            .extend(animation.blocks_through(clock).cloned().map(|mut block| {
                block.timestamp = 0;
                block
            }));
    }

    pub fn advance(&self, clock: f32, step: f32, mode: LoopMode) -> Advance {
        let duration = f32::from(self.duration);
        let next = clock + step;
        if duration <= 0.0 {
            return Advance {
                clock: 0.0,
                reversed: false,
                finished: matches!(mode, LoopMode::Stop),
            };
        }
        if next < duration && next > 0.0 {
            return Advance {
                clock: next,
                reversed: false,
                finished: false,
            };
        }
        match mode {
            LoopMode::Hold => Advance {
                clock: next,
                reversed: false,
                finished: false,
            },
            LoopMode::Stop => Advance {
                clock: if step < 0.0 { 0.0 } else { duration },
                reversed: false,
                finished: true,
            },
            LoopMode::Restart => {
                let overshoot = next.abs() % duration;
                Advance {
                    clock: if step < 0.0 {
                        duration - overshoot
                    } else {
                        overshoot
                    },
                    reversed: false,
                    finished: false,
                }
            }
            LoopMode::PingPong => Advance {
                clock: if step < 0.0 {
                    -next
                } else {
                    duration - (next - duration)
                },
                reversed: true,
                finished: false,
            },
        }
    }
}

/// What one clock advance left behind.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Advance {
    pub clock: f32,
    /// Whether the direction bit flipped.
    pub reversed: bool,
    /// Whether the finished bit was raised.
    pub finished: bool,
}

/// One primitive's fields as the commands leave them. Every field is `None`
/// until a command writes it, so "the file never sets this" is distinguishable
/// from "the file sets it to zero".
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, serde::Deserialize)]
pub struct Primitive {
    /// The attribute word after every value/mask merge.
    pub masked_word: u32,
    /// Whether any slot-0 command touched it.
    pub masked_word_written: bool,

    pub attribute_mask: u32,
    /// The sprite's Z.
    pub depth: Option<u32>,
    /// The position, with the sequence offset already applied.
    pub position: Option<[i16; 2]>,
    /// The source UV.
    pub source_uv: Option<[u16; 2]>,
    /// The origin.
    pub origin: Option<[u16; 2]>,
    /// The size.
    pub size: Option<[u16; 2]>,
    /// The scale.
    pub scale: Option<[f32; 2]>,
    /// The four corner colours, in the sprite's corner order.
    pub colours: Option<[u32; 4]>,
    /// The slot-8 word, kept whole.
    pub texture_page: Option<u32>,
    /// The slot-9 float.
    pub angle: Option<f32>,
    /// The slot-11 byte pair.
    pub byte_pair: Option<[u8; 2]>,
    /// The slot-12 bit pair.
    pub bit_pair: Option<[u8; 2]>,
}
impl Primitive {
    pub fn texture_page_fields(&self) -> Option<TexturePageFields> {
        let word = self.texture_page?;
        let page_byte = (word >> 8) & 0xFF;
        Some(TexturePageFields {
            helper_page: (word & 0xFF) as u8,
            buffer: if page_byte == 0xFF {
                -1
            } else {
                page_byte as i32
            },
            arg0: (word >> 16) & 1,
            arg1: (word >> 17) & 3,
            arg2: word >> 20,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct TexturePageFields {
    pub helper_page: u8,
    /// `(word >> 8) & 0xFF`, with `0xFF` meaning `-1`.
    pub buffer: i32,
    pub arg0: u32,
    pub arg1: u32,
    pub arg2: u32,
}

/// The primitive pool at one clock value.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct Sequence {
    pub clock: f32,

    pub offset: [i16; 2],
    pub primitives: Vec<Primitive>,
    /// Records whose primitive index the pool does not have. Playback writes
    /// them to a scratch primitive, so they are counted and dropped.
    pub scratch_records: usize,
}
impl Sequence {
    /// A bounded, absolute-command representation of the live primitive pool.
    /// This is host storage, not an authored PAF file. It lets an owner retain
    /// relative edits across successive animations without replaying its entire
    /// history or losing fields that the next animation does not touch.
    pub fn snapshot(&self) -> Paf {
        let records: Vec<_> = self
            .primitives
            .iter()
            .enumerate()
            .map(|(index, p)| {
                let mut commands = Vec::new();
                let mut push = |slot, operand: Vec<u8>| {
                    commands.push(Command {
                        slot,
                        field: Field::of_slot(slot),
                        kind: CommandKind::Absolute,
                        operand,
                    })
                };
                if p.masked_word_written {
                    push(
                        0,
                        [p.masked_word, p.attribute_mask]
                            .into_iter()
                            .flat_map(u32::to_le_bytes)
                            .collect(),
                    );
                }
                if let Some(v) = p.depth {
                    push(1, v.to_le_bytes().to_vec());
                }
                if let Some(v) = p.position {
                    push(2, v.into_iter().flat_map(i16::to_le_bytes).collect());
                }
                if let Some(v) = p.source_uv {
                    push(3, v.into_iter().flat_map(u16::to_le_bytes).collect());
                }
                if let Some(v) = p.origin {
                    push(4, v.into_iter().flat_map(u16::to_le_bytes).collect());
                }
                if let Some(v) = p.size {
                    push(5, v.into_iter().flat_map(u16::to_le_bytes).collect());
                }
                if let Some(v) = p.scale {
                    push(6, v.into_iter().flat_map(f32::to_le_bytes).collect());
                }
                if let Some(v) = p.texture_page {
                    push(8, v.to_le_bytes().to_vec());
                }
                if let Some(v) = p.angle {
                    push(9, v.to_le_bytes().to_vec());
                }
                if let Some(v) = p.colours {
                    push(10, v.into_iter().flat_map(u32::to_le_bytes).collect());
                }
                if let Some([a, b]) = p.byte_pair {
                    push(11, vec![a, b, 0, 0]);
                }
                if let Some([a, b]) = p.bit_pair {
                    push(12, vec![a | (b << 1), 0, 0, 0]);
                }
                Record {
                    offset: 0,
                    primitive: index as u16,
                    unknown: 0,
                    mask: commands
                        .iter()
                        .fold(0, |mask, c| mask | (1 << (c.slot * 2))),
                    bytes: RECORD_HEADER_BYTES
                        + commands.iter().map(|c| c.operand.len()).sum::<usize>(),
                    commands,
                }
            })
            .collect();
        Paf {
            offset: 0,
            attribute: 0,
            unknown: 0,
            duration: 0,
            primitive_count: self.primitives.len() as u16,
            last_block_words: 0,
            end: 0,
            blocks: vec![FrameBlock {
                offset: HEADER_BYTES,
                timestamp: 0,
                record_count: records.len() as u16,
                back_words: 0,
                forward_words: 0,
                consumed: 12 + records.iter().map(|r| r.bytes).sum::<usize>(),
                records,
            }],
        }
    }

    fn new(count: u16, offset: [i16; 2]) -> Self {
        Self {
            clock: 0.0,
            offset,
            primitives: vec![Primitive::default(); usize::from(count)],
            scratch_records: 0,
        }
    }
    fn apply(&mut self, record: &Record) {
        let offset = self.offset;
        let Some(primitive) = self.primitives.get_mut(usize::from(record.primitive)) else {
            self.scratch_records += 1;
            return;
        };
        for command in &record.commands {
            apply_command(primitive, command, offset);
        }
    }
}

fn add_i16(current: Option<[i16; 2]>, delta: [i16; 2]) -> [i16; 2] {
    let base = current.unwrap_or([0, 0]);
    [
        base[0].wrapping_add(delta[0]),
        base[1].wrapping_add(delta[1]),
    ]
}
fn add_u16(current: Option<[u16; 2]>, delta: [u16; 2]) -> [u16; 2] {
    let base = current.unwrap_or([0, 0]);
    [
        base[0].wrapping_add(delta[0]),
        base[1].wrapping_add(delta[1]),
    ]
}

/// Apply one reached keyframe command to the current live primitive state.
pub fn apply_command(primitive: &mut Primitive, command: &Command, offset: [i16; 2]) {
    let absolute = command.kind.is_absolute();
    match command.field {
        Field::MaskedWord => {
            if let (Some(value), Some(mask)) = (command.word_at(0), command.word_at(1)) {
                primitive.masked_word = (primitive.masked_word & !mask) | (value & mask);
                primitive.masked_word_written = true;
                primitive.attribute_mask |= mask;
            }
        }
        Field::Depth => {
            if let Some(value) = command.word() {
                primitive.depth = Some(if absolute {
                    value
                } else {
                    primitive.depth.unwrap_or(0).wrapping_add(value)
                });
            }
        }
        Field::Position => {
            if let Some(pair) = command.pair_i16() {
                primitive.position = Some(if absolute {
                    [
                        pair[0].wrapping_add(offset[0]),
                        pair[1].wrapping_add(offset[1]),
                    ]
                } else {
                    add_i16(primitive.position, pair)
                });
            }
        }
        Field::SourceUv => {
            if let Some(pair) = command.pair_u16() {
                primitive.source_uv = Some(if absolute {
                    pair
                } else {
                    add_u16(primitive.source_uv, pair)
                });
            }
        }
        Field::Origin => {
            if let Some(pair) = command.pair_u16() {
                primitive.origin = Some(if absolute {
                    pair
                } else {
                    add_u16(primitive.origin, pair)
                });
            }
        }
        Field::Size => {
            if let Some(pair) = command.pair_u16() {
                primitive.size = Some(if absolute {
                    pair
                } else {
                    add_u16(primitive.size, pair)
                });
            }
        }
        Field::Scale => {
            if let Some(pair) = command.pair_f32() {
                let base = primitive.scale.unwrap_or([0.0, 0.0]);
                primitive.scale = Some(if absolute {
                    pair
                } else {
                    [base[0] + pair[0], base[1] + pair[1]]
                });
            }
        }
        Field::Colour => {
            if let Some(value) = command.word() {
                primitive.colours = Some(colours(primitive.colours, [value; 4], absolute));
            }
        }
        Field::CornerColours => {
            let read = |i| command.word_at(i);
            if let (Some(a), Some(b), Some(c), Some(d)) = (read(0), read(1), read(2), read(3)) {
                primitive.colours = Some(colours(primitive.colours, [a, b, c, d], absolute));
            }
        }
        Field::TexturePage => {
            if let Some(value) = command.word() {
                primitive.texture_page = Some(value);
            }
        }
        Field::Angle => {
            if let Some(value) = command.word() {
                let value = f32::from_bits(value);
                primitive.angle = Some(if absolute {
                    value
                } else {
                    primitive.angle.unwrap_or(0.0) + value
                });
            }
        }
        Field::BytePair => {
            if let Some(value) = command.word() {
                primitive.byte_pair = Some([(value & 0xFF) as u8, ((value >> 8) & 0xFF) as u8]);
            }
        }
        Field::BitPair => {
            if let Some(&byte) = command.operand.first() {
                primitive.bit_pair = Some([byte & 1, (byte >> 1) & 1]);
            }
        }
        Field::Unhandled => {}
    }
}

/// Relative colours add a signed operand byte to each unsigned channel and
/// saturate the result to 0..255. Absolute colours remain unsigned.
fn colours(current: Option<[u32; 4]>, values: [u32; 4], absolute: bool) -> [u32; 4] {
    if absolute {
        return values;
    }
    let base = current.unwrap_or([0; 4]);
    std::array::from_fn(|i| {
        let (a, b) = (base[i].to_le_bytes(), values[i].to_le_bytes());
        u32::from_le_bytes(std::array::from_fn(|byte| {
            (i16::from(a[byte]) + i16::from(b[byte] as i8)).clamp(0, 255) as u8
        }))
    })
}

// ------------------------------------------------------------ the archives --

/// One PAF archive: a data-centre PAF id, its span in disc file 203 and the
/// decoded `Kods` its members live in.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PafArchive {
    pub id: u32,
    /// Byte span in disc file 203, as the index's own shifted sector values.
    pub span: std::ops::Range<u64>,
    /// The decoded archive bytes.
    pub bytes: Vec<u8>,
}
impl PafArchive {
    pub fn kods(&self) -> io::Result<crate::kods::Kods<'_>> {
        crate::kods::Kods::parse(&self.bytes, 0)
    }
    /// The `PAF1` block at member `index`, or `None` when the slot is a
    /// sentinel. A live slot that is not a `PAF1` is an error, not `None`.
    pub fn member(&self, index: usize, limits: &Limits) -> io::Result<Option<Paf>> {
        let Some(offset) = self.kods()?.internal_address(index)? else {
            return Ok(None);
        };
        Paf::parse(&self.bytes, offset, limits).map(Some)
    }
}

/// The data centre's PAF external table, as [`read_archives`] resolves it: table entry
/// [`PAF_INDEX_SLOT`] of disc file 5, whose external spans address disc file [`PAF_DISC_FILE`].
fn paf_table(
    source: &dyn crate::source::AssetSource,
    budget: usize,
) -> io::Result<(Vec<u8>, usize, u64)> {
    use lycoris_core::DiskIndex;
    let index_size = source.size(DiskIndex(5))?;
    if index_size > budget as u64 {
        return Err(invalid("datacenter index exceeds byte budget"));
    }
    let index = source.read_range(DiskIndex(5), 0, index_size)?;
    let top = crate::kods::Kods::parse(&index, 0)?;
    let table = top
        .internal_address(PAF_INDEX_SLOT)?
        .ok_or_else(|| invalid("datacenter has no PAF index"))?;
    let archive_size = source.size(DiskIndex(PAF_DISC_FILE))?;
    Ok((index, table, archive_size))
}

/// Decode one external span of disc file [`PAF_DISC_FILE`].
fn decode_archive(
    source: &dyn crate::source::AssetSource,
    id: usize,
    span: std::ops::Range<u64>,
    budget: usize,
) -> io::Result<PafArchive> {
    use lycoris_core::DiskIndex;
    let length = span.end - span.start;
    if length > budget as u64 {
        return Err(invalid("PAF archive exceeds byte budget"));
    }
    let raw = source.read_range(DiskIndex(PAF_DISC_FILE), span.start, length)?;
    let header = crate::slz::Header::parse(&raw)?;
    let compressed = usize::try_from(header.compressed_size)
        .map_err(|_| invalid("PAF archive length overflow"))?;
    let payload = raw
        .get(16..16 + compressed)
        .ok_or_else(|| invalid("truncated PAF archive payload"))?;
    let mut scratch = Vec::new();
    let payload = if header.encrypted {
        scratch
            .try_reserve_exact(payload.len())
            .map_err(io::Error::other)?;
        scratch.extend_from_slice(payload);
        crate::slz::decrypt(&mut scratch);
        &scratch
    } else {
        payload
    };
    let bytes = crate::slz::decode_payload(
        payload,
        header.mode,
        usize::try_from(header.raw_size).map_err(|_| invalid("PAF archive size overflow"))?,
        budget,
    )?;
    Ok(PafArchive {
        id: id as u32,
        span,
        bytes,
    })
}

pub fn read_archive(
    source: &dyn crate::source::AssetSource,
    id: u32,
    budget: usize,
) -> io::Result<Option<PafArchive>> {
    let (index, table, archive_size) = paf_table(source, budget)?;
    let table = crate::kods::Kods::parse(&index, table)?;
    let id = usize::try_from(id).map_err(|_| invalid("PAF archive id overflow"))?;
    // The last entry is the terminator every external span ends on.
    if id + 1 >= table.count {
        return Ok(None);
    }
    let Some(span) = table.external_span(id, archive_size)? else {
        return Ok(None);
    };
    if span.is_empty() {
        return Ok(None);
    }
    decode_archive(source, id, span, budget).map(Some)
}

/// Read the data centre's PAF index: table entry [`PAF_INDEX_SLOT`] of disc file 5, whose
/// external spans address disc file 203. `budget` bounds every decode.
pub fn read_archives(
    source: &dyn crate::source::AssetSource,
    budget: usize,
) -> io::Result<Vec<PafArchive>> {
    let (index, table, archive_size) = paf_table(source, budget)?;
    let table = crate::kods::Kods::parse(&index, table)?;
    let mut archives = Vec::new();
    // The last entry is the terminator every external span ends on.
    for id in 0..table.count.saturating_sub(1) {
        let Some(span) = table.external_span(id, archive_size)? else {
            continue;
        };
        if span.is_empty() {
            continue;
        }
        archives.push(decode_archive(source, id, span, budget)?);
    }
    Ok(archives)
}

/// Disc file of 2-D texture index 0; index `i` is `TEXTURE_DISC_FILE_BASE + i`.
pub const TEXTURE_DISC_FILE_BASE: u32 = 189;

pub const TEXTURE_INDEX_COUNT: u32 = 13;
/// Disc file 5's `Kods` slot holding 2-D texture index 0: the texture table starts one entry
/// after the PAF index slot [`PAF_INDEX_SLOT`].
pub const TEXTURE_INDEX_SLOT_BASE: usize = PAF_INDEX_SLOT + 1;

pub const SYSTEM_TEXTURE_SLOT: u16 = 0;

pub const PAGE_KEEP: u8 = 0xFF;

pub const PSM_SLOT_DEFAULT: u8 = 0xFF;

pub const FOUR_BIT_PSM: [u8; 3] = [0x14, 0x24, 0x2C];
/// `PSMT4HL` - the sprite reads the low nibble of the slot's 8-bit body.
pub const PSMT4HL: u8 = 0x24;
/// `PSMT4HH` - the sprite reads the high nibble.
pub const PSMT4HH: u8 = 0x2C;

pub const PSMT8H: u8 = 0x1B;

pub const CLUT_BLOCK_ENTRIES: usize = 16;

/// Disc file holding 2-D texture index `index`, or `None` past the table.
#[must_use]
pub const fn texture_disc_file(index: u32) -> Option<lycoris_core::DiskIndex> {
    if index < TEXTURE_INDEX_COUNT {
        Some(lycoris_core::DiskIndex(TEXTURE_DISC_FILE_BASE + index))
    } else {
        None
    }
}

/// Disc file 5 `Kods` slot for 2-D texture index `index`.
#[must_use]
pub const fn texture_index_slot(index: u32) -> Option<usize> {
    if index < TEXTURE_INDEX_COUNT {
        Some(TEXTURE_INDEX_SLOT_BASE + index as usize)
    } else {
        None
    }
}

#[must_use]
pub const fn is_four_bit_psm(psm: u8) -> bool {
    psm == FOUR_BIT_PSM[0] || psm == FOUR_BIT_PSM[1] || psm == FOUR_BIT_PSM[2]
}

/// Which half of an 8-bit body a `PSMT4H*` draw reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Nibble {
    /// `PSMT4HL`: `index & 0x0F`.
    Low,
    /// `PSMT4HH`: `index >> 4`.
    High,
}
impl Nibble {
    /// The 4-bit index this format reads out of an 8-bit storage byte.
    #[must_use]
    pub const fn of(self, byte: u8) -> u8 {
        match self {
            Self::Low => byte & 0x0F,
            Self::High => byte >> 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct TexturePage {
    /// `word & 0xFF`, or `None` for the [`PAGE_KEEP`] sentinel.
    pub page: Option<u8>,
    /// `(word >> 8) & 0xFF`, or `None` for [`PSM_SLOT_DEFAULT`].
    pub psm: Option<u8>,
    /// `(word >> 16) & 1` - `TEX0` bit 34.
    pub tcc: u8,
    /// `(word >> 17) & 3` - `TEX0` bits 35-36.
    pub tfx: u8,

    pub selector: u32,
}
impl TexturePage {
    #[must_use]
    pub const fn from_word(word: u32) -> Self {
        let page = (word & 0xFF) as u8;
        let psm = ((word >> 8) & 0xFF) as u8;
        Self {
            page: if page == PAGE_KEEP { None } else { Some(page) },
            psm: if psm == PSM_SLOT_DEFAULT {
                None
            } else {
                Some(psm)
            },
            tcc: ((word >> 16) & 1) as u8,
            tfx: ((word >> 17) & 3) as u8,
            selector: word >> 20,
        }
    }

    #[must_use]
    pub const fn texture_slot(&self, base: u16, current: u16) -> u16 {
        match self.page {
            Some(page) => base.wrapping_add(page as u16),
            None => current,
        }
    }
    /// The `TEX0` fields, given the PSM the slot's own record carries for the
    /// `-1` case.
    #[must_use]
    pub const fn binding(&self, slot_psm: u8) -> PageBinding {
        let psm = match self.psm {
            Some(psm) => psm,
            None => slot_psm,
        };
        let four_bit = is_four_bit_psm(psm);
        PageBinding {
            psm,
            tcc: self.tcc,
            tfx: self.tfx,
            four_bit,
            clut_block: if four_bit {
                (self.selector & 0xF0) >> 2
            } else {
                self.selector
            },
            csa: if four_bit {
                (self.selector & 0x0F) as u8
            } else {
                0
            },
            nibble: match psm {
                PSMT4HL => Some(Nibble::Low),
                PSMT4HH => Some(Nibble::High),
                _ => None,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct PageBinding {
    /// The draw word's PSM.
    pub psm: u8,
    /// `TEX0` bit 34.
    pub tcc: u8,
    /// `TEX0` bits 35-36; 0 is `MODULATE`.
    pub tfx: u8,

    pub four_bit: bool,

    pub clut_block: u32,

    pub csa: u8,
    /// For a `PSMT4H*` draw, which nibble of the 8-bit body it reads.
    pub nibble: Option<Nibble>,
}
impl PageBinding {
    #[must_use]
    pub const fn clut_entries(&self) -> usize {
        if self.four_bit {
            CLUT_BLOCK_ENTRIES
        } else {
            256
        }
    }

    #[must_use]
    pub const fn first_entry(&self) -> usize {
        (self.clut_block as usize + self.csa as usize) * CLUT_BLOCK_ENTRIES
    }
}

pub const ATTRIBUTE_HIDDEN: u32 = 0x8000_0000;
/// Bit 30: `PRIM |= ABE`.
pub const ATTRIBUTE_BLEND: u32 = 0x4000_0000;
/// Bit 28: `PRIM |= TME | FST`.
pub const ATTRIBUTE_TEXTURE: u32 = 0x1000_0000;

pub const ATTRIBUTE_WIDE_SCALE: u32 = 0x0800_0000;

pub const SEED_ATTRIBUTE: u32 = ATTRIBUTE_HIDDEN;

pub const CURSOR_SEED_ATTRIBUTE: u32 = 0x5000_0000;

impl Primitive {
    /// The slot-8 word, named. `None` when the frame never set one.
    #[must_use]
    pub fn page(&self) -> Option<TexturePage> {
        self.texture_page.map(TexturePage::from_word)
    }
    /// The attribute word: the caller's seed under this frame's masked merge.
    /// A PAF frame writes only the bits its own mask names, so the seed is half
    /// the answer and is never guessed here.
    #[must_use]
    pub const fn attribute(&self, seed: u32) -> u32 {
        (seed & !self.attribute_mask) | self.masked_word
    }

    #[must_use]
    pub const fn hidden(&self, seed: u32) -> bool {
        self.attribute(seed) & ATTRIBUTE_HIDDEN != 0
    }

    #[must_use]
    pub const fn blended(&self, seed: u32) -> bool {
        self.attribute(seed) & ATTRIBUTE_BLEND != 0
    }

    #[must_use]
    pub const fn textured(&self, seed: u32) -> bool {
        self.attribute(seed) & ATTRIBUTE_TEXTURE != 0
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TexturePageImage {
    bytes: Vec<u8>,
    offset: usize,
}
fn csm1_palette_sources(
    transfer: &crate::fis::Transfer,
    binding: &PageBinding,
    storage_entries: usize,
) -> io::Result<Vec<usize>> {
    if transfer.destination_psm() != 0 {
        return Err(invalid("page CLUT upload is not PSMCT32"));
    }
    let [width, height] = transfer.dimensions();
    let width = usize::from(width);
    let height = usize::from(height);
    if width
        .checked_mul(height)
        .ok_or_else(|| invalid("page CLUT upload size overflow"))?
        != storage_entries
    {
        return Err(invalid("page CLUT storage and upload dimensions disagree"));
    }
    let pages_across = ((transfer.bitbltbuf >> 48) & 0x3f) as usize;
    let destination_x = ((transfer.trxpos >> 32) & 0x7ff) as usize;
    let destination_y = ((transfer.trxpos >> 48) & 0x7ff) as usize;
    let mut uploaded = Vec::new();
    uploaded
        .try_reserve_exact(storage_entries)
        .map_err(io::Error::other)?;
    for y in 0..height {
        for x in 0..width {
            uploaded.push((
                crate::gs::Layout::Psmct32.address(
                    destination_x + x,
                    destination_y + y,
                    pages_across,
                )?,
                y * width + x,
            ));
        }
    }

    let block_words = usize::try_from(binding.clut_block)
        .map_err(|_| invalid("page CLUT block does not fit usize"))?
        .checked_mul(64)
        .ok_or_else(|| invalid("page CLUT block offset overflow"))?;
    let cache_first = if binding.four_bit {
        usize::from(binding.csa) * CLUT_BLOCK_ENTRIES
    } else {
        0
    };
    let count = binding.clut_entries();
    let mut sources = Vec::new();
    sources.try_reserve_exact(count).map_err(io::Error::other)?;
    for index in 0..count {
        let entry = cache_first
            .checked_add(index)
            .ok_or_else(|| invalid("page CLUT cache entry overflow"))?;
        let canonical = (entry & !24) | ((entry & 8) << 1) | ((entry & 16) >> 1);
        let word = crate::gs::Layout::Psmct32.address(canonical % 16, canonical / 16, 1)?;
        let target = block_words
            .checked_add(word)
            .ok_or_else(|| invalid("page CLUT GS address overflow"))?;
        let source = uploaded
            .iter()
            .rev()
            .find_map(|(address, source)| (*address == target).then_some(*source))
            .ok_or_else(|| invalid(format!("page CLUT upload does not cover GS word {target}")))?;
        sources.push(source);
    }
    Ok(sources)
}

impl TexturePageImage {
    /// Take ownership of a buffer holding an `FIS` at `offset`.
    pub fn new(bytes: Vec<u8>, offset: usize, max_image_bytes: usize) -> io::Result<Self> {
        let page = Self { bytes, offset };
        page.image(max_image_bytes)?;
        Ok(page)
    }
    /// The `FIS` view.
    pub fn image(&self, max_image_bytes: usize) -> io::Result<crate::fis::Image<'_>> {
        crate::fis::parse(&self.bytes, self.offset, max_image_bytes)
    }
    /// The whole buffer, so a caller can compare a resident page with a disc
    /// one byte for byte.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Where the `FIS` starts inside [`Self::bytes`].
    #[must_use]
    pub const fn offset(&self) -> usize {
        self.offset
    }
    /// The page's dimensions in texels.
    pub fn dimensions(&self, max_image_bytes: usize) -> io::Result<[u32; 2]> {
        self.image(max_image_bytes)?.dimensions()
    }

    pub fn palette(
        &self,
        binding: &PageBinding,
        max_image_bytes: usize,
    ) -> io::Result<Vec<[u8; 4]>> {
        let image = self.image(max_image_bytes)?;
        let storage = image.palette_storage;
        if storage.len() % 4 != 0 {
            return Err(invalid("page CLUT storage is not whole PSMCT32 entries"));
        }
        let offset = image
            .clut_packet_offset
            .ok_or_else(|| invalid("indexed page has no CLUT upload"))?;
        let transfer = crate::fis::validate_upload(&self.bytes, offset, storage.len())?;
        let sources = csm1_palette_sources(&transfer, binding, storage.len() / 4)?;
        let mut palette = Vec::new();
        palette
            .try_reserve_exact(sources.len())
            .map_err(io::Error::other)?;
        for source in sources {
            let at = source
                .checked_mul(4)
                .ok_or_else(|| invalid("CLUT entry offset overflow"))?;
            let bytes = storage
                .get(at..at + 4)
                .ok_or_else(|| invalid(format!("page CLUT has no entry {source}")))?;
            palette.push([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        Ok(palette)
    }
    /// Every reading of this page its own CLUT upload can serve: for a
    /// four-bit body each sixteen-colour palette, and for an eight-bit body
    /// each whole palette and, when `nibbles`, each sixteen-colour palette
    /// over each half of the byte. `TCC` and `TFX` are left at texture alpha
    /// and `MODULATE`; they do not change [`Self::rgba`].
    pub fn readings(&self, nibbles: bool, max_image_bytes: usize) -> io::Result<Vec<PageBinding>> {
        let image = self.image(max_image_bytes)?;
        let offset = image
            .clut_packet_offset
            .ok_or_else(|| invalid("indexed page has no CLUT upload"))?;
        let transfer =
            crate::fis::validate_upload(&self.bytes, offset, image.palette_storage.len())?;
        let [width, height] = transfer.dimensions().map(usize::from);
        let pages_across = ((transfer.bitbltbuf >> 48) & 0x3f) as usize;
        let destination_x = ((transfer.trxpos >> 32) & 0x7ff) as usize;
        let destination_y = ((transfer.trxpos >> 48) & 0x7ff) as usize;
        let mut blocks = std::collections::BTreeSet::new();
        for y in 0..height {
            for x in 0..width {
                let word = crate::gs::Layout::Psmct32.address(
                    destination_x + x,
                    destination_y + y,
                    pages_across,
                )?;
                blocks.insert(u32::try_from(word / 64).map_err(io::Error::other)?);
            }
        }
        let four_bit_body = is_four_bit_psm(image.psm as u8);
        let mut readings = Vec::new();
        for block in blocks {
            let mut candidates = Vec::new();
            let sixteen = |psm: u8, nibble: Option<Nibble>, candidates: &mut Vec<PageBinding>| {
                // A four-bit draw names its CLUT block in steps of four.
                if block % 4 == 0 {
                    candidates.extend((0..16).map(|csa| PageBinding {
                        psm,
                        tcc: 1,
                        tfx: 0,
                        four_bit: true,
                        clut_block: block,
                        csa,
                        nibble,
                    }));
                }
            };
            if four_bit_body {
                sixteen(image.psm as u8, None, &mut candidates);
            } else {
                candidates.push(PageBinding {
                    psm: image.psm as u8,
                    tcc: 1,
                    tfx: 0,
                    four_bit: false,
                    clut_block: block,
                    csa: 0,
                    nibble: None,
                });
                if nibbles {
                    sixteen(PSMT4HL, Some(Nibble::Low), &mut candidates);
                    sixteen(PSMT4HH, Some(Nibble::High), &mut candidates);
                }
            }
            readings.extend(
                candidates
                    .into_iter()
                    .filter(|binding| self.palette(binding, max_image_bytes).is_ok()),
            );
        }
        Ok(readings)
    }

    /// The page as RGBA, read the way `binding` declares.
    ///
    /// Alpha stays [`crate::fis::AlphaScale::GsStored`]: `0x80` is 1.0 and
    /// the overlay pass's `>> 7` needs it unexpanded.
    pub fn rgba(
        &self,
        binding: &PageBinding,
        max_image_bytes: usize,
        max_pixels: usize,
        max_vram_bytes: usize,
    ) -> io::Result<crate::fis::RgbaImage> {
        let image = self.image(max_image_bytes)?;
        let dimensions = image.dimensions()?;
        let palette = self.palette(binding, max_image_bytes)?;
        let indices = image.indices(&self.bytes, max_pixels, max_vram_bytes)?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(indices.len())
            .map_err(io::Error::other)?;
        for byte in indices {
            let index = match binding.nibble {
                Some(nibble) => usize::from(nibble.of(byte)),
                None => usize::from(byte),
            };
            let entry = palette
                .get(index)
                .ok_or_else(|| invalid(format!("page CLUT has no colour {index}")))?;
            pixels.push(*entry);
        }
        Ok(crate::fis::RgbaImage {
            dimensions,
            pixels,
            alpha: crate::fis::AlphaScale::GsStored,
        })
    }
}

/// The system texture, 2-D texture slot [`SYSTEM_TEXTURE_SLOT`], the page the message window's
/// cursor and the script sprites sample, from the built-in copy. The game keeps it in
/// decompressed disc file 2 at [`crate::font::ui_page0_offset`].
pub fn read_system_page(
    build: lycoris_core::GameBuild,
    budget: usize,
) -> io::Result<TexturePageImage> {
    crate::font::ui_page0_offset(build)
        .ok_or_else(|| invalid("no ucSystemTextureDat offset for this build"))?;
    TexturePageImage::new(crate::embedded::SYSTEM_PAGE.to_vec(), 0, budget)
}

#[cfg(test)]
#[path = "../tests/unit/paf/page_palette_tests.rs"]
mod page_palette_tests;

#[cfg(test)]
#[path = "../tests/unit/paf/colour_tests.rs"]
mod colour_tests;
