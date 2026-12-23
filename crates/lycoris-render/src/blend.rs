use lycoris_formats::fps;
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn unsupported(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message)
}

/// Geometry-record-relative offsets. `record+0x40` is the draw-state block the
/// flagged branch uploads, so every field below is `0x40` plus its own offset
/// inside that 0xF0-byte draw record.
pub mod offsets {
    /// Geometry record `+0x14` bit 0: this record uploads a draw record.
    pub const GEOMETRY_STATE_BLOCK: u16 = 0x0001;
    /// Geometry record `+0x14` bit 3: this record is drawn again through slot B.
    pub const GEOMETRY_SECOND_PASS: u16 = 0x0008;
    /// The record's own draw-state block.
    pub const RECORD_STATE: usize = 0x40;
    /// `RECORD_STATE + 0x20`: the ALPHA_1 A+D data quadword.
    pub const RECORD_ALPHA: usize = 0x60;
    /// `RECORD_STATE + 0x2C`: the w lane of that A+D pair, copied into ZBUF_1.
    pub const RECORD_ZMSK: usize = 0x6c;
    /// The geometry record's own GIFtag, which carries the PRE/PRIM template.
    pub const RECORD_GIFTAG: usize = 0xa0;
    /// The u16 VU1 reads with `ilw.x vi03, 0xE(vi14)`; non-zero draws both faces.
    pub const RECORD_TWO_SIDED: usize = 0xc0;
    /// Slot B's ZMSK lane, `RECORD_STATE + 0x9C`.
    pub const RECORD_SLOT_B_ZMSK: usize = 0xdc;
    /// Draw-record `+0x84`: non-zero enables the second texture slot.
    pub const DRAW_SLOT_B_ENABLE: usize = 0x84;
    /// Draw-record `+0x90`: slot B's ALPHA_1 A+D pair.
    pub const DRAW_SLOT_B_ALPHA: usize = 0x90;
    /// Draw-record `+0xC0`: slot B's PRE=1 PRIM template (TRISTRIP).
    pub const DRAW_SLOT_B_PRIM: usize = 0xc0;

    pub const DRAW_SLOT_B_TEXTURE: usize = 0xe8;
}

/// GS `PRIM` as a GIFtag carries it: eleven bits at 47..57 when PRE (bit 46)
/// is set. Only the bits this crate reads are named; the rest stay in `raw`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prim {
    pub raw: u16,
}

impl Prim {
    pub const TME: u16 = 1 << 4;
    pub const ABE: u16 = 1 << 6;

    /// The primitive's PRIM field, or `None` when the tag clears PRE and the
    /// record therefore keeps whatever PRIM was last programmed.
    pub fn from_giftag(tag: u64) -> Option<Self> {
        ((tag >> 46) & 1 != 0).then_some(Self {
            raw: ((tag >> 47) & 0x7ff) as u16,
        })
    }
    /// Texture mapping enable. A record with this clear samples nothing at all,
    /// whatever TEX0 holds.
    pub fn textured(self) -> bool {
        self.raw & Self::TME != 0
    }
    /// Alpha blending enable. Clear means the ALPHA register is not consulted.
    pub fn blending(self) -> bool {
        self.raw & Self::ABE != 0
    }
}

/// The GS `ALPHA_1` register's selectors: `Cv = (A - B) * C + D`, with A/B/D in
/// {Cs, Cd, 0} and C in {As, Ad, FIX}. Fields are preserved rather than reduced
/// so an unnamed combination can be reported with its own numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GsAlpha {
    pub a: u8,
    pub b: u8,
    pub c: u8,
    pub d: u8,
    /// The register's low 32 bits, retaining bits outside A/B/C/D and FIX.
    pub raw: u32,
}

