use crate::{chain::Segment, reader::Reader};
use std::io;
fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

pub const FISP_MAGIC: [u8; 4] = *b"FISP";

pub const FIS_MAGIC: [u8; 4] = *b"FIS\0";
/// The emitter segment's magic, as stored in the package.
pub const EMITTER_MAGIC: [u8; 4] = *b"LCTP";

pub const EMITTER_TEXREF_OFFSET: usize = 0x14;

pub const EMITTER_MODE: usize = 0x1d;

pub const EMITTER_TEXTURE_ID: usize = 0x32;

pub const EMITTER_VERSION: usize = 0x1ce;
/// Emitter payload bytes the fields above require to exist.
pub const EMITTER_MINIMUM: usize = 0x250;

pub const TEXTURE_MODES: [u8; 3] = [3, 4, 6];

/// `texref+0x04`, the s16 that picks where the chunk chain lives.
pub const REF_KIND: usize = 0x04;
/// `texref+0x08`/`+0x0C`, the two words kind 1 searches the texture database by.
pub const REF_KEYS: usize = 0x08;
/// `texref+0x28`, kind 4's signed delta.
pub const REF_INDIRECT: usize = 0x28;
/// `texref+0x30`, where every other kind's chain starts inline.
pub const REF_INLINE: usize = 0x30;

/// `ANIMHEADER_PSIF` field offsets, all inside one element header.
pub const HEADER_BYTES: usize = 0xc0;
const GS_PACKET: usize = 0x10;

pub const GS_PACKET_BYTES: usize = 0xa0;
const SPRITE_VIF: usize = 0xb0;
/// One `ANIMATION_DATA_PSIF` entry: five quadwords.
pub const SPRITE_STRIDE: usize = 0x50;

pub const TICKS_PER_SECOND: f32 = 60.0;

/// Traversal budgets. A pack that needs more than these is a finding.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    /// Chunks followed along one chain.
    pub chunks: usize,
    /// Elements one `FISP` may declare.
    pub elements: usize,
    /// Sprite records decoded across the whole pack.
    pub sprites: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            chunks: 64,
            elements: 4096,
            sprites: 1 << 16,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Chunk {
    pub offset: usize,
    pub magic: [u8; 4],
    /// `+0x04`, reported but not used to bound the walk.
    pub size: u32,
    /// `+0x0C`; zero ends the chain.
    pub next_delta: u32,
}

pub fn walk_chunks(package: &[u8], start: usize, limits: Limits) -> io::Result<Vec<Chunk>> {
    let reader = Reader::new(package);
    let mut result = Vec::new();
    let mut offset = start;
    loop {
        if result.len() >= limits.chunks {
            return Err(invalid("FISP chunk chain limit exceeded"));
        }
        let header = Reader::new(reader.bytes(offset, 16).map_err(invalid)?);
        let magic = header.array::<4>(0).map_err(invalid)?;
        let size = header.u32(4).map_err(invalid)?;
        let next_delta = header.u32(12).map_err(invalid)?;
        result.try_reserve(1).map_err(io::Error::other)?;
        result.push(Chunk {
            offset,
            magic,
            size,
            next_delta,
        });
        if next_delta == 0 {
            return Ok(result);
        }
        offset = offset
            .checked_add(next_delta as usize)
            .ok_or_else(|| invalid("FISP chunk link overflow"))?;
    }
}

/// One 5-quadword `ANIMATION_DATA_PSIF` entry: one animation frame of one pass.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpriteRecord {
    pub p0: [f32; 4],
    /// `+0x10`. `xy` is the opposite corner; `w` is read by no code found.
    pub p1: [f32; 4],
    /// `+0x20`: `(s0, t0, q)`. Only `z` is used as Q.
    pub st0: [f32; 4],
    /// `+0x30`: `(s1, t1, _)`.
    pub st1: [f32; 4],
    /// `+0x40`: a 0..1 multiplier on the particle's own colour, clamped to 255.
    pub rgba: [f32; 4],
}
impl SpriteRecord {
    pub fn duration_ticks(&self) -> f32 {
        self.p0[3]
    }
    pub fn duration_seconds(&self) -> f32 {
        self.p0[3] / TICKS_PER_SECOND
    }

