use crate::commands::DecodedCommand;
use lycoris_formats::paf;
use std::{io, sync::Arc};
mod resources;
use resources::{LoadedTexture, Playback};

pub const GROUP_COUNT: usize = 3;
pub const SLOTS_PER_GROUP: usize = 50;
pub const DEFAULT_PRIORITY: u32 = 100;
pub const MAX_MOVES: usize = 512;
/// CRadiApp::Startup (USA2B63EC..2B63F4) constructs the global primitive
/// group with 42 texture files. EVD resource operands still select only 0..31.
pub const TEXTURE_SLOTS: usize = 0x2a;

const ATTRIBUTE_HIDDEN: u32 = 0x8000_0000;
const ATTRIBUTE_TEXTURED: u32 = 0x1000_0000;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TexturePage {
    pub raw: u32,
    pub page: u8,
    pub pixel_storage_mode: i16,
    pub binding: paf::TexturePage,
}

impl TexturePage {
    fn from_word(raw: u32) -> Self {
        let selector = ((raw >> 8) & 0x0f) as i16;
        Self {
            binding: paf::TexturePage {
                page: None,
                psm: match selector {
                    0 => None,
                    1 => Some(0x1b),
                    2 => Some(0x24),
                    3 => Some(0x2c),
                    v => Some(v as u8),
                },
                tcc: 1,
                tfx: 0,
                selector: raw & 0xff,
            },
            raw,
            page: raw as u8,
            pixel_storage_mode: match selector {
                0 => -1,
                1 => 0x1b,
                2 => 0x24,
                3 => 0x2c,
                other => other,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sprite {
    pub attribute: u32,
    pub depth: u32,
    pub position: [i16; 2],
    pub source_uv: [u16; 2],
    pub origin: [u16; 2],
    pub size: [u16; 2],
    pub scale: [f32; 2],
    pub corners: [u32; 4],
    pub rotation: f32,

    pub alpha: [u8; 2],
    pub texture_param: u8,
    pub texture_page: Option<TexturePage>,
    pub texture_slot: u8,
}

impl Default for Sprite {
    fn default() -> Self {
        Self {
            attribute: ATTRIBUTE_HIDDEN,
            depth: 0,
            position: [0; 2],
            source_uv: [0; 2],
            origin: [0; 2],
            size: [0; 2],
            scale: [1.0; 2],
            corners: [0x8080_8080; 4],
            rotation: 0.0,
            alpha: [0x44, 0x80],
            texture_param: 0,
            texture_page: None,
            texture_slot: 0,
        }
    }
}

impl Sprite {
    #[must_use]
    pub fn visible(self) -> bool {
        self.attribute & ATTRIBUTE_HIDDEN == 0 && self.size[0] != 0 && self.size[1] != 0
    }

    #[must_use]
    pub fn textured(self) -> bool {
        self.attribute & ATTRIBUTE_TEXTURED != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderSupport {
    AxisAlignedUntextured,
    Textured,
    Rotated,
}

/// Immutable state handed to a publication/rendering owner.
#[derive(Debug, Clone, PartialEq)]
pub struct PublishedSprite {
    pub group: u8,
    pub slot: u8,
    pub group_priority: u32,

    pub depth: u32,
    pub sequence: u32,
    pub sprite: Sprite,
    pub render_support: RenderSupport,
    pub texture: Option<Arc<paf::TexturePageImage>>,
    pub texture_identity: u32,
}

impl PublishedSprite {
    #[must_use]
    pub fn visible(&self) -> bool {
        self.sprite.visible()
    }

    /// Fold the complete published row without choosing a hasher. The world
    /// separately folds [`State`] when it is non-pristine so hidden configured
    /// slots and in-flight moves remain checkpoint/digest state too.
    pub fn fold_digest(&self, mut word: impl FnMut(u32)) {
        word(u32::from(self.group));
        word(u32::from(self.slot));
        word(self.group_priority);
        word(self.depth);
        word(self.sequence);
        fold_sprite(self.sprite, &mut word);
        word(self.texture_identity);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Diagnostic {
    MoveUnsupported {
        group: u8,
        slot: u8,
        kind: u8,
        reason: &'static str,
    },
    MoveCapacity {
        limit: usize,
    },
}

impl Diagnostic {
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::MoveUnsupported { .. } => "script-sprite.move-unsupported",
            Self::MoveCapacity { .. } => "script-sprite.move-capacity",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandResult {
    pub executed: bool,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Property {
    SourceUv(usize),
    Colour(usize),
    Position(usize),
    Scale(usize),
    Rotation,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Move {
    order: u64,
    group: usize,
    slot: usize,
    kind: u8,
    property: Property,
    duration: f32,
    elapsed: f32,
    starts: [f32; 4],
    delta: f32,
    quantization: i32,
}

/// Persistent script-sprite state. Clone is the checkpoint representation.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    /// False only for the untouched constructor state. A host uses this to
    /// preserve historical digests for scripts that never enter this family.
    dirty: bool,
    priorities: [u32; GROUP_COUNT],
    /// PrimitiveHelper+0F bit7, independent of each sprite's attributes.
    helper_display: [bool; GROUP_COUNT],
    sprites: [[Sprite; SLOTS_PER_GROUP]; GROUP_COUNT],
    moves: Vec<Move>,
    next_order: u64,
    system_texture_initialized: bool,
    helper_pages: [u8; GROUP_COUNT],
    textures: [Option<LoadedTexture>; TEXTURE_SLOTS],
    pafs: [Option<Arc<paf::PafArchive>>; 32],
    sequences: Vec<Playback>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            dirty: false,
            priorities: [DEFAULT_PRIORITY; GROUP_COUNT],
            helper_display: [true; GROUP_COUNT],
            sprites: [[Sprite::default(); SLOTS_PER_GROUP]; GROUP_COUNT],
            moves: Vec::new(),
            next_order: 0,
            system_texture_initialized: false,
            helper_pages: [0; GROUP_COUNT],
            textures: std::array::from_fn(|_| None),
            pafs: std::array::from_fn(|_| None),
            sequences: Vec::new(),
        }
    }
}

impl State {
    #[must_use]
    pub fn handles(opcode: u8) -> bool {
        matches!(opcode, 0x60..=0x66 | 0x69 | 0x6a)
    }

    pub fn command(&mut self, command: &DecodedCommand) -> io::Result<CommandResult> {
        let result = match command.opcode {
            0x62 => self.configure(command),
            0x63 => self.hide(command),
            0x66 => self.priority(command),
            0x6a => self.start_move(command),
            opcode => Err(invalid(format!(
                "script sprite state does not handle opcode {opcode:#04x}"
            ))),
        };
        if result.as_ref().is_ok_and(|result| result.executed) {
            self.dirty = true;
        }
        result
    }

    pub fn run(&mut self, sync: f32) -> io::Result<()> {
        if !sync.is_finite() || sync < 0.0 {
            return Err(invalid(format!(
                "script sprite sync must be finite and non-negative, got {sync}"
            )));
        }
        self.run_animations(sync)
    }

    /// True only before any handled command has executed. Hidden configured
    /// sprites are still non-pristine: a later command can expose them.
    #[must_use]
    pub fn is_pristine(&self) -> bool {
        !self.dirty
    }

    #[must_use]
    pub fn sprite(&self, group: usize, slot: usize) -> Option<&Sprite> {
        self.sprites
            .get(group)
            .and_then(|sprites| sprites.get(slot))
    }

    #[must_use]
    pub fn group_priority(&self, group: usize) -> Option<u32> {
        self.priorities.get(group).copied()
    }

    /// USA2C72D0 changes only the existing helper's display gate. The native
    /// script initializer2C6C60 owns all three helpers and their 50 slots.
    pub fn set_helper_display(&mut self, group: usize, shown: bool) {
        if let Some(display) = self.helper_display.get_mut(group)
            && *display != shown
        {
            *display = shown;
            self.dirty = true;
        }
    }

    #[must_use]
    pub fn helper_display(&self, group: usize) -> Option<bool> {
        self.helper_display.get(group).copied()
    }

    #[must_use]
    pub fn active_moves(&self) -> usize {
        self.moves.len()
    }

    #[must_use]
    pub fn is_moving(&self, group: u8, slot: u8, animation: u8) -> bool {
        self.moves.iter().any(|movement| {
            let slot_matches = if slot == 0xff {
                let target_offset = movement.slot * 0x50;
                target_offset % 0x30 == 0 && target_offset / 0x30 < SLOTS_PER_GROUP
            } else {
                usize::from(slot) == movement.slot
            };
            (group == 0xff || usize::from(group) == movement.group)
                && slot_matches
                && (animation == 0xff || animation == movement.kind)
        })
    }

    /// All visible, non-empty sprites in helper/slot creation order.
    #[must_use]
    pub fn published(&self) -> Vec<PublishedSprite> {
        let mut out = Vec::new();
        for group in 0..GROUP_COUNT {
            if !self.helper_display[group] {
                continue;
            }
            for slot in 0..SLOTS_PER_GROUP {
                let sprite = self.sprites[group][slot];
                if !sprite.visible() {
                    continue;
                }
                let render_support = if sprite.textured() {
                    RenderSupport::Textured
                } else if sprite.rotation != 0.0 {
                    RenderSupport::Rotated
                } else {
                    RenderSupport::AxisAlignedUntextured
                };
                out.push(PublishedSprite {
                    group: group as u8,
                    slot: slot as u8,
                    group_priority: self.priorities[group],
                    depth: sprite.depth,
                    sequence: (group * SLOTS_PER_GROUP + slot) as u32,
                    sprite,
                    render_support,
                    texture: self
                        .textures
                        .get(usize::from(sprite.texture_slot))
                        .and_then(|v| v.as_ref())
                        .map(|v| v.image.clone()),
                    texture_identity: self
                        .textures
                        .get(usize::from(sprite.texture_slot))
                        .and_then(|v| v.as_ref())
                        .map_or(0, |v| v.identity),
                });
            }
        }

        out.sort_by(|a, b| a.group.cmp(&b.group).then(b.depth.cmp(&a.depth)));
        for (index, sprite) in out.iter_mut().enumerate() {
            sprite.sequence = index as u32;
        }
        out
    }

    /// Fold complete state into a stable digest without choosing a hasher.
    pub fn fold_digest(&self, mut word: impl FnMut(u32)) {
        self.fold_resources(&mut word);
        word(u32::from(self.dirty));
        for priority in self.priorities {
            word(priority);
        }
        for display in self.helper_display {
            word(u32::from(display));
        }
        for sprites in &self.sprites {
            for sprite in sprites {
                fold_sprite(*sprite, &mut word);
            }
        }
        word(self.next_order as u32);
        word((self.next_order >> 32) as u32);
        word(u32::from(self.system_texture_initialized));
        word(self.moves.len() as u32);
        for movement in &self.moves {
            word(movement.order as u32);
            word((movement.order >> 32) as u32);
            word(movement.group as u32);
            word(movement.slot as u32);
            word(u32::from(movement.kind));
            word(property_word(movement.property));
            word(movement.duration.to_bits());
            word(movement.elapsed.to_bits());
            for value in movement.starts {
                word(value.to_bits());
            }
            word(movement.delta.to_bits());
            word(movement.quantization as u32);
        }
    }

    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.moves.capacity() * std::mem::size_of::<Move>()
            + self.resource_bytes()
    }

    fn configure(&mut self, command: &DecodedCommand) -> io::Result<CommandResult> {
        let flags = command.word(0)?;
        let group = group(command.argument, 0x03)?;
        let slot = (flags >> 24) as usize;
        if slot >= SLOTS_PER_GROUP {
            return Err(invalid(format!(
                "opcode 0x62 sprite slot {slot} is outside 0..{SLOTS_PER_GROUP}"
            )));
        }
        let expected = 2
            + (flags & 0xff).count_ones() as usize
            + 2 * usize::from(flags & (1 << 8) != 0)
            + usize::from(flags & (1 << 9) != 0);
        if command.operands.len() < expected {
            return Err(invalid(format!(
                "opcode 0x62 flags {flags:#010x} consume {expected} words including the unconditional tail, got {}",
                command.operands.len()
            )));
        }
        let sprite = &mut self.sprites[group][slot];
        let mut next = 1usize;
        if flags & (1 << 0) != 0 {
            sprite.attribute = take(command, &mut next)?;
        }
        if flags & (1 << 1) != 0 {
            sprite.depth = take(command, &mut next)?;
        }
        if flags & (1 << 2) != 0 {
            sprite.position = signed_pair(take(command, &mut next)?);
        }
        if flags & (1 << 3) != 0 {
            sprite.texture_page = Some(TexturePage::from_word(take(command, &mut next)?));
            sprite.texture_slot = self.helper_pages[group];
        }
        if flags & (1 << 4) != 0 {
            sprite.source_uv = unsigned_pair(take(command, &mut next)?);
        }
        if flags & (1 << 5) != 0 {
            sprite.origin = unsigned_pair(take(command, &mut next)?);
        }
        if flags & (1 << 6) != 0 {
            sprite.size = unsigned_pair(take(command, &mut next)?);
        }
        if flags & (1 << 7) != 0 {
            sprite.corners = [take(command, &mut next)?; 4];
        }
        if flags & (1 << 8) != 0 {
            sprite.scale = [
                f32::from_bits(take(command, &mut next)?),
                f32::from_bits(take(command, &mut next)?),
            ];
        }
        if flags & (1 << 9) != 0 {
            sprite.rotation = f32::from_bits(take(command, &mut next)?);
        }

        let tail = take(command, &mut next)?;
        if flags & (1 << 10) != 0 {
            sprite.alpha = match tail as u8 {
                0 => [0x44, 0x80],
                1 => [0x48, 0x80],
                2 => [0x42, 0x80],
                _ => sprite.alpha,
            };
        }
        if flags & (1 << 11) != 0 {
            sprite.texture_param = ((tail >> 16) & 0xff) as u8;
        }
        Ok(CommandResult {
            executed: true,
            diagnostics: Vec::new(),
        })
    }

    fn hide(&mut self, command: &DecodedCommand) -> io::Result<CommandResult> {
        let group = group(command.argument, 0x07)?;
        let (first, last) = if command.argument & 0x80 != 0 {
            if !command.operands.is_empty() {
                return Err(invalid("opcode 0x63 all-slots form has operands"));
            }
            (0, SLOTS_PER_GROUP)
        } else {
            if command.operands.len() != 1 {
                return Err(invalid("opcode 0x63 range form requires one operand"));
            }
            let pair = command.word(0)?;
            let first = (pair & 0xffff) as usize;
            let count = (pair >> 16) as usize;
            let last = if first >= SLOTS_PER_GROUP {
                first
            } else if count == 0 {
                SLOTS_PER_GROUP
            } else {
                first.saturating_add(count).min(SLOTS_PER_GROUP)
            };
            (first, last)
        };
        if first < SLOTS_PER_GROUP {
            for sprite in &mut self.sprites[group][first..last] {
                sprite.attribute |= ATTRIBUTE_HIDDEN;
            }
            if command.argument & 0x40 != 0 {
                self.moves.retain(|movement| {
                    movement.group != group || movement.slot < first || movement.slot >= last
                });
            }
        }
        Ok(CommandResult {
            executed: true,
            diagnostics: Vec::new(),
        })
    }

    fn priority(&mut self, command: &DecodedCommand) -> io::Result<CommandResult> {
        if command.operands.len() != 1 {
            return Err(invalid("opcode 0x66 requires one priority word"));
        }
        let group = group(command.argument, 0x03)?;
        self.priorities[group] = command.word(0)?;
        Ok(CommandResult {
            executed: true,
            diagnostics: Vec::new(),
        })
    }

    /// Native helper/slot misses, unused modes and zero quantization have no
    /// proved useful move. Strict World returns before asset preparation.
    pub fn move_native_noop(&self, command: &DecodedCommand) -> bool {
        if command.opcode != 0x6a || command.operands.len() != 4 {
            return false;
        }
        usize::from(command.argument & 3) >= GROUP_COUNT
            || command.argument >> 4 > 4
            || (command.operands[0] & 0xffff) as usize >= SLOTS_PER_GROUP
            || command.operands[3] & 0xffff == 0
    }

    /// Confirm that a 0x6A form reaches a live primitive move before strict
    /// execution claims its unsupported controller. All 150 sprite slots are
    /// allocated by the native manager; an out-of-range slot is a no-call.
    pub fn move_gap(&self, command: &DecodedCommand) -> Option<(&'static str, &'static str)> {
        if command.opcode != 0x6a || command.operands.len() != 4 {
            return None;
        }
        let group = usize::from(command.argument & 3);
        let slot = (command.operands[0] & 0xffff) as usize;
        if group >= GROUP_COUNT || slot >= SLOTS_PER_GROUP || command.argument >> 4 > 4 {
            return None;
        }
        let last = command.operands[3];
        if last & 0xffff == 0 || self.moves.len() >= MAX_MOVES {
            return None;
        }
        let duration = f32::from_bits(command.operands[1]);
        let delta = f32::from_bits(command.operands[2]);
        if !duration.is_finite() || duration < 0.0 || !delta.is_finite() {
            return None;
        }
        crate::accuracy_guards::command_gap(command)
    }

    fn start_move(&mut self, command: &DecodedCommand) -> io::Result<CommandResult> {
        if command.operands.len() != 4 {
            return Err(invalid("opcode 0x6A requires four operand words"));
        }
        let group = group(command.argument, 0x03)?;
        let first = command.word(0)?;
        let slot = (first & 0xffff) as usize;
        if slot >= SLOTS_PER_GROUP {
            return Ok(CommandResult {
                executed: true,
                diagnostics: Vec::new(),
            });
        }
        let mode = command.argument >> 4;
        let kind = match mode {
            0..=4 => mode + 6,
            _ => {
                return Ok(CommandResult {
                    executed: true,
                    diagnostics: Vec::new(),
                });
            }
        };
        let parameter = (first >> 16) as u16;
        let duration = f32::from_bits(command.word(1)?);
        let delta = f32::from_bits(command.word(2)?);
        let last = command.word(3)?;
        let quantization = i32::from((last & 0xffff) as u16);
        let repeat = if last >> 16 == 0xffff {
            -1
        } else {
            i32::from((last >> 16) as u16)
        };
        let property = match kind {
            6 => Property::SourceUv(usize::from(parameter & 1)),
            7 => Property::Colour(usize::from(parameter & 3)),
            8 => Property::Position(usize::from(parameter & 1)),
            9 => Property::Scale(usize::from(parameter & 1)),
            10 => Property::Rotation,
            _ => return Err(invalid("opcode 0x6A kind dispatch escaped 6..10")),
        };
        let unsupported = if parameter & 0x1000 != 0 {
            Some(
                "parameter bit 0x1000 selects the Hermite controller, whose tangent law is not transcribed",
            )
        } else if parameter & 0x2000 != 0 {
            Some(
                "parameter bit 0x2000 selects reverse clocking, whose completion transition is not transcribed",
            )
        } else if parameter & 0xc000 != 0x4000 {
            Some("only the recovered one-shot completion mode 0x4000 is implemented")
        } else if repeat != 0 {
            Some("only the recovered one-shot repeat count zero is implemented")
        } else if quantization == 0 {
            Some("MovePrimitiveSPRTG divides integer lanes by call_arg3; zero is refused")
        } else if !duration.is_finite() || duration < 0.0 || !delta.is_finite() {
            Some("duration must be finite and non-negative and delta must be finite")
        } else {
            None
        };
        if let Some(reason) = unsupported {
            return Ok(CommandResult {
                executed: true,
                diagnostics: vec![Diagnostic::MoveUnsupported {
                    group: group as u8,
                    slot: slot as u8,
                    kind,
                    reason,
                }],
            });
        }
        if self.moves.len() >= MAX_MOVES {
            return Ok(CommandResult {
                executed: true,
                diagnostics: vec![Diagnostic::MoveCapacity { limit: MAX_MOVES }],
            });
        }
        self.moves.try_reserve(1).map_err(io::Error::other)?;
        let starts = move_starts(self.sprites[group][slot], property);
        let order = self.next_order;
        self.next_order = self.next_order.wrapping_add(1);
        self.moves.push(Move {
            order,
            group,
            slot,
            kind,
            property,
            duration,
            elapsed: 0.0,
            starts,
            delta,
            quantization,
        });
        Ok(CommandResult {
            executed: true,
            diagnostics: Vec::new(),
        })
    }

    fn apply_move(&mut self, movement: &Move) {
        let sprite = &mut self.sprites[movement.group][movement.slot];

        let phase = if movement.duration == 0.0 {
            1.0
        } else {
            (movement.elapsed / movement.duration).clamp(0.0, 1.0)
        };
        match movement.property {
            Property::Colour(channel) => {
                for (corner, start) in sprite.corners.iter_mut().zip(movement.starts) {
                    let raw = start + movement.delta * phase;
                    let value = quantized_integer(raw, start, movement.quantization).clamp(0, 255);
                    let shift = channel * 8;
                    let mask = !(0xff_u32 << shift);
                    *corner = (*corner & mask) | ((value as u32) << shift);
                }
            }
            Property::SourceUv(axis) => {
                let value = quantized_integer(
                    movement.starts[0] + movement.delta * phase,
                    movement.starts[0],
                    movement.quantization,
                );
                sprite.source_uv[axis] = value as u16;
            }
            Property::Position(axis) => {
                let value = quantized_integer(
                    movement.starts[0] + movement.delta * phase,
                    movement.starts[0],
                    movement.quantization,
                );
                sprite.position[axis] = value as i16;
            }
            Property::Scale(axis) => {
                sprite.scale[axis] = movement.starts[0] + movement.delta * phase;
            }
            Property::Rotation => {
                sprite.rotation = movement.starts[0] + movement.delta * phase;
            }
        }
    }
}

fn group(argument: u8, mask: u8) -> io::Result<usize> {
    let group = usize::from(argument & mask);
    if group >= GROUP_COUNT {
        Err(invalid(format!(
            "script sprite group {group} is outside 0..{GROUP_COUNT}"
        )))
    } else {
        Ok(group)
    }
}

fn take(command: &DecodedCommand, next: &mut usize) -> io::Result<u32> {
    let value = command.word(*next)?;
    *next += 1;
    Ok(value)
}

fn signed_pair(word: u32) -> [i16; 2] {
    [word as u16 as i16, (word >> 16) as u16 as i16]
}

fn unsigned_pair(word: u32) -> [u16; 2] {
    [word as u16, (word >> 16) as u16]
}

fn move_starts(sprite: Sprite, property: Property) -> [f32; 4] {
    match property {
        Property::Colour(channel) => sprite
            .corners
            .map(|corner| ((corner >> (channel * 8)) & 0xff) as f32),
        Property::SourceUv(axis) => [f32::from(sprite.source_uv[axis]), 0.0, 0.0, 0.0],
        Property::Position(axis) => [f32::from(sprite.position[axis]), 0.0, 0.0, 0.0],
        Property::Scale(axis) => [sprite.scale[axis], 0.0, 0.0, 0.0],
        Property::Rotation => [sprite.rotation, 0.0, 0.0, 0.0],
    }
}

fn quantized_integer(value: f32, start: f32, quantum: i32) -> i32 {
    let rounded = (value + 0.5) as i32;
    let origin = start as i32;
    let delta = rounded.saturating_sub(origin);
    origin.saturating_add(delta / quantum * quantum)
}

fn property_word(property: Property) -> u32 {
    match property {
        Property::SourceUv(axis) => 0x0600 | axis as u32,
        Property::Colour(channel) => 0x0700 | channel as u32,
        Property::Position(axis) => 0x0800 | axis as u32,
        Property::Scale(axis) => 0x0900 | axis as u32,
        Property::Rotation => 0x0a00,
    }
}

fn fold_sprite(sprite: Sprite, word: &mut impl FnMut(u32)) {
    word(u32::from(sprite.texture_slot));
    word(sprite.attribute);
    word(sprite.depth);
    word(u32::from(sprite.position[0] as u16) | (u32::from(sprite.position[1] as u16) << 16));
    word(u32::from(sprite.source_uv[0]) | (u32::from(sprite.source_uv[1]) << 16));
    word(u32::from(sprite.origin[0]) | (u32::from(sprite.origin[1]) << 16));
    word(u32::from(sprite.size[0]) | (u32::from(sprite.size[1]) << 16));
    word(sprite.scale[0].to_bits());
    word(sprite.scale[1].to_bits());
    for corner in sprite.corners {
        word(corner);
    }
    word(sprite.rotation.to_bits());
    word(u32::from(sprite.alpha[0]) | (u32::from(sprite.alpha[1]) << 8));
    word(u32::from(sprite.texture_param));
    match sprite.texture_page {
        Some(page) => {
            word(1);
            word(page.raw);
            word(page.pixel_storage_mode as u32);
            word(page.binding.selector);
            word(u32::from(page.binding.tcc));
            word(u32::from(page.binding.tfx));
        }
        None => word(0),
    }
}

#[cfg(test)]
#[path = "../tests/unit/script_sprites/tests.rs"]
mod tests;