impl GsAlpha {
    /// Only the low byte selects A/B/C/D; the whole word is kept in `raw`.
    pub fn from_raw(raw: u32) -> Self {
        let value = raw & 0xff;
        Self {
            a: (value & 3) as u8,
            b: ((value >> 2) & 3) as u8,
            c: ((value >> 4) & 3) as u8,
            d: ((value >> 6) & 3) as u8,
            raw,
        }
    }
    pub fn selectors(self) -> (u8, u8, u8, u8) {
        (self.a, self.b, self.c, self.d)
    }
}

pub const TRANSPARENT_ALPHA_TABLE: [u32; 11] = [
    0x000, 0x148, 0x044, 0x142, 0x049, 0x046, 0x009, 0x006, 0x054, 0x058, 0x052,
];

/// The tail-strip slots: the transparent table, then `Cs*As` with the
/// destination dropped (ALPHA 0x88), which only effect strips ask for.
pub const TAIL_ALPHA_TABLE: [u32; 12] = [
    0x000, 0x148, 0x044, 0x142, 0x049, 0x046, 0x009, 0x006, 0x054, 0x058, 0x052, 0x088,
];

pub fn transparent_override(mode: u8, slot_blends_already: bool) -> io::Result<Option<BlendMode>> {
    if mode == 0 || slot_blends_already {
        return Ok(None);
    }
    let entry = TRANSPARENT_ALPHA_TABLE
        .get(usize::from(mode))
        .copied()
        .ok_or_else(|| {
            unsupported(format!(
                "extend transparent mode {mode} outside 11-entry alpha table"
            ))
        })?;
    Ok(Some(BlendMode::classify(GsAlpha::from_raw(entry))))
}

pub const COLOUR_RATE_TRANSPARENT_MODE: u8 = 2;

/// Supported blend equations. DestinationAdd scales the destination colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BlendMode {
    Opaque,
    Alpha,
    Add,
    Subtract,
    /// Cd + ((Cd * As) >> 7), evaluated in the scene feedback shader.
    DestinationAdd,
    /// `Cs*As`: the source term alone replaces the destination.
    Source,
}

impl BlendMode {
    /// Every blend mode, in a stable order whose indices never change.
    pub const ALL: [Self; 6] = [
        Self::Opaque,
        Self::Alpha,
        Self::Add,
        Self::Subtract,
        Self::DestinationAdd,
        Self::Source,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Opaque => "opaque",
            Self::Alpha => "alpha",
            Self::Add => "add",
            Self::Subtract => "subtract",
            Self::DestinationAdd => "destination_add",
            Self::Source => "source",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }

    /// Name the equation an ALPHA register asks for, with ABE already known set.
    ///
    /// `A == B` collapses to `Cs` whatever C and D select, so it is opaque.
    /// `(0,2,0,1)` is `Cs*As + Cd`, `(0,1,0,1)` is `Cs*As + Cd*(1-As)`, and
    /// `(2,0,0,1)` is `Cd - Cs*As`. Selector 0x49 adds `Cd*As` to `Cd`. Other
    /// combination falls back to ordinary alpha blending, a permissive
    /// default: use [`Self::classify_checked`] where an unnamed combination
    /// must be reported.
    pub fn classify(alpha: GsAlpha) -> Self {
        match alpha.selectors() {
            (a, b, _, _) if a == b => Self::Opaque,
            (0, 2, 0, 1) => Self::Add,
            (0, 1, 0, 1) => Self::Alpha,
            (2, 0, 0, 1) => Self::Subtract,
            (1, 2, 0, 1) => Self::DestinationAdd,
            (0, 2, 0, 2) => Self::Source,
            _ => Self::Alpha,
        }
    }

    /// [`Self::classify`], but an unnamed combination is an explicit failure
    /// instead of silently becoming ordinary alpha.
    pub fn classify_checked(alpha: GsAlpha) -> io::Result<Self> {
        match alpha.selectors() {
            (a, b, _, _) if a == b => Ok(Self::Opaque),
            (0, 2, 0, 1) => Ok(Self::Add),
            (0, 1, 0, 1) => Ok(Self::Alpha),
            (2, 0, 0, 1) => Ok(Self::Subtract),
            (1, 2, 0, 1) => Ok(Self::DestinationAdd),
            (0, 2, 0, 2) => Ok(Self::Source),
            (a, b, c, d) => Err(unsupported(format!(
                "unnamed GS ALPHA selectors A={a} B={b} C={c} D={d} (raw {:#x})",
                alpha.raw
            ))),
        }
    }