    pub fn corners(&self) -> [[f32; 2]; 4] {
        [
            [self.p0[0], self.p0[1]],
            [self.p1[0], self.p0[1]],
            [self.p0[0], self.p1[1]],
            [self.p1[0], self.p1[1]],
        ]
    }

    pub fn uvs(&self) -> [[f32; 2]; 4] {
        [
            [self.st0[0], self.st0[1]],
            [self.st1[0], self.st0[1]],
            [self.st0[0], self.st1[1]],
            [self.st1[0], self.st1[1]],
        ]
    }
    /// `ST0.z`, the shared Q.
    pub fn q(&self) -> f32 {
        self.st0[2]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LoopMode {
    Restart,

    PingPong,

    Hold,
    /// Anything else. The engine's dispatch covers 0..2 only; the stored byte is
    /// kept rather than folded into one of them.
    Unknown(u8),
}
impl LoopMode {
    pub fn from_byte(value: u8) -> Self {
        match value {
            0 => Self::Restart,
            1 => Self::PingPong,
            2 => Self::Hold,
            other => Self::Unknown(other),
        }
    }
    pub fn byte(self) -> u8 {
        match self {
            Self::Restart => 0,
            Self::PingPong => 1,
            Self::Hold => 2,
            Self::Unknown(value) => value,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Restart => "restart",
            Self::PingPong => "ping-pong",
            Self::Hold => "hold",
            Self::Unknown(_) => "unknown",
        }
    }
}

#[derive(Debug)]
pub struct Element<'a> {
    pub index: usize,
    /// Offset of the header within the buffer the pack was parsed from.
    pub offset: usize,
    pub frames: u8,
    pub passes: u8,
    pub csa: u8,
    pub loop_mode: LoopMode,
    /// `+0x04`. No reader found anywhere in the engine; reported, not applied.
    pub total_ticks: u16,
    /// `+0x06`. No reader found.
    pub unknown_06: u16,
    pub half_width: u16,
    pub half_height: u16,
    /// `+0x0C`, one byte per pass. Any non-zero byte sets an "animated" flag.
    /// More than four passes reads into the GS packet, which is what the engine
    /// does; the bytes are returned as read, not clipped.
    pub pass_flags: &'a [u8],
    /// `+0x10`, the 0xA0 bytes copied verbatim to `engine+0x6F0`.
    pub gs_packet: &'a [u8],
    /// `+0xB0`, the VIF code quadword the DMA `ref` tag starts at.
    pub sprite_vif: &'a [u8],

    pub sprites: Vec<SpriteRecord>,
}
impl Element<'_> {
    pub fn bounding_radius(&self) -> f32 {
        let width = f32::from(self.half_width);
        let height = f32::from(self.half_height);
        (width * width + height * height).sqrt()
    }
    /// The `UNPACK` that sends the state packet to VU address 0x2E0.
    pub fn vif_code(&self) -> io::Result<u32> {
        Reader::new(self.gs_packet).u32(0x0c).map_err(invalid)
    }

    pub fn vu_parameters(&self) -> io::Result<[u32; 4]> {
        let reader = Reader::new(self.gs_packet);
        let mut values = [0u32; 4];
        for (index, value) in values.iter_mut().enumerate() {
            *value = reader.u32(0x10 + index * 4).map_err(invalid)?;
        }
        Ok(values)
    }
    /// Whether the packet's own parameter quad agrees with the header bytes.
    /// A disagreement is a finding about the file, not a reason to prefer one.
    pub fn vu_parameters_agree(&self) -> io::Result<bool> {
        let values = self.vu_parameters()?;
        let frames = u32::from(self.frames);
        Ok(values[0] == u32::from(self.passes) && values[1] == frames && values[2] == frames * 5)
    }
    fn quadword(&self, index: usize) -> io::Result<[u32; 4]> {
        let reader = Reader::new(self.gs_packet);
        let mut values = [0u32; 4];
        for (lane, value) in values.iter_mut().enumerate() {
            *value = reader.u32(index * 0x10 + lane * 4).map_err(invalid)?;
        }
        Ok(values)
    }
    fn low_quad(&self, index: usize) -> io::Result<u64> {
        let values = self.quadword(index)?;
        Ok(u64::from(values[0]) | u64::from(values[1]) << 32)
    }

