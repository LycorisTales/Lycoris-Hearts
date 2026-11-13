use crate::commands::DecodedCommand;
use lycoris_formats::paf;
use std::{io, sync::Arc};
mod resources;
use resources::{LoadedTexture, Playback};

pub const GROUP_COUNT: usize = 3;
pub const SLOTS_PER_GROUP: usize = 50;
pub const DEFAULT_PRIORITY: u32 = 100;
/// Each sprite move takes its lane controllers from shared pools of 500
/// linear and 700 Hermite controllers, and an empty pool hands it a null
/// controller. Those pools serve other owners too, so the script moves are
/// bounded here instead.
pub const MAX_MOVES: usize = 512;
/// Each helper's texture file (5, 6, 7) before any command 0x69 sets it.
const DEFAULT_HELPER_PAGES: [u8; GROUP_COUNT] = [5, 6, 7];
/// The global primitive group has 42 texture files. EVD resource operands
/// still select only 0..31.
pub const TEXTURE_SLOTS: usize = 0x2a;

const ATTRIBUTE_HIDDEN: u32 = 0x8000_0000;
const ATTRIBUTE_TEXTURED: u32 = 0x1000_0000;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn unsupported(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RenderSupport {
    AxisAlignedUntextured,
    Textured,
    Rotated,
}

/// Immutable state handed to a publication/rendering owner.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PublishedSprite {
    pub group: u8,
    pub slot: u8,
    pub group_priority: u32,

    pub depth: u32,
    pub sequence: u32,
    pub sprite: Sprite,
    pub render_support: RenderSupport,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub texture: Option<Arc<paf::TexturePageImage>>,
    pub texture_identity: u32,
    /// Sprite (0,0)'s GIF REGS byte +0xC (descriptors 8 and 9) once command
    /// 0x69's helper 5 has stored it; `None` keeps the XYZ2/RGBAQ pair the
    /// sprite's packet is built with.
    pub packet_descriptors: Option<u8>,
}

/// What a sprite's REGLIST GIF packet draws. The packet is nine quadwords: a
/// tag with NLOOP 1, FLG REGLIST and NREG 15, then PRIM, RGBAQ, TEX0_2,
/// TEX0_2 and per vertex UV, XYZ2, RGBAQ for the four corners of a context-2
/// triangle strip (PRIM 0x20C, with ABE 0x40 and TME|FST 0x110 from the
/// attribute). Descriptor 8 takes vertex 1's XYZ (packet +0x50) and 9 vertex
/// 2's RGBAQ (packet +0x58).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PacketDraw {
    /// Triangles v0 v1 v2 and v1 v2 v3: the sprite quad.
    Strip,
    /// Vertex 1's XYZ goes to a register that kicks nothing, so the strip
    /// queues v0, v2, v3 and draws that one triangle.
    WithoutVertex1,
    /// A PRIM write reset the vertex queue; two vertices draw no triangle.
    Nothing,
    /// A PRIM write reset the vertex queue and selected a SPRITE: v2 and v3
    /// are its corners, flat in v3's colour, under this PRIM's ABE and TME.
    Sprite { prim: u16 },
}

impl PublishedSprite {
    #[must_use]
    pub fn visible(&self) -> bool {
        self.sprite.visible()
    }