    /// Sprite pipelines lack a destination snapshot. Keep their existing refusal.
    pub(crate) fn classify_sprite(alpha: GsAlpha) -> io::Result<Self> {
        match Self::classify_checked(alpha)? {
            Self::DestinationAdd => Err(unsupported(
                "sprite blend requires destination feedback".to_owned(),
            )),
            mode => Ok(mode),
        }
    }

    /// The framebuffer arithmetic, in integer GS space.
    pub fn equation(self) -> BlendEquation {
        match self {
            // The feedback shader returns the complete destination-based result.
            Self::Opaque | Self::DestinationAdd => BlendEquation {
                operation: BlendOperation::Add,
                source: BlendFactor::One,
                destination: BlendFactor::Zero,
            },
            Self::Alpha => BlendEquation {
                operation: BlendOperation::Add,
                source: BlendFactor::One,
                destination: BlendFactor::OneMinusSourceAlpha,
            },
            Self::Add => BlendEquation {
                operation: BlendOperation::Add,
                source: BlendFactor::One,
                destination: BlendFactor::One,
            },
            Self::Subtract => BlendEquation {
                operation: BlendOperation::ReverseSubtract,
                source: BlendFactor::One,
                destination: BlendFactor::One,
            },
            Self::Source => BlendEquation {
                operation: BlendOperation::Add,
                source: BlendFactor::One,
                destination: BlendFactor::Zero,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendOperation {
    Add,
    /// `Cd - Cs*As`; the source factor is applied in the fragment stage, which
    /// is why the factor pair is `(ONE, ONE)` and not `(SRC_ALPHA, ONE)`.
    ReverseSubtract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendFactor {
    Zero,
    One,
    OneMinusSourceAlpha,
}

/// A triangle's winding in the native screen space, whose **y points down**.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenWinding {
    Clockwise,
    CounterClockwise,
}

pub const SCREEN_FRONT_FACE: ScreenWinding = ScreenWinding::CounterClockwise;

/// The blend state one record submits with. The colour scale is part of it:
/// a textured record modulates on the GS 128 = 1.0 scale, an untextured one is
/// on the 0..255 scale (`SHADOW_COLOUR_SCALE` vs `SHADOW_RGB_SCALE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlendEquation {
    pub operation: BlendOperation,
    pub source: BlendFactor,
    pub destination: BlendFactor,
}

/// The GS state one record programs, or inherits when it programs none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordState {
    pub blend: BlendMode,
    /// PRIM.TME.
    pub textured: bool,
    /// Geometry record `+0xC0` non-zero: VU1 draws both faces without a
    /// backface test. The stored value is 0, 1 or 2, kept in `two_sided_raw`.
    pub two_sided: bool,
    pub two_sided_raw: u16,
    /// The record's own ZBUF_1 ZMSK, a file field independent of PRIM.ABE.
    pub zmsk: bool,
    /// Slot B's ZMSK lane, from the same block; a second pass draws with it.
    pub slot_b_zmsk: bool,
    /// The PRIM the block programmed, kept for reports.
    pub prim: Prim,
    /// The ALPHA the block programmed, when ABE selected it.
    pub alpha: Option<GsAlpha>,
}

/// How an unnamed ALPHA combination is treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnnamedAlphaPolicy {
    /// Fall back to ordinary alpha blending.
    #[default]
    TreatAsAlpha,
}

/// The state this record's own block programs, or `None` when it carries no
/// block and therefore keeps the last uploaded draw record's state.
///
/// `data` is the whole FPS segment including its 16-byte chain header, which is
/// the space `fps::Record::offset` is expressed in.
pub fn record_state(
    data: &[u8],
    record: &fps::Record,
    policy: UnnamedAlphaPolicy,
) -> io::Result<Option<RecordState>> {
    if record.flags & offsets::GEOMETRY_STATE_BLOCK == 0 {
        return Ok(None);
    }
    let Some(tag) = read_u64(data, record.offset, offsets::RECORD_GIFTAG) else {
        return Ok(None);
    };
    let Some(prim) = Prim::from_giftag(tag) else {
        return Ok(None);
    };
    // A record too short to hold the field keeps the reference default, which
    // is "two-sided", a permissive default.
    let two_sided_raw = read_u16(data, record.offset, offsets::RECORD_TWO_SIDED).unwrap_or(1);
    let zmsk = read_u32(data, record.offset, offsets::RECORD_ZMSK).is_some_and(|v| v & 1 != 0);
    let slot_b_zmsk =
        read_u32(data, record.offset, offsets::RECORD_SLOT_B_ZMSK).is_some_and(|v| v & 1 != 0);
    let (blend, alpha) = if prim.blending() {
        let Some(word) = read_u64(data, record.offset, offsets::RECORD_ALPHA) else {
            return Ok(None);
        };
        let alpha = GsAlpha::from_raw(word as u32);
        let blend = match policy {
            UnnamedAlphaPolicy::TreatAsAlpha => BlendMode::classify(alpha),
        };
        (blend, Some(alpha))
    } else {
        (BlendMode::Opaque, None)
    };
    Ok(Some(RecordState {
        blend,
        textured: prim.textured(),
        two_sided: two_sided_raw != 0,
        two_sided_raw,
        zmsk,
        slot_b_zmsk,
        prim,
        alpha,
    }))
}

/// The GS-state carry chain over one mesh's records, in file order.
///
/// Entry `i` is the state record `i` draws with: its own block when it has one,
/// otherwise the last flagged record's before it. `None` means no flagged
/// record precedes it in this mesh, so it is drawn with whatever the
/// previously painted object left programmed. The archive cannot answer that;
/// it is a reported unknown, never a substituted default.
pub fn mesh_states(
    data: &[u8],
    records: &[fps::Record],
    policy: UnnamedAlphaPolicy,
) -> io::Result<Vec<Option<RecordState>>> {
    let mut output = Vec::new();
    output
        .try_reserve_exact(records.len())
        .map_err(io::Error::other)?;
    let mut carried = None;
    for record in records {
        if let Some(state) = record_state(data, record, policy)? {
            carried = Some(state);
        }
        output.push(carried);
    }
    Ok(output)
}

/// TEX1_1 write made by the resident material block, when this record uploads
/// one. The material tag builder and VU q7..q20 admit the four-A+D material
/// family. Its ALPHA/TEX0/TEX0/PRIM addresses leave the camera's TEX1_1
/// unchanged. Upper ADDR bits are metadata (including ZMSK), not another GS
/// address.
///
/// A listed bound draw overwrites these VU quads before MSCAL. The caller must
/// use `draw_tex1_1` for that effective copy instead of folding both blocks.
pub fn record_tex1_1(data: &[u8], record: &fps::Record) -> io::Result<Option<u64>> {
    if record.flags & offsets::GEOMETRY_STATE_BLOCK == 0 {
        return Ok(None);
    }
    let start = record
        .offset
        .checked_add(offsets::RECORD_STATE)
        .ok_or_else(|| invalid("resident GS material offset overflows"))?;
    let end = start
        .checked_add(0xf0)
        .ok_or_else(|| invalid("resident GS material length overflows"))?;
    let raw = data
        .get(start..end)
        .ok_or_else(|| invalid("resident GS material is truncated"))?;
    material_tex1_1(raw, false)
}

/// TEX1_1 write from the effective bound material's selected slot. Slot B emits
/// only when the record asks for a second pass and draw-record `+0x84` enables
/// it; the caller owns the former gate. B substitutes its three A+D pairs while
/// retaining the common PRIM placeholder, so it also preserves TEX1_1.
pub fn draw_tex1_1(draw: &fps::DrawRecord<'_>, slot_b: bool) -> io::Result<Option<u64>> {
    material_tex1_1(draw.raw, slot_b)
}

fn material_tex1_1(raw: &[u8], slot_b: bool) -> io::Result<Option<u64>> {
    if slot_b
        && read_u32(raw, 0, offsets::DRAW_SLOT_B_ENABLE)
            .ok_or_else(|| invalid("GS material slot-B enable is truncated"))?
            == 0
    {
        return Ok(None);
    }
    let tag = read_u64(raw, 0, 0x10).ok_or_else(|| invalid("GS material GIFtag is truncated"))?;
    let registers =
        read_u64(raw, 0, 0x18).ok_or_else(|| invalid("GS material GIF registers are truncated"))?;
    // NLOOP 0 sends no register data (PRE may still set PRIM), so no TEX1
    // write exists: the debug menu's direct-SPF free-camera target is this
    // form.
    if tag & 0x7fff == 0 {
        return Ok(None);
    }
    if tag & 0x7fff != 4 || (tag >> 58) & 3 != 0 || (tag >> 60) & 15 != 1 || registers & 15 != 0xe {
        return Err(unsupported(
            "GS material TEX1 carry requires the native four-A+D family".into(),
        ));
    }
    let pairs: &[(usize, u8)] = if slot_b {
        &[(0x90, 0x42), (0xa0, 6), (0xb0, 6)]
    } else {
        &[(0x20, 0x42), (0x30, 6), (0x40, 6), (0x50, 0)]
    };
    for &(offset, expected) in pairs {
        let address = read_u64(raw, 0, offset + 8)
            .ok_or_else(|| invalid("GS material A+D address is truncated"))?
            as u8;
        if address != expected {
            // TEX0 values are relocated when the texture page is initialised,
            // and VU also changes PRIM. An arbitrary address cannot be
            // interpreted as a raw unrelocated TEX1 write without its
            // corresponding producer.
            return Err(unsupported(format!(
                "GS material slot{} +{offset:X} address{address:X} unexpected",
                if slot_b { "B" } else { "A" },
            )));
        }
    }
    Ok(None)
}

/// The second rasterisation a draw record's slot B asks for.
///
/// The geometry is re-sent verbatim; only the texture, the ALPHA and the PRIM
/// differ. Slot B's PRIM lives at draw record `+0xC0` and its ALPHA at `+0x90`,
/// read exactly the way slot A's `+0x60` pair is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotBState {
    pub texture: [u32; 2],
    pub blend: BlendMode,
    pub textured: bool,
    pub zmsk: bool,
    /// `None` records that the tag cleared PRE, so [`PRE_ABSENT_DEFAULT`] applied.
    pub prim: Option<Prim>,
    pub alpha: GsAlpha,
}