    pub fn tex0(&self) -> io::Result<[u64; 2]> {
        Ok([self.low_quad(3)?, self.low_quad(4)?])
    }

    pub fn alpha(&self, render_pass: usize) -> io::Result<u64> {
        if render_pass >= 4 {
            return Err(invalid("render pass beyond the packet's four ALPHA slots"));
        }
        self.low_quad(6 + render_pass)
    }

    pub fn sequence(&self, render_pass: usize) -> io::Result<&[SpriteRecord]> {
        if render_pass >= usize::from(self.passes) {
            return Err(invalid("render pass outside the element"));
        }
        let frames = usize::from(self.frames);
        let base = render_pass
            .checked_mul(frames)
            .ok_or_else(|| invalid("sprite sequence offset overflow"))?;
        self.sprites
            .get(base..base + frames)
            .ok_or_else(|| invalid("sprite sequence outside the table"))
    }
    /// Ticks the pass-0 frame durations actually add up to, for comparison with
    /// the header's unread `+0x04`.
    pub fn pass_duration_ticks(&self, render_pass: usize) -> io::Result<f32> {
        Ok(self
            .sequence(render_pass)?
            .iter()
            .map(SpriteRecord::duration_ticks)
            .sum())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Selection {
    /// A real element.
    Element(usize),
    /// `id == count`: accepted by the engine, refused here.
    EngineOverread,
    /// Negative, or past the one-entry overread the engine tolerates.
    OutOfRange(i16),
}
impl Selection {
    pub fn name(self) -> &'static str {
        match self {
            Self::Element(_) => "element",
            Self::EngineOverread => "engine-overread",
            Self::OutOfRange(_) => "out-of-range",
        }
    }
}

/// One `FISP` container: the offset table and every element behind it.
#[derive(Debug)]
pub struct Pack<'a> {
    /// Offset of the `FISP` chunk within the buffer it was parsed from.
    pub offset: usize,
    /// `FISP+0x10`, the declared element count.
    pub count: usize,
    /// The `count` offsets at `FISP+0x14`, each relative to `FISP+0x10`.
    pub offsets: Vec<u32>,
    pub elements: Vec<Element<'a>>,
}
impl Pack<'_> {
    pub fn select(&self, texture_id: i16) -> Selection {
        match usize::try_from(texture_id) {
            Ok(index) if index < self.count => Selection::Element(index),
            Ok(index) if index == self.count => Selection::EngineOverread,
            _ => Selection::OutOfRange(texture_id),
        }
    }
    pub fn sprite_count(&self) -> usize {
        self.elements
            .iter()
            .map(|element| element.sprites.len())
            .sum()
    }
}