    /// Walk the REGLIST as the GS does (GIF REGLIST writes each 64-bit word
    /// to the register its descriptor names). `vertex1_x` is the sprite's
    /// integer vertex 1 x before the GS scale, needed only
    /// when descriptor 8 sends that XYZ to PRIM.
    pub fn packet_draw(&self, vertex1_x: i32, widescreen: bool) -> io::Result<PacketDraw> {
        let Some(descriptors) = self.packet_descriptors else {
            return Ok(PacketDraw::Strip);
        };
        let sprite = self.sprite;
        let mut restarted = None;
        let mut vertex1 = false;
        let mut sloped = false;
        match descriptors & 0x0f {
            // XYZ2/XYZ3: a strip's second vertex never kicks a triangle.
            0x5 | 0xd => vertex1 = true,
            // XYZF2/XYZF3 keep Z bits 0..23 and latch bits 24..31 as F. Z is
            // the default Z 0x00FFFFFF minus the sprite's depth.
            0x4 | 0xc => {
                vertex1 = true;
                sloped = 0x00ff_ffff_u32.wrapping_sub(sprite.depth) > 0x00ff_ffff;
            }
            // PRIM takes bits 0..10 of the word, vertex 1's GS X.
            0x0 => restarted = Some(gs_x(&sprite, vertex1_x, widescreen) & 0x7ff),
            0x6..=0x9 => return Err(drawing_environment()),
            // RGBAQ, ST, UV and FOG are vertex latches that later descriptors
            // or primitives write again; 0xB names no register and REGLIST
            // discards A+D (0xE) and NOP (0xF) words.
            _ => {}
        }
        // Descriptor 9 is 0 or 1: PRIM takes bits 0..10 of v2's colour word.
        if descriptors >> 4 == 0 {
            restarted = Some((sprite.corners[2] & 0x7ff) as u16);
        }
        let Some(prim) = restarted else {
            if sloped {
                return Err(unsupported(
                    "script sprite (0,0) descriptor 8 is XYZF, which cuts vertex 1's Z past 24 bits: a sloped depth the overlay renderer has no Z buffer for",
                ));
            }
            return Ok(if vertex1 {
                PacketDraw::Strip
            } else {
                PacketDraw::WithoutVertex1
            });
        };
        match prim & 7 {
            // Triangle, strip and fan: v2 and v3 complete none.
            3..=5 => Ok(PacketDraw::Nothing),
            6 => {
                // The sprite's own A+D packets set ALPHA_2 and TEX1_2;
                // TEX0_2 is in this packet. Context 1,
                // fog, AA1, FIX and STQ addressing read GS state no script
                // sprite owns.
                if prim & 0x200 == 0
                    || prim & 0x4a0 != 0
                    || (prim & 0x10 != 0 && (prim & 0x100 == 0 || sprite.texture_page.is_none()))
                {
                    return Err(unsupported(format!(
                        "script sprite (0,0) packet rewrites PRIM to SPRITE {prim:#05x}, which reads GS context, fog, antialiasing or texture state no script sprite owns"
                    )));
                }
                Ok(PacketDraw::Sprite { prim })
            }
            kind => Err(unsupported(format!(
                "script sprite (0,0) packet rewrites PRIM to GS type {kind}: point and line rasterisation (and the prohibited type 7) have no overlay counterpart"
            ))),
        }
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
        if let Some(descriptors) = self.packet_descriptors {
            word(0x5245_4753);
            word(u32::from(descriptors));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Diagnostic {
    MoveCapacity { limit: usize },
}

impl Diagnostic {
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::MoveCapacity { .. } => "script-sprite.move-capacity",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CommandResult {
    pub executed: bool,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Property {
    SourceUv(usize),
    Colour(usize),
    Position(usize),
    Scale(usize),
    Rotation,
}

/// One sprite move a command 0x6A installed.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct Move {
    order: u64,
    group: usize,
    slot: usize,
    kind: u8,
    property: Property,
    /// 0x1000 Hermite lanes, 0x2000 reverse clock, bits 14..15 the boundary
    /// mode.
    parameter: u16,
    duration: f32,
    /// The clock. A reverse move starts at duration - 1.
    time: f32,
    /// Each lane's controller keys (0, start) and (duration, start + delta);
    /// colour has four corner lanes, the rest one.
    starts: [f32; 4],
    ends: [f32; 4],
    quantization: i32,
    /// The repeat count, -1 for the script's 0xFFFF.
    repeat: i32,
    /// The next Run samples the clamped clock, then deletes the move.
    finished: bool,
}

impl Move {
    /// Advances the clock after the move has sampled it. False when the
    /// animation manager deletes the move, which it does on any nonzero
    /// result.
    fn advance(&mut self, sync: f32) -> bool {
        if self.finished {
            return false;
        }
        let reverse = self.parameter & 0x2000 != 0;
        // The rate is 1.0.
        self.time = if reverse {
            self.time - sync
        } else {
            self.time + sync
        };
        if self.time < self.duration && self.time > 0.0 {
            return true;
        }
        // A counted repeat that runs out drops to boundary mode 0.
        if self.repeat != -1 {
            if self.repeat == 0 {
                self.parameter &= !0xc000;
            } else {
                self.repeat -= 1;
            }
        }
        match self.parameter >> 14 {
            0 => {
                self.finished = true;
                self.time = if reverse { 0.0 } else { self.duration };
                true
            }
            // Wrap and bounce queue a frame change and return -1, so the
            // manager deletes the move at this boundary.
            1 | 2 => false,
            // Mode 3 keeps clocking past the keys, which hold their ends.
            _ => true,
        }
    }
}

/// Persistent script-sprite state. Clone is the checkpoint representation.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct State {
    /// False only for the untouched constructor state. A host uses this to
    /// preserve historical digests for scripts that never enter this family.
    dirty: bool,
    priorities: [u32; GROUP_COUNT],
    /// Each helper's display gate, independent of each sprite's attributes.
    helper_display: [bool; GROUP_COUNT],
    #[serde_as(as = "[[_; SLOTS_PER_GROUP]; GROUP_COUNT]")]
    sprites: [[Sprite; SLOTS_PER_GROUP]; GROUP_COUNT],
    moves: Vec<Move>,
    next_order: u64,
    system_texture_initialized: bool,
    helper_pages: [u8; GROUP_COUNT],
    #[serde_as(as = "[_; TEXTURE_SLOTS]")]
    textures: [Option<LoadedTexture>; TEXTURE_SLOTS],
    #[serde_as(as = "[Option<crate::snapshot::Shared>; 32]")]
    pafs: [Option<Arc<paf::PafArchive>>; 32],
    sequences: Vec<Playback>,
    /// Sprite (0,0)'s GS packet REGS byte +0xC, stored through helper 5
    /// (command 0x69). Setting the attribute later swaps only XYZ2 and XYZ3
    /// there, which for a strip's vertex 1 kick alike.
    packet_descriptors: Option<u8>,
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
            helper_pages: DEFAULT_HELPER_PAGES,
            textures: std::array::from_fn(|_| None),
            pafs: std::array::from_fn(|_| None),
            sequences: Vec::new(),
            packet_descriptors: None,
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

    /// Changes only the existing helper's display gate. The script
    /// initializer owns all three helpers and their 50 slots.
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
                    packet_descriptors: if group == 0 && slot == 0 {
                        self.packet_descriptors
                    } else {
                        None
                    },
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
            word(u32::from(movement.parameter));
            word(movement.duration.to_bits());
            word(movement.time.to_bits());
            for value in movement.starts.into_iter().chain(movement.ends) {
                word(value.to_bits());
            }
            word(movement.quantization as u32);
            word(movement.repeat as u32);
            word(u32::from(movement.finished));
        }
        if let Some(descriptors) = self.packet_descriptors {
            word(0x5245_4753);
            word(u32::from(descriptors));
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
        // Command 0x62: sprite (arg&3, w0>>24) is indexed without a bound,
        // and its words come from the stream whatever the declared count (the
        // tail word is read unconditionally).
        let (group, slot) =
            sprite_index(usize::from(command.argument & 3), (flags >> 24) as usize)?;
        let expected = 2
            + (flags & 0xff).count_ones() as usize
            + 2 * usize::from(flags & (1 << 8) != 0)
            + usize::from(flags & (1 << 9) != 0);
        // Every word this form reads is present before the first store.
        command.word(expected - 1)?;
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
        // Command 0x63: the all-slots form reads no word; the range form
        // reads word 0 from the stream and returns before touching a sprite
        // when its first slot is 50 or more.
        let (first, last) = if command.argument & 0x80 != 0 {
            (0, SLOTS_PER_GROUP)
        } else {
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
            // The group is arg&7; groups 3..7 address sprite 150 on, whose
            // attribute and vtable lie past the object (see sprite_index).
            let group = usize::from(command.argument & 7);
            if group >= GROUP_COUNT {
                return Err(unsupported(format!(
                    "opcode 0x63 group {group} hides sprites past the script's own sprite table"
                )));
            }
            for sprite in &mut self.sprites[group][first..last] {
                sprite.attribute |= ATTRIBUTE_HIDDEN;
            }
            // Deleting a slot's moves matches each move's sprite address.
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
        // Command 0x66: helper[arg&3]'s priority is stream word 0.
        let group = helper(usize::from(command.argument & 3))?;
        self.priorities[group] = command.word(0)?;
        Ok(CommandResult {
            executed: true,
            diagnostics: Vec::new(),
        })
    }

    /// Command 0x69 helper 5 stores the byte `arg>>3` at +0xC of sprite
    /// (0,0)'s GS packet, bits 32..39 of its REGS. The packet stays chained
    /// for good, and a hidden sprite only changes its XYZ3 kicks, so helper
    /// 0's every drawn list sends it: descriptors 6..9 reach the drawing
    /// environment each time.
    fn store_packet_descriptors(&mut self, descriptors: u8) -> io::Result<()> {
        if (0x6..=0x9).contains(&(descriptors & 0x0f)) {
            return Err(drawing_environment());
        }
        self.packet_descriptors = Some(descriptors);
        Ok(())
    }

    /// A 0x6A form that makes no move. Strict World returns before
    /// asset preparation.
    pub fn move_native_noop(&self, command: &DecodedCommand) -> bool {
        // Command 0x6A modes 5..15 install no move.
        command.opcode == 0x6a && command.argument >> 4 > 4
    }

    fn start_move(&mut self, command: &DecodedCommand) -> io::Result<CommandResult> {
        // Command 0x6A reads all four words from the stream before its mode
        // switch, whatever the declared count.
        let first = command.word(0)?;
        let duration = f32::from_bits(command.word(1)?);
        let delta = f32::from_bits(command.word(2)?);
        let last = command.word(3)?;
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
        // Sprite (arg&3, w0&FFFF) is indexed without a bound. Group 3's helper
        // word is sprite (0,0)'s nonzero size/flags word, so that move is
        // installed too, on sprite 150 or later, whose animated fields lie
        // past the object.
        let (group, slot) =
            sprite_index(usize::from(command.argument & 3), (first & 0xffff) as usize)?;
        let parameter = (first >> 16) as u16;
        if !duration.is_finite() || !delta.is_finite() {
            return Err(unsupported(format!(
                "opcode 0x6A duration {:#010x} or delta {:#010x} has exponent 255, which the EE FPU reads as an ordinary value past the host float range",
                duration.to_bits(),
                delta.to_bits()
            )));
        }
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
            parameter,
            duration,
            time: if parameter & 0x2000 != 0 {
                duration - 1.0
            } else {
                0.0
            },
            starts,
            // The end key is the start plus the script delta.
            ends: starts.map(|start| start + delta),
            quantization,
            repeat,
            finished: false,
        });
        Ok(CommandResult {
            executed: true,
            diagnostics: Vec::new(),
        })
    }

    /// A move samples each lane at the current clock and, except for scale,
    /// at time zero as the quantization
    /// origin. Scale and rotation take the raw value.
    fn apply_move(&mut self, movement: &Move) {
        let sprite = &mut self.sprites[movement.group][movement.slot];
        let hermite = movement.parameter & 0x1000 != 0;
        let sample = |lane: usize, time: f32| {
            controller_value(
                hermite,
                movement.starts[lane],
                movement.ends[lane],
                movement.duration,
                time,
            )
        };
        let integer = |lane: usize| {
            quantized_integer(
                sample(lane, movement.time),
                sample(lane, 0.0),
                movement.quantization,
            )
        };
        match movement.property {
            Property::Colour(channel) => {
                for (lane, corner) in sprite.corners.iter_mut().enumerate() {
                    let value = integer(lane).clamp(0, 255);
                    let shift = channel * 8;
                    let mask = !(0xff_u32 << shift);
                    *corner = (*corner & mask) | ((value as u32) << shift);
                }
            }
            Property::SourceUv(axis) => sprite.source_uv[axis] = integer(0) as u16,
            Property::Position(axis) => sprite.position[axis] = integer(0) as i16,
            Property::Scale(axis) => sprite.scale[axis] = sample(0, movement.time),
            Property::Rotation => sprite.rotation = sample(0, movement.time),
        }
    }
}

/// Sprites lie in the script object at 0xFA0 bytes per group and 0x50 per
/// slot with no bound, so an oversized slot is a later group's sprite. The
/// 150 sprites end 12 bytes before the object does, so sprite 150's
/// attribute and the vtable every handler calls through already lie in the
/// heap past the object, and every later index is undefined.
fn sprite_index(group: usize, slot: usize) -> io::Result<(usize, usize)> {
    let flat = group
        .checked_mul(SLOTS_PER_GROUP)
        .and_then(|base| base.checked_add(slot))
        .filter(|&flat| flat < GROUP_COUNT * SLOTS_PER_GROUP)
        .ok_or_else(|| {
            unsupported(format!(
                "script sprite group {group} slot {slot} is sprite 150 or later, past the script's own sprite table"
            ))
        })?;
    Ok((flat / SLOTS_PER_GROUP, flat % SLOTS_PER_GROUP))
}

/// The three helper pointers are followed by sprite (0,0)'s words. Index 4
/// reads its helper link, which points at helper 0. The others hand a
/// non-helper word to the priority store or to command 0x69's byte store:
/// - 3 is the sprite's 0x50 size word, so a store lands in EE kernel memory
///   at 0x5C/0x60;
/// - 5 is the sprite's GS packet. Only command 0x69's arg&7 reaches it
///   (command 0x66 masks arg&3), and its byte is the packet's REGS
///   descriptors 8 and 9 ([`State::store_packet_descriptors`]);
/// - 6 and 7 are the attribute and depth, script data used as an address
///   outside any object.
fn helper(index: usize) -> io::Result<usize> {
    match index {
        0..=2 => Ok(index),
        4 => Ok(0),
        3 => Err(unsupported(
            "script sprite helper index 3 is sprite (0,0)'s 0x50 size word, so its store lands in EE kernel memory",
        )),
        5 => Err(invalid(
            "script sprite helper index 5 is sprite (0,0)'s GS packet, which only Command_69 stores to",
        )),
        _ => Err(unsupported(format!(
            "script sprite helper index {index} is sprite (0,0)'s attribute or depth word, used as an address outside any object"
        ))),
    }
}

/// Descriptors 6..9 send vertex 1's XYZ word into TEX0_1, TEX0_2, CLAMP_1
/// or CLAMP_2: drawing-environment registers that this and later draws by
/// other owners read, and for which no GS register file is kept.
fn drawing_environment() -> io::Error {
    unsupported(
        "script sprite (0,0) packet descriptor 8 writes vertex 1's XYZ into a GS TEX0/CLAMP drawing-environment register",
    )
}

/// A sprite's GS X: the integer x times the primitive group's scale,
/// 16 * 576/640, and with attribute bit 27 the widescreen squeeze, rounded
/// half away from zero by cvt.w.s, plus the offset 0x8000, in 16 bits.
fn gs_x(sprite: &Sprite, x: i32, widescreen: bool) -> u16 {
    use crate::camera_runtime::r5900;
    let mut scaled = r5900::mul(r5900::cvt_s_w(x), f32::from_bits(0x4166_6666));
    if widescreen && sprite.attribute & 0x0800_0000 != 0 {
        scaled = r5900::mul(scaled, crate::camera_runtime::OVERLAY_WIDE_SCALE);
    }
    let rounded = if x >= 0 {
        r5900::add(scaled, 0.5)
    } else {
        r5900::sub(scaled, 0.5)
    };
    (rounded as i32).wrapping_add(0x8000) as u16
}

/// A linear or Hermite controller's value for the two keys a sprite move
/// adds, with out-of-range modes 0.
fn controller_value(hermite: bool, start: f32, end: f32, duration: f32, time: f32) -> f32 {
    // Frame normalisation removes whole key spans before or after the keys;
    // the span is the last minus the first key time.
    let mut spans = ee_div(time, duration);
    if time < 0.0 {
        spans -= 1.0;
    }
    let spans = spans as i32;
    if spans < 0 {
        return start;
    }
    if spans > 0 {
        return end;
    }
    // The current region is keys 0 and 1.
    let u = if duration == 0.0 {
        0.0
    } else {
        time / duration
    };
    if hermite {
        // Hermite coefficients and direct evaluation; the keys have zero
        // tangents, since the move passes none.
        let h00 = (u - 1.0) * (u - 1.0) * (1.0 + 2.0 * u);
        let h01 = u * u * (3.0 - 2.0 * u);
        h00 * start + h01 * end
    } else {
        // Linear interpolation.
        start + u * (end - start)
    }
}

/// The EE FPU has no infinities: a zero or denormal divisor gives the
/// largest finite value with the operands' combined sign.
fn ee_div(numerator: f32, denominator: f32) -> f32 {
    if denominator.to_bits() & 0x7f80_0000 == 0 {
        f32::from_bits(((numerator.to_bits() ^ denominator.to_bits()) & 0x8000_0000) | 0x7f7f_ffff)
    } else {
        numerator / denominator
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

/// cvt.w.s truncates and saturates, the integer steps
/// wrap, and a zero quantum leaves `div`'s HI equal to the dividend, so
/// integer lanes then hold their time-zero origin.
fn quantized_integer(value: f32, origin: f32, quantum: i32) -> i32 {
    let origin = origin as i32;
    let delta = ((value + 0.5) as i32).wrapping_sub(origin);
    let remainder = if quantum == 0 {
        delta
    } else {
        delta.wrapping_rem(quantum)
    };
    delta.wrapping_sub(remainder).wrapping_add(origin)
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