/// What an absent PRE bit means for slot B: the record is treated as ABE and
/// TME set rather than as "keep the previous PRIM".
///
/// This is a permissive default. It is named
/// and tested here so it cannot change silently; every slot B on the disc
/// carries PRE, so nothing shipped exercises it (`0x05C` everywhere except
/// package 2400's `Armageddon5`, which is `0x04C`).
pub const PRE_ABSENT_DEFAULT: Prim = Prim {
    raw: Prim::TME | Prim::ABE,
};

/// Decode slot B from the bound draw record, when it enables one.
///
/// `slot_b_zmsk` comes from the resident geometry record's own state block,
/// because most second-pass records carry no block of their own (`0x0008`
/// without `0x0001`).
pub fn slot_b_state(
    draw: &fps::DrawRecord<'_>,
    slot_b_zmsk: bool,
    policy: UnnamedAlphaPolicy,
) -> io::Result<Option<SlotBState>> {
    let raw = draw.raw;
    let enable = read_u32(raw, 0, offsets::DRAW_SLOT_B_ENABLE)
        .ok_or_else(|| invalid("draw record shorter than its slot-B enable"))?;
    if enable == 0 {
        return Ok(None);
    }
    let texture = [
        read_u32(raw, 0, offsets::DRAW_SLOT_B_TEXTURE)
            .ok_or_else(|| invalid("draw record shorter than its slot-B texture"))?,
        read_u32(raw, 0, offsets::DRAW_SLOT_B_TEXTURE + 4)
            .ok_or_else(|| invalid("draw record shorter than its slot-B CSA"))?,
    ];
    let alpha_word = read_u64(raw, 0, offsets::DRAW_SLOT_B_ALPHA)
        .ok_or_else(|| invalid("draw record shorter than its slot-B ALPHA"))?;
    let tag = read_u64(raw, 0, offsets::DRAW_SLOT_B_PRIM)
        .ok_or_else(|| invalid("draw record shorter than its slot-B PRIM"))?;
    let prim = Prim::from_giftag(tag);
    let effective = prim.unwrap_or(PRE_ABSENT_DEFAULT);
    let alpha = GsAlpha::from_raw(alpha_word as u32);
    let blend = if effective.blending() {
        match policy {
            UnnamedAlphaPolicy::TreatAsAlpha => BlendMode::classify(alpha),
        }
    } else {
        BlendMode::Opaque
    };
    Ok(Some(SlotBState {
        texture,
        blend,
        textured: effective.textured(),
        zmsk: slot_b_zmsk,
        prim,
        alpha,
    }))
}