fn parse_element<'a>(
    package: &'a [u8],
    at: usize,
    index: usize,
    budget: &mut usize,
) -> io::Result<Element<'a>> {
    let reader = Reader::new(package);
    let header = Reader::new(reader.bytes(at, HEADER_BYTES).map_err(invalid)?);
    let frames = header.bytes(0, 4).map_err(invalid)?;
    let (frames, passes, csa, loop_mode) = (frames[0], frames[1], frames[2], frames[3]);
    let sprites = usize::from(frames)
        .checked_mul(usize::from(passes))
        .ok_or_else(|| invalid("FISP sprite count overflow"))?;
    *budget = budget
        .checked_sub(sprites)
        .ok_or_else(|| invalid("FISP sprite budget exceeded"))?;
    let table = at
        .checked_add(HEADER_BYTES)
        .ok_or_else(|| invalid("FISP sprite table offset overflow"))?;
    let bytes = sprites
        .checked_mul(SPRITE_STRIDE)
        .ok_or_else(|| invalid("FISP sprite table overflow"))?;
    let table = Reader::new(reader.bytes(table, bytes).map_err(invalid)?);
    let mut records = Vec::new();
    records
        .try_reserve_exact(sprites)
        .map_err(io::Error::other)?;
    for sprite in 0..sprites {
        let base = sprite * SPRITE_STRIDE;
        let mut quads = [[0.0f32; 4]; 5];
        for (quad, values) in quads.iter_mut().enumerate() {
            for (lane, value) in values.iter_mut().enumerate() {
                *value = f32::from_bits(table.u32(base + quad * 0x10 + lane * 4).map_err(invalid)?);
            }
        }
        records.push(SpriteRecord {
            p0: quads[0],
            p1: quads[1],
            st0: quads[2],
            st1: quads[3],
            rgba: quads[4],
        });
    }
    Ok(Element {
        index,
        offset: at,
        frames,
        passes,
        csa,
        loop_mode: LoopMode::from_byte(loop_mode),
        total_ticks: header.u16(0x04).map_err(invalid)?,
        unknown_06: header.u16(0x06).map_err(invalid)?,
        half_width: header.u16(0x08).map_err(invalid)?,
        half_height: header.u16(0x0a).map_err(invalid)?,
        pass_flags: header.bytes(0x0c, usize::from(passes)).map_err(invalid)?,
        gs_packet: header.bytes(GS_PACKET, GS_PACKET_BYTES).map_err(invalid)?,
        sprite_vif: header.bytes(SPRITE_VIF, 16).map_err(invalid)?,
        sprites: records,
    })
}

/// Parse the `FISP` container at `offset` in `package`.
///
/// Offsets in the result are offsets into `package`, so a pack reached through a
/// kind-4 reference — whose delta is signed and routinely points backwards into
/// another emitter's inline pack — must be parsed in package coordinates.
pub fn parse(package: &[u8], offset: usize, limits: Limits) -> io::Result<Pack<'_>> {
    let reader = Reader::new(package);
    if reader.array::<4>(offset).map_err(invalid)? != FISP_MAGIC {
        return Err(invalid("expected a FISP chunk"));
    }
    let base = offset
        .checked_add(16)
        .ok_or_else(|| invalid("FISP base overflow"))?;
    let count = usize::try_from(reader.u32(base).map_err(invalid)?).map_err(invalid)?;
    if count > limits.elements {
        return Err(invalid("FISP element budget exceeded"));
    }
    let mut offsets = Vec::new();
    offsets.try_reserve_exact(count).map_err(io::Error::other)?;
    for index in 0..count {
        offsets.push(reader.u32(base + 4 + index * 4).map_err(invalid)?);
    }
    let mut elements = Vec::new();
    elements
        .try_reserve_exact(count)
        .map_err(io::Error::other)?;
    let mut budget = limits.sprites;
    for (index, &element) in offsets.iter().enumerate() {
        let at = base
            .checked_add(usize::try_from(element).map_err(invalid)?)
            .ok_or_else(|| invalid("FISP element offset overflow"))?;
        elements.push(parse_element(package, at, index, &mut budget)?);
    }
    Ok(Pack {
        offset,
        count,
        offsets,
        elements,
    })
}

/// Where an emitter's texture-reference block says its chunk chain begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PackSource {
    Inline(usize),

    Indirect { start: usize, delta: i32 },

    Database { keys: [u32; 2] },
}

