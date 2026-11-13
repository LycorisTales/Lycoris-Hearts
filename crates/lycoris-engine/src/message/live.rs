use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// EE main memory, and the mask that turns any of its aliases into an offset.
pub const EE_RAM_BYTES: usize = 32 * 1024 * 1024;
const EE_MASK: u32 = 0x01FF_FFFF;

/// Address of the talk manager pointer.
pub const GP_TALK: u32 = 0x003B_2CF0;

pub const GP_MESSAGE: u32 = 0x003B_2CD0;
/// Address of the bust-up manager pointer.
pub const GP_TALK_BUSTUP: u32 = 0x003B_2D08;
/// Address of the character manager pointer.
pub const GP_CHARA_MANAGER: u32 = 0x003B_2CF8;

pub const TALK_VTABLE: u32 = 0x0016_13A0;

pub const NAME_WINDOW_VTABLE: u32 = 0x0016_14E0;

pub const MESSAGE_SLOTS: usize = 32;

pub const ROSTER_STRIDE: u32 = 880;

pub const ROSTER_RECORDS: u32 = 0x131;
/// The name's glyph array inside a roster record: `+12` then `+0x2C`.
pub const ROSTER_NAME_OFFSET: u32 = 12 + 0x2C;

pub const ROSTER_NAME_MAX: usize = 16;

pub const BUSTUP_FOV_RADIANS: f32 = f32::from_bits(0x3F06_0A92);

pub const BUSTUP_ASPECT_GAIN: f32 = f32::from_bits(0x3F89_2492);

pub const BUSTUP_ASPECT_BASE: f32 = f32::from_bits(0x3FAA_AAAB);

pub const BUSTUP_WIDESCREEN_GAIN: f32 = f32::from_bits(0x3FAA_AAAA);

pub const BUSTUP_CAMERA_3CC: u32 = 0x00F0_1000;
/// The second of that pair.
pub const BUSTUP_CAMERA_3D0: u32 = 0x00FB_FFFF;

// ---------------------------------------------------------------------------
// A bounded view of EE RAM
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct EeMemory<'a>(&'a [u8]);

impl<'a> EeMemory<'a> {
    /// Wrap a whole `eeMemory.bin`.
    pub fn new(bytes: &'a [u8]) -> io::Result<Self> {
        if bytes.len() != EE_RAM_BYTES {
            return Err(invalid(format!(
                "EE memory is {} bytes; EE RAM is exactly {EE_RAM_BYTES}",
                bytes.len()
            )));
        }
        Ok(Self(bytes))
    }