/// Framebuffer and depth masks for one submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GsMasks {
    pub fbmsk: u32,
    /// `ZBUF_1.ZMSK`. True means this submission writes no depth.
    pub zmsk: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowPass {
    /// A `SHADOW_0x` node's own records in the ordinary pass.
    CasterRecord,
    /// The stencil counter pass over the extruded volume.
    VolumeCounter,
    /// The full-screen darkening pass.
    Resolve,
}

impl ShadowPass {
    pub fn masks(self) -> GsMasks {
        match self {
            Self::CasterRecord | Self::VolumeCounter => GsMasks {
                fbmsk: 0x00ff_ffff,
                zmsk: true,
            },
            Self::Resolve => GsMasks {
                fbmsk: 0,
                zmsk: true,
            },
        }
    }
    /// The resolve blends with `ALPHA_1 = 0x44`; the two masked passes write no
    /// colour at all, so no blend equation applies to them.
    pub fn blend(self) -> Option<BlendMode> {
        match self {
            Self::Resolve => Some(BlendMode::classify(GsAlpha::from_raw(0x44))),
            _ => None,
        }
    }
    /// The resolve is an untextured sprite: `PRIM = 0x46` clears TME, so the
    /// 128 = 1.0 MODULATE reading does not apply to it.
    pub fn resolve_prim() -> Prim {
        Prim { raw: 0x46 }
    }
}

fn read_u16(data: &[u8], base: usize, offset: usize) -> Option<u16> {
    let at = base.checked_add(offset)?;
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32(data: &[u8], base: usize, offset: usize) -> Option<u32> {
    let at = base.checked_add(offset)?;
    let bytes = data.get(at..at.checked_add(4)?)?;
    let mut value = [0u8; 4];
    value.copy_from_slice(bytes);
    Some(u32::from_le_bytes(value))
}

fn read_u64(data: &[u8], base: usize, offset: usize) -> Option<u64> {
    let at = base.checked_add(offset)?;
    let bytes = data.get(at..at.checked_add(8)?)?;
    let mut value = [0u8; 8];
    value.copy_from_slice(bytes);
    Some(u64::from_le_bytes(value))
}

#[cfg(test)]
#[path = "../tests/unit/blend/tests.rs"]
mod tests;