/// The texture reference of one `LCTP` emitter, before the chain is walked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EmitterTexture {
    /// Package offset of the emitter payload (`SSFPARTICLE`).
    pub emitter: usize,
    /// `+0x1CE`, which the engine requires to be 6.
    pub version: u8,
    /// `+0x1D`, one of [`TEXTURE_MODES`].
    pub mode: u8,
    /// Package offset of the texture-reference block.
    pub texref: usize,
    /// `texref+0x04`.
    pub kind: i16,

    pub keys: [u32; 2],
    /// `SSFPARTICLE+0x32`, the element index within the pack.
    pub texture_id: i16,
    pub source: PackSource,
}

pub fn emitter_texture(
    package: &[u8],
    segment: &Segment<'_>,
) -> io::Result<Option<EmitterTexture>> {
    if segment.magic != EMITTER_MAGIC {
        return Ok(None);
    }
    let reader = Reader::new(package);
    let emitter = segment
        .offset
        .checked_add(16)
        .ok_or_else(|| invalid("emitter payload offset overflow"))?;
    if reader.bytes(emitter, EMITTER_MINIMUM).is_err() {
        return Ok(None);
    }
    let version = reader
        .bytes(emitter + EMITTER_VERSION, 1)
        .map_err(invalid)?[0];
    if version != 6 {
        return Ok(None);
    }
    let mode = reader.bytes(emitter + EMITTER_MODE, 1).map_err(invalid)?[0];
    if !TEXTURE_MODES.contains(&mode) {
        return Ok(None);
    }
    let offset = reader
        .u32(emitter + EMITTER_TEXREF_OFFSET)
        .map_err(invalid)? as i32;
    if offset == 0 {
        return Ok(None);
    }
    let texref = emitter
        .checked_add_signed(offset as isize)
        .ok_or_else(|| invalid("emitter texture reference outside the package"))?;
    reader.bytes(texref, REF_INLINE).map_err(invalid)?;
    let kind = reader.u16(texref + REF_KIND).map_err(invalid)? as i16;
    let keys = [
        reader.u32(texref + REF_KEYS).map_err(invalid)?,
        reader.u32(texref + REF_KEYS + 4).map_err(invalid)?,
    ];
    let source = match kind {
        1 => PackSource::Database { keys },
        4 => {
            let delta = reader.u32(texref + REF_INDIRECT).map_err(invalid)? as i32;
            let start = texref
                .checked_add_signed(delta as isize)
                .and_then(|value| value.checked_sub(0x10))
                .ok_or_else(|| invalid("kind-4 texture reference outside the package"))?;
            PackSource::Indirect { start, delta }
        }
        _ => PackSource::Inline(
            texref
                .checked_add(REF_INLINE)
                .ok_or_else(|| invalid("inline texture reference overflow"))?,
        ),
    };
    Ok(Some(EmitterTexture {
        emitter,
        version,
        mode,
        texref,
        kind,
        keys,
        texture_id: reader.u16(emitter + EMITTER_TEXTURE_ID).map_err(invalid)? as i16,
        source,
    }))
}

#[derive(Debug)]
pub struct EmitterChain {
    pub start: usize,
    pub chunks: Vec<Chunk>,
    pub fis: Option<usize>,
    pub fisp: Option<usize>,
}

/// Walk the chain of a resolvable reference. A kind-1 reference has no offline
/// answer and returns `Ok(None)` rather than a guess.
pub fn emitter_chain(
    package: &[u8],
    texture: &EmitterTexture,
    limits: Limits,
) -> io::Result<Option<EmitterChain>> {
    let start = match texture.source {
        PackSource::Inline(start) => start,
        PackSource::Indirect { start, .. } => start,
        PackSource::Database { .. } => return Ok(None),
    };
    let chunks = walk_chunks(package, start, limits)?;
    let fis = chunks
        .iter()
        .find(|chunk| chunk.magic == FIS_MAGIC)
        .map(|chunk| chunk.offset);
    let fisp = chunks
        .iter()
        .find(|chunk| chunk.magic == FISP_MAGIC)
        .map(|chunk| chunk.offset);
    Ok(Some(EmitterChain {
        start,
        chunks,
        fis,
        fisp,
    }))
}