    /// A bounded slice at `address`.
    pub fn bytes(&self, address: u32, length: usize) -> io::Result<&'a [u8]> {
        let base = (address & EE_MASK) as usize;
        base.checked_add(length)
            .and_then(|end| self.0.get(base..end))
            .ok_or_else(|| invalid(format!("{address:#010X}+{length} is past EE RAM")))
    }
    pub fn u8_at(&self, address: u32) -> io::Result<u8> {
        self.bytes(address, 1)?
            .first()
            .copied()
            .ok_or_else(|| invalid("short EE read"))
    }
    pub fn i8_at(&self, address: u32) -> io::Result<i8> {
        Ok(self.u8_at(address)? as i8)
    }
    pub fn u16_at(&self, address: u32) -> io::Result<u16> {
        let bytes = self.bytes(address, 2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }
    pub fn i16_at(&self, address: u32) -> io::Result<i16> {
        Ok(self.u16_at(address)? as i16)
    }
    pub fn u32_at(&self, address: u32) -> io::Result<u32> {
        let bytes = self.bytes(address, 4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    pub fn i32_at(&self, address: u32) -> io::Result<i32> {
        Ok(self.u32_at(address)? as i32)
    }
    pub fn f32_at(&self, address: u32) -> io::Result<f32> {
        Ok(f32::from_bits(self.u32_at(address)?))
    }
    /// A pointer that can address a whole `length`-byte object, or `None`.
    pub fn pointer(&self, value: u32, length: usize) -> Option<u32> {
        (value != 0 && self.bytes(value, length).is_ok()).then_some(value)
    }

    pub fn find_word(&self, needle: u32, limit: usize) -> Vec<u32> {
        let wanted = needle.to_le_bytes();
        let mut out = Vec::new();
        let (words, _) = self.0.as_chunks::<4>();
        for (index, word) in words.iter().enumerate() {
            if out.len() >= limit {
                break;
            }
            if *word == wanted {
                out.push((index as u32) * 4);
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// One live 2-D sprite
// ---------------------------------------------------------------------------

/// One `PR_SPRT` as the GS would read it: two `XYZ` and two `UV` in 12.4, plus
/// the `RGBAQ` the vertices carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LiveSprite {
    pub address: u32,
    /// `+0x38` / `+0x3A`, GS 12.4 including `XYOFFSET`.
    pub xy0: [u16; 2],
    /// `+0x48` / `+0x4A`.
    pub xy1: [u16; 2],
    /// `+0x30` / `+0x32`, texel 12.4.
    pub uv0: [u16; 2],

    pub uv1: [u16; 2],
    /// `+0x18`.
    pub rgbaq: u32,
}

impl LiveSprite {
    /// Read one sprite. The pointer is validated for the whole 0x50-byte span
    /// the four register slots occupy.
    pub fn read(memory: &EeMemory<'_>, address: u32) -> io::Result<Self> {
        memory.bytes(address, 0x50)?;
        Ok(Self {
            address,
            xy0: [
                memory.u16_at(address + 0x38)?,
                memory.u16_at(address + 0x3A)?,
            ],
            xy1: [
                memory.u16_at(address + 0x48)?,
                memory.u16_at(address + 0x4A)?,
            ],
            uv0: [
                memory.u16_at(address + 0x30)?,
                memory.u16_at(address + 0x32)?,
            ],
            uv1: [
                memory.u16_at(address + 0x40)?,
                memory.u16_at(address + 0x42)?,
            ],
            rgbaq: memory.u32_at(address + 0x18)?,
        })
    }

    /// The sprite's rectangle in draw-target pixels, `xyoffset` being the GS
    /// `XYOFFSET` in the same 12.4 units the savestate's `gs.json` reports.
    #[must_use]
    pub fn draw_rect(&self, xyoffset: [u32; 2]) -> [f64; 4] {
        let axis = |value: u16, offset: u32| (f64::from(value) - f64::from(offset)) / 16.0;
        [
            axis(self.xy0[0], xyoffset[0]),
            axis(self.xy0[1], xyoffset[1]),
            axis(self.xy1[0], xyoffset[0]),
            axis(self.xy1[1], xyoffset[1]),
        ]
    }

    #[must_use]
    pub fn texture_cell(&self) -> Option<[u32; 2]> {
        let cell = |value: u16| {
            (u32::from(value) % (32 * 16) == 0).then_some(u32::from(value) / (32 * 16))
        };
        Some([cell(self.uv0[0])?, cell(self.uv0[1])?])
    }
}

fn read_sprites(
    memory: &EeMemory<'_>,
    base: u32,
    count: usize,
    limit: usize,
) -> io::Result<Vec<LiveSprite>> {
    if count > limit {
        return Err(invalid(format!(
            "a live message slot declares {count} sprites, above the {limit} cap"
        )));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(io::Error::other)?;
    for index in 0..count {
        let entry = memory.u32_at(base + (index as u32) * 4)?;
        let Some(pointer) = memory.pointer(entry, 0x50) else {
            continue;
        };
        out.push(LiveSprite::read(memory, pointer)?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Message slots
// ---------------------------------------------------------------------------

/// One live message slot, field for field.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LiveMessageData {
    pub slot: usize,
    pub address: u32,
    /// `+0x00`, the `RGBAQ` the glyph sprites take.
    pub colour: u32,

    pub shadow: u32,

    pub priority: u32,
    /// `+0x0C`, the font page.
    pub font_page: u8,

    pub clut_bank: u8,
    /// `+0x0F`, the run flags (bit 2 = the stream is live).
    pub flags: u8,
    /// `+0x10` / `+0x12`, the `03 20` dimensions.
    pub dimensions: [u16; 2],
    /// `+0x14` / `+0x16`, the pen.
    pub pen: [i16; 2],
    /// `+0x18` / `+0x1A`, the origin the `04 20` wrote.
    pub origin: [i16; 2],
    /// `+0x1C` / `+0x1E`, the text extent.
    pub extent: [i16; 2],
    /// `+0x20` / `+0x24`, the `07 10` speed and the per-token cost.
    pub speed: u16,
    pub cost: u16,
    /// `+0x28`, the typewriter budget.
    pub budget: i32,

    pub owner: u32,
    /// `+0x34`, the stream cursor — an address inside the attached RMF.
    pub cursor: u32,

    pub helper: u32,
    /// `+0x40`, advanced past every sprite already written.
    pub sprite_head: u32,
    /// `+0x44`, the array's capacity.
    pub sprite_capacity: u32,
    /// `+0x48`, sprites written.
    pub sprite_count: u32,
    /// The sprites themselves, from `sprite_head - 4 * sprite_count`.
    pub sprites: Vec<LiveSprite>,
}

impl LiveMessageData {
    fn read(memory: &EeMemory<'_>, slot: usize, address: u32, limit: usize) -> io::Result<Self> {
        memory.bytes(address, 0x60)?;
        let sprite_head = memory.u32_at(address + 0x40)?;
        let sprite_count = memory.u32_at(address + 0x48)?;
        let sprites = match (sprite_count as usize).checked_mul(4) {
            Some(span) if sprite_count != 0 => {
                let base = sprite_head.wrapping_sub(span as u32);
                match memory.pointer(base, span) {
                    Some(base) => read_sprites(memory, base, sprite_count as usize, limit)?,
                    None => Vec::new(),
                }
            }
            _ => Vec::new(),
        };
        Ok(Self {
            slot,
            address,
            colour: memory.u32_at(address)?,
            shadow: memory.u32_at(address + 0x04)?,
            priority: memory.u32_at(address + 0x08)?,
            font_page: memory.u8_at(address + 0x0C)?,
            clut_bank: memory.u8_at(address + 0x0E)?,
            flags: memory.u8_at(address + 0x0F)?,
            dimensions: [
                memory.u16_at(address + 0x10)?,
                memory.u16_at(address + 0x12)?,
            ],
            pen: [
                memory.i16_at(address + 0x14)?,
                memory.i16_at(address + 0x16)?,
            ],
            origin: [
                memory.i16_at(address + 0x18)?,
                memory.i16_at(address + 0x1A)?,
            ],
            extent: [
                memory.i16_at(address + 0x1C)?,
                memory.i16_at(address + 0x1E)?,
            ],
            speed: memory.u16_at(address + 0x20)?,
            cost: memory.u16_at(address + 0x24)?,
            budget: memory.i32_at(address + 0x28)?,
            owner: memory.u32_at(address + 0x30)?,
            cursor: memory.u32_at(address + 0x34)?,
            helper: memory.u32_at(address + 0x38)?,
            sprite_head,
            sprite_capacity: memory.u32_at(address + 0x44)?,
            sprite_count,
            sprites,
        })
    }

    /// A slot with a live stream *or* live sprites: the two things that make it
    /// something the 2-D group is drawing this frame.
    #[must_use]
    pub fn drawing(&self) -> bool {
        self.cursor != 0 || !self.sprites.is_empty()
    }

    /// One line for a report.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "slot {} at {:#010X}: priority {}, colour {:#010X}, shadow {:#010X}, font page {}, \
             dimensions {:#06X}/{:#06X}, pen {:?}, origin {:?}, extent {:?}, speed {:#06X}, \
             budget {}, cursor {:#010X}, {} sprite(s) of {}",
            self.slot,
            self.address,
            self.priority,
            self.colour,
            self.shadow,
            self.font_page,
            self.dimensions[0],
            self.dimensions[1],
            self.pen,
            self.origin,
            self.extent,
            self.speed,
            self.budget,
            self.cursor,
            self.sprite_count,
            self.sprite_capacity,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LiveTalk {
    pub address: u32,
    pub vtable: u32,
    /// `+0xAC`, the attached RMF payload.
    pub data: u32,
    /// `+0xB5`; `-1` means no window is open.
    pub file_slot: i8,
    /// `+0xB8`.
    pub packet: u32,
    /// `+0xBC` / `+0xC0`.
    pub text_sprites: u32,
    pub shadow_sprites: u32,
    /// `+0x24`.
    pub text_slot: i32,
    /// `+0x10A`.
    pub skip_lock: u8,
    /// `+0x114`.
    pub signal: u16,
    /// `+0x118` / `+0x11C`.
    pub wait_remaining: f32,
    pub wait_flags: u8,
    /// `+0x11D & 0x7F`.
    pub balloon_type: u8,
    /// `+0x1B8` / `+0x1B9`.
    pub speaker_count: u8,
    pub speaker: u8,
    /// `+0x1DC`.
    pub control: u32,
}

impl LiveTalk {
    fn read(memory: &EeMemory<'_>, address: u32) -> io::Result<Self> {
        memory.bytes(address, 0x200)?;
        Ok(Self {
            address,
            vtable: memory.u32_at(address)?,
            data: memory.u32_at(address + 0xAC)?,
            file_slot: memory.i8_at(address + 0xB5)?,
            packet: memory.u32_at(address + 0xB8)?,
            text_sprites: memory.u32_at(address + 0xBC)?,
            shadow_sprites: memory.u32_at(address + 0xC0)?,
            text_slot: memory.i32_at(address + 0x24)?,
            skip_lock: memory.u8_at(address + 0x10A)?,
            signal: memory.u16_at(address + 0x114)?,
            wait_remaining: memory.f32_at(address + 0x118)?,
            wait_flags: memory.u8_at(address + 0x11C)?,
            balloon_type: memory.u8_at(address + 0x11D)? & 0x7F,
            speaker_count: memory.u8_at(address + 0x1B8)?,
            speaker: memory.u8_at(address + 0x1B9)?,
            control: memory.u32_at(address + 0x1DC)?,
        })
    }

    #[must_use]
    pub fn window_open(&self) -> bool {
        self.file_slot != -1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LiveTalkControl {
    pub address: u32,

    pub cursor: u32,

    pub balloon: u32,

    pub cursor_slot: u32,
    /// `+0x2E`, the live cursor mode.
    pub cursor_mode: u8,
    /// `+0x14` / `+0x18`, the cursor position (normally 300, 220).
    pub cursor_position: [f32; 2],

    pub balloon_type: u8,
    pub balloon_mirror: u8,
}

impl LiveTalkControl {
    pub const CURSOR_MODE_ADVANCE: u8 = 2;

    fn read(memory: &EeMemory<'_>, address: u32) -> io::Result<Self> {
        memory.bytes(address, 0x60)?;
        Ok(Self {
            address,
            cursor: memory.u32_at(address)?,
            balloon: memory.u32_at(address + 0x04)?,
            cursor_slot: memory.u32_at(address + 0x10)?,
            cursor_mode: memory.u8_at(address + 0x2E)?,
            cursor_position: [
                memory.f32_at(address + 0x14)?,
                memory.f32_at(address + 0x18)?,
            ],
            balloon_type: memory.u8_at(address + 0x54)?,
            balloon_mirror: memory.u8_at(address + 0x56)?,
        })
    }
}

// ---------------------------------------------------------------------------
// The name window
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LiveNameWindow {
    pub address: u32,
    /// `+0x04`, the priority-97 plate helper.
    pub helper: u32,

    pub phase: u32,
    /// `+0x17C` / `+0x180`, in primitive-plane units.
    pub position: [i32; 2],
    /// `+0x184`.
    pub glyph_count: u32,

    pub init_id: u32,

    pub colour: u32,
    /// The glyph sprites at `+0x68 + 4i`.
    pub sprites: Vec<LiveSprite>,
}

impl LiveNameWindow {
    fn read(memory: &EeMemory<'_>, address: u32, limit: usize) -> io::Result<Self> {
        memory.bytes(address, 0x1C0)?;
        let glyph_count = memory.u32_at(address + 0x184)?;
        let sprites = read_sprites(
            memory,
            address + 0x68,
            (glyph_count as usize).min(limit),
            limit,
        )?;
        Ok(Self {
            address,
            helper: memory.u32_at(address + 0x04)?,
            phase: memory.u32_at(address + 0x14)?,
            position: [
                memory.i32_at(address + 0x17C)?,
                memory.i32_at(address + 0x180)?,
            ],
            glyph_count,
            init_id: memory.u32_at(address + 0x188)?,
            colour: memory.u32_at(address + 0x190)?,
            sprites,
        })
    }

    #[must_use]
    pub fn drawing(&self) -> bool {
        self.helper != 0 && self.phase != 0 && !self.sprites.is_empty()
    }

    #[must_use]
    pub fn text_anchor(&self) -> Option<[u16; 2]> {
        self.sprites.first().map(|sprite| sprite.xy0)
    }

    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "name window primitive at {:#010X}: phase {}, position {:?}, Init id {}, colour {:#010X}, {} glyph(s), {} live sprite(s)",
            self.address,
            self.phase,
            self.position,
            self.init_id,
            self.colour,
            self.glyph_count,
            self.sprites.len(),
        )
    }
}

/// The roster name's glyph ids for one character, or `None` when the character
/// parameter table is not reachable.
pub fn roster_name(memory: &EeMemory<'_>, character: u32) -> Option<Vec<u16>> {
    if character == 0 || character >= ROSTER_RECORDS {
        return None;
    }
    let manager = memory.pointer(memory.u32_at(GP_CHARA_MANAGER).ok()?, 0x58)?;
    let table = memory.pointer(memory.u32_at(manager + 0x54).ok()?, 0x24)?;
    let records = memory.u32_at(table + 0x20).ok()?;
    let record = records.checked_add(character.checked_mul(ROSTER_STRIDE)?)?;
    memory.pointer(record, ROSTER_STRIDE as usize)?;
    let mut out = Vec::new();
    for index in 0..ROSTER_NAME_MAX {
        let word = memory
            .u16_at(record + ROSTER_NAME_OFFSET + (index as u32) * 2)
            .ok()?;
        if word == 0 {
            break;
        }
        out.push(word);
    }
    (!out.is_empty()).then_some(out)
}

// ---------------------------------------------------------------------------
// The bust-up control
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LiveBustupControl {
    pub address: u32,

    pub locked: u8,

    pub cameras: [u32; 2],

    pub bustups: [u32; 2],
}

impl LiveBustupControl {
    fn read(memory: &EeMemory<'_>, address: u32) -> io::Result<Self> {
        memory.bytes(address, 0x48)?;
        Ok(Self {
            address,
            locked: memory.u8_at(address + 0x45)?,
            cameras: [
                memory.u32_at(address + 0x20)?,
                memory.u32_at(address + 0x24)?,
            ],
            bustups: [
                memory.u32_at(address + 0x3C)?,
                memory.u32_at(address + 0x40)?,
            ],
        })
    }

    #[must_use]
    pub fn live(&self) -> usize {
        self.bustups.iter().filter(|slot| **slot != 0).count()
    }

    #[must_use]
    pub fn camera_aspect(display: [i16; 2], widescreen: bool) -> f32 {
        let value = BUSTUP_ASPECT_BASE * (BUSTUP_ASPECT_GAIN * f32::from(display[1]))
            / f32::from(display[0]);
        if widescreen {
            value * BUSTUP_WIDESCREEN_GAIN
        } else {
            value
        }
    }

    /// The same function's field of view.
    #[must_use]
    pub fn camera_fov(widescreen: bool) -> f32 {
        if widescreen {
            BUSTUP_FOV_RADIANS * BUSTUP_WIDESCREEN_GAIN
        } else {
            BUSTUP_FOV_RADIANS
        }
    }
}

// ---------------------------------------------------------------------------
// The attached RMF
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LiveRmf {
    pub address: u32,
    /// `+0x10`.
    pub packet_count: u32,
    /// The offset table at `+0x18`.
    pub packet_offsets: Vec<u32>,
    /// The bytes from `address` to the end of the last packet.
    pub payload: Vec<u8>,
}

impl LiveRmf {
    /// Read the payload. `limit` bounds the copy; a payload declaring more is
    /// refused rather than truncated silently.
    pub fn read(memory: &EeMemory<'_>, address: u32, limit: usize) -> io::Result<Self> {
        if memory.bytes(address, 0x18)?.get(..4) != Some(b"RMF1") {
            return Err(invalid(format!(
                "live_rmf_magic: {address:#010X} does not begin RMF1"
            )));
        }
        let packet_count = memory.u32_at(address + 0x10)?;
        let count = usize::try_from(packet_count).map_err(io::Error::other)?;
        if count > 4096 {
            return Err(invalid("live RMF declares more than 4096 packets"));
        }
        let mut packet_offsets = Vec::new();
        packet_offsets
            .try_reserve_exact(count)
            .map_err(io::Error::other)?;
        let mut end = 0x18u32 + (count as u32) * 4;
        for index in 0..count {
            let offset = memory.u32_at(address + 0x18 + (index as u32) * 4)?;
            if offset != u32::MAX {
                end = end.max(offset);
            }
            packet_offsets.push(offset);
        }

        end = end
            .max(memory.u32_at(address + 0x0C)?)
            .max(memory.u32_at(address + 0x14)?);
        let length = usize::try_from(end).map_err(io::Error::other)?;
        if length > limit {
            return Err(invalid(format!(
                "live RMF at {address:#010X} spans {length} bytes, above the {limit} cap"
            )));
        }
        let mut payload = Vec::new();
        payload
            .try_reserve_exact(length)
            .map_err(io::Error::other)?;
        payload.extend_from_slice(memory.bytes(address, length)?);
        Ok(Self {
            address,
            packet_count,
            packet_offsets,
            payload,
        })
    }

    /// One packet's bytes: from its own offset to the next present offset, or
    /// to the end of the payload.
    #[must_use]
    pub fn packet(&self, index: usize) -> Option<&[u8]> {
        let start = *self.packet_offsets.get(index)?;
        if start == u32::MAX {
            return None;
        }
        let end = self
            .packet_offsets
            .iter()
            .copied()
            .filter(|offset| *offset != u32::MAX && *offset > start)
            .min()
            .unwrap_or(u32::MAX)
            .min(u32::try_from(self.payload.len()).unwrap_or(u32::MAX));
        let (start, end) = (usize::try_from(start).ok()?, usize::try_from(end).ok()?);
        self.payload.get(start..end.max(start))
    }
}

// ---------------------------------------------------------------------------
// The whole reading
// ---------------------------------------------------------------------------

/// Everything one savestate says about the live message runtime.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LiveMessageState {
    pub talk: Option<LiveTalk>,
    pub control: Option<LiveTalkControl>,
    /// Every allocated message slot, template included.
    pub slots: Vec<LiveMessageData>,

    pub name_windows: Vec<LiveNameWindow>,
    pub bustup: Option<LiveBustupControl>,
    pub rmf: Option<LiveRmf>,
    /// Observations that are not errors: a global that is null, a pointer that
    /// does not address its object.
    pub notes: Vec<String>,
}

/// Bounds for one reading, so a corrupt dump cannot allocate without limit.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct LiveLimits {
    pub max_sprites: usize,
    pub max_rmf_bytes: usize,
    pub max_name_windows: usize,
}

impl Default for LiveLimits {
    fn default() -> Self {
        Self {
            max_sprites: 256,
            max_rmf_bytes: 4 * 1024 * 1024,
            max_name_windows: 8,
        }
    }
}

impl LiveMessageState {
    /// Read the live message runtime out of a whole `eeMemory.bin`.
    pub fn read(memory: &EeMemory<'_>, limits: &LiveLimits) -> io::Result<Self> {
        let mut notes = Vec::new();
        let talk = match memory.pointer(memory.u32_at(GP_TALK)?, 0x200) {
            Some(address) => {
                let talk = LiveTalk::read(memory, address)?;
                if talk.vtable != TALK_VTABLE {
                    notes.push(format!(
                        "dialogue state at {address:#010X} has vtable {:#010X}, not the debug build's {TALK_VTABLE:#010X}",
                        talk.vtable
                    ));
                }
                Some(talk)
            }
            None => {
                notes.push(format!("dialogue state [{GP_TALK:#010X}] is null"));
                None
            }
        };
        let control = match talk.and_then(|talk| memory.pointer(talk.control, 0x60)) {
            Some(address) => Some(LiveTalkControl::read(memory, address)?),
            None => None,
        };
        let mut slots = Vec::new();
        match memory.pointer(memory.u32_at(GP_MESSAGE)?, MESSAGE_SLOTS * 4) {
            Some(table) => {
                for slot in 0..MESSAGE_SLOTS {
                    let entry = memory.u32_at(table + (slot as u32) * 4)?;
                    let Some(address) = memory.pointer(entry, 0x60) else {
                        continue;
                    };
                    slots.push(LiveMessageData::read(
                        memory,
                        slot,
                        address,
                        limits.max_sprites,
                    )?);
                }
            }
            None => notes.push(format!("message manager [{GP_MESSAGE:#010X}] is null")),
        }
        let mut name_windows = Vec::new();
        for address in memory.find_word(NAME_WINDOW_VTABLE, limits.max_name_windows) {
            if memory.bytes(address, 0x1C0).is_err() {
                continue;
            }
            name_windows.push(LiveNameWindow::read(memory, address, limits.max_sprites)?);
        }
        let bustup = match memory.pointer(memory.u32_at(GP_TALK_BUSTUP)?, 0x48) {
            Some(address) => Some(LiveBustupControl::read(memory, address)?),
            None => {
                notes.push(format!("bust-up control [{GP_TALK_BUSTUP:#010X}] is null"));
                None
            }
        };
        let rmf = match talk.and_then(|talk| memory.pointer(talk.data, 0x18)) {
            Some(address) => Some(LiveRmf::read(memory, address, limits.max_rmf_bytes)?),
            None => None,
        };
        Ok(Self {
            talk,
            control,
            slots,
            name_windows,
            bustup,
            rmf,
            notes,
        })
    }

    #[must_use]
    pub fn live_slot(&self) -> Option<&LiveMessageData> {
        let talk = self.talk?;
        let slot = usize::try_from(talk.text_slot).ok()?;
        self.slots.iter().find(|data| data.slot == slot)
    }

    /// Every slot that is drawing this frame, template excluded.
    pub fn drawing_slots(&self) -> impl Iterator<Item = &LiveMessageData> {
        self.slots
            .iter()
            .filter(|data| data.slot != 0 && data.drawing())
    }

    /// Where the live slot's stream cursor sits **inside its packet**, which is
    /// the byte offset `Token::offset` reports.
    #[must_use]
    pub fn cursor_offset(&self, slot: &LiveMessageData) -> Option<usize> {
        let rmf = self.rmf.as_ref()?;
        let talk = self.talk?;
        let packet = usize::try_from(talk.packet).ok()?;
        let start = *rmf.packet_offsets.get(packet)?;
        if slot.cursor == 0 || start == u32::MAX {
            return None;
        }
        usize::try_from(slot.cursor.checked_sub(rmf.address)?.checked_sub(start)?).ok()
    }
}

/// Address of the primitive-animation manager pointer.
pub const GP_PRIM_ANIM: u32 = 0x003B_2CC0;

pub const PRIM_ANIM_SEQ_VTABLE: u32 = 0x0016_2290;

pub const FILE_OBJECT_BYTES: u32 = 32;

pub const LIVE_SPRITE_G_BYTES: usize = 0x34;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LivePafSlot {
    pub slot: usize,
    pub address: u32,
    /// `+0x04`, the disc file — 203 for every PAF.
    pub file: u32,
    /// `+0x08`, the byte length that was read.
    pub size: u32,
    /// `+0x0C`, the 2048-byte sector the archive starts at.
    pub sector: u32,
    /// `+0x14`, the resident decoded archive, `None` when the slot is empty.
    pub data: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LivePrimAnim {
    pub address: u32,
    /// `+0x00`, the next node.
    pub next: u32,

    pub id: u32,

    pub paf: u32,
    /// `+0x24`, the sequence clock in frames.
    pub clock: f32,

    pub speed: f32,
    /// `+0x2C`, the PAF's own duration as a float.
    pub duration: f32,
    /// `+0x30`, the overshoot a wrap left behind.
    pub overshoot: f32,
    /// `+0x34`, the repeat counter; `-1` never expires.
    pub loop_count: i32,
    /// `+0x11`, whose bit 4 is "wrapped" and bit 5 "finished".
    pub base_flags: u8,
    /// `+0x13`, whose bit 5 is the direction and bits 6-7 the loop mode.
    pub mode_flags: u8,
    /// `+0x40`, the first frame block the clock has not reached.
    pub pending_block: u32,
    /// `+0x44`, a contiguous primitive array, `0` when `+0x48` is used instead.
    pub primitive_array: u32,
    /// `+0x48`, an array of primitive pointers.
    pub primitive_pointers: u32,
    /// `+0x4C`, the pool size `Run` bounds record indices against.
    pub primitive_count: u16,
    /// `+0x4E`, the base added to a slot-8 command's page byte.
    pub page_base: u16,

    pub offset: [i16; 2],
}
impl LivePrimAnim {
    fn read(memory: &EeMemory<'_>, address: u32) -> io::Result<Self> {
        Ok(Self {
            address,
            next: memory.u32_at(address)?,
            id: memory.u32_at(address + 0x14)?,
            paf: memory.u32_at(address + 0x20)?,
            clock: memory.f32_at(address + 0x24)?,
            speed: memory.f32_at(address + 0x28)?,
            duration: memory.f32_at(address + 0x2C)?,
            overshoot: memory.f32_at(address + 0x30)?,
            loop_count: memory.i32_at(address + 0x34)?,
            base_flags: memory.u8_at(address + 0x11)?,
            mode_flags: memory.u8_at(address + 0x13)?,
            pending_block: memory.u32_at(address + 0x40)?,
            primitive_array: memory.u32_at(address + 0x44)?,
            primitive_pointers: memory.u32_at(address + 0x48)?,
            primitive_count: memory.u16_at(address + 0x4C)?,
            page_base: memory.u16_at(address + 0x4E)?,
            offset: [
                memory.i16_at(address + 0x54)?,
                memory.i16_at(address + 0x56)?,
            ],
        })
    }

    pub fn primitive_address(
        &self,
        memory: &EeMemory<'_>,
        index: usize,
    ) -> io::Result<Option<u32>> {
        if index >= usize::from(self.primitive_count) {
            return Ok(None);
        }
        let index = u32::try_from(index).map_err(|_| invalid("primitive index overflow"))?;
        if self.primitive_pointers != 0 {
            let word = memory.u32_at(self.primitive_pointers + 4 * index)?;
            return Ok(memory.pointer(word, LIVE_SPRITE_G_BYTES));
        }
        if self.primitive_array == 0 {
            return Ok(None);
        }
        let stride = u32::from(memory.u16_at(self.primitive_array)?);
        if stride == 0 {
            return Err(invalid("primitive array declares a zero stride"));
        }
        Ok(memory.pointer(self.primitive_array + stride * index, LIVE_SPRITE_G_BYTES))
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LiveSpriteG {
    pub address: u32,
    /// `+0x00`, the class stride the sequence walk indexes with.
    pub stride: u16,
    /// `+0x02`, the dirty flags each handler ORs into.
    pub flags: u16,

    pub helper: u32,
    /// `+0x0C`, the value/mask word.
    pub masked_word: u32,
    /// `+0x10`, the Z.
    pub depth: u32,
    /// `+0x14`/`+0x16`.
    pub position: [i16; 2],
    /// `+0x18`/`+0x1A`.
    pub source_uv: [u16; 2],
    /// `+0x1C`/`+0x1E`.
    pub origin: [u16; 2],
    /// `+0x20`/`+0x22`.
    pub size: [u16; 2],
    /// `+0x24`/`+0x28`.
    pub scale: [f32; 2],
    /// `+0x2C`.
    pub vtable: u32,

    pub colours: Vec<u32>,
}
impl LiveSpriteG {
    pub fn read(memory: &EeMemory<'_>, address: u32) -> io::Result<Self> {
        let stride = memory.u16_at(address)?;
        // Four corners only when the class is long enough to hold them.
        let corners = if usize::from(stride) >= 0x40 { 4 } else { 1 };
        let mut colours = Vec::new();
        colours
            .try_reserve_exact(corners)
            .map_err(io::Error::other)?;
        for index in 0..corners {
            let index = u32::try_from(index).map_err(|_| invalid("colour index overflow"))?;
            colours.push(memory.u32_at(address + 0x30 + 4 * index)?);
        }
        Ok(Self {
            address,
            stride,
            flags: memory.u16_at(address + 2)?,
            helper: memory.u32_at(address + 4)?,
            masked_word: memory.u32_at(address + 0x0C)?,
            depth: memory.u32_at(address + 0x10)?,
            position: [
                memory.i16_at(address + 0x14)?,
                memory.i16_at(address + 0x16)?,
            ],
            source_uv: [
                memory.u16_at(address + 0x18)?,
                memory.u16_at(address + 0x1A)?,
            ],
            origin: [
                memory.u16_at(address + 0x1C)?,
                memory.u16_at(address + 0x1E)?,
            ],
            size: [
                memory.u16_at(address + 0x20)?,
                memory.u16_at(address + 0x22)?,
            ],
            scale: [
                memory.f32_at(address + 0x24)?,
                memory.f32_at(address + 0x28)?,
            ],
            vtable: memory.u32_at(address + 0x2C)?,
            colours,
        })
    }
    /// Whether every corner carries the same word, which is what
    /// `overlay::composite_pixel` needs before it will answer.
    #[must_use]
    pub fn flat(&self) -> bool {
        self.colours.windows(2).all(|pair| pair[0] == pair[1])
    }
}

pub fn paf_slots(memory: &EeMemory<'_>) -> io::Result<Vec<LivePafSlot>> {
    let Some(manager) = memory.pointer(memory.u32_at(GP_PRIM_ANIM)?, 0x20) else {
        return Ok(Vec::new());
    };
    let count = memory.u32_at(manager + 0x18)?;
    let Some(table) = memory.pointer(memory.u32_at(manager + 0x1C)?, 1) else {
        return Ok(Vec::new());
    };
    let count = usize::try_from(count).map_err(|_| invalid("PAF slot count overflow"))?;
    if count > 1024 {
        return Err(invalid("PAF slot table is implausibly long"));
    }
    let mut slots = Vec::new();
    slots.try_reserve_exact(count).map_err(io::Error::other)?;
    for slot in 0..count {
        let index = u32::try_from(slot).map_err(|_| invalid("PAF slot overflow"))?;
        let address = table + FILE_OBJECT_BYTES * index;
        slots.push(LivePafSlot {
            slot,
            address,
            file: memory.u32_at(address + 4)?,
            size: memory.u32_at(address + 8)?,
            sector: memory.u32_at(address + 0x0C)?,
            data: memory.pointer(memory.u32_at(address + 0x14)?, 8),
        });
    }
    Ok(slots)
}

pub fn prim_anims(memory: &EeMemory<'_>, limit: usize) -> io::Result<Vec<LivePrimAnim>> {
    let Some(manager) = memory.pointer(memory.u32_at(GP_PRIM_ANIM)?, 0x20) else {
        return Ok(Vec::new());
    };
    let mut seen: Vec<u32> = Vec::new();
    let mut out = Vec::new();
    let mut cursor = memory.u32_at(manager)?;
    while let Some(address) = memory.pointer(cursor, 0x58) {
        // The list is circular on the shipped states: the tail's `+0x00`
        // points back at a node already walked, so a revisit ends the walk
        // rather than failing it. Only an unbounded walk is refused.
        if seen.contains(&address) {
            break;
        }
        if seen.len() >= limit {
            return Err(invalid("the primitive-animation list exceeds its budget"));
        }
        seen.push(address);
        let node = LivePrimAnim::read(memory, address)?;
        if memory.u32_at(address + 4)? == PRIM_ANIM_SEQ_VTABLE {
            out.push(node);
        }
        cursor = node.next;
    }
    Ok(out)
}
